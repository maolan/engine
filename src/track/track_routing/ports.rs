use super::*;

impl TrackData {
    pub fn clear_default_passthrough(&mut self) {
        for (audio_in, audio_out) in self.audio.ins.iter().zip(self.audio.outs.iter()) {
            crate::report_error(
                AudioIO::disconnect(audio_in, audio_out),
                "Failed to disconnect audio passthrough",
            );
            crate::report_error(
                AudioIO::disconnect(audio_out, audio_in),
                "Failed to disconnect audio passthrough",
            );
        }
        for (midi_in, midi_out) in self.midi.ins.iter().zip(self.midi.outs.iter()) {
            crate::report_error(
                MIDIIO::disconnect(midi_out, midi_in),
                "Failed to disconnect MIDI passthrough",
            );
        }
        self.invalidate_audio_route_cache();
        self.invalidate_midi_route_cache();
    }

    pub(crate) fn current_buffer_size(&self) -> usize {
        self.audio
            .ins
            .first()
            .map(|io| io.buffer_size())
            .or_else(|| self.audio.outs.first().map(|io| io.buffer_size()))
            .unwrap_or(self.process_block_size())
    }

    pub fn set_force_realtime_domain(&mut self, forced: bool) {
        self.force_realtime_domain = forced;
    }

    pub fn set_shared_realtime_mixed(&mut self, mixed: bool) {
        self.shared_realtime_mixed = mixed;
    }

    pub fn is_realtime_domain(&self) -> bool {
        (self.armed()
            && (self.input_monitor().iter().any(|&m| m)
                || self.midi_input_monitor().iter().any(|&m| m)))
            || self.force_realtime_domain
    }

    pub fn add_audio_input(&mut self) -> Result<(), String> {
        let buffer_size = self.current_buffer_size();
        if buffer_size == 0 {
            return Err(format!("Track '{}' has no audio buffer size", self.name));
        }
        let _ = self.audio.add_input(buffer_size);
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn add_audio_output(&mut self) -> Result<(), String> {
        let buffer_size = self.current_buffer_size();
        if buffer_size == 0 {
            return Err(format!("Track '{}' has no audio buffer size", self.name));
        }
        let _ = self.audio.add_output(buffer_size);
        self.rt.record_tap_outs.push(vec![0.0; buffer_size]);
        self.rt.output_meter_linear_cache.push(0.0);
        self.rt.meter_peak_hold_linear.push(0.0);
        self.invalidate_audio_route_cache();
        Ok(())
    }

    pub fn remove_audio_input(&mut self) -> Result<(), String> {
        if self.audio.ins.len() <= self.primary_audio_ins() {
            return Err(format!(
                "Track '{}' has no removable return inputs",
                self.name
            ));
        }
        if let Some(input) = self.audio.ins.pop() {
            Self::disconnect_all(&input);
            for output in &self.audio.outs {
                output.update_connections(|conns| {
                    conns.retain(|source| !Arc::ptr_eq(source, &input));
                });
            }
            self.invalidate_audio_route_cache();
            Ok(())
        } else {
            Err(format!("Track '{}' input removal failed", self.name))
        }
    }

    pub fn remove_audio_output(
        &mut self,
        hw_outputs: &[Arc<AudioIO>],
        track_inputs: &[Arc<AudioIO>],
    ) -> Result<(), String> {
        if self.audio.outs.len() <= self.primary_audio_outs() {
            return Err(format!(
                "Track '{}' has no removable send outputs",
                self.name
            ));
        }
        let Some(output) = self.audio.outs.pop() else {
            return Err(format!("Track '{}' output removal failed", self.name));
        };
        for target in hw_outputs.iter().chain(track_inputs.iter()) {
            crate::report_error(
                AudioIO::disconnect(&output, target),
                "Failed to disconnect removed audio output",
            );
        }
        self.rt.record_tap_outs.truncate(self.audio.outs.len());
        self.rt
            .output_meter_linear_cache
            .truncate(self.audio.outs.len());
        self.rt
            .meter_peak_hold_linear
            .truncate(self.audio.outs.len());
        self.invalidate_audio_route_cache();
        Ok(())
    }
}
