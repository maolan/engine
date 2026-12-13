use super::*;

#[test]
fn plugin_output_route_reports_only_connected_ports() {
    let mut track = TrackData::new("Synth".to_string(), 2, 2, 0, 0, 256, 48_000.0);
    track.vst3_plugins.push(Vst3Instance::new(
        7,
        Arc::new(crate::vst3_proc::Vst3Processor::new_for_test(2, 2, 256)),
    ));

    track
        .connect_plugin_audio(
            PluginGraphNode::Vst3PluginInstance(7),
            0,
            PluginGraphNode::TrackOutput,
            0,
        )
        .expect("connect first output");

    let plugin_output_routes = track
        .plugin_graph_connections()
        .into_iter()
        .filter(|connection| {
            connection.from_node == PluginGraphNode::Vst3PluginInstance(7)
                && connection.to_node == PluginGraphNode::TrackOutput
        })
        .collect::<Vec<_>>();

    assert_eq!(plugin_output_routes.len(), 1);
    assert_eq!(plugin_output_routes[0].from_port, 0);
    assert_eq!(plugin_output_routes[0].to_port, 0);
}

#[cfg(target_os = "macos")]
#[test]
fn au_plugin_output_route_reports_only_connected_ports() {
    let mut track = TrackData::new("Synth".to_string(), 2, 2, 0, 0, 256, 48_000.0);
    track.au_plugins.push(AuInstance::new(
        7,
        Arc::new(crate::au_proc::AuProcessor::new_for_test(2, 2, 256)),
    ));

    track
        .connect_plugin_audio(
            PluginGraphNode::AuPluginInstance(7),
            0,
            PluginGraphNode::TrackOutput,
            0,
        )
        .expect("connect first output");

    let plugin_output_routes = track
        .plugin_graph_connections()
        .into_iter()
        .filter(|connection| {
            connection.from_node == PluginGraphNode::AuPluginInstance(7)
                && connection.to_node == PluginGraphNode::TrackOutput
        })
        .collect::<Vec<_>>();

    assert_eq!(plugin_output_routes.len(), 1);
    assert_eq!(plugin_output_routes[0].from_port, 0);
    assert_eq!(plugin_output_routes[0].to_port, 0);
}
