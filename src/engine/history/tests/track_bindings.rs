use super::*;

#[test]
fn move_to_empty_track_can_be_undone() {
    let source = Track::new("src".into(), 1, 1, 0, 0, 64, 48_000.0);
    source
        .audio
        .push_clip(AudioClip::new("clip.wav".into(), 20, 40));
    let mut state = make_state_with_track(source);
    let dest = Track::new("dst".into(), 1, 1, 0, 0, 64, 48_000.0);
    state.tracks.insert(dest.name.clone(), Arc::new(dest));
    let actions = create_inverse_actions(
        &Action::ClipMove {
            kind: Kind::Audio,
            from: ClipMoveFrom {
                track_name: "src".into(),
                clip_index: 0,
            },
            to: ClipMoveTo {
                track_name: "dst".into(),
                sample_offset: 80,
                input_channel: 0,
            },
            copy: false,
        },
        &state,
    )
    .expect("undo for first clip on destination");
    assert!(matches!(&actions[0], Action::ClipMove { from, to, .. }
            if from.track_name == "dst" && from.clip_index == 0 && to.track_name == "src" && to.sample_offset == 20));
}

#[cfg(feature = "plugins")]
#[cfg_attr(
    miri,
    ignore = "plugin host integration requires child processes and OS facilities unavailable under Miri"
)]
#[test]
fn clap_parameter_inverse_uses_cached_pre_edit_value() {
    let root = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .to_path_buf();
    let host = root.join("maolan/target/debug/maolan-plugin-host");
    let plugin = root.join("plugins/target/debug/libmaolan_plugins.so");
    if !host.exists() || !plugin.exists() {
        return;
    }
    let processor = Arc::new(
        crate::clap_proc::ClapProcessor::new(
            48_000.0,
            256,
            &format!("{}::rs.maolan.equalizer", plugin.display()),
            2,
            2,
            host,
            "test",
        )
        .expect("EQ processor"),
    );
    let parameter = processor
        .parameter_infos()
        .into_iter()
        .next()
        .expect("EQ parameter");
    let previous = processor
        .parameter_value(parameter.id)
        .expect("cached value");
    let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 256, 48_000.0);
    track
        .clap_plugins
        .push(crate::track::ClapInstance::new(7, processor));
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::TrackSetClapParameter {
            track_name: "t".to_string(),
            instance_id: 7,
            param_id: parameter.id,
            value: parameter.max_value,
        },
        &state,
    )
    .expect("CLAP parameter inverse");

    assert!(matches!(
        inverse,
        Action::TrackSetClapParameter {
            track_name,
            instance_id: 7,
            param_id,
            value,
        } if track_name == "t" && param_id == parameter.id && value == previous
    ));
}

