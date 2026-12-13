use super::*;

#[test]
fn prepare_track_for_freeze_render_neutralizes_level_and_balance() {
    let mut track = Track::new("track".to_string(), 1, 2, 0, 0, 64, 48_000.0);
    track.set_level(-6.0);
    track.set_balance(0.35);

    let (level, balance) = Worker::prepare_track_for_freeze_render(&mut track);

    assert_eq!(level, -6.0);
    assert_eq!(balance, 0.35);
    assert_eq!(track.level(), 0.0);
    assert_eq!(track.balance(), 0.0);

    Worker::restore_track_after_freeze_render(&mut track, level, balance);
    assert_eq!(track.level(), -6.0);
    assert_eq!(track.balance(), 0.35);
}

#[test]
fn freeze_automation_ignores_volume_and_balance_lanes() {
    let mut track = Track::new("track".to_string(), 1, 2, 0, 1, 64, 48_000.0);
    let lanes = vec![
        OfflineAutomationLane {
            target: OfflineAutomationTarget::Volume,
            visible: true,
            points: vec![OfflineAutomationPoint {
                sample: 0,
                value: 0.0,
            }],
        },
        OfflineAutomationLane {
            target: OfflineAutomationTarget::Balance,
            visible: true,
            points: vec![OfflineAutomationPoint {
                sample: 0,
                value: 1.0,
            }],
        },
        OfflineAutomationLane {
            target: OfflineAutomationTarget::MidiCc { channel: 0, cc: 7 },
            visible: true,
            points: vec![OfflineAutomationPoint {
                sample: 0,
                value: 1.0,
            }],
        },
    ];

    Worker::apply_freeze_automation_at_sample(&mut track, 0, &lanes);

    assert_eq!(track.level(), 0.0);
    assert_eq!(track.balance(), 0.0);
    assert_eq!(track.rt.pending_automation_midi_events.len(), 1);
    assert_eq!(
        track.rt.pending_automation_midi_events[0].data,
        vec![0xB0, 7, 127]
    );
}

#[test]
fn automation_lane_value_at_interpolates_between_points() {
    let lane = OfflineAutomationLane {
        target: OfflineAutomationTarget::Volume,
        visible: true,
        points: vec![
            OfflineAutomationPoint {
                sample: 10,
                value: 0.25,
            },
            OfflineAutomationPoint {
                sample: 20,
                value: 0.75,
            },
        ],
    };
    let value = lane.value_at(15).expect("value");

    assert!((value - 0.5).abs() < 1.0e-6);
}

#[test]
fn freeze_automation_applies_interpolated_midi_cc_lane() {
    let mut track = Track::new("track".to_string(), 1, 1, 0, 1, 64, 48_000.0);
    let lanes = vec![OfflineAutomationLane {
        target: OfflineAutomationTarget::MidiCc { channel: 0, cc: 7 },
        visible: true,
        points: vec![
            OfflineAutomationPoint {
                sample: 0,
                value: 0.0,
            },
            OfflineAutomationPoint {
                sample: 10,
                value: 1.0,
            },
        ],
    }];

    Worker::apply_freeze_automation_at_sample(&mut track, 5, &lanes);
    assert_eq!(track.rt.pending_automation_midi_events.len(), 1);
    assert_eq!(track.rt.pending_automation_midi_events[0].data[2], 64);

    track.rt.pending_automation_midi_events.clear();
    Worker::apply_freeze_automation_at_sample(&mut track, 2, &lanes);
    assert_eq!(track.rt.pending_automation_midi_events.len(), 1);
    assert_eq!(track.rt.pending_automation_midi_events[0].data[2], 25);
}
