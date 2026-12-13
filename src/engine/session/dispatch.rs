use super::*;

impl Engine {
    pub(crate) async fn handle_session_request(&mut self, a: Action) -> bool {
        match a {
            Action::Session(ref session_action) => {
                self.handle_session_action(session_action.clone()).await;
            }
            Action::SetClipPlaybackEnabled(enabled) => {
                self.transport.clip_playback_enabled = enabled;
                self.bump_prepare_generation();
                for track in self.state_snapshot.load_full().tracks.values() {
                    track.lock().set_clip_playback_enabled(enabled);
                }
            }
            Action::SetSessionClipPlaybackEnabled(enabled) => {
                self.transport.session_clip_playback_enabled = enabled;
                self.bump_prepare_generation();
                for track in self.state_snapshot.load_full().tracks.values() {
                    track.lock().set_session_clip_playback_enabled(enabled);
                }
            }
            Action::SetSessionPath(ref path) => {
                self.session.session_dir = Some(Path::new(path).to_path_buf());
                self.ensure_session_subdirs();
                #[cfg(unix)]
                let _lv2_dir = self.session_plugins_dir();
                for track in self.state_snapshot.load_full().tracks.values() {
                    track
                        .lock()
                        .set_session_base_dir(self.session.session_dir.clone());
                }
            }
            Action::SessionArmMidiLearn { ref target } => {
                self.midi_learn.pending_session_midi_learn = Some(target.clone());
            }
            Action::TrackSetSessionSlot { .. } => {
                if Self::box_bool(self.handle_track_set_session_slot(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetSessionSlotGroove { .. } => {
                if self.handle_track_set_session_slot_groove(a.clone()).await {
                    return true;
                }
            }
            Action::TrackSetSessionSlotPlayEnabled { .. } => {
                if self
                    .handle_track_set_session_slot_play_enabled(a.clone())
                    .await
                {
                    return true;
                }
            }
            Action::TrackSetSessionSlotStopEnabled { .. }
                if self
                    .handle_track_set_session_slot_stop_enabled(a.clone())
                    .await =>
            {
                return true;
            }
            _ => {}
        }
        false
    }
}

// ---------- Undo/history support (colocated in Phase 4; formerly the crate::history matches) ----------
/// Whether `action` is an undoable command owned by this feature
/// (colocated from `crate::history::should_record` in Phase 4).
pub(crate) fn undo_should_record(action: &Action) -> bool {
    matches!(
        action,
        Action::TrackSetSessionSlot { .. }
            | Action::TrackSetSessionSlotGroove { .. }
            | Action::TrackSetSessionSlotPlayEnabled { .. }
            | Action::TrackSetSessionSlotStopEnabled { .. }
    )
}

/// State-based inverse constructor for this feature's commands
/// (colocated from `crate::history::create_inverse_action` in Phase 4).
pub(crate) fn undo_inverse(action: &Action, state: &State) -> Option<Action> {
    match action {
        Action::TrackSetSessionSlot {
            track_name,
            scene_index,
            clip_id: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            Some(Action::TrackSetSessionSlot {
                track_name: track_name.clone(),
                scene_index: *scene_index,
                clip_id: track_lock
                    .rt
                    .session_slots
                    .get(scene_index)
                    .map(|slot| slot.clip_id.clone()),
            })
        }

        Action::TrackSetSessionSlotGroove {
            track_name,
            scene_index,
            groove: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            Some(Action::TrackSetSessionSlotGroove {
                track_name: track_name.clone(),
                scene_index: *scene_index,
                groove: track_lock
                    .rt
                    .session_slots
                    .get(scene_index)
                    .and_then(|slot| slot.groove.clone()),
            })
        }

        Action::TrackSetSessionSlotPlayEnabled {
            track_name,
            scene_index,
            enabled: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let enabled = track_lock
                .rt
                .session_slots
                .get(scene_index)
                .map(|slot| slot.play_enabled)
                .unwrap_or(true);
            Some(Action::TrackSetSessionSlotPlayEnabled {
                track_name: track_name.clone(),
                scene_index: *scene_index,
                enabled,
            })
        }

        Action::TrackSetSessionSlotStopEnabled {
            track_name,
            scene_index,
            enabled: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let enabled = track_lock
                .rt
                .session_slots
                .get(scene_index)
                .map(|slot| slot.stop_enabled)
                .unwrap_or(false);
            Some(Action::TrackSetSessionSlotStopEnabled {
                track_name: track_name.clone(),
                scene_index: *scene_index,
                enabled,
            })
        }
        _ => None,
    }
}

/// Multi-action inverse constructor for this feature's commands
/// (colocated from `crate::history::create_inverse_actions` in Phase 4).
pub(crate) fn undo_inverse_actions(action: &Action, state: &State) -> Option<Vec<Action>> {
    undo_inverse(action, state).map(|a| vec![a])
}
