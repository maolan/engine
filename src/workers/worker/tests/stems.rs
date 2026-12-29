use super::*;

fn read_wav_f32_payload(path: &PathBuf) -> Vec<f32> {
    let bytes = std::fs::read(path).expect("read wav stem");
    let mut pos = 12_usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let start = pos + 8;
        if id == b"data" {
            let payload = &bytes[start..(start + size).min(bytes.len())];
            return payload
                .as_chunks::<4>()
                .0
                .iter()
                .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
                .collect();
        }
        pos = start + size + (size & 1);
    }
    panic!("no data chunk in {}", path.display());
}

/// Build a track whose clip audio comes from a pre-populated buffer
/// cache, so the test needs no codec or files on disk.
fn stems_test_track(name: &str, clip_value: f32, level_db: f32) -> Track {
    use crate::audio::clip::AudioClip;
    use crate::track::AudioClipBuffer;
    let frames = 128_usize;
    let mut track = Track::new(name.to_string(), 2, 2, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new(format!("{name}_clip"), 0, frames);
    clip.fade_enabled = false;
    track.audio.push_clip(clip);
    track.insert_audio_clip_buffer_for_test(
        &format!("{name}_clip"),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 2,
            samples: vec![clip_value; frames * 2],
        }),
    );
    track.set_level(level_db);
    track
}

fn stem_output(
    path: &std::path::Path,
    depth: crate::wav_stream::WavBitDepth,
) -> crate::message::OfflineStemOutput {
    crate::message::OfflineStemOutput {
        path: path.to_string_lossy().to_string(),
        format: crate::wav_stream::AudioEncodeFormat::Wav(depth),
        dither: crate::wav_stream::AudioDither::None,
    }
}

