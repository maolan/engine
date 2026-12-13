use super::*;

#[test]
#[cfg(unix)]
fn jack_transport_sync_decision_starts_and_syncs_position_on_external_play() {
    let decision = Engine::jack_transport_sync_decision(false, 128, true, 256, 64);

    assert_eq!(decision.play_sync, Some(JackTransportPlaySync::Start));
    assert_eq!(decision.position_sync, Some(256));
}

#[test]
#[cfg(unix)]
fn jack_transport_sync_decision_stops_and_syncs_position_on_external_stop() {
    let decision = Engine::jack_transport_sync_decision(true, 512, false, 96, 64);

    assert_eq!(decision.play_sync, Some(JackTransportPlaySync::Stop));
    assert_eq!(decision.position_sync, Some(96));
}

#[test]
#[cfg(unix)]
fn jack_transport_sync_decision_ignores_small_rolling_drift() {
    let decision = Engine::jack_transport_sync_decision(true, 1024, true, 1040, 64);

    assert_eq!(decision.play_sync, None);
    assert_eq!(decision.position_sync, None);
}

#[test]
#[cfg(unix)]
fn jack_transport_sync_decision_syncs_large_rolling_jump() {
    let decision = Engine::jack_transport_sync_decision(true, 1024, true, 1200, 64);

    assert_eq!(decision.play_sync, None);
    assert_eq!(decision.position_sync, Some(1200));
}

#[test]
#[cfg(unix)]
fn jack_transport_sync_decision_syncs_locate_while_stopped() {
    let decision = Engine::jack_transport_sync_decision(false, 400, false, 900, 64);

    assert_eq!(decision.play_sync, None);
    assert_eq!(decision.position_sync, Some(900));
}

#[test]
fn prepare_task_track_pushes_transport_state_and_marks_generation() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let handle = Arc::new(Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0));
    engine.transport.transport_sample = 1234;
    engine.transport.tempo_bpm = 133.0;
    engine.transport.tsig_num = 7;
    engine.transport.tsig_denom = 8;

    let task = ProcessTask::Track(handle.clone());
    engine.prepare_task_track(&task);

    assert_eq!(
        handle.last_prepare_generation(),
        engine.transport.prepare_generation
    );
    let t = handle.lock();
    // The transport sample travels through the shared lock-free snapshot
    // rather than a pushed field; the track picks it up at task start.
    t.apply_transport_sample_snapshot();
    assert_eq!(t.rt.transport_sample, 1234);
    assert_eq!(t.rt.tempo_bpm, 133.0);
    assert_eq!(t.rt.tsig_num, 7);
    assert_eq!(t.rt.tsig_denom, 8);
}

#[test]
fn prepare_task_track_skips_push_until_generation_bumps() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let handle = Arc::new(Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0));
    engine.transport.tempo_bpm = 133.0;
    let generation_before = engine.transport.prepare_generation;

    let task = ProcessTask::Track(handle.clone());
    engine.prepare_task_track(&task);
    assert_eq!(handle.last_prepare_generation(), generation_before);

    // No generation bump: a changed pushed field (tempo) must NOT reach
    // the track (the dispatcher takes the early-exit path), but the
    // lock-free transport snapshot still tracks the engine fields.
    engine.transport.transport_sample = 999;
    engine.transport.tempo_bpm = 200.0;
    engine.prepare_task_track(&task);
    assert_eq!(handle.last_prepare_generation(), generation_before);
    {
        let t = handle.lock();
        t.apply_transport_sample_snapshot();
        assert_eq!(t.rt.transport_sample, 999);
        assert_eq!(t.rt.tempo_bpm, 133.0);
    }

    // A transport mutation that affects pushed fields bumps the
    // generation, so the next prepare pushes again.
    engine.bump_prepare_generation();
    assert_ne!(engine.transport.prepare_generation, generation_before);
    engine.prepare_task_track(&task);
    assert_eq!(
        handle.last_prepare_generation(),
        engine.transport.prepare_generation
    );
    let t = handle.lock();
    t.apply_transport_sample_snapshot();
    assert_eq!(t.rt.transport_sample, 999);
    assert_eq!(t.rt.tempo_bpm, 200.0);
}

#[test]
fn transport_sample_advance_updates_snapshot_without_generation_bump() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let handle = Arc::new(Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0));
    let task = ProcessTask::Track(handle.clone());
    engine.prepare_task_track(&task);
    let generation = engine.transport.prepare_generation;

    // Simulate the per-cycle advance in `handle_hw_finished`: the sample
    // moves but the generation must stay constant, and the track must
    // observe the advanced sample at task start.
    engine.transport.transport_sample = engine.transport.transport_sample.saturating_add(256);
    engine.prepare_task_track(&task);

    assert_eq!(engine.transport.prepare_generation, generation);
    assert_eq!(handle.last_prepare_generation(), generation);
    let t = handle.lock();
    t.apply_transport_sample_snapshot();
    assert_eq!(t.rt.transport_sample, 256);
}

