use super::*;

impl Engine {
    pub(crate) async fn handle_track_remove_audio_output(&mut self, a: Action) -> bool {
        let Action::TrackRemoveAudioOutput(ref name) = a else {
            return false;
        };

        let track = match self.track_handle_or_err(name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let (hw_outputs, track_inputs) = {
            let state = self.state.lock();
            let hw_outputs = self.all_hw_output_audio_ports();
            let track_inputs = state
                .tracks
                .iter()
                .filter(|(track_name, _)| *track_name != name)
                .flat_map(|(_, handle)| handle.lock().audio.ins.clone())
                .collect::<Vec<_>>();
            (hw_outputs, track_inputs)
        };
        if let Err(e) = track.lock().remove_audio_output(&hw_outputs, &track_inputs) {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_track_toggle_folder(&mut self, a: Action) -> bool {
        let Action::TrackToggleFolder { ref track_name } = a else {
            return false;
        };

        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        {
            let t = track.lock();
            t.folder_open.fetch_not(Ordering::Relaxed);
        }
        self.notify_clients(Ok(Action::TrackToggleFolder {
            track_name: track_name.clone(),
        }))
        .await;

        self.notify_clients(Ok(Action::TrackSetFolder {
            track_name: track_name.clone(),
            is_folder: track.lock().is_folder,
        }))
        .await;

        false
    }

    pub(crate) async fn handle_add_grouped_clip(&mut self, a: Action) -> bool {
        let Action::AddGroupedClip {
            ref track_name,
            kind,
            ref audio_clip,
            ref midi_clip,
        } = a
        else {
            return false;
        };

        self.add_grouped_clip_to_track(track_name, kind, audio_clip.clone(), midi_clip.clone());
        if let Some(track) = self.state.lock().tracks.get(track_name).cloned() {
            // Track::lock() is not a mutex. Finish cache mutations at this
            // cycle boundary before another request or audio cycle can use the track.
            track.lock().preload_clips();
            tracing::debug!(
                "Preloaded clips for track '{}' after AddGroupedClip",
                track_name
            );
        }

        false
    }

    pub(crate) async fn handle_track_add_audio_input(&mut self, a: Action) -> bool {
        let Action::TrackAddAudioInput(ref name) = a else {
            return false;
        };

        let track = match self.track_handle_or_err(name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        if let Err(e) = track.lock().add_audio_input() {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_track_add_audio_output(&mut self, a: Action) -> bool {
        let Action::TrackAddAudioOutput(ref name) = a else {
            return false;
        };

        let track = match self.track_handle_or_err(name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        if let Err(e) = track.lock().add_audio_output() {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_track_remove_audio_input(&mut self, a: Action) -> bool {
        let Action::TrackRemoveAudioInput(ref name) = a else {
            return false;
        };

        let track = match self.track_handle_or_err(name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        if let Err(e) = track.lock().remove_audio_input() {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_track_midi_cc(&mut self, a: Action) -> bool {
        let Action::TrackMidiCc {
            ref track_name,
            channel,
            cc,
            value,
        } = a
        else {
            return false;
        };

        if let Some(track) = self.state.lock().tracks.get(track_name) {
            track
                .lock()
                .rt
                .pending_automation_midi_events
                .push(MidiEvent::new(
                    0,
                    vec![0xB0 | channel.min(15), cc.min(127), value.min(127)],
                ));
        }

        false
    }

    pub(crate) async fn handle_track_toggle_arm(&mut self, a: Action) -> bool {
        let Action::TrackToggleArm(ref name) = a else {
            return false;
        };

        if self.reject_if_track_frozen(name, "arming/disarming").await {
            return true;
        }
        if let Some(track) = self.state.lock().tracks.get(name).cloned() {
            track.lock().arm();
            let armed = track.lock().armed();
            if !armed && self.recording.audio_recordings.contains_key(name) {
                self.flush_track_recording(name).await;
            }
        } else {
            tracing::warn!(
                "TrackToggleArm for '{}' but track not found in engine",
                name
            );
        }

        false
    }

    pub(crate) async fn handle_track_set_midi_lane_channel(&mut self, a: Action) -> bool {
        let Action::TrackSetMidiLaneChannel {
            ref track_name,
            lane,
            channel,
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
        track.lock().set_midi_lane_channel(lane, channel);

        false
    }

    pub(crate) async fn handle_track_set_mpe_zone(&mut self, a: Action) -> bool {
        let Action::TrackSetMpeZone {
            ref track_name,
            manager_channel,
            member_count,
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
        track.lock().set_mpe_zone(manager_channel, member_count);

        false
    }

    pub(crate) async fn handle_track_set_mpe_pitch_bend_sensitivity(&mut self, a: Action) -> bool {
        let Action::TrackSetMpePitchBendSensitivity {
            ref track_name,
            channel,
            semitones,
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
        track
            .lock()
            .set_mpe_pitch_bend_sensitivity(channel, semitones);

        false
    }

    pub(crate) async fn handle_track_set_frozen(&mut self, a: Action) -> bool {
        let Action::TrackSetFrozen {
            ref track_name,
            frozen,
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
        track.lock().set_frozen(frozen);

        false
    }

    pub(crate) async fn handle_track_clear_default_passthrough(&mut self, a: Action) -> bool {
        let Action::TrackClearDefaultPassthrough { ref track_name } = a else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "plugin graph editing")
            .await
        {
            return true;
        }
        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        track.lock().clear_default_passthrough();

        false
    }

    pub(crate) async fn handle_set_clip_fade(&mut self, a: Action) -> bool {
        let Action::SetClipFade {
            ref track_name,
            clip_index,
            kind,
            fade_enabled,
            fade_in_samples,
            fade_out_samples,
        } = a
        else {
            return false;
        };

        self.set_clip_fade(
            track_name,
            clip_index,
            kind,
            fade_enabled,
            fade_in_samples,
            fade_out_samples,
        );

        false
    }
}
