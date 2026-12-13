#[cfg(feature = "midi")]
use super::*;
#[cfg(feature = "midi")]
use crate::message::{MpeExpressionCurve, MpeExpressionPoint, MpeNoteExpression};
#[cfg(feature = "midi")]
use std::path::PathBuf;

#[cfg(feature = "midi")]
#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn mpe_expression_round_trips_through_midi_file() {
    let sample_rate = 48_000;
    let channel = 1; // MIDI channel 2 (0-indexed)
    let pitch = 60;
    let velocity = 100;
    let note_start = 4_800_usize;
    let note_length = 9_600_usize;

    let events: Vec<(u64, Vec<u8>)> = vec![
        (note_start as u64, vec![0x90 | channel, pitch, velocity]),
        (
            (note_start + 2_400) as u64,
            vec![0xE0 | channel, 0x10, 0x4E],
        ), // pitch bend 10000
        ((note_start + 4_800) as u64, vec![0xD0 | channel, 80]), // pressure
        ((note_start + 7_200) as u64, vec![0xB0 | channel, 74, 60]), // timbre CC74
        (
            (note_start + note_length) as u64,
            vec![0x80 | channel, pitch, 64],
        ),
    ];

    let path = PathBuf::from(format!(
        "{}/maolan_mpe_round_trip_{}.mid",
        std::env::temp_dir().display(),
        std::process::id()
    ));
    Engine::write_midi_file(&path, sample_rate, &events).expect("write midi file");

    let (notes, controllers, _passthrough) =
        Engine::parse_midi_clip_for_edit(&path, sample_rate as f64, 0).expect("parse midi clip");

    assert_eq!(notes.len(), 1, "expected one parsed note");
    assert!(
        controllers.is_empty(),
        "CC74 on active member channel should be attached to note"
    );

    let note = &notes[0];
    assert_eq!(note.start_sample, note_start);
    assert_eq!(note.length_samples, note_length);
    assert_eq!(note.pitch, pitch);
    assert_eq!(note.velocity, velocity);
    assert_eq!(note.channel, channel);

    assert_eq!(
        note.mpe,
        MpeNoteExpression {
            pitch_bend: MpeExpressionCurve {
                points: vec![MpeExpressionPoint {
                    sample_offset: 2_400,
                    value: 10_000,
                }],
            },
            pressure: MpeExpressionCurve {
                points: vec![MpeExpressionPoint {
                    sample_offset: 4_800,
                    value: 80,
                }],
            },
            timbre: MpeExpressionCurve {
                points: vec![MpeExpressionPoint {
                    sample_offset: 7_200,
                    value: 60,
                }],
            },
        }
    );

    let emitted = Engine::midi_events_from_notes_and_controllers(&notes, &controllers);
    let note_on = emitted.iter().find(|(_, d)| {
        d.len() == 3 && d[0] == (0x90 | channel) && d[1] == pitch && d[2] == velocity
    });
    let note_off = emitted
        .iter()
        .find(|(_, d)| d.len() == 3 && d[0] == (0x80 | channel) && d[1] == pitch);
    let pitch_bend = emitted
        .iter()
        .find(|(_, d)| d.len() == 3 && d[0] == (0xE0 | channel));
    let pressure = emitted
        .iter()
        .find(|(_, d)| d.len() == 2 && d[0] == (0xD0 | channel));
    let timbre = emitted
        .iter()
        .find(|(_, d)| d.len() == 3 && d[0] == (0xB0 | channel) && d[1] == 74);

    assert!(note_on.is_some(), "missing note on");
    assert!(note_off.is_some(), "missing note off");
    assert_eq!(
        pitch_bend.map(|(_, d)| d.clone()),
        Some(vec![0xE0 | channel, 0x10, 0x4E]),
        "pitch bend mismatch"
    );
    assert_eq!(
        pressure.map(|(_, d)| d.clone()),
        Some(vec![0xD0 | channel, 80]),
        "pressure mismatch"
    );
    assert_eq!(
        timbre.map(|(_, d)| d.clone()),
        Some(vec![0xB0 | channel, 74, 60]),
        "timbre mismatch"
    );

    std::fs::remove_file(&path).expect("remove temporary test file");
}

#[cfg(feature = "midi")]
#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn midi_edit_reloads_clip_for_playback() {
    let sample_rate = 48_000;
    let path = PathBuf::from(format!(
        "{}/maolan_midi_edit_playback_{}.mid",
        std::env::temp_dir().display(),
        std::process::id()
    ));
    Engine::write_midi_file(
        &path,
        sample_rate,
        &[(0, vec![0x90, 36, 100]), (480, vec![0x80, 36, 64])],
    )
    .expect("write midi file");

    let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
    let mut engine = Engine::new(engine_rx, engine_tx);
    let track = Arc::new(crate::track::Track::new(
        "Drums".to_string(),
        0,
        0,
        1,
        1,
        8,
        f64::from(sample_rate),
    ));
    track.lock().set_disk_monitor(vec![true]);
    track
        .lock()
        .midi
        .push_clip(crate::midi::clip::MIDIClip::new(
            path.to_string_lossy().into_owned(),
            0,
            960,
        ));
    engine
        .state()
        .lock()
        .tracks
        .insert("Drums".to_string(), track.clone());
    track.lock().preload_midi_clip_cache();

    engine
        .apply_midi_edit_action(&Action::InsertMidiNotes {
            track_name: "Drums".to_string(),
            clip_index: 0,
            notes: vec![(
                1,
                crate::message::MidiNoteData {
                    start_sample: 0,
                    length_samples: 480,
                    pitch: 38,
                    velocity: 100,
                    channel: 0,
                    mpe: Default::default(),
                },
            )],
        })
        .expect("insert midi note");

    let events = {
        let mut track = track.lock();
        track.process();
        track.take_hw_midi_out_events()
    };
    std::fs::remove_file(&path).expect("remove temporary test file");

    let note_ons: Vec<u8> = events
        .iter()
        .filter(|event| event.event.data.first() == Some(&0x90))
        .filter_map(|event| event.event.data.get(1).copied())
        .collect();
    assert_eq!(note_ons, vec![36, 38]);
}
