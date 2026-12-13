use super::*;

impl Engine {
    pub(crate) async fn handle_track_get_plugin_graph(&mut self, action: Action) -> bool {
        let Action::TrackGetPluginGraph {
            ref track_name,
            include_state,
        } = action
        else {
            return false;
        };

        let start = std::time::Instant::now();
        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let (plugins, connections, connectable_connections) = {
            let track = track.lock();
            track.refresh_clap_audio_ports_from_hosts();
            let plugins_start = std::time::Instant::now();
            let plugins = track.plugin_graph_plugins(include_state);
            let plugins_ms = plugins_start.elapsed().as_millis();
            let conns_start = std::time::Instant::now();
            let connections = track.plugin_graph_connections();
            let conns_ms = conns_start.elapsed().as_millis();
            let cc_start = std::time::Instant::now();
            let connectable_connections = track.connectable_connections();
            let cc_ms = cc_start.elapsed().as_millis();
            tracing::debug!(
                %track_name,
                include_state,
                plugins_ms,
                conns_ms,
                cc_ms,
                "TrackGetPluginGraph collected graph data"
            );
            (plugins, connections, connectable_connections)
        };
        let total_ms = start.elapsed().as_millis();
        tracing::debug!(
            %track_name,
            total_ms,
            plugins = plugins.len(),
            connections = connections.len(),
            connectable = connectable_connections.len(),
            "TrackGetPluginGraph responding"
        );
        self.notify_query_reply(QueryReply::TrackPluginGraph {
            track_name: track_name.clone(),
            plugins,
            connections,
            connectable_connections,
        })
        .await;
        true
    }

    pub(crate) async fn handle_track_connect_plugin_audio(&mut self, a: Action) -> bool {
        let Action::TrackConnectPluginAudio {
            ref track_name,
            ref from_node,
            from_port,
            ref to_node,
            to_port,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "plugin routing changes")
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
        if let Err(e) = track.lock().connect_plugin_audio(
            from_node.clone(),
            from_port,
            to_node.clone(),
            to_port,
        ) {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_track_connect_plugin_midi(&mut self, a: Action) -> bool {
        let Action::TrackConnectPluginMidi {
            ref track_name,
            ref from_node,
            from_port,
            ref to_node,
            to_port,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "plugin routing changes")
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
                .connect_plugin_midi(from_node.clone(), from_port, to_node.clone(), to_port)
        {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_track_disconnect_plugin_audio(&mut self, a: Action) -> bool {
        let Action::TrackDisconnectPluginAudio {
            ref track_name,
            ref from_node,
            from_port,
            ref to_node,
            to_port,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "plugin routing changes")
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
        if let Err(e) = track.lock().disconnect_plugin_audio(
            from_node.clone(),
            from_port,
            to_node.clone(),
            to_port,
        ) {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_track_disconnect_plugin_midi(&mut self, a: Action) -> bool {
        let Action::TrackDisconnectPluginMidi {
            ref track_name,
            ref from_node,
            from_port,
            ref to_node,
            to_port,
        } = a
        else {
            return false;
        };

        if self
            .reject_if_track_frozen(track_name, "plugin routing changes")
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
        if let Err(e) = track.lock().disconnect_plugin_midi(
            from_node.clone(),
            from_port,
            to_node.clone(),
            to_port,
        ) {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }
}
