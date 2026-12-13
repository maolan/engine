use super::*;

#[test]
fn create_inverse_action_for_add_clip_targets_next_clip_index() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track
        .audio
        .push_clip(AudioClip::new("existing".to_string(), 0, 16));
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::AddClip {
            clip_id: String::new(),
            name: "new".to_string(),
            track_name: "t".to_string(),
            start: 32,
            length: 16,
            offset: 0,
            input_channel: 0,
            muted: false,
            reversed: false,
            groove: None,
            gain_db: 0.0,
            peaks_file: None,
            kind: Kind::Audio,
            fade_enabled: false,
            fade_in_samples: 0,
            fade_out_samples: 0,
            source_name: None,
            source_offset: None,
            source_length: None,
            preview_name: None,
            pitch_correction_points: vec![],
            pitch_correction_frame_likeness: None,
            pitch_correction_inertia_ms: None,
            pitch_correction_formant_compensation: None,
            pitch_correction_detector: Default::default(),
            pitch_correction_mode: Default::default(),
            #[cfg(feature = "plugins")]
            plugin_graph_json: None,
        },
        &state,
    )
    .unwrap();

    match inverse {
        Action::RemoveClip {
            track_name,
            kind,
            clip_indices,
        } => {
            assert_eq!(track_name, "t");
            assert_eq!(kind, Kind::Audio);
            assert_eq!(clip_indices, vec![1]);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[test]
fn create_inverse_action_for_set_clip_bounds_restores_previous_audio_bounds() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new("clip".to_string(), 10, 30);
    clip.offset = 7;
    track.audio.push_clip(clip);
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::SetClipBounds {
            track_name: "t".to_string(),
            clip_index: 0,
            kind: Kind::Audio,
            start: 14,
            length: 22,
            offset: 11,
        },
        &state,
    )
    .expect("inverse action");

    match inverse {
        Action::SetClipBounds {
            track_name,
            clip_index,
            kind,
            start,
            length,
            offset,
        } => {
            assert_eq!(track_name, "t");
            assert_eq!(clip_index, 0);
            assert_eq!(kind, Kind::Audio);
            assert_eq!(start, 10);
            assert_eq!(length, 20);
            assert_eq!(offset, 7);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[test]
fn create_inverse_action_for_set_clip_bounds_restores_previous_midi_bounds() {
    let track = Track::new("t".to_string(), 0, 0, 1, 1, 64, 48_000.0);
    track.midi.push_clip(crate::midi::clip::MIDIClip {
        name: "pattern.mid".to_string(),
        start: 24,
        end: 120,
        offset: 9,
        ..Default::default()
    });
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::SetClipBounds {
            track_name: "t".to_string(),
            clip_index: 0,
            kind: Kind::MIDI,
            start: 32,
            length: 48,
            offset: 4,
        },
        &state,
    )
    .expect("inverse action");

    match inverse {
        Action::SetClipBounds {
            track_name,
            clip_index,
            kind,
            start,
            length,
            offset,
        } => {
            assert_eq!(track_name, "t");
            assert_eq!(clip_index, 0);
            assert_eq!(kind, Kind::MIDI);
            assert_eq!(start, 24);
            assert_eq!(length, 96);
            assert_eq!(offset, 9);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[test]
fn create_inverse_action_for_set_clip_muted_restores_audio_and_midi_flags() {
    let track = Track::new("t".to_string(), 1, 1, 1, 1, 64, 48_000.0);
    let mut audio_clip = AudioClip::new("audio.wav".to_string(), 0, 16);
    audio_clip.muted = true;
    track.audio.push_clip(audio_clip);
    let midi_clip = crate::midi::clip::MIDIClip {
        name: "pattern.mid".to_string(),
        muted: false,
        ..Default::default()
    };
    track.midi.push_clip(midi_clip);
    let state = make_state_with_track(track);

    let audio_inverse = create_inverse_action(
        &Action::SetClipMuted {
            track_name: "t".to_string(),
            clip_index: 0,
            kind: Kind::Audio,
            muted: false,
        },
        &state,
    )
    .expect("audio inverse");
    let midi_inverse = create_inverse_action(
        &Action::SetClipMuted {
            track_name: "t".to_string(),
            clip_index: 0,
            kind: Kind::MIDI,
            muted: true,
        },
        &state,
    )
    .expect("midi inverse");

    assert!(matches!(
        audio_inverse,
        Action::SetClipMuted {
            muted: true,
            kind: Kind::Audio,
            ..
        }
    ));
    assert!(matches!(
        midi_inverse,
        Action::SetClipMuted {
            muted: false,
            kind: Kind::MIDI,
            ..
        }
    ));
}

#[test]
fn create_inverse_action_for_rename_clip_restores_previous_name() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    track
        .audio
        .push_clip(AudioClip::new("before.wav".to_string(), 0, 16));
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::RenameClip {
            track_name: "t".to_string(),
            kind: Kind::Audio,
            clip_index: 0,
            new_name: "after.wav".to_string(),
        },
        &state,
    )
    .expect("inverse action");

    assert!(matches!(
        inverse,
        Action::RenameClip { new_name, kind: Kind::Audio, .. } if new_name == "before.wav"
    ));
}

#[test]
fn create_inverse_action_for_remove_audio_clip_restores_peaks_file() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
    clip.offset = 12;
    clip.input_channel = 0;
    clip.muted = true;
    clip.peaks_file = Some("peaks/clip.json".to_string());
    track.audio.push_clip(clip);
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::RemoveClip {
            track_name: "t".to_string(),
            kind: Kind::Audio,
            clip_indices: vec![0],
        },
        &state,
    )
    .expect("inverse action");

    match inverse {
        Action::AddClip {
            name,
            track_name,
            start,
            length,
            offset,
            input_channel,
            muted,
            peaks_file,
            kind,
            ..
        } => {
            assert_eq!(name, "audio/clip.wav");
            assert_eq!(track_name, "t");
            assert_eq!(start, 48);
            assert_eq!(length, 96);
            assert_eq!(offset, 12);
            assert_eq!(input_channel, 0);
            assert!(muted);
            assert_eq!(peaks_file.as_deref(), Some("peaks/clip.json"));
            assert_eq!(kind, Kind::Audio);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[test]
fn create_inverse_action_for_move_clip_to_unused_restores_clip() {
    let track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
    clip.offset = 12;
    track.audio.push_clip(clip);
    let state = make_state_with_track(track);

    let inverse = create_inverse_action(
        &Action::MoveClipToUnused {
            track_name: "t".to_string(),
            kind: Kind::Audio,
            clip_indices: vec![0],
        },
        &state,
    )
    .expect("inverse action");

    match inverse {
        Action::AddClip {
            name,
            track_name,
            start,
            length,
            offset,
            kind,
            ..
        } => {
            assert_eq!(name, "audio/clip.wav");
            assert_eq!(track_name, "t");
            assert_eq!(start, 48);
            assert_eq!(length, 96);
            assert_eq!(offset, 12);
            assert_eq!(kind, Kind::Audio);
        }
        other => panic!("unexpected inverse action: {other:?}"),
    }
}

#[test]
fn should_record_covers_unused_clip_pool_actions() {
    assert!(should_record(&Action::MoveClipToUnused {
        track_name: "t".to_string(),
        kind: Kind::Audio,
        clip_indices: vec![0],
    }));
    assert!(!should_record(&Action::DeleteUnusedClips {
        clip_ids: vec!["clip-1".to_string()],
    }));
    assert!(!should_record(&Action::SetUnusedClips {
        audio: vec![],
        midi: vec![],
    }));
}
