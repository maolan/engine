use super::*;

#[test]
fn history_record_limits_size_and_clears_redo_on_new_entry() {
    let mut history = History::new(2);
    let a = UndoEntry {
        forward_actions: vec![Action::SetTempo(120.0)],
        inverse_actions: vec![Action::SetTempo(110.0)],
    };
    let b = UndoEntry {
        forward_actions: vec![Action::SetLoopEnabled(true)],
        inverse_actions: vec![Action::SetLoopEnabled(false)],
    };
    let c = UndoEntry {
        forward_actions: vec![Action::SetMetronomeEnabled(true)],
        inverse_actions: vec![Action::SetMetronomeEnabled(false)],
    };

    history.record(a);
    history.record(b.clone());
    history.record(c.clone());

    let undo = history.undo().unwrap();
    assert!(matches!(
        undo.as_slice(),
        [Action::SetMetronomeEnabled(false)]
    ));

    let redo = history.redo().unwrap();
    assert!(matches!(
        redo.as_slice(),
        [Action::SetMetronomeEnabled(true)]
    ));

    history.undo();
    history.record(UndoEntry {
        forward_actions: vec![Action::SetClipPlaybackEnabled(true)],
        inverse_actions: vec![Action::SetClipPlaybackEnabled(false)],
    });

    assert!(history.redo().is_none());
    let undo = history.undo().unwrap();
    assert!(matches!(
        undo.as_slice(),
        [Action::SetClipPlaybackEnabled(false)]
    ));
    let undo = history.undo().unwrap();
    assert!(matches!(undo.as_slice(), [Action::SetLoopEnabled(false)]));
    assert!(history.undo().is_none());
}

#[test]
fn inverse_audio_clip_move_restores_cross_section_fades() {
    let track = Track::new("Synth".to_string(), 1, 1, 0, 0, 128, 48_000.0);
    let mut first = AudioClip::new("first.wav".to_string(), 0, 100);
    first.fade_in_samples = 11;
    first.fade_out_samples = 12;
    let mut second = AudioClip::new("second.wav".to_string(), 150, 250);
    second.fade_in_samples = 21;
    second.fade_out_samples = 22;
    track.audio.push_clip(first);
    track.audio.push_clip(second);
    let state = make_state_with_track(track);

    let actions = create_inverse_actions(
        &Action::ClipMove {
            kind: Kind::Audio,
            from: ClipMoveFrom {
                track_name: "Synth".to_string(),
                clip_index: 0,
            },
            to: ClipMoveTo {
                track_name: "Synth".to_string(),
                sample_offset: 80,
                input_channel: 0,
            },
            copy: false,
        },
        &state,
    )
    .unwrap();

    assert!(matches!(actions[0], Action::ClipMove { .. }));
    assert!(matches!(
        actions[1],
        Action::SetClipFade {
            clip_index: 0,
            fade_in_samples: 21,
            fade_out_samples: 22,
            ..
        }
    ));
    assert!(matches!(
        actions[2],
        Action::SetClipFade {
            clip_index: 1,
            fade_in_samples: 11,
            fade_out_samples: 12,
            ..
        }
    ));
}

#[test]
fn history_clear_removes_pending_undo_and_redo_entries() {
    let mut history = History::new(4);
    history.record(UndoEntry {
        forward_actions: vec![Action::SetTempo(120.0)],
        inverse_actions: vec![Action::SetTempo(100.0)],
    });
    history.record(UndoEntry {
        forward_actions: vec![Action::SetLoopEnabled(true)],
        inverse_actions: vec![Action::SetLoopEnabled(false)],
    });

    assert!(history.undo().is_some());
    assert!(history.redo().is_some());

    history.clear();

    assert!(history.undo().is_none());
    assert!(history.redo().is_none());
}

#[test]
fn history_with_zero_capacity_discards_recorded_entries() {
    let mut history = History::new(0);
    history.record(UndoEntry {
        forward_actions: vec![Action::SetTempo(120.0)],
        inverse_actions: vec![Action::SetTempo(100.0)],
    });

    assert!(history.undo().is_none());
    assert!(history.redo().is_none());
}

#[test]
fn should_record_covers_recent_transport_and_lv2_actions() {
    assert!(should_record(&Action::SetLoopEnabled(true)));
    assert!(should_record(&Action::SetLoopRange(Some((64, 128)))));
    assert!(should_record(&Action::SetPunchEnabled(true)));
    assert!(should_record(&Action::SetPunchRange(Some((32, 96)))));
    assert!(should_record(&Action::SetMetronomeEnabled(true)));
    assert!(!should_record(&Action::SetClipPlaybackEnabled(false)));
    assert!(!should_record(&Action::SetRecordEnabled(true)));
    assert!(should_record(&Action::SetClipBounds {
        track_name: "t".to_string(),
        clip_index: 0,
        kind: Kind::Audio,
        start: 64,
        length: 32,
        offset: 16,
    }));
    #[cfg(feature = "plugins")]
    {
        assert!(should_record(&Action::TrackLoadVst3Plugin {
            track_name: "t".to_string(),
            plugin_id: "/tmp/test.vst3".to_string(),
            instance_id: None,
        }));
    }
    #[cfg(all(unix, feature = "plugins"))]
    {
        assert!(should_record(&Action::TrackLoadLv2Plugin {
            track_name: "t".to_string(),
            plugin_uri: "urn:test".to_string(),
            instance_id: None,
        }));
        assert!(should_record(&Action::TrackSetLv2ControlValue {
            track_name: "t".to_string(),
            instance_id: 0,
            index: 1,
            value: 0.5,
        }));
        assert!(!should_record(&Action::TrackSetLv2PluginState {
            track_name: "t".to_string(),
            instance_id: 0,
            state: vec![],
        }));
    }
    #[cfg(feature = "plugins")]
    {
        assert!(!should_record(&Action::TrackVst3RestoreState {
            track_name: "t".to_string(),
            instance_id: 0,
            state: Vst3PluginState {
                plugin_id: "id".to_string(),
                component_state: vec![],
                controller_state: vec![],
            },
        }));
    }
}

#[cfg(feature = "plugins")]
#[test]
fn overlapping_clap_parameter_gestures_share_one_history_group() {
    let (_tx, rx) = tokio::sync::mpsc::channel(8);
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let mut engine = Engine::new(rx, tx);
    engine.begin_clap_parameter_gesture("Track", 1, 10);
    engine.begin_clap_parameter_gesture("Track", 1, 11);
    let group = engine
        .history_group
        .as_mut()
        .expect("gesture history group");
    group
        .forward_actions
        .extend([Action::SetTempo(120.0), Action::SetLoopEnabled(true)]);
    group
        .inverse_actions
        .extend([Action::SetTempo(110.0), Action::SetLoopEnabled(false)]);

    engine.end_clap_parameter_gesture("Track", 1, 10);
    assert!(engine.history_group.is_some());
    assert!(engine.history.undo().is_none());

    engine.end_clap_parameter_gesture("Track", 1, 11);
    assert!(engine.history_group.is_none());
    let undo = engine.history.undo().expect("grouped undo entry");
    assert_eq!(undo.len(), 2);
}