#[cfg_attr(
    miri,
    ignore = "Offline mixdown test uses filesystem I/O, which Miri isolation does not support"
)]
#[tokio::test]
async fn process_offline_mixdown_bounce_sums_selected_hardware_outputs() {
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, _out_rx) = channel(32);
    let worker = Worker {
        id: 6,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let track_a = Arc::new(stems_test_track("mix_a", 0.5, 0.0));
    let track_b = Arc::new(stems_test_track("mix_b", 0.5, -6.0));
    let hw_left = Arc::new(crate::audio::io::AudioIO::new(64));
    let hw_right = Arc::new(crate::audio::io::AudioIO::new(64));
    for track in [&track_a, &track_b] {
        crate::audio::io::AudioIO::connect(&track.lock().audio.outs[0], &hw_left);
        crate::audio::io::AudioIO::connect(&track.lock().audio.outs[1], &hw_right);
    }
    let mut state = State::default();
    state.tracks.insert(track_a.name.clone(), track_a);
    state.tracks.insert(track_b.name.clone(), track_b);
    let output = unique_temp_wav("mixdown");
    let job = crate::message::OfflineStemsBounceWork {
        state: Arc::new(state.lock().snapshot()),
        stems: vec![crate::message::OfflineBounceStem {
            track_name: crate::message::MIXDOWN_BOUNCE_TRACK_KEY.to_string(),
            start_sample: 0,
            length_samples: 128,
            sample_rate: 48_000,
            limiter_ceiling: None,
            automation_lanes: vec![],
            apply_fader: true,
            outputs: vec![stem_output(
                &output,
                crate::wav_stream::WavBitDepth::Float32,
            )],
        }],
        mixdown_hw_out_ports: Some(vec![0, 1]),
        hw_outputs: vec![hw_left, hw_right],
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        cancel: Arc::new(AtomicBool::new(false)),
    };
    worker.process_offline_stems_bounce(job).await;
    let samples = read_wav_f32_payload(&output);
    let expected = 0.5 + 10.0_f32.powf(-6.0 / 20.0) * 0.5;
    assert_eq!(samples.len(), 128 * 2);
    assert!(
        samples
            .iter()
            .all(|sample| (sample - expected).abs() < 1.0e-5)
    );
    let _ = std::fs::remove_file(output);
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
    ignore = "Offline bounce test uses statx and unlink, which Miri isolation does not support"
)]
#[tokio::test]
async fn process_offline_stems_bounce_captures_every_track_in_one_pass() {
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(32);
    let worker = Worker {
        id: 6,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let track_a = stems_test_track("stem_a", 0.5, 0.0);
    let track_b = stems_test_track("stem_b", 0.5, -6.0);
    let mut state = State::default();
    state.tracks.insert(track_a.name.clone(), Arc::new(track_a));
    state.tracks.insert(track_b.name.clone(), Arc::new(track_b));
    let output_a = unique_temp_wav("stems_a");
    let output_b = unique_temp_wav("stems_b");
    let job = crate::message::OfflineStemsBounceWork {
        state: Arc::new(state.lock().snapshot()),
        stems: vec![
            crate::message::OfflineBounceStem {
                track_name: "stem_a".to_string(),
                start_sample: 0,
                length_samples: 128,
                sample_rate: 48_000,
                limiter_ceiling: None,
                automation_lanes: vec![],
                apply_fader: true,
                outputs: vec![stem_output(
                    &output_a,
                    crate::wav_stream::WavBitDepth::Float32,
                )],
            },
            crate::message::OfflineBounceStem {
                track_name: "stem_b".to_string(),
                start_sample: 0,
                length_samples: 96,
                sample_rate: 48_000,
                limiter_ceiling: None,
                automation_lanes: vec![],
                apply_fader: true,
                outputs: vec![stem_output(
                    &output_b,
                    crate::wav_stream::WavBitDepth::Float32,
                )],
            },
        ],
        mixdown_hw_out_ports: None,
        hw_outputs: vec![],
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        cancel: Arc::new(AtomicBool::new(false)),
    };

    let finished = AtomicBool::new(false);
    tokio::join!(
        biased;
        async {
            worker.process_offline_stems_bounce(job).await;
            finished.store(true, std::sync::atomic::Ordering::Relaxed);
        },
        async {
            let mut saw_progress = false;
            let mut saw_complete = false;
            while let Some(message) = out_rx.recv().await {
                match message {
                    Message::OfflineBounceFinished {
                        result: Ok(Action::StemsOfflineBounceProgress { .. }),
                    } => {
                        assert!(
                            !finished.load(std::sync::atomic::Ordering::Relaxed),
                            "progress must reach consumers before the bounce finishes"
                        );
                        saw_progress = true;
                    }
                    Message::OfflineBounceFinished {
                        result: Ok(Action::StemsOfflineBounced { stems }),
                    } => {
                        assert_eq!(stems.len(), 2);
                        saw_complete = true;
                    }
                    Message::Ready(6) => break,
                    other => panic!("unexpected message: {other:?}"),
                }
            }
            assert!(saw_progress);
            assert!(saw_complete);
        }
    );

    // The pass runs to the longest stem (128 frames); the shorter stem
    // stops at its own length.
    let samples_a = read_wav_f32_payload(&output_a);
    assert_eq!(samples_a.len(), 128 * 2);
    let expected_a = 0.5_f32;
    for sample in &samples_a {
        assert!(
            (sample - expected_a).abs() < 1.0e-4,
            "stem_a sample {sample} != {expected_a}"
        );
    }
    let samples_b = read_wav_f32_payload(&output_b);
    assert_eq!(samples_b.len(), 96 * 2);
    let expected_b = 0.5 * 10.0_f32.powf(-6.0 / 20.0);
    for sample in &samples_b {
        assert!(
            (sample - expected_b).abs() < 1.0e-4,
            "stem_b sample {sample} != {expected_b}"
        );
    }
    std::fs::remove_file(&output_a).expect("remove stem a");
    std::fs::remove_file(&output_b).expect("remove stem b");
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
async fn process_offline_stems_bounce_resamples_and_converts_bit_depth() {
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(32);
    let worker = Worker {
        id: 9,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let track = stems_test_track("stem_resampled", 0.5, 0.0);
    let mut state = State::default();
    state.tracks.insert(track.name.clone(), Arc::new(track));
    let output = unique_temp_wav("stems_resampled");
    let job = crate::message::OfflineStemsBounceWork {
        state: Arc::new(state.lock().snapshot()),
        stems: vec![crate::message::OfflineBounceStem {
            track_name: "stem_resampled".to_string(),
            start_sample: 0,
            length_samples: 128,
            sample_rate: 24_000,
            limiter_ceiling: None,
            automation_lanes: vec![],
            apply_fader: true,
            outputs: vec![stem_output(&output, crate::wav_stream::WavBitDepth::Int16)],
        }],
        mixdown_hw_out_ports: None,
        hw_outputs: vec![],
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        cancel: Arc::new(AtomicBool::new(false)),
    };

    worker.process_offline_stems_bounce(job).await;

    while let Some(message) = out_rx.recv().await {
        match message {
            Message::OfflineBounceFinished {
                result: Ok(Action::StemsOfflineBounceProgress { .. }),
            } => {}
            Message::OfflineBounceFinished {
                result: Ok(Action::StemsOfflineBounced { .. }),
            } => break,
            other => panic!("unexpected message: {other:?}"),
        }
    }

    let (decoded, channels, rate) =
        crate::audio_codec::decode_audio_to_f32_interleaved_sync(&output)
            .expect("decode resampled stem");
    std::fs::remove_file(&output).expect("remove resampled stem");
    assert_eq!(channels, 2);
    assert_eq!(rate, 24_000);
    // 128 session-rate frames at 48 kHz -> 64 export-rate frames.
    assert_eq!(decoded.len(), 64 * 2);
    let frames: Vec<_> = decoded.as_chunks::<2>().0.iter().collect();
    for frame in &frames[4..frames.len() - 4] {
        for &sample in *frame {
            assert!(
                (sample - 0.5).abs() < 2.0e-2,
                "resampled sample {sample} != 0.5"
            );
        }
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
    ignore = "Offline stems test uses statx, which Miri isolation does not support"
)]
#[tokio::test]
async fn process_offline_stems_bounce_errors_when_track_is_missing() {
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(8);
    let worker = Worker {
        id: 7,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let output = unique_temp_wav("stems_missing");
    let job = crate::message::OfflineStemsBounceWork {
        state: Arc::new(State::default().snapshot()),
        stems: vec![crate::message::OfflineBounceStem {
            track_name: "missing".to_string(),
            start_sample: 0,
            length_samples: 8,
            sample_rate: 48_000,
            limiter_ceiling: None,
            automation_lanes: vec![],
            apply_fader: true,
            outputs: vec![stem_output(
                &output,
                crate::wav_stream::WavBitDepth::Float32,
            )],
        }],
        mixdown_hw_out_ports: None,
        hw_outputs: vec![],
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        cancel: Arc::new(AtomicBool::new(false)),
    };

    worker.process_offline_stems_bounce(job).await;

    match out_rx.recv().await.expect("message") {
        Message::OfflineBounceFinished { result: Err(err) } => {
            assert!(err.contains("Track not found: missing"));
        }
        other => panic!("unexpected message: {other:?}"),
    }
    assert!(matches!(out_rx.recv().await, Some(Message::Ready(7))));
    assert!(!output.exists());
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
async fn process_offline_stems_bounce_cancels_and_restores_track_state() {
    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(8);
    let worker = Worker {
        id: 8,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let track = Track::new("stem_track".to_string(), 1, 2, 0, 0, 4, 48_000.0);
    track.set_level(-9.0);
    track.set_balance(-0.3);
    let state = make_state_with_track(track);
    let output = unique_temp_wav("stems_cancel");
    let job = crate::message::OfflineStemsBounceWork {
        state: Arc::new(state.lock().snapshot()),
        stems: vec![crate::message::OfflineBounceStem {
            track_name: "stem_track".to_string(),
            start_sample: 0,
            length_samples: 8,
            sample_rate: 48_000,
            limiter_ceiling: None,
            automation_lanes: vec![],
            apply_fader: false,
            outputs: vec![stem_output(
                &output,
                crate::wav_stream::WavBitDepth::Float32,
            )],
        }],
        mixdown_hw_out_ports: None,
        hw_outputs: vec![],
        tempo_bpm: 120.0,
        tsig_num: 4,
        tsig_denom: 4,
        cancel: Arc::new(AtomicBool::new(true)),
    };

    worker.process_offline_stems_bounce(job).await;

    match out_rx.recv().await.expect("message") {
        Message::OfflineBounceFinished {
            result: Ok(Action::StemsOfflineBounceCanceled),
        } => {}
        other => panic!("unexpected message: {other:?}"),
    }
    assert!(matches!(out_rx.recv().await, Some(Message::Ready(8))));
    assert!(!output.exists());
    let state_guard = state.lock();
    let track = state_guard.tracks.get("stem_track").expect("track").lock();
    assert_eq!(track.level(), -9.0);
    assert_eq!(track.balance(), -0.3);
}
