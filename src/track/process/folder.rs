use super::*;

impl TrackData {
    pub(crate) fn process_folder_output_with_audio_buffers(
        &mut self,
        audio_outputs: &mut [&mut [f32]],
        source_buffers: &[(usize, &[f32], usize)],
    ) {
        self.apply_transport_sample_snapshot();

        self.ensure_midi_route_cache();
        // Both `route_*` callees currently ignore their `_input_events`
        // parameter, so no per-cycle snapshot of the events is needed.
        self.route_track_inputs_to_track_outputs(&[]);
        #[cfg(feature = "plugins")]
        self.route_plugin_midi_to_track_outputs_graph(&[], &self.rt.folder_plugin_midi_node_events);

        // Sum child-track MIDI outputs into the folder's MIDI outputs.
        for child in &self.child_tracks {
            let child = child.lock();
            for (out_idx, child_out) in child.midi.outs.iter().enumerate() {
                if let Some(folder_out) = self.midi.outs.get(out_idx) {
                    // Safety: plan edge child → folder-output serializes the
                    // child's write before this read; child_out and
                    // folder_out are distinct ports, so the two port guards
                    // cannot alias.
                    unsafe { folder_out.buffer_mut() }
                        .extend_from_slice(unsafe { child_out.buffer() });
                }
            }
        }

        self.route_modulator_midi_to_track_outputs();
        self.route_automation_midi_to_track_outputs();
        self.collect_hw_midi_output_events();
        self.clear_local_midi_inputs();

        let linear_gain = 10.0_f32.powf(self.level() / 20.0);
        let phase_multiplier = if self.phase_inverted() { -1.0 } else { 1.0 };
        let (left_balance, right_balance) = if self.audio.outs.len() == 2 {
            let b = self.balance().clamp(-1.0, 1.0);
            ((1.0 - b).clamp(0.0, 1.0), (1.0 + b).clamp(0.0, 1.0))
        } else {
            (1.0, 1.0)
        };

        self.ensure_audio_route_cache();
        if self.rt.output_meter_linear_cache.len() != self.audio.outs.len() {
            self.rt
                .output_meter_linear_cache
                .resize(self.audio.outs.len(), 0.0);
        }
        if self.rt.meter_peak_hold_linear.len() != self.audio.outs.len() {
            self.rt
                .meter_peak_hold_linear
                .resize(self.audio.outs.len(), 0.0);
        }
        if self.rt.last_audio_outputs.len() != self.audio.outs.len() {
            self.rt
                .last_audio_outputs
                .resize_with(self.audio.outs.len(), Vec::new);
        }
        let clip_playback_active = self.rt.folder_clip_playback_active;
        let session_active = self.rt.session_clip_playback_enabled
            && (!self.rt.playing_session_clips.is_empty()
                || !self.rt.pending_session_launches.is_empty());
        let child_session_active = self.is_folder
            && self.child_tracks.iter().any(|child| {
                let c = child.lock();
                c.rt.session_clip_playback_enabled
                    && (!c.rt.playing_session_clips.is_empty()
                        || !c.rt.pending_session_launches.is_empty())
            });
        let record_tap_input_snapshots =
            std::mem::take(&mut self.rt.folder_record_tap_input_snapshots);
        let output_routes = std::mem::take(&mut self.rt.internal_output_routes_cache);
        let mut delayed = std::mem::take(&mut self.rt.delay_scratch);
        let input_monitor = self.input_monitor();
        let output_latency = self.extra_output_latency();
        self.rt.output_delay_lines.resize_with(
            self.audio.outs.len().min(audio_outputs.len()),
            Default::default,
        );
        let mut all_outputs_zero = true;
        for out_idx in 0..self.audio.outs.len().min(audio_outputs.len()) {
            let audio_out = self.audio.outs[out_idx].clone();
            let out_samples = &mut audio_outputs[out_idx];
            let capture_record_tap = self.armed() && self.rt.record_tap_enabled;
            if capture_record_tap {
                if self.rt.record_tap_outs.len() <= out_idx {
                    self.rt.record_tap_outs.push(vec![0.0; out_samples.len()]);
                }
                if self.rt.record_tap_outs[out_idx].len() != out_samples.len() {
                    self.rt.record_tap_outs[out_idx].resize(out_samples.len(), 0.0);
                }
            }
            let balance_gain = if self.audio.outs.len() == 2 {
                if out_idx == 0 {
                    left_balance
                } else {
                    right_balance
                }
            } else {
                1.0
            };
            let output_gain = linear_gain * balance_gain * phase_multiplier;
            let unity_output_gain = (output_gain - 1.0).abs() <= f32::EPSILON;
            let sources = output_routes.get(out_idx);
            let has_sources = sources.is_some_and(|s| !s.is_empty());
            let mut wrote_output = false;
            if self.output_enabled()
                && let Some(sources) = sources
            {
                let mut seeded = false;
                let max_latency = sources
                    .iter()
                    .map(|source| Self::arena_source_latency(source_buffers, source))
                    .max()
                    .unwrap_or(0);
                for source in sources {
                    let source_input_monitor = self
                        .audio
                        .ins
                        .iter()
                        .position(|input| Arc::ptr_eq(input, source))
                        .and_then(|idx| input_monitor.get(idx).copied())
                        .unwrap_or(false);
                    if !source_input_monitor
                        && !clip_playback_active
                        && !session_active
                        && !child_session_active
                        && self.is_track_input_source(source)
                    {
                        continue;
                    }
                    let source_latency = Self::arena_source_latency(source_buffers, source);
                    if Self::with_source_buffer(source_buffers, source, |source_buf| {
                        let delay = max_latency.saturating_sub(source_latency);
                        let line = self
                            .rt
                            .plugin_delay_lines
                            .entry((
                                Arc::as_ptr(&audio_out) as usize,
                                Arc::as_ptr(source) as usize,
                            ))
                            .or_default();
                        delayed.resize(out_samples.len(), 0.0);
                        line.process(source_buf, delay, &mut delayed, false);
                        if !seeded {
                            if unity_output_gain {
                                Self::copy_unity_with_zero_tail(out_samples, &delayed);
                            } else {
                                Self::copy_scaled_with_zero_tail(
                                    out_samples,
                                    &delayed,
                                    output_gain,
                                );
                            }
                            seeded = true;
                            wrote_output = true;
                        } else if unity_output_gain {
                            Self::add_unity(out_samples, &delayed);
                        } else {
                            Self::add_scaled(out_samples, &delayed, output_gain);
                        }
                    })
                    .is_none()
                    {
                        continue;
                    }
                }
            }
            if !wrote_output {
                out_samples.fill(0.0);
            }
            delayed.resize(out_samples.len(), 0.0);
            self.rt.output_delay_lines[out_idx].process(
                out_samples,
                output_latency,
                &mut delayed,
                false,
            );
            Self::copy_unity_with_zero_tail(out_samples, &delayed);

            if capture_record_tap {
                let tap = &mut self.rt.record_tap_outs[out_idx];
                if has_sources {
                    if let Some(sources) = &sources {
                        let first_idx = self
                            .audio
                            .ins
                            .iter()
                            .position(|input| Arc::ptr_eq(input, &sources[0]));
                        if let Some(idx) = first_idx
                            .filter(|idx| !input_monitor.get(*idx).copied().unwrap_or(false))
                        {
                            Self::copy_unity_with_zero_tail(tap, &record_tap_input_snapshots[idx]);
                        } else {
                            let _ =
                                Self::with_source_buffer(source_buffers, &sources[0], |first| {
                                    Self::copy_unity_with_zero_tail(tap, first);
                                });
                        }
                        for source in &sources[1..] {
                            if let Some(idx) = self
                                .audio
                                .ins
                                .iter()
                                .position(|input| Arc::ptr_eq(input, source))
                                .filter(|idx| !input_monitor.get(*idx).copied().unwrap_or(false))
                            {
                                Self::add_unity(tap, &record_tap_input_snapshots[idx]);
                            } else {
                                let _ = Self::with_source_buffer(
                                    source_buffers,
                                    source,
                                    |source_buf| {
                                        Self::add_unity(tap, source_buf);
                                    },
                                );
                            }
                        }
                    }
                } else if let Some(source) = record_tap_input_snapshots
                    .get(out_idx.min(record_tap_input_snapshots.len().saturating_sub(1)))
                {
                    Self::copy_unity_with_zero_tail(tap, source);
                } else {
                    tap.fill(0.0);
                }
            }
            if self.rt.last_audio_outputs[out_idx].len() != out_samples.len() {
                self.rt.last_audio_outputs[out_idx].resize(out_samples.len(), 0.0);
            }
            self.rt.last_audio_outputs[out_idx].copy_from_slice(out_samples);

            let peak_now = crate::simd::peak_abs(out_samples);
            if peak_now > 0.0 {
                all_outputs_zero = false;
            }

            let held = self.rt.meter_peak_hold_linear[out_idx] * 0.92;
            let next = peak_now.max(held);
            self.rt.meter_peak_hold_linear[out_idx] = next;
            self.rt.output_meter_linear_cache[out_idx] = next;
            audio_out.finished.store(true, Ordering::Release);
        }

        self.rt.folder_record_tap_input_snapshots = record_tap_input_snapshots;
        self.rt.internal_output_routes_cache = output_routes;
        self.rt.delay_scratch = delayed;
        self.rt.last_render_block_silent = all_outputs_zero;
        self.audio.set_finished(true);
        self.audio.set_processing(false);
    }
}
