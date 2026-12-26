use super::*;

#[cfg_attr(miri, ignore = "Miri isolation does not support realtime clock access")]
#[test]
fn recording_file_names_are_unique_for_short_loop_takes() {
    assert_ne!(
        Engine::next_recording_file_name("track"),
        Engine::next_recording_file_name("track")
    );
    assert_ne!(
        Engine::next_midi_recording_file_name("track"),
        Engine::next_midi_recording_file_name("track")
    );
}

#[test]
fn playback_leads_audible_cursor_and_capture_is_behind_it() {
    let (mut engine, _rx) = make_engine_with_client();
    engine.transport.transport_running = true;
    engine.transport.playing = true;
    engine.transport.hw_output_latency_frames = 384;
    engine.transport.hw_input_latency_frames = 128;
    engine.transport.transport_sample = 1000;
    engine.restart_render_clock();
    // Playback starts at the requested sample, not 384 samples into it.
    let track = Arc::new(Track::new("lead".into(), 1, 1, 0, 0, 128, 48_000.0));
    let task = ProcessTask::Track(track.clone());
    engine.prepare_task_track(&task);
    track.lock().apply_transport_sample_snapshot();
    assert_eq!(track.lock().rt.transport_sample, 1000);
    assert_eq!(engine.audible_transport_sample(), 1000);
    assert!(engine.recording_segments_for_cycle(128, 0).is_empty());
    engine.advance_render_clock(768);
    engine.transport.transport_sample = 1768;
    engine.prepare_task_track(&task);
    track.lock().apply_transport_sample_snapshot();
    assert_eq!(track.lock().rt.transport_sample, 1768);
    assert_eq!(engine.audible_transport_sample(), 1384);
    assert_eq!(
        engine.recording_segments_for_cycle(128, 0),
        vec![(1256, 1384, 0)]
    );
}

#[cfg_attr(miri, ignore = "Miri isolation does not support realtime clock access")]
#[test]
fn track_extra_input_latency_compensates_recorded_audio() {
    let (mut engine, _rx) = make_engine_with_client();
    engine.transport.playing = true;
    engine.transport.hw_output_latency_frames = 384;
    engine.transport.hw_input_latency_frames = 128;
    engine.transport.render_clock = Some((1000, 768));
    engine.hw_driver_info = Some(HwDriverInfo {
        cycle_samples: 128,
        sample_rate: 48_000,
        input_channels: 1,
        output_channels: 1,
        sample_bits: 32,
        frame_size_bytes: 4,
        capture_buffer_frames: 512,
        fresh_capture: true,
    });
    engine.recording.record_enabled = true;
    let mut track = Track::new("guitar".into(), 1, 1, 0, 0, 128, 48_000.0);
    track.armed.store(true, Ordering::Relaxed);
    track.set_extra_input_latency(64);
    track.rt.record_tap_outs = vec![(0..128).map(|frame| frame as f32).collect()];
    insert_track(&mut engine, track);

    engine.append_recorded_cycle();

    let recording = engine.recording.audio_recordings.get("guitar").unwrap();
    assert_eq!(recording.start_sample, 1192);
    assert_eq!(recording.current_stripe_frames, 128);
}

#[test]
fn delayed_capture_clips_startup_and_wraps_at_its_own_loop_boundary() {
    let (mut engine, _rx) = make_engine_with_client();
    engine.transport.transport_running = true;
    engine.transport.hw_output_latency_frames = 384;
    engine.transport.hw_input_latency_frames = 128;
    engine.transport.loop_enabled = true;
    engine.transport.loop_range_samples = Some((1000, 2000));
    engine.transport.render_clock = Some((1000, 450));
    assert_eq!(
        engine.recording_segments_for_cycle(128, 0),
        vec![(1000, 1066, 62)]
    );
    engine.transport.render_clock = Some((1000, 1480));
    assert_eq!(engine.audible_transport_sample(), 1096);
    assert_eq!(
        engine.recording_segments_for_cycle(128, 0),
        vec![(1968, 2000, 0), (1000, 1096, 32)]
    );
    engine.transport.punch_enabled = true;
    engine.transport.punch_range_samples = Some((1010, 1080));
    assert_eq!(
        engine.recording_segments_for_cycle(128, 0),
        vec![(1010, 1080, 42)]
    );
    // A seek starts a new preroll and cannot retain the previous loop epoch.
    engine.transport.transport_sample = 1500;
    engine.restart_render_clock();
    assert_eq!(engine.audible_transport_sample(), 1500);
    assert!(engine.recording_segments_for_cycle(128, 0).is_empty());
}

#[cfg(feature = "audio")]
#[cfg_attr(
    miri,
    ignore = "test writes temporary audio files, which Miri isolation does not support"
)]
#[tokio::test]
async fn threaded_recording_writer_preserves_all_blocks() {
    let (mut engine, _rx) = make_engine_with_client();
    let dir = std::env::temp_dir().join(format!("maolan-writer-{}", std::process::id()));
    let file_name = "streamed.wav".to_string();
    let mut rec =
        RecordingSession::new(0, 1, file_name.clone(), Some(dir.join(&file_name)), 48_000);
    let samples: Vec<f32> = (0..4_096).map(|i| i as f32 / 4_096.0).collect();
    for block in samples.chunks(37) {
        rec.append(block.to_vec());
    }
    rec.current_stripe_frames = samples.len();
    rec.stripe_peaks = vec![vec![[0.0, 1.0]]];
    engine
        .flush_recording_entry(&dir, 48_000, "test".into(), rec)
        .await;
    let (saved, channels, _) =
        crate::audio_codec::decode_audio_to_f32_interleaved_sync(&dir.join(file_name)).unwrap();
    assert_eq!(channels, 1);
    assert_eq!(saved, samples);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "audio")]
