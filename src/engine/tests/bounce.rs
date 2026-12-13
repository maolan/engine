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
async fn track_offline_bounce_rejects_zero_length_requests() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    insert_track(
        &mut engine,
        Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
    );

    engine
        .handle_request(Action::TrackOfflineBounce {
            track_name: "track".to_string(),
            output_path: "/tmp/out.wav".to_string(),
            start_sample: 0,
            length_samples: 0,
            automation_lanes: vec![],
            apply_fader: false,
        })
        .await;

    match client_rx.recv().await.expect("response") {
        Message::Response(Err(err)) => {
            assert!(err.contains("has no renderable content for offline bounce"));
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
async fn track_offline_bounce_rejects_when_same_track_is_active() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    engine.dispatch.offline_bounce_jobs.insert(
        "other".to_string(),
        OfflineBounceJob {
            cancel: Arc::new(AtomicBool::new(false)),
        },
    );

    engine
        .handle_request(Action::TrackOfflineBounce {
            track_name: "other".to_string(),
            output_path: "/tmp/out.wav".to_string(),
            start_sample: 0,
            length_samples: 128,
            automation_lanes: vec![],
            apply_fader: false,
        })
        .await;

    match client_rx.recv().await.expect("response") {
        Message::Response(Err(err)) => {
            assert!(err.contains("already in progress"));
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
async fn track_offline_bounce_queues_different_track() {
    let (mut engine, _client_rx) = make_engine_with_client();
    insert_track(
        &mut engine,
        Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
    );
    engine.dispatch.offline_bounce_jobs.insert(
        "other".to_string(),
        OfflineBounceJob {
            cancel: Arc::new(AtomicBool::new(false)),
        },
    );
    let (worker_tx, mut worker_rx) = channel(1);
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

    assert!(engine.dispatch.offline_bounce_jobs.contains_key("other"));
    assert_eq!(engine.dispatch.offline_bounce_jobs.len(), 1);
    assert!(worker_rx.try_recv().is_err());
    assert_eq!(engine.dispatch.pending_requests.len(), 1);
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
async fn offline_bounce_queue_starts_only_one_stem_at_a_time() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let mut receivers = Vec::new();
    for (index, name) in ["first", "second", "third"].into_iter().enumerate() {
        insert_track(
            &mut engine,
            Track::new(name.into(), 1, 1, 0, 0, 64, 48_000.0),
        );
        let (tx, rx) = channel(1);
        engine
            .workers
            .push(WorkerData::new(tx, tokio::spawn(async {})));
        engine.dispatch.ready_workers.push(index);
        receivers.push(rx);
        engine
            .dispatch
            .pending_requests
            .push_back(Action::TrackOfflineBounce {
                track_name: name.into(),
                output_path: format!("/tmp/{name}.wav"),
                start_sample: 0,
                length_samples: 128,
                automation_lanes: vec![],
                apply_fader: false,
            });
    }

    for (remaining, name) in [(2, "first"), (1, "second"), (0, "third")] {
        engine.drain_pending_requests_if_idle().await;
        assert_eq!(engine.dispatch.offline_bounce_jobs.len(), 1);
        assert!(engine.dispatch.offline_bounce_jobs.contains_key(name));
        assert_eq!(engine.dispatch.pending_requests.len(), remaining);
        let (worker, _) = engine.dispatch.bounce_worker_tracks.iter().next().unwrap();
        let worker = *worker;
        assert!(
            matches!(receivers[worker].try_recv(), Ok(Message::ProcessOfflineBounce(job)) if job.track_name == name)
        );
        for rx in &mut receivers {
            assert!(rx.try_recv().is_err());
        }
        // Repeated dispatcher wakeups must leave later stems queued.
        engine.drain_pending_requests_if_idle().await;
        assert_eq!(engine.dispatch.pending_requests.len(), remaining);
        engine.dispatch.bounce_worker_tracks.remove(&worker);
        engine.dispatch.offline_bounce_jobs.remove(name);
        engine.push_ready_worker(worker);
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
async fn offline_bounce_queue_without_ready_worker_returns() {
    let (mut engine, _client_rx) = make_engine_with_client();
    insert_track(
        &mut engine,
        Track::new("track".into(), 1, 1, 0, 0, 64, 48_000.0),
    );
    engine
        .dispatch
        .pending_requests
        .push_back(Action::TrackOfflineBounce {
            track_name: "track".into(),
            output_path: "/tmp/queued.wav".into(),
            start_sample: 0,
            length_samples: 128,
            automation_lanes: vec![],
            apply_fader: false,
        });
    engine.drain_pending_requests_if_idle().await;
    assert_eq!(engine.dispatch.pending_requests.len(), 1);
    assert!(engine.dispatch.offline_bounce_jobs.is_empty());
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
async fn reject_if_track_frozen_sends_error_and_blocks_operation() {
    let (mut engine, mut client_rx) = make_engine_with_client();
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track.set_frozen(true);
    insert_track(&mut engine, track);

    let rejected = engine
        .reject_if_track_frozen("track", "arming/disarming")
        .await;

    assert!(rejected);
    match client_rx.recv().await.expect("response") {
        Message::Response(Err(err)) => {
            assert_eq!(err, "Track 'track' is frozen; arming/disarming is blocked");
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
async fn dispatcher_track_mutations_publish_state_snapshot() {
    let (mut engine, _client_rx) = make_engine_with_client();
    insert_track(
        &mut engine,
        Track::new("snap".to_string(), 1, 1, 0, 0, 64, 48_000.0),
    );
    engine.publish_state_snapshot();

    let snapshot = engine.state_snapshot.load_full();
    assert!(snapshot.tracks.contains_key("snap"));

    engine
        .handle_request(Action::TrackToggleArm("snap".to_string()))
        .await;

    let snapshot = engine.state_snapshot.load_full();
    assert!(snapshot.tracks.get("snap").unwrap().lock().armed());

    engine
        .handle_request(Action::RemoveTrack("snap".to_string()))
        .await;

    let snapshot = engine.state_snapshot.load_full();
    assert!(!snapshot.tracks.contains_key("snap"));
}
