use super::*;

impl TrackData {
    pub(crate) fn with_default_passthrough(mut self) -> Self {
        self.ensure_default_audio_passthrough();
        self.ensure_default_midi_passthrough();
        self
    }

    pub fn ensure_default_audio_passthrough(&mut self) {
        if self.is_folder {
            self.disconnect_audio_inputs_from_outputs();
            return;
        }
        if self.audio.ins.is_empty() {
            self.invalidate_audio_route_cache();
            return;
        }

        for audio_in in &self.audio.ins {
            audio_in.update_connections(|conns| {
                conns.retain(|conn| !self.audio.outs.iter().any(|out| Arc::ptr_eq(out, conn)));
            });
        }

        for (out_idx, audio_out) in self.audio.outs.iter().enumerate() {
            let source_idx = out_idx.min(self.audio.ins.len().saturating_sub(1));
            let audio_in = &self.audio.ins[source_idx];
            audio_out.update_connections(|conns| {
                conns.retain(|conn| !self.audio.ins.iter().any(|input| Arc::ptr_eq(input, conn)));
                if !conns.iter().any(|conn| Arc::ptr_eq(conn, audio_in)) {
                    conns.push(audio_in.clone());
                }
            });
        }
        self.invalidate_audio_route_cache();
    }

    pub(crate) fn disconnect_audio_inputs_from_outputs(&mut self) {
        for audio_in in &self.audio.ins {
            audio_in.update_connections(|conns| {
                conns.retain(|conn| !self.audio.outs.iter().any(|out| Arc::ptr_eq(out, conn)));
            });
        }
        for audio_out in &self.audio.outs {
            audio_out.update_connections(|conns| {
                conns.retain(|conn| !self.audio.ins.iter().any(|input| Arc::ptr_eq(input, conn)));
            });
        }
        self.invalidate_audio_route_cache();
    }

    pub fn ensure_default_midi_passthrough(&mut self) {
        if self.is_folder {
            self.disconnect_midi_inputs_from_outputs();
            return;
        }
        let count = self.midi.ins.len().min(self.midi.outs.len());
        for port in 0..count {
            #[cfg(feature = "plugins")]
            crate::report_error(
                self.connect_plugin_midi(
                    PluginGraphNode::TrackInput,
                    port,
                    PluginGraphNode::TrackOutput,
                    port,
                ),
                "Failed to connect plugin MIDI passthrough",
            );
            #[cfg(not(feature = "plugins"))]
            MIDIIO::connect(&self.midi.ins[port], &self.midi.outs[port]);
        }
    }

    pub(crate) fn disconnect_midi_inputs_from_outputs(&mut self) {
        let count = self.midi.ins.len().min(self.midi.outs.len());
        for port in 0..count {
            #[cfg(feature = "plugins")]
            crate::report_error(
                self.disconnect_plugin_midi(
                    PluginGraphNode::TrackInput,
                    port,
                    PluginGraphNode::TrackOutput,
                    port,
                ),
                "Failed to disconnect plugin MIDI passthrough",
            );
            #[cfg(not(feature = "plugins"))]
            crate::report_error(
                MIDIIO::disconnect(&self.midi.ins[port], &self.midi.outs[port]),
                "Failed to disconnect MIDI passthrough",
            );
        }
    }

    pub fn connect_outputs_to_parent(&mut self, parent: &Track) {
        for (out_idx, child_out) in self.audio.outs.iter().enumerate() {
            if let Some(parent_in) = parent.audio.ins.get(out_idx) {
                let already_connected = child_out
                    .connections()
                    .iter()
                    .any(|conn| Arc::ptr_eq(conn, parent_in));
                if !already_connected {
                    AudioIO::connect(child_out, parent_in);
                }
            }
        }
        self.invalidate_audio_route_cache();
    }

    pub fn disconnect_from_parent(&mut self, parent: &TrackData) {
        // Folder input -> child input
        for (in_idx, child_in) in self.audio.ins.iter().enumerate() {
            if let Some(parent_in) = parent.audio.ins.get(in_idx) {
                crate::report_error(
                    AudioIO::disconnect(parent_in, child_in),
                    "Failed to disconnect folder audio input",
                );
            }
        }
        // Child output -> folder output
        for (out_idx, child_out) in self.audio.outs.iter().enumerate() {
            if let Some(parent_out) = parent.audio.outs.get(out_idx) {
                crate::report_error(
                    AudioIO::disconnect(child_out, parent_out),
                    "Failed to disconnect folder audio output",
                );
            }
        }
        // Folder MIDI input -> child MIDI input
        for (in_idx, child_in) in self.midi.ins.iter().enumerate() {
            if let Some(parent_in) = parent.midi.ins.get(in_idx) {
                crate::report_error(
                    MIDIIO::disconnect(parent_in, child_in),
                    "Failed to disconnect folder MIDI input",
                );
            }
        }
        // Child MIDI output -> folder MIDI output
        for (out_idx, child_out) in self.midi.outs.iter().enumerate() {
            if let Some(parent_out) = parent.midi.outs.get(out_idx) {
                crate::report_error(
                    MIDIIO::disconnect(child_out, parent_out),
                    "Failed to disconnect folder MIDI output",
                );
            }
        }
        self.invalidate_audio_route_cache();
        self.invalidate_midi_route_cache();
    }
}