#[cfg_attr(
    miri,
    ignore = "test writes temporary audio files, which Miri isolation does not support"
)]
#[tokio::test]
async fn recording_flush_preserves_compensated_start_and_all_samples() {
    let (mut engine, mut rx) = make_engine_with_client();
    engine.transport.hw_output_latency_frames = 384;
    let dir = std::env::temp_dir().join(format!("maolan-calibrated-flush-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let samples: Vec<f32> = (0..1024).map(|i| i as f32 / 1024.0).collect();
    let rec = RecordingSession::from_samples(
        1256,
        samples.clone(),
        1,
        "take.wav".into(),
        vec![vec![[0.0, 1.0]; 4]],
        1024,
    );
    engine
        .flush_recording_entry(&dir, 48_000, "test".into(), rec)
        .await;
    assert!(matches!(
        rx.try_recv(),
        Ok(Message::Response(Ok(Action::AddClip {
            start: 1256,
            length: 1024,
            ..
        })))
    ));
    let (saved, channels, _) =
        crate::audio_codec::decode_audio_to_f32_interleaved_sync(&dir.join("take.wav")).unwrap();
    assert_eq!(channels, 1);
    assert_eq!(saved, samples);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn restored_io_calibration_replaces_baseline_including_zero_totals() {
    let (mut engine, _rx) = make_engine_with_client();
    engine.transport.hw_input_latency_frames = 512;
    engine.transport.hw_output_latency_frames = 160;
    engine.apply_io_latency_calibration(615, 616);
    assert_eq!(engine.transport.hw_input_latency_frames, 615);
    assert_eq!(engine.transport.hw_output_latency_frames, 616);
    engine.apply_io_latency_calibration(615, 616);
    assert_eq!(
        engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
        1231
    );
    engine.apply_io_latency_calibration(0, 0);
    assert_eq!(
        engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
        0
    );
}

#[cfg(target_os = "linux")]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[cfg_attr(
    all(miri, target_os = "linux"),
    ignore = "ALSA device syscalls are not supported by Miri on Linux"
)]
#[tokio::test]
async fn alsa_device_open_keeps_worker_pool_rendering_enabled() {
    let (mut engine, _client_rx) = make_engine_with_client();
    engine
        .open_non_jack_audio_device("null", Some("null"), 48_000, 16, Default::default())
        .await
        .unwrap();
    assert!(engine.hw_driver_info.is_some());
    assert!(!engine.rt_inline_enabled);
}

#[cfg_attr(miri, ignore = "TODO: figure out why it's stuck in miri")]
#[tokio::test]
async fn iodelay_calibration_applies_measured_total_and_blocks_during_recording() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    engine.hw_driver_info = Some(HwDriverInfo {
        cycle_samples: 128,
        sample_rate: 48_000,
        input_channels: 1,
        output_channels: 1,
        sample_bits: 32,
        frame_size_bytes: 4,
        capture_buffer_frames: 512,
        fresh_capture: true,
    });
    engine.transport.hw_input_latency_frames = 128;
    engine.transport.hw_output_latency_frames = 128;
    let node = Arc::new(crate::iodelay_node::IoDelayRt::new(1.0, 128, 48_000));
    let mut input = vec![0.0; 128];
    let mut output = vec![0.0; 128];
    for _ in 0..2000 {
        node.process(&input, &mut output);
        input.copy_from_slice(&output);
    }
    engine.state.lock().iodelay = Some(node);
    engine.recording.record_enabled = true;
    engine.handle_iodelay_calibrate(0).await;
    assert!(matches!(
        client_rx.try_recv(),
        Ok(Message::Response(Err(_)))
    ));
    assert_eq!(engine.transport.hw_output_latency_frames, 128);
    engine.recording.record_enabled = false;
    engine.handle_iodelay_calibrate(0).await;
    assert!(matches!(
        client_rx.try_recv(),
        Ok(Message::Event(Event::IoDelayCalibrated {
            measurement_id: 0,
            frames: 128,
            playback_lead: 64,
            record_back: 64
        }))
    ));
    assert_eq!(
        engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
        128
    );
    // Applying again must not accumulate the measured delay.
    engine.handle_iodelay_calibrate(0).await;
    assert_eq!(
        engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
        128
    );
    engine.handle_iodelay_configure(false, 1.0).await;
    assert_eq!(
        engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
        128
    );
}

#[test]
fn fresh_capture_does_not_discard_kernel_uptime_or_ring_capacity() {
    let (mut engine, _client_rx) = make_engine_with_client();
    engine.hw_driver_info = Some(HwDriverInfo {
        cycle_samples: 128,
        sample_rate: 48_000,
        input_channels: 32,
        output_channels: 32,
        sample_bits: 32,
        frame_size_bytes: 128,
        capture_buffer_frames: 512,
        fresh_capture: true,
    });
    engine.recording.discard_remaining_frames = 512;
    engine.seed_record_start_discard();
    assert_eq!(engine.recording.discard_remaining_frames, 0);
    engine.transport.transport_sample = 48_000;
    engine.seed_record_start_discard();
    assert_eq!(engine.recording.discard_remaining_frames, 0);
}
