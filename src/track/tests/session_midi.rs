use super::*;

#[test]
fn session_midi_launch_plays_referenced_clip() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    let mut clip = crate::midi::clip::MIDIClip::new("session_clip".to_string(), 0, 8);
    clip.id = "clip-1".to_string();
    track.midi.push_clip(clip);

    track.rt.midi_clip_cache.insert(
        "session_clip".to_string(),
        Arc::new(vec![(0, vec![0x90, 60, 100])]),
    );

    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "clip-1".to_string(),
        kind: Kind::MIDI,
        launch_at_sample: 0,
        loop_enabled: false,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    track.process();

    assert!(
        track
            .rt
            .pending_hw_midi_out_events
            .iter()
            .any(|e| e.event.data == vec![0x90, 60, 100])
    );
}

#[test]
fn session_slots_override_source_groove_independently() {
    let groove = crate::groove::GrooveSettings {
        template: Some(Box::new(crate::groove::GrooveTemplate {
            name: "Test".to_string(),
            length_beats: 1.0,
            notes: [0.0, 0.36, 0.5, 0.75]
                .into_iter()
                .map(|time_beats| crate::groove::GrooveNote {
                    time_beats,
                    velocity: 100.0,
                })
                .collect(),
        })),
        ..crate::groove::GrooveSettings::default()
    };
    let make_track = |scene_index, play_position_samples, slot_groove| {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 1024, 48_000.0);
        let mut clip = crate::midi::clip::MIDIClip::new("clip.mid".to_string(), 0, 12_000);
        clip.id = "shared-id".to_string();
        clip.groove = Some(groove.clone());
        track.midi.push_clip(clip);
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(6_000, vec![0x90, 60, 100])]),
        );
        let mut slot = crate::track::SessionSlot::new("shared-id".to_string());
        slot.groove = slot_groove;
        track.rt.session_slots.insert(scene_index, slot);
        track
            .rt
            .playing_session_clips
            .push(crate::track::PlayingSessionClip {
                scene_index,
                clip_id: "shared-id".to_string(),
                kind: Kind::MIDI,
                play_position_samples,
                elapsed_samples: play_position_samples,
                loop_enabled: false,
                loop_start_samples: 0,
                loop_end_samples: 0,
                stop_at_sample: None,
                active_midi_notes: std::collections::HashSet::new(),
            });
        track
    };

    let mut straight = make_track(0, 6_000, None);
    let mut straight_events = vec![Vec::new()];
    straight.mix_session_midi_into_inputs(&mut straight_events, 64);
    assert_eq!(straight_events[0][0].frame, 0);
    assert!(straight.midi.clips()[0].groove.is_some());

    let mut grooved = make_track(1, 8_192, Some(groove.clone()));
    let mut grooved_events = vec![Vec::new()];
    grooved.mix_session_midi_into_inputs(&mut grooved_events, 1024);
    assert_eq!(grooved_events[0][0].frame, 448);
}

#[test]
fn session_midi_stop_emits_note_off_for_active_notes() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    let mut clip = crate::midi::clip::MIDIClip::new("session_clip".to_string(), 0, 16);
    clip.id = "clip-1".to_string();
    track.midi.push_clip(clip);

    track.rt.midi_clip_cache.insert(
        "session_clip".to_string(),
        Arc::new(vec![(0, vec![0x90, 60, 100])]),
    );

    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "clip-1".to_string(),
        kind: Kind::MIDI,
        launch_at_sample: 0,
        loop_enabled: false,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    track.process();
    assert!(
        track
            .rt
            .pending_hw_midi_out_events
            .iter()
            .any(|e| e.event.data == vec![0x90, 60, 100])
    );

    track.rt.transport_sample = 8;
    track.schedule_session_stop(0, 8);
    track.process();

    assert!(
        track
            .rt
            .pending_hw_midi_out_events
            .iter()
            .any(|e| e.event.data == vec![0x80, 60, 64])
    );
}
