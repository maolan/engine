use super::*;
use crate::audio::io::AudioIO;
use crate::midi::io::MidiEvent;
use crate::plugins::types::ClapTransportInfo;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn find_host_binary() -> PathBuf {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let workspace_root = std::path::Path::new(&manifest)
        .parent()
        .unwrap()
        .join("maolan");
    workspace_root
        .join("target")
        .join("debug")
        .join("maolan-plugin-host")
}

#[test]
fn resize_audio_ports_disconnects_truncated_connected_ports() {
    let first = Arc::new(AudioIO::new(256));
    let second = Arc::new(AudioIO::new(256));
    let target = Arc::new(AudioIO::new(256));
    AudioIO::connect(&second, &target);
    let mut ports = vec![first, second.clone()];

    ClapProcessor::resize_audio_ports(&mut ports, 1, 256);

    assert_eq!(ports.len(), 1);
    assert!(second.connections().is_empty());
    assert!(target.connections().is_empty());
}

#[cfg_attr(
    miri,
    ignore = "plugin host integration requires child processes and OS facilities unavailable under Miri"
)]
#[test]
fn clap_processor_processes_audio() {
    let host_bin = find_host_binary();
    if !host_bin.exists() {
        return;
    }

    let plugin_path = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .join("daw")
        .join("plugin-host")
        .join("tests")
        .join("test_passthrough.clap");

    if !plugin_path.exists() {
        return;
    }

    let processor = ClapProcessor::new(
        48000.0,
        256,
        &format!("{}#com.maolan.test.passthrough", plugin_path.display()),
        2,
        2,
        host_bin,
        "test",
    )
    .expect("should create processor");

    processor.setup_audio_ports();

    let input_buffers = (0..processor.audio_inputs().len())
        .map(|i| (0..256).map(|j| (i * 1000 + j) as f32).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let mut output_buffers = vec![vec![0.0; 256]; processor.audio_outputs().len()];
    let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let mut outputs = output_buffers
        .iter_mut()
        .map(Vec::as_mut_slice)
        .collect::<Vec<_>>();
    processor.process_with_audio_buffers(
        256,
        &[],
        ClapTransportInfo::default(),
        &inputs,
        &mut outputs,
    );

    for output in output_buffers.iter() {
        assert!(
            output.iter().any(|&s| s != 0.0),
            "output buffer should contain non-zero samples"
        );
    }
}

#[cfg_attr(
    miri,
    ignore = "plugin host integration requires child processes and OS facilities unavailable under Miri"
)]
#[test]
fn clap_processor_crash_bypass() {
    let host_bin = find_host_binary();
    if !host_bin.exists() {
        return;
    }

    let processor = ClapProcessor::new(48000.0, 256, "__crash__", 1, 1, host_bin, "test")
        .expect("should create processor for crash test");

    processor.setup_audio_ports();

    let input_buffers = [vec![1.0; 256]];
    let mut output_buffers = [vec![0.0; 256]];
    let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let mut outputs = output_buffers
        .iter_mut()
        .map(Vec::as_mut_slice)
        .collect::<Vec<_>>();

    // Wait for the process-wide watchdog to observe the aborted host and
    // flip the bypass flag (event-driven, should be near-instant).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !processor.is_bypassed() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        processor.is_bypassed(),
        "watchdog should have bypassed the crashed processor"
    );

    processor.process_with_audio_buffers(
        256,
        &[],
        ClapTransportInfo::default(),
        &inputs,
        &mut outputs,
    );

    assert!(
        output_buffers[0].iter().all(|&s| s == 1.0),
        "after crash, output should be bypass copy of input"
    );
}

#[cfg_attr(
    miri,
    ignore = "plugin host integration requires child processes and OS facilities unavailable under Miri"
)]
#[test]
fn clap_bypass_reports_zero_latency() {
    let host_bin = find_host_binary();
    if !host_bin.exists() {
        return;
    }
    let Ok(processor) = ClapProcessor::new(48000.0, 256, "__test__", 1, 1, host_bin, "test") else {
        return;
    };
    let mapping = processor.mapping.as_ref().expect("mapping exists");
    unsafe {
        latency_samples_atomic(mapping.as_ptr()).store(128, Ordering::Release);
    }

    assert_eq!(processor.latency_samples(), 128);
    processor.set_bypassed(true);
    assert_eq!(processor.latency_samples(), 0);
    assert!(processor.take_latency_changed());
}

