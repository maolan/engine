use super::*;

impl Engine {
    /// Engine-state inverses for global/session MIDI-learn bindings
    /// (colocated from `prepare_inverse_actions` in Phase 4).
    pub(crate) fn undo_engine_state_inverse_midi(&self, action: &Action) -> Option<Vec<Action>> {
        match action {
            Action::SetGlobalMidiLearnBinding { target, .. } => {
                let binding = match target {
                    crate::message::GlobalMidiLearnTarget::PlayPause => {
                        self.midi_learn.global_midi_learn_play_pause.clone()
                    }
                    crate::message::GlobalMidiLearnTarget::Stop => {
                        self.midi_learn.global_midi_learn_stop.clone()
                    }
                    crate::message::GlobalMidiLearnTarget::RecordToggle => {
                        self.midi_learn.global_midi_learn_record_toggle.clone()
                    }
                };
                Some(vec![Action::SetGlobalMidiLearnBinding {
                    target: *target,
                    binding,
                }])
            }
            Action::SetSessionMidiLearnBinding { target, .. } => {
                let binding = match target {
                    crate::message::SessionMidiLearnTarget::Slot {
                        track_name,
                        scene_index,
                    } => self
                        .midi_learn
                        .session_midi_learn_slots
                        .get(&(track_name.clone(), *scene_index))
                        .cloned(),
                    crate::message::SessionMidiLearnTarget::Scene(scene_index) => self
                        .midi_learn
                        .session_midi_learn_scenes
                        .get(scene_index)
                        .cloned(),
                    crate::message::SessionMidiLearnTarget::StopTrack(track_name) => self
                        .midi_learn
                        .session_midi_learn_stop_track
                        .get(track_name)
                        .cloned(),
                    crate::message::SessionMidiLearnTarget::StopAll => {
                        self.midi_learn.session_midi_learn_stop_all.clone()
                    }
                };
                Some(vec![Action::SetSessionMidiLearnBinding {
                    target: target.clone(),
                    binding,
                }])
            }
            _ => None,
        }
    }

    /// Extra inverse actions for `ClearAllMidiLearnBindings`: restore every
    /// bound global/session MIDI-learn binding (colocated from
    /// `prepare_inverse_actions` in Phase 4).
    pub(crate) fn undo_clear_midi_learn_extras(&self, out: &mut Vec<Action>) {
        if let Some(binding) = self.midi_learn.global_midi_learn_play_pause.clone() {
            out.push(Action::SetGlobalMidiLearnBinding {
                target: crate::message::GlobalMidiLearnTarget::PlayPause,
                binding: Some(binding),
            });
        }
        if let Some(binding) = self.midi_learn.global_midi_learn_stop.clone() {
            out.push(Action::SetGlobalMidiLearnBinding {
                target: crate::message::GlobalMidiLearnTarget::Stop,
                binding: Some(binding),
            });
        }
        if let Some(binding) = self.midi_learn.global_midi_learn_record_toggle.clone() {
            out.push(Action::SetGlobalMidiLearnBinding {
                target: crate::message::GlobalMidiLearnTarget::RecordToggle,
                binding: Some(binding),
            });
        }
        for (key, binding) in self.midi_learn.session_midi_learn_slots.clone() {
            out.push(Action::SetSessionMidiLearnBinding {
                target: crate::message::SessionMidiLearnTarget::Slot {
                    track_name: key.0,
                    scene_index: key.1,
                },
                binding: Some(binding),
            });
        }
        for (scene_index, binding) in self.midi_learn.session_midi_learn_scenes.clone() {
            out.push(Action::SetSessionMidiLearnBinding {
                target: crate::message::SessionMidiLearnTarget::Scene(scene_index),
                binding: Some(binding),
            });
        }
        for (track_name, binding) in self.midi_learn.session_midi_learn_stop_track.clone() {
            out.push(Action::SetSessionMidiLearnBinding {
                target: crate::message::SessionMidiLearnTarget::StopTrack(track_name),
                binding: Some(binding),
            });
        }
        if let Some(binding) = self.midi_learn.session_midi_learn_stop_all.clone() {
            out.push(Action::SetSessionMidiLearnBinding {
                target: crate::message::SessionMidiLearnTarget::StopAll,
                binding: Some(binding),
            });
        }
    }
}
