use super::*;

impl TrackData {
    #[cfg(test)]
    pub(crate) fn process_render_block(&mut self) -> usize {
        self.process_render_block_with_input_sum(true)
    }

    /// `sources` is used as scratch: any entries it already holds are kept,
    /// the method appends the track's own inputs and plugin outputs, and the
    /// combined list is passed on. The appended entries borrow buffers that
    /// only live for this call, so the caller must clear `sources`
    /// afterwards rather than retaining it.
    pub(crate) fn process_render_block_with_audio_buffers_and_metronome<'a>(
        &mut self,
        audio_inputs: &mut [&mut [f32]],
        audio_outputs: &mut [&mut [f32]],
        sources: &mut Vec<(usize, &'a [f32], usize)>,
        mut metronome_output: Option<&'a mut [f32]>,
    ) -> usize {
        self.apply_transport_sample_snapshot();
        if !self.output_enabled() {
            let frames = self.compute_process_frames();
            for out in audio_outputs.iter_mut() {
                out.fill(0.0);
            }
            if let Some(out) = metronome_output {
                out.fill(0.0);
            }
            return frames;
        }
        // The output stage resolves the metronome source port through the
        // audio-route cache; the synthesized side buffer must be published
        // in `sources` under that port's key or the click never reaches the
        // track outputs.
        let metronome_key = metronome_output.as_ref().and_then(|_| {
            self.metronome_source()
                .map(|src| Arc::as_ptr(&src) as usize)
        });
        let frames = self.process_render_block_inputs_and_plugins_with_audio_buffers_and_metronome(
            audio_inputs,
            metronome_output.as_deref_mut(),
        );
        #[cfg(feature = "plugins")]
        let mut plugin_scratch = std::mem::take(&mut self.rt.plugin_graph_scratch);
        #[cfg(feature = "plugins")]
        self.process_track_plugins_in_graph_order_with_audio_buffers(
            frames,
            audio_inputs,
            &mut plugin_scratch,
        );
        // Safety: the input buffers and plugin scratch outlive the output
        // call below, which is the only consumer of the appended entries.
        for (audio_in, buffer) in self.audio.ins.iter().zip(audio_inputs.iter()) {
            let key = Arc::as_ptr(audio_in) as usize;
            let slice: &[f32] = buffer;
            let slice = unsafe { std::slice::from_raw_parts(slice.as_ptr(), slice.len()) };
            if let Some((_, source, _)) = sources
                .iter_mut()
                .find(|(candidate, _, _)| *candidate == key)
            {
                *source = slice;
            } else {
                sources.push((key, slice, 0));
            }
        }
        #[cfg(feature = "plugins")]
        sources.extend(plugin_scratch.output_buffers.iter().map(|(key, buffer)| {
            let slice = buffer.as_slice();
            (
                *key,
                unsafe { std::slice::from_raw_parts(slice.as_ptr(), slice.len()) },
                plugin_scratch
                    .source_latencies
                    .get(key)
                    .copied()
                    .unwrap_or(0),
            )
        }));
        // Publish the synthesized metronome side buffer so the output stage
        // can sum it into the track outputs through the route cache.
        let metronome_buf = metronome_output.map(|buf| &*buf);
        if let (Some(key), Some(buf)) = (metronome_key, metronome_buf) {
            if let Some((_, source, _)) = sources
                .iter_mut()
                .find(|(candidate, _, _)| *candidate == key)
            {
                *source = buf;
            } else {
                sources.push((key, buf, 0));
            }
        }
        self.process_folder_output_with_audio_buffers(audio_outputs, sources);
        #[cfg(feature = "plugins")]
        {
            self.rt.plugin_graph_scratch = plugin_scratch;
        }
        frames
    }

