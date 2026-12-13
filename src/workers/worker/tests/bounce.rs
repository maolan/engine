use super::*;

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn process_offline_bounce_errors_when_track_is_missing() {
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(8);
    let worker = Worker {
        id: 7,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let job = OfflineBounceWork {
        state: Arc::new(State::default().snapshot()),
        track_name: "missing".to_string(),
        output_path: unique_temp_wav("missing").to_string_lossy().to_string(),
        start_sample: 0,
        length_samples: 8,
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        automation_lanes: vec![],
        cancel: Arc::new(AtomicBool::new(false)),
        apply_fader: false,
    };

    worker.process_offline_bounce(job).await;

    match out_rx.recv().await.expect("message") {
        Message::OfflineBounceFinished { result: Err(err) } => {
            assert!(err.contains("Track not found: missing"));
        }
        other => panic!("unexpected message: {other:?}"),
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
#[cfg_attr(
    all(
        miri,
        not(any(target_os = "freebsd", target_os = "windows", target_os = "macos"))
    ),
    ignore = "Offline bounce cancellation uses unlink, which Miri isolation does not support"
)]
#[tokio::test]
async fn process_offline_bounce_cancels_and_restores_track_state() {
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(8);
    let worker = Worker {
        id: 5,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let track = Track::new("track".to_string(), 1, 2, 0, 0, 4, 48_000.0);
    track.set_level(-9.0);
    track.set_balance(-0.3);
    let state = make_state_with_track(track);
    let job = OfflineBounceWork {
        state: Arc::new(state.lock().snapshot()),
        track_name: "track".to_string(),
        output_path: unique_temp_wav("cancel").to_string_lossy().to_string(),
        start_sample: 0,
        length_samples: 8,
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        automation_lanes: vec![],
        cancel: Arc::new(AtomicBool::new(true)),
        apply_fader: false,
    };

    worker.process_offline_bounce(job).await;

    match out_rx.recv().await.expect("message") {
        Message::OfflineBounceFinished {
            result: Ok(Action::TrackOfflineBounceCanceled { track_name }),
        } => assert_eq!(track_name, "track"),
        other => panic!("unexpected message: {other:?}"),
    }
    assert!(matches!(out_rx.recv().await, Some(Message::Ready(5))));
    let state_guard = state.lock();
    let track = state_guard.tracks.get("track").expect("track").lock();
    assert_eq!(track.level(), -9.0);
    assert_eq!(track.balance(), -0.3);
    assert!(
        !track
            .offline_random_access
            .load(std::sync::atomic::Ordering::Relaxed),
        "a canceled bounce must hand the track back to real-time clip reads"
    );
}

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[cfg_attr(
    all(
        miri,
        not(any(target_os = "freebsd", target_os = "windows", target_os = "macos"))
    ),
    ignore = "Offline bounce cleanup uses unlink, which Miri isolation does not support"
)]
#[tokio::test]
async fn process_offline_bounce_restores_track_state_on_write_failure() {
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(8);
    let worker = Worker {
        id: 3,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let track = Track::new("track".to_string(), 1, 2, 0, 0, 4, 48_000.0);
    track.set_level(-4.0);
    track.set_balance(0.25);
    let state = make_state_with_track(track);
    let output_path = std::env::temp_dir().to_string_lossy().to_string();
    let job = OfflineBounceWork {
        state: Arc::new(state.lock().snapshot()),
        track_name: "track".to_string(),
        output_path,
        start_sample: 0,
        length_samples: 4,
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        automation_lanes: vec![],
        cancel: Arc::new(AtomicBool::new(false)),
        apply_fader: false,
    };

    worker.process_offline_bounce(job).await;

    let mut saw_error = false;
    while let Some(message) = out_rx.recv().await {
        match message {
            Message::OfflineBounceFinished {
                result: Ok(Action::TrackOfflineBounceProgress { .. }),
            } => {}
            Message::OfflineBounceFinished { result: Err(err) } => {
                assert!(
                    err.contains("Failed to create offline bounce")
                        || err.contains("Failed to write offline bounce")
                        || err.contains("Failed to finalize offline bounce")
                );
                saw_error = true;
            }
            Message::Ready(3) => break,
            other => panic!("unexpected message: {other:?}"),
        }
    }
    assert!(saw_error);
    let state_guard = state.lock();
    let track = state_guard.tracks.get("track").expect("track").lock();
    assert_eq!(track.level(), -4.0);
    assert_eq!(track.balance(), 0.25);
}

#[cfg(feature = "audio")]
#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[cfg_attr(
    all(
        miri,
        not(any(target_os = "freebsd", target_os = "windows", target_os = "macos"))
    ),
    ignore = "Offline bounce test uses statx and unlink, which Miri isolation does not support"
)]
#[tokio::test]
async fn offline_render_releases_clip_reads_before_the_worker_is_returned() {
    // The engine starts a queued render as soon as it sees `Ready`, maybe
    // on another worker and over the same tracks, so the render must have
    // handed its tracks back to real-time clip reads before `Ready` goes
    // out: the render itself never sends it.
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(16);
    let worker = Worker {
        id: 9,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let state = make_state_with_track(Track::new("track".to_string(), 1, 1, 0, 0, 4, 48_000.0));
    let output = unique_temp_wav("ready_boundary");
    let job = OfflineBounceWork {
        state: Arc::new(state.lock().snapshot()),
        track_name: "track".to_string(),
        output_path: output.to_string_lossy().to_string(),
        start_sample: 0,
        length_samples: 8,
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        automation_lanes: vec![],
        cancel: Arc::new(AtomicBool::new(false)),
        apply_fader: false,
    };

    worker.render_offline_bounce(job).await;
    while let Ok(message) = out_rx.try_recv() {
        assert!(
            !matches!(message, Message::Ready(_)),
            "the render returned the worker itself"
        );
    }
    assert!(
        !state
            .lock()
            .tracks
            .get("track")
            .expect("track")
            .offline_random_access
            .load(std::sync::atomic::Ordering::Relaxed),
        "clip reads still random-access when the worker would be returned"
    );
    worker.return_to_pool().await;
    assert!(matches!(out_rx.try_recv(), Ok(Message::Ready(9))));
    std::fs::remove_file(&output).expect("remove temp wav");
}

#[cfg(feature = "audio")]
#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[cfg_attr(
    all(
        miri,
        not(any(target_os = "freebsd", target_os = "windows", target_os = "macos"))
    ),
    ignore = "Offline bounce test uses statx and unlink, which Miri isolation does not support"
)]
#[tokio::test]
async fn process_offline_bounce_emits_progress_and_completion() {
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(16);
    let worker = Worker {
        id: 2,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 4, 48_000.0);
    track.set_level(-3.0);
    track.set_balance(0.4);
    let state = make_state_with_track(track);
    let output = unique_temp_wav("success");
    let job = OfflineBounceWork {
        state: Arc::new(state.lock().snapshot()),
        track_name: "track".to_string(),
        output_path: output.to_string_lossy().to_string(),
        start_sample: 0,
        length_samples: 8,
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        automation_lanes: vec![],
        cancel: Arc::new(AtomicBool::new(false)),
        apply_fader: false,
    };

    worker.process_offline_bounce(job).await;

    let mut saw_progress = false;
    let mut saw_complete = false;
    let mut saw_ready = false;
    while let Some(message) = out_rx.recv().await {
        match message {
            Message::OfflineBounceFinished {
                result:
                    Ok(Action::TrackOfflineBounceProgress {
                        track_name,
                        progress,
                        ..
                    }),
            } => {
                assert_eq!(track_name, "track");
                assert!(progress > 0.0);
                saw_progress = true;
            }
            Message::OfflineBounceFinished {
                result:
                    Ok(Action::TrackOfflineBounce {
                        track_name,
                        output_path,
                        ..
                    }),
            } => {
                assert_eq!(track_name, "track");
                assert_eq!(output_path, output.to_string_lossy());
                saw_complete = true;
            }
            Message::Ready(2) => {
                saw_ready = true;
                break;
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    assert!(saw_progress);
    assert!(saw_complete);
    assert!(saw_ready);
    assert!(output.exists());
    std::fs::remove_file(&output).expect("remove temp wav");
    let state_guard = state.lock();
    let track = state_guard.tracks.get("track").expect("track").lock();
    assert_eq!(track.level(), -3.0);
    assert_eq!(track.balance(), 0.4);
    assert!(!track.muted());
    assert!(
        !track
            .offline_random_access
            .load(std::sync::atomic::Ordering::Relaxed),
        "a finished bounce must hand the track back to real-time clip reads"
    );
}

#[cfg(feature = "audio")]
#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[cfg_attr(
    all(
        miri,
        not(any(target_os = "freebsd", target_os = "windows", target_os = "macos"))
    ),
    ignore = "Offline bounce test uses statx and unlink, which Miri isolation does not support"
)]
#[tokio::test]
async fn process_offline_bounce_reads_foreign_rate_compressed_clip() {
    use crate::audio::clip::AudioClip;
    use crate::audio_codec::{AudioDither, AudioEncodeFormat, encode_audio_to_file};

    let source = unique_temp_wav("offline_flac_source").with_extension("flac");
    let source_samples: Vec<f32> = (0..44_100)
        .map(|i| 0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 44_100.0).sin())
        .collect();
    encode_audio_to_file(
        &source,
        &source_samples,
        1,
        44_100,
        AudioEncodeFormat::Flac(16),
        AudioDither::None,
    )
    .expect("encode source flac");

    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(256);
    let worker = Worker {
        id: 12,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 256, 48_000.0);
    let mut clip = AudioClip::new(source.to_string_lossy().into_owned(), 0, 48_000);
    clip.fade_enabled = false;
    track.audio.push_clip(clip);
    let state = make_state_with_track(track);
    let output = unique_temp_wav("offline_flac_output");
    let job = OfflineBounceWork {
        state: Arc::new(state.lock().snapshot()),
        track_name: "track".to_string(),
        output_path: output.to_string_lossy().to_string(),
        start_sample: 0,
        length_samples: 48_000,
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        automation_lanes: vec![],
        cancel: Arc::new(AtomicBool::new(false)),
        apply_fader: false,
    };

    worker.process_offline_bounce(job).await;
    while let Some(message) = out_rx.recv().await {
        match message {
            Message::OfflineBounceFinished { result: Err(error) } => panic!("{error}"),
            Message::Ready(12) => break,
            _ => {}
        }
    }

    let (samples, channels, sample_rate) =
        crate::audio_codec::decode_audio_to_f32_interleaved_sync(&output)
            .expect("decode bounced wav");
    std::fs::remove_file(&source).expect("remove source flac");
    std::fs::remove_file(&output).expect("remove bounced wav");
    assert_eq!(channels, 1);
    assert_eq!(sample_rate, 48_000);
    assert_eq!(samples.len(), 48_000);
    let body = &samples[4_800..43_200];
    let rms = (body.iter().map(|sample| sample * sample).sum::<f32>() / body.len() as f32).sqrt();
    assert!(rms > 0.2, "bounced tone is too quiet: RMS={rms}");
    let crossings = body
        .windows(2)
        .filter(|pair| pair[0].is_sign_negative() != pair[1].is_sign_negative())
        .count();
    let frequency = crossings as f32 * 48_000.0 / (2.0 * body.len() as f32);
    assert!(
        (frequency - 440.0).abs() < 2.0,
        "bounced clip has the wrong sample rate: {frequency} Hz"
    );
    assert!(
        samples[..256].iter().any(|sample| sample.abs() > 0.01),
        "first offline block was silent while the decoder started"
    );
}
