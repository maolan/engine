use super::*;

impl TrackData {
    pub fn offline_bounce_interleaved(
        &mut self,
        start_sample: usize,
        length_samples: usize,
    ) -> (usize, Vec<f32>) {
        let channels = self.audio.outs.len().max(1);
        if length_samples == 0 {
            return (channels, vec![]);
        }
        let block_size = self
            .audio
            .outs
            .first()
            .map(|io| io.buffer_size())
            .or_else(|| self.audio.ins.first().map(|io| io.buffer_size()))
            .unwrap_or(0)
            .max(1);

        let saved_transport = self.rt.transport_sample;
        // Reposition the transport per rendered block below; detach the
        // shared snapshot so `process_render_block_with_audio_buffers_and_metronome`
        // does not override it, and restore it afterwards.
        let saved_snapshot = self.transport_sample_snapshot.load_full();
        self.transport_sample_snapshot.store(None);
        let saved_disk_monitor = self.disk_monitor();
        let saved_input_monitor = self.input_monitor();
        let saved_midi_disk_monitor = self.midi_disk_monitor();
        let saved_midi_input_monitor = self.midi_input_monitor();
        let saved_clip_playback_enabled = self.rt.clip_playback_enabled;
        let saved_record_tap_enabled = self.rt.record_tap_enabled;
        let saved_armed = self.armed();
        let saved_output_enabled = self.output_enabled();
        let saved_loop_enabled = self.rt.loop_enabled;
        let saved_loop_range = self.rt.loop_range_samples;
        let saved_pending_hw = self.rt.pending_hw_midi_out_events.clone();

        let audio_in_count = self.audio.ins.len();
        let midi_in_count = self.midi.ins.len();
        self.set_disk_monitor(vec![true; audio_in_count]);
        self.set_input_monitor(vec![false; audio_in_count]);
        self.set_midi_disk_monitor(vec![true; midi_in_count]);
        self.set_midi_input_monitor(vec![false; midi_in_count]);
        self.rt.clip_playback_enabled = true;
        self.rt.record_tap_enabled = false;
        self.armed.store(false, Ordering::Relaxed);
        self.output_enabled.store(true, Ordering::Relaxed);
        self.rt.loop_enabled = false;
        self.rt.loop_range_samples = None;
        self.rt.pending_hw_midi_out_events.clear();

        let mut rendered = vec![0.0_f32; length_samples.saturating_mul(channels)];
        let mut input_buffers = vec![vec![0.0_f32; block_size]; self.audio.ins.len()];
        let mut output_buffers = vec![vec![0.0_f32; block_size]; channels];
        let mut cursor = 0usize;
        while cursor < length_samples {
            self.rt.transport_sample = start_sample.saturating_add(cursor);
            for input in &mut input_buffers {
                input.fill(0.0);
            }
            for output in &mut output_buffers {
                output.fill(0.0);
            }
            let mut inputs = input_buffers
                .iter_mut()
                .map(|buffer| buffer.as_mut_slice())
                .collect::<Vec<_>>();
            let mut outputs = output_buffers
                .iter_mut()
                .map(|buffer| buffer.as_mut_slice())
                .collect::<Vec<_>>();
            self.process_render_block_with_audio_buffers_and_metronome(
                &mut inputs,
                &mut outputs,
                &mut Vec::new(),
                None,
            );
            let step = (length_samples - cursor).min(block_size);
            if channels == 2 {
                let out_l = &output_buffers[0];
                let out_r = &output_buffers[1];
                let copy_len = step.min(out_l.len()).min(out_r.len());
                let dst = cursor * 2;
                crate::simd::interleave_stereo(
                    &out_l[..copy_len],
                    &out_r[..copy_len],
                    &mut rendered[dst..dst + copy_len * 2],
                );
            } else {
                for (ch, out) in output_buffers.iter().enumerate().take(channels) {
                    let copy_len = step.min(out.len());
                    for (i, out_i) in out.iter().enumerate().take(copy_len) {
                        let dst = (cursor + i) * channels + ch;
                        rendered[dst] = *out_i;
                    }
                }
            }
            cursor = cursor.saturating_add(step);
            self.rt.pending_hw_midi_out_events.clear();
        }

        self.rt.transport_sample = saved_transport;
        self.transport_sample_snapshot.store(saved_snapshot);
        self.disk_monitor.store(saved_disk_monitor);
        self.input_monitor.store(saved_input_monitor);
        self.midi_disk_monitor.store(saved_midi_disk_monitor);
        self.midi_input_monitor.store(saved_midi_input_monitor);
        self.rt.clip_playback_enabled = saved_clip_playback_enabled;
        self.rt.record_tap_enabled = saved_record_tap_enabled;
        self.armed.store(saved_armed, Ordering::Relaxed);
        self.output_enabled
            .store(saved_output_enabled, Ordering::Relaxed);
        self.rt.loop_enabled = saved_loop_enabled;
        self.rt.loop_range_samples = saved_loop_range;
        self.rt.pending_hw_midi_out_events = saved_pending_hw;

        (channels, rendered)
    }

    pub(crate) fn resolve_clip_path(&self, clip_name: &str) -> PathBuf {
        let clip_path = Path::new(clip_name);
        if clip_path.is_absolute() {
            clip_path.to_path_buf()
        } else {
            if let Some(base) = &self.session_base_dir {
                let candidate = base.join(clip_path);
                if candidate.exists() {
                    return candidate;
                }
            }

            let cwd_candidate = clip_path.to_path_buf();
            if cwd_candidate.exists() {
                return cwd_candidate;
            }

            if let Ok(session_root) = std::env::var("MAOLAN_SESSION_PATH") {
                let candidate = Path::new(&session_root).join(clip_path);
                if candidate.exists() {
                    return candidate;
                }
            }

            if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
                let candidate = Path::new(&home).join("recordings").join(clip_path);
                if candidate.exists() {
                    return candidate;
                }
            }

            if let Some(base) = &self.session_base_dir {
                base.join(clip_path)
            } else {
                cwd_candidate
            }
        }
    }
}
