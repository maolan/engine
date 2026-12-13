use super::*;

#[test]
fn parses_track_management() {
    let packet = osc_packet_with_args("/track/remove", "s", &[OscArg::String("old".to_string())]);
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::RemoveTrack(name) if name == "old"
    ));

    let packet = osc_packet_with_args(
        "/track/rename",
        "ss",
        &[
            OscArg::String("old".to_string()),
            OscArg::String("new".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::RenameTrack { old_name, new_name } if old_name == "old" && new_name == "new"
    ));

    let packet = osc_packet_with_args(
        "/track/set_parent",
        "ss",
        &[
            OscArg::String("child".to_string()),
            OscArg::String("parent".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackSetParent { track_name, parent_name: Some(parent) }
            if track_name == "child" && parent == "parent"
    ));
}

#[test]
fn parses_track_mixing() {
    let packet = osc_packet_with_args(
        "/track/level",
        "sf",
        &[OscArg::String("drums".to_string()), OscArg::Float(-6.0)],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackLevel(name, level) if name == "drums" && (level - -6.0).abs() < f32::EPSILON
    ));

    let packet = osc_packet_with_args(
        "/track/mute",
        "si",
        &[OscArg::String("drums".to_string()), OscArg::Int(1)],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackToggleMute(name) if name == "drums"
    ));
}

#[test]
fn parses_routing() {
    let packet = osc_packet_with_args(
        "/connect",
        "sisis",
        &[
            OscArg::String("a".to_string()),
            OscArg::Int(0),
            OscArg::String("b".to_string()),
            OscArg::Int(0),
            OscArg::String("audio".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::Connect { from_track, from_port, to_track, to_port, kind }
            if from_track == "a" && from_port == 0 && to_track == "b" && to_port == 0
                && kind == Kind::Audio
    ));

    let packet = osc_packet_with_args(
        "/disconnect",
        "sisis",
        &[
            OscArg::String("a".to_string()),
            OscArg::Int(0),
            OscArg::String("b".to_string()),
            OscArg::Int(0),
            OscArg::String("midi".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::Disconnect { from_track, from_port, to_track, to_port, kind }
            if from_track == "a" && from_port == 0 && to_track == "b" && to_port == 0
                && kind == Kind::MIDI
    ));
}

#[cfg(feature = "plugins")]
#[test]
fn parses_plugin_commands() {
    let packet = osc_packet_with_args(
        "/plugin/load",
        "sss",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::String("rs.maolan.stereo".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackLoadClapPlugin { track_name, plugin_id, instance_id: None }
            if track_name == "drums" && plugin_id == "rs.maolan.stereo"
    ));

    let packet = osc_packet_with_args(
        "/plugin/bypass",
        "ssii",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(3),
            OscArg::Int(1),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackSetPluginBypassed { track_name, instance_id, format, bypassed }
            if track_name == "drums" && instance_id == 3 && format == "clap" && bypassed
    ));
}

#[test]
fn parses_automation_commands() {
    let packet = osc_packet_with_args(
        "/automation/mode",
        "ss",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("touch".to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackAutomationSetMode { track_name, mode: TrackAutomationMode::Touch }
            if track_name == "drums"
    ));

    let packet = osc_packet_with_args(
        "/automation/insert_point",
        "ssif",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("midi_cc_1_7".to_string()),
            OscArg::Int(44100),
            OscArg::Float(64.0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackAutomationInsertPoint { track_name, target, sample, value }
            if track_name == "drums"
                && matches!(target, OfflineAutomationTarget::MidiCc { channel: 0, cc: 7 })
                && sample == 44100
                && (value - 64.0).abs() < f32::EPSILON
    ));
}

#[cfg(feature = "plugins")]
#[test]
fn parses_query_addresses() {
    assert!(matches!(
        parse_osc_request(&osc_packet("/query/tracks")).unwrap(),
        Action::RequestTrackList
    ));
    assert!(matches!(
        parse_osc_request(&osc_packet("/query/transport")).unwrap(),
        Action::RequestTransportState
    ));

    let packet = osc_packet_with_args(
        "/query/plugins",
        "s",
        &[OscArg::String("drums".to_string())],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackGetPluginGraph { track_name, include_state: false }
            if track_name == "drums"
    ));
}
