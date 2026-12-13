use super::*;

impl Engine {
    pub(crate) fn undo_engine_state_inverse_transport(
        &self,
        action: &Action,
    ) -> Option<Vec<Action>> {
        match action {
            Action::SetTempo(_) => Some(vec![Action::SetTempo(self.transport.tempo_bpm)]),
            Action::SetLoopEnabled(_) => {
                Some(vec![Action::SetLoopEnabled(self.transport.loop_enabled)])
            }
            Action::SetLoopRange(_) => Some(vec![
                Action::SetLoopRange(self.transport.loop_range_samples),
                Action::SetLoopEnabled(self.transport.loop_enabled),
            ]),
            Action::SetPunchEnabled(_) => {
                Some(vec![Action::SetPunchEnabled(self.transport.punch_enabled)])
            }
            Action::SetPunchRange(_) => Some(vec![
                Action::SetPunchRange(self.transport.punch_range_samples),
                Action::SetPunchEnabled(self.transport.punch_enabled),
            ]),
            Action::SetMetronomeEnabled(_) => Some(vec![Action::SetMetronomeEnabled(
                self.transport.metronome_enabled,
            )]),
            Action::SetTimeSignature { .. } => Some(vec![Action::SetTimeSignature {
                numerator: self.transport.tsig_num,
                denominator: self.transport.tsig_denom,
            }]),
            Action::SetTempoMap { .. } => Some(vec![Action::SetTempoMap {
                tempo_points: self.transport.tempo_points.clone(),
                time_signature_points: self.transport.time_signature_points.clone(),
            }]),
            Action::SetClipPlaybackEnabled(_) => Some(vec![Action::SetClipPlaybackEnabled(
                self.transport.clip_playback_enabled,
            )]),
            _ => None,
        }
    }
}
