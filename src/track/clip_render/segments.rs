use super::*;

impl TrackData {
    pub(crate) fn cycle_segments_into(
        &self,
        frames: usize,
        segments: &mut Vec<(usize, usize, usize)>,
    ) {
        segments.clear();
        if frames == 0 {
            return;
        }
        if !self.rt.loop_enabled {
            segments.push((
                self.rt.transport_sample,
                self.rt.transport_sample.saturating_add(frames),
                0,
            ));
            return;
        }
        let Some((loop_start, loop_end)) = self.rt.loop_range_samples else {
            segments.push((
                self.rt.transport_sample,
                self.rt.transport_sample.saturating_add(frames),
                0,
            ));
            return;
        };
        if loop_end <= loop_start {
            segments.push((
                self.rt.transport_sample,
                self.rt.transport_sample.saturating_add(frames),
                0,
            ));
            return;
        }
        let mut remaining = frames;
        let mut out_offset = 0usize;
        let mut current = self.rt.transport_sample;
        while remaining > 0 {
            let segment_end_limit = loop_end;
            let take = segment_end_limit.saturating_sub(current).min(remaining);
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
    }

    #[cfg(test)]
    pub(crate) fn cycle_segments(&self, frames: usize) -> Vec<(usize, usize, usize)> {
        let mut segments = Vec::new();
        self.cycle_segments_into(frames, &mut segments);
        segments
    }
}
