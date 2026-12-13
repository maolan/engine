use super::*;

#[test]
fn stop_all_session_clips_immediate_clears_clips_and_flushes_note_offs() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    track
        .rt
        .playing_session_clips
        .push(crate::track::PlayingSessionClip {
            scene_index: 0,
            clip_id: "clip-1".to_string(),
            kind: Kind::MIDI,
            play_position_samples: 4,
            elapsed_samples: 4,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
            stop_at_sample: None,
            active_midi_notes: std::collections::HashSet::from([(0, 60)]),
        });
    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 1,
        clip_id: "clip-2".to_string(),
        kind: Kind::MIDI,
        launch_at_sample: 16,
        loop_enabled: false,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    track.stop_all_session_clips_immediate();

    assert!(track.rt.playing_session_clips.is_empty());
    assert!(track.rt.pending_session_launches.is_empty());

    // The queued note-off is flushed on the next cycle even though no
    // session clip is active anymore.
    track.process();
    assert!(
        track
            .rt
            .pending_hw_midi_out_events
            .iter()
            .any(|e| e.event.data == vec![0x80, 60, 64])
    );
}

#[test]
fn stop_queues_note_offs_for_arrangement_midi_notes() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;
    track.rt.transport_sample = 8;
    track.midi.push_clip(crate::midi::clip::MIDIClip::new(
        "clip.mid".to_string(),
        0,
        16,
    ));
    track.rt.midi_clip_cache.insert(
        "clip.mid".to_string(),
        Arc::new(vec![(0, vec![0x90, 60, 100]), (12, vec![0x80, 60, 64])]),
    );

    track.stop_all_session_clips_immediate();

    assert_eq!(track.rt.pending_session_midi_note_offs.len(), 1);
    assert_eq!(
        track.rt.pending_session_midi_note_offs[0].data,
        vec![0x80, 60, 64]
    );
    track.process();
    assert!(
        track
            .rt
            .pending_hw_midi_out_events
            .iter()
            .any(|event| event.event.data == vec![0x80, 60, 64])
    );
}

#[test]
fn session_launch_with_missing_clip_is_ignored() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "missing-id".to_string(),
        kind: Kind::Audio,
        launch_at_sample: 0,
        loop_enabled: false,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    track.process();

    assert!(track.rt.playing_session_clips.is_empty());
    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.0);
}

#[test]
fn session_launch_same_scene_replaces_playing_clip() {
    let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
    track.set_input_monitor(vec![false]);
    track.set_disk_monitor(vec![true]);
    track.rt.clip_playback_enabled = true;

    let mut clip1 = AudioClip::new("clip1".to_string(), 1000, 1008);
    clip1.id = "id1".to_string();
    clip1.fade_enabled = false;
    track.audio.push_clip(clip1);

    let mut clip2 = AudioClip::new("clip2".to_string(), 1000, 1008);
    clip2.id = "id2".to_string();
    clip2.fade_enabled = false;
    track.audio.push_clip(clip2);

    track.rt.audio_clip_cache.insert(
        "clip1".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.1; 8],
        }),
    );
    track.rt.audio_clip_cache.insert(
        "clip2".to_string(),
        Arc::new(AudioClipBuffer::Buffered {
            channels: 1,
            samples: vec![0.7; 8],
        }),
    );

    track
        .rt
        .playing_session_clips
        .push(crate::track::PlayingSessionClip {
            scene_index: 0,
            clip_id: "id1".to_string(),
            kind: Kind::Audio,
            play_position_samples: 4,
            elapsed_samples: 4,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
            stop_at_sample: None,
            active_midi_notes: std::collections::HashSet::new(),
        });

    track.schedule_session_launch(crate::track::PendingSessionLaunch {
        scene_index: 0,
        clip_id: "id2".to_string(),
        kind: Kind::Audio,
        launch_at_sample: 0,
        loop_enabled: false,
        loop_start_samples: 0,
        loop_end_samples: 0,
    });

    track.process();

    assert_eq!(track.rt.playing_session_clips.len(), 1);
    assert_eq!(track.rt.playing_session_clips[0].clip_id, "id2");
    let out = track.last_audio_outputs()[0].clone();
    assert_eq!(out[0], 0.7);
}
