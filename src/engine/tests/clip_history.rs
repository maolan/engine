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
async fn copied_clip_inherits_groove_and_plugins_but_groove_edits_are_instance_scoped() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new("audio/clip.wav".to_string(), 0, 48_000);
    clip.id = "shared-id".to_string();
    clip.groove = Some(crate::groove::GrooveSettings::default());
    clip.plugin_graph_json = Some(serde_json::json!({
        "plugins": [{"format": "CLAP", "uri": "example.clap"}],
        "connections": []
    }));
    let expected_groove = clip.groove.clone();
    let expected_plugins = clip.plugin_graph_json.clone();
    track.audio.push_clip(clip);
    insert_track(&mut engine, track);

    engine
        .handle_request(Action::ClipMove {
            kind: Kind::Audio,
            from: crate::message::ClipMoveFrom {
                track_name: "track".to_string(),
                clip_index: 0,
            },
            to: crate::message::ClipMoveTo {
                track_name: "track".to_string(),
                sample_offset: 48_000,
                input_channel: 0,
            },
            copy: true,
        })
        .await;

    {
        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        let clips = track.audio.clips();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].id, clips[1].id);
        assert_eq!(clips[1].groove, expected_groove);
        assert_eq!(clips[1].plugin_graph_json, expected_plugins);
    }

    engine
        .handle_request(Action::SetClipGroove {
            track_name: "track".to_string(),
            clip_index: 1,
            kind: Kind::Audio,
            groove: None,
        })
        .await;

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    let clips = track.audio.clips();
    assert_eq!(clips[0].groove, expected_groove);
    assert_eq!(clips[1].groove, None);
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
async fn undo_restores_original_clip_bounds_after_stretch_style_group() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new("audio/original.wav".to_string(), 100, 220);
    clip.offset = 12;
    clip.fade_in_samples = 20;
    clip.fade_out_samples = 30;
    track.audio.push_clip(clip);
    insert_track(&mut engine, track);

    engine.handle_request(Action::BeginHistoryGroup).await;
    engine
        .handle_request(Action::SetClipBounds {
            track_name: "track".to_string(),
            clip_index: 0,
            kind: Kind::Audio,
            start: 120,
            length: 180,
            offset: 0,
        })
        .await;
    engine
        .handle_request(Action::SetClipSourceName {
            track_name: "track".to_string(),
            clip_index: 0,
            kind: Kind::Audio,
            name: "audio/stretched.wav".to_string(),
        })
        .await;
    engine
        .handle_request(Action::SetClipFade {
            track_name: "track".to_string(),
            clip_index: 0,
            kind: Kind::Audio,
            fade_enabled: true,
            fade_in_samples: 12,
            fade_out_samples: 12,
        })
        .await;
    engine.handle_request(Action::EndHistoryGroup).await;

    engine.handle_request(Action::Undo).await;

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    let clips = track.audio.clips();
    let clip = clips.first().expect("clip exists");
    assert_eq!(clip.name, "audio/original.wav");
    assert_eq!(clip.start, 100);
    assert_eq!(clip.end, 220);
    assert_eq!(clip.end.saturating_sub(clip.start), 120);
    assert_eq!(clip.offset, 12);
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
    all(miri, target_os = "linux"),
    ignore = "Audio clip path lookup uses statx, which Miri isolation does not support"
)]
#[tokio::test]
async fn move_clip_to_unused_stores_clip_and_undo_restores_it() {
    let (mut engine, _client_rx) = make_engine_with_client();
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
    clip.id = "clip-1".to_string();
    track.audio.push_clip(clip);
    insert_track(&mut engine, track);
    engine
        .plan_builder
        .rebuild()
        .await
        .expect("initial render plan rebuild");

    engine
        .handle_request(Action::MoveClipToUnused {
            track_name: "track".to_string(),
            kind: Kind::Audio,
            clip_indices: vec![0],
        })
        .await;

    {
        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.audio.clips().is_empty());
        assert_eq!(state.unused_audio_clips.len(), 1);
        assert_eq!(state.unused_audio_clips[0].id, "clip-1");
        assert_eq!(state.unused_audio_clips[0].name, "audio/clip.wav");
    }

    engine.handle_request(Action::Undo).await;

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    let clips = track.audio.clips();
    let clip = clips.first().expect("clip restored");
    assert_eq!(clip.id, "clip-1");
    assert_eq!(clip.name, "audio/clip.wav");
    assert!(state.unused_audio_clips.is_empty());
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
async fn move_clip_to_unused_keeps_slot_referenced_clip_in_session_pool() {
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

    {
        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.audio.clips().is_empty());
        assert_eq!(state.unused_audio_clips.len(), 1);
        // Still referenced by a session slot: playback fallback keeps it.
        assert_eq!(track.rt.session_clip_pool_audio.len(), 1);
        assert_eq!(track.rt.session_clip_pool_audio[0].id, "clip-1");
    }

    engine
        .handle_request(Action::TrackSetSessionSlot {
            track_name: "track".to_string(),
            scene_index: 0,
            clip_id: None,
        })
        .await;

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert!(track.rt.session_clip_pool_audio.is_empty());
    assert_eq!(state.unused_audio_clips.len(), 1);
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
async fn launch_clip_accepts_clip_from_session_pool() {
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

    let state = engine.state.lock();
    let track = state.tracks.get("track").expect("track exists").lock();
    assert!(track.audio.clips().is_empty());
    assert_eq!(track.rt.pending_session_launches.len(), 1);
    assert_eq!(track.rt.pending_session_launches[0].clip_id, "clip-1");
}
