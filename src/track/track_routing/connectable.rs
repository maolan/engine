use super::*;

impl TrackData {
    pub fn connectable_connections(&self) -> Vec<ConnectableConnection> {
        use crate::connectable::{AudioPorts, MidiPorts};
        let mut connections = Vec::new();

        // --- Audio ---
        let mut audio_sources: Vec<(Arc<AudioIO>, ConnectableRef, usize)> = Vec::new();
        for (port, io) in self.audio.ins.iter().enumerate() {
            audio_sources.push((io.clone(), ConnectableRef::TrackInput, port));
        }
        for (port, io) in self.audio.outs.iter().enumerate() {
            audio_sources.push((io.clone(), ConnectableRef::TrackOutput, port));
        }
        for child in &self.child_tracks {
            let child = child.lock();
            let name = child.name.clone();
            for (port, io) in child.audio_outputs().iter().enumerate() {
                audio_sources.push((io.clone(), ConnectableRef::ChildTrack(name.clone()), port));
            }
        }
        #[cfg(feature = "plugins")]
        for instance in &self.clap_plugins {
            for (port, io) in instance.audio_outputs().iter().enumerate() {
                audio_sources.push((io.clone(), ConnectableRef::ClapPlugin(instance.id), port));
            }
        }
        #[cfg(feature = "plugins")]
        for instance in &self.vst3_plugins {
            for (port, io) in instance.audio_outputs().iter().enumerate() {
                audio_sources.push((io.clone(), ConnectableRef::Vst3Plugin(instance.id), port));
            }
        }
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        for instance in &self.au_plugins {
            for (port, io) in instance.audio_outputs().iter().enumerate() {
                audio_sources.push((io.clone(), ConnectableRef::AuPlugin(instance.id), port));
            }
        }
        #[cfg(all(unix, feature = "plugins"))]
        for instance in &self.lv2_plugins {
            for (port, io) in instance.audio_outputs().iter().enumerate() {
                audio_sources.push((io.clone(), ConnectableRef::Lv2Plugin(instance.id), port));
            }
        }

        let find_audio_source = |io: &Arc<AudioIO>| {
            audio_sources
                .iter()
                .find(|(candidate, _, _)| Arc::ptr_eq(candidate, io))
                .map(|(_, r, p)| (r.clone(), *p))
        };

        let mut report_audio_targets = |targets: Vec<Arc<AudioIO>>, target_ref: ConnectableRef| {
            for (port, target) in targets.iter().enumerate() {
                let source_list = target.connections();
                for source in source_list.iter() {
                    if let Some((from_ref, from_port)) = find_audio_source(source) {
                        connections.push(ConnectableConnection {
                            from: from_ref,
                            from_port,
                            to: target_ref.clone(),
                            to_port: port,
                            kind: Kind::Audio,
                        });
                    }
                }
            }
        };

        report_audio_targets(self.audio_outputs(), ConnectableRef::TrackOutput);
        for child in &self.child_tracks {
            let child = child.lock();
            let name = child.name.clone();
            report_audio_targets(child.audio_inputs(), ConnectableRef::ChildTrack(name));
        }
        #[cfg(feature = "plugins")]
        for instance in &self.clap_plugins {
            report_audio_targets(
                instance.audio_inputs(),
                ConnectableRef::ClapPlugin(instance.id),
            );
        }
        #[cfg(feature = "plugins")]
        for instance in &self.vst3_plugins {
            report_audio_targets(
                instance.audio_inputs(),
                ConnectableRef::Vst3Plugin(instance.id),
            );
        }
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        for instance in &self.au_plugins {
            report_audio_targets(
                instance.audio_inputs(),
                ConnectableRef::AuPlugin(instance.id),
            );
        }
        #[cfg(all(unix, feature = "plugins"))]
        for instance in &self.lv2_plugins {
            report_audio_targets(
                instance.audio_inputs(),
                ConnectableRef::Lv2Plugin(instance.id),
            );
        }

        // --- MIDI ---
        type MidiSource = (Arc<MIDIIO>, ConnectableRef, usize);
        let mut midi_sources: Vec<MidiSource> = Vec::new();
        for (port, io) in self.midi.ins.iter().enumerate() {
            midi_sources.push((io.clone(), ConnectableRef::TrackInput, port));
        }
        for (port, io) in self.midi.outs.iter().enumerate() {
            midi_sources.push((io.clone(), ConnectableRef::TrackOutput, port));
        }
        for child in &self.child_tracks {
            let child = child.lock();
            let name = child.name.clone();
            for (port, io) in child.midi_outputs().iter().enumerate() {
                midi_sources.push((io.clone(), ConnectableRef::ChildTrack(name.clone()), port));
            }
        }
        #[cfg(feature = "plugins")]
        for instance in &self.clap_plugins {
            for (port, io) in instance.midi_outputs().iter().enumerate() {
                midi_sources.push((io.clone(), ConnectableRef::ClapPlugin(instance.id), port));
            }
        }
        #[cfg(feature = "plugins")]
        for instance in &self.vst3_plugins {
            for (port, io) in instance.midi_outputs().iter().enumerate() {
                midi_sources.push((io.clone(), ConnectableRef::Vst3Plugin(instance.id), port));
            }
        }
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        for instance in &self.au_plugins {
            for (port, io) in instance.midi_outputs().iter().enumerate() {
                midi_sources.push((io.clone(), ConnectableRef::AuPlugin(instance.id), port));
            }
        }
        #[cfg(all(unix, feature = "plugins"))]
        for instance in &self.lv2_plugins {
            for (port, io) in instance.midi_outputs().iter().enumerate() {
                midi_sources.push((io.clone(), ConnectableRef::Lv2Plugin(instance.id), port));
            }
        }

        let find_midi_source = |io: &Arc<MIDIIO>| {
            midi_sources
                .iter()
                .find(|(candidate, _, _)| Arc::ptr_eq(candidate, io))
                .map(|(_, r, p)| (r.clone(), *p))
        };

        let mut report_midi_targets = |targets: Vec<Arc<MIDIIO>>, target_ref: ConnectableRef| {
            for (port, target) in targets.iter().enumerate() {
                let source_list = target.sources();
                for source in source_list {
                    if let Some((from_ref, from_port)) = find_midi_source(&source) {
                        connections.push(ConnectableConnection {
                            from: from_ref,
                            from_port,
                            to: target_ref.clone(),
                            to_port: port,
                            kind: Kind::MIDI,
                        });
                    }
                }
            }
        };

        report_midi_targets(self.midi_outputs(), ConnectableRef::TrackOutput);
        for child in &self.child_tracks {
            let child = child.lock();
            let name = child.name.clone();
            report_midi_targets(child.midi_inputs(), ConnectableRef::ChildTrack(name));
        }
        #[cfg(feature = "plugins")]
        for instance in &self.clap_plugins {
            report_midi_targets(
                instance.midi_inputs(),
                ConnectableRef::ClapPlugin(instance.id),
            );
        }
        #[cfg(feature = "plugins")]
        for instance in &self.vst3_plugins {
            report_midi_targets(
                instance.midi_inputs(),
                ConnectableRef::Vst3Plugin(instance.id),
            );
        }
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        for instance in &self.au_plugins {
            report_midi_targets(
                instance.midi_inputs(),
                ConnectableRef::AuPlugin(instance.id),
            );
        }
        #[cfg(all(unix, feature = "plugins"))]
        for instance in &self.lv2_plugins {
            report_midi_targets(
                instance.midi_inputs(),
                ConnectableRef::Lv2Plugin(instance.id),
            );
        }

        connections
    }

