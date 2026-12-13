use super::*;

impl TrackData {
    pub fn clear_plugins(&mut self) {
        let clap_ids: Vec<usize> = self.clap_plugins.iter().map(|i| i.id).collect();
        for id in clap_ids {
            crate::report_error(
                self.unload_clap_plugin_instance(id),
                "Failed to unload CLAP plugin",
            );
        }
        let vst3_ids: Vec<usize> = self.vst3_plugins.iter().map(|i| i.id).collect();
        for id in vst3_ids {
            crate::report_error(
                self.unload_vst3_plugin_instance(id),
                "Failed to unload VST3 plugin",
            );
        }
        #[cfg(target_os = "macos")]
        {
            let au_ids: Vec<usize> = self.au_plugins.iter().map(|i| i.id).collect();
            for id in au_ids {
                crate::report_error(
                    self.unload_au_plugin_instance(id),
                    "Failed to unload Audio Unit plugin",
                );
            }
        }
        #[cfg(unix)]
        {
            let lv2_ids: Vec<usize> = self.lv2_plugins.iter().map(|i| i.id).collect();
            for id in lv2_ids {
                crate::report_error(
                    self.unload_lv2_plugin_instance(id),
                    "Failed to unload LV2 plugin",
                );
            }
        }
        self.plugin_midi_connections.clear();
        self.invalidate_audio_route_cache();
        self.invalidate_midi_route_cache();
    }

    pub fn vst3_graph_plugins(&self) -> Vec<crate::message::Vst3GraphPlugin> {
        use crate::message::Vst3GraphPlugin;

        self.vst3_plugins
            .iter()
            .map(|instance| {
                let proc = instance.processor.clone();
                Vst3GraphPlugin {
                    instance_id: instance.id,
                    name: proc.name().to_string(),
                    path: proc.path().to_string(),
                    audio_inputs: proc.audio_inputs().len(),
                    audio_outputs: proc.audio_outputs().len(),
                    parameters: proc.parameter_infos(),
                }
            })
            .collect()
    }

    pub fn vst3_graph_connections(&self) -> Vec<crate::message::Vst3GraphConnection> {
        use crate::kind::Kind;
        use crate::message::{Vst3GraphConnection, Vst3GraphNode};

        let mut connections = Vec::new();

        for instance in &self.vst3_plugins {
            let proc = instance.processor.clone();
            for (port_idx, input) in proc.audio_inputs().iter().enumerate() {
                let conns = input.connections();
                for conn in conns.iter() {
                    let from_node = self.find_vst3_audio_source_node(conn.as_ref());
                    if let Some((node, from_port)) = from_node {
                        connections.push(Vst3GraphConnection {
                            from_node: node,
                            from_port,
                            to_node: Vst3GraphNode::PluginInstance(instance.id),
                            to_port: port_idx,
                            kind: Kind::Audio,
                        });
                    }
                }
            }

            for (port_idx, output) in proc.audio_outputs().iter().enumerate() {
                let conns = output.connections();
                for conn in conns.iter() {
                    if self.audio.outs.iter().any(|out| Arc::ptr_eq(out, conn)) {
                        let to_port = self
                            .audio
                            .outs
                            .iter()
                            .position(|out| Arc::ptr_eq(out, conn))
                            .unwrap();

                        connections.push(Vst3GraphConnection {
                            from_node: Vst3GraphNode::PluginInstance(instance.id),
                            from_port: port_idx,
                            to_node: Vst3GraphNode::TrackOutput,
                            to_port,
                            kind: Kind::Audio,
                        });
                    }
                }
            }
        }

        connections
    }

    pub(crate) fn find_vst3_audio_source_node(
        &self,
        audio_io: &crate::audio::io::AudioIO,
    ) -> Option<(crate::message::Vst3GraphNode, usize)> {
        use crate::message::Vst3GraphNode;

        for (idx, input) in self.audio.ins.iter().enumerate() {
            if std::ptr::eq(input.as_ref(), audio_io) {
                return Some((Vst3GraphNode::TrackInput, idx));
            }
        }

        for instance in &self.vst3_plugins {
            for (port_idx, output) in instance.processor.audio_outputs().iter().enumerate() {
                if std::ptr::eq(output.as_ref(), audio_io) {
                    return Some((Vst3GraphNode::PluginInstance(instance.id), port_idx));
                }
            }
        }

        None
    }

