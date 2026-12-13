use super::*;

#[test]
fn parses_clip_commands() {
    let packet = osc_packet_with_args(
        "/clip/add",
        "ssiiiiiiiisss",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("take1".to_string()),
            OscArg::Int(0),
            OscArg::Int(44100),
            OscArg::Int(0),
            OscArg::Int(0),
            OscArg::Int(0),
            OscArg::Int(1),
            OscArg::Int(100),
            OscArg::Int(100),
            OscArg::String("audio".to_string()),
            OscArg::String("".to_string()),
            OscArg::String("".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::AddClip { track_name, name, kind: Kind::Audio, .. }
            if track_name == "drums" && name == "take1"
    ));

    let packet = osc_packet_with_args(
        "/clip/remove",
        "sss",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("audio".to_string()),
            OscArg::String("0,2".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::RemoveClip { track_name, kind: Kind::Audio, clip_indices }
            if track_name == "drums" && clip_indices == vec![0, 2]
    ));

    let packet = osc_packet_with_args(
        "/clip/move",
        "ssisiii",
        &[
            OscArg::String("audio".to_string()),
            OscArg::String("drums".to_string()),
            OscArg::Int(0),
            OscArg::String("bass".to_string()),
            OscArg::Int(88200),
            OscArg::Int(0),
            OscArg::Int(1),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::ClipMove { kind: Kind::Audio, from, to, copy }
            if from.track_name == "drums" && from.clip_index == 0
                && to.track_name == "bass" && to.sample_offset == 88200 && copy
    ));
}

#[test]
fn parses_midi_edit_commands() {
    let json = r#"[{"index":0,"start_sample":0,"length_samples":1000,"pitch":60,"velocity":100,"channel":0}]"#;
    let packet = osc_packet_with_args(
        "/midi/insert_notes",
        "sis",
        &[
            OscArg::String("piano".to_string()),
            OscArg::Int(0),
            OscArg::String(json.to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::InsertMidiNotes { track_name, clip_index, notes }
            if track_name == "piano" && clip_index == 0 && notes.len() == 1
    ));
}
