use super::*;

impl TrackData {
    pub fn connect_plugin_audio(
        &mut self,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    ) -> Result<(), String> {
        let source = self.plugin_source_io(&from_node, from_port)?;
        let target = self.plugin_target_io(&to_node, to_port)?;
        let is_track_passthrough = matches!(from_node, PluginGraphNode::TrackInput)
            && matches!(to_node, PluginGraphNode::TrackOutput);
        if !is_track_passthrough
            && routing::would_create_cycle(&from_node, &to_node, |node| {
                self.plugin_connected_neighbors(Kind::Audio, node)
            })
        {
            return Err("Circular routing is not allowed!".to_string());
        }
        if matches!(from_node, PluginGraphNode::TrackInput) {
            Self::connect_directed_audio(&source, &target);
        } else {
            AudioIO::connect(&source, &target);
        }
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn disconnect_plugin_audio(
        &mut self,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    ) -> Result<(), String> {
        let source = self.plugin_source_io(&from_node, from_port)?;
        let target = self.plugin_target_io(&to_node, to_port)?;
        AudioIO::disconnect(&source, &target)?;
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn connect_plugin_midi(
        &mut self,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    ) -> Result<(), String> {
        self.validate_plugin_midi_source(&from_node, from_port)?;
        self.validate_plugin_midi_target(&to_node, to_port)?;
        if from_node == to_node && from_port == to_port {
            return Err("Cannot connect a MIDI port to itself".to_string());
        }
        let is_track_passthrough = matches!(from_node, PluginGraphNode::TrackInput)
            && matches!(to_node, PluginGraphNode::TrackOutput);
        if !is_track_passthrough
            && routing::would_create_cycle(&from_node, &to_node, |node| {
                self.plugin_connected_neighbors(Kind::MIDI, node)
            })
        {
            return Err("Circular routing is not allowed!".to_string());
        }

        let source = self.plugin_midi_source_io(&from_node, from_port)?;
        let target = self.plugin_midi_target_io(&to_node, to_port)?;
        MIDIIO::connect(&source, &target);

        if !(matches!(from_node, PluginGraphNode::TrackInput)
            && matches!(to_node, PluginGraphNode::TrackOutput))
        {
            let new_conn = PluginGraphConnection {
                from_node,
                from_port,
                to_node,
                to_port,
                kind: Kind::MIDI,
            };
            if !self.plugin_midi_connections.iter().any(|c| c == &new_conn) {
                self.plugin_midi_connections.push(new_conn);
            }
        }

        self.invalidate_midi_route_cache();
        Ok(())
    }

    pub fn disconnect_plugin_midi(
        &mut self,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    ) -> Result<(), String> {
        let source = self.plugin_midi_source_io(&from_node, from_port)?;
        let target = self.plugin_midi_target_io(&to_node, to_port)?;
        MIDIIO::disconnect(&source, &target)?;

        if !(matches!(from_node, PluginGraphNode::TrackInput)
            && matches!(to_node, PluginGraphNode::TrackOutput))
        {
            let before = self.plugin_midi_connections.len();
            self.plugin_midi_connections.retain(|c| {
                !(c.kind == Kind::MIDI
                    && c.from_node == from_node
                    && c.from_port == from_port
                    && c.to_node == to_node
                    && c.to_port == to_port)
            });
            if self.plugin_midi_connections.len() == before {
                return Err("MIDI plugin graph connection not found".to_string());
            }
        }

        self.invalidate_midi_route_cache();
        Ok(())
    }
}
