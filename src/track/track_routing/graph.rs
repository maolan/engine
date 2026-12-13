use super::*;

impl TrackData {
    #[cfg(feature = "plugins")]
    pub fn plugin_graph_connections(&self) -> Vec<PluginGraphConnection> {
        let mut source_ports: Vec<(PluginGraphNode, usize, Arc<AudioIO>)> = self
            .audio
            .ins
            .iter()
            .enumerate()
            .map(|(idx, io)| (PluginGraphNode::TrackInput, idx, io.clone()))
            .collect();
        #[cfg(all(unix, feature = "plugins"))]
        for instance in &self.lv2_plugins {
            source_ports.extend(instance.processor.audio_outputs().iter().enumerate().map(
                |(idx, io)| {
                    (
                        #[cfg(unix)]
                        PluginGraphNode::Lv2PluginInstance(instance.id),
                        idx,
                        io.clone(),
                    )
                },
            ));
        }
        for instance in &self.vst3_plugins {
            source_ports.extend(instance.processor.audio_outputs().iter().enumerate().map(
                |(idx, io)| {
                    (
                        PluginGraphNode::Vst3PluginInstance(instance.id),
                        idx,
                        io.clone(),
                    )
                },
            ));
        }
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        for instance in &self.au_plugins {
            source_ports.extend(instance.processor.audio_outputs().iter().enumerate().map(
                |(idx, io)| {
                    (
                        PluginGraphNode::AuPluginInstance(instance.id),
                        idx,
                        io.clone(),
                    )
                },
            ));
        }
        for instance in &self.clap_plugins {
            source_ports.extend(instance.processor.audio_outputs().iter().enumerate().map(
                |(idx, io)| {
                    (
                        PluginGraphNode::ClapPluginInstance(instance.id),
                        idx,
                        io.clone(),
                    )
                },
            ));
        }

        let mut connections = vec![];
        for (to_port, to_io) in self.audio.outs.iter().enumerate() {
            for conn in to_io.connections().iter() {
                if let Some((from_node, from_port, _)) = source_ports
                    .iter()
                    .find(|(_, _, source_io)| Arc::ptr_eq(source_io, conn))
                {
                    connections.push(PluginGraphConnection {
                        from_node: from_node.clone(),
                        from_port: *from_port,
                        to_node: PluginGraphNode::TrackOutput,
                        to_port,
                        kind: Kind::Audio,
                    });
                }
            }
        }
        #[cfg(all(unix, feature = "plugins"))]
        for instance in &self.lv2_plugins {
            for (to_port, to_io) in instance.processor.audio_inputs().iter().enumerate() {
                for conn in to_io.connections().iter() {
                    if let Some((from_node, from_port, _)) = source_ports
                        .iter()
                        .find(|(_, _, source_io)| Arc::ptr_eq(source_io, conn))
                    {
                        connections.push(PluginGraphConnection {
                            from_node: from_node.clone(),
                            from_port: *from_port,
                            #[cfg(unix)]
                            to_node: PluginGraphNode::Lv2PluginInstance(instance.id),
                            to_port,
                            kind: Kind::Audio,
                        });
                    }
                }
            }
        }
        for instance in &self.vst3_plugins {
            for (to_port, to_io) in instance.processor.audio_inputs().iter().enumerate() {
                for conn in to_io.connections().iter() {
                    if let Some((from_node, from_port, _)) = source_ports
                        .iter()
                        .find(|(_, _, source_io)| Arc::ptr_eq(source_io, conn))
                    {
                        connections.push(PluginGraphConnection {
                            from_node: from_node.clone(),
                            from_port: *from_port,
                            to_node: PluginGraphNode::Vst3PluginInstance(instance.id),
                            to_port,
                            kind: Kind::Audio,
                        });
                    }
                }
            }
        }
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        for instance in &self.au_plugins {
            for (to_port, to_io) in instance.processor.audio_inputs().iter().enumerate() {
                for conn in to_io.connections().iter() {
                    if let Some((from_node, from_port, _)) = source_ports
                        .iter()
                        .find(|(_, _, source_io)| Arc::ptr_eq(source_io, conn))
                    {
                        connections.push(PluginGraphConnection {
                            from_node: from_node.clone(),
                            from_port: *from_port,
                            to_node: PluginGraphNode::AuPluginInstance(instance.id),
                            to_port,
                            kind: Kind::Audio,
                        });
                    }
                }
            }
        }
        for instance in &self.clap_plugins {
            for (to_port, to_io) in instance.processor.audio_inputs().iter().enumerate() {
                for conn in to_io.connections().iter() {
                    if let Some((from_node, from_port, _)) = source_ports
                        .iter()
                        .find(|(_, _, source_io)| Arc::ptr_eq(source_io, conn))
                    {
                        connections.push(PluginGraphConnection {
                            from_node: from_node.clone(),
                            from_port: *from_port,
                            to_node: PluginGraphNode::ClapPluginInstance(instance.id),
                            to_port,
                            kind: Kind::Audio,
                        });
                    }
                }
            }
        }
        for (from_port, from_io) in self.midi.ins.iter().enumerate() {
            for conn in from_io.connections() {
                if let Some((to_port, _)) = self
                    .midi
                    .outs
                    .iter()
                    .enumerate()
                    .find(|(_, out_io)| Arc::ptr_eq(out_io, &conn))
                {
                    connections.push(PluginGraphConnection {
                        from_node: PluginGraphNode::TrackInput,
                        from_port,
                        to_node: PluginGraphNode::TrackOutput,
                        to_port,
                        kind: Kind::MIDI,
                    });
                }
            }
        }
        connections.extend(self.plugin_midi_connections.iter().cloned());
        connections
    }
}
