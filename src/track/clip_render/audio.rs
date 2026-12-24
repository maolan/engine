use super::*;

#[derive(Clone, Copy)]
enum CompositeClipKind {
    Group,
    Layer,
}

struct CompositeChildren<'a> {
    kind: CompositeClipKind,
    iterator: &'a mut dyn Iterator<Item = &'a crate::audio::clip::AudioClip>,
}

struct CompositeRender<'a> {
    clip: &'a crate::audio::clip::AudioClip,
    clip_range: (usize, usize),
    absolute_from: usize,
    request_len: usize,
    children: CompositeChildren<'a>,
}

impl TrackData {
    fn render_composite_audio_clip(
        &mut self,
        render: CompositeRender<'_>,
        #[cfg(feature = "plugins")] active_clip_plugin_keys: &mut HashSet<Arc<str>>,
        out: &mut Vec<Vec<f32>>,
    ) -> Option<()> {
        let CompositeRender {
            clip,
            clip_range: (clip_start, clip_len),
            absolute_from,
            request_len,
            children: CompositeChildren { kind, iterator },
        } = render;
        let absolute_to = absolute_from.saturating_add(request_len);
        let channel_count = self.audio.ins.len().max(1);
        let mut input_blocks = match kind {
            CompositeClipKind::Group => std::mem::take(&mut self.rt.clip_render_group_scratch),
            CompositeClipKind::Layer => std::mem::take(&mut self.rt.clip_render_layer_scratch),
        };
        reset_channel_buffers(&mut input_blocks, channel_count, request_len);
        for child in iterator {
            let child_start = clip_start.saturating_add(child.start);
            let child_end = child_start.saturating_add(child.end.saturating_sub(child.start));
            if absolute_to <= child_start || absolute_from >= child_end {
                continue;
            }
            let child_from = absolute_from.max(child_start);
            let child_to = absolute_to.min(child_end);
            let child_len = child_to.saturating_sub(child_from);
            if child_len == 0 {
                continue;
            }
            if self
                .render_audio_clip_segment(
                    child,
                    clip_start,
                    child_from,
                    child_len,
                    #[cfg(feature = "plugins")]
                    active_clip_plugin_keys,
                    out,
                )
                .is_some()
            {
                let child_blocks: &[Vec<f32>] = out;
                let out_offset = child_from.saturating_sub(absolute_from);
                for (channel_idx, channel) in input_blocks.iter_mut().enumerate() {
                    let source = child_blocks
                        .get(channel_idx)
                        .or_else(|| child_blocks.first());
                    if let Some(source) = source {
                        let dest_len = channel.len().saturating_sub(out_offset);
                        let len = dest_len.min(source.len());
                        crate::simd::add_inplace(
                            &mut channel[out_offset..out_offset + len],
                            &source[..len],
                        );
                    }
                }
            }
        }
        Self::apply_audio_clip_fades(clip, clip_start, clip_len, absolute_from, &mut input_blocks);
        #[cfg(feature = "plugins")]
        if clip.plugin_graph_json.is_some() {
            active_clip_plugin_keys.insert(self.cached_clip_plugin_runtime_key(
                clip,
                channel_count,
                channel_count,
            ));
            match self.process_clip_plugin_runtime_segment(
                clip,
                &input_blocks,
                absolute_from,
                request_len,
            ) {
                Ok(processed) => {
                    self.restore_composite_scratch(kind, input_blocks);
                    *out = processed;
                }
                Err(_) => *out = input_blocks,
            }
            return Some(());
        }
        *out = input_blocks;
        Some(())
    }

    #[cfg(feature = "plugins")]
    fn restore_composite_scratch(&mut self, kind: CompositeClipKind, scratch: Vec<Vec<f32>>) {
        match kind {
            CompositeClipKind::Group => self.rt.clip_render_group_scratch = scratch,
            CompositeClipKind::Layer => self.rt.clip_render_layer_scratch = scratch,
        }
    }

