use super::*;

impl Engine {
    pub(crate) async fn handle_hardware_request(&mut self, a: Action) -> bool {
        match a {
            Action::JackAddAudioInputPort => {
                if Self::box_bool(self.handle_jack_add_audio_input_port(a.clone())).await {
                    return true;
                }
            }
            Action::JackRemoveAudioInputPort(_removed_port) => {
                if self
                    .handle_jack_remove_audio_input_port(_removed_port, a.clone())
                    .await
                {
                    return true;
                }
            }
            Action::JackAddAudioOutputPort => {
                if Self::box_bool(self.handle_jack_add_audio_output_port(a.clone())).await {
                    return true;
                }
            }
            Action::JackRemoveAudioOutputPort(_removed_port) => {
                if self
                    .handle_jack_remove_audio_output_port(_removed_port, a.clone())
                    .await
                {
                    return true;
                }
            }
            Action::JackGetGraph => {
                #[cfg(unix)]
                {
                    match self
                        .jack_runtime
                        .as_ref()
                        .ok_or(
                            "JACK runtime is not active; open the JACK backend first".to_string(),
                        )
                        .and_then(|jack| jack.graph_info())
                    {
                        Ok(graph) => self.notify_query_reply(QueryReply::JackGraph(graph)).await,
                        Err(e) => self.notify_clients(Err(e)).await,
                    }
                }
                #[cfg(not(unix))]
                {
                    self.notify_clients(Err(
                        "JACK backend is not available on this platform build".to_string(),
                    ))
                    .await;
                }
                return true;
            }
            Action::JackConnect {
                ref source,
                ref destination,
            } => {
                #[cfg(unix)]
                {
                    match self
                        .jack_runtime
                        .as_ref()
                        .ok_or(
                            "JACK runtime is not active; open the JACK backend first".to_string(),
                        )
                        .and_then(|jack| jack.connect_ports_by_name(source, destination))
                        .and_then(|_| {
                            self.jack_runtime
                                .as_ref()
                                .expect("JACK runtime was checked")
                                .graph_info()
                        }) {
                        Ok(graph) => {
                            self.notify_clients(Ok(a.clone())).await;
                            self.notify_query_reply(QueryReply::JackGraph(graph)).await;
                        }
                        Err(e) => self.notify_clients(Err(e)).await,
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = (source, destination);
                    self.notify_clients(Err(
                        "JACK backend is not available on this platform build".to_string(),
                    ))
                    .await;
                }
                return true;
            }
            Action::JackDisconnect {
                ref source,
                ref destination,
            } => {
                #[cfg(unix)]
                {
                    match self
                        .jack_runtime
                        .as_ref()
                        .ok_or(
                            "JACK runtime is not active; open the JACK backend first".to_string(),
                        )
                        .and_then(|jack| jack.disconnect_ports_by_name(source, destination))
                        .and_then(|_| {
                            self.jack_runtime
                                .as_ref()
                                .expect("JACK runtime was checked")
                                .graph_info()
                        }) {
                        Ok(graph) => {
                            self.notify_clients(Ok(a.clone())).await;
                            self.notify_query_reply(QueryReply::JackGraph(graph)).await;
                        }
                        Err(e) => self.notify_clients(Err(e)).await,
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = (source, destination);
                    self.notify_clients(Err(
                        "JACK backend is not available on this platform build".to_string(),
                    ))
                    .await;
                }
                return true;
            }
            _ => {}
        }
        false
    }
}
