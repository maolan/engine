use super::*;

impl Engine {
    pub(crate) async fn handle_track_set_session_slot(&mut self, a: Action) -> bool {
        let Action::TrackSetSessionSlot {
            ref track_name,
            scene_index,
            ref clip_id,
        } = a
        else {
            return false;
        };

        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let mut track = track.lock();
        match clip_id {
            Some(id) => {
                let on_track = track.audio.clips().iter().any(|clip| clip.id == *id)
                    || track.midi.clips().iter().any(|clip| clip.id == *id);
                let in_pool = track
                    .rt
                    .session_clip_pool_audio
                    .iter()
                    .any(|clip| clip.id == *id)
                    || track
                        .rt
                        .session_clip_pool_midi
                        .iter()
                        .any(|clip| clip.id == *id);
                if !on_track && !in_pool {
                    let state = self.state.lock();
                    if let Some(data) = state.unused_audio_clips.iter().find(|clip| clip.id == *id)
                    {
                        track
                            .rt
                            .session_clip_pool_audio
                            .push(Arc::new(Self::audio_clip_from_data(data)));
                    } else if let Some(data) =
                        state.unused_midi_clips.iter().find(|clip| clip.id == *id)
                    {
                        track
                            .rt
                            .session_clip_pool_midi
                            .push(Arc::new(Self::midi_clip_from_data(data)));
                    }
                }
                let (play_enabled, stop_enabled) = track
                    .rt
                    .session_slots
                    .get(&scene_index)
                    .map(|slot| (slot.play_enabled, slot.stop_enabled))
                    .unwrap_or((true, false));
                track.rt.session_slots.insert(
                    scene_index,
                    SessionSlot {
                        clip_id: id.clone(),
                        groove: None,
                        play_enabled,
                        stop_enabled,
                    },
                );
            }
            None => {
                track.rt.session_slots.remove(&scene_index);
            }
        }
        track.rt.prune_session_clip_pool();

        false
    }

    pub(crate) async fn handle_track_set_session_slot_groove(&mut self, a: Action) -> bool {
        let Action::TrackSetSessionSlotGroove {
            ref track_name,
            scene_index,
            ref groove,
        } = a
        else {
            return false;
        };
        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let mut track = track.lock();
        if let Some(slot) = track.rt.session_slots.get_mut(&scene_index)
            && !slot.clip_id.is_empty()
        {
            slot.groove = groove.clone();
            track.rt.clip_groove_shifters.clear();
        }
        false
    }

    pub(crate) async fn handle_track_set_session_slot_play_enabled(&mut self, a: Action) -> bool {
        let Action::TrackSetSessionSlotPlayEnabled {
            ref track_name,
            scene_index,
            enabled,
        } = a
        else {
            return false;
        };

        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let mut track = track.lock();
        track
            .rt
            .session_slots
            .entry(scene_index)
            .or_insert_with(|| SessionSlot {
                clip_id: String::new(),
                groove: None,
                play_enabled: false,
                stop_enabled: false,
            })
            .play_enabled = enabled;

        false
    }

    pub(crate) async fn handle_track_set_session_slot_stop_enabled(&mut self, a: Action) -> bool {
        let Action::TrackSetSessionSlotStopEnabled {
            ref track_name,
            scene_index,
            enabled,
        } = a
        else {
            return false;
        };

        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let mut track = track.lock();
        track
            .rt
            .session_slots
            .entry(scene_index)
            .or_insert_with(|| SessionSlot {
                clip_id: String::new(),
                groove: None,
                play_enabled: false,
                stop_enabled: false,
            })
            .stop_enabled = enabled;

        false
    }
}