    pub(crate) fn render_audio_clip_segment_range(
        &mut self,
        clip: &crate::audio::clip::AudioClip,
        clip_range: (usize, usize),
        absolute_from: usize,
        request_len: usize,
        #[cfg(feature = "plugins")] active_clip_plugin_keys: &mut HashSet<Arc<str>>,
        out: &mut Vec<Vec<f32>>,
    ) -> Option<()> {
        let (clip_start, clip_len) = clip_range;
        if clip_len == 0 || request_len == 0 {
            return None;
        }
        let clip_end = clip_start.saturating_add(clip_len);
        let absolute_to = absolute_from.saturating_add(request_len);
        if absolute_to <= clip_start || absolute_from >= clip_end {
            return None;
        }

        if !clip.layers.is_empty() {
            let has_solo = clip.layers.iter().any(|layer| layer.solo);
            let mut children = clip
                .layers
                .iter()
                .filter(move |layer| !layer.muted && !layer.clip.muted && (!has_solo || layer.solo))
                .map(|layer| &layer.clip);
            return self.render_composite_audio_clip(
                CompositeRender {
                    clip,
                    clip_range: (clip_start, clip_len),
                    absolute_from,
                    request_len,
                    children: CompositeChildren {
                        kind: CompositeClipKind::Layer,
                        iterator: &mut children,
                    },
                },
                #[cfg(feature = "plugins")]
                active_clip_plugin_keys,
                out,
            );
        }

        if !clip.grouped_clips.is_empty() {
            let mut children = clip.grouped_clips.iter();
            return self.render_composite_audio_clip(
                CompositeRender {
                    clip,
                    clip_range: (clip_start, clip_len),
                    absolute_from,
                    request_len,
                    children: CompositeChildren {
                        kind: CompositeClipKind::Group,
                        iterator: &mut children,
                    },
                },
                #[cfg(feature = "plugins")]
                active_clip_plugin_keys,
                out,
            );
        }

        let playback_name = Self::clip_playback_name(clip);
        let buffer = match self.rt.audio_clip_cache.get(playback_name) {
            Some(buffer) => buffer,
            None if self
                .offline_random_access
                .load(std::sync::atomic::Ordering::Relaxed) =>
            {
                self.clip_buffer(playback_name)?
            }
            None => return None,
        };
        #[cfg(feature = "plugins")]
        let has_clip_plugins = clip.plugin_graph_json.is_some();
        #[cfg(feature = "plugins")]
        if has_clip_plugins {
            active_clip_plugin_keys.insert(self.cached_clip_plugin_runtime_key(
                clip,
                self.audio.ins.len(),
                self.audio.ins.len(),
            ));
        }

        if !clip.pitch_correction_points.is_empty() {
            // Pitch correction reads a window from the immutable preloaded buffer.
            let input_count = self.audio.ins.len().max(1);
            let source_offset = clip.pitch_correction_source_offset.unwrap_or(clip.offset);
            let source_from =
                source_offset.saturating_add(absolute_from.saturating_sub(clip_start));
            let inertia_samples = ((self.sample_rate as u64
                * clip.pitch_correction_inertia_ms.unwrap_or(100) as u64)
                / 1000) as usize;
            let formant = clip.pitch_correction_formant_compensation.unwrap_or(true);
            let buffer_channels = buffer_channel_count(&buffer);
            let block_size = {
                let shifter = self.clip_pitch_shifter(clip, buffer_channels, input_count, formant);
                shifter.set_formant_preserved(formant);
                shifter.block_size()
            };
            // The shifter reads blocks of `block_size` frames starting
            // anywhere in `[source_from, source_from + request_len)`, so a
            // window of `request_len + block_size` frames covers every block.
            let window_len = request_len.saturating_add(block_size);
            let mut window = std::mem::take(&mut self.rt.clip_window_scratch);
            let mut bytes = std::mem::take(&mut self.rt.clip_window_bytes);
            let mut interleaved = std::mem::take(&mut self.rt.clip_window_interleaved);
            let window_channels = clip_sample_window(
                &buffer,
                source_from,
                window_len,
                &mut window,
                &mut bytes,
                &mut interleaved,
            );
            self.rt.clip_window_bytes = bytes;
            self.rt.clip_window_interleaved = interleaved;
            let buffer_channels = window_channels?;
            let effective_channels = effective_channels_for(buffer_channels, input_count);
            let corrected = self
                .clip_pitch_shifter(clip, buffer_channels, input_count, formant)
                .render(source_from, request_len, |block_start, input| {
                    let local_start = block_start.saturating_sub(source_offset);
                    let local_mid = local_start.saturating_add(block_size / 2);
                    let local_end = local_start.saturating_add(block_size.saturating_sub(1));
                    let semitones =
                        (Self::pitch_shift_for_sample(clip, local_start, inertia_samples)
                            + Self::pitch_shift_for_sample(clip, local_mid, inertia_samples)
                            + Self::pitch_shift_for_sample(clip, local_end, inertia_samples))
                            / 3.0;
                    let scale = 2.0_f64.powf((semitones as f64) / 12.0);
                    for (ch, channel_input) in input.iter_mut().enumerate().take(effective_channels)
                    {
                        let source_channel = if buffer_channels == 1 { 0 } else { ch };
                        let plane = window.get(source_channel);
                        for (i, sample) in channel_input.iter_mut().enumerate().take(block_size) {
                            let rel = block_start.saturating_sub(source_from).saturating_add(i);
                            *sample = plane.and_then(|p| p.get(rel)).copied().unwrap_or(0.0);
                        }
                    }
                    scale
                });
            let effective_channels =
                effective_channels_for(buffer_channel_count(&buffer), input_count);
            reset_channel_buffers(out, input_count, request_len);
            let input_blocks: &mut Vec<Vec<f32>> = out;
            for (in_channel, block) in input_blocks.iter_mut().enumerate().take(input_count) {
                let source_channel = if effective_channels == 1 {
                    0
                } else if in_channel < effective_channels {
                    in_channel
                } else {
                    continue;
                };
                block[..request_len].copy_from_slice(&corrected[source_channel][..request_len]);
            }
            self.rt.clip_window_scratch = window;
            Self::apply_audio_clip_fades(clip, clip_start, clip_len, absolute_from, input_blocks);
            #[cfg(feature = "plugins")]
            if has_clip_plugins
                && let Ok(processed) = self.process_clip_plugin_runtime_segment(
                    clip,
                    input_blocks,
                    absolute_from,
                    request_len,
                )
            {
                *input_blocks = processed;
            }
            return Some(());
        }

        if clip.groove.is_some()
            && !clip.reversed
            && self
                .render_grooved_audio_clip(
                    clip,
                    &buffer,
                    clip_start,
                    absolute_from,
                    request_len,
                    out,
                )
                .is_some()
        {
            if clip.gain_db != 0.0 {
                let gain = 10.0f32.powf(clip.gain_db / 20.0);
                for channel in &mut *out {
                    crate::simd::mul_inplace(channel, gain);
                }
            }
            Self::apply_audio_clip_fades(clip, clip_start, clip_len, absolute_from, out);
            #[cfg(feature = "plugins")]
            if has_clip_plugins
                && let Ok(processed) =
                    self.process_clip_plugin_runtime_segment(clip, out, absolute_from, request_len)
            {
                *out = processed;
            }
            return Some(());
        }

        // Reversed playback reads the source backwards, which the streaming
        // rings cannot do; read the needed window and walk it in reverse.
        #[cfg(all(test, feature = "audio"))]
        if clip.reversed && !matches!(buffer.as_ref(), AudioClipBuffer::Buffered { .. }) {
            let clip_channels = buffer_channel_count(&buffer);
            let total_frames = match buffer.as_ref() {
                #[cfg(feature = "audio")]
                AudioClipBuffer::Streaming(stream) => stream
                    .total_frames()
                    .map(|t| t as usize)
                    .unwrap_or(usize::MAX),
                AudioClipBuffer::SeekableStreaming(stream) => stream
                    .total_frames()
                    .map(|t| t as usize)
                    .unwrap_or(usize::MAX),
                #[cfg(any(feature = "audio", test))]
                AudioClipBuffer::Buffered { .. } => unreachable!(),
            };
            let source_end = clip.offset.saturating_add(clip_len).min(total_frames);
            let local_start = absolute_from.saturating_sub(clip_start);
            reset_channel_buffers(out, self.audio.ins.len().max(1), request_len);
            let input_blocks: &mut Vec<Vec<f32>> = out;
            if source_end > clip.offset && local_start < clip_len {
                // Window covers [clip.offset, source_end); frame k of the
                // window is file frame clip.offset + k, read backwards.
                let mut window = std::mem::take(&mut self.rt.clip_window_scratch);
                let mut bytes = std::mem::take(&mut self.rt.clip_window_bytes);
                let mut interleaved = std::mem::take(&mut self.rt.clip_window_interleaved);
                let channels = clip_sample_window(
                    &buffer,
                    clip.offset,
                    source_end.saturating_sub(clip.offset),
                    &mut window,
                    &mut bytes,
                    &mut interleaved,
                );
                self.rt.clip_window_scratch = window;
                self.rt.clip_window_bytes = bytes;
                self.rt.clip_window_interleaved = interleaved;
                channels?;
                let window = &self.rt.clip_window_scratch;
                let window_frames = window.first().map(|p| p.len()).unwrap_or(0);
                for (in_channel, block) in input_blocks.iter_mut().enumerate() {
                    let source_channel = if clip_channels == 1 {
                        0
                    } else if in_channel < clip_channels {
                        in_channel
                    } else {
                        continue;
                    };
                    let plane = window.get(source_channel);
                    for (i, sample) in block.iter_mut().enumerate().take(request_len) {
                        // Mirror of the Buffered reversed index:
                        // clip_idx = source_end - (local_start + i) - 1.
                        let Some(window_idx) = usize::try_from(
                            (window_frames as i64)
                                .saturating_sub(local_start as i64 + i as i64 + 1),
                        )
                        .ok() else {
                            break;
                        };
                        *sample = plane
                            .and_then(|p| p.get(window_idx))
                            .copied()
                            .unwrap_or(0.0);
                    }
                }
            }
            if clip.gain_db != 0.0 {
                let gain = 10.0f32.powf(clip.gain_db / 20.0);
                for channel in &mut *input_blocks {
                    crate::simd::mul_inplace(channel, gain);
                }
            }
            Self::apply_audio_clip_fades(clip, clip_start, clip_len, absolute_from, input_blocks);
            #[cfg(feature = "plugins")]
            if has_clip_plugins
                && let Ok(processed) = self.process_clip_plugin_runtime_segment(
                    clip,
                    input_blocks,
                    absolute_from,
                    request_len,
                )
            {
                *input_blocks = processed;
            }
            return Some(());
        }

        match buffer.as_ref() {
            #[cfg(all(test, feature = "audio"))]
            AudioClipBuffer::Streaming(stream) => {
                let clip_channels = stream.channels().max(1);
                let input_count = self.audio.ins.len().max(1);
                let local_start = absolute_from.saturating_sub(clip_start);
                let source_from = clip.offset.saturating_add(local_start);
                if self
                    .offline_random_access
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    self.read_clip_window_offline(&buffer, source_from, request_len, clip_channels);
                } else {
                    let stream_blocks = &mut self.rt.clip_render_stream_scratch;
                    reset_channel_buffers(stream_blocks, clip_channels, request_len);
                    stream.read_frames(source_from, request_len, stream_blocks);
                }
                let stream_blocks = &mut self.rt.clip_render_stream_scratch;
                reset_channel_buffers(out, input_count, request_len);
                for (in_channel, block) in out.iter_mut().enumerate() {
                    let source_channel = if clip_channels == 1 {
                        0
                    } else if in_channel < clip_channels {
                        in_channel
                    } else {
                        continue;
                    };
                    block.copy_from_slice(&stream_blocks[source_channel]);
                }
            }
            #[cfg(all(test, feature = "audio"))]
            AudioClipBuffer::SeekableStreaming(stream) => {
                let clip_channels = stream.channels().max(1);
                let input_count = self.audio.ins.len().max(1);
                let local_start = absolute_from.saturating_sub(clip_start);
                let source_from = clip.offset.saturating_add(local_start);
                if self
                    .offline_random_access
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    self.read_clip_window_offline(&buffer, source_from, request_len, clip_channels);
                } else {
                    let stream_blocks = &mut self.rt.clip_render_stream_scratch;
                    reset_channel_buffers(stream_blocks, clip_channels, request_len);
                    stream.read_frames(source_from, request_len, stream_blocks);
                }
                let stream_blocks = &mut self.rt.clip_render_stream_scratch;
                reset_channel_buffers(out, input_count, request_len);
                for (in_channel, block) in out.iter_mut().enumerate() {
                    let source_channel = if clip_channels == 1 {
                        0
                    } else if in_channel < clip_channels {
                        in_channel
                    } else {
                        continue;
                    };
                    block.copy_from_slice(&stream_blocks[source_channel]);
                }
            }
            AudioClipBuffer::Buffered { channels, samples } => {
                let channels = (*channels).max(1);
                let total_frames = samples.len() / channels;
                tracing::debug!(
                    "render_audio_clip_segment buffer '{}' channels={} total_frames={} first_sample={} max_abs={}",
                    playback_name,
                    channels,
                    total_frames,
                    samples.first().copied().unwrap_or(0.0),
                    samples
                        .iter()
                        .map(|s| s.abs())
                        .fold(0.0_f32, |a, b| a.max(b))
                );
                if total_frames == 0 {
                    return None;
                }
                reset_channel_buffers(out, self.audio.ins.len().max(1), request_len);
                for (in_channel, block) in
                    out.iter_mut().enumerate().take(self.audio.ins.len().max(1))
                {
                    let source_channel = if channels == 1 {
                        0
                    } else if in_channel < channels {
                        in_channel
                    } else {
                        continue;
                    };
                    let local_start = absolute_from.saturating_sub(clip_start);
                    let start_clip_idx = local_start.saturating_add(clip.offset);
                    if !clip.reversed && start_clip_idx >= total_frames {
                        continue;
                    }
                    if clip.reversed {
                        let source_end = clip.offset.saturating_add(clip_len).min(total_frames);
                        if source_end <= clip.offset || local_start >= clip_len {
                            continue;
                        }
                        let len = request_len
                            .min(clip_len.saturating_sub(local_start))
                            .min(source_end)
                            .min(block.len());
                        for (i, sample) in block.iter_mut().enumerate().take(len) {
                            let Some(clip_idx) =
                                source_end.checked_sub(local_start.saturating_add(i) + 1)
                            else {
                                break;
                            };
                            *sample = samples[clip_idx * channels + source_channel];
                        }
                    } else {
                        let max_copy = total_frames.saturating_sub(start_clip_idx);
                        if channels == 1 {
                            let len = request_len.min(max_copy).min(block.len());
                            let src_start = start_clip_idx;
                            block[..len].copy_from_slice(&samples[src_start..src_start + len]);
                        } else {
                            for (i, sample) in
                                block.iter_mut().enumerate().take(request_len.min(max_copy))
                            {
                                let clip_idx = start_clip_idx + i;
                                *sample = samples[clip_idx * channels + source_channel];
                            }
                        }
                    }
                }
            }
        }
        if clip.gain_db != 0.0 {
            let gain = 10.0f32.powf(clip.gain_db / 20.0);
            for channel in &mut *out {
                crate::simd::mul_inplace(channel, gain);
            }
        }
        Self::apply_audio_clip_fades(clip, clip_start, clip_len, absolute_from, out);
        #[cfg(feature = "plugins")]
        if has_clip_plugins
            && let Ok(processed) =
                self.process_clip_plugin_runtime_segment(clip, out, absolute_from, request_len)
        {
            *out = processed;
        }
        Some(())
    }
}
