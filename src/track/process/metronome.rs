use super::*;

impl TrackData {
    /// Ensure the metronome source port exists, is large enough, and is
    /// connected to every audio output. Returns the source and whether the
    /// wiring changed (so the caller can mark the plan dirty).
    ///
    /// Called from the dispatcher at cycle top only — never from a worker
    /// thread: mutating `connections` from a worker races the plan builder
    /// (LOCKLESS.md Phase 5).
    pub(crate) fn ensure_metronome_source(
        &mut self,
        frames: usize,
    ) -> (Option<Arc<AudioIO>>, bool) {
        if self.name != "metronome" || self.audio.outs.is_empty() {
            return (None, false);
        }
        let mut changed = false;
        let needed = frames.max(1);
        let needs_new = self
            .metronome_source
            .load_full()
            .as_ref()
            .is_none_or(|src| src.buffer_size() < needed);
        if needs_new {
            self.metronome_source
                .store(Some(Arc::new(AudioIO::new(needed))));
            changed = true;
        }
        let Some(src) = self.metronome_source.load_full() else {
            return (None, changed);
        };
        for out in &self.audio.outs {
            if !out.connections().iter().any(|conn| Arc::ptr_eq(conn, &src)) {
                Self::connect_directed_audio(&src, out);
                changed = true;
            }
        }
        if changed {
            self.invalidate_audio_route_cache();
        }
        (Some(src), changed)
    }

    pub(crate) fn metronome_source(&self) -> Option<Arc<AudioIO>> {
        self.metronome_source.load_full()
    }

    pub(crate) fn synthesize_metronome_into_buffer(&mut self, buf: &mut [f32]) {
        buf.fill(0.0);
        let frames = buf.len();
        if !self.metronome_enabled() || !self.rt.clip_playback_enabled || frames == 0 {
            return;
        }
        let metronome_gain = 10.0_f32.powf((-Self::METRONOME_DEFAULT_LEVEL_DB) / 20.0);
        let sample_rate = self.sample_rate.max(1.0);
        let denom = self.rt.tsig_denom.max(1) as f64;
        let beats_per_bar = self.rt.tsig_num.max(1) as u64;
        let samples_per_beat = ((sample_rate * 60.0) / self.rt.tempo_bpm.max(1.0)) * (4.0 / denom);
        if !samples_per_beat.is_finite() || samples_per_beat <= 1.0 {
            return;
        }
        let mut segments = std::mem::take(&mut self.rt.cycle_segments_scratch);
        self.cycle_segments_into(frames, &mut segments);
        for &(seg_start, seg_end, frame_offset) in &segments {
            if seg_end <= seg_start {
                continue;
            }
            let mut beat_idx = ((seg_start as f64) / samples_per_beat).ceil() as u64;
            loop {
                let beat_sample = (beat_idx as f64 * samples_per_beat).round() as usize;
                if beat_sample >= seg_end {
                    break;
                }
                if beat_sample >= seg_start {
                    let hit_frame = frame_offset + (beat_sample - seg_start);
                    if hit_frame < frames {
                        let accented = beat_idx.is_multiple_of(beats_per_bar);
                        let freq = if accented { 1_760.0_f32 } else { 1_320.0_f32 };
                        let amp = if accented { 0.30_f32 } else { 0.22_f32 } * metronome_gain;
                        let click_len = ((sample_rate as usize) / 50).max(64);
                        let phase_step = core::f32::consts::TAU * (freq / sample_rate as f32);
                        let end = (hit_frame + click_len).min(frames).min(buf.len());
                        for (n, buf_n) in buf
                            .iter_mut()
                            .enumerate()
                            .skip(hit_frame)
                            .take(end - hit_frame)
                        {
                            let t = (n - hit_frame) as f32;
                            let env = (-t / (click_len as f32 * 0.28)).exp();
                            let s = (t * phase_step).sin() * amp * env;
                            *buf_n = (*buf_n + s).clamp(-1.0, 1.0);
                        }
                    }
                }
                beat_idx = beat_idx.saturating_add(1);
            }
        }
        self.rt.cycle_segments_scratch = segments;
    }
}
