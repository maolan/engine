use super::*;

impl TrackData {
    pub(crate) fn mix_clip_audio_into_input_buffers(&mut self, inputs: &mut [&mut [f32]]) {
        let frames = inputs.first().map(|input| input.len()).unwrap_or(0);
        tracing::debug!(
            "mix_clip_audio_into_inputs for '{}' frames={} clips={}",
            self.name,
            frames,
            self.audio.clips().len()
        );
        if frames == 0 || inputs.is_empty() {
            if !self.audio.clips().is_empty() {
                // Clip (disk) audio is mixed into the track's input lanes; a
                // track with audio clips but no input ports can never sound.
                static NO_INPUT_LANES_WARNED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !NO_INPUT_LANES_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    tracing::warn!(
                        "Track '{}' has {} audio clip(s) but no audio input lanes; clip audio is dropped",
                        self.name,
                        self.audio.clips().len()
                    );
                }
            }
            return;
        }

        #[cfg(feature = "plugins")]
        let mut active_clip_plugin_keys = std::mem::take(&mut self.rt.active_clip_plugin_keys);
        #[cfg(feature = "plugins")]
        active_clip_plugin_keys.clear();
        let mut segments = std::mem::take(&mut self.rt.cycle_segments_scratch);
        self.cycle_segments_into(frames, &mut segments);
        // Reusable render target for all clips this cycle; restored to
        // `self.rt` at the end of the loop.
        let mut clip_scratch = std::mem::take(&mut self.rt.clip_render_scratch);
        let clips = self.audio.playback_clips();
        for (segment_start, segment_end, out_offset) in &segments {
            for clip in clips.iter() {
                if clip.muted {
                    continue;
                }
                let clip_start = clip.start;
                // `end` is an absolute timeline position (writers store
                // `start + length`), not a length.
                let clip_end = clip.end;
                tracing::debug!(
                    "mix_clip_audio_into_inputs clip '{}' range={}-{} segment={}-{} transport={}",
                    clip.name,
                    clip_start,
                    clip_end,
                    segment_start,
                    segment_end,
                    self.rt.transport_sample
                );
                if clip_end <= *segment_start || clip_start >= *segment_end {
                    tracing::debug!(
                        "mix_clip_audio_into_inputs clip '{}' skipped (out of range)",
                        clip.name
                    );
                    continue;
                }
                let from = (*segment_start).max(clip_start);
                let to = (*segment_end).min(clip_end);
                let track_idx = out_offset + (from - *segment_start);
                let copy_len = to
                    .saturating_sub(from)
                    .min(inputs[0].len().saturating_sub(track_idx));
                if copy_len == 0 {
                    tracing::debug!("mix_clip_audio_into_inputs clip '{}' copy_len=0", clip.name);
                    continue;
                }
                let render_start = std::time::Instant::now();
                if self
                    .render_audio_clip_segment(
                        clip,
                        0,
                        from,
                        copy_len,
                        #[cfg(feature = "plugins")]
                        &mut active_clip_plugin_keys,
                        &mut clip_scratch,
                    )
                    .is_none()
                {
                    tracing::debug!(
                        "mix_clip_audio_into_inputs clip '{}' render returned None",
                        clip.name
                    );
                    continue;
                }
                let processed_blocks: &[Vec<f32>] = &clip_scratch;
                let render_elapsed = render_start.elapsed().as_secs_f64() * 1000.0;
                if render_elapsed > 1.0 {
                    tracing::warn!(
                        "render_audio_clip_segment for '{}' clip '{}' len={} took {:.2}ms",
                        self.name,
                        clip.name,
                        copy_len,
                        render_elapsed
                    );
                }
                tracing::debug!(
                    "mix_clip_audio_into_inputs clip '{}' rendered {} channels, first sample={:?}",
                    clip.name,
                    processed_blocks.len(),
                    processed_blocks.first().and_then(|b| b.first())
                );
                {
                    static CLIP_RENDER_PEAK_LOG_COUNT: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    let peak = processed_blocks
                        .iter()
                        .map(|block| crate::simd::peak_abs(block))
                        .fold(0.0_f32, f32::max);
                    let count = CLIP_RENDER_PEAK_LOG_COUNT
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if count < 32 || peak > 0.0 {
                        tracing::debug!(
                            track = %self.name,
                            clip = %clip.name,
                            from,
                            copy_len,
                            channels = processed_blocks.len(),
                            peak,
                            "clip audio render peak"
                        );
                    }
                }
                for (in_channel, in_samples) in inputs.iter_mut().enumerate() {
                    if !self
                        .disk_monitor()
                        .get(in_channel)
                        .copied()
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    let processed = processed_blocks
                        .get(in_channel)
                        .or_else(|| processed_blocks.first());
                    if let Some(processed) = processed {
                        let dest_len = in_samples.len().saturating_sub(track_idx);
                        let src_len = processed.len();
                        let len = dest_len.min(src_len);
                        crate::simd::add_inplace(
                            &mut in_samples[track_idx..track_idx + len],
                            &processed[..len],
                        );
                    }
                }
            }
        }
        self.rt.clip_render_scratch = clip_scratch;
        self.rt.cycle_segments_scratch = segments;
        #[cfg(feature = "plugins")]
        self.rt
            .clip_plugin_tracks
            .retain(|key, _| active_clip_plugin_keys.contains(key.as_str()));
        #[cfg(feature = "plugins")]
        {
            self.rt.active_clip_plugin_keys = active_clip_plugin_keys;
        }
    }

    pub(crate) fn mix_clip_midi_into_inputs(
        &mut self,
        input_events: &mut [Vec<MidiEvent>],
        frames: usize,
    ) {
        if frames == 0 || input_events.is_empty() {
            return;
        }
        let mut segments = std::mem::take(&mut self.rt.cycle_segments_scratch);
        self.cycle_segments_into(frames, &mut segments);
        let clips = self.midi.playback_clips();
        for segment in &segments {
            for clip in clips.iter() {
                self.collect_midi_clip_events_recursive(
                    clip,
                    0,
                    input_events,
                    frames,
                    std::slice::from_ref(segment),
                );
            }
        }
        for events in input_events.iter_mut() {
            *events = self.allocate_mpe_events(std::mem::take(events));
            events.sort_by_key(|event| event.frame);
        }
        self.rt.cycle_segments_scratch = segments;
    }
}
