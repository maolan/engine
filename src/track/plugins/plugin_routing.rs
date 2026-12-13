use super::*;

impl TrackData {
    pub fn plugin_source_io(
        &self,
        node: &PluginGraphNode,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        match node {
            PluginGraphNode::TrackInput => self
                .audio
                .ins
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track input port {port} not found")),
            PluginGraphNode::TrackOutput => Err("Track output node cannot be source".to_string()),
            PluginGraphNode::ClapPluginInstance(instance_id) => {
                self.clap_audio_output_io(*instance_id, port)
            }
            PluginGraphNode::Vst3PluginInstance(instance_id) => {
                self.vst3_audio_output_io(*instance_id, port)
            }
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(instance_id) => {
                self.au_audio_output_io(*instance_id, port)
            }
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(instance_id) => {
                self.lv2_audio_output_io(*instance_id, port)
            }
        }
    }

    pub fn plugin_target_io(
        &self,
        node: &PluginGraphNode,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        match node {
            PluginGraphNode::TrackInput => Err("Track input node cannot be target".to_string()),
            PluginGraphNode::TrackOutput => self
                .audio
                .outs
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track output port {port} not found")),
            PluginGraphNode::ClapPluginInstance(instance_id) => {
                self.clap_audio_input_io(*instance_id, port)
            }
            PluginGraphNode::Vst3PluginInstance(instance_id) => {
                self.vst3_audio_input_io(*instance_id, port)
            }
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(instance_id) => {
                self.au_audio_input_io(*instance_id, port)
            }
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(instance_id) => {
                self.lv2_audio_input_io(*instance_id, port)
            }
        }
    }

    pub fn plugin_midi_source_io(
        &self,
        node: &PluginGraphNode,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        match node {
            PluginGraphNode::TrackInput => self
                .midi
                .ins
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track MIDI input port {port} not found")),
            PluginGraphNode::TrackOutput => {
                Err("Track output node cannot be MIDI source".to_string())
            }
            PluginGraphNode::ClapPluginInstance(instance_id) => {
                self.clap_midi_output_io(*instance_id, port)
            }
            PluginGraphNode::Vst3PluginInstance(instance_id) => {
                self.vst3_midi_output_io(*instance_id, port)
            }
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(instance_id) => {
                self.au_midi_output_io(*instance_id, port)
            }
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(instance_id) => {
                self.lv2_midi_output_io(*instance_id, port)
            }
        }
    }

    pub fn plugin_midi_target_io(
        &self,
        node: &PluginGraphNode,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        match node {
            PluginGraphNode::TrackInput => {
                Err("Track input node cannot be MIDI target".to_string())
            }
            PluginGraphNode::TrackOutput => self
                .midi
                .outs
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track MIDI output port {port} not found")),
            PluginGraphNode::ClapPluginInstance(instance_id) => {
                self.clap_midi_input_io(*instance_id, port)
            }
            PluginGraphNode::Vst3PluginInstance(instance_id) => {
                self.vst3_midi_input_io(*instance_id, port)
            }
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(instance_id) => {
                self.au_midi_input_io(*instance_id, port)
            }
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(instance_id) => {
                self.lv2_midi_input_io(*instance_id, port)
            }
        }
    }

    pub(crate) fn validate_plugin_midi_source(
        &self,
        node: &PluginGraphNode,
        port: usize,
    ) -> Result<(), String> {
        match node {
            PluginGraphNode::TrackInput => self
                .midi
                .ins
                .get(port)
                .map(|_| ())
                .ok_or_else(|| format!("Track MIDI input port {port} not found")),
            PluginGraphNode::TrackOutput => {
                Err("Track output node cannot be MIDI source".to_string())
            }
            PluginGraphNode::ClapPluginInstance(instance_id) => {
                self.clap_validate_midi_output(*instance_id, port)
            }
            PluginGraphNode::Vst3PluginInstance(instance_id) => {
                self.vst3_validate_midi_output(*instance_id, port)
            }
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(instance_id) => {
                self.au_validate_midi_output(*instance_id, port)
            }
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(instance_id) => {
                self.lv2_validate_midi_output(*instance_id, port)
            }
        }
    }

    pub(crate) fn validate_plugin_midi_target(
        &self,
        node: &PluginGraphNode,
        port: usize,
    ) -> Result<(), String> {
        match node {
            PluginGraphNode::TrackInput => {
                Err("Track input node cannot be MIDI target".to_string())
            }
            PluginGraphNode::TrackOutput => self
                .midi
                .outs
                .get(port)
                .map(|_| ())
                .ok_or_else(|| format!("Track MIDI output port {port} not found")),
            PluginGraphNode::ClapPluginInstance(instance_id) => {
                self.clap_validate_midi_input(*instance_id, port)
            }
            PluginGraphNode::Vst3PluginInstance(instance_id) => {
                self.vst3_validate_midi_input(*instance_id, port)
            }
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(instance_id) => {
                self.au_validate_midi_input(*instance_id, port)
            }
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(instance_id) => {
                self.lv2_validate_midi_input(*instance_id, port)
            }
        }
    }

    pub(crate) fn plugin_connected_neighbors(
        &self,
        kind: Kind,
        current_node: &PluginGraphNode,
    ) -> Vec<PluginGraphNode> {
        let mut nodes = HashSet::new();
        if matches!(current_node, PluginGraphNode::TrackInput) {
            nodes.insert(PluginGraphNode::TrackOutput);
        }
        for conn in self.plugin_graph_connections() {
            if conn.kind == kind && &conn.from_node == current_node {
                nodes.insert(conn.to_node);
            }
        }
        nodes.into_iter().collect()
    }

    pub(super) fn plugin_output_keys_into(&self, keys: &mut HashSet<usize>) {
        keys.clear();
        for instance in &self.clap_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs_snapshot()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        for instance in &self.vst3_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        #[cfg(target_os = "macos")]
        for instance in &self.au_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        #[cfg(unix)]
        for instance in &self.lv2_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
    }
}
