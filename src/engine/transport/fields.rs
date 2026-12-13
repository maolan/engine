use super::*;

impl TransportFields {
    pub(crate) fn timing_at_sample(&self, sample: usize) -> (f64, u16, u16) {
        let bpm = self
            .external_tempo_bpm
            .unwrap_or_else(|| {
                self.tempo_points
                    .iter()
                    .filter(|p| p.sample <= sample)
                    .max_by_key(|p| p.sample)
                    .map(|p| p.bpm)
                    .unwrap_or(self.tempo_bpm)
            })
            .max(1.0);
        let (num, den) = self
            .time_signature_points
            .iter()
            .filter(|p| p.sample <= sample)
            .max_by_key(|p| p.sample)
            .map(|p| (p.numerator.max(1), p.denominator.max(1)))
            .unwrap_or((self.tsig_num.max(1), self.tsig_denom.max(1)));
        (bpm, num, den)
    }

    pub(crate) fn normalize_transport_sample(&self, sample: usize) -> usize {
        if self.loop_enabled
            && let Some((loop_start, loop_end)) = self.loop_range_samples
            && loop_end > loop_start
            && sample >= loop_end
        {
            let loop_len = loop_end - loop_start;
            return loop_start + (sample - loop_start) % loop_len;
        }
        sample
    }
}

// ---------- Undo/history support (colocated in Phase 4; formerly the crate::history matches) ----------
/// Whether `action` is an undoable command owned by this feature
/// (colocated from `crate::history::should_record` in Phase 4).
pub(crate) fn undo_should_record(action: &Action) -> bool {
    matches!(
        action,
        Action::SetTempo(_)
            | Action::SetLoopEnabled(_)
            | Action::SetLoopRange(_)
            | Action::SetPunchEnabled(_)
            | Action::SetPunchRange(_)
            | Action::SetMetronomeEnabled(_)
            | Action::SetTimeSignature { .. }
            | Action::SetTempoMap { .. }
    )
}