    pub(crate) fn connectable_audio_output(
        &self,
        connectable: &ConnectableRef,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        use crate::connectable::AudioPorts;
        match connectable {
            ConnectableRef::TrackInput => {
                Err("Track input cannot be used as an audio source".to_string())
            }
            ConnectableRef::TrackOutput => self
                .audio_outputs()
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track output audio port {port} not found")),
            ConnectableRef::ChildTrack(name) => self
                .child_tracks
                .iter()
                .find(|child| child.lock().name == *name)
                .and_then(|child| child.lock().audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("Child track '{name}' audio output port {port} not found")),
            #[cfg(feature = "plugins")]
            ConnectableRef::ClapPlugin(instance_id) => self
                .clap_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("CLAP plugin audio output port {port} not found")),
            #[cfg(feature = "plugins")]
            ConnectableRef::Vst3Plugin(instance_id) => self
                .vst3_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("VST3 plugin audio output port {port} not found")),
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            ConnectableRef::AuPlugin(instance_id) => self
                .au_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("AU plugin audio output port {port} not found")),
            #[cfg(all(unix, feature = "plugins"))]
            ConnectableRef::Lv2Plugin(instance_id) => self
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("LV2 plugin audio output port {port} not found")),
        }
    }

    pub(crate) fn connectable_audio_input(
        &self,
        connectable: &ConnectableRef,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        use crate::connectable::AudioPorts;
        match connectable {
            ConnectableRef::TrackOutput => self
                .audio_outputs()
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track output audio port {port} not found")),
            ConnectableRef::TrackInput => self
                .audio_inputs()
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track input audio port {port} not found")),
            ConnectableRef::ChildTrack(name) => self
                .child_tracks
                .iter()
                .find(|child| child.lock().name == *name)
                .and_then(|child| child.lock().audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("Child track '{name}' audio input port {port} not found")),
            #[cfg(feature = "plugins")]
            ConnectableRef::ClapPlugin(instance_id) => self
                .clap_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("CLAP plugin audio input port {port} not found")),
            #[cfg(feature = "plugins")]
            ConnectableRef::Vst3Plugin(instance_id) => self
                .vst3_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("VST3 plugin audio input port {port} not found")),
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            ConnectableRef::AuPlugin(instance_id) => self
                .au_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("AU plugin audio input port {port} not found")),
            #[cfg(all(unix, feature = "plugins"))]
            ConnectableRef::Lv2Plugin(instance_id) => self
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("LV2 plugin audio input port {port} not found")),
        }
    }

    pub(super) fn disconnectable_audio_source(
        &self,
        connectable: &ConnectableRef,
        port: usize,
    ) -> Result<Arc<AudioIO>, String> {
        use crate::connectable::AudioPorts;
        match connectable {
            ConnectableRef::TrackInput => self
                .audio_inputs()
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track input audio port {port} not found")),
            _ => self.connectable_audio_output(connectable, port),
        }
    }

    pub(super) fn connectable_audio_source(
        &self,
        from: &ConnectableRef,
        from_port: usize,
        to: &ConnectableRef,
    ) -> Result<Arc<AudioIO>, String> {
        use crate::connectable::AudioPorts;
        match (from, to) {
            (ConnectableRef::TrackInput, ConnectableRef::ChildTrack(_))
            | (ConnectableRef::TrackInput, ConnectableRef::TrackOutput) => self
                .audio_inputs()
                .get(from_port)
                .cloned()
                .ok_or_else(|| format!("Track input audio port {from_port} not found")),
            _ => self.connectable_audio_output(from, from_port),
        }
    }

    pub(crate) fn connectable_midi_output(
        &self,
        connectable: &ConnectableRef,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        use crate::connectable::MidiPorts;
        match connectable {
            ConnectableRef::TrackInput => {
                Err("Track input cannot be used as a MIDI source".to_string())
            }
            ConnectableRef::TrackOutput => self
                .midi_outputs()
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track output MIDI port {port} not found")),
            ConnectableRef::ChildTrack(name) => self
                .child_tracks
                .iter()
                .find(|child| child.lock().name == *name)
                .and_then(|child| child.lock().midi_outputs().get(port).cloned())
                .ok_or_else(|| format!("Child track '{name}' MIDI output port {port} not found")),
            #[cfg(feature = "plugins")]
            ConnectableRef::ClapPlugin(instance_id) => self
                .clap_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.midi_outputs().get(port).cloned())
                .ok_or_else(|| format!("CLAP plugin MIDI output port {port} not found")),
            #[cfg(feature = "plugins")]
            ConnectableRef::Vst3Plugin(instance_id) => self
                .vst3_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.midi_outputs().get(port).cloned())
                .ok_or_else(|| format!("VST3 plugin MIDI output port {port} not found")),
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            ConnectableRef::AuPlugin(instance_id) => self
                .au_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.midi_outputs().get(port).cloned())
                .ok_or_else(|| format!("AU plugin MIDI output port {port} not found")),
            #[cfg(all(unix, feature = "plugins"))]
            ConnectableRef::Lv2Plugin(instance_id) => self
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.midi_outputs().get(port).cloned())
                .ok_or_else(|| format!("LV2 plugin MIDI output port {port} not found")),
        }
    }

    pub(crate) fn connectable_midi_input(
        &self,
        connectable: &ConnectableRef,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        use crate::connectable::MidiPorts;
        match connectable {
            ConnectableRef::TrackOutput => self
                .midi_outputs()
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track output MIDI port {port} not found")),
            ConnectableRef::TrackInput => self
                .midi_inputs()
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track input MIDI port {port} not found")),
            ConnectableRef::ChildTrack(name) => self
                .child_tracks
                .iter()
                .find(|child| child.lock().name == *name)
                .and_then(|child| child.lock().midi_inputs().get(port).cloned())
                .ok_or_else(|| format!("Child track '{name}' MIDI input port {port} not found")),
            #[cfg(feature = "plugins")]
            ConnectableRef::ClapPlugin(instance_id) => self
                .clap_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.midi_inputs().get(port).cloned())
                .ok_or_else(|| format!("CLAP plugin MIDI input port {port} not found")),
            #[cfg(feature = "plugins")]
            ConnectableRef::Vst3Plugin(instance_id) => self
                .vst3_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.midi_inputs().get(port).cloned())
                .ok_or_else(|| format!("VST3 plugin MIDI input port {port} not found")),
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            ConnectableRef::AuPlugin(instance_id) => self
                .au_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.midi_inputs().get(port).cloned())
                .ok_or_else(|| format!("AU plugin MIDI input port {port} not found")),
            #[cfg(all(unix, feature = "plugins"))]
            ConnectableRef::Lv2Plugin(instance_id) => self
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == *instance_id)
                .and_then(|instance| instance.midi_inputs().get(port).cloned())
                .ok_or_else(|| format!("LV2 plugin MIDI input port {port} not found")),
        }
    }

    pub(super) fn disconnectable_midi_source(
        &self,
        connectable: &ConnectableRef,
        port: usize,
    ) -> Result<Arc<MIDIIO>, String> {
        use crate::connectable::MidiPorts;
        match connectable {
            ConnectableRef::TrackInput => self
                .midi_inputs()
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Track input MIDI port {port} not found")),
            _ => self.connectable_midi_output(connectable, port),
        }
    }

    pub(super) fn connectable_midi_source(
        &self,
        from: &ConnectableRef,
        from_port: usize,
        to: &ConnectableRef,
    ) -> Result<Arc<MIDIIO>, String> {
        use crate::connectable::MidiPorts;
        match (from, to) {
            (ConnectableRef::TrackInput, ConnectableRef::ChildTrack(_))
            | (ConnectableRef::TrackInput, ConnectableRef::TrackOutput) => self
                .midi_inputs()
                .get(from_port)
                .cloned()
                .ok_or_else(|| format!("Track input MIDI port {from_port} not found")),
            _ => self.connectable_midi_output(from, from_port),
        }
    }
}
