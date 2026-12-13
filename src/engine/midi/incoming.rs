use super::*;

impl Engine {
    pub(crate) async fn handle_incoming_hw_cc(
        &mut self,
        device: &str,
        channel: u8,
        cc: u8,
        value: u8,
    ) {
        let gate_key = (device.to_string(), channel, cc);
        let high = value >= 64;
        let prev_high = self
            .midi_learn
            .midi_cc_gate
            .get(&gate_key)
            .copied()
            .unwrap_or(false);
        self.midi_learn.midi_cc_gate.insert(gate_key, high);
        let rising = high && !prev_high;

        if let Some((track_name, target, armed_device)) = self.midi_learn.pending_midi_learn.clone()
        {
            let binding = crate::message::MidiLearnBinding {
                device: armed_device.or(Some(device.to_string())),
                channel,
                cc,
            };
            let conflicts = self.midi_learn_slot_conflicts(
                &binding,
                Some(MidiLearnSlot::Track(track_name.clone(), target)),
            );
            if !conflicts.is_empty() {
                self.midi_learn.pending_midi_learn = None;
                self.notify_clients(Err(format!(
                    "MIDI learn conflict for '{}' {:?}: {}",
                    track_name,
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return;
            }
            if let Some(track) = self.state_snapshot.load_full().tracks.get(&track_name) {
                match target {
                    crate::message::TrackMidiLearnTarget::Volume => {
                        track.lock().midi_learn.volume = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::Balance => {
                        track.lock().midi_learn.balance = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::Mute => {
                        track.lock().midi_learn.mute = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::Solo => {
                        track.lock().midi_learn.solo = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::Arm => {
                        track.lock().midi_learn.arm = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::InputMonitor => {
                        track.lock().midi_learn.input_monitor = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::DiskMonitor => {
                        track.lock().midi_learn.disk_monitor = Some(binding.clone());
                    }
                }
                self.midi_learn.pending_midi_learn = None;
                self.notify_clients(Ok(Action::TrackSetMidiLearnBinding {
                    track_name: track_name.clone(),
                    target,
                    binding: Some(binding),
                }))
                .await;
            } else {
                self.midi_learn.pending_midi_learn = None;
            }
        }
        if let Some(target) = self.midi_learn.pending_global_midi_learn.take() {
            let binding = crate::message::MidiLearnBinding {
                device: Some(device.to_string()),
                channel,
                cc,
            };
            let conflicts =
                self.midi_learn_slot_conflicts(&binding, Some(MidiLearnSlot::Global(target)));
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "Global MIDI learn conflict for {:?}: {}",
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return;
            }
            match target {
                crate::message::GlobalMidiLearnTarget::PlayPause => {
                    self.midi_learn.global_midi_learn_play_pause = Some(binding.clone());
                }
                crate::message::GlobalMidiLearnTarget::Stop => {
                    self.midi_learn.global_midi_learn_stop = Some(binding.clone());
                }
                crate::message::GlobalMidiLearnTarget::RecordToggle => {
                    self.midi_learn.global_midi_learn_record_toggle = Some(binding.clone());
                }
            }
            self.notify_clients(Ok(Action::SetGlobalMidiLearnBinding {
                target,
                binding: Some(binding),
            }))
            .await;
        }
        if let Some(target) = self.midi_learn.pending_session_midi_learn.take() {
            let binding = crate::message::MidiLearnBinding {
                device: Some(device.to_string()),
                channel,
                cc,
            };
            let conflicts = self
                .midi_learn_slot_conflicts(&binding, Some(MidiLearnSlot::Session(target.clone())));
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "Session MIDI learn conflict for {:?}: {}",
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return;
            }
            match target {
                crate::message::SessionMidiLearnTarget::Slot {
                    ref track_name,
                    scene_index,
                } => {
                    self.midi_learn
                        .session_midi_learn_slots
                        .insert((track_name.clone(), scene_index), binding.clone());
                }
                crate::message::SessionMidiLearnTarget::Scene(scene_index) => {
                    self.midi_learn
                        .session_midi_learn_scenes
                        .insert(scene_index, binding.clone());
                }
                crate::message::SessionMidiLearnTarget::StopTrack(ref track_name) => {
                    self.midi_learn
                        .session_midi_learn_stop_track
                        .insert(track_name.clone(), binding.clone());
                }
                crate::message::SessionMidiLearnTarget::StopAll => {
                    self.midi_learn.session_midi_learn_stop_all = Some(binding.clone());
                }
            }
            self.notify_clients(Ok(Action::SetSessionMidiLearnBinding {
                target,
                binding: Some(binding),
            }))
            .await;
        }

        let mut mapped_actions = Vec::<Action>::new();
        let mut monitor_sets = Vec::<(String, crate::track::TrackMonitorKind, bool)>::new();
        let state = self.state_snapshot.load_full();
        for (track_name, track) in state.tracks.iter() {
            let t = track.lock();
            if let Some(binding) = t.midi_learn.volume.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let level = -90.0 + (value as f32 / 127.0) * 110.0;
                    mapped_actions.push(Action::TrackLevel(track_name.clone(), level));
                }
            }
            if let Some(binding) = t.midi_learn.balance.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let balance = (value as f32 / 127.0) * 2.0 - 1.0;
                    mapped_actions.push(Action::TrackBalance(track_name.clone(), balance));
                }
            }
            if let Some(binding) = t.midi_learn.mute.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.muted() != wanted {
                        mapped_actions.push(Action::TrackToggleMute(track_name.clone()));
                    }
                }
            }
            if let Some(binding) = t.midi_learn.solo.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.soloed() != wanted {
                        mapped_actions.push(Action::TrackToggleSolo(track_name.clone()));
                    }
                }
            }
            if let Some(binding) = t.midi_learn.arm.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.armed() != wanted {
                        mapped_actions.push(Action::TrackToggleArm(track_name.clone()));
                    }
                }
            }
            if let Some(binding) = t.midi_learn.input_monitor.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.input_monitor().iter().any(|&monitor| monitor != wanted) {
                        monitor_sets.push((
                            track_name.clone(),
                            crate::track::TrackMonitorKind::Input,
                            wanted,
                        ));
                    }
                }
            }
            if let Some(binding) = t.midi_learn.disk_monitor.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.disk_monitor().iter().any(|&monitor| monitor != wanted) {
                        monitor_sets.push((
                            track_name.clone(),
                            crate::track::TrackMonitorKind::Disk,
                            wanted,
                        ));
                    }
                }
            }
        }
        let device_matches =
            |binding: &crate::message::MidiLearnBinding| binding.device.as_deref() == Some(device);
        let mut mapped_global_actions = Vec::<Action>::new();
        let mut triggered_session_learns = Vec::<Event>::new();
        if let Some(binding) = self.midi_learn.global_midi_learn_play_pause.as_ref()
            && device_matches(binding)
            && binding.channel == channel
            && binding.cc == cc
            && rising
        {
            mapped_global_actions.push(if self.transport.playing {
                Action::Stop
            } else {
                Action::Play
            });
        }
        if let Some(binding) = self.midi_learn.global_midi_learn_stop.as_ref()
            && device_matches(binding)
            && binding.channel == channel
            && binding.cc == cc
            && rising
            && self.transport.playing
        {
            mapped_global_actions.push(Action::Stop);
        }
        if let Some(binding) = self.midi_learn.global_midi_learn_record_toggle.as_ref()
            && device_matches(binding)
            && binding.channel == channel
            && binding.cc == cc
            && rising
        {
            mapped_global_actions.push(Action::SetRecordEnabled(!self.recording.record_enabled));
        }
        if rising {
            for (key, binding) in &self.midi_learn.session_midi_learn_slots {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    triggered_session_learns.push(Event::SessionMidiLearnTriggered {
                        target: crate::message::SessionMidiLearnTarget::Slot {
                            track_name: key.0.clone(),
                            scene_index: key.1,
                        },
                    });
                }
            }
            for (scene_index, binding) in &self.midi_learn.session_midi_learn_scenes {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    triggered_session_learns.push(Event::SessionMidiLearnTriggered {
                        target: crate::message::SessionMidiLearnTarget::Scene(*scene_index),
                    });
                }
            }
            for (track_name, binding) in &self.midi_learn.session_midi_learn_stop_track {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    triggered_session_learns.push(Event::SessionMidiLearnTriggered {
                        target: crate::message::SessionMidiLearnTarget::StopTrack(
                            track_name.clone(),
                        ),
                    });
                }
            }
            if let Some(binding) = self.midi_learn.session_midi_learn_stop_all.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    triggered_session_learns.push(Event::SessionMidiLearnTriggered {
                        target: crate::message::SessionMidiLearnTarget::StopAll,
                    });
                }
            }
        }
        let state = self.state_snapshot.load_full();
        for (track_name, kind, wanted) in monitor_sets {
            if let Some(track) = state.tracks.get(&track_name) {
                let changed_lanes = track.lock().set_all_monitors(kind, wanted);
                for lane in changed_lanes {
                    let action = match kind {
                        crate::track::TrackMonitorKind::Input => Action::TrackToggleInputMonitor {
                            track_name: track_name.clone(),
                            lane,
                        },
                        crate::track::TrackMonitorKind::Disk => Action::TrackToggleDiskMonitor {
                            track_name: track_name.clone(),
                            lane,
                        },
                        crate::track::TrackMonitorKind::MidiInput => {
                            Action::TrackToggleMidiInputMonitor {
                                track_name: track_name.clone(),
                                lane,
                            }
                        }
                        crate::track::TrackMonitorKind::MidiDisk => {
                            Action::TrackToggleMidiDiskMonitor {
                                track_name: track_name.clone(),
                                lane,
                            }
                        }
                    };
                    self.notify_clients(Ok(action)).await;
                }
            }
        }
        let state = self.state_snapshot.load_full();
        for action in mapped_actions {
            match action {
                Action::TrackLevel(ref track_name, level) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().set_level(level);
                        self.notify_clients(Ok(Action::TrackLevel(track_name.clone(), level)))
                            .await;
                    }
                }
                Action::TrackBalance(ref track_name, balance) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().set_balance(balance);
                        self.notify_clients(Ok(Action::TrackBalance(track_name.clone(), balance)))
                            .await;
                    }
                }
                Action::TrackToggleMute(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().mute();
                        self.notify_clients(Ok(Action::TrackToggleMute(track_name.clone())))
                            .await;
                    }
                }
                Action::TrackTogglePhase(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().invert_phase();
                        self.notify_clients(Ok(Action::TrackTogglePhase(track_name.clone())))
                            .await;
                    }
                }
                Action::TrackToggleSolo(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().solo();
                        self.notify_clients(Ok(Action::TrackToggleSolo(track_name.clone())))
                            .await;
                    }
                }
                Action::TrackToggleMaster(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        let can_toggle = {
                            let t = track.lock();
                            t.is_master() || (!t.is_folder && t.parent_track.is_none())
                        };
                        if can_toggle {
                            track.lock().toggle_master();
                            self.notify_clients(Ok(Action::TrackToggleMaster(track_name.clone())))
                                .await;
                        }
                    }
                }
                Action::TrackToggleArm(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().arm();
                        self.notify_clients(Ok(Action::TrackToggleArm(track_name.clone())))
                            .await;
                    }
                }
                Action::TrackToggleInputMonitor {
                    ref track_name,
                    lane,
                } => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().toggle_input_monitor(lane);
                        self.notify_clients(Ok(Action::TrackToggleInputMonitor {
                            track_name: track_name.clone(),
                            lane,
                        }))
                        .await;
                    }
                }
                Action::TrackToggleDiskMonitor {
                    ref track_name,
                    lane,
                } => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().toggle_disk_monitor(lane);
                        self.notify_clients(Ok(Action::TrackToggleDiskMonitor {
                            track_name: track_name.clone(),
                            lane,
                        }))
                        .await;
                    }
                }
                Action::TrackToggleMidiInputMonitor {
                    ref track_name,
                    lane,
                } => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().toggle_midi_input_monitor(lane);
                        self.notify_clients(Ok(Action::TrackToggleMidiInputMonitor {
                            track_name: track_name.clone(),
                            lane,
                        }))
                        .await;
                    }
                }
                Action::TrackToggleMidiDiskMonitor {
                    ref track_name,
                    lane,
                } => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().toggle_midi_disk_monitor(lane);
                        self.notify_clients(Ok(Action::TrackToggleMidiDiskMonitor {
                            track_name: track_name.clone(),
                            lane,
                        }))
                        .await;
                    }
                }
                _ => {}
            }
        }
        for action in mapped_global_actions {
            self.handle_request_inner(action, false).await;
        }
        for event in triggered_session_learns {
            self.notify_event(event).await;
        }
    }
}
