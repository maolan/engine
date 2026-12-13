use super::*;

#[test]
fn parses_clap_parameter_edit_gestures() {
    let packet = osc_packet_with_args(
        "/plugin/set_param_at",
        "ssiifi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(0),
            OscArg::Int(7),
            OscArg::Float(0.5),
            OscArg::Int(128),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackSetClapParameterAt { track_name, instance_id, param_id, value, frame }
            if track_name == "drums"
                && instance_id == 0
                && param_id == 7
                && (value - 0.5).abs() < f64::EPSILON
                && frame == 128
    ));

    let packet = osc_packet_with_args(
        "/plugin/begin_param_edit",
        "ssiii",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(0),
            OscArg::Int(7),
            OscArg::Int(64),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackBeginClapParameterEdit { track_name, instance_id, param_id, frame }
            if track_name == "drums" && instance_id == 0 && param_id == 7 && frame == 64
    ));

    let packet = osc_packet_with_args(
        "/plugin/end_param_edit",
        "ssiii",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(0),
            OscArg::Int(7),
            OscArg::Int(192),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackEndClapParameterEdit { track_name, instance_id, param_id, frame }
            if track_name == "drums" && instance_id == 0 && param_id == 7 && frame == 192
    ));

    let packet = osc_packet_with_args(
        "/plugin/snapshot_all_states",
        "s",
        &[OscArg::String("drums".to_string())],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackSnapshotAllClapStates { track_name } if track_name == "drums"
    ));
}

#[cfg(feature = "plugins")]
#[test]
fn parses_clip_vst3_snapshot() {
    let packet = osc_packet_with_args(
        "/clip_plugin/snapshot_state",
        "ssii",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("vst3".to_string()),
            OscArg::Int(2),
            OscArg::Int(1),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::ClipVst3SnapshotState { track_name, clip_idx, instance_id }
            if track_name == "drums" && clip_idx == 2 && instance_id == 1
    ));
}

#[cfg(feature = "plugins")]
#[test]
fn parses_vst3_graph_connections() {
    let packet = osc_packet_with_args(
        "/vst3/connect_audio",
        "ssisi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("track_input".to_string()),
            OscArg::Int(0),
            OscArg::String("vst3_3".to_string()),
            OscArg::Int(1),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackConnectVst3Audio { track_name, from_node, from_port, to_node, to_port }
            if track_name == "drums"
                && from_node == crate::message::Vst3GraphNode::TrackInput
                && from_port == 0
                && to_node == crate::message::Vst3GraphNode::PluginInstance(3)
                && to_port == 1
    ));

    let packet = osc_packet_with_args(
        "/vst3/disconnect_audio",
        "ssisi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("vst3_3".to_string()),
            OscArg::Int(1),
            OscArg::String("track_output".to_string()),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackDisconnectVst3Audio { track_name, from_node, to_node, .. }
            if track_name == "drums"
                && from_node == crate::message::Vst3GraphNode::PluginInstance(3)
                && to_node == crate::message::Vst3GraphNode::TrackOutput
    ));
}