#[test]
fn transport_snapshot_uses_session_sample_when_session_playback_active() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let handle = Arc::new(Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0));
    let task = ProcessTask::Track(handle.clone());
    engine.transport.transport_sample = 100;
    engine.transport.session_transport_sample = 1_000;
    engine.prepare_task_track(&task);
    handle.lock().apply_transport_sample_snapshot();
    assert_eq!(handle.lock().rt.transport_sample, 100);

    // Enabling session clip playback changes the pushed choice and bumps
    // the generation; the snapshot now follows the session position.
    engine.transport.playing = true;
    engine.transport.session_clip_playback_enabled = true;
    engine.bump_prepare_generation();
    let generation = engine.transport.prepare_generation;
    engine.prepare_task_track(&task);
    handle.lock().apply_transport_sample_snapshot();
    assert_eq!(handle.lock().rt.transport_sample, 1_000);

    // A per-cycle session advance must not bump the generation.
    engine.transport.session_transport_sample = 1_256;
    engine.prepare_task_track(&task);
    assert_eq!(engine.transport.prepare_generation, generation);
    handle.lock().apply_transport_sample_snapshot();
    assert_eq!(handle.lock().rt.transport_sample, 1_256);
}

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn inline_completion_advances_without_replaying_startup_block() {
    for (inline, seek_pending, advances) in [
        (true, false, true),
        (false, false, false),
        (true, true, false),
    ] {
        let (mut engine, _client_rx) = make_engine_with_client();
        engine.rt_inline_enabled = inline;
        engine.transport.transport_running = true;
        engine.transport.awaiting_hwfinished = true;
        engine.transport.transport_restart_pending = true;
        engine.transport.clear_processing_buffers_pending = seek_pending;
        let period = engine.current_cycle_samples();
        engine.handle_hw_finished().await;
        assert_eq!(
            engine.transport.transport_sample,
            if advances { period } else { 0 }
        );
    }
}

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn inline_loop_wrap_reanchors_capture_without_silencing_audio() {
    let (mut engine, _client_rx) = make_engine_with_client();
    engine.hw_driver_info = Some(HwDriverInfo {
        cycle_samples: 512,
        sample_rate: 48_000,
        input_channels: 1,
        output_channels: 1,
        sample_bits: 32,
        frame_size_bytes: 4,
        capture_buffer_frames: 2048,
        fresh_capture: true,
    });
    engine.rt_inline_enabled = true;
    engine.transport.transport_running = true;
    engine.transport.loop_enabled = true;
    let period = engine.current_cycle_samples();
    engine.transport.loop_range_samples = Some((period, 4 * period));
    engine.transport.transport_sample = 3 * period;
    engine.inline_render.publish_go((3 * period) as i64, true);
    engine.inline_render.render_cycle(period as u32, Some(0));
    engine.transport.awaiting_hwfinished = true;
    engine.handle_hw_finished().await;
    assert_eq!(engine.transport.transport_sample, period);

    engine.inline_render.publish_go(period as i64, false);
    engine
        .inline_render
        .render_cycle(period as u32, Some(period as i64));
    let outcome = engine.inline_render.take_outcome().unwrap();
    assert!(!outcome.stale, "loop wrap is not a missed audio deadline");
    assert_eq!(outcome.skipped_frames, 0);
    assert!(!engine.inline_render.take_stale_silence());

    // A genuine missed period must still be detected after the wrap.
    engine.inline_render.publish_go((2 * period) as i64, false);
    engine
        .inline_render
        .render_cycle(period as u32, Some((3 * period) as i64));
    assert!(engine.inline_render.take_outcome().unwrap().stale);
}

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn recording_peaks_query_reports_real_take_bounds_and_channel_extrema() {
    let (mut engine, mut rx) = make_engine_with_client();
    engine.transport.playing = true;
    engine.recording.record_enabled = true;
    engine.recording.audio_recordings.insert(
        "capture".into(),
        RecordingSession {
            start_sample: 4096,
            samples: vec![0.0; 257 * 2],
            channels: 2,
            file_name: "unfinished.wav".into(),
            stripe_peaks: vec![
                vec![[-0.3, 0.7], [-0.9, 0.1]],
                vec![[-0.2, 0.8], [-0.6, 0.4]],
            ],
            current_stripe_frames: 257,
        },
    );
    engine
        .handle_query_request(Action::RequestRecordingPeaks)
        .await;
    let Message::QueryReply(QueryReply::RecordingPeaks(previews)) = rx.try_recv().unwrap() else {
        panic!("expected recording peaks");
    };
    assert_eq!(previews.len(), 1);
    let preview = &previews[0];
    assert_eq!(preview.track_name, "capture");
    assert_eq!(preview.start_sample, 4096);
    assert_eq!(preview.length_samples, 257);
    assert_eq!(preview.peaks.len(), 2);
    assert!(preview.peaks[0].len() <= 4096);
    assert_eq!(preview.peaks[0].first(), Some(&[-0.3, 0.7]));
    assert_eq!(preview.peaks[0].last(), Some(&[-0.9, 0.1]));
    assert_eq!(preview.peaks[1].last(), Some(&[-0.6, 0.4]));
    engine.recording.record_enabled = false;
    assert!(engine.recording_peak_previews().is_empty());
}
