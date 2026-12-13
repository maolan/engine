use super::*;

impl TrackData {
    pub fn clap_snapshot_state(
        &self,
        instance_id: usize,
    ) -> Result<crate::clap::ClapPluginState, String> {
        if let Some(instance) = self.clap_plugins.iter().find(|i| i.id == instance_id) {
            return instance.processor.snapshot_state();
        }
        Err(format!(
            "Track '{}' does not have CLAP instance id: {}",
            self.name, instance_id
        ))
    }

    pub fn clip_clap_snapshot_state(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<(String, crate::clap::ClapPluginState), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip CLAP instance {} not found", instance_id))?;
        let state = instance.processor.snapshot_state()?;
        Ok((instance.processor.plugin_id().to_string(), state))
    }

    pub fn clap_restore_state(
        &self,
        instance_id: usize,
        state: &crate::clap::ClapPluginState,
    ) -> Result<(), String> {
        if let Some(instance) = self.clap_plugins.iter().find(|i| i.id == instance_id) {
            instance.processor.restore_state(state)?;
            if let Err(e) = instance.processor.refresh_audio_ports_from_host() {
                tracing::warn!(
                    "CLAP audio port refresh failed after restoring '{}': {}",
                    instance.processor.name(),
                    e
                );
            }
            return Ok(());
        }
        Err(format!(
            "Track '{}' does not have CLAP instance id: {}",
            self.name, instance_id
        ))
    }

    pub fn clip_clap_restore_state(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        state: &crate::clap::ClapPluginState,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip CLAP instance {} not found", instance_id))?;
        instance.processor.restore_state(state)?;
        Ok(())
    }

    #[cfg(unix)]
    pub fn lv2_snapshot_state(&self, instance_id: usize) -> Result<Vec<u8>, String> {
        if let Some(instance) = self.lv2_plugins.iter().find(|i| i.id == instance_id) {
            return instance.processor.snapshot_state();
        }
        Err(format!(
            "Track '{}' does not have LV2 instance id: {}",
            self.name, instance_id
        ))
    }

    #[cfg(unix)]
    pub fn lv2_restore_state(&self, instance_id: usize, state: &[u8]) -> Result<(), String> {
        if let Some(instance) = self.lv2_plugins.iter().find(|i| i.id == instance_id) {
            return instance.processor.restore_state(state);
        }
        Err(format!(
            "Track '{}' does not have LV2 instance id: {}",
            self.name, instance_id
        ))
    }

    #[cfg(unix)]
    pub fn clip_lv2_snapshot_state(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<Vec<u8>, String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .lv2_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip LV2 instance {} not found", instance_id))?;
        instance.processor.snapshot_state()
    }

    #[cfg(unix)]
    pub fn clip_lv2_restore_state(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        state: &[u8],
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .lv2_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip LV2 instance {} not found", instance_id))?;
        instance.processor.restore_state(state)
    }

    pub fn clap_snapshot_all_states(&self) -> Vec<(usize, String, crate::clap::ClapPluginState)> {
        self.clap_plugins
            .iter()
            .filter_map(|instance| {
                let proc = instance.processor.clone();
                proc.snapshot_state()
                    .ok()
                    .map(|state| (instance.id, proc.plugin_id().to_string(), state))
            })
            .collect()
    }

