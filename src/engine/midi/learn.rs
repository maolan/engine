use super::*;

impl Engine {
    pub(crate) fn midi_hw_in_device(track: &str) -> Option<&str> {
        track.strip_prefix("midi:hw:in:")
    }

    pub(crate) fn midi_hw_out_device(track: &str) -> Option<&str> {
        track.strip_prefix("midi:hw:out:")
    }

    pub(crate) fn midi_binding_matches(
        a: &crate::message::MidiLearnBinding,
        b: &crate::message::MidiLearnBinding,
    ) -> bool {
        if a.channel != b.channel || a.cc != b.cc {
            return false;
        }
        match (&a.device, &b.device) {
            (Some(ad), Some(bd)) => ad == bd,
            _ => true,
        }
    }

    pub(crate) fn midi_learn_slot_conflicts(
        &self,
        binding: &crate::message::MidiLearnBinding,
        ignore: Option<MidiLearnSlot>,
    ) -> Vec<String> {
        let mut conflicts = Vec::<String>::new();
        let state = self.state_snapshot.load_full();
        let mut push_conflict = |slot: MidiLearnSlot, label: String| {
            if ignore.as_ref().is_some_and(|i| i == &slot) {
                return;
            }
            conflicts.push(label);
        };
        let check_global =
            |current: &Option<crate::message::MidiLearnBinding>,
             target: crate::message::GlobalMidiLearnTarget,
             label: &str,
             push_conflict: &mut dyn FnMut(MidiLearnSlot, String)| {
                if let Some(existing) = current
                    && Self::midi_binding_matches(binding, existing)
                {
                    push_conflict(MidiLearnSlot::Global(target), format!("Global {label}"));
                }
            };
        check_global(
            &self.midi_learn.global_midi_learn_play_pause,
            crate::message::GlobalMidiLearnTarget::PlayPause,
            "PlayPause",
            &mut push_conflict,
        );
        check_global(
            &self.midi_learn.global_midi_learn_stop,
            crate::message::GlobalMidiLearnTarget::Stop,
            "Stop",
            &mut push_conflict,
        );
        check_global(
            &self.midi_learn.global_midi_learn_record_toggle,
            crate::message::GlobalMidiLearnTarget::RecordToggle,
            "RecordToggle",
            &mut push_conflict,
        );
        for (track_name, track) in state.tracks.iter() {
            let t = track.lock();
            let mut check_track = |current: &Option<crate::message::MidiLearnBinding>,
                                   target: crate::message::TrackMidiLearnTarget,
                                   label: &str| {
                if let Some(existing) = current
                    && Self::midi_binding_matches(binding, existing)
                {
                    push_conflict(
                        MidiLearnSlot::Track(track_name.clone(), target),
                        format!("{track_name} {label}"),
                    );
                }
            };
            check_track(
                &t.midi_learn.volume,
                crate::message::TrackMidiLearnTarget::Volume,
                "Volume",
            );
            check_track(
                &t.midi_learn.balance,
                crate::message::TrackMidiLearnTarget::Balance,
                "Balance",
            );
            check_track(
                &t.midi_learn.mute,
                crate::message::TrackMidiLearnTarget::Mute,
                "Mute",
            );
            check_track(
                &t.midi_learn.solo,
                crate::message::TrackMidiLearnTarget::Solo,
                "Solo",
            );
            check_track(
                &t.midi_learn.arm,
                crate::message::TrackMidiLearnTarget::Arm,
                "Arm",
            );
            check_track(
                &t.midi_learn.input_monitor,
                crate::message::TrackMidiLearnTarget::InputMonitor,
                "InputMonitor",
            );
            check_track(
                &t.midi_learn.disk_monitor,
                crate::message::TrackMidiLearnTarget::DiskMonitor,
                "DiskMonitor",
            );
        }
        for (key, existing) in &self.midi_learn.session_midi_learn_slots {
            if Self::midi_binding_matches(binding, existing) {
                push_conflict(
                    MidiLearnSlot::Session(crate::message::SessionMidiLearnTarget::Slot {
                        track_name: key.0.clone(),
                        scene_index: key.1,
                    }),
                    format!("{} Slot {}", key.0, key.1 + 1),
                );
            }
        }
        for (scene_index, existing) in &self.midi_learn.session_midi_learn_scenes {
            if Self::midi_binding_matches(binding, existing) {
                push_conflict(
                    MidiLearnSlot::Session(crate::message::SessionMidiLearnTarget::Scene(
                        *scene_index,
                    )),
                    format!("Scene {}", scene_index + 1),
                );
            }
        }
        for (track_name, existing) in &self.midi_learn.session_midi_learn_stop_track {
            if Self::midi_binding_matches(binding, existing) {
                push_conflict(
                    MidiLearnSlot::Session(crate::message::SessionMidiLearnTarget::StopTrack(
                        track_name.clone(),
                    )),
                    format!("{track_name} Stop"),
                );
            }
        }
        if let Some(existing) = self.midi_learn.session_midi_learn_stop_all.as_ref()
            && Self::midi_binding_matches(binding, existing)
        {
            push_conflict(
                MidiLearnSlot::Session(crate::message::SessionMidiLearnTarget::StopAll),
                "Stop All Clips".to_string(),
            );
        }
        conflicts
    }
}
