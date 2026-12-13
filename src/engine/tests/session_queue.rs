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
async fn launch_scene_accepts_clip_from_session_pool() {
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
    engine
        .handle_request(Action::MoveClipToUnused {
            track_name: "track".to_string(),
            kind: Kind::Audio,
            clip_indices: vec![0],
        })
        .await;

    engine
        .handle_request(Action::Session(
            crate::message::SessionAction::LaunchScene {
                scene_index: 0,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            },
        ))
        .await;

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert!(track.audio.clips().is_empty());
    assert_eq!(track.rt.pending_session_launches.len(), 1);
    assert_eq!(track.rt.pending_session_launches[0].clip_id, "clip-1");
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
async fn stop_clears_playing_session_clips_and_pending_launches() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
    clip.id = "clip-1".to_string();
    track.audio.push_clip(clip);
    insert_track(&mut engine, track);

    engine
        .handle_request(Action::Session(crate::message::SessionAction::LaunchClip {
            track_name: "track".to_string(),
            scene_index: 0,
            clip_id: "clip-1".to_string(),
            launch_quantization: crate::message::LaunchQuantization::Bar,
            loop_enabled: true,
            loop_start_samples: 0,
            loop_end_samples: 0,
        }))
        .await;
    {
        let state = engine.state.lock();
        let mut track = state.tracks.get("track").expect("track exists").lock();
        track
            .rt
            .playing_session_clips
            .push(crate::track::PlayingSessionClip {
                scene_index: 0,
                clip_id: "clip-1".to_string(),
                kind: Kind::Audio,
                play_position_samples: 4,
                elapsed_samples: 4,
                loop_enabled: true,
                loop_start_samples: 0,
                loop_end_samples: 0,
                stop_at_sample: None,
                active_midi_notes: std::collections::HashSet::new(),
            });
    }

    engine.handle_request(Action::Stop).await;

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert!(track.rt.playing_session_clips.is_empty());
    assert!(track.rt.pending_session_launches.is_empty());
}

/// Shared setup for QueueScene tests: one track with a 200-sample clip
/// playing in scene 0 (at position 150) and a 100-sample clip slotted in
/// scene 1, session transport at 1_000.
#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn queue_scene_launches_when_longest_playing_clip_pass_ends() {
    let mut engine = engine_with_playing_and_slotted_clip().await;

    engine
        .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
            scene_index: 1,
            launch_quantization: crate::message::LaunchQuantization::Bar,
        }))
        .await;

    {
        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        // The 200-sample playing clip is at position 150, so the queued
        // scene fires 50 samples from now and the current clip stops
        // then.
        assert_eq!(track.rt.pending_session_launches.len(), 1);
        let launch = &track.rt.pending_session_launches[0];
        assert_eq!(launch.scene_index, 1);
        assert_eq!(launch.clip_id, "clip-queued");
        assert_eq!(launch.launch_at_sample, 1_050);
        assert_eq!(
            track.rt.playing_session_clips[0].stop_at_sample,
            Some(1_050)
        );
    }
    assert_eq!(engine.session.session_scene_queue, Some((1, 1_050)));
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
async fn queue_scene_unmarked_slot_keeps_previous_clip_when_inheriting_play() {
    let mut engine = engine_with_playing_and_slotted_clip().await;
    // Scene 1 slot is unmarked (neither play nor stop) but has its own
    // clip; scene 0 slot keeps its default play mark. Inheriting play
    // plays the previous scene's clip — the slot's own clip is not
    // launched and the playing clip is not stopped.
    engine
        .handle_request(Action::TrackSetSessionSlotPlayEnabled {
            track_name: "track".to_string(),
            scene_index: 1,
            enabled: false,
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
    assert_eq!(track.rt.playing_session_clips[0].stop_at_sample, None);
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
async fn queue_scene_inherited_play_starts_previous_clip_when_track_silent() {
    let mut engine = engine_with_playing_and_slotted_clip().await;
    // The track is silent but scene 0 was the last current scene and
    // its slot is play-marked; scene 1's slot is unmarked and clipless.
    // Inheriting play starts the previous scene's clip.
    {
        let state = engine.state.lock();
        state
            .tracks
            .get("track")
            .expect("track exists")
            .lock()
            .rt
            .playing_session_clips
            .clear();
    }
    engine.session.session_current_scene = Some(0);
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

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert_eq!(track.rt.pending_session_launches.len(), 1);
    let launch = &track.rt.pending_session_launches[0];
    assert_eq!(launch.clip_id, "clip-playing");
    assert_eq!(launch.scene_index, 0);
    // A current scene marker exists, so the queued scene waits until
    // the current scene boundary even though the track is silent.
    assert_eq!(launch.launch_at_sample, 96_000);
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
async fn queue_scene_unmarked_slot_inherits_stop_from_playing_scene() {
    let mut engine = engine_with_playing_and_slotted_clip().await;
    // Scene 0 slot is marked stop; scene 1 slot is unmarked.
    engine
        .handle_request(Action::TrackSetSessionSlotPlayEnabled {
            track_name: "track".to_string(),
            scene_index: 0,
            enabled: false,
        })
        .await;
    engine
        .handle_request(Action::TrackSetSessionSlotStopEnabled {
            track_name: "track".to_string(),
            scene_index: 0,
            enabled: true,
        })
        .await;
    engine
        .handle_request(Action::TrackSetSessionSlotPlayEnabled {
            track_name: "track".to_string(),
            scene_index: 1,
            enabled: false,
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
async fn queue_scene_unmarked_slot_continues_when_previous_scene_also_unmarked() {
    let mut engine = engine_with_playing_and_slotted_clip().await;
    // Both scenes' slots are unmarked: the track keeps playing whatever
    // it was playing through the scene switch.
    for scene_index in [0, 1] {
        engine
            .handle_request(Action::TrackSetSessionSlotPlayEnabled {
                track_name: "track".to_string(),
                scene_index,
                enabled: false,
            })
            .await;
    }

    engine
        .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
            scene_index: 1,
            launch_quantization: crate::message::LaunchQuantization::Bar,
        }))
        .await;

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert!(track.rt.pending_session_launches.is_empty());
    assert_eq!(track.rt.playing_session_clips[0].stop_at_sample, None);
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
async fn queue_scene_inherited_play_without_clip_keeps_current_clip() {
    let mut engine = engine_with_playing_and_slotted_clip().await;
    // Scene 1's slot is unmarked and has no clip (removed entirely).
    // The previous scene's slot is play-marked, so the inherited
    // behavior is "play" — with no clip of its own, the currently
    // playing clip keeps going instead of the track going silent.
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

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert!(track.rt.pending_session_launches.is_empty());
    assert_eq!(track.rt.playing_session_clips[0].stop_at_sample, None);
}
