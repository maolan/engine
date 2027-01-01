use super::*;

impl Engine {
    pub(crate) async fn handle_track_set_clap_parameter(&mut self, a: Action) -> bool {
        let Action::TrackSetClapParameter {
            ref track_name,
            instance_id,
            param_id,
            value,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "CLAP parameter changes")
            .await
        {
            return true;
        }
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                let track = track.lock();
                if let Err(e) = track.set_clap_parameter(instance_id, param_id, value) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                if !self.transport.playing
                    && let Err(e) = track.flush_clap_parameter_update(instance_id)
                {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                self.notify_clients(Ok(a.clone())).await;
            }
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        }

        false
    }

    pub(crate) async fn handle_clip_set_clap_parameter(&mut self, a: Action) -> bool {
        let Action::ClipSetClapParameter {
            ref track_name,
            clip_idx,
            instance_id,
            param_id,
            value,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "CLAP parameter changes")
            .await
        {
            return true;
        }
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                let mut track = track.lock();
                if let Err(e) =
                    track.clip_set_clap_parameter(clip_idx, instance_id, param_id, value)
                {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                if !self.transport.playing
                    && let Err(e) = track.clip_flush_clap_parameter_update(clip_idx, instance_id)
                {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                self.notify_clients(Ok(a.clone())).await;
            }
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        }

        false
    }

    pub(crate) async fn handle_clip_get_clap_parameters(&mut self, a: Action) -> bool {
        let Action::ClipGetClapParameters {
            ref track_name,
            clip_idx,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().clip_get_clap_parameters(clip_idx, instance_id) {
                Ok(parameters) => {
                    self.notify_query_reply(QueryReply::ClipClapParameters {
                        track_name: track_name.clone(),
                        clip_idx,
                        instance_id,
                        parameters,
                    })
                    .await;
                }
                Err(e) => {
                    self.notify_clients(Err(e)).await;
                }
            },
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        };
        false
    }

    pub(crate) async fn handle_track_set_clap_parameter_at(&mut self, a: Action) -> bool {
        let Action::TrackSetClapParameterAt {
            ref track_name,
            instance_id,
            param_id,
            value,
            frame,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "CLAP parameter changes")
            .await
        {
            return true;
        }
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) =
                    track
                        .lock()
                        .set_clap_parameter_at(instance_id, param_id, value, frame)
                {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                self.notify_clients(Ok(a.clone())).await;
            }
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        }

        false
    }

    pub(crate) async fn handle_track_begin_clap_parameter_edit(&mut self, a: Action) -> bool {
        let Action::TrackBeginClapParameterEdit {
            ref track_name,
            instance_id,
            param_id,
            frame,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "CLAP parameter edit gestures")
            .await
        {
            return true;
        }
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track
                    .lock()
                    .begin_clap_parameter_edit(instance_id, param_id, frame)
                {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                self.begin_clap_parameter_gesture(track_name, instance_id, param_id);
                self.notify_clients(Ok(a.clone())).await;
            }
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        }

        false
    }

    pub(crate) async fn handle_track_end_clap_parameter_edit(&mut self, a: Action) -> bool {
        let Action::TrackEndClapParameterEdit {
            ref track_name,
            instance_id,
            param_id,
            frame,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "CLAP parameter edit gestures")
            .await
        {
            return true;
        }
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track
                    .lock()
                    .end_clap_parameter_edit(instance_id, param_id, frame)
                {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                self.end_clap_parameter_gesture(track_name, instance_id, param_id);
                self.notify_clients(Ok(a.clone())).await;
            }
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        }

        false
    }

    pub(crate) async fn handle_track_clap_snapshot_state(&mut self, a: Action) -> bool {
        let Action::TrackClapSnapshotState {
            ref track_name,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                let plugin_id = track
                    .lock()
                    .clap_plugins
                    .iter()
                    .find(|instance| instance.id == instance_id)
                    .map(|instance| instance.processor.plugin_id().to_string())
                    .unwrap_or_default();
                match track.lock().clap_snapshot_state(instance_id) {
                    Ok(state) => {
                        self.notify_event(Event::TrackClapStateSnapshot {
                            track_name: track_name.clone(),
                            instance_id,
                            plugin_id,
                            state: Box::new(state),
                        })
                        .await;
                    }
                    Err(e) => {
                        self.notify_clients(Err(e)).await;
                    }
                }
            }
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        };
        false
    }

    pub(crate) async fn handle_track_clap_restore_state(&mut self, a: Action) -> bool {
        let Action::TrackClapRestoreState {
            ref track_name,
            instance_id,
            ref state,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "CLAP state restore")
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
        let track = track.lock();
        if track.audio.processing() {
            self.notify_clients(Err(format!(
                            "Track '{}' is currently processing audio; stop playback before restoring CLAP state",
                            track_name
                        )))
                        .await;
            return true;
        }
        if let Err(e) = track.clap_restore_state(instance_id, state) {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_clip_clap_restore_state(&mut self, a: Action) -> bool {
        let Action::ClipClapRestoreState {
            ref track_name,
            clip_idx,
            instance_id,
            ref state,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "CLAP state restore")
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
        let mut track = track.lock();
        if track.audio.processing() {
            self.notify_clients(Err(format!(
                            "Track '{}' is currently processing audio; stop playback before restoring CLAP state",
                            track_name
                        )))
                        .await;
            return true;
        }
        if let Err(e) = track.clip_clap_restore_state(clip_idx, instance_id, state) {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_track_snapshot_all_clap_states(&mut self, a: Action) -> bool {
        let Action::TrackSnapshotAllClapStates { ref track_name } = a else {
            return false;
        };

        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let instances: Vec<_> = {
            let locked = track.lock();
            locked
                .clap_plugins
                .iter()
                .map(|i| (i.id, i.processor.plugin_id().to_string()))
                .collect()
        };
        for (instance_id, plugin_id) in instances {
            match track.lock().clap_snapshot_state(instance_id) {
                Ok(state) => {
                    self.notify_event(Event::TrackClapStateSnapshot {
                        track_name: track_name.clone(),
                        instance_id,
                        plugin_id,
                        state: Box::new(state),
                    })
                    .await;
                }
                Err(_e) => {}
            }
        }
        self.notify_event(Event::TrackSnapshotAllClapStatesDone {
            track_name: track_name.clone(),
        })
        .await;

        false
    }
}
