use super::*;
use crate::audio::io::AudioIO;
use crate::midi::io::MIDIIO;
use crate::plugins::ipc;
use arc_swap::{ArcSwap, ArcSwapOption};
use maolan_plugin_protocol::protocol::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
use std::time::Duration;

impl ClapProcessor {
    pub fn new(
        _sample_rate: f64,
        buffer_size: usize,
        plugin_spec: &str,
        input_count: usize,
        output_count: usize,
        host_binary: PathBuf,
        track_name: &str,
    ) -> Result<Self, String> {
        let (plugin_path, plugin_id) = split_plugin_spec(plugin_spec);

        let instance_id = ipc::unique_instance_id("clap");
        let plugin_spec = if plugin_id.is_empty() {
            plugin_path.to_string()
        } else {
            format!("{plugin_path}::{plugin_id}")
        };
        let (mut child, mapping, events, shm_name, stderr) = ipc::spawn_host(ipc::HostSpawnArgs {
            host_binary: &host_binary,
            format: "clap",
            plugin_spec: &plugin_spec,
            instance_id: &instance_id,
            extra_args: &[],
            track_name: Some(track_name),
        })?;

        let header = unsafe { header_ref(mapping.as_ptr()) };
        if !ipc::wait_for_ready(header, &mut child, Duration::from_secs(10)) {
            crate::report_error(child.kill(), "Failed to terminate CLAP plugin process");
            return Err("host did not signal ready".to_string());
        }

        let name = unsafe {
            maolan_plugin_protocol::protocol::read_plugin_name_from_scratch(mapping.as_ptr())
                .unwrap_or_else(|| plugin_id.to_string())
        };

        let (
            actual_audio_in,
            actual_audio_out,
            actual_midi_in,
            actual_midi_out,
            actual_main_audio_in,
            actual_main_audio_out,
        ) = unsafe {
            let counts = maolan_plugin_protocol::protocol::read_port_counts_with_main_from_scratch(
                mapping.as_ptr(),
            );

            counts.unwrap_or((
                input_count as u32,
                output_count as u32,
                0,
                0,
                input_count as u32,
                output_count as u32,
            ))
        };

        let audio_inputs = (0..actual_audio_in as usize)
            .map(|_| Arc::new(AudioIO::new(buffer_size)))
            .collect::<Vec<_>>();
        let audio_outputs = (0..actual_audio_out as usize)
            .map(|_| Arc::new(AudioIO::new(buffer_size)))
            .collect::<Vec<_>>();
        let midi_input_ports = (0..actual_midi_in as usize)
            .map(|_| Arc::new(MIDIIO::new()))
            .collect::<Vec<_>>();
        let midi_output_ports = (0..actual_midi_out as usize)
            .map(|_| Arc::new(MIDIIO::new()))
            .collect::<Vec<_>>();

        let (param_infos, values) =
            Self::fetch_parameter_infos(&mapping, &events).unwrap_or_else(|e| {
                tracing::warn!("Failed to fetch CLAP parameter infos: {e}");
                Default::default()
            });
        let param_values = param_infos
            .iter()
            .map(|info| {
                (
                    info.id,
                    AtomicU64::new(
                        values
                            .get(&info.id)
                            .unwrap_or(&info.default_value)
                            .to_bits(),
                    ),
                )
            })
            .collect();

        let bypassed = Arc::new(AtomicBool::new(false));
        // Register with the process-wide crash watchdog: if the host process
        // exits, the shared bypass flag is flipped and the RT path bypasses.
        crate::plugins::watchdog::ProcessWatchdog::global()
            .watch(child.id(), Arc::clone(&bypassed));

        Ok(Self {
            path: plugin_spec.to_string(),
            plugin_id: plugin_id.to_string(),
            name,
            buffer_size,
            audio_inputs: ArcSwap::from_pointee(audio_inputs),
            audio_outputs: ArcSwap::from_pointee(audio_outputs),
            main_audio_inputs: AtomicUsize::new(actual_main_audio_in as usize),
            main_audio_outputs: AtomicUsize::new(actual_main_audio_out as usize),
            midi_input_count: actual_midi_in as usize,
            midi_output_count: actual_midi_out as usize,
            midi_input_ports,
            midi_output_ports,
            param_infos,
            param_values,
            bypassed,
            child: Some(child),
            stderr: ArcSwapOption::from_pointee(stderr),
            mapping: Some(mapping),
            events: Some(events),
            shm_name,
            last_latency_samples: AtomicUsize::new(0),
            latency_changed: AtomicBool::new(false),
        })
    }
}
