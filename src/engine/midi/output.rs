use super::*;

impl Engine {
    pub(crate) fn collect_hw_midi_output_events(&self) -> Vec<MidiEvent> {
        let mut events = vec![];
        for track in self.state_snapshot.load_full().tracks.values() {
            events.extend(
                track
                    .lock()
                    .take_hw_midi_out_events()
                    .into_iter()
                    .map(|evt| evt.event),
            );
        }
        events.sort_by_key(|a| a.frame);
        events
    }

    pub(crate) fn collect_hw_midi_output_events_by_device(&mut self) -> Vec<HwMidiEvent> {
        let mut events = Vec::<HwMidiEvent>::new();
        let routes = self.hw_midi.midi_hw_out_routes.clone();
        let mut events_by_track = HashMap::<String, Vec<crate::track::HwMidiOutEvent>>::new();
        {
            let state = self.state_snapshot.load_full();
            for route in &routes {
                if events_by_track.contains_key(&route.from_track) {
                    continue;
                }
                let Some(track) = state.tracks.get(&route.from_track) else {
                    continue;
                };
                events_by_track.insert(
                    route.from_track.clone(),
                    track.lock().take_hw_midi_out_events(),
                );
            }
        }

        for route in routes {
            let Some(track_events) = events_by_track.get(&route.from_track) else {
                continue;
            };
            for hw_event in track_events
                .iter()
                .filter(|evt| evt.port == route.from_port)
            {
                self.update_active_hw_notes_for_track(
                    &route.from_track,
                    &route.device,
                    &hw_event.event.data,
                );
                events.push(HwMidiEvent {
                    device: route.device.clone(),
                    event: hw_event.event.clone(),
                });
            }
        }
        events.sort_by(|a, b| {
            a.event
                .frame
                .cmp(&b.event.frame)
                .then_with(|| a.device.cmp(&b.device))
        });
        events
    }
}

// ---------- Undo/history support (colocated in Phase 4; formerly the crate::history matches) ----------
/// Whether `action` is an undoable command owned by this feature
/// (colocated from `crate::history::should_record` in Phase 4).
pub(crate) fn undo_should_record(action: &Action) -> bool {
    matches!(
        action,
        Action::TrackSetMidiLearnBinding { .. }
            | Action::SetGlobalMidiLearnBinding { .. }
            | Action::SetSessionMidiLearnBinding { .. }
            | Action::ClearAllMidiLearnBindings
            | Action::ModifyMidiNotes { .. }
            | Action::ModifyMidiControllers { .. }
            | Action::DeleteMidiControllers { .. }
            | Action::InsertMidiControllers { .. }
            | Action::DeleteMidiNotes { .. }
            | Action::InsertMidiNotes { .. }
            | Action::SetMidiSysExEvents { .. }
    )
}

/// State-based inverse constructor for this feature's commands
/// (colocated from `crate::history::create_inverse_action` in Phase 4).
pub(crate) fn undo_inverse(action: &Action, state: &State) -> Option<Action> {
    match action {
        Action::TrackSetMidiLearnBinding {
            track_name, target, ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let binding = match target {
                crate::message::TrackMidiLearnTarget::Volume => {
                    track_lock.midi_learn.volume.clone()
                }
                crate::message::TrackMidiLearnTarget::Balance => {
                    track_lock.midi_learn.balance.clone()
                }
                crate::message::TrackMidiLearnTarget::Mute => track_lock.midi_learn.mute.clone(),
                crate::message::TrackMidiLearnTarget::Solo => track_lock.midi_learn.solo.clone(),
                crate::message::TrackMidiLearnTarget::Arm => track_lock.midi_learn.arm.clone(),
                crate::message::TrackMidiLearnTarget::InputMonitor => {
                    track_lock.midi_learn.input_monitor.clone()
                }
                crate::message::TrackMidiLearnTarget::DiskMonitor => {
                    track_lock.midi_learn.disk_monitor.clone()
                }
            };
            Some(Action::TrackSetMidiLearnBinding {
                track_name: track_name.clone(),
                target: *target,
                binding,
            })
        }

        Action::ModifyMidiNotes {
            track_name,
            clip_index,
            note_indices,
            new_notes,
            old_notes,
        } => Some(Action::ModifyMidiNotes {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            note_indices: note_indices.clone(),
            new_notes: old_notes.clone(),
            old_notes: new_notes.clone(),
        }),

        Action::ModifyMidiControllers {
            track_name,
            clip_index,
            controller_indices,
            new_controllers,
            old_controllers,
        } => Some(Action::ModifyMidiControllers {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            controller_indices: controller_indices.clone(),
            new_controllers: old_controllers.clone(),
            old_controllers: new_controllers.clone(),
        }),

        Action::DeleteMidiControllers {
            track_name,
            clip_index,
            deleted_controllers,
            ..
        } => Some(Action::InsertMidiControllers {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            controllers: deleted_controllers.clone(),
        }),

        Action::InsertMidiControllers {
            track_name,
            clip_index,
            controllers,
        } => {
            let mut controller_indices: Vec<usize> =
                controllers.iter().map(|(idx, _)| *idx).collect();
            controller_indices.sort_unstable_by(|a, b| b.cmp(a));
            Some(Action::DeleteMidiControllers {
                track_name: track_name.clone(),
                clip_index: *clip_index,
                controller_indices,
                deleted_controllers: controllers.clone(),
            })
        }

        Action::DeleteMidiNotes {
            track_name,
            clip_index,
            deleted_notes,
            ..
        } => Some(Action::InsertMidiNotes {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            notes: deleted_notes.clone(),
        }),

        Action::InsertMidiNotes {
            track_name,
            clip_index,
            notes,
        } => {
            let mut note_indices: Vec<usize> = notes.iter().map(|(idx, _)| *idx).collect();
            note_indices.sort_unstable_by(|a, b| b.cmp(a));
            Some(Action::DeleteMidiNotes {
                track_name: track_name.clone(),
                clip_index: *clip_index,
                note_indices,
                deleted_notes: notes.clone(),
            })
        }

        Action::SetMidiSysExEvents {
            track_name,
            clip_index,
            new_sysex_events,
            old_sysex_events,
        } => Some(Action::SetMidiSysExEvents {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            new_sysex_events: old_sysex_events.clone(),
            old_sysex_events: new_sysex_events.clone(),
        }),

        _ => None,
    }
}

/// Multi-action inverse constructor for this feature's commands
/// (colocated from `crate::history::create_inverse_actions` in Phase 4).
pub(crate) fn undo_inverse_actions(action: &Action, state: &State) -> Option<Vec<Action>> {
    if let Action::ClearAllMidiLearnBindings = action {
        let mut actions = Vec::<Action>::new();
        for (track_name, track) in &state.tracks {
            let t = track.lock();
            let mut push_if_some =
                |target: crate::message::TrackMidiLearnTarget,
                 binding: Option<crate::message::MidiLearnBinding>| {
                    if binding.is_some() {
                        actions.push(Action::TrackSetMidiLearnBinding {
                            track_name: track_name.clone(),
                            target,
                            binding,
                        });
                    }
                };
            push_if_some(
                crate::message::TrackMidiLearnTarget::Volume,
                t.midi_learn.volume.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Balance,
                t.midi_learn.balance.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Mute,
                t.midi_learn.mute.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Solo,
                t.midi_learn.solo.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Arm,
                t.midi_learn.arm.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::InputMonitor,
                t.midi_learn.input_monitor.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::DiskMonitor,
                t.midi_learn.disk_monitor.clone(),
            );
        }
        return Some(actions);
    }

    undo_inverse(action, state).map(|a| vec![a])
}
