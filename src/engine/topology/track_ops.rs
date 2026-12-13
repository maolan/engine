use super::*;

impl Engine {
    pub(crate) async fn remove_single_track(&mut self, name: &str) {
        let children: Vec<crate::state::TrackHandle> = {
            let state = self.state.lock();
            if let Some(removed) = state.tracks.get(name).cloned() {
                removed.lock().child_tracks.clone()
            } else {
                Vec::new()
            }
        };
        let parent_name: Option<String> = {
            let state = self.state.lock();
            state
                .tracks
                .get(name)
                .map(|t| t.lock().parent_track.clone())
                .unwrap_or(None)
        };
        if let Some(parent_name) = parent_name {
            let state = self.state.lock();
            if let Some(parent) = state.tracks.get(&parent_name).cloned() {
                let mut parent = parent.lock();
                parent.child_tracks.retain(|c| c.lock().name != *name);
            }
        }
        if let Some(removed_track) = self.state.lock().tracks.get(name).cloned() {
            for child in children {
                let removed = removed_track.lock();
                child.lock().disconnect_from_parent(&removed);
                child.lock().parent_track = None;
            }
        }
        self.state.lock().tracks.remove(name);
        self.recording.audio_recordings.remove(name);
        self.recording.midi_recordings.remove(name);
        self.hw_midi
            .midi_hw_in_routes
            .retain(|r| r.to_track != *name);
        self.hw_midi
            .midi_hw_out_routes
            .retain(|r| r.from_track != *name);
        self.hw_midi.master_routes_dirty = true;
        if self
            .midi_learn
            .pending_midi_learn
            .as_ref()
            .is_some_and(|(track_name, _, _)| track_name == name)
        {
            self.midi_learn.pending_midi_learn = None;
        }
    }

    pub(crate) fn prepare_inverse_actions(
        &self,
        action_to_process: &Action,
        record_history: bool,
        suppress_timing_history: bool,
    ) -> Option<Vec<Action>> {
        let mut extra_inverse_actions: Vec<Action> = Vec::new();
        if record_history
            && !self.history_suspended
            && let Action::RemoveTrack(track_name) = action_to_process
        {
            self.undo_remove_track_extras(track_name, &mut extra_inverse_actions);
        }
        if record_history
            && !self.history_suspended
            && matches!(action_to_process, Action::ClearAllMidiLearnBindings)
        {
            self.undo_clear_midi_learn_extras(&mut extra_inverse_actions);
        }
        let mut inverse_actions = if record_history
            && !suppress_timing_history
            && should_record(action_to_process)
            && !self.history_suspended
        {
            create_inverse_actions(action_to_process, self.state.as_ref()).map(|mut actions| {
                actions.extend(extra_inverse_actions);
                actions
            })
        } else {
            None
        };
        if record_history && !suppress_timing_history && !self.history_suspended {
            let engine_state_inverse = self
                .undo_engine_state_inverse_transport(action_to_process)
                .or_else(|| self.undo_engine_state_inverse_recording(action_to_process))
                .or_else(|| self.undo_engine_state_inverse_midi(action_to_process))
                .or_else(|| self.undo_engine_state_inverse_automation(action_to_process));
            if let Some(engine_state_inverse) = engine_state_inverse {
                inverse_actions = Some(engine_state_inverse);
            }
        }
        inverse_actions
    }

    pub(crate) async fn handle_add_track(&mut self, action: Action) {
        let Action::AddTrack {
            name,
            audio_ins,
            midi_ins,
            audio_outs,
            midi_outs,
            folder,
            mixosc_addr,
        } = action
        else {
            self.notify_clients(Err("Expected AddTrack action".to_string()))
                .await;
            return;
        };
        let tracks = &mut self.state.lock().tracks;
        if tracks.contains_key(&name) {
            self.notify_clients(Err(format!("Track {} already exists", name)))
                .await;
            return;
        }
        if !folder
            && mixosc_addr.is_none()
            && !self.history_suspended
            && audio_ins + midi_ins + audio_outs + midi_outs == 0
        {
            self.notify_clients(Err(
                "Track must have at one audio/MIDI I/O or a MixOSC mixer".to_string(),
            ))
            .await;
            return;
        }
        // Hardware driver or JACK runtime, whichever is open.
        let cycle = self.current_cycle_samples();
        let maybe_hw = (cycle > 0).then(|| (cycle, self.sample_rate()));

        if let Some((chsamples, sample_rate)) = maybe_hw {
            let track = if folder {
                Track::new_folder(
                    name.clone(),
                    audio_ins,
                    audio_outs,
                    midi_ins,
                    midi_outs,
                    chsamples,
                    sample_rate,
                )
            } else {
                Track::new(
                    name.clone(),
                    audio_ins,
                    audio_outs,
                    midi_ins,
                    midi_outs,
                    chsamples,
                    sample_rate,
                )
            };
            tracks.insert(name.clone(), Arc::new(track));
            if let Some(track) = tracks.get(&name) {
                let mut t = track.lock();
                t.set_clip_playback_enabled(self.transport.clip_playback_enabled);
                t.set_transport_timing(
                    self.transport.tempo_bpm,
                    self.transport.tsig_num,
                    self.transport.tsig_denom,
                );
                t.set_session_base_dir(self.session.session_dir.clone());
                t.mixosc_addr = mixosc_addr;
            }
        } else {
            self.notify_clients(Err(
                "Engine needs to open audio device before adding audio track".to_string(),
            ))
            .await;
        }
    }
}
