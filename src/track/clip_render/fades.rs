use super::*;

impl TrackData {
    pub(crate) fn apply_audio_clip_fades(
        clip: &crate::audio::clip::AudioClip,
        absolute_clip_start: usize,
        clip_len: usize,
        absolute_from: usize,
        samples: &mut [Vec<f32>],
    ) {
        if !clip.fade_enabled {
            return;
        }
        for channel in samples.iter_mut() {
            let channel_len = channel.len();
            let fade_in_start = absolute_clip_start.saturating_sub(absolute_from);
            let fade_in_end = (absolute_clip_start + clip.fade_in_samples)
                .saturating_sub(absolute_from)
                .min(channel_len);
            if fade_in_start < fade_in_end {
                let dt = 1.0 / clip.fade_in_samples.max(1) as f32;
                let start_t =
                    (absolute_from + fade_in_start).saturating_sub(absolute_clip_start) as f32 * dt;
                crate::simd::apply_fade_in_inplace(
                    &mut channel[fade_in_start..fade_in_end],
                    start_t,
                    dt,
                );
            }
            let fade_out_start = (absolute_clip_start
                + clip_len.saturating_sub(clip.fade_out_samples))
            .saturating_sub(absolute_from);
            let fade_out_end = (absolute_clip_start + clip_len)
                .saturating_sub(absolute_from)
                .min(channel_len);
            if fade_out_start < fade_out_end {
                let dt = 1.0 / clip.fade_out_samples.max(1) as f32;
                let start_t = (absolute_from + fade_out_start).saturating_sub(
                    absolute_clip_start + clip_len.saturating_sub(clip.fade_out_samples),
                ) as f32
                    * dt;
                crate::simd::apply_fade_out_inplace(
                    &mut channel[fade_out_start..fade_out_end],
                    start_t,
                    dt,
                );
            }
        }
    }

    pub(super) fn render_grooved_audio_clip(
        &mut self,
        clip: &crate::audio::clip::AudioClip,
        buffer: &Arc<AudioClipBuffer>,
        clip_start: usize,
        absolute_from: usize,
        request_len: usize,
        out: &mut Vec<Vec<f32>>,
    ) -> Option<()> {
        let settings = clip.groove.clone()?;
        let input_count = self.audio.ins.len().max(1);
        let channels = effective_channels_for(buffer_channel_count(buffer), input_count).min(2);
        let key = format!("{}:{}:{clip_start}", clip.id, clip.name);
        let bpm = self.rt.tempo_bpm;
        let valid = self
            .rt
            .clip_groove_shifters
            .get(&key)
            .is_some_and(|cached| {
                cached.start == clip_start
                    && cached.end == clip.end
                    && cached.offset == clip.offset
                    && cached.settings == settings
                    && cached.bpm == bpm
            });
        let seed = if clip.id.is_empty() {
            clip.name.clone()
        } else {
            clip.id.clone()
        };
        let mut cached = if valid {
            self.rt.clip_groove_shifters.remove(&key)?
        } else {
            CachedClipGrooveShifter {
                start: clip_start,
                end: clip.end,
                offset: clip.offset,
                settings: settings.clone(),
                bpm,
                shifter: crate::groove::LiveGrooveShifter::new(
                    crate::groove::LiveGrooveShifterConfig {
                        sample_rate: self.sample_rate.round().max(1.0) as usize,
                        channels,
                        settings: settings.clone(),
                        bpm,
                        seed: seed.clone(),
                        clip_start,
                        source_offset: clip.offset,
                    },
                    absolute_from,
                )
                .ok()?,
            }
        };
        let mut window = std::mem::take(&mut self.rt.clip_window_scratch);
        let mut bytes = std::mem::take(&mut self.rt.clip_window_bytes);
        let mut window_interleaved = std::mem::take(&mut self.rt.clip_window_interleaved);
        let rendered =
            cached
                .shifter
                .render(absolute_from, request_len, |start, channel, samples| {
                    let source_channels = clip_sample_window(
                        buffer,
                        start,
                        samples.len(),
                        &mut window,
                        &mut bytes,
                        &mut window_interleaved,
                    )
                    .unwrap_or(1);
                    let source_channel = if source_channels == 1 { 0 } else { channel };
                    samples.fill(0.0);
                    if let Some(plane) = window.get(source_channel) {
                        samples.copy_from_slice(plane);
                    }
                });
        self.rt.clip_window_scratch = window;
        self.rt.clip_window_bytes = bytes;
        self.rt.clip_window_interleaved = window_interleaved;
        match rendered {
            Ok(rendered) => {
                reset_channel_buffers(out, input_count, request_len);
                for (channel, block) in out.iter_mut().enumerate().take(channels) {
                    let source_channel = if channels == 1 { 0 } else { channel };
                    block.copy_from_slice(&rendered[source_channel][..request_len]);
                }
                self.rt.clip_groove_shifters.insert(key, cached);
                Some(())
            }
            Err(error) => {
                tracing::warn!("Groove rendering failed for '{}': {error}", clip.name);
                None
            }
        }
    }

    pub(crate) fn render_audio_clip_segment(
        &mut self,
        clip: &crate::audio::clip::AudioClip,
        parent_start: usize,
        absolute_from: usize,
        request_len: usize,
        #[cfg(feature = "plugins")] active_clip_plugin_keys: &mut HashSet<Arc<str>>,
        out: &mut Vec<Vec<f32>>,
    ) -> Option<()> {
        let clip_start = parent_start.saturating_add(clip.start);
        let clip_len = clip.end.saturating_sub(clip.start);
        self.render_audio_clip_segment_range(
            clip,
            (clip_start, clip_len),
            absolute_from,
            request_len,
            #[cfg(feature = "plugins")]
            active_clip_plugin_keys,
            out,
        )
    }
}
