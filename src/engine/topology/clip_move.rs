use super::*;

impl Engine {
    pub(crate) async fn handle_clip_move(&mut self, action: Action) {
        let Action::ClipMove {
            ref kind,
            ref from,
            ref to,
            copy,
        } = action
        else {
            return;
        };
        if let Some(from_track_handle) = self.state.lock().tracks.get(&from.track_name)
            && let Some(to_track_handle) = self.state.lock().tracks.get(&to.track_name)
        {
            let from_track = from_track_handle.lock();
            let to_track = to_track_handle.lock();
            match kind {
                Kind::Audio => {
                    if from.clip_index >= from_track.audio.clips().len() {
                        self.notify_clients(Err(format!(
                            "Clip index {} is too high, as track {} has only {} clips!",
                            from.clip_index,
                            from_track.name.clone(),
                            from_track.audio.clips().len(),
                        )))
                        .await;
                        return;
                    }
                    if from_track.audio.ins.len() != to_track.audio.ins.len() {
                        self.notify_clients(Err(format!(
                            "Cannot move/copy audio clip from '{}' ({} inputs) to '{}' ({} inputs)",
                            from_track.name,
                            from_track.audio.ins.len(),
                            to_track.name,
                            to_track.audio.ins.len()
                        )))
                        .await;
                        return;
                    }
                    let Some(clip_copy) = from_track.audio.clips().get(from.clip_index).cloned()
                    else {
                        return;
                    };
                    if !copy {
                        from_track.audio.remove_clip(from.clip_index);
                    }
                    let mut clip_copy = (*clip_copy).clone();
                    let clip_len = clip_copy.end.saturating_sub(clip_copy.start).max(1);
                    clip_copy.start = to.sample_offset;
                    clip_copy.end = clip_copy.start.saturating_add(clip_len);
                    let max_lane = to_track.audio.ins.len().saturating_sub(1);
                    clip_copy.input_channel = to.input_channel.min(max_lane);
                    to_track.audio.push_clip(clip_copy);
                }
                Kind::MIDI => {
                    if from.clip_index >= from_track.midi.clips().len() {
                        self.notify_clients(Err(format!(
                            "Clip index {} is too high, as track {} has only {} clips!",
                            from.clip_index,
                            from_track.name.clone(),
                            from_track.midi.clips().len(),
                        )))
                        .await;
                        return;
                    }
                    let Some(clip_copy) = from_track.midi.clips().get(from.clip_index).cloned()
                    else {
                        return;
                    };
                    if !copy {
                        from_track.midi.remove_clip(from.clip_index);
                    }
                    let mut clip_copy = (*clip_copy).clone();
                    let clip_len = clip_copy.end.saturating_sub(clip_copy.start).max(1);
                    clip_copy.start = to.sample_offset;
                    clip_copy.end = clip_copy.start.saturating_add(clip_len);
                    let max_lane = to_track.midi.ins.len().saturating_sub(1);
                    clip_copy.input_channel = to.input_channel.min(max_lane);
                    to_track.midi.push_clip(clip_copy);
                }
            }
        }
    }

    pub(crate) async fn handle_rename_track(&mut self, action: Action) -> bool {
        let Action::RenameTrack {
            ref old_name,
            ref new_name,
        } = action
        else {
            return false;
        };

        if self.state.lock().tracks.contains_key(new_name) {
            self.notify_clients(Err(format!("Track '{}' already exists", new_name)))
                .await;
            return true;
        }

        let Some(track) = self.state.lock().tracks.remove(old_name) else {
            self.notify_clients(Err(format!("Track '{}' not found", old_name)))
                .await;
            return true;
        };

        track.lock().name = new_name.clone();
        self.state.lock().tracks.insert(new_name.clone(), track);
        for other in self.state.lock().tracks.values() {
            let mut other = other.lock();
            if other.parent_track.as_deref() == Some(old_name.as_str()) {
                other.parent_track = Some(new_name.clone());
            }
        }

        if let Some(recording) = self.recording.audio_recordings.remove(old_name) {
            self.recording
                .audio_recordings
                .insert(new_name.clone(), recording);
        }
        if let Some(recording) = self.recording.midi_recordings.remove(old_name) {
            self.recording
                .midi_recordings
                .insert(new_name.clone(), recording);
        }

        for route in &mut self.hw_midi.midi_hw_in_routes {
            if route.to_track == *old_name {
                route.to_track = new_name.clone();
            }
        }
        for route in &mut self.hw_midi.midi_hw_out_routes {
            if route.from_track == *old_name {
                route.from_track = new_name.clone();
            }
        }
        if let Some((armed_track, target, device)) = self.midi_learn.pending_midi_learn.clone()
            && armed_track == *old_name
        {
            self.midi_learn.pending_midi_learn = Some((new_name.clone(), target, device));
        }

        self.notify_clients(Ok(Action::RenameTrack {
            old_name: old_name.clone(),
            new_name: new_name.clone(),
        }))
        .await;

        false
    }
}
