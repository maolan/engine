use super::*;

#[test]
fn hardware_input_queue_delivers_to_one_lane_once() {
    let mut track = Track::new("synth".into(), 0, 0, 2, 2, 512, 48_000.0);
    track.set_midi_input_monitor(vec![true, true]);
    let note = crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100]);
    track
        .hardware_midi_input()
        .push((1, std::time::Instant::now(), note.clone()))
        .unwrap();
    let lanes = track.collect_track_input_midi_events();
    assert!(lanes[0].is_empty());
    assert_eq!(lanes[1].len(), 1);
    assert_eq!(lanes[1][0].data, note.data);
    assert!(lanes[1][0].frame < 512);
    assert!(
        track
            .collect_track_input_midi_events()
            .iter()
            .all(Vec::is_empty)
    );
}

#[test]
fn midi_lane_channel_filters_monitored_input() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track.set_midi_input_monitor(vec![true]);
    track.set_midi_lane_channel(0, Some(1));
    track.push_hw_midi_events_to_port(
        0,
        &[
            crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100]),
            crate::midi::io::MidiEvent::new(1, vec![0x91, 61, 101]),
            crate::midi::io::MidiEvent::new(2, vec![0xF8]),
        ],
    );

    let events = track.collect_track_input_midi_events();

    assert_eq!(events.len(), 1);
    assert_eq!(events[0].len(), 2);
    assert_eq!(
        events[0][0],
        crate::midi::io::MidiEvent::new(1, vec![0x91, 61, 101])
    );
    assert_eq!(events[0][1], crate::midi::io::MidiEvent::new(2, vec![0xF8]));
    assert_eq!(track.rt.record_tap_midi_in.len(), 3);
}

#[test]
fn midi_lane_channel_omni_does_not_filter_input() {
    let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
    track.set_midi_input_monitor(vec![true]);
    track.set_midi_lane_channel(0, None);
    track.push_hw_midi_events_to_port(
        0,
        &[
            crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100]),
            crate::midi::io::MidiEvent::new(1, vec![0x91, 61, 101]),
        ],
    );

    let events = track.collect_track_input_midi_events();

    assert_eq!(events.len(), 1);
    assert_eq!(events[0].len(), 2);
}
