use super::*;

impl TrackData {
    #[cfg(all(unix, feature = "plugins"))]
    pub fn load_lv2_plugin(&mut self, uri: &str, instance_id: Option<usize>) -> Result<(), String> {
        let buffer_size = self
            .audio
            .ins
            .first()
            .map(|io| io.buffer_size())
            .or_else(|| self.audio.outs.first().map(|io| io.buffer_size()))
            .unwrap_or(0);
        let host_binary = crate::plugins::ipc::find_plugin_host_binary()
            .ok_or_else(|| "maolan-plugin-host binary not found".to_string())?;
        let processor = crate::lv2_proc::Lv2Processor::new(
            self.sample_rate,
            buffer_size,
            uri,
            self.audio.ins.len().max(1),
            self.audio.outs.len().max(1),
            host_binary,
        )?;
        let id = instance_id
            .filter(|&id| {
                !self.vst3_plugins.iter().any(|i| i.id == id)
                    && !self.clap_plugins.iter().any(|i| i.id == id)
                    && !self.lv2_instance_id_exists(id)
                    && !self.au_instance_id_exists(id)
            })
            .unwrap_or_else(|| self.alloc_plugin_instance_id());
        self.next_lv2_instance_id
            .fetch_max(id.saturating_add(1), Ordering::Relaxed);
        self.next_plugin_instance_id
            .fetch_max(id.saturating_add(1), Ordering::Relaxed);
        self.lv2_plugins.push(Lv2Instance {
            id,
            processor: Arc::new(processor),
        });
        self.invalidate_audio_route_cache();
        Ok(())
    }

    #[cfg(unix)]
    pub fn unload_lv2_plugin(&mut self, uri: &str) -> Result<(), String> {
        let Some(index) = self
            .lv2_plugins
            .iter()
            .position(|instance| instance.processor.uri() == uri)
        else {
            return Err(format!(
                "Track '{}' does not have LV2 plugin loaded: {uri}",
                self.name
            ));
        };
        self.remove_lv2_instance(index);
        Ok(())
    }

    #[cfg(unix)]
    pub fn unload_lv2_plugin_instance(&mut self, instance_id: usize) -> Result<(), String> {
        let Some(index) = self
            .lv2_plugins
            .iter()
            .position(|instance| instance.id == instance_id)
        else {
            return Err(format!(
                "Track '{}' does not have LV2 instance id: {}",
                self.name, instance_id
            ));
        };
        self.remove_lv2_instance(index);
        Ok(())
    }

