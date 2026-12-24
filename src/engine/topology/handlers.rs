use super::*;

impl Engine {
    pub(crate) async fn handle_track_set_content_kind(&mut self, a: Action) -> bool {
        let Action::TrackSetContentKind {
            ref track_name,
            content_kind,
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
        track.lock().content_kind = content_kind;
        self.notify_clients(Ok(Action::TrackSetContentKind {
            track_name: track_name.clone(),
            content_kind,
        }))
        .await;
        false
    }

    pub(crate) async fn handle_track_set_folder(&mut self, a: Action) -> bool {
        let Action::TrackSetFolder {
            ref track_name,
            is_folder,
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
        if is_folder {
            let is_master = track.lock().is_master();
            if is_master {
                self.notify_clients(Err(format!(
                    "Track '{}' is the master track and cannot be made a folder",
                    track_name
                )))
                .await;
                return true;
            }
        }
        {
            let mut track = track.lock();
            track.is_folder = is_folder;
            track.ensure_default_audio_passthrough();
            track.ensure_default_midi_passthrough();
        }
        self.notify_clients(Ok(Action::TrackSetFolder {
            track_name: track_name.clone(),
            is_folder,
        }))
        .await;

        false
    }

    #[cfg(feature = "plugins")]
    pub(crate) async fn handle_track_connect_audio(&mut self, a: Action) -> bool {
        let Action::TrackConnectAudio {
            ref track_name,
            ref from,
            from_port,
            ref to,
            to_port,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "routing changes")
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
        if let Err(e) =
            track
                .lock()
                .connect_audio_connectable(from.clone(), from_port, to.clone(), to_port)
        {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    #[cfg(feature = "plugins")]
    pub(crate) async fn handle_track_disconnect_audio(&mut self, a: Action) -> bool {
        let Action::TrackDisconnectAudio {
            ref track_name,
            ref from,
            from_port,
            ref to,
            to_port,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "routing changes")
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
        if let Err(e) =
            track
                .lock()
                .disconnect_audio_connectable(from.clone(), from_port, to.clone(), to_port)
        {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    #[cfg(feature = "plugins")]
    pub(crate) async fn handle_track_connect_midi(&mut self, a: Action) -> bool {
        let Action::TrackConnectMidi {
            ref track_name,
            ref from,
            from_port,
            ref to,
            to_port,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "routing changes")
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
        if let Err(e) =
            track
                .lock()
                .connect_midi_connectable(from.clone(), from_port, to.clone(), to_port)
        {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    #[cfg(feature = "plugins")]
    pub(crate) async fn handle_track_disconnect_midi(&mut self, a: Action) -> bool {
        let Action::TrackDisconnectMidi {
            ref track_name,
            ref from,
            from_port,
            ref to,
            to_port,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "routing changes")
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
        if let Err(e) =
            track
                .lock()
                .disconnect_midi_connectable(from.clone(), from_port, to.clone(), to_port)
        {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_set_clip_pitch_correction(&mut self, a: Action) -> bool {
        let Action::SetClipPitchCorrection {
            ref track_name,
            clip_index,
            ref layer_id,
            ref preview_name,
            ref source_name,
            source_offset,
            source_length,
            ref pitch_correction_points,
            pitch_correction_frame_likeness,
            pitch_correction_inertia_ms,
            pitch_correction_formant_compensation,
        } = a
        else {
            return false;
        };

        self.set_clip_pitch_correction(
            track_name,
            clip_index,
            layer_id.clone(),
            preview_name.clone(),
            source_name.clone(),
            source_offset,
            source_length,
            pitch_correction_points.clone(),
            pitch_correction_frame_likeness,
            pitch_correction_inertia_ms,
            pitch_correction_formant_compensation,
        );

        false
    }
}
