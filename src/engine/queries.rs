use super::*;
use crate::message::{Event, QueryReply};
use crate::osc::{OscArg, build_error_packet, build_osc_packet};

impl Engine {
    pub(crate) async fn handle_parameter_echo(&mut self, action: Action) {
        #[cfg(feature = "plugins")]
        match &action {
            Action::TrackBeginClapParameterEdit {
                track_name,
                instance_id,
                param_id,
                ..
            } => self.begin_clap_parameter_gesture(track_name, *instance_id, *param_id),
            Action::TrackEndClapParameterEdit {
                track_name,
                instance_id,
                param_id,
                ..
            } => self.end_clap_parameter_gesture(track_name, *instance_id, *param_id),
            Action::TrackSetClapParameter {
                track_name,
                instance_id,
                param_id,
                value,
            } => {
                let previous = self.track_handle_by_name(track_name).and_then(|track| {
                    let track = track.lock();
                    let plugin = track
                        .clap_plugins
                        .iter()
                        .find(|plugin| plugin.id == *instance_id)?;
                    plugin.processor.accept_parameter_echo(*param_id, *value)
                });
                if let Some(previous) = previous
                    && previous as f32 != *value as f32
                    && !self.history_suspended
                {
                    let inverse = Action::TrackSetClapParameter {
                        track_name: track_name.clone(),
                        instance_id: *instance_id,
                        param_id: *param_id,
                        value: previous,
                    };
                    self.record_action_with_inverse(action.clone(), vec![inverse]);
                }
            }
            _ => {}
        }
        self.notify_clients(Ok(action)).await;
    }

    pub(crate) async fn notify_clients(&mut self, action: Result<Action, String>) {
        self.clients.retain(|client| !client.is_closed());
        for client in self.clients.iter() {
            if client
                .send(Message::Response(action.clone()))
                .await
                .is_err()
            {}
        }
        if let Some(reply_to) = self.osc_reply_target
            && let Err(reason) = &action
        {
            self.send_osc_reply(reply_to, &build_error_packet(reason));
        }
    }