    pub(super) fn process_render_block_inputs_and_plugins_with_audio_buffers_and_metronome(
        &mut self,
        audio_inputs: &mut [&mut [f32]],
        metronome_output: Option<&mut [f32]>,
    ) -> usize {
        self.process_folder_input_with_audio_buffers_and_metronome(audio_inputs, metronome_output);
        self.compute_process_frames_from_audio_inputs(audio_inputs)
    }
    pub(super) fn compute_process_frames_from_audio_inputs(
        &self,
        audio_inputs: &[&mut [f32]],
    ) -> usize {
        audio_inputs
            .first()
            .map(|input| input.len())
            .or_else(|| {
                self.audio
                    .outs
                    .first()
                    .map(|audio_out| audio_out.buffer_size())
            })
            .unwrap_or(self.process_block_size())
    }

    #[cfg(test)]
    pub(super) fn process_render_block_with_input_sum(&mut self, _sum_audio_inputs: bool) -> usize {
        self.process_with_audio_input_blocks(&[])
    }

    #[cfg(test)]
    pub(crate) fn process_with_audio_input_blocks(&mut self, input_blocks: &[&[f32]]) -> usize {
        let frames = input_blocks
            .first()
            .map(|buffer| buffer.len())
            .unwrap_or_else(|| self.compute_process_frames());
        let mut input_buffers = vec![vec![0.0_f32; frames]; self.audio.ins.len()];
        for (dst, src) in input_buffers.iter_mut().zip(input_blocks.iter()) {
            let len = dst.len().min(src.len());
            dst[..len].copy_from_slice(&src[..len]);
        }
        let mut output_buffers = vec![vec![0.0_f32; frames]; self.audio.outs.len()];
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
        )
    }

    #[cfg(test)]
    pub fn process(&mut self) {
        let _ = self.process_render_block();
    }

    pub(crate) fn process_folder_input_with_audio_buffers_and_metronome(
        &mut self,
        audio_inputs: &mut [&mut [f32]],
        metronome_output: Option<&mut [f32]>,
    ) {
        self.apply_transport_sample_snapshot();
        let frames = audio_inputs
            .first()
            .map(|audio_in| audio_in.len())
            .or_else(|| {
                self.audio
                    .outs
                    .first()
                    .map(|audio_out| audio_out.buffer_size())
            })
            .unwrap_or(self.process_block_size());
        // The metronome source and its wiring are ensured by the dispatcher
        // at cycle top (never from a worker — see ensure_metronome_source);
        // here we only synthesize into the existing source.
        if let Some(output) = metronome_output {
            self.synthesize_metronome_into_buffer(output);
        }
        let input_monitor = self.input_monitor();
        let disk_monitor = self.disk_monitor();
        let midi_disk_monitor = self.midi_disk_monitor();
        let audio_disk_active = disk_monitor.iter().any(|&m| m);
        let midi_disk_active = midi_disk_monitor.iter().any(|&m| m);
        self.rt.folder_clip_playback_active =
            (audio_disk_active || midi_disk_active) && self.rt.clip_playback_enabled;
        tracing::debug!(
            "process_folder_input for '{}' active={} disk={:?} clip_enabled={}",
            self.name,
            self.rt.folder_clip_playback_active,
            disk_monitor,
            self.rt.clip_playback_enabled
        );
        let input_latency = self.extra_input_latency();
        self.rt
            .input_delay_lines
            .resize_with(audio_inputs.len(), Default::default);
        let mut delayed = std::mem::take(&mut self.rt.delay_scratch);
        for (input, line) in audio_inputs
            .iter_mut()
            .zip(self.rt.input_delay_lines.iter_mut())
        {
            delayed.resize(input.len(), 0.0);
            line.process(input, input_latency, &mut delayed, false);
            Self::copy_unity_with_zero_tail(input, &delayed);
        }
        self.rt.delay_scratch = delayed;

        let record_tap_active = self.armed() && self.rt.record_tap_enabled;
        {
            let snapshots = &mut self.rt.folder_record_tap_input_snapshots;
            snapshots.resize_with(audio_inputs.len(), Vec::new);
            for (snapshot, audio_in) in snapshots.iter_mut().zip(audio_inputs.iter()) {
                snapshot.clear();
                if record_tap_active {
                    snapshot.extend_from_slice(audio_in);
                }
            }
        }

        let mut track_input_midi_events = self.collect_track_input_midi_events();
        let cycle_start = self.rt.transport_sample;
        let cycle_end = cycle_start.saturating_add(frames);
        let arrangement_active =
            self.rt.clip_playback_enabled && self.rt.folder_clip_playback_active;
        let session_active = (self.rt.clip_playback_enabled
            || self.rt.session_clip_playback_enabled)
            && (!self.rt.playing_session_clips.is_empty()
                || !self.rt.pending_session_launches.is_empty());
        if arrangement_active || session_active {
            // Flush note-offs queued by an immediate session stop (transport
            // Stop) before any new note-ons are mixed in below, so they are
            // delivered even when no session clip is active anymore.
            for event in self.rt.pending_session_midi_note_offs.drain(..) {
                for lane in track_input_midi_events.iter_mut() {
                    lane.push(event.clone());
                }
            }
            self.process_session_clips(cycle_start, cycle_end, frames);
            if arrangement_active {
                self.mix_clip_midi_into_inputs(&mut track_input_midi_events, frames);
            }
            if session_active {
                self.mix_session_midi_into_inputs(&mut track_input_midi_events, frames);
            }
            for (lane, audio_in) in audio_inputs.iter_mut().enumerate() {
                if !input_monitor.get(lane).copied().unwrap_or(false) {
                    audio_in.fill(0.0);
                }
            }
            let mix_start = std::time::Instant::now();
            if arrangement_active {
                self.mix_clip_audio_into_input_buffers(audio_inputs);
            }
            if session_active {
                self.mix_session_audio_into_input_buffers(audio_inputs);
            }
            let mix_elapsed = mix_start.elapsed().as_secs_f64() * 1000.0;
            if mix_elapsed > 1.0 {
                tracing::warn!(
                    "mix session/clip audio into inputs for '{}' took {:.2}ms",
                    self.name,
                    mix_elapsed
                );
            }
        }

        for (lane, input) in self.midi.ins.iter().enumerate() {
            // Safety: plan single-writer invariant — this task is the sole
            // writer of its own ports this cycle; sources it reads were
            // produced by earlier plan nodes (LOCKLESS.md Phase 3).
            let mut buffer = unsafe { input.buffer_mut() };
            buffer.clear();
            if let Some(events) = track_input_midi_events.get(lane) {
                buffer.extend_from_slice(events);
            }
            buffer.sort_by_key(|event| event.frame);
            input.mark_finished();
        }

        // Folder children receive the same input MIDI events as the folder.
        if !self.child_tracks.is_empty() {
            for child in &self.child_tracks {
                let child = child.lock();
                for (i, events) in track_input_midi_events.iter().enumerate() {
                    if let Some(child_in) = child.midi.ins.get(i) {
                        // Safety: plan edge folder-input → child serializes
                        // this write before the child's task runs.
                        unsafe { child_in.buffer_mut() }.extend_from_slice(events);
                    }
                }
            }
        }

        // Hand the events to the RT state by move; nothing above needs them
        // afterwards, so no per-cycle clone is necessary.
        self.rt.folder_input_midi_events = track_input_midi_events;

        #[cfg(feature = "plugins")]
        {
            self.rt.folder_plugin_midi_node_events.clear();
            self.rt.folder_processed_midi_plugins.clear();
        }
    }

    pub(crate) fn compute_process_frames(&self) -> usize {
        self.audio
            .ins
            .first()
            .map(|audio_in| audio_in.buffer_size())
            .or_else(|| {
                self.audio
                    .outs
                    .first()
                    .map(|audio_out| audio_out.buffer_size())
            })
            .unwrap_or(self.process_block_size())
    }
}
