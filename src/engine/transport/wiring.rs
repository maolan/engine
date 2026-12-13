use super::*;

impl Engine {
    pub(crate) fn ensure_metronome_wiring(&mut self) {
        let Some(track) = self
            .state_snapshot
            .load_full()
            .tracks
            .get(Self::METRONOME_TRACK)
            .cloned()
        else {
            return;
        };
        let frames = self.current_cycle_samples();
        let (_, changed) = track.lock().ensure_metronome_source(frames);
        if changed {
            self.plan_builder.mark_dirty();
        }
    }
}
