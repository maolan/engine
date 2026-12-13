use super::*;

#[test]
fn parses_extra_query_addresses() {
    assert!(matches!(
        parse_osc_request(&osc_packet("/query/clap_plugins_with_capabilities")).unwrap(),
        Action::ListClapPluginsWithCapabilities
    ));

    let packet = osc_packet_with_args(
        "/query/clap_note_names",
        "s",
        &[OscArg::String("drums".to_string())],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackGetClapNoteNames { track_name } if track_name == "drums"
    ));

    let packet = osc_packet_with_args(
        "/query/vst3_graph",
        "s",
        &[OscArg::String("drums".to_string())],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackGetVst3Graph { track_name } if track_name == "drums"
    ));

    assert!(matches!(
        parse_osc_request(&osc_packet("/query/diagnostics")).unwrap(),
        Action::RequestSessionDiagnostics
    ));

    assert!(matches!(
        parse_osc_request(&osc_packet("/query/midi_learn_report")).unwrap(),
        Action::RequestMidiLearnMappingsReport
    ));
}

#[cfg(all(unix, feature = "plugins"))]
#[test]
fn parses_lv2_midnam_query() {
    let packet = osc_packet_with_args(
        "/query/lv2_midnam",
        "s",
        &[OscArg::String("drums".to_string())],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackGetLv2Midnam { track_name } if track_name == "drums"
    ));
}

#[test]
fn parses_automation_set_lanes() {
    let packet = osc_packet_with_args(
        "/automation/set_lanes",
        "sss",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("latch".to_string()),
            OscArg::String(r#"[]"#.to_string()),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::SetTrackAutomationLanes { track_name, mode, .. }
            if track_name == "drums" && mode == TrackAutomationMode::Latch
    ));
}
