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
async fn track_offline_bounce_queues_when_no_worker_is_ready() {
    let (mut engine, _client_rx) = make_engine_with_client();
    insert_track(
        &mut engine,
        Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
    );

    engine
        .handle_request(Action::TrackOfflineBounce {
            track_name: "track".to_string(),
            output_path: "/tmp/out.wav".to_string(),
            start_sample: 0,
            length_samples: 128,
            automation_lanes: vec![],
            apply_fader: false,
        })
        .await;

    assert!(engine.dispatch.offline_bounce_jobs.is_empty());
    assert_eq!(engine.dispatch.pending_requests.len(), 1);
    assert!(matches!(
        engine.dispatch.pending_requests.front(),
        Some(Action::TrackOfflineBounce { track_name, length_samples, .. })
            if track_name == "track" && *length_samples == 128
    ));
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
async fn track_offline_bounce_returns_missing_track_error() {
    let (mut engine, mut client_rx) = make_engine_with_client();

    engine
        .handle_request(Action::TrackOfflineBounce {
            track_name: "missing".to_string(),
            output_path: "/tmp/out.wav".to_string(),
            start_sample: 0,
            length_samples: 128,
            automation_lanes: vec![],
            apply_fader: false,
        })
        .await;

    match client_rx.recv().await.expect("response") {
        Message::Response(Err(err)) => {
            assert_eq!(err, "Track not found: missing");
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
#[tokio::test]
async fn track_offline_bounce_clears_job_when_worker_send_fails() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    insert_track(
        &mut engine,
        Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
    );
    let (worker_tx, worker_rx) = channel(1);
    drop(worker_rx);
    engine
        .workers
        .push(WorkerData::new(worker_tx, tokio::spawn(async {})));
    engine.dispatch.ready_workers.push(0);

    engine
        .handle_request(Action::TrackOfflineBounce {
            track_name: "track".to_string(),
            output_path: "/tmp/out.wav".to_string(),
            start_sample: 0,
            length_samples: 128,
            automation_lanes: vec![],
            apply_fader: false,
        })
        .await;

    assert!(engine.dispatch.offline_bounce_jobs.is_empty());
    match client_rx.recv().await.expect("response") {
        Message::Response(Err(err)) => {
            assert!(err.contains("Failed to schedule offline bounce"));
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
#[tokio::test]
async fn offline_bounce_waits_for_inline_workers_to_retire() {
    let (mut engine, _client_rx) = make_engine_with_client();
    insert_track(
        &mut engine,
        Track::new("track".into(), 1, 1, 0, 0, 64, 48_000.0),
    );
    let (worker_tx, mut worker_rx) = channel(1);
    engine
        .workers
        .push(WorkerData::new(worker_tx, tokio::spawn(async {})));
    engine.dispatch.ready_workers.push(0);
    engine.rt_inline_enabled = true;
    engine.transport.awaiting_hwfinished = true;
    engine
        .handle_track_offline_bounce(Action::TrackOfflineBounce {
            track_name: "track".into(),
            output_path: "/tmp/out.wav".into(),
            start_sample: 0,
            length_samples: 128,
            automation_lanes: vec![],
            apply_fader: false,
        })
        .await;
    assert!(worker_rx.try_recv().is_err());
    assert_eq!(engine.dispatch.pending_bounce_starts.len(), 1);
    // HWFinished is published only after the late-writer barrier.
    engine.transport.awaiting_hwfinished = false;
    engine.handoff_pending_bounce_starts().await;
    assert!(matches!(
        worker_rx.recv().await,
        Some(Message::ProcessOfflineBounce(_))
    ));
}