    /// Broadcast an unsolicited state report / event to all clients. The
    /// OSC reply path intentionally handles only the query-answer subset
    /// (see `notify_query_reply`); events that used to produce OSC output
    /// while wrapped in `Ok(Action::...)` were query answers and now live
    /// there. `OfflineBounceFinished` errors keep the error-packet behavior.
    ///
    /// Repeated telemetry is best-effort so a slow consumer cannot stall
    /// playback. State changes and operation completion events must arrive:
    /// saving, for example, waits for every plugin snapshot and completion.
    pub(crate) async fn notify_event(&mut self, event: Event) {
        let best_effort = matches!(
            event,
            Event::TransportPositionAt { .. }
                | Event::TransportPosition(_)
                | Event::TrackMeters { .. }
                | Event::SessionRuntimeReport { .. }
                | Event::AudioXruns { .. }
                | Event::IoDelayReport { .. }
                | Event::TrackAutomationLevel { .. }
                | Event::TrackAutomationBalance { .. }
                | Event::Log { .. }
        );
        self.clients.retain(|client| !client.is_closed());
        for client in self.clients.iter() {
            if !best_effort {
                let _ = client.send(Message::Event(event.clone())).await;
                continue;
            }
            match client.try_send(Message::Event(event.clone())) {
                Ok(()) => {}
                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                    // Repeated telemetry can be refreshed by a later report.
                }
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                    // Pruned by the retain below.
                }
            }
        }
        self.clients.retain(|client| !client.is_closed());
        if let Some(reply_to) = self.osc_reply_target
            && let Event::OfflineBounceFinished(result) = &event
            && let Err(reason) = result.as_ref()
        {
            self.send_osc_reply(reply_to, &build_error_packet(reason));
        }
    }

    /// Deliver a query answer to all clients, with the OSC mapping for the
    /// state-report subset OSC clients consume.
    pub(crate) async fn notify_query_reply(&mut self, reply: QueryReply) {
        self.clients.retain(|client| !client.is_closed());
        for client in self.clients.iter() {
            if client
                .send(Message::QueryReply(reply.clone()))
                .await
                .is_err()
            {}
        }
        if let Some(reply_to) = self.osc_reply_target {
            match &reply {
                QueryReply::TrackList(names) => {
                    let args: Vec<OscArg> = names
                        .iter()
                        .map(|name| OscArg::String(name.clone()))
                        .collect();
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet("/response/tracks", &"s".repeat(names.len()), &args),
                    );
                }
                QueryReply::TransportState {
                    sample,
                    tempo_bpm,
                    playing,
                    paused: _,
                    tsig_num,
                    tsig_denom,
                } => {
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet(
                            "/response/transport",
                            "idffii",
                            &[
                                OscArg::Int(*sample as i32),
                                OscArg::Int(if *playing { 1 } else { 0 }),
                                OscArg::Float(*tempo_bpm as f32),
                                OscArg::Float(0.0), // placeholder for future beat position
                                OscArg::Int(*tsig_num as i32),
                                OscArg::Int(*tsig_denom as i32),
                            ],
                        ),
                    );
                }
                QueryReply::MeterSnapshot {
                    hw_out_db,
                    track_meters,
                    ..
                } => {
                    let mut args: Vec<OscArg> = Vec::new();
                    args.push(OscArg::Int(hw_out_db.len() as i32));
                    for db in hw_out_db.iter() {
                        args.push(OscArg::Float(*db));
                    }
                    args.push(OscArg::Int(track_meters.len() as i32));
                    for (name, channels) in track_meters.iter() {
                        args.push(OscArg::String(name.clone()));
                        args.push(OscArg::Int(channels.len() as i32));
                        for db in channels.iter() {
                            args.push(OscArg::Float(*db));
                        }
                    }
                    let types = args
                        .iter()
                        .map(|a| match a {
                            OscArg::String(_) => 's',
                            OscArg::Int(_) => 'i',
                            OscArg::Float(_) => 'f',
                        })
                        .collect::<String>();
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet("/response/meters", &types, &args),
                    );
                }
                #[cfg(feature = "plugins")]
                QueryReply::TrackPluginGraph {
                    track_name,
                    plugins,
                    connections: _,
                    connectable_connections: _,
                } => {
                    let mut args: Vec<OscArg> = vec![OscArg::String(track_name.clone())];
                    args.push(OscArg::Int(plugins.len() as i32));
                    for plugin in plugins.iter() {
                        args.push(OscArg::Int(plugin.instance_id as i32));
                        args.push(OscArg::String(plugin.format.clone()));
                        args.push(OscArg::String(plugin.uri.clone()));
                        args.push(OscArg::String(plugin.name.clone()));
                        args.push(OscArg::Int(plugin.bypassed as i32));
                    }
                    let types = args
                        .iter()
                        .map(|a| match a {
                            OscArg::String(_) => 's',
                            OscArg::Int(_) => 'i',
                            OscArg::Float(_) => 'f',
                        })
                        .collect::<String>();
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet("/response/plugins", &types, &args),
                    );
                }
                #[cfg(feature = "plugins")]
                QueryReply::ClapPlugins(plugins) => {
                    let args: Vec<OscArg> = plugins
                        .iter()
                        .map(|p| OscArg::String(format!("{}|{}", p.path, p.name)))
                        .collect();
                    let types = "s".repeat(args.len());
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet("/response/clap_plugins", &types, &args),
                    );
                }
                #[cfg(feature = "plugins")]
                QueryReply::Vst3Plugins(plugins) => {
                    let args: Vec<OscArg> = plugins
                        .iter()
                        .map(|p| OscArg::String(format!("{}|{}", p.id, p.name)))
                        .collect();
                    let types = "s".repeat(args.len());
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet("/response/vst3_plugins", &types, &args),
                    );
                }
                #[cfg(target_os = "macos")]
                #[cfg(all(target_os = "macos", feature = "plugins"))]
                QueryReply::AuPlugins(plugins) => {
                    let args: Vec<OscArg> = plugins
                        .iter()
                        .map(|p| OscArg::String(format!("{}|{}", p.id, p.name)))
                        .collect();
                    let types = "s".repeat(args.len());
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet("/response/au_plugins", &types, &args),
                    );
                }
                #[cfg(unix)]
                #[cfg(all(unix, feature = "plugins"))]
                QueryReply::Lv2Plugins(plugins) => {
                    let args: Vec<OscArg> = plugins
                        .iter()
                        .map(|p| OscArg::String(format!("{}|{}", p.uri, p.name)))
                        .collect();
                    let types = "s".repeat(args.len());
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet("/response/lv2_plugins", &types, &args),
                    );
                }
                #[cfg(target_os = "macos")]
                #[cfg(all(target_os = "macos", feature = "plugins"))]
                QueryReply::AuPluginsUnavailable { error } => {
                    self.send_osc_reply(reply_to, &build_error_packet(error));
                }
                #[cfg(feature = "plugins")]
                QueryReply::ClapPluginsUnavailable { error }
                | QueryReply::Vst3PluginsUnavailable { error } => {
                    self.send_osc_reply(reply_to, &build_error_packet(error));
                }
                #[cfg(unix)]
                #[cfg(all(unix, feature = "plugins"))]
                QueryReply::Lv2PluginsUnavailable { error } => {
                    self.send_osc_reply(reply_to, &build_error_packet(error));
                }
                #[cfg(feature = "plugins")]
                QueryReply::TrackClapParameters {
                    track_name,
                    instance_id,
                    parameters,
                } => {
                    let json = serde_json::json!(
                        parameters
                            .iter()
                            .map(|p| serde_json::json!({
                                "id": p.id,
                                "name": p.name,
                                "module": p.module,
                                "min_value": p.min_value,
                                "max_value": p.max_value,
                                "default_value": p.default_value,
                            }))
                            .collect::<Vec<_>>()
                    )
                    .to_string();
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet(
                            "/response/plugin_parameters",
                            "siss",
                            &[
                                OscArg::String(track_name.clone()),
                                OscArg::Int(*instance_id as i32),
                                OscArg::String("clap".to_string()),
                                OscArg::String(json),
                            ],
                        ),
                    );
                }
                #[cfg(target_os = "macos")]
                #[cfg(all(target_os = "macos", feature = "plugins"))]
                QueryReply::TrackAuParameters {
                    track_name,
                    instance_id,
                    parameters,
                } => {
                    let json = serde_json::to_string(parameters).unwrap_or_default();
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet(
                            "/response/plugin_parameters",
                            "siss",
                            &[
                                OscArg::String(track_name.clone()),
                                OscArg::Int(*instance_id as i32),
                                OscArg::String("au".to_string()),
                                OscArg::String(json),
                            ],
                        ),
                    );
                }
                #[cfg(feature = "plugins")]
                QueryReply::TrackVst3Parameters {
                    track_name,
                    instance_id,
                    parameters,
                } => {
                    let json = serde_json::to_string(parameters).unwrap_or_default();
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet(
                            "/response/plugin_parameters",
                            "siss",
                            &[
                                OscArg::String(track_name.clone()),
                                OscArg::Int(*instance_id as i32),
                                OscArg::String("vst3".to_string()),
                                OscArg::String(json),
                            ],
                        ),
                    );
                }
                #[cfg(unix)]
                #[cfg(all(unix, feature = "plugins"))]
                QueryReply::TrackLv2PluginControls {
                    track_name,
                    instance_id,
                    controls,
                    instance_access_handle: _,
                } => {
                    let json = serde_json::json!(
                        controls
                            .iter()
                            .map(|c| serde_json::json!({
                                "index": c.index,
                                "name": c.name,
                                "min": c.min,
                                "max": c.max,
                                "value": c.value,
                            }))
                            .collect::<Vec<_>>()
                    )
                    .to_string();
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet(
                            "/response/plugin_parameters",
                            "siss",
                            &[
                                OscArg::String(track_name.clone()),
                                OscArg::Int(*instance_id as i32),
                                OscArg::String("lv2".to_string()),
                                OscArg::String(json),
                            ],
                        ),
                    );
                }
                #[cfg(feature = "plugins")]
                QueryReply::TrackClapNoteNames {
                    track_name,
                    note_names,
                } => {
                    let json = serde_json::to_string(note_names).unwrap_or_default();
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet(
                            "/response/clap_note_names",
                            "ss",
                            &[OscArg::String(track_name.clone()), OscArg::String(json)],
                        ),
                    );
                }
                #[cfg(unix)]
                #[cfg(all(unix, feature = "plugins"))]
                QueryReply::TrackLv2Midnam {
                    track_name,
                    note_names,
                } => {
                    let json = serde_json::to_string(note_names).unwrap_or_default();
                    self.send_osc_reply(
                        reply_to,
                        &build_osc_packet(
                            "/response/lv2_midnam",
                            "ss",
                            &[OscArg::String(track_name.clone()), OscArg::String(json)],
                        ),
                    );
                }
                _ => {}
            }
        }
    }

    pub(crate) fn send_osc_reply(&mut self, reply_to: SocketAddr, packet: &[u8]) {
        if self.osc_reply_socket.is_none() {
            self.osc_reply_socket = UdpSocket::bind("0.0.0.0:0").ok();
        }
        if let Some(socket) = self.osc_reply_socket.as_ref()
            && let Err(error) = socket.send_to(packet, reply_to)
        {
            tracing::warn!("Failed to send OSC reply to {reply_to}: {error}");
        }
    }
}
impl Engine {
    /// Read-only query request arms answered with a client notification.
    pub(crate) async fn handle_query_request(&mut self, a: Action) -> bool {
        match a {
            Action::RequestRecordingPeaks => {
                self.notify_query_reply(QueryReply::RecordingPeaks(self.recording_peak_previews()))
                    .await;
            }
            Action::RequestTrackList => {
                let names: Vec<String> = self
                    .state_snapshot
                    .load_full()
                    .tracks
                    .keys()
                    .cloned()
                    .collect();
                self.notify_query_reply(QueryReply::TrackList(names)).await;
            }
            Action::RequestTransportState => {
                self.notify_query_reply(QueryReply::TransportState {
                    sample: self.audible_transport_sample(),
                    tempo_bpm: self.transport.tempo_bpm,
                    playing: self.transport.playing,
                    paused: !self.transport.transport_running && self.transport.playing,
                    tsig_num: self.transport.tsig_num,
                    tsig_denom: self.transport.tsig_denom,
                })
                .await;
            }
            Action::RequestSessionDiagnostics => {
                self.handle_request_session_diagnostics().await;
            }
            Action::RequestMidiLearnMappingsReport => {
                self.handle_request_midi_learn_mappings_report().await;
            }
            _ => {}
        }
        false
    }
}

