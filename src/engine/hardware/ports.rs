use super::*;

impl Engine {
    pub(crate) async fn handle_jack_add_audio_input_port(&mut self, a: Action) -> bool {
        #[cfg(unix)]
        {
            let Some(jack) = self.jack_runtime.as_mut() else {
                self.notify_clients(Err(
                    "JACK runtime is not active; open the JACK backend first".to_string(),
                ))
                .await;
                return false;
            };
            let result = jack.add_audio_input_port().map(|_| {
                (
                    jack.input_channels(),
                    jack.output_channels(),
                    jack.sample_rate,
                )
            });
            let (input_channels, output_channels, rate) = match result {
                Ok(info) => info,
                Err(e) => {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            };
            self.publish_hw_ports();
            self.publish_hw_infos(input_channels, output_channels, rate)
                .await;
            match self
                .jack_runtime
                .as_ref()
                .expect("checked jack runtime")
                .graph_info()
            {
                Ok(graph) => {
                    self.notify_query_reply(QueryReply::JackGraph(graph)).await;
                }
                Err(e) => self.notify_clients(Err(e)).await,
            }
            self.notify_clients(Ok(a.clone())).await;
        }
        #[cfg(not(unix))]
        {
            let _ = &a;
            self.notify_clients(Err(
                "JACK backend is not available on this platform build".to_string()
            ))
            .await;
        }
        false
    }

    pub(crate) async fn handle_jack_remove_audio_input_port(
        &mut self,
        _removed_port: usize,
        a: Action,
    ) -> bool {
        #[cfg(unix)]
        {
            let removed_port = _removed_port;
            if self.jack_runtime.is_none() {
                self.notify_clients(Err(
                    "JACK runtime is not active; open the JACK backend first".to_string(),
                ))
                .await;
                return false;
            }
            let Some(removed_io) = self
                .jack_runtime
                .as_ref()
                .and_then(|jack| jack.input_audio_port(removed_port))
            else {
                self.notify_clients(Err(
                    "JACK audio input port index is out of range".to_string()
                ))
                .await;
                return true;
            };
            let reindex_notifications =
                self.reindex_notifications_for_removed_hw_input(removed_port);
            for disconnect in
                self.disconnect_actions_for_removed_hw_input(removed_port, &removed_io)
            {
                if let Err(e) = self.disconnect_audio_route_and_notify(disconnect).await {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            let result = self
                .jack_runtime
                .as_mut()
                .expect("checked jack runtime")
                .remove_audio_input_port(removed_port);
            if let Err(e) = result {
                self.notify_clients(Err(e)).await;
                return true;
            }
            let (input_channels, output_channels, rate) = {
                let jack = self.jack_runtime.as_ref().expect("checked jack runtime");
                (
                    jack.input_channels(),
                    jack.output_channels(),
                    jack.sample_rate,
                )
            };
            self.publish_hw_ports();
            for action in reindex_notifications {
                self.notify_clients(Ok(action)).await;
            }
            self.publish_hw_infos(input_channels, output_channels, rate)
                .await;
            match self
                .jack_runtime
                .as_ref()
                .expect("checked jack runtime")
                .graph_info()
            {
                Ok(graph) => {
                    self.notify_query_reply(QueryReply::JackGraph(graph)).await;
                }
                Err(e) => self.notify_clients(Err(e)).await,
            }
            self.notify_clients(Ok(a.clone())).await;
        }
        #[cfg(not(unix))]
        {
            let _ = &a;
            self.notify_clients(Err(
                "JACK backend is not available on this platform build".to_string()
            ))
            .await;
        }
        false
    }

    pub(crate) async fn handle_jack_add_audio_output_port(&mut self, a: Action) -> bool {
        #[cfg(unix)]
        {
            let Some(jack) = self.jack_runtime.as_mut() else {
                self.notify_clients(Err(
                    "JACK runtime is not active; open the JACK backend first".to_string(),
                ))
                .await;
                return false;
            };
            let result = jack.add_audio_output_port().map(|_| {
                (
                    jack.input_channels(),
                    jack.output_channels(),
                    jack.sample_rate,
                )
            });
            let (input_channels, output_channels, rate) = match result {
                Ok(info) => info,
                Err(e) => {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            };
            self.publish_hw_ports();
            self.publish_hw_infos(input_channels, output_channels, rate)
                .await;
            match self
                .jack_runtime
                .as_ref()
                .expect("checked jack runtime")
                .graph_info()
            {
                Ok(graph) => {
                    self.notify_query_reply(QueryReply::JackGraph(graph)).await;
                }
                Err(e) => self.notify_clients(Err(e)).await,
            }
            self.notify_clients(Ok(a.clone())).await;
        }
        #[cfg(not(unix))]
        {
            let _ = &a;
            self.notify_clients(Err(
                "JACK backend is not available on this platform build".to_string()
            ))
            .await;
        }
        false
    }

    pub(crate) async fn handle_jack_remove_audio_output_port(
        &mut self,
        _removed_port: usize,
        a: Action,
    ) -> bool {
        #[cfg(unix)]
        {
            let removed_port = _removed_port;
            if self.jack_runtime.is_none() {
                self.notify_clients(Err(
                    "JACK runtime is not active; open the JACK backend first".to_string(),
                ))
                .await;
                return false;
            }
            let Some(removed_io) = self
                .jack_runtime
                .as_ref()
                .and_then(|jack| jack.output_audio_port(removed_port))
            else {
                self.notify_clients(Err(
                    "JACK audio output port index is out of range".to_string()
                ))
                .await;
                return true;
            };
            let reindex_notifications =
                self.reindex_notifications_for_removed_hw_output(removed_port);
            for disconnect in
                self.disconnect_actions_for_removed_hw_output(removed_port, &removed_io)
            {
                if let Err(e) = self.disconnect_audio_route_and_notify(disconnect).await {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            let result = self
                .jack_runtime
                .as_mut()
                .expect("checked jack runtime")
                .remove_audio_output_port(removed_port);
            if let Err(e) = result {
                self.notify_clients(Err(e)).await;
                return true;
            }
            let (input_channels, output_channels, rate) = {
                let jack = self.jack_runtime.as_ref().expect("checked jack runtime");
                (
                    jack.input_channels(),
                    jack.output_channels(),
                    jack.sample_rate,
                )
            };
            self.publish_hw_ports();
            for action in reindex_notifications {
                self.notify_clients(Ok(action)).await;
            }
            self.publish_hw_infos(input_channels, output_channels, rate)
                .await;
            match self
                .jack_runtime
                .as_ref()
                .expect("checked jack runtime")
                .graph_info()
            {
                Ok(graph) => {
                    self.notify_query_reply(QueryReply::JackGraph(graph)).await;
                }
                Err(e) => self.notify_clients(Err(e)).await,
            }
            self.notify_clients(Ok(a.clone())).await;
        }
        #[cfg(not(unix))]
        {
            let _ = &a;
            self.notify_clients(Err(
                "JACK backend is not available on this platform build".to_string()
            ))
            .await;
        }
        false
    }
}