#[cfg_attr(
    miri,
    ignore = "plugin host integration requires child processes and OS facilities unavailable under Miri"
)]
#[test]
fn clap_parameter_update_applies_without_process_call() {
    let host = find_host_binary();
    let plugin = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .join("plugins/target/debug/libmaolan_plugins.so");
    if !host.exists() || !plugin.exists() {
        return;
    }
    let processor = ClapProcessor::new(
        48_000.0,
        256,
        &format!("{}::rs.maolan.equalizer", plugin.display()),
        2,
        2,
        host,
        "test",
    )
    .expect("EQ processor");
    let parameter = processor
        .parameter_infos()
        .into_iter()
        .find(|parameter| parameter.name == "P1 On")
        .expect("P1 On parameter");

    processor
        .set_parameter(parameter.id, 1.0)
        .expect("set P1 On");
    processor.flush_parameter_update().expect("flush P1 On");
    std::thread::sleep(std::time::Duration::from_millis(100));
    let state = processor.snapshot_state().expect("EQ state");
    let text = std::str::from_utf8(&state.bytes).expect("UTF-8 EQ state");
    let json = text.split_once('\n').expect("EQ state header").1;
    let value: serde_json::Value = serde_json::from_str(json).expect("EQ state JSON");
    assert_eq!(value["params"]["P1 On"], 1.0);
}

#[cfg_attr(
    miri,
    ignore = "plugin host integration requires child processes and OS facilities unavailable under Miri"
)]
#[test]
fn clap_track_integration() {
    use crate::track::Track;

    let host_bin = find_host_binary();
    if !host_bin.exists() {
        return;
    }

    let plugin_path = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .join("daw")
        .join("plugin-host")
        .join("tests")
        .join("test_passthrough.clap");

    if !plugin_path.exists() {
        return;
    }

    let mut track = Track::new("test-track".to_string(), 2, 2, 0, 0, 256, 48000.0);

    track
        .load_clap_plugin(
            &format!("{}::com.maolan.test.passthrough", plugin_path.display()),
            None,
        )
        .expect("should load CLAP plugin on track");

    assert_eq!(track.clap_plugins.len(), 1);

    let processor = track.clap_plugins[0].processor.clone();
    processor.setup_audio_ports();

    let input_buffers = (0..processor.audio_inputs().len())
        .map(|i| (0..256).map(|j| (i * 1000 + j) as f32).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let mut output_buffers = vec![vec![0.0; 256]; processor.audio_outputs().len()];
    let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let mut outputs = output_buffers
        .iter_mut()
        .map(Vec::as_mut_slice)
        .collect::<Vec<_>>();
    processor.process_with_audio_buffers(
        256,
        &[],
        ClapTransportInfo::default(),
        &inputs,
        &mut outputs,
    );

    for (ch, output) in output_buffers.iter().enumerate() {
        assert!(
            output.iter().any(|&s| s != 0.0),
            "plugin output ch={ch} should contain non-zero samples after CLAP processing"
        );
    }
}

#[cfg_attr(
    miri,
    ignore = "plugin host integration requires child processes and OS facilities unavailable under Miri"
)]
#[test]
fn clap_processor_forwards_midi_input_port_events_to_synth() {
    let host_bin = find_host_binary();
    if !host_bin.exists() {
        return;
    }

    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let plugin_path = std::path::Path::new(&manifest)
        .parent()
        .unwrap()
        .join("plugins")
        .join("target")
        .join("release")
        .join("libmaolan_plugins.so");

    if !plugin_path.exists() {
        return;
    }

    let processor = ClapProcessor::new(
        48000.0,
        256,
        &format!("{}::rs.maolan.synth", plugin_path.display()),
        0,
        2,
        host_bin,
        "test",
    )
    .expect("should create Maolan Synth processor");

    processor.setup_audio_ports();

    let port0 = processor
        .midi_input_ports()
        .first()
        .expect("Maolan Synth should expose a MIDI input port");
    unsafe {
        let mut buffer = port0.buffer_mut();
        buffer.push(MidiEvent::new(0, vec![0x90, 48, 100]));
    }

    let input_buffers: Vec<Vec<f32>> = vec![];
    let mut output_buffers = vec![vec![0.0; 256]; processor.audio_outputs().len()];
    let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let mut outputs = output_buffers
        .iter_mut()
        .map(Vec::as_mut_slice)
        .collect::<Vec<_>>();

    processor.process_with_audio_buffers(
        256,
        &[],
        ClapTransportInfo::default(),
        &inputs,
        &mut outputs,
    );

    let peak = output_buffers
        .iter()
        .flat_map(|ch| ch.iter().map(|&s| s.abs()))
        .fold(0.0f32, f32::max);
    assert!(
        peak > 0.001,
        "MIDI note-on did not reach the synth; output is silent (peak={})",
        peak
    );
}

