use super::*;

impl TrackData {
    pub(crate) fn normalize_clap_path(path: &str) -> String {
        if let Some(pos) = path.rfind("::") {
            format!("{}::{}", &path[..pos], &path[pos + 2..])
        } else if let Some(pos) = path.rfind('#') {
            format!("{}::{}", &path[..pos], &path[pos + 1..])
        } else {
            path.to_string()
        }
    }

    pub fn load_clap_plugin(
        &mut self,
        plugin_spec: &str,
        instance_id: Option<usize>,
    ) -> Result<(), String> {
        let normalized = Self::normalize_clap_path(plugin_spec);
        let bundle_path = normalized
            .split_once("::")
            .map(|(path, _)| path)
            .unwrap_or(&normalized);
        let path = Path::new(bundle_path);
        if !path.exists() {
            return Err(format!("CLAP plugin not found: {plugin_spec}"));
        }
        if !crate::clap::is_supported_clap_binary(path) {
            return Err(format!("Not a CLAP plugin path: {plugin_spec}"));
        }
        let id = instance_id
            .filter(|&id| {
                !self.vst3_plugins.iter().any(|i| i.id == id)
                    && !self.clap_plugins.iter().any(|i| i.id == id)
                    && !self.lv2_instance_id_exists(id)
                    && !self.au_instance_id_exists(id)
            })
            .unwrap_or_else(|| self.alloc_plugin_instance_id());
        self.next_clap_instance_id
            .fetch_max(id.saturating_add(1), Ordering::Relaxed);
        self.next_plugin_instance_id
            .fetch_max(id.saturating_add(1), Ordering::Relaxed);
        let buffer_size = self
            .audio
            .ins
            .first()
            .map(|io| io.buffer_size())
            .or_else(|| self.audio.outs.first().map(|io| io.buffer_size()))
            .unwrap_or(0);
        let input_count = self.audio.ins.len().max(1);
        let output_count = self.audio.outs.len().max(1);
        let host_binary = crate::plugins::ipc::find_plugin_host_binary()
            .ok_or_else(|| "maolan-plugin-host binary not found".to_string())?;
        let processor = Arc::new(crate::clap_proc::ClapProcessor::new(
            self.sample_rate,
            buffer_size,
            plugin_spec,
            input_count,
            output_count,
            host_binary,
            &self.name,
        )?);
        self.clap_plugins.push(ClapInstance::new(id, processor));
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn unload_clap_plugin(&mut self, plugin_id: &str) -> Result<(), String> {
        let Some(index) = self
            .clap_plugins
            .iter()
            .position(|instance| instance.processor.plugin_id() == plugin_id)
        else {
            return Err(format!(
                "Track '{}' does not have CLAP plugin loaded: {}",
                self.name, plugin_id
            ));
        };
        let removed_id = self.clap_plugins[index].id;
        self.clap_plugins.remove(index);
        self.prune_plugin_midi_connections(PluginGraphNode::ClapPluginInstance(removed_id));
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn unload_clap_plugin_instance(&mut self, instance_id: usize) -> Result<(), String> {
        let Some(index) = self
            .clap_plugins
            .iter()
            .position(|instance| instance.id == instance_id)
        else {
            return Err(format!(
                "Track '{}' does not have CLAP instance id: {}",
                self.name, instance_id
            ));
        };
        self.clap_plugins.remove(index);
        self.prune_plugin_midi_connections(PluginGraphNode::ClapPluginInstance(instance_id));
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn show_clap_gui(&self, instance_id: usize) -> Result<(), String> {
        if let Some(instance) = self.clap_plugins.iter().find(|i| i.id == instance_id) {
            let processor = instance.processor.clone();
            processor.gui_set_parent_x11(0)?;
            processor.gui_set_floating_mode(true)?;
            return processor.gui_show();
        }
        let available: Vec<_> = self.clap_plugins.iter().map(|i| i.id).collect();
        Err(format!(
            "Track '{}' does not have CLAP instance id: {} (available: {:?})",
            self.name, instance_id, available
        ))
    }

    pub fn clip_show_clap_gui(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let track_name = self.name.clone();
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .clap_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| {
                format!(
                    "Clip {clip_idx} on track '{}' does not have CLAP instance id: {instance_id}",
                    track_name
                )
            })?;
        let processor = instance.processor.clone();
        processor.gui_set_parent_x11(0)?;
        processor.gui_set_floating_mode(true)?;
        processor.gui_show()
    }

    pub fn show_vst3_gui(&self, instance_id: usize) -> Result<(), String> {
        if let Some(instance) = self.vst3_plugins.iter().find(|i| i.id == instance_id) {
            let processor = instance.processor.clone();
            processor.gui_set_floating_mode(true)?;
            return processor.gui_show();
        }
        let available: Vec<_> = self.vst3_plugins.iter().map(|i| i.id).collect();
        Err(format!(
            "Track '{}' does not have VST3 instance id: {} (available: {:?})",
            self.name, instance_id, available
        ))
    }

    pub fn clip_show_vst3_gui(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let track_name = self.name.clone();
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .vst3_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| {
                format!(
                    "Clip {clip_idx} on track '{}' does not have VST3 instance id: {instance_id}",
                    track_name
                )
            })?;
        let processor = instance.processor.clone();
        processor.gui_set_floating_mode(true)?;
        processor.gui_show()
    }

    #[cfg(target_os = "macos")]
    pub fn show_au_gui(&self, instance_id: usize) -> Result<(), String> {
        if let Some(instance) = self.au_plugins.iter().find(|i| i.id == instance_id) {
            let processor = instance.processor.clone();
            processor.gui_set_floating_mode(true)?;
            return processor.gui_show();
        }
        let available: Vec<_> = self.au_plugins.iter().map(|i| i.id).collect();
        Err(format!(
            "Track '{}' does not have AU instance id: {} (available: {:?})",
            self.name, instance_id, available
        ))
    }

    #[cfg(target_os = "macos")]
    pub fn clip_show_au_gui(&mut self, clip_idx: usize, instance_id: usize) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let track_name = self.name.clone();
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .au_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| {
                format!(
                    "Clip {clip_idx} on track '{}' does not have AU instance id: {instance_id}",
                    track_name
                )
            })?;
        let processor = instance.processor.clone();
        processor.gui_set_floating_mode(true)?;
        processor.gui_show()
    }

    #[cfg(unix)]
    pub fn show_lv2_gui(&self, instance_id: usize) -> Result<(), String> {
        if let Some(instance) = self.lv2_plugins.iter().find(|i| i.id == instance_id) {
            let processor = instance.processor.clone();
            processor.gui_set_floating_mode(true)?;
            return processor.gui_show();
        }
        let available: Vec<_> = self.lv2_plugins.iter().map(|i| i.id).collect();
        Err(format!(
            "Track '{}' does not have LV2 instance id: {} (available: {:?})",
            self.name, instance_id, available
        ))
    }

    #[cfg(unix)]
    pub fn clip_show_lv2_gui(&mut self, clip_idx: usize, instance_id: usize) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let track_name = self.name.clone();
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .lv2_plugins
            .iter()
            .find(|i| i.id == instance_id)
            .ok_or_else(|| {
                format!(
                    "Clip {clip_idx} on track '{}' does not have LV2 instance id: {instance_id}",
                    track_name
                )
            })?;
        let processor = instance.processor.clone();
        processor.gui_set_floating_mode(true)?;
        processor.gui_show()
    }
}