#[test]
fn create_inverse_action_for_same_track_clip_move_reverses_last_destination_clip() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut original = AudioClip::new("clip.wav".to_string(), 20, 40);
    original.input_channel = 2;
    let moved = AudioClip::new("moved.wav".to_string(), 80, 32);
    track.audio.push_clip(original);
    track.audio.push_clip(moved);
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::ClipMove {
            kind: Kind::Audio,
            from: ClipMoveFrom {
                track_name: "t".to_string(),
                clip_index: 0,
            },
            to: ClipMoveTo {
                track_name: "t".to_string(),
                sample_offset: 80,
                input_channel: 1,
            },
            copy: false,
        },
        &state,
    )
    .expect("inverse action");

    match inverse {
        Action::ClipMove {
            kind,
            from,
            to,
            copy,
        } => {
            assert_eq!(kind, Kind::Audio);
            assert_eq!(from.track_name, "t");
            assert_eq!(from.clip_index, 1);
            assert_eq!(to.track_name, "t");
            assert_eq!(to.sample_offset, 20);
            assert_eq!(to.input_channel, 2);
            assert!(!copy);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[test]
fn create_inverse_action_for_track_midi_binding_restores_previous_binding() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track.midi_learn.volume = Some(binding(7));
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::TrackSetMidiLearnBinding {
            track_name: "t".to_string(),
            target: TrackMidiLearnTarget::Volume,
            binding: Some(binding(9)),
        },
        &state,
    )
    .unwrap();

    match inverse {
        Action::TrackSetMidiLearnBinding {
            track_name,
            target,
            binding,
        } => {
            assert_eq!(track_name, "t");
            assert_eq!(target, TrackMidiLearnTarget::Volume);
            assert_eq!(binding.unwrap().cc, 7);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[cfg(feature = "plugins")]
#[test]
fn create_inverse_action_for_vst3_load_uses_next_runtime_instance_id() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track.next_vst3_instance_id.store(42, Ordering::Relaxed);
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::TrackLoadVst3Plugin {
            track_name: "t".to_string(),
            plugin_id: "/tmp/test.vst3".to_string(),
            instance_id: None,
        },
        &state,
    )
    .unwrap();

    match inverse {
        #[cfg(feature = "plugins")]
        Action::TrackUnloadVst3PluginInstance {
            track_name,
            instance_id,
        } => {
            assert_eq!(track_name, "t");
            assert_eq!(instance_id, 42);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[cfg(all(unix, feature = "plugins"))]
#[test]
fn create_inverse_action_for_lv2_load_uses_next_runtime_instance_id() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track.next_lv2_instance_id.store(5, Ordering::Relaxed);
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::TrackLoadLv2Plugin {
            track_name: "t".to_string(),
            plugin_uri: "urn:test".to_string(),
            instance_id: None,
        },
        &state,
    )
    .unwrap();

    match inverse {
        Action::TrackUnloadLv2PluginInstance {
            track_name,
            instance_id,
        } => {
            assert_eq!(track_name, "t");
            assert_eq!(instance_id, 5);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[test]
fn create_inverse_actions_for_clear_all_midi_learn_bindings_restores_only_existing_bindings() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track.midi_learn.volume = Some(binding(7));
    track.midi_learn.disk_monitor = Some(binding(64));
    let state = make_state_with_track(track);

    let inverses = create_inverse_actions(&Action::ClearAllMidiLearnBindings, &state).unwrap();

    assert_eq!(inverses.len(), 2);
    assert!(inverses.iter().any(|action| {
        matches!(
            action,
            Action::TrackSetMidiLearnBinding {
                target: TrackMidiLearnTarget::Volume,
                binding: Some(MidiLearnBinding { cc: 7, .. }),
                ..
            }
        )
    }));
    assert!(inverses.iter().any(|action| {
        matches!(
            action,
            Action::TrackSetMidiLearnBinding {
                target: TrackMidiLearnTarget::DiskMonitor,
                binding: Some(MidiLearnBinding { cc: 64, .. }),
                ..
            }
        )
    }));
}

#[test]
fn create_inverse_actions_for_remove_track_restores_io_flags_and_bindings() {
    let mut track = Track::new("t".to_string(), 1, 1, 1, 1, 64, 48_000.0);
    track.set_level(-3.0);
    track.set_balance(0.25);
    track.armed.store(true, Ordering::Relaxed);
    track.set_muted(true);
    track.soloed.store(true, Ordering::Relaxed);
    track.set_input_monitor(vec![true]);
    track.set_disk_monitor(vec![false]);
    track.midi_learn.volume = Some(binding(10));
    track.audio.ins.push(Arc::new(AudioIO::new(64)));
    track.audio.outs.push(Arc::new(AudioIO::new(64)));
    let state = make_state_with_track(track);

    let inverses = create_inverse_actions(&Action::RemoveTrack("t".to_string()), &state).unwrap();

    assert!(matches!(
        inverses.first(),
        Some(Action::AddTrack {
            name,
            audio_ins: 1,
            audio_outs: 1,
            midi_ins: 1,
            midi_outs: 1,
            folder: false,
            mixosc_addr: None,
        }) if name == "t"
    ));
    assert!(
        inverses
            .iter()
            .any(|action| matches!(action, Action::TrackAddAudioInput(name) if name == "t"))
    );
    assert!(
        inverses
            .iter()
            .any(|action| matches!(action, Action::TrackAddAudioOutput(name) if name == "t"))
    );
    assert!(
            inverses.iter().any(
                |action| matches!(action, Action::TrackToggleInputMonitor { track_name, .. } if track_name == "t")
            )
        );
    assert!(
            inverses.iter().any(
                |action| matches!(action, Action::TrackToggleDiskMonitor { track_name, .. } if track_name == "t")
            )
        );
    assert!(inverses.iter().any(|action| {
        matches!(
            action,
            Action::TrackSetMidiLearnBinding {
                target: TrackMidiLearnTarget::Volume,
                binding: Some(MidiLearnBinding { cc: 10, .. }),
                ..
            }
        )
    }));
}

#[test]
fn create_inverse_actions_for_remove_track_omits_internal_passthrough() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track.ensure_default_audio_passthrough();
    track.ensure_default_midi_passthrough();
    let state = make_state_with_track(track);

    let inverses = create_inverse_actions(&Action::RemoveTrack("t".to_string()), &state).unwrap();

    assert!(
        !inverses.iter().any(|action| matches!(
            action,
            Action::Connect {
                from_track,
                to_track,
                ..
            } if from_track == to_track
        )),
        "internal passthrough should not be captured as a track-to-track Connect action"
    );
}

#[test]
fn create_inverse_actions_for_remove_folder_track_restores_parent_and_omits_child_wiring() {
    let mut state = State::default();
    let folder = Track::new_folder("folder".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let child = Track::new("child".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    state.tracks.insert("folder".to_string(), Arc::new(folder));
    state.tracks.insert("child".to_string(), Arc::new(child));
    {
        let folder_arc = state.tracks.get("folder").unwrap().clone();
        let child_arc = state.tracks.get("child").unwrap().clone();
        child_arc.lock().parent_track = Some("folder".to_string());
        folder_arc.lock().child_tracks.push(child_arc.clone());

        // Simulate the implicit wiring TrackSetParent creates.
        let (folder_in, folder_out) = {
            let folder = folder_arc.lock();
            (folder.audio.ins[0].clone(), folder.audio.outs[0].clone())
        };
        let (child_in, child_out) = {
            let child = child_arc.lock();
            (child.audio.ins[0].clone(), child.audio.outs[0].clone())
        };
        AudioIO::connect(&folder_in, &child_in);
        AudioIO::connect(&child_out, &folder_out);
    }

    let mut inverses =
        create_inverse_actions(&Action::RemoveTrack("folder".to_string()), &state).unwrap();
    inverses
        .extend(create_inverse_actions(&Action::RemoveTrack("child".to_string()), &state).unwrap());

    assert!(
        inverses.iter().any(|action| matches!(
            action,
            Action::TrackSetParent {
                track_name,
                parent_name: Some(parent_name),
            } if track_name == "child" && parent_name == "folder"
        )),
        "inverse should restore the child-to-folder parent relationship"
    );
    assert!(
        !inverses.iter().any(|action| matches!(
            action,
            Action::Connect { from_track, to_track, .. }
            if (from_track == "folder" && to_track == "child")
                || (from_track == "child" && to_track == "folder")
        )),
        "implicit folder-to-child wiring should not be captured as a generic Connect action"
    );
}

#[test]
fn create_inverse_action_for_track_set_session_slot_restores_previous_clip() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track
        .rt
        .session_slots
        .insert(0, crate::track::SessionSlot::new("old-clip".to_string()));
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::TrackSetSessionSlot {
            track_name: "t".to_string(),
            scene_index: 0,
            clip_id: Some("new-clip".to_string()),
        },
        &state,
    )
    .unwrap();

    match inverse {
        Action::TrackSetSessionSlot {
            track_name,
            scene_index,
            clip_id,
        } => {
            assert_eq!(track_name, "t");
            assert_eq!(scene_index, 0);
            assert_eq!(clip_id, Some("old-clip".to_string()));
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[test]
fn create_inverse_action_for_track_set_session_slot_clear_restores_none() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track
        .rt
        .session_slots
        .insert(0, crate::track::SessionSlot::new("old-clip".to_string()));
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::TrackSetSessionSlot {
            track_name: "t".to_string(),
            scene_index: 0,
            clip_id: None,
        },
        &state,
    )
    .unwrap();

    match inverse {
        Action::TrackSetSessionSlot {
            track_name,
            scene_index,
            clip_id,
        } => {
            assert_eq!(track_name, "t");
            assert_eq!(scene_index, 0);
            assert_eq!(clip_id, Some("old-clip".to_string()));
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[test]
fn create_inverse_action_for_track_set_session_slot_play_enabled_restores_previous_flag() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track
        .rt
        .session_slots
        .insert(0, crate::track::SessionSlot::new("clip".to_string()));
    track.rt.session_slots.get_mut(&0).unwrap().play_enabled = false;
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::TrackSetSessionSlotPlayEnabled {
            track_name: "t".to_string(),
            scene_index: 0,
            enabled: true,
        },
        &state,
    )
    .unwrap();

    match inverse {
        Action::TrackSetSessionSlotPlayEnabled {
            track_name,
            scene_index,
            enabled,
        } => {
            assert_eq!(track_name, "t");
            assert_eq!(scene_index, 0);
            assert!(!enabled);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}
