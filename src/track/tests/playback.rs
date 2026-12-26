use super::*;

#[test]
fn track_input_passthrough_respects_input_monitor() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    let input = [0.5, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];

    track.set_input_monitor(vec![false]);
    track.process_with_audio_input_blocks(&[&input]);
    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.0);
    assert_eq!(out[1], 0.0);

    track.set_input_monitor(vec![true]);
    track.process_with_audio_input_blocks(&[&input]);
    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.5);
    assert_eq!(out[1], -0.25);
}

#[test]
fn extra_input_latency_does_not_delay_monitoring_or_record_tap() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 4, 48_000.0);
    track.set_input_monitor(vec![true]);
    track.armed.store(true, Ordering::Relaxed);
    track.rt.record_tap_enabled = true;
    track.set_extra_input_latency(2);
    let silence = [0.0; 4];
    track.process_with_audio_input_blocks(&[&silence]);

    let input = [1.0, 2.0, 3.0, 4.0];
    track.process_with_audio_input_blocks(&[&input]);

    assert_eq!(track.last_audio_outputs()[0], input);
    assert_eq!(track.rt.record_tap_outs[0], input);
}

#[test]
fn extra_output_latency_advances_track_transport() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 4, 48_000.0);
    let snapshot = Arc::new(crate::track::TransportSampleSnapshot::new());
    snapshot.mirror(1000, 2000);
    track.attach_transport_sample_snapshot(snapshot.clone());
    track.set_extra_output_latency(32);

    track.apply_transport_sample_snapshot();
    assert_eq!(track.rt.transport_sample, 1032);

    snapshot.set_use_session(true);
    track.apply_transport_sample_snapshot();
    assert_eq!(track.rt.transport_sample, 2032);
}

#[test]
fn extra_output_latency_does_not_delay_audio() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 4, 48_000.0);
    track.set_input_monitor(vec![true]);
    track.set_extra_output_latency(2);
    let input = [1.0, 2.0, 3.0, 4.0];
    track.process_with_audio_input_blocks(&[&input]);

    assert_eq!(track.last_audio_outputs()[0], input);
}

#[test]
#[cfg_attr(miri, ignore = "Miri execution exceeds one minute")]
fn offline_subset_matches_full_render_and_skips_unrelated_work() {
    use crate::audio::clip::AudioClip;
    use crate::executor::NodeJob;
    use crate::render_plan::RenderPlan;
    use crate::state::State;
    use crate::track::AudioClipBuffer;
    use crate::workers::worker::Worker;
    use std::time::Instant;

    let mut state = State::default();
    for index in 0..64 {
        let track = Track::new(format!("track-{index}"), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("clip".into(), 0, 64);
        clip.fade_enabled = false;
        track.audio.push_clip(clip);
        track.rt.audio_clip_cache.insert(
            "clip".into(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.25; 64],
            }),
        );
        state.tracks.insert(track.name.clone(), Arc::new(track));
    }
    let state = state.snapshot();
    let target = state.tracks["track-0"].clone();
    let collector = basedrop::Collector::new();
    let plan = RenderPlan::compile(&state, &[], &[], 64);
    let selected = plan.nodes_for_track_output(&target);
    let all: Vec<_> = (0..plan.nodes.len() as u32).collect();
    assert_eq!(selected.len() * 64, all.len());
    let plan = Arc::new(basedrop::Owned::new(&collector.handle(), plan));
    let mut outputs = Vec::new();
    for nodes in [&all, &selected] {
        let start = Instant::now();
        for _ in 0..128 {
            for &node in nodes {
                Worker::process_node_job_result(
                    0,
                    NodeJob {
                        epoch: 0,
                        plan: plan.clone(),
                        node,
                    },
                );
            }
        }
        eprintln!(
            "offline render: {} nodes/block, 128 blocks in {:?}",
            nodes.len(),
            start.elapsed()
        );
        outputs.push(target.lock().last_audio_outputs().to_vec());
    }
    assert!(outputs[0][0].iter().any(|&sample| sample != 0.0));
    assert_eq!(outputs[0], outputs[1]);
}

#[test]
fn clip_playback_audible_with_input_monitor_off() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    let mut clip = AudioClip::new("clip".to_string(), 0, 4);
    clip.fade_enabled = false;
    track.audio.push_clip(clip);
    track.rt.audio_clip_cache.insert(
        "clip".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.8, 0.0, 0.0, 0.0],
        }),
    );

    track.process();
    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.8);
}

#[cfg(feature = "plugins")]
#[test]
fn clip_direct_graph_accepts_capitalized_audio_kind() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    let mut clip = AudioClip::new("clip".to_string(), 0, 4);
    clip.fade_enabled = false;
    clip.plugin_graph_json = Some(serde_json::json!({
        "plugins": [],
        "connections": [{
            "from_node": "TrackInput",
            "from_port": 0,
            "to_node": "TrackOutput",
            "to_port": 0,
            "kind": "Audio"
        }]
    }));
    track.audio.push_clip(clip);
    track.rt.audio_clip_cache.insert(
        "clip".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.8, 0.0, 0.0, 0.0],
        }),
    );

    track.process();

    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.8);
}

#[test]
fn record_tap_captures_live_input_with_disk_monitor_on_and_input_monitor_off() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.armed.store(true, Ordering::Relaxed);
    track.rt.record_tap_enabled = true;
    let input = [0.5, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];

    track.process_with_audio_input_blocks(&[&input]);

    assert_eq!(track.rt.record_tap_outs[0][0], 0.5);
    assert_eq!(track.rt.record_tap_outs[0][1], -0.25);
}

#[test]
fn record_tap_falls_back_to_direct_input_when_no_internal_route_exists() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.armed.store(true, Ordering::Relaxed);
    track.rt.record_tap_enabled = true;
    track.clear_default_passthrough();
    let input = [0.25, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];

    track.process_with_audio_input_blocks(&[&input]);

    assert_eq!(track.rt.record_tap_outs[0][0], 0.25);
    assert_eq!(track.rt.record_tap_outs[0][1], -0.5);
}

#[test]
fn clip_playback_respects_clip_playback_enabled_flag() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = false;
    let mut clip = AudioClip::new("clip".to_string(), 0, 4);
    clip.fade_enabled = false;
    track.audio.push_clip(clip);
    track.rt.audio_clip_cache.insert(
        "clip".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.8, 0.0, 0.0, 0.0],
        }),
    );

    track.process();
    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.0);

    track.rt.clip_playback_enabled = true;
    track.process();
    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.8);
}
