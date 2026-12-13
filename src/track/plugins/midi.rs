use super::*;

impl TrackData {
    pub(crate) fn plugin_midi_ready(
        &self,
        node: &PluginGraphNode,
        processed: &HashSet<PluginGraphNode>,
    ) -> bool {
        self.plugin_midi_connections
            .iter()
            .filter(|conn| {
                if conn.kind != Kind::MIDI || &conn.to_node != node {
                    return false;
                }
                let is_plugin = matches!(
                    conn.from_node,
                    PluginGraphNode::ClapPluginInstance(_) | PluginGraphNode::Vst3PluginInstance(_)
                );
                #[cfg(target_os = "macos")]
                let is_plugin =
                    is_plugin || matches!(conn.from_node, PluginGraphNode::AuPluginInstance(_));
                #[cfg(unix)]
                let is_plugin =
                    is_plugin || matches!(conn.from_node, PluginGraphNode::Lv2PluginInstance(_));
                is_plugin
            })
            .all(|conn| processed.contains(&conn.from_node))
    }

    pub(crate) fn plugin_midi_input_events(
        &self,
        node: &PluginGraphNode,
        _midi_inputs: usize,
        _track_input_events: &[Vec<MidiEvent>],
        _node_events: &HashMap<(PluginGraphNode, usize), Vec<MidiEvent>>,
    ) {
        let ports = match node {
            PluginGraphNode::ClapPluginInstance(instance_id) => self
                .clap_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .map(|instance| instance.processor.midi_input_ports()),
            PluginGraphNode::Vst3PluginInstance(instance_id) => self
                .vst3_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .map(|instance| instance.processor.midi_input_ports()),
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(instance_id) => self
                .au_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .map(|instance| instance.processor.midi_input_ports()),
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(instance_id) => self
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .map(|instance| instance.processor.midi_input_ports()),
            _ => None,
        };
        if let Some(ports) = ports {
            for port in ports.iter() {
                // Safety: plan single-writer invariant — this task is the sole
                // writer of its own ports this cycle; sources it reads were
                // produced by earlier plan nodes (LOCKLESS.md Phase 3).
                unsafe { port.process() };
            }
        }
    }

    pub(crate) fn route_plugin_midi_to_track_outputs_graph(
        &self,
        _track_input_events: &[Vec<MidiEvent>],
        node_events: &HashMap<(PluginGraphNode, usize), Vec<MidiEvent>>,
    ) {
        if !self.output_enabled() {
            return;
        }
        for conn in self
            .plugin_midi_connections
            .iter()
            .filter(|conn| conn.kind == Kind::MIDI && conn.to_node == PluginGraphNode::TrackOutput)
        {
            // Track input -> output is handled by MIDIIO::process on the output.
            // CLAP plugin outputs already feed track outputs through their MIDIIO ports.
            if conn.from_node == PluginGraphNode::TrackInput
                || matches!(conn.from_node, PluginGraphNode::ClapPluginInstance(_))
            {
                continue;
            }
            let Some(out) = self.midi.outs.get(conn.to_port) else {
                continue;
            };
            if let Some(events) = node_events.get(&(conn.from_node.clone(), conn.from_port)) {
                // Safety: plan single-writer invariant — the folder-output
                // task is the sole writer of its own ports this cycle
                // (LOCKLESS.md Phase 3).
                unsafe { out.buffer_mut() }.extend_from_slice(events);
            }
        }
    }
}
