use super::*;

impl TrackData {
    #[cfg(unix)]
    pub(crate) fn lv2_audio_output_io(
        &self,
        instance_id: usize,
        _port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        #[cfg(unix)]
        {
            self.lv2_plugins
                .iter()
                .find(|instance| instance.id == instance_id)
                .and_then(|instance| instance.processor.audio_outputs().get(_port).cloned())
                .ok_or_else(|| format!("Plugin instance {instance_id} output port {_port} missing"))
        }
        #[cfg(not(unix))]
        {
            Err("LV2 plugins are not supported on this platform".to_string())
        }
    }

    #[cfg(unix)]
    pub(crate) fn lv2_audio_input_io(
        &self,
        instance_id: usize,
        _port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        #[cfg(unix)]
        {
            self.lv2_plugins
                .iter()
                .find(|instance| instance.id == instance_id)
                .and_then(|instance| instance.processor.audio_inputs().get(_port).cloned())
                .ok_or_else(|| format!("Plugin instance {instance_id} input port {_port} missing"))
        }
        #[cfg(not(unix))]
        {
            Err("LV2 plugins are not supported on this platform".to_string())
        }
    }

    #[cfg(unix)]
    pub(crate) fn lv2_validate_midi_output(
        &self,
        instance_id: usize,
        _port: usize,
    ) -> Result<(), String> {
        #[cfg(unix)]
        {
            self.lv2_plugins
                .iter()
                .find(|instance| instance.id == instance_id)
                .and_then(|instance| (_port < instance.processor.midi_output_count()).then_some(()))
                .ok_or_else(|| {
                    format!("Plugin instance {instance_id} MIDI output port {_port} missing")
                })
        }
        #[cfg(not(unix))]
        {
            Err("LV2 plugins are not supported on this platform".to_string())
        }
    }

    #[cfg(unix)]
    pub(crate) fn lv2_validate_midi_input(
        &self,
        instance_id: usize,
        _port: usize,
    ) -> Result<(), String> {
        #[cfg(unix)]
        {
            self.lv2_plugins
                .iter()
                .find(|instance| instance.id == instance_id)
                .and_then(|instance| (_port < instance.processor.midi_input_count()).then_some(()))
                .ok_or_else(|| {
                    format!("Plugin instance {instance_id} MIDI input port {_port} missing")
                })
        }
        #[cfg(not(unix))]
        {
            Err("LV2 plugins are not supported on this platform".to_string())
        }
    }

    pub(crate) fn vst3_audio_output_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        self.vst3_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
            .ok_or_else(|| format!("VST3 instance {instance_id} output port {port} missing"))
    }

    pub(crate) fn vst3_audio_input_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        self.vst3_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
            .ok_or_else(|| format!("VST3 instance {instance_id} input port {port} missing"))
    }

    pub(crate) fn clap_audio_output_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        self.clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
            .ok_or_else(|| format!("CLAP instance {instance_id} output port {port} missing"))
    }

    pub(crate) fn clap_audio_input_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        self.clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
            .ok_or_else(|| format!("CLAP instance {instance_id} input port {port} missing"))
    }

    pub(crate) fn vst3_validate_midi_output(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<(), String> {
        self.vst3_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| (port < instance.processor.midi_output_count()).then_some(()))
            .ok_or_else(|| format!("VST3 instance {instance_id} MIDI output port {port} missing"))
    }

    pub(crate) fn clap_validate_midi_output(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<(), String> {
        self.clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| (port < instance.processor.midi_output_count()).then_some(()))
            .ok_or_else(|| format!("CLAP instance {instance_id} MIDI output port {port} missing"))
    }

    pub(crate) fn vst3_validate_midi_input(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<(), String> {
        self.vst3_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| (port < instance.processor.midi_input_count()).then_some(()))
            .ok_or_else(|| format!("VST3 instance {instance_id} MIDI input port {port} missing"))
    }

    pub(crate) fn clap_validate_midi_input(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<(), String> {
        self.clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| (port < instance.processor.midi_input_count()).then_some(()))
            .ok_or_else(|| format!("CLAP instance {instance_id} MIDI input port {port} missing"))
    }

    pub(crate) fn clap_midi_output_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        self.clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.midi_output_ports().get(port).cloned())
            .ok_or_else(|| format!("CLAP instance {instance_id} MIDI output port {port} missing"))
    }

    pub(crate) fn clap_midi_input_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        self.clap_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.midi_input_ports().get(port).cloned())
            .ok_or_else(|| format!("CLAP instance {instance_id} MIDI input port {port} missing"))
    }

    pub(crate) fn vst3_midi_output_io(
        &self,
        _instance_id: usize,
        _port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        Err("VST3 MIDI output ports not yet implemented".to_string())
    }

    pub(crate) fn vst3_midi_input_io(
        &self,
        _instance_id: usize,
        _port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        Err("VST3 MIDI input ports not yet implemented".to_string())
    }

    #[cfg(unix)]
    pub(crate) fn lv2_midi_output_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        self.lv2_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.midi_output_ports().get(port).cloned())
            .ok_or_else(|| format!("LV2 instance {instance_id} MIDI output port {port} missing"))
    }

    #[cfg(unix)]
    pub(crate) fn lv2_midi_input_io(
        &self,
        instance_id: usize,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        self.lv2_plugins
            .iter()
            .find(|instance| instance.id == instance_id)
            .and_then(|instance| instance.processor.midi_input_ports().get(port).cloned())
            .ok_or_else(|| format!("LV2 instance {instance_id} MIDI input port {port} missing"))
    }

    #[cfg(unix)]
    pub(crate) fn lv2_instance_id_exists(&self, id: usize) -> bool {
        self.lv2_plugins.iter().any(|i| i.id == id)
    }

    #[cfg(not(unix))]
    pub(crate) fn lv2_instance_id_exists(&self, _id: usize) -> bool {
        false
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn au_instance_id_exists(&self, id: usize) -> bool {
        self.au_plugins.iter().any(|i| i.id == id)
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn au_instance_id_exists(&self, _id: usize) -> bool {
        false
    }
}
