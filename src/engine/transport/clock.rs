use super::*;

impl Engine {
    pub(crate) fn external_transport_position_owned(&self) -> bool {
        self.hw_midi.timecode_enabled || self.hw_midi.midi_clock_input_enabled
    }

    pub(crate) fn transport_loop_enabled(&self) -> bool {
        self.transport.loop_enabled && !self.external_transport_position_owned()
    }

    pub(crate) fn normalize_transport_position(&self, sample: usize) -> usize {
        if self.external_transport_position_owned() {
            sample
        } else {
            self.transport.normalize_transport_sample(sample)
        }
    }

    pub(crate) fn update_global_tempo_from_map(&mut self) {
        let (bpm, num, den) = self.transport.timing_at_sample(0);
        self.transport.tempo_bpm = bpm;
        self.transport.tsig_num = num;
        self.transport.tsig_denom = den;
        self.bump_prepare_generation();
    }

    /// Rendering starts at the requested sample immediately; the audible
    /// playhead begins advancing once that audio has traversed the output path.
    pub(crate) fn audible_transport_sample(&self) -> usize {
        self.audible_transport_sample_after(0)
    }

    pub(super) fn audible_transport_sample_after(&self, frames: usize) -> usize {
        match self.transport.render_clock {
            Some((origin, elapsed)) if self.transport.transport_running => self
                .normalize_transport_position(
                    origin.saturating_add(
                        elapsed
                            .saturating_add(frames)
                            .saturating_sub(self.transport.hw_output_latency_frames),
                    ),
                ),
            _ => self.normalize_transport_position(
                self.transport.transport_sample.saturating_add(frames),
            ),
        }
    }

    pub(crate) fn restart_render_clock(&mut self) {
        self.transport.render_clock = Some((self.transport.transport_sample, 0));
    }

    pub(crate) fn correct_external_transport_position(&mut self, target: usize) {
        let audible = self.audible_transport_sample();
        let drift = target.abs_diff(audible);
        let adjustment = drift.min(self.current_cycle_samples().max(1));
        if adjustment == 0 {
            return;
        }
        let adjust = |sample: usize| {
            if target >= audible {
                sample.saturating_add(adjustment)
            } else {
                sample.saturating_sub(adjustment)
            }
        };
        self.transport.transport_sample = adjust(self.transport.transport_sample);
        if let Some((origin, _)) = self.transport.render_clock.as_mut() {
            *origin = adjust(*origin);
        }
        self.publish_transport_snapshot();
    }

    pub(crate) fn advance_render_clock(&mut self, frames: usize) {
        if let Some((_, elapsed)) = self.transport.render_clock.as_mut() {
            *elapsed = elapsed.saturating_add(frames);
        }
    }

    pub(super) fn stop_render_clock(&mut self) {
        self.transport.transport_sample = self.audible_transport_sample();
        self.transport.render_clock = None;
    }

    pub(crate) fn active_transport_sample(&self) -> usize {
        if self.transport.session_clip_playback_enabled && self.transport.playing {
            self.transport.session_transport_sample
        } else {
            self.transport.transport_sample
        }
    }

    pub(crate) fn scheduled_loop_wrap_for_next_cycle(&self) -> Option<(usize, usize, usize)> {
        if !self.transport.playing || !self.transport_loop_enabled() {
            return None;
        }
        let (loop_start, loop_end) = self.transport.loop_range_samples?;
        let position = self.audible_transport_sample();
        if loop_end <= loop_start || position >= loop_end {
            return None;
        }
        let cycle_samples = self.current_cycle_samples();
        if cycle_samples == 0 {
            return None;
        }
        let next = self.audible_transport_sample_after(cycle_samples);
        if next >= position {
            return None;
        }
        let after_frames = loop_end.saturating_sub(position);
        Some((after_frames, loop_start, next))
    }

    pub(crate) fn cycle_segments_at(
        &self,
        position: usize,
        frames: usize,
    ) -> Vec<(usize, usize, usize)> {
        if frames == 0 {
            return vec![];
        }
        if !self.transport_loop_enabled() {
            return vec![(position, position.saturating_add(frames), 0)];
        }
        let Some((loop_start, loop_end)) = self.transport.loop_range_samples else {
            return vec![(position, position.saturating_add(frames), 0)];
        };
        if loop_end <= loop_start {
            return vec![(position, position.saturating_add(frames), 0)];
        }
        let mut segments = Vec::new();
        let mut remaining = frames;
        let mut out_offset = 0usize;
        let mut current = position;
        while remaining > 0 {
            let take = loop_end.saturating_sub(current).min(remaining);
            if take == 0 {
                current = loop_start;
                continue;
            }
            segments.push((current, current.saturating_add(take), out_offset));
            out_offset = out_offset.saturating_add(take);
            remaining -= take;
            current = if remaining > 0 {
                loop_start
            } else {
                current.saturating_add(take)
            };
        }
        segments
    }

    pub(crate) fn set_osc_enabled_with<F>(
        &mut self,
        enabled: bool,
        start_server: F,
    ) -> Result<(), String>
    where
        F: FnOnce(Sender<Message>) -> Result<OscServer, String>,
    {
        if enabled {
            if self.osc_server.is_none() {
                self.osc_server = Some(start_server(self.tx.clone())?);
            }
        } else if let Some(mut server) = self.osc_server.take() {
            server.stop();
        }
        Ok(())
    }
}
