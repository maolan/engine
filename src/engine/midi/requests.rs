use super::*;

impl Engine {
    /// MIDI request arms: piano key input, MIDI clip edits, MIDI learn,
    /// hardware MIDI device open/close, panic.
    pub(crate) async fn handle_midi_request(&mut self, a: Action) -> bool {
        match a {
            Action::Panic => {
                if Self::box_bool(self.handle_panic(a.clone())).await {
                    return true;
                }
            }
            Action::TrackMidiCc { .. } => {
                if Self::box_bool(self.handle_track_midi_cc(a.clone())).await {
                    return true;
                }
            }
            Action::TrackArmMidiLearn {
                ref track_name,
                target,
            } => {
                if let Err(e) = self.track_handle_or_err(track_name) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                self.midi_learn.pending_midi_learn = Some((track_name.clone(), target, None));
            }
            Action::GlobalArmMidiLearn { target } => {
                self.midi_learn.pending_global_midi_learn = Some(target);
            }
            Action::TrackSetMidiLearnBinding { .. } => {
                if Self::box_bool(self.handle_track_set_midi_learn_binding(a.clone())).await {
                    return true;
                }
            }
            Action::SetGlobalMidiLearnBinding { .. } => {
                if Self::box_bool(self.handle_set_global_midi_learn_binding(a.clone())).await {
                    return true;
                }
            }
            Action::SetSessionMidiLearnBinding { .. } => {
                if Self::box_bool(self.handle_set_session_midi_learn_binding(a.clone())).await {
                    return true;
                }
            }
            Action::PianoKey {
                ref track_name,
                note,
                velocity,
                on,
            } => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(track_name) {
                    let status = if on { 0x90 } else { 0x80 };
                    let event = MidiEvent::new(0, vec![status, note.min(127), velocity.min(127)]);
                    if (self.transport.playing
                        || !self
                            .send_hw_midi_note_while_stopped(track_name, &event)
                            .await)
                        && track
                            .hardware_midi_input()
                            .push((0, std::time::Instant::now(), event))
                            .is_err()
                    {
                        self.notify_clients(Err("MIDI audition input queue is full".into()))
                            .await;
                    }
                }
            }
            Action::ModifyMidiNotes { .. }
            | Action::ModifyMidiControllers { .. }
            | Action::DeleteMidiControllers { .. }
            | Action::InsertMidiControllers { .. }
            | Action::DeleteMidiNotes { .. }
            | Action::InsertMidiNotes { .. } => {
                if let Err(e) = self.apply_midi_edit_action(&a) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            Action::SetMidiSysExEvents { .. } => {
                if let Err(e) = self.apply_midi_edit_action(&a) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            Action::OpenMidiInputDevice(ref device) => {
                if let Some(worker) = &self.hw_worker {
                    if let Err(e) = worker
                        .tx
                        .send(Message::HWOpenMidiInputDevice(device.clone()))
                        .await
                    {
                        self.notify_clients(Err(format!("Failed to send MIDI input open: {e}")))
                            .await;
                    }
                    return true;
                }
                let Some(midi_hub) = self.midi_hub.as_mut() else {
                    self.notify_clients(Err("Hardware MIDI hub is not available".to_string()))
                        .await;
                    return true;
                };
                if let Err(e) = midi_hub.open_input(device) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            Action::OpenMidiOutputDevice(ref device) => {
                if let Some(worker) = &self.hw_worker {
                    if let Err(e) = worker
                        .tx
                        .send(Message::HWOpenMidiOutputDevice(device.clone()))
                        .await
                    {
                        self.notify_clients(Err(format!("Failed to send MIDI output open: {e}")))
                            .await;
                    }
                    return true;
                }
                let Some(midi_hub) = self.midi_hub.as_mut() else {
                    self.notify_clients(Err("Hardware MIDI hub is not available".to_string()))
                        .await;
                    return true;
                };
                if let Err(e) = midi_hub.open_output(device) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            Action::ClearAllMidiLearnBindings
                if Self::box_bool(self.handle_clear_all_midi_learn_bindings(a.clone())).await =>
            {
                return true;
            }
            _ => {}
        }
        false
    }

    /// Deliver a live note straight to the hardware MIDI-out routes of
    /// `track_name` without going through a render cycle. While the
    /// transport is stopped no cycles run, so events pushed onto the track
    /// input would never reach the hardware; the hw worker flushes
    /// `HWMidiOutEvents` immediately while stopped. Returns false when there
    /// is no hw worker or no matching route, in which case the caller should
    /// keep the existing track-input behavior.
    pub(crate) async fn send_hw_midi_note_while_stopped(
        &mut self,
        track_name: &str,
        event: &MidiEvent,
    ) -> bool {
        let devices: Vec<String> = self
            .hw_midi
            .midi_hw_out_routes
            .iter()
            .filter(|route| route.from_track == track_name && route.from_port == 0)
            .map(|route| route.device.clone())
            .collect();
        if devices.is_empty() {
            return false;
        }
        let Some(worker) = &self.hw_worker else {
            return false;
        };
        let events: Vec<HwMidiEvent> = devices
            .into_iter()
            .map(|device| HwMidiEvent {
                device,
                event: event.clone(),
            })
            .collect();
        worker
            .tx
            .send(Message::HWMidiOutEvents(events))
            .await
            .is_ok()
    }
}
