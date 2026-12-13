use super::*;

impl TrackData {
    #[cfg(feature = "plugins")]
    pub(crate) fn ensure_clip_plugin_runtime(
        &mut self,
        clip_idx: usize,
        channels: usize,
    ) -> Result<&mut ClipPluginRuntime, String> {
        let clip = self.audio.clips().get(clip_idx).cloned().ok_or_else(|| {
            format!(
                "Track '{}' has no audio clip at index {}",
                self.name, clip_idx
            )
        })?;
        if clip.plugin_graph_json.is_none() {
            return Err(format!(
                "Track '{}' clip {} has no plugin graph",
                self.name, clip_idx
            ));
        }
        let runtime_key = Self::clip_plugin_runtime_key(&clip, channels, channels);
        if !self.rt.clip_plugin_tracks.contains_key(&runtime_key) {
            let runtime =
                self.build_clip_plugin_runtime(&clip, channels, self.process_block_size())?;
            self.rt
                .clip_plugin_tracks
                .insert(runtime_key.clone(), runtime);
        }
        let runtime = self
            .rt
            .clip_plugin_tracks
            .get_mut(&runtime_key)
            .ok_or_else(|| "Missing clip plugin runtime".to_string())?;
        Ok(runtime)
    }

    pub(crate) fn pitch_shift_for_sample(
        clip: &crate::audio::clip::AudioClip,
        sample: usize,
        inertia_samples: usize,
    ) -> f32 {
        if clip.pitch_correction_points.is_empty() {
            return 0.0;
        }
        let mut points = clip.pitch_correction_points.iter().collect::<Vec<_>>();
        points.sort_by_key(|point| point.start_sample);
        let mut previous_shift = points[0].target_midi_pitch - points[0].detected_midi_pitch;
        if sample < points[0].start_sample {
            return previous_shift;
        }
        for point in points {
            let target_shift = point.target_midi_pitch - point.detected_midi_pitch;
            if sample < point.start_sample {
                break;
            }
            if inertia_samples > 0
                && sample < point.start_sample.saturating_add(inertia_samples)
                && (target_shift - previous_shift).abs() > f32::EPSILON
            {
                let t = (sample - point.start_sample) as f32 / inertia_samples as f32;
                return previous_shift + (target_shift - previous_shift) * t.clamp(0.0, 1.0);
            }
            previous_shift = target_shift;
        }
        previous_shift
    }

    #[cfg(test)]
    pub(crate) fn insert_audio_clip_buffer_for_test(
        &mut self,
        name: &str,
        buffer: std::sync::Arc<crate::track::AudioClipBuffer>,
    ) {
        self.rt.audio_clip_cache.insert(name.to_string(), buffer);
    }

    pub(crate) fn preload_audio_clip_cache(&mut self) {
        // Every clip now streams, so each preloaded clip spawns a producer
        // thread. A global cap (`streaming::MAX_STREAMING_PRODUCERS`) bounds
        // the total thread count across the engine; clips beyond the cap
        // fall back to a whole-file buffered decode when loaded, trading RAM
        // for thread count rather than spawning unbounded producers.
        let missing: Vec<String> = self
            .audio
            .clips()
            .iter()
            .filter_map(|clip| {
                let clip_name = Self::clip_playback_name(clip);
                if self.rt.audio_clip_cache.contains_key(clip_name) {
                    None
                } else {
                    Some(clip_name.to_string())
                }
            })
            .collect();
        if !missing.is_empty() {
            let started = std::time::Instant::now();
            for clip_name in missing {
                let clip_started = std::time::Instant::now();
                let result = self.clip_buffer(&clip_name);
                let elapsed = clip_started.elapsed().as_secs_f64() * 1000.0;
                tracing::debug!(
                    "Preloaded clip '{}' in {:.1}ms (found={})",
                    clip_name,
                    elapsed,
                    result.is_some()
                );
            }
            let total = started.elapsed().as_secs_f64() * 1000.0;
            if total > 20.0 {
                tracing::warn!(
                    "Slow preload_audio_clip_cache for track '{}' took {:.1}ms for {} clips",
                    self.name,
                    total,
                    self.audio.clips().len()
                );
            }
        }
    }
}