    pub fn take_dirty_clap_instances(&self) -> Vec<usize> {
        self.clap_plugins
            .iter()
            .filter_map(|instance| {
                if instance.processor.take_state_dirty() {
                    Some(instance.id)
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn set_clap_plugin_resource_dir(
        &self,
        instance_id: usize,
        dir: &std::path::Path,
        shared: bool,
    ) -> Result<(), String> {
        if let Some(instance) = self.clap_plugins.iter().find(|i| i.id == instance_id) {
            return instance.processor.set_resource_directory(dir, shared);
        }
        Err(format!(
            "Track '{}' does not have CLAP instance id: {}",
            self.name, instance_id
        ))
    }

    pub fn set_lv2_plugin_resource_dir(
        &self,
        instance_id: usize,
        dir: &std::path::Path,
        shared: bool,
    ) -> Result<(), String> {
        #[cfg(unix)]
        if let Some(instance) = self.lv2_plugins.iter().find(|i| i.id == instance_id) {
            return instance.processor.set_resource_directory(dir, shared);
        }
        #[cfg(not(unix))]
        let _ = (dir, shared);
        Err(format!(
            "Track '{}' does not have LV2 instance id: {}",
            self.name, instance_id
        ))
    }

    pub fn clap_collect_resources(
        &self,
        instance_id: usize,
    ) -> Result<Vec<maolan_plugin_protocol::protocol::ResourceFile>, String> {
        if let Some(instance) = self.clap_plugins.iter().find(|i| i.id == instance_id) {
            instance.processor.collect_resources()?;
            return instance.processor.resource_files();
        }
        Err(format!(
            "Track '{}' does not have CLAP instance id: {}",
            self.name, instance_id
        ))
    }

    pub fn clap_resource_files(
        &self,
        instance_id: usize,
    ) -> Result<Vec<maolan_plugin_protocol::protocol::ResourceFile>, String> {
        if let Some(instance) = self.clap_plugins.iter().find(|i| i.id == instance_id) {
            return instance.processor.resource_files();
        }
        Err(format!(
            "Track '{}' does not have CLAP instance id: {}",
            self.name, instance_id
        ))
    }

    pub fn clip_set_clap_plugin_resource_dir(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        dir: &std::path::Path,
        shared: bool,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip CLAP instance {} not found", instance_id))?;
        instance.processor.set_resource_directory(dir, shared)
    }

    pub fn clip_set_lv2_plugin_resource_dir(
        &mut self,
        _clip_idx: usize,
        _instance_id: usize,
        _dir: &std::path::Path,
        _shared: bool,
    ) -> Result<(), String> {
        #[cfg(unix)]
        {
            let channels = self.audio.ins.len().max(1);
            let runtime = self.ensure_clip_plugin_runtime(_clip_idx, channels)?;
            let instance = runtime
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == _instance_id)
                .ok_or_else(|| format!("Clip LV2 instance {} not found", _instance_id))?;
            instance.processor.set_resource_directory(_dir, _shared)
        }
        #[cfg(not(unix))]
        Err("LV2 is not supported on this platform".to_string())
    }

    pub fn clip_clap_collect_resources(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<Vec<maolan_plugin_protocol::protocol::ResourceFile>, String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip CLAP instance {} not found", instance_id))?;
        instance.processor.collect_resources()?;
        instance.processor.resource_files()
    }

    pub fn clip_clap_resource_files(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<Vec<maolan_plugin_protocol::protocol::ResourceFile>, String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip CLAP instance {} not found", instance_id))?;
        instance.processor.resource_files()
    }

    pub fn drain_plugin_parameter_echoes(&mut self) -> Vec<crate::message::Action> {
        let mut updates = Vec::new();
        let track_name = self.name.clone();

        for instance in &self.clap_plugins {
            for ev in instance.processor.drain_echoed_parameters() {
                updates.push(crate::message::Action::TrackSetClapParameter {
                    track_name: track_name.clone(),
                    instance_id: instance.id,
                    param_id: ev.param_index,
                    value: ev.value as f64,
                });
            }
        }

        for instance in &self.vst3_plugins {
            for ev in instance.processor.drain_echoed_parameters() {
                updates.push(crate::message::Action::TrackSetVst3Parameter {
                    track_name: track_name.clone(),
                    instance_id: instance.id,
                    param_id: ev.param_index,
                    value: ev.value,
                });
            }
        }

        #[cfg(target_os = "macos")]
        for instance in &self.au_plugins {
            for ev in instance.processor.drain_echoed_parameters() {
                updates.push(crate::message::Action::TrackSetAuParameter {
                    track_name: track_name.clone(),
                    instance_id: instance.id,
                    param_index: ev.param_index,
                    value: ev.value,
                });
            }
        }

        #[cfg(unix)]
        for instance in &self.lv2_plugins {
            for ev in instance.processor.drain_echoed_parameters() {
                updates.push(crate::message::Action::TrackSetLv2ControlValue {
                    track_name: track_name.clone(),
                    instance_id: instance.id,
                    index: ev.param_index,
                    value: ev.value,
                });
            }
        }

        updates
    }
}
