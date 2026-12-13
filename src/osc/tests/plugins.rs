use super::*;

#[test]
fn parses_plugin_graph_and_parameter_commands() {
    let packet = osc_packet_with_args(
        "/plugin/connect_audio",
        "ssisisi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("track_input".to_string()),
            OscArg::Int(0),
            OscArg::String("clap_0".to_string()),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackConnectPluginAudio { track_name, from_node, from_port, to_node, to_port }
            if track_name == "drums" && from_node == PluginGraphNode::TrackInput
                && from_port == 0 && matches!(to_node, PluginGraphNode::ClapPluginInstance(0))
                && to_port == 0
    ));

    let packet = osc_packet_with_args(
        "/plugin/set_param",
        "ssiif",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap".to_string()),
            OscArg::Int(0),
            OscArg::Int(7),
            OscArg::Float(0.5),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackSetClapParameter { track_name, instance_id, param_id, value }
            if track_name == "drums" && instance_id == 0 && param_id == 7
                && (value - 0.5).abs() < f64::EPSILON
    ));
}

#[cfg(feature = "plugins")]
#[test]
fn parses_track_connectable_commands() {
    let packet = osc_packet_with_args(
        "/track/connect_audio",
        "ssisi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("child:sub".to_string()),
            OscArg::Int(0),
            OscArg::String("track_output".to_string()),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackConnectAudio { track_name, from, from_port, to, to_port }
            if track_name == "drums"
                && from == ConnectableRef::ChildTrack("sub".to_string())
                && from_port == 0
                && to == ConnectableRef::TrackOutput
                && to_port == 0
    ));

    let packet = osc_packet_with_args(
        "/track/disconnect_midi",
        "ssisi",
        &[
            OscArg::String("drums".to_string()),
            OscArg::String("clap_0".to_string()),
            OscArg::Int(0),
            OscArg::String("track_output".to_string()),
            OscArg::Int(0),
        ],
    );
    assert!(matches!(
        parse_osc_request(&packet).unwrap(),
        Action::TrackDisconnectMidi { track_name, from, from_port, to, to_port }
            if track_name == "drums"
                && from == ConnectableRef::ClapPlugin(0)
                && from_port == 0
                && to == ConnectableRef::TrackOutput
                && to_port == 0
    ));
}
