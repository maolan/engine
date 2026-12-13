use super::*;

impl Engine {
    pub(crate) async fn clear_hw_midi_output_state(&mut self, send_panic: bool) {
        self.hw_midi.pending_hw_midi_out_events.clear();
        self.hw_midi.pending_hw_midi_out_events_by_device.clear();
        {
            let state = self.state_snapshot.load_full();
            for track in state.tracks.values() {
                track.lock().take_hw_midi_out_events();
            }
        }

        let panic_events = if send_panic {
            self.note_off_events_for_all_active_tracks()
        } else {
            vec![]
        };

        if let Some(service) = &self.hw_midi.service {
            service.clear_track();
            service.immediate(panic_events);
        } else if let Some(worker) = &self.hw_worker {
            if let Err(e) = worker.tx.send(Message::ClearHWMidiOutEvents).await {
                error!("Error clearing pending HWMidiOutEvents {e}");
            }
            if !panic_events.is_empty()
                && let Err(e) = worker.tx.send(Message::HWMidiOutEvents(panic_events)).await
            {
                error!("Error sending transport restart MIDI panic events {e}");
            }
        } else if !panic_events.is_empty() {
            self.hw_midi
                .pending_hw_midi_out_events_by_device
                .extend(panic_events);
        }
    }

    pub(crate) async fn handle_request_midi_learn_mappings_report(&mut self) {
        let mut lines = Vec::<String>::new();
        let fmt_binding = |b: &crate::message::MidiLearnBinding| {
            let device = b.device.as_deref().unwrap_or("*");
            format!("{device} CH{} CC{}", b.channel + 1, b.cc)
        };
        if let Some(b) = self.midi_learn.global_midi_learn_play_pause.as_ref() {
            lines.push(format!("Global PlayPause: {}", fmt_binding(b)));
        }
        if let Some(b) = self.midi_learn.global_midi_learn_stop.as_ref() {
            lines.push(format!("Global Stop: {}", fmt_binding(b)));
        }
        if let Some(b) = self.midi_learn.global_midi_learn_record_toggle.as_ref() {
            lines.push(format!("Global RecordToggle: {}", fmt_binding(b)));
        }
        let state = self.state_snapshot.load_full();
        for (track_name, track) in state.tracks.iter() {
            let t = track.lock();
            if let Some(b) = t.midi_learn.volume.as_ref() {
                lines.push(format!("{} Volume: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.balance.as_ref() {
                lines.push(format!("{} Balance: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.mute.as_ref() {
                lines.push(format!("{} Mute: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.solo.as_ref() {
                lines.push(format!("{} Solo: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.arm.as_ref() {
                lines.push(format!("{} Arm: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.input_monitor.as_ref() {
                lines.push(format!("{} InputMonitor: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.disk_monitor.as_ref() {
                lines.push(format!("{} DiskMonitor: {}", track_name, fmt_binding(b)));
            }
        }
        for ((track_name, scene_index), binding) in &self.midi_learn.session_midi_learn_slots {
            lines.push(format!(
                "{} Slot {}: {}",
                track_name,
                scene_index + 1,
                fmt_binding(binding)
            ));
        }
        for (scene_index, binding) in &self.midi_learn.session_midi_learn_scenes {
            lines.push(format!(
                "Scene {}: {}",
                scene_index + 1,
                fmt_binding(binding)
            ));
        }
        for (track_name, binding) in &self.midi_learn.session_midi_learn_stop_track {
            lines.push(format!("{} Stop: {}", track_name, fmt_binding(binding)));
        }
        if let Some(binding) = self.midi_learn.session_midi_learn_stop_all.as_ref() {
            lines.push(format!("Stop All Clips: {}", fmt_binding(binding)));
        }
        if lines.is_empty() {
            lines.push("No MIDI learn mappings configured".to_string());
        }
        self.notify_query_reply(QueryReply::MidiLearnMappingsReport { lines })
            .await;
    }

    pub(crate) async fn handle_track_set_midi_learn_binding(&mut self, action: Action) -> bool {
        let Action::TrackSetMidiLearnBinding {
            ref track_name,
            target,
            ref binding,
        } = action
        else {
            return false;
        };

        if let Some(binding) = binding.as_ref() {
            let conflicts = self.midi_learn_slot_conflicts(
                binding,
                Some(MidiLearnSlot::Track(track_name.clone(), target)),
            );
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "MIDI learn conflict for '{}' {:?}: {}",
                    track_name,
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return true;
            }
        }
        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        match target {
            crate::message::TrackMidiLearnTarget::Volume => {
                track.lock().midi_learn.volume = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::Balance => {
                track.lock().midi_learn.balance = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::Mute => {
                track.lock().midi_learn.mute = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::Solo => {
                track.lock().midi_learn.solo = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::Arm => {
                track.lock().midi_learn.arm = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::InputMonitor => {
                track.lock().midi_learn.input_monitor = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::DiskMonitor => {
                track.lock().midi_learn.disk_monitor = binding.clone();
            }
        }

        false
    }

    pub(crate) async fn handle_set_session_midi_learn_binding(&mut self, action: Action) -> bool {
        let Action::SetSessionMidiLearnBinding {
            ref target,
            ref binding,
        } = action
        else {
            return false;
        };

        if let Some(binding) = binding.as_ref() {
            let conflicts = self
                .midi_learn_slot_conflicts(binding, Some(MidiLearnSlot::Session(target.clone())));
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "Session MIDI learn conflict for {:?}: {}",
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return true;
            }
        }
        match target {
            crate::message::SessionMidiLearnTarget::Slot {
                track_name,
                scene_index,
            } => {
                if binding.is_some() {
                    self.midi_learn
                        .session_midi_learn_slots
                        .insert((track_name.clone(), *scene_index), binding.clone().unwrap());
                } else {
                    self.midi_learn
                        .session_midi_learn_slots
                        .remove(&(track_name.clone(), *scene_index));
                }
            }
            crate::message::SessionMidiLearnTarget::Scene(scene_index) => {
                if binding.is_some() {
                    self.midi_learn
                        .session_midi_learn_scenes
                        .insert(*scene_index, binding.clone().unwrap());
                } else {
                    self.midi_learn
                        .session_midi_learn_scenes
                        .remove(scene_index);
                }
            }
            crate::message::SessionMidiLearnTarget::StopTrack(track_name) => {
                if binding.is_some() {
                    self.midi_learn
                        .session_midi_learn_stop_track
                        .insert(track_name.clone(), binding.clone().unwrap());
                } else {
                    self.midi_learn
                        .session_midi_learn_stop_track
                        .remove(track_name);
                }
            }
            crate::message::SessionMidiLearnTarget::StopAll => {
                self.midi_learn.session_midi_learn_stop_all = binding.clone();
            }
        }

        false
    }

    pub(crate) async fn handle_set_global_midi_learn_binding(&mut self, a: Action) -> bool {
        let Action::SetGlobalMidiLearnBinding {
            target,
            ref binding,
        } = a
        else {
            return false;
        };

        if let Some(binding) = binding.as_ref() {
            let conflicts =
                self.midi_learn_slot_conflicts(binding, Some(MidiLearnSlot::Global(target)));
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "Global MIDI learn conflict for {:?}: {}",
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return true;
            }
        }
        match target {
            crate::message::GlobalMidiLearnTarget::PlayPause => {
                self.midi_learn.global_midi_learn_play_pause = binding.clone();
            }
            crate::message::GlobalMidiLearnTarget::Stop => {
                self.midi_learn.global_midi_learn_stop = binding.clone();
            }
            crate::message::GlobalMidiLearnTarget::RecordToggle => {
                self.midi_learn.global_midi_learn_record_toggle = binding.clone();
            }
        }

        false
    }

    pub(crate) async fn handle_clear_all_midi_learn_bindings(&mut self, a: Action) -> bool {
        let Action::ClearAllMidiLearnBindings = a else {
            return false;
        };

        self.midi_learn.pending_midi_learn = None;
        self.midi_learn.pending_global_midi_learn = None;
        self.midi_learn.pending_session_midi_learn = None;
        self.midi_learn.global_midi_learn_play_pause = None;
        self.midi_learn.global_midi_learn_stop = None;
        self.midi_learn.global_midi_learn_record_toggle = None;
        self.midi_learn.session_midi_learn_slots.clear();
        self.midi_learn.session_midi_learn_scenes.clear();
        self.midi_learn.session_midi_learn_stop_track.clear();
        self.midi_learn.session_midi_learn_stop_all = None;
        self.midi_learn.midi_cc_gate.clear();
        for track in self.state_snapshot.load_full().tracks.values() {
            let mut t = track.lock();
            t.midi_learn.volume = None;
            t.midi_learn.balance = None;
            t.midi_learn.mute = None;
            t.midi_learn.solo = None;
            t.midi_learn.arm = None;
            t.midi_learn.input_monitor = None;
            t.midi_learn.disk_monitor = None;
        }

        false
    }

    pub(crate) async fn handle_panic(&mut self, a: Action) -> bool {
        let Action::Panic = a else {
            return false;
        };

        let panic_events = self.panic_events_for_all_hw_midi_outputs();
        if let Some(service) = &self.hw_midi.service {
            service.clear_track();
            service.immediate(panic_events);
        } else if let Some(worker) = &self.hw_worker {
            if !panic_events.is_empty() {
                if let Err(e) = worker.tx.send(Message::ClearHWMidiOutEvents).await {
                    error!("Error clearing HW MIDI queue for panic {e}");
                }
                if let Err(e) = worker.tx.send(Message::HWMidiOutEvents(panic_events)).await {
                    error!("Error sending HW MIDI panic events {e}");
                }
            }
        } else if !panic_events.is_empty() {
            if let Some(midi_hub) = self.midi_hub.as_mut() {
                midi_hub.write_events_blocking(&panic_events, Duration::from_millis(250));
            } else {
                self.hw_midi
                    .pending_hw_midi_out_events_by_device
                    .extend(panic_events);
            }
        }

        false
    }
}
