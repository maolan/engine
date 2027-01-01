use super::*;

pub fn clap_parameter_event_action(
    track_name: &str,
    instance_id: usize,
    event: maolan_plugin_protocol::protocol::ParameterEvent,
) -> crate::message::Action {
    match event.event_kind {
        maolan_plugin_protocol::PARAM_EVENT_GESTURE_BEGIN => {
            crate::message::Action::TrackBeginClapParameterEdit {
                track_name: track_name.to_string(),
                instance_id,
                param_id: event.param_index,
                frame: event.sample_offset,
            }
        }
        maolan_plugin_protocol::PARAM_EVENT_GESTURE_END => {
            crate::message::Action::TrackEndClapParameterEdit {
                track_name: track_name.to_string(),
                instance_id,
                param_id: event.param_index,
                frame: event.sample_offset,
            }
        }
        _ => crate::message::Action::TrackSetClapParameter {
            track_name: track_name.to_string(),
            instance_id,
            param_id: event.param_index,
            value: event.value as f64,
        },
    }
}

impl TrackData {
    pub fn set_clap_plugin_bypassed(
        &self,
        instance_id: usize,
        bypassed: bool,
    ) -> Result<(), String> {
        if let Some(instance) = self.clap_plugins.iter().find(|i| i.id == instance_id) {
            instance.processor.set_bypassed(bypassed);
            return Ok(());
        }
        Err(format!(
            "Track '{}' does not have CLAP instance id: {}",
            self.name, instance_id
        ))
    }

    pub fn set_clap_parameter(
        &self,
        instance_id: usize,
        param_id: u32,
        value: f64,
    ) -> Result<(), String> {
        if let Some(instance) = self.clap_plugins.iter().find(|i| i.id == instance_id) {
            return instance.processor.set_parameter(param_id, value);
        }
        Err(format!(
            "Track '{}' does not have CLAP instance id: {}",
            self.name, instance_id
        ))
    }

    pub fn flush_clap_parameter_update(&self, instance_id: usize) -> Result<(), String> {
        self.clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| {
                format!(
                    "Track '{}' does not have CLAP instance id: {}",
                    self.name, instance_id
                )
            })?
            .processor
            .flush_parameter_update()
    }

    pub fn clip_flush_clap_parameter_update(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        runtime
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip CLAP instance {} not found", instance_id))?
            .processor
            .flush_parameter_update()
    }

    pub fn clip_set_clap_parameter(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        param_id: u32,
        value: f64,
    ) -> Result<(), String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip CLAP instance {} not found", instance_id))?;
        instance.processor.set_parameter(param_id, value)
    }

    pub fn clip_get_clap_parameters(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
    ) -> Result<Vec<crate::clap::ClapParameterInfo>, String> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels)?;
        let instance = runtime
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| format!("Clip CLAP instance {} not found", instance_id))?;
        Ok(instance.processor.parameter_infos())
    }

    pub fn set_clap_parameter_at(
        &self,
        instance_id: usize,
        param_id: u32,
        value: f64,
        frame: u32,
    ) -> Result<(), String> {
        if let Some(instance) = self.clap_plugins.iter().find(|i| i.id == instance_id) {
            return instance.processor.set_parameter_at(param_id, value, frame);
        }
        Err(format!(
            "Track '{}' does not have CLAP instance id: {}",
            self.name, instance_id
        ))
    }

    pub fn begin_clap_parameter_edit(
        &self,
        instance_id: usize,
        param_id: u32,
        frame: u32,
    ) -> Result<(), String> {
        let instance = self
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| {
                format!(
                    "Track '{}' does not have CLAP instance id: {}",
                    self.name, instance_id
                )
            })?;
        instance.processor.begin_parameter_edit_at(param_id, frame)
    }

    pub fn end_clap_parameter_edit(
        &self,
        instance_id: usize,
        param_id: u32,
        frame: u32,
    ) -> Result<(), String> {
        let instance = self
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| {
                format!(
                    "Track '{}' does not have CLAP instance id: {}",
                    self.name, instance_id
                )
            })?;
        instance.processor.end_parameter_edit_at(param_id, frame)
    }

    pub fn clap_parameter_value(&self, instance_id: usize, param_id: u32) -> Option<f64> {
        self.clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)?
            .processor
            .parameter_value(param_id)
    }

    pub fn clip_clap_parameter_value(
        &mut self,
        clip_idx: usize,
        instance_id: usize,
        param_id: u32,
    ) -> Option<f64> {
        let channels = self.audio.ins.len().max(1);
        let runtime = self.ensure_clip_plugin_runtime(clip_idx, channels).ok()?;
        runtime
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)?
            .processor
            .parameter_value(param_id)
    }

    pub fn get_clap_parameters(
        &self,
        instance_id: usize,
    ) -> Result<Vec<crate::clap::ClapParameterInfo>, String> {
        let instance = self
            .clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .ok_or_else(|| {
                format!(
                    "Track '{}' does not have CLAP instance id: {}",
                    self.name, instance_id
                )
            })?;
        Ok(instance.processor.parameter_infos())
    }

    pub fn get_clap_note_names(&self) -> std::collections::HashMap<u8, String> {
        let mut result = std::collections::HashMap::new();
        for instance in &self.clap_plugins {
            match instance.processor.note_names() {
                Ok(names) => {
                    for (k, v) in names {
                        result.insert(k, v);
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        track = %self.name,
                        error = %e,
                        "Failed to read CLAP note names"
                    );
                }
            }
        }
        result
    }

    #[cfg(unix)]
    pub fn get_lv2_midnam(&self) -> std::collections::HashMap<u8, String> {
        let mut result = std::collections::HashMap::new();
        for instance in &self.lv2_plugins {
            match instance.processor.note_names() {
                Ok(names) => {
                    for (k, v) in names {
                        result.insert(k, v);
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        track = %self.name,
                        error = %e,
                        "Failed to read LV2 midnam note names"
                    );
                }
            }
        }
        result
    }
}