#[cfg_attr(
    miri,
    ignore = "plugin host integration requires child processes and OS facilities unavailable under Miri"
)]
#[test]
fn track_clap_external_sidechain_keeps_two_main_inputs() {
    use crate::track::Track;

    let host_bin = find_host_binary();
    if !host_bin.exists() {
        return;
    }
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let plugin_path = std::path::Path::new(&manifest)
        .parent()
        .unwrap()
        .join("plugins")
        .join("target")
        .join("debug")
        .join("libmaolan_plugins.so");
    if !plugin_path.exists() {
        return;
    }

    let bundle_dir = std::env::temp_dir().join(format!("maolan-gate-test-{}", std::process::id()));
    std::fs::create_dir_all(&bundle_dir).expect("test bundle directory should be created");
    let bundle = bundle_dir.join("Maolan.clap");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&plugin_path, &bundle).expect("test CLAP bundle should link");
    #[cfg(not(unix))]
    std::fs::copy(&plugin_path, &bundle).expect("test CLAP bundle should copy");

    let mut track = Track::new("gate-test".to_string(), 2, 2, 0, 0, 256, 48_000.0);
    track
        .load_clap_plugin(&format!("{}::rs.maolan.gate", bundle.display()), None)
        .expect("Maolan Gate should load");
    let processor = track.clap_plugins[0].processor.clone();
    assert_eq!(processor.audio_inputs().len(), 2);
    assert_eq!(processor.main_audio_input_count(), 2);

    let external_sidechain = processor
        .parameter_infos()
        .into_iter()
        .find(|param| param.name == "External Sidechain")
        .expect("Gate should expose External Sidechain")
        .id;
    processor
        .set_parameter(external_sidechain, 1.0)
        .expect("external sidechain should be enabled");

    let input_buffers = [vec![0.0; 256], vec![0.0; 256]];
    let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let mut reconfigured = false;
    for _ in 0..4 {
        let mut output_buffers = [vec![0.0; 256], vec![0.0; 256]];
        let mut outputs = output_buffers
            .iter_mut()
            .map(Vec::as_mut_slice)
            .collect::<Vec<_>>();
        processor.process_with_audio_buffers(
            256,
            &[],
            ClapTransportInfo::default(),
            &inputs,
            &mut outputs,
        );
        reconfigured = track.setup();
        if reconfigured {
            break;
        }
    }

    assert!(reconfigured, "track should refresh Gate audio ports");
    assert_eq!(processor.audio_inputs().len(), 4);
    assert_eq!(processor.main_audio_input_count(), 2);
    let graph = track.plugin_graph_plugins(false);
    assert_eq!(graph[0].audio_inputs, 4);
    assert_eq!(graph[0].main_audio_inputs, 2);
    std::fs::remove_dir_all(bundle_dir).expect("test bundle directory should be removed");
}
