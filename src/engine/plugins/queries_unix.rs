use super::*;

impl Engine {
    #[cfg(unix)]
    pub(crate) async fn handle_track_get_lv2_plugin_controls(&mut self, a: Action) -> bool {
        let Action::TrackGetLv2PluginControls {
            ref track_name,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().get_lv2_plugin_controls(instance_id) {
                Ok(controls) => {
                    self.notify_query_reply(QueryReply::TrackLv2PluginControls {
                        track_name: track_name.clone(),
                        instance_id,
                        controls,
                        instance_access_handle: None,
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

    #[cfg(unix)]
    pub(crate) async fn handle_clip_get_lv2_plugin_controls(&mut self, a: Action) -> bool {
        let Action::ClipGetLv2PluginControls {
            ref track_name,
            clip_idx,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track
                .lock()
                .clip_get_lv2_plugin_controls(clip_idx, instance_id)
            {
                Ok(controls) => {
                    self.notify_query_reply(QueryReply::ClipLv2PluginControls {
                        track_name: track_name.clone(),
                        clip_idx,
                        instance_id,
                        controls,
                        instance_access_handle: None,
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

    #[cfg(unix)]
    pub(crate) async fn handle_track_lv2_snapshot_state(&mut self, a: Action) -> bool {
        let Action::TrackLv2SnapshotState {
            ref track_name,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().lv2_snapshot_state(instance_id) {
                Ok(state) => {
                    self.notify_event(Event::TrackLv2StateSnapshot {
                        track_name: track_name.clone(),
                        instance_id,
                        state,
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

    #[cfg(unix)]
    pub(crate) async fn handle_clip_lv2_snapshot_state(&mut self, a: Action) -> bool {
        let Action::ClipLv2SnapshotState {
            ref track_name,
            clip_idx,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().clip_lv2_snapshot_state(clip_idx, instance_id) {
                Ok(state) => {
                    self.notify_event(Event::ClipLv2StateSnapshot {
                        track_name: track_name.clone(),
                        clip_idx,
                        instance_id,
                        state,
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

    pub(crate) async fn handle_track_vst3_snapshot_state(&mut self, a: Action) -> bool {
        let Action::TrackVst3SnapshotState {
            ref track_name,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().vst3_snapshot_state(instance_id) {
                Ok(state) => {
                    self.notify_event(Event::TrackVst3StateSnapshot {
                        track_name: track_name.clone(),
                        instance_id,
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

    pub(crate) async fn handle_clip_vst3_snapshot_state(&mut self, a: Action) -> bool {
        let Action::ClipVst3SnapshotState {
            ref track_name,
            clip_idx,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().clip_vst3_snapshot_state(clip_idx, instance_id) {
                Ok(state) => {
                    self.notify_event(Event::ClipVst3StateSnapshot {
                        track_name: track_name.clone(),
                        clip_idx,
                        instance_id,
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

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_track_au_snapshot_state(&mut self, a: Action) -> bool {
        let Action::TrackAuSnapshotState {
            ref track_name,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().au_snapshot_state(instance_id) {
                Ok(state) => {
                    self.notify_event(Event::TrackAuStateSnapshot {
                        track_name: track_name.clone(),
                        instance_id,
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

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_clip_au_snapshot_state(&mut self, a: Action) -> bool {
        let Action::ClipAuSnapshotState {
            ref track_name,
            clip_idx,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => match track.lock().clip_au_snapshot_state(clip_idx, instance_id) {
                Ok(state) => {
                    self.notify_event(Event::ClipAuStateSnapshot {
                        track_name: track_name.clone(),
                        clip_idx,
                        instance_id,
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

    pub(crate) async fn handle_track_get_clap_note_names(&mut self, a: Action) -> bool {
        let Action::TrackGetClapNoteNames { ref track_name } = a else {
            return false;
        };

        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let note_names = track.lock().get_clap_note_names();
        self.notify_query_reply(QueryReply::TrackClapNoteNames {
            track_name: track_name.clone(),
            note_names,
        })
        .await;

        false
    }

    #[cfg(unix)]
    pub(crate) async fn handle_track_get_lv2_midnam(&mut self, a: Action) -> bool {
        let Action::TrackGetLv2Midnam { ref track_name } = a else {
            return false;
        };

        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let note_names = track.lock().get_lv2_midnam();
        self.notify_query_reply(QueryReply::TrackLv2Midnam {
            track_name: track_name.clone(),
            note_names,
        })
        .await;

        false
    }

    #[cfg(unix)]
    pub(crate) async fn handle_list_lv2_plugins(&mut self, a: Action) -> bool {
        let Action::ListLv2Plugins = a else {
            return false;
        };

        match crate::plugins::scan_plugins::<crate::plugins::types::Lv2PluginInfo>("lv2") {
            Ok(plugins) => {
                self.notify_query_reply(QueryReply::Lv2Plugins(plugins))
                    .await;
            }
            Err(e) => {
                tracing::error!("LV2 plugin scan failed: {e}");
                self.notify_query_reply(QueryReply::Lv2PluginsUnavailable { error: e })
                    .await;
            }
        }
        true
    }

    pub(crate) async fn handle_list_vst3_plugins(&mut self, a: Action) -> bool {
        let Action::ListVst3Plugins = a else {
            return false;
        };

        match crate::plugins::scan_plugins::<crate::plugins::types::Vst3PluginInfo>("vst3") {
            Ok(plugins) => {
                self.notify_query_reply(QueryReply::Vst3Plugins(plugins))
                    .await;
            }
            Err(e) => {
                tracing::error!("VST3 plugin scan failed: {e}");
                self.notify_query_reply(QueryReply::Vst3PluginsUnavailable { error: e })
                    .await;
            }
        }
        true
    }

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_list_au_plugins(&mut self, a: Action) -> bool {
        let Action::ListAuPlugins = a else {
            return false;
        };

        match crate::plugins::scan_plugins::<crate::plugins::types::AuPluginInfo>("au") {
            Ok(plugins) => {
                self.notify_query_reply(QueryReply::AuPlugins(plugins))
                    .await;
            }
            Err(e) => {
                tracing::error!("AU plugin scan failed: {e}");
                self.notify_query_reply(QueryReply::AuPluginsUnavailable { error: e })
                    .await;
            }
        }
        true
    }

    pub(crate) async fn handle_list_clap_plugins(&mut self, a: Action) -> bool {
        let Action::ListClapPlugins = a else {
            return false;
        };

        match crate::plugins::scan_plugins::<crate::plugins::types::ClapPluginInfo>("clap") {
            Ok(plugins) => {
                self.notify_query_reply(QueryReply::ClapPlugins(plugins))
                    .await;
            }
            Err(e) => {
                tracing::error!("CLAP plugin scan failed: {e}");
                self.notify_query_reply(QueryReply::ClapPluginsUnavailable { error: e })
                    .await;
            }
        }
        true
    }

    pub(crate) async fn handle_list_clap_plugins_with_capabilities(&mut self, a: Action) -> bool {
        let Action::ListClapPluginsWithCapabilities = a else {
            return false;
        };

        match crate::plugins::scan_plugins::<crate::plugins::types::ClapPluginInfo>("clap") {
            Ok(plugins) => {
                self.notify_query_reply(QueryReply::ClapPlugins(plugins))
                    .await;
            }
            Err(e) => {
                tracing::error!("CLAP plugin scan failed: {e}");
                self.notify_query_reply(QueryReply::ClapPluginsUnavailable { error: e })
                    .await;
            }
        }
        true
    }
}