    pub fn set_vst3_plugin_bypassed(
        &self,
        instance_id: usize,
        bypassed: bool,
    ) -> Result<(), String> {
        let instance = self
            .vst3_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("VST3 instance {} not found", instance_id))?;
        instance.processor.set_bypassed(bypassed);
        Ok(())
    }

    pub fn set_vst3_parameter(
        &mut self,
        instance_id: usize,
        param_id: u32,
        value: f32,
    ) -> Result<(), String> {
        let instance = self
            .vst3_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("VST3 instance {} not found", instance_id))?;

        instance.processor.set_parameter(param_id, value as f64)
    }

    pub fn clip_set_vst3_parameter(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        param_id: u32,
        value: f32,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .vst3_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip VST3 instance {} not found", instance_id))?;

        instance.processor.set_parameter(param_id, value as f64)
    }

    pub fn get_vst3_parameters(
        &self,
        instance_id: usize,
    ) -> Result<Vec<crate::vst3::port::ParameterInfo>, String> {
        let instance = self
            .vst3_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("VST3 instance {} not found", instance_id))?;

        Ok(instance.processor.parameter_infos())
    }

    pub fn clip_get_vst3_parameters(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<Vec<crate::vst3::port::ParameterInfo>, String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .vst3_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip VST3 instance {} not found", instance_id))?;

        Ok(instance.processor.parameter_infos())
    }

    pub fn vst3_snapshot_state(
        &self,
        instance_id: usize,
    ) -> Result<crate::vst3::state::Vst3PluginState, String> {
        let instance = self
            .vst3_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("VST3 instance {} not found", instance_id))?;

        instance.processor.snapshot_state()
    }

    pub fn clip_vst3_snapshot_state(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<crate::vst3::state::Vst3PluginState, String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .vst3_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip VST3 instance {} not found", instance_id))?;
        instance.processor.snapshot_state()
    }

    pub fn clip_vst3_restore_state(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        state: &crate::vst3::state::Vst3PluginState,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .vst3_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip VST3 instance {} not found", instance_id))?;
        instance.processor.restore_state(state)
    }

    pub fn vst3_restore_state(
        &mut self,
        instance_id: usize,
        state: &crate::vst3::state::Vst3PluginState,
    ) -> Result<(), String> {
        let instance = self
            .vst3_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("VST3 instance {} not found", instance_id))?;

        instance.processor.restore_state(state)
    }

    pub fn connect_vst3_audio(
        &mut self,
        from_node: &crate::message::Vst3GraphNode,
        from_port: usize,
        to_node: &crate::message::Vst3GraphNode,
        to_port: usize,
    ) -> Result<(), String> {
        use crate::message::Vst3GraphNode;

        let from_io = match from_node {
            Vst3GraphNode::TrackInput => self
                .audio
                .ins
                .get(from_port)
                .ok_or("Invalid track input port")?
                .clone(),
            Vst3GraphNode::PluginInstance(id) => {
                let instance = self
                    .vst3_plugins
                    .iter()
                    .find(|i| i.id == *id)
                    .ok_or("VST3 instance not found")?;
                instance
                    .processor
                    .audio_outputs()
                    .get(from_port)
                    .ok_or("Invalid plugin output port")?
                    .clone()
            }
            Vst3GraphNode::TrackOutput => {
                return Err("Cannot connect from track output".to_string());
            }
        };

        let to_io = match to_node {
            Vst3GraphNode::PluginInstance(id) => {
                let instance = self
                    .vst3_plugins
                    .iter()
                    .find(|i| i.id == *id)
                    .ok_or("VST3 instance not found")?;
                instance
                    .processor
                    .audio_inputs()
                    .get(to_port)
                    .ok_or("Invalid plugin input port")?
            }
            Vst3GraphNode::TrackOutput => self
                .audio
                .outs
                .get(to_port)
                .ok_or("Invalid track output port")?,
            Vst3GraphNode::TrackInput => return Err("Cannot connect to track input".to_string()),
        };

        AudioIO::connect_directed(&from_io, to_io);
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn disconnect_vst3_audio(
        &mut self,
        from_node: &crate::message::Vst3GraphNode,
        from_port: usize,
        to_node: &crate::message::Vst3GraphNode,
        to_port: usize,
    ) -> Result<(), String> {
        use crate::message::Vst3GraphNode;

        let from_io = match from_node {
            Vst3GraphNode::TrackInput => self
                .audio
                .ins
                .get(from_port)
                .ok_or("Invalid track input port")?
                .clone(),
            Vst3GraphNode::PluginInstance(id) => {
                let instance = self
                    .vst3_plugins
                    .iter()
                    .find(|i| i.id == *id)
                    .ok_or("VST3 instance not found")?;
                instance
                    .processor
                    .audio_outputs()
                    .get(from_port)
                    .ok_or("Invalid plugin output port")?
                    .clone()
            }
            Vst3GraphNode::TrackOutput => {
                return Err("Cannot disconnect from track output".to_string());
            }
        };

        let to_io = match to_node {
            Vst3GraphNode::PluginInstance(id) => {
                let instance = self
                    .vst3_plugins
                    .iter()
                    .find(|i| i.id == *id)
                    .ok_or("VST3 instance not found")?;
                instance
                    .processor
                    .audio_inputs()
                    .get(to_port)
                    .ok_or("Invalid plugin input port")?
            }
            Vst3GraphNode::TrackOutput => self
                .audio
                .outs
                .get(to_port)
                .ok_or("Invalid track output port")?,
            Vst3GraphNode::TrackInput => return Err("Cannot disconnect to track input".to_string()),
        };

        to_io.update_connections(|conns| {
            conns.retain(|conn| !Arc::ptr_eq(conn, &from_io));
        });
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub(super) fn plugin_process_order_into(&self, order: &mut Vec<(PluginKind, usize)>) {
        if order.is_empty() {
            *order = self.plugin_process_order();
        }
    }

    pub(crate) fn plugin_process_order(&self) -> Vec<(PluginKind, usize)> {
        let mut entries: Vec<(PluginGraphNode, PluginKind, usize)> = Vec::new();
        for (idx, instance) in self.clap_plugins.iter().enumerate() {
            entries.push((
                PluginGraphNode::ClapPluginInstance(instance.id),
                PluginKind::Clap,
                idx,
            ));
        }
        for (idx, instance) in self.vst3_plugins.iter().enumerate() {
            entries.push((
                PluginGraphNode::Vst3PluginInstance(instance.id),
                PluginKind::Vst3,
                idx,
            ));
        }
        #[cfg(target_os = "macos")]
        for (idx, instance) in self.au_plugins.iter().enumerate() {
            entries.push((
                PluginGraphNode::AuPluginInstance(instance.id),
                PluginKind::Au,
                idx,
            ));
        }
        #[cfg(unix)]
        for (idx, instance) in self.lv2_plugins.iter().enumerate() {
            entries.push((
                PluginGraphNode::Lv2PluginInstance(instance.id),
                PluginKind::Lv2,
                idx,
            ));
        }

        let node_to_index: HashMap<PluginGraphNode, usize> = entries
            .iter()
            .enumerate()
            .map(|(idx, (node, _, _))| (node.clone(), idx))
            .collect();
        let count = entries.len();
        let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut in_degree = vec![0usize; count];
        for conn in self.plugin_graph_connections() {
            if let Some(&from_idx) = node_to_index.get(&conn.from_node)
                && let Some(&to_idx) = node_to_index.get(&conn.to_node)
            {
                adjacency[from_idx].push(to_idx);
                in_degree[to_idx] += 1;
            }
        }

        let mut queue: VecDeque<usize> = in_degree
            .iter()
            .enumerate()
            .filter(|(_, d)| **d == 0)
            .map(|(idx, _)| idx)
            .collect();
        let mut order = Vec::with_capacity(count);
        while let Some(idx) = queue.pop_front() {
            order.push((entries[idx].1, entries[idx].2));
            for &next in &adjacency[idx] {
                in_degree[next] = in_degree[next].saturating_sub(1);
                if in_degree[next] == 0 {
                    queue.push_back(next);
                }
            }
        }

        if order.len() < count {
            // Cycle or disconnected graph: fall back to type ordering so every
            // plugin still gets a chance to run.
            order.clear();
            for (idx, _) in self.clap_plugins.iter().enumerate() {
                order.push((PluginKind::Clap, idx));
            }
            for (idx, _) in self.vst3_plugins.iter().enumerate() {
                order.push((PluginKind::Vst3, idx));
            }
            #[cfg(target_os = "macos")]
            for (idx, _) in self.au_plugins.iter().enumerate() {
                order.push((PluginKind::Au, idx));
            }
            #[cfg(unix)]
            for (idx, _) in self.lv2_plugins.iter().enumerate() {
                order.push((PluginKind::Lv2, idx));
            }
        }
        order
    }
}
