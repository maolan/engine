use super::*;

#[test]
fn parses_basic_transport_messages() {
    assert!(matches!(
        parse_osc_request(&osc_packet("/transport/play")).unwrap(),
        Action::Play
    ));
    assert!(matches!(
        parse_osc_request(&osc_packet("/transport/pause")).unwrap(),
        Action::Pause
    ));
    assert!(matches!(
        parse_osc_request(&osc_packet("/transport/stop")).unwrap(),
        Action::Stop
    ));
    assert!(matches!(
        parse_osc_request(&osc_packet("/transport/start")).unwrap(),
        Action::TransportPosition(0)
    ));
    assert!(matches!(
        parse_osc_request(&osc_packet("/transport/end")).unwrap(),
        Action::JumpToEnd
    ));
}

#[test]
fn keeps_compatibility_transport_jump_aliases() {
    assert!(matches!(
        parse_osc_request(&osc_packet("/transport/jump_to_start")).unwrap(),
        Action::TransportPosition(0)
    ));
    assert!(matches!(
        parse_osc_request(&osc_packet("/transport/jump_to_end")).unwrap(),
        Action::JumpToEnd
    ));
}

#[test]
fn rejects_removed_short_aliases() {
    assert!(parse_osc_request(&osc_packet("/start")).is_err());
    assert!(parse_osc_request(&osc_packet("/stop")).is_err());
    assert!(parse_osc_request(&osc_packet("/pause")).is_err());
    assert!(parse_osc_request(&osc_packet("/jump_to_start")).is_err());
    assert!(parse_osc_request(&osc_packet("/jump_to_end")).is_err());
}

#[test]
fn parses_session_messages() {
    let packet = osc_packet_with_args(
        "/session/launch",
        "si",
        &[OscArg::String("kick".to_string()), OscArg::Int(2)],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::Session(crate::message::SessionAction::LaunchClip {
            track_name,
            scene_index,
            clip_id,
            ..
        }) if track_name == "kick" && scene_index == 2 && clip_id.is_empty()
    ));

    let packet = osc_packet_with_args(
        "/session/stop",
        "si",
        &[OscArg::String("snare".to_string()), OscArg::Int(1)],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::Session(crate::message::SessionAction::StopClip {
            track_name,
            scene_index,
            ..
        }) if track_name == "snare" && scene_index == 1
    ));

    let packet = osc_packet_with_args("/session/scene", "i", &[OscArg::Int(3)]);
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::Session(crate::message::SessionAction::LaunchScene {
            scene_index,
            ..
        }) if scene_index == 3
    ));

    assert!(matches!(
        parse_osc_request(&osc_packet("/session/stopall")).unwrap(),
        Action::Session(crate::message::SessionAction::StopAllClips)
    ));
}

#[test]
fn parses_transport_position() {
    let packet = osc_packet_with_args("/transport/position", "i", &[OscArg::Int(44100)]);
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TransportPosition(44100)
    ));
}

#[test]
fn parses_transport_record() {
    let packet = osc_packet_with_args("/transport/record", "i", &[OscArg::Int(1)]);
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::SetRecordEnabled(true)
    ));
}

#[test]
fn parses_transport_tempo_and_time_signature() {
    let packet = osc_packet_with_args("/transport/tempo", "f", &[OscArg::Float(128.5)]);
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::SetTempo(bpm) if (bpm - 128.5).abs() < f64::EPSILON
    ));

    let packet = osc_packet_with_args(
        "/transport/time_signature",
        "ii",
        &[OscArg::Int(7), OscArg::Int(8)],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::SetTimeSignature {
            numerator: 7,
            denominator: 8
        }
    ));
}

#[test]
fn parses_track_add() {
    let packet = osc_packet_with_args(
        "/track/add",
        "siiiiis",
        &[
            OscArg::String("vox".to_string()),
            OscArg::Int(2),
            OscArg::Int(0),
            OscArg::Int(2),
            OscArg::Int(0),
            OscArg::Int(0),
            OscArg::String("".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::AddTrack {
            name,
            audio_ins: 2,
            midi_ins: 0,
            audio_outs: 2,
            midi_outs: 0,
            folder: false,
            mixosc_addr: None,
        } if name == "vox"
    ));
}
