use super::*;

impl Engine {
    pub(crate) async fn handle_track_set_vst3_parameter(&mut self, a: Action) -> bool {
        let Action::TrackSetVst3Parameter {
            ref track_name,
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
                if let Err(e) = track
                    .lock()
                    .set_vst3_parameter(instance_id, param_id, value)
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
    pub(crate) async fn handle_track_set_au_parameter(&mut self, a: Action) -> bool {
        let Action::TrackSetAuParameter {
            ref track_name,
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
                if let Err(e) = track
                    .lock()
                    .set_au_parameter(instance_id, param_index, value)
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

    pub(crate) async fn handle_track_set_plugin_bypassed(&mut self, a: Action) -> bool {
        let Action::TrackSetPluginBypassed {
            ref track_name,
            instance_id,
            ref format,
            bypassed,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                let result = match format.as_str() {
                    "CLAP" => track.lock().set_clap_plugin_bypassed(instance_id, bypassed),
                    "VST3" => track.lock().set_vst3_plugin_bypassed(instance_id, bypassed),
                    #[cfg(target_os = "macos")]
                    "AU" => track.lock().set_au_plugin_bypassed(instance_id, bypassed),
                    #[cfg(unix)]
                    "LV2" => track.lock().set_lv2_plugin_bypassed(instance_id, bypassed),
                    _ => Err(format!("Unknown plugin format for bypass: {format}")),
                };
                if let Err(e) = result {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                self.notify_clients(Ok(a.clone())).await;
            }
            Err(e) => {
                self.notify_clients(Err(e)).await;
            }
        };
        false
    }

    pub(crate) async fn handle_track_connect_vst3_audio(&mut self, a: Action) -> bool {
        let Action::TrackConnectVst3Audio {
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
            .reject_if_track_frozen(track_name, "VST3 routing changes")
            .await
        {
            return true;
        }
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track
                    .lock()
                    .connect_vst3_audio(from_node, from_port, to_node, to_port)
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

    pub(crate) async fn handle_track_disconnect_vst3_audio(&mut self, a: Action) -> bool {
        let Action::TrackDisconnectVst3Audio {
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
            .reject_if_track_frozen(track_name, "VST3 routing changes")
            .await
        {
            return true;
        }
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track
                    .lock()
                    .disconnect_vst3_audio(from_node, from_port, to_node, to_port)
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
}
