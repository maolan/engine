use super::*;

#[test]
fn parses_transport_extra_commands() {
    let packet = osc_packet_with_args(
        "/transport/tempo_map",
        "s",
        &[OscArg::String(
            r#"{"tempo_points":[{"sample":0,"bpm":128.0}]}"#.to_string(),
        )],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::SetTempoMap { tempo_points, .. }
            if tempo_points.len() == 1 && (tempo_points[0].bpm - 128.0).abs() < f64::EPSILON
    ));

    assert!(matches!(
        parse_osc_request(&osc_packet("/transport/panic")).unwrap(),
        Action::Panic
    ));
}

#[test]
fn parses_midi_learn_commands() {
    let packet = osc_packet_with_args(
        "/midi_learn/bind_track",
        "sss",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("volume".to_string()),
            OscArg::String(r#"{"device":"X","channel":1,"cc":7}"#.to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackSetMidiLearnBinding { track_name, target, binding }
            if track_name == "drums" && matches!(target, TrackMidiLearnTarget::Volume)
                && binding.is_some()
    ));
}

#[test]
fn parses_device_and_bounce_commands() {
    let json = r#"{"device":"hw:0","sample_rate_hz":48000,"bits":32,"exclusive":false,"period_frames":256,"nperiods":2,"sync_mode":false,"actual_period_frames":256,"input_channels":2,"output_channels":2,"bytes_per_frame":8}"#;
    let packet = osc_packet_with_args(
        "/device/audio_open",
        "s",
        &[OscArg::String(json.to_string())],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::OpenAudioDevice { device, .. } if device == "hw:0"
    ));

    let packet = osc_packet_with_args(
        "/bounce/start",
        "ssiisi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("/tmp/bounce.wav".to_string()),
            OscArg::Int(0),
            OscArg::Int(44100),
            OscArg::String("".to_string()),
            OscArg::Int(1),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackOfflineBounce { track_name, output_path, .. }
            if track_name == "drums" && output_path == "/tmp/bounce.wav"
    ));
}

#[test]
fn rejects_unknown_address() {
    assert!(parse_osc_request(&osc_packet("/unknown")).is_err());
}

#[test]
fn error_packet_contains_reason() {
    let packet = build_error_packet("bad args");
    assert!(packet.starts_with(b"/error\0"));
    // Type tag starts after the padded address (8 bytes).
    assert_eq!(&packet[8..12], b",s\0\0");
    assert!(packet[12..].starts_with(b"bad args"));
}

#[test]
fn parses_session_stop_scene() {
    let packet = osc_packet_with_args("/session/stop_scene", "i", &[OscArg::Int(2)]);
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::Session(crate::message::SessionAction::StopScene {
            scene_index,
            ..
        }) if scene_index == 2
    ));
}

#[test]
fn parses_step_recording() {
    let packet = osc_packet_with_args("/step_recording", "i", &[OscArg::Int(1)]);
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::SetStepRecording(true)
    ));
}

#[test]
fn parses_track_automation_and_midi_cc() {
    let packet = osc_packet_with_args(
        "/track/automation_level",
        "sf",
        &[OscArg::String("drums".to_string()), OscArg::Float(-6.0)],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackAutomationLevel(name, level)
            if name == "drums" && (level - -6.0).abs() < f32::EPSILON
    ));

    let packet = osc_packet_with_args(
        "/track/automation_balance",
        "sf",
        &[OscArg::String("drums".to_string()), OscArg::Float(0.25)],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackAutomationBalance(name, balance)
            if name == "drums" && (balance - 0.25).abs() < f32::EPSILON
    ));

    let packet = osc_packet_with_args(
        "/track/midi_cc",
        "siii",
        &[
            OscArg::String("drums".to_string()),
            OscArg::Int(1),
            OscArg::Int(7),
            OscArg::Int(64),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackMidiCc {
            track_name,
            channel: 1,
            cc: 7,
            value: 64,
        } if track_name == "drums"
    ));
}
