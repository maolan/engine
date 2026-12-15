use super::*;

impl Engine {
    pub(crate) async fn handle_set_record_enabled(&mut self, a: Action) -> bool {
        let Action::SetRecordEnabled(enabled) = a else {
            return false;
        };

        self.recording.record_enabled = enabled;
        self.bump_prepare_generation();
        if enabled && self.transport.playing {
            // Seed synchronously on the engine side: a message would race
            // the prepare generation and the first captured cycles.
            self.seed_record_start_discard();
        }
        if !enabled {
            if self.transport.awaiting_hwfinished {
                self.append_recorded_cycle();
            }
            if self.transport.playing {
                let completed_audio =
                    std::mem::take(&mut self.recording.completed_audio_recordings);
                for (track_name, rec) in completed_audio {
                    self.schedule_audio_recording(track_name, rec);
                }
                let audio = std::mem::take(&mut self.recording.audio_recordings);
                for (track_name, rec) in audio {
                    self.schedule_audio_recording(track_name, rec);
                }
                let completed_midi = std::mem::take(&mut self.recording.completed_midi_recordings);
                for (track_name, rec) in completed_midi {
                    self.schedule_midi_recording(track_name, rec);
                }
                let midi = std::mem::take(&mut self.recording.midi_recordings);
                for (track_name, rec) in midi {
                    self.schedule_midi_recording(track_name, rec);
                }
            } else {
                self.flush_recordings().await;
            }
        } else if self.session.session_dir.is_none() {
            self.notify_clients(Err(
                "Recording enabled but session path is not set".to_string()
            ))
            .await;
        }

        false
    }
}

impl Engine {
    /// Recording-related request arms: record enable, step recording, arm
    /// toggling.
    pub(crate) async fn handle_recording_request(&mut self, a: Action) -> bool {
        match a {
            Action::SetRecordEnabled(..) => {
                if Self::box_bool(self.handle_set_record_enabled(a.clone())).await {
                    return true;
                }
            }
            Action::SetStepRecording(enabled) => {
                self.recording.step_recording_enabled = enabled;
            }
            Action::TrackToggleArm(..)
                if Self::box_bool(self.handle_track_toggle_arm(a.clone())).await =>
            {
                return true;
            }
            _ => {}
        }
        false
    }
}

impl Engine {
    /// Engine-state inverse for the record-enable toggle (colocated from
    /// `prepare_inverse_actions` in Phase 4).
    pub(crate) fn undo_engine_state_inverse_recording(
        &self,
        action: &Action,
    ) -> Option<Vec<Action>> {
        match action {
            Action::SetRecordEnabled(_) => Some(vec![Action::SetRecordEnabled(
                self.recording.record_enabled,
            )]),
            _ => None,
        }
    }
}
