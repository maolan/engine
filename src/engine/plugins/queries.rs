use super::*;

impl Engine {
    pub(crate) async fn handle_track_clear_plugins(&mut self, a: Action) -> bool {
        let Action::TrackClearPlugins { ref track_name } = a else {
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
        track.lock().clear_plugins();
        self.notify_event(Event::Log {
            source: "engine".to_string(),
            message: format!("Cleared plugins from track '{track_name}'"),
        })
        .await;

        false
    }

    pub(crate) async fn handle_track_clap_collect_resources(&mut self, a: Action) -> bool {
        let Action::TrackClapCollectResources {
            ref track_name,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                let files = track.lock().clap_collect_resources(instance_id).unwrap_or_else(|e| {
                            tracing::warn!(track_name = %track_name, instance_id, error = %e, "Failed to collect CLAP resources");
                            Vec::new()
                        });
                self.notify_event(Event::TrackClapResourceFiles {
                    track_name: track_name.clone(),
                    instance_id,
                    files,
                })
                .await;
            }
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        };
        false
    }

    pub(crate) async fn handle_track_get_clap_parameters(&mut self, a: Action) -> bool {
        let Action::TrackGetClapParameters {
            ref track_name,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().get_clap_parameters(instance_id) {
                Ok(parameters) => {
                    self.notify_query_reply(QueryReply::TrackClapParameters {
                        track_name: track_name.clone(),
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

    pub(crate) async fn handle_clip_clap_snapshot_state(&mut self, a: Action) -> bool {
        let Action::ClipClapSnapshotState {
            ref track_name,
            clip_idx,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().clip_clap_snapshot_state(clip_idx, instance_id) {
                Ok((plugin_id, state)) => {
                    self.notify_event(Event::ClipClapStateSnapshot {
                        track_name: track_name.clone(),
                        clip_idx,
                        instance_id,
                        plugin_id,
                        state: Box::new(state),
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

    pub(crate) async fn handle_track_get_vst3_graph(&mut self, a: Action) -> bool {
        let Action::TrackGetVst3Graph { ref track_name } = a else {
            return false;
        };

        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                let t = track.lock();
                let plugins = t.vst3_graph_plugins();
                let connections = t.vst3_graph_connections();
                self.notify_query_reply(QueryReply::TrackVst3Graph {
                    track_name: track_name.clone(),
                    plugins,
                    connections,
                })
                .await;
            }
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        }

        false
    }

    pub(crate) async fn handle_clip_set_vst3_parameter(&mut self, a: Action) -> bool {
        let Action::ClipSetVst3Parameter {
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
            .reject_if_track_frozen(track_name, "VST3 parameter changes")
            .await
        {
            return true;
        }
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) =
                    track
                        .lock()
                        .clip_set_vst3_parameter(clip_idx, instance_id, param_id, value)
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

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_clip_set_au_parameter(&mut self, a: Action) -> bool {
        let Action::ClipSetAuParameter {
            ref track_name,
            clip_idx,
            instance_id,
            param_index,
            value,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "AU parameter changes")
            .await
        {
            return true;
        }
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) =
                    track
                        .lock()
                        .clip_set_au_parameter(clip_idx, instance_id, param_index, value)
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

    pub(crate) async fn handle_track_get_vst3_parameters(&mut self, a: Action) -> bool {
        let Action::TrackGetVst3Parameters {
            ref track_name,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().get_vst3_parameters(instance_id) {
                Ok(parameters) => {
                    self.notify_query_reply(QueryReply::TrackVst3Parameters {
                        track_name: track_name.clone(),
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

    pub(crate) async fn handle_clip_get_vst3_parameters(&mut self, a: Action) -> bool {
        let Action::ClipGetVst3Parameters {
            ref track_name,
            clip_idx,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().clip_get_vst3_parameters(clip_idx, instance_id) {
                Ok(parameters) => {
                    self.notify_query_reply(QueryReply::ClipVst3Parameters {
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

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_track_get_au_parameters(&mut self, a: Action) -> bool {
        let Action::TrackGetAuParameters {
            ref track_name,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().get_au_parameters(instance_id) {
                Ok(parameters) => {
                    self.notify_query_reply(QueryReply::TrackAuParameters {
                        track_name: track_name.clone(),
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

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_clip_get_au_parameters(&mut self, a: Action) -> bool {
        let Action::ClipGetAuParameters {
            ref track_name,
            clip_idx,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().clip_get_au_parameters(clip_idx, instance_id) {
                Ok(parameters) => {
                    self.notify_query_reply(QueryReply::ClipAuParameters {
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
}