    #[cfg(unix)]
    pub fn get_lv2_plugin_controls(
        &self,
        instance_id: usize,
    ) -> Result<Vec<crate::message::Lv2ControlPortInfo>, String> {
        let instance = self
            .lv2_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| {
                format!(
                    "Track '{}' does not have LV2 instance id: {}",
                    self.name, instance_id
                )
            })?;
        instance.processor.control_ports()
    }

    #[cfg(unix)]
    pub fn clip_get_lv2_plugin_controls(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<Vec<crate::message::Lv2ControlPortInfo>, String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .lv2_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip LV2 instance {} not found", instance_id))?;
        instance.processor.control_ports()
    }

    #[cfg(unix)]
    pub(crate) fn remove_lv2_instance(&mut self, index: usize) {
        let removed = self.lv2_plugins.remove(index);
        let removed_id = removed.id;
        for port in removed.processor.audio_inputs() {
            Self::disconnect_all(port);
        }
        for port in removed.processor.audio_outputs() {
            Self::disconnect_all(port);
        }
        self.plugin_midi_connections.retain(|conn| {
            conn.from_node != PluginGraphNode::Lv2PluginInstance(removed_id)
                && conn.to_node != PluginGraphNode::Lv2PluginInstance(removed_id)
        });
        self.invalidate_audio_route_cache();
    }

    pub(crate) fn prune_plugin_midi_connections(&mut self, node: PluginGraphNode) {
        self.plugin_midi_connections
            .retain(|conn| conn.from_node != node && conn.to_node != node);
    }

    pub(crate) fn push_plugin_graph_plugin(
        plugins: &mut Vec<PluginGraphPlugin>,
        plugin: PluginGraphPlugin,
    ) {
        plugins.push(plugin);
    }

    pub fn plugin_graph_plugins(&self, include_state: bool) -> Vec<PluginGraphPlugin> {
        let mut plugins = Vec::new();
        #[cfg(unix)]
        for instance in &self.lv2_plugins {
            let proc = instance.processor.clone();
            Self::push_plugin_graph_plugin(
                &mut plugins,
                PluginGraphPlugin {
                    #[cfg(unix)]
                    node: PluginGraphNode::Lv2PluginInstance(instance.id),
                    instance_id: instance.id,
                    format: "LV2".to_string(),
                    uri: proc.uri().to_string(),
                    plugin_id: proc.uri().to_string(),
                    name: proc.name().to_string(),
                    main_audio_inputs: proc.main_audio_input_count(),
                    main_audio_outputs: proc.main_audio_output_count(),
                    audio_inputs: proc.audio_inputs().len(),
                    audio_outputs: proc.audio_outputs().len(),
                    midi_inputs: proc.midi_input_count(),
                    midi_outputs: proc.midi_output_count(),
                    state: include_state
                        .then(|| {
                            proc.snapshot_state()
                                .ok()
                                .and_then(|state| serde_json::to_value(state).ok())
                        })
                        .flatten(),
                    bypassed: proc.is_bypassed(),
                },
            );
        }
        for instance in &self.vst3_plugins {
            let proc = instance.processor.clone();
            Self::push_plugin_graph_plugin(
                &mut plugins,
                PluginGraphPlugin {
                    node: PluginGraphNode::Vst3PluginInstance(instance.id),
                    instance_id: instance.id,
                    format: "VST3".to_string(),
                    uri: proc.plugin_id().to_string(),
                    plugin_id: proc.plugin_id().to_string(),
                    name: proc.name().to_string(),
                    main_audio_inputs: proc.main_audio_input_count(),
                    main_audio_outputs: proc.main_audio_output_count(),
                    audio_inputs: proc.audio_inputs().len(),
                    audio_outputs: proc.audio_outputs().len(),
                    midi_inputs: proc.midi_input_count(),
                    midi_outputs: proc.midi_output_count(),
                    state: None,
                    bypassed: proc.is_bypassed(),
                },
            );
        }
        #[cfg(target_os = "macos")]
        for instance in &self.au_plugins {
            let proc = instance.processor.clone();
            Self::push_plugin_graph_plugin(
                &mut plugins,
                PluginGraphPlugin {
                    node: PluginGraphNode::AuPluginInstance(instance.id),
                    instance_id: instance.id,
                    format: "AU".to_string(),
                    uri: proc.plugin_id().to_string(),
                    plugin_id: proc.plugin_id().to_string(),
                    name: proc.name().to_string(),
                    main_audio_inputs: proc.main_audio_input_count(),
                    main_audio_outputs: proc.main_audio_output_count(),
                    audio_inputs: proc.audio_inputs().len(),
                    audio_outputs: proc.audio_outputs().len(),
                    midi_inputs: proc.midi_input_count(),
                    midi_outputs: proc.midi_output_count(),
                    state: include_state
                        .then(|| {
                            proc.snapshot_state()
                                .ok()
                                .and_then(|state| serde_json::to_value(state).ok())
                        })
                        .flatten(),
                    bypassed: proc.is_bypassed(),
                },
            );
        }
        for instance in &self.clap_plugins {
            let proc = instance.processor.clone();
            Self::push_plugin_graph_plugin(
                &mut plugins,
                PluginGraphPlugin {
                    node: PluginGraphNode::ClapPluginInstance(instance.id),
                    instance_id: instance.id,
                    format: "CLAP".to_string(),
                    uri: proc.plugin_id().to_string(),
                    plugin_id: proc.plugin_id().to_string(),
                    name: proc.name().to_string(),
                    main_audio_inputs: proc.main_audio_input_count(),
                    main_audio_outputs: proc.main_audio_output_count(),
                    audio_inputs: proc.audio_inputs().len(),
                    audio_outputs: proc.audio_outputs().len(),
                    midi_inputs: proc.midi_input_count(),
                    midi_outputs: proc.midi_output_count(),
                    state: include_state
                        .then(|| {
                            proc.snapshot_state()
                                .ok()
                                .and_then(|state| serde_json::to_value(state).ok())
                        })
                        .flatten(),
                    bypassed: proc.is_bypassed(),
                },
            );
        }
        plugins
    }

    pub(crate) fn refresh_clap_audio_ports_from_hosts(&self) {
        for instance in &self.clap_plugins {
            if let Err(e) = instance.processor.refresh_audio_ports_from_host() {
                tracing::warn!(
                    "CLAP audio port refresh failed for '{}': {}",
                    instance.processor.name(),
                    e
                );
            }
        }
    }

    #[cfg(unix)]
    pub fn set_lv2_plugin_bypassed(
        &self,
        instance_id: usize,
        bypassed: bool,
    ) -> Result<(), String> {
        let Some(instance) = self
            .lv2_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
        else {
            return Err(format!(
                "Track '{}' does not have LV2 instance id: {}",
                self.name, instance_id
            ));
        };
        instance.processor.set_bypassed(bypassed);
        Ok(())
    }

    #[cfg(unix)]
    pub fn set_lv2_control_value(
        &self,
        instance_id: usize,
        index: usize,
        param_value: f64,
    ) -> Result<(), String> {
        let Some(instance) = self
            .lv2_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
        else {
            return Err(format!(
                "Track '{}' does not have LV2 instance id: {}",
                self.name, instance_id
            ));
        };
        instance.processor.set_parameter(index as u32, param_value)
    }

    #[cfg(unix)]
    pub fn clip_set_lv2_control_value(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        index: usize,
        param_value: f64,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let Some(instance) = runtime
            .lv2_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
        else {
            return Err(format!("Clip LV2 instance {} not found", instance_id));
        };
        instance.processor.set_parameter(index as u32, param_value)
    }
}
