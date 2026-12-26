use super::*;

impl Engine {
    pub(crate) fn record_discard_seed(
        capture_frame: Option<i64>,
        transport_position: usize,
        buffer_size: usize,
        input_latency: usize,
    ) -> usize {
        match capture_frame {
            Some(frame) => (frame - transport_position as i64).max(0) as usize,
            None => buffer_size.saturating_add(input_latency),
        }
    }

    /// Seed `discard_remaining_frames` for a take starting at the current
    /// transport position. Runs synchronously on the engine dispatcher.
    pub(crate) fn seed_record_start_discard(&mut self) {
        if self.hw_driver_info.is_some_and(|info| info.fresh_capture) {
            self.recording.discard_remaining_frames = 0;
            return;
        }
        let buffer_size = self.current_cycle_samples();
        let input_latency = self.transport.hw_input_latency_frames;
        let position = self.transport.transport_sample;
        let capture_frame = self.current_capture_frame();
        let seed = Self::record_discard_seed(capture_frame, position, buffer_size, input_latency);
        let cap = self
            .hw_driver_info
            .map(|info| info.capture_buffer_frames)
            .unwrap_or(0);
        self.recording.discard_remaining_frames = Self::clamp_record_discard_seed(seed, cap);
    }

    /// Bound a discard seed by the capture buffer capacity. Backend capture
    /// counters are monotonic since device open and do not follow transport
    /// rewinds, so after the first stop/rewind the raw seed can sit
    /// arbitrarily far ahead of the transport position and would swallow
    /// every later take entirely. Only up to one capture buffer of audio can
    /// still be pending at a take start, so the seed is bounded by it.
    /// `cap == 0` means the capacity is unknown and the seed passes through.
    pub(crate) fn clamp_record_discard_seed(seed: usize, cap: usize) -> usize {
        if cap > 0 { seed.min(cap) } else { seed }
    }

    /// Split one transport segment at the take-start discard: returns
    /// `(skip, start, offset, keep)` — how many captured frames to drop, the
    /// shifted take `start_sample`, the shifted capture buffer offset, and
    /// the kept length. Advancing both start and buffer offset preserves the
    /// alignment of the retained audio.
    pub(crate) fn segment_discard_split(
        discard: usize,
        segment_start: usize,
        frame_offset: usize,
        segment_len: usize,
    ) -> (usize, usize, usize, usize) {
        let skip = discard.min(segment_len);
        (
            skip,
            segment_start.saturating_add(skip),
            frame_offset.saturating_add(skip),
            segment_len - skip,
        )
    }

    pub(crate) fn recording_segments_for_cycle(
        &self,
        frames: usize,
        extra_input_latency: usize,
    ) -> Vec<(usize, usize, usize)> {
        // Capture is input-latency behind the audible timeline, which is
        // itself output-latency behind the render clock. Apply calibrated and
        // per-track input latency here so live stripes, punch/loop boundaries
        // and saved audio share a timeline.
        let delay = self
            .transport
            .hw_output_latency_frames
            .saturating_add(self.transport.hw_input_latency_frames)
            .saturating_add(extra_input_latency);
        let (origin, elapsed) = self
            .transport
            .render_clock
            .unwrap_or((0, self.transport.transport_sample));
        let skip = delay.saturating_sub(elapsed).min(frames);
        let position = self.normalize_transport_position(
            origin.saturating_add(elapsed.saturating_add(skip).saturating_sub(delay)),
        );
        let segments: Vec<_> = self
            .cycle_segments_at(position, frames - skip)
            .into_iter()
            .map(|(start, end, offset)| (start, end, offset + skip))
            .collect();
        if !self.transport.punch_enabled {
            return segments;
        }
        let Some((punch_start, punch_end)) = self.transport.punch_range_samples else {
            return vec![];
        };
        if punch_end <= punch_start {
            return vec![];
        }
        let mut clipped = Vec::new();
        for (segment_start, segment_end, frame_offset) in segments {
            let start = segment_start.max(punch_start);
            let end = segment_end.min(punch_end);
            if end <= start {
                continue;
            }
            let clipped_offset = frame_offset.saturating_add(start.saturating_sub(segment_start));
            clipped.push((start, end, clipped_offset));
        }
        clipped
    }

    pub(crate) fn sanitize_file_stem(name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        for c in name.chars() {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                out.push(c);
            } else {
                out.push('_');
            }
        }
        if out.is_empty() {
            "track".to_string()
        } else {
            out
        }
    }

    pub(crate) fn next_recording_file_name(track_name: &str) -> String {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!(
            "{}_{}_{}.wav",
            Self::sanitize_file_stem(track_name),
            ts,
            crate::message::generate_clip_id()
        )
    }

    pub(crate) fn next_midi_recording_file_name(track_name: &str) -> String {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!(
            "{}_{}_{}.mid",
            Self::sanitize_file_stem(track_name),
            ts,
            crate::message::generate_clip_id()
        )
    }
}
