use super::*;

impl TrackData {
    pub fn load_vst3_plugin(
        &mut self,
        plugin_id: &str,
        plugin_path: &str,
        instance_id: Option<usize>,
    ) -> Result<(), String> {
        let buffer_size = self
            .audio
            .ins
            .first()
            .map(|io| io.buffer_size())
            .or_else(|| self.audio.outs.first().map(|io| io.buffer_size()))
            .unwrap_or(64)
            .max(1);
        let input_count = self.audio.ins.len().max(1);
        let output_count = self.audio.outs.len().max(1);
        let host_binary = crate::plugins::ipc::find_plugin_host_binary()
            .ok_or_else(|| "maolan-plugin-host binary not found".to_string())?;
        let processor = crate::vst3_proc::Vst3Processor::new(
            self.sample_rate,
            buffer_size,
            plugin_path,
            plugin_id,
            input_count,
            output_count,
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
        self.next_vst3_instance_id
            .fetch_max(id.saturating_add(1), Ordering::Relaxed);
        self.next_plugin_instance_id
            .fetch_max(id.saturating_add(1), Ordering::Relaxed);
        self.vst3_plugins.push(Vst3Instance {
            id,
            processor: Arc::new(processor),
        });
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn unload_vst3_plugin(&mut self, plugin_id: &str) -> Result<(), String> {
        let Some(index) = self
            .vst3_plugins
            .iter()
            .position(|instance| instance.processor.plugin_id() == plugin_id)
        else {
            return Err(format!(
                "Track '{}' does not have VST3 plugin loaded: {}",
                self.name, plugin_id
            ));
        };
        let removed = self.vst3_plugins.remove(index);
        let removed_id = removed.id;
        for port in removed.processor.audio_inputs() {
            Self::disconnect_all(port);
        }
        for port in removed.processor.audio_outputs() {
            Self::disconnect_all(port);
        }
        self.prune_plugin_midi_connections(PluginGraphNode::Vst3PluginInstance(removed_id));
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn unload_vst3_plugin_instance(&mut self, instance_id: usize) -> Result<(), String> {
        let Some(index) = self
            .vst3_plugins
            .iter()
            .position(|instance| instance.id == instance_id)
        else {
            return Err(format!(
                "Track '{}' does not have VST3 instance id: {}",
                self.name, instance_id
            ));
        };
        let removed = self.vst3_plugins.remove(index);
        for port in removed.processor.audio_inputs() {
            Self::disconnect_all(port);
        }
        for port in removed.processor.audio_outputs() {
            Self::disconnect_all(port);
        }
        self.prune_plugin_midi_connections(PluginGraphNode::Vst3PluginInstance(instance_id));
        self.invalidate_audio_route_cache();
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn load_au_plugin(
        &mut self,
        plugin_id: &str,
        plugin_spec: &str,
        instance_id: Option<usize>,
    ) -> Result<(), String> {
        let buffer_size = self
            .audio
            .ins
            .first()
            .map(|io| io.buffer_size())
            .or_else(|| self.audio.outs.first().map(|io| io.buffer_size()))
            .unwrap_or(64)
            .max(1);
        let input_count = self.audio.ins.len().max(1);
        let output_count = self.audio.outs.len().max(1);
        let host_binary = crate::plugins::ipc::find_plugin_host_binary()
            .ok_or_else(|| "maolan-plugin-host binary not found".to_string())?;
        let processor = crate::au_proc::AuProcessor::new(
            self.sample_rate,
            buffer_size,
            plugin_spec,
            plugin_id,
            input_count,
            output_count,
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
        self.next_au_instance_id
            .fetch_max(id.saturating_add(1), Ordering::Relaxed);
        self.next_plugin_instance_id
            .fetch_max(id.saturating_add(1), Ordering::Relaxed);
        self.au_plugins.push(AuInstance {
            id,
            processor: Arc::new(processor),
        });
        self.invalidate_audio_route_cache();
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn unload_au_plugin(&mut self, plugin_id: &str) -> Result<(), String> {
        let Some(index) = self
            .au_plugins
            .iter()
            .position(|instance| instance.processor.plugin_id() == plugin_id)
        else {
            return Err(format!(
                "Track '{}' does not have AU plugin loaded: {}",
                self.name, plugin_id
            ));
        };
        let removed = self.au_plugins.remove(index);
        let removed_id = removed.id;
        for port in removed.processor.audio_inputs() {
            Self::disconnect_all(port);
        }
        for port in removed.processor.audio_outputs() {
            Self::disconnect_all(port);
        }
        self.prune_plugin_midi_connections(PluginGraphNode::AuPluginInstance(removed_id));
        self.invalidate_audio_route_cache();
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn unload_au_plugin_instance(&mut self, instance_id: usize) -> Result<(), String> {
        let Some(index) = self
            .au_plugins
            .iter()
            .position(|instance| instance.id == instance_id)
        else {
            return Err(format!(
                "Track '{}' does not have AU instance id: {}",
                self.name, instance_id
            ));
        };
        let removed = self.au_plugins.remove(index);
        for port in removed.processor.audio_inputs() {
            Self::disconnect_all(port);
        }
        for port in removed.processor.audio_outputs() {
            Self::disconnect_all(port);
        }
        self.prune_plugin_midi_connections(PluginGraphNode::AuPluginInstance(instance_id));
        self.invalidate_audio_route_cache();
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn set_au_plugin_bypassed(&self, instance_id: usize, bypassed: bool) -> Result<(), String> {
        let instance = self
            .au_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("AU instance {} not found", instance_id))?;
        instance.processor.set_bypassed(bypassed);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn set_au_parameter(
        &mut self,
        instance_id: usize,
        param_index: u32,
        value: f32,
    ) -> Result<(), String> {
        let instance = self
            .au_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("AU instance {} not found", instance_id))?;

        instance
            .processor
            .set_parameter(param_index, f64::from(value))
    }

    #[cfg(target_os = "macos")]
    pub fn clip_set_au_parameter(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        param_index: u32,
        value: f32,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip AU instance {} not found", instance_id))?;

        instance
            .processor
            .set_parameter(param_index, f64::from(value))
    }

    #[cfg(target_os = "macos")]
    pub fn get_au_parameters(
        &self,
        instance_id: usize,
    ) -> Result<Vec<crate::au::AuParamInfo>, String> {
        let instance = self
            .au_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("AU instance {} not found", instance_id))?;

        Ok(instance.processor.parameter_infos())
    }

    #[cfg(target_os = "macos")]
    pub fn clip_get_au_parameters(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<Vec<crate::au::AuParamInfo>, String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip AU instance {} not found", instance_id))?;

        Ok(instance.processor.parameter_infos())
    }

    #[cfg(target_os = "macos")]
    pub fn au_snapshot_state(
        &self,
        instance_id: usize,
    ) -> Result<crate::au::AuPluginState, String> {
        let instance = self
            .au_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("AU instance {} not found", instance_id))?;

        instance.processor.snapshot_state()
    }

    #[cfg(target_os = "macos")]
    pub fn clip_au_snapshot_state(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<crate::au::AuPluginState, String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip AU instance {} not found", instance_id))?;
        instance.processor.snapshot_state()
    }

    #[cfg(target_os = "macos")]
    pub fn clip_au_restore_state(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        state: &crate::au::AuPluginState,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip AU instance {} not found", instance_id))?;
        instance.processor.restore_state(state)
    }

    #[cfg(target_os = "macos")]
    pub fn au_restore_state(
        &mut self,
        instance_id: usize,
        state: &crate::au::AuPluginState,
    ) -> Result<(), String> {
        let instance = self
            .au_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| format!("AU instance {} not found", instance_id))?;

        instance.processor.restore_state(state)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn au_audio_output_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        self.au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
            .ok_or_else(|| format!("AU instance {instance_id} output port {port} missing"))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn au_audio_input_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        self.au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
            .ok_or_else(|| format!("AU instance {instance_id} input port {port} missing"))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn au_validate_midi_output(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<(), String> {
        self.au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| (port < instance.processor.midi_output_count()).then_some(()))
            .ok_or_else(|| format!("AU instance {instance_id} MIDI output port {port} missing"))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn au_validate_midi_input(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<(), String> {
        self.au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| (port < instance.processor.midi_input_count()).then_some(()))
            .ok_or_else(|| format!("AU instance {instance_id} MIDI input port {port} missing"))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn au_midi_output_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        self.au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.midi_output_ports().get(port).cloned())
            .ok_or_else(|| format!("AU instance {instance_id} MIDI output port {port} missing"))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn au_midi_input_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        self.au_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.midi_input_ports().get(port).cloned())
            .ok_or_else(|| format!("AU instance {instance_id} MIDI input port {port} missing"))
    }
}
