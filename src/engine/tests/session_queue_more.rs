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
async fn queue_scene_replaces_previous_queue() {
    let mut engine = engine_with_playing_and_slotted_clip().await;
    for scene_index in [1, 0] {
        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;
    }

    {
        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        // Only the replacement scene's launch remains pending.
        assert_eq!(track.rt.pending_session_launches.len(), 1);
        let launch = &track.rt.pending_session_launches[0];
        assert_eq!(launch.scene_index, 0);
        assert_eq!(launch.launch_at_sample, 1_050);
        assert_eq!(
            track.rt.playing_session_clips[0].stop_at_sample,
            Some(1_050)
        );
    }
    assert_eq!(engine.session.session_scene_queue, Some((0, 1_050)));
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
async fn queue_scene_fire_marks_scene_as_current() {
    let mut engine = engine_with_playing_and_slotted_clip().await;
    engine
        .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
            scene_index: 1,
            launch_quantization: crate::message::LaunchQuantization::Bar,
        }))
        .await;
    assert_eq!(engine.session.session_current_scene, None);

    // Simulate the fire: the pending launch is consumed and the
    // scheduled stop has happened, so nothing references the queue's
    // launch time anymore.
    {
        let state = engine.state_snapshot.load_full();
        let mut track = state.tracks.get("track").expect("track exists").lock();
        track.rt.pending_session_launches.clear();
        track.rt.playing_session_clips[0].stop_at_sample = None;
    }
    engine.transport.session_transport_sample = 1_050;
    engine.publish_session_runtime_reports().await;

    assert_eq!(engine.session.session_scene_queue, None);
    assert_eq!(engine.session.session_current_scene, Some(1));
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
async fn queue_scene_clipless_stop_marked_slot_stops_track() {
    let mut engine = engine_with_playing_and_slotted_clip().await;
    // Scene 1's slot is clipless but stop-marked. The mark action must
    // create the slot so the stop survives without a clip.
    engine
        .handle_request(Action::TrackSetSessionSlot {
            track_name: "track".to_string(),
            scene_index: 1,
            clip_id: None,
        })
        .await;
    engine
        .handle_request(Action::TrackSetSessionSlotStopEnabled {
            track_name: "track".to_string(),
            scene_index: 1,
            enabled: true,
        })
        .await;

    engine
        .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
            scene_index: 1,
            launch_quantization: crate::message::LaunchQuantization::Bar,
        }))
        .await;

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert!(track.rt.pending_session_launches.is_empty());
    assert_eq!(
        track.rt.playing_session_clips[0].stop_at_sample,
        Some(1_050)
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
#[tokio::test]
async fn queue_scene_marker_holds_until_launch_time_when_nothing_scheduled() {
    let mut engine = engine_with_playing_and_slotted_clip().await;
    // Scene 1's slot is unmarked and clipless; the playing scene's slot
    // is play-marked, so the track continues and nothing is scheduled.
    engine
        .handle_request(Action::TrackSetSessionSlot {
            track_name: "track".to_string(),
            scene_index: 1,
            clip_id: None,
        })
        .await;
    engine
        .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
            scene_index: 1,
            launch_quantization: crate::message::LaunchQuantization::Bar,
        }))
        .await;
    assert_eq!(engine.session.session_scene_queue, Some((1, 1_050)));

    // The session transport (1_000) has not reached the launch time:
    // the marker holds and the scene is not current yet.
    engine.publish_session_runtime_reports().await;
    assert_eq!(engine.session.session_scene_queue, Some((1, 1_050)));
    assert_eq!(engine.session.session_current_scene, None);

    // Once the transport passes the launch time, the scene becomes
    // current even though nothing was scheduled.
    engine.transport.session_transport_sample = 1_050;
    engine.session.last_session_report_publish = None;
    engine.publish_session_runtime_reports().await;
    assert_eq!(engine.session.session_scene_queue, None);
    assert_eq!(engine.session.session_current_scene, Some(1));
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
async fn queue_scene_with_nothing_playing_launches_immediately() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
    clip.id = "clip-1".to_string();
    track.audio.push_clip(clip);
    insert_track(&mut engine, track);
    engine
        .handle_request(Action::TrackSetSessionSlot {
            track_name: "track".to_string(),
            scene_index: 0,
            clip_id: Some("clip-1".to_string()),
        })
        .await;
    engine.transport.playing = true;
    engine.transport.session_clip_playback_enabled = true;
    engine.transport.session_transport_sample = 500;

    engine
        .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
            scene_index: 0,
            launch_quantization: crate::message::LaunchQuantization::Bar,
        }))
        .await;

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert_eq!(track.rt.pending_session_launches.len(), 1);
    assert_eq!(track.rt.pending_session_launches[0].launch_at_sample, 500);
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
async fn queue_scene_after_clipless_current_scene_waits_for_snap_length() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
    clip.id = "clip-1".to_string();
    track.audio.push_clip(clip);
    insert_track(&mut engine, track);
    engine
        .handle_request(Action::TrackSetSessionSlot {
            track_name: "track".to_string(),
            scene_index: 1,
            clip_id: Some("clip-1".to_string()),
        })
        .await;

    engine.transport.playing = true;
    engine.transport.session_clip_playback_enabled = true;
    engine.transport.session_transport_sample = 600;
    engine.session.session_current_scene = Some(0);
    engine.session.session_current_scene_start_sample = 500;

    engine
        .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
            scene_index: 1,
            launch_quantization: crate::message::LaunchQuantization::Beat,
        }))
        .await;

    let expected_launch = 500 + 24_000;
    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert_eq!(track.rt.pending_session_launches.len(), 1);
    assert_eq!(
        track.rt.pending_session_launches[0].launch_at_sample,
        expected_launch
    );
    assert_eq!(
        engine.session.session_scene_queue,
        Some((1, expected_launch)),
        "clipless current scene should hold for the selected snap length"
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
#[tokio::test]
async fn queue_scene_current_scene_length_uses_longest_clip_when_longer_than_snap() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut current_clip = AudioClip::new("audio/current.wav".to_string(), 0, 36_000);
    current_clip.id = "clip-current".to_string();
    let mut queued_clip = AudioClip::new("audio/queued.wav".to_string(), 0, 12_000);
    queued_clip.id = "clip-queued".to_string();
    track.audio.push_clip(current_clip);
    track.audio.push_clip(queued_clip);
    insert_track(&mut engine, track);
    for (scene_index, clip_id) in [(0, "clip-current"), (1, "clip-queued")] {
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index,
                clip_id: Some(clip_id.to_string()),
            })
            .await;
    }

    engine.transport.playing = true;
    engine.transport.session_clip_playback_enabled = true;
    engine.transport.session_transport_sample = 10_000;
    engine.session.session_current_scene = Some(0);
    engine.session.session_current_scene_start_sample = 1_000;

    engine
        .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
            scene_index: 1,
            launch_quantization: crate::message::LaunchQuantization::Beat,
        }))
        .await;

    let expected_launch = 1_000 + 36_000;
    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert_eq!(track.rt.pending_session_launches.len(), 1);
    assert_eq!(
        track.rt.pending_session_launches[0].launch_at_sample,
        expected_launch
    );
    assert_eq!(
        engine.session.session_scene_queue,
        Some((1, expected_launch))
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
#[tokio::test]
async fn queued_scene_length_includes_inherited_clip_when_longer_than_scene_clip() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let synth = Track::new("Synth".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut audio_clip = AudioClip::new("audio/synth.wav".to_string(), 0, 48_000);
    audio_clip.id = "audio-clip".to_string();
    synth.audio.push_clip(audio_clip);
    insert_track(&mut engine, synth);

    let midi_track = Track::new("sdfv".to_string(), 0, 0, 1, 1, 64, 48_000.0);
    let midi_clip = MIDIClip {
        id: "midi-clip".to_string(),
        name: "midi/sdfv.mid".to_string(),
        start: 0,
        end: 12_000,
        ..MIDIClip::default()
    };
    midi_track.midi.push_clip(midi_clip);
    insert_track(&mut engine, midi_track);

    engine
        .handle_request(Action::TrackSetSessionSlot {
            track_name: "Synth".to_string(),
            scene_index: 0,
            clip_id: Some("audio-clip".to_string()),
        })
        .await;
    engine
        .handle_request(Action::TrackSetSessionSlot {
            track_name: "sdfv".to_string(),
            scene_index: 1,
            clip_id: Some("midi-clip".to_string()),
        })
        .await;

    engine.transport.playing = true;
    engine.transport.session_clip_playback_enabled = true;
    engine.transport.session_transport_sample = 10_000;
    engine.session.session_current_scene = Some(0);
    engine.session.session_current_scene_start_sample = 0;
    engine.session.session_current_scene_length_samples = 48_000;

    engine
        .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
            scene_index: 1,
            launch_quantization: crate::message::LaunchQuantization::Beat,
        }))
        .await;

    assert_eq!(engine.session.session_scene_queue_length_samples, 48_000);
}