#[cfg(all(test, feature = "plugins"))]
mod tests {
    use super::*;

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn save_events_survive_a_full_client_queue() {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(1);
        let mut engine = Engine::new(engine_rx, engine_tx);
        let (client_tx, mut client_rx) = tokio::sync::mpsc::channel(1);
        client_tx
            .send(Message::Event(Event::HistoryState { dirty: true }))
            .await
            .unwrap();
        engine.clients.push(client_tx);

        let send = async {
            engine
                .notify_event(Event::TrackClapStateSnapshot {
                    track_name: "G2L2".into(),
                    instance_id: 0,
                    plugin_id: "modeler".into(),
                    state: Box::new(crate::clap::ClapPluginState {
                        bytes: vec![1, 2, 3],
                    }),
                })
                .await;
            engine
                .notify_event(Event::TrackSnapshotAllClapStatesDone {
                    track_name: "G2L2".into(),
                })
                .await;
        };
        let receive = async {
            assert!(matches!(
                client_rx.recv().await,
                Some(Message::Event(Event::HistoryState { dirty: true }))
            ));
            assert!(matches!(
                client_rx.recv().await,
                Some(Message::Event(Event::TrackClapStateSnapshot { state, .. }))
                    if state.bytes == [1, 2, 3]
            ));
            assert!(matches!(
                client_rx.recv().await,
                Some(Message::Event(Event::TrackSnapshotAllClapStatesDone { track_name }))
                    if track_name == "G2L2"
            ));
        };
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(send, receive);
        })
        .await
        .expect("save notifications must arrive even when the client queue was full");
    }
}
