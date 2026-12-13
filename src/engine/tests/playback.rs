#[cfg(feature = "audio")]
use super::*;

#[cfg_attr(
    miri,
    ignore = "test creates temporary audio files, which Miri isolation does not support"
)]
#[cfg(feature = "audio")]
#[tokio::test]
async fn play_stop_play_keeps_clip_output_audible() {
    use crate::audio::clip::AudioClip;
    use crate::audio_codec::write_wav_f32;

    let (engine_tx, engine_rx) = channel(16);
    let mut engine = Engine::new(engine_rx, engine_tx);
    let state = engine.state();
    let (client_tx, mut client_rx) = channel(16);
    engine.clients.push(client_tx);
    engine.init().await;

    let tmp_dir = std::env::temp_dir().join("maolan_play_stop_play_test");
    std::fs::create_dir_all(&tmp_dir).expect("create engine test directory");
    let wav_path = tmp_dir.join("tone.wav");
    let sample_rate = 48_000u32;
    let clip_samples = sample_rate as usize;
    let mut samples = Vec::with_capacity(clip_samples);
    for i in 0..clip_samples {
        let phase = i as f32 / sample_rate as f32 * 2.0 * std::f32::consts::PI * 440.0;
        samples.push(phase.sin() * 0.5);
    }
    write_wav_f32(&wav_path, &samples, 1, sample_rate).expect("write wav");

    let mut track = Track::new("track".to_string(), 1, 1, 0, 0, 1024, sample_rate as f64);
    let mut clip = AudioClip::new(wav_path.to_string_lossy().to_string(), 0, clip_samples);
    clip.fade_enabled = false;
    track.audio.push_clip(clip);
    track.session_base_dir = Some(tmp_dir.clone());
    insert_track(&mut engine, track);

    let _plan_slot = engine.plan_slot.clone();
    let tx = engine.tx.clone();
    let work_handle = tokio::spawn(async move {
        engine.work().await;
    });

    // Wait for the work loop to come up by sending a benign request and
    // awaiting its response with a deadline (event-driven instead of a
    // fixed sleep, so slow CI machines under parallel test load do not
    // race the worker startup).
    tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
        .await
        .unwrap();
    let startup_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match tokio::time::timeout(TokioDuration::from_secs(1), client_rx.recv()).await {
            Ok(Some(_)) => break,
            Ok(None) => panic!("engine client channel closed during startup"),
            Err(_) if Instant::now() >= startup_deadline => {
                panic!("engine did not respond within startup deadline")
            }
            Err(_) => {}
        }
    }

    async fn drain_responses(client_rx: &mut tokio::sync::mpsc::Receiver<Message>, count: usize) {
        for _ in 0..count {
            tokio::time::timeout(TokioDuration::from_secs(2), client_rx.recv())
                .await
                .expect("timed out waiting for engine test message")
                .expect("engine test message channel closed");
        }
    }

    async fn wait_for_audible_track(
        tx: &tokio::sync::mpsc::Sender<Message>,
        client_rx: &mut tokio::sync::mpsc::Receiver<Message>,
        state: &State,
    ) -> Option<f32> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut last_retrigger: Option<Instant> = None;
        while Instant::now() < deadline {
            {
                let state = state.lock();
                let peak = state
                    .tracks
                    .get("track")
                    .map(|t| {
                        t.lock()
                            .output_meter_linear()
                            .into_iter()
                            .fold(0.0_f32, f32::max)
                    })
                    .unwrap_or(0.0);
                if peak > 0.001 {
                    return Some(peak);
                }
            }
            // Without a hardware device the engine runs a single plan
            // cycle per Play request. If the clip's streaming decoder
            // underruns on that first cycle (slow machine or parallel
            // test load), retrigger Play to run another cycle at the
            // same transport position rather than depending on decode
            // timing luck.
            let needs_retrigger = match last_retrigger {
                None => true,
                Some(t) => t.elapsed() >= Duration::from_millis(200),
            };
            if needs_retrigger {
                last_retrigger = Some(Instant::now());
                tx.send(Message::Request(Action::Play))
                    .await
                    .expect("send play request");
            }
            match tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await {
                Ok(Some(_)) | Err(_) => {}
                Ok(None) => panic!("engine test message channel closed"),
            }
            tokio::time::sleep(TokioDuration::from_millis(10)).await;
        }
        None
    }

    tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
        .await
        .unwrap();
    tx.send(Message::Request(Action::Play)).await.unwrap();
    let first_peak = wait_for_audible_track(&tx, &mut client_rx, &state)
        .await
        .unwrap_or(0.0);
    assert!(
        first_peak > 0.001,
        "expected audible output on first play, got {first_peak}"
    );

    tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
        .await
        .unwrap();
    tx.send(Message::Request(Action::Stop)).await.unwrap();
    drain_responses(&mut client_rx, 2).await;

    tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
        .await
        .unwrap();
    tx.send(Message::Request(Action::Play)).await.unwrap();
    let second_peak = wait_for_audible_track(&tx, &mut client_rx, &state)
        .await
        .unwrap_or(0.0);
    assert!(
        second_peak > 0.001,
        "expected audible output on second play after stop, got {second_peak}"
    );

    tx.send(Message::Request(Action::Quit))
        .await
        .expect("send quit request");
    tokio::time::sleep(TokioDuration::from_millis(200)).await;
    work_handle.abort();
    std::fs::remove_dir_all(&tmp_dir).expect("remove temporary test directory");
}
