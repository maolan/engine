use super::*;

impl Engine {
    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_track_load_au_plugin(
        &mut self,
        track_name: &str,
        plugin_id: &str,
        instance_id: Option<usize>,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "AU plugin loading")
            .await
        {
            return true;
        }
        let resolved_plugin_spec = match self.resolve_plugin_identifier(PluginKind::Au, plugin_id) {
            Ok(spec) => spec,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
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
                "Track '{}' is currently processing audio; stop playback before loading AU plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.load_au_plugin(plugin_id, &resolved_plugin_spec, instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        if let Some(instance) = track.au_plugins.last()
            && let Some(stderr) = instance.processor.take_stderr()
        {
            let source = format!("au:{resolved_plugin_spec}");
            self.spawn_plugin_host_stderr_reader(stderr, source);
        }
        false
    }

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_track_unload_au_plugin(
        &mut self,
        track_name: &str,
        plugin_id: &str,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "AU plugin unloading")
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
                "Track '{}' is currently processing audio; stop playback before unloading AU plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.unload_au_plugin(plugin_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        false
    }

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_track_unload_au_plugin_instance(
        &mut self,
        track_name: &str,
        instance_id: usize,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "AU plugin unloading")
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
                "Track '{}' is currently processing audio; stop playback before unloading AU plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.unload_au_plugin_instance(instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        false
    }

    #[cfg(unix)]
    pub(crate) async fn handle_track_load_lv2_plugin(
        &mut self,
        track_name: &str,
        plugin_uri: &str,
        instance_id: Option<usize>,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "LV2 plugin loading")
            .await
        {
            return true;
        }
        let resolved_plugin_uri = match self.resolve_plugin_identifier(PluginKind::Lv2, plugin_uri)
        {
            Ok(uri) => uri,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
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
                "Track '{}' is currently processing audio; stop playback before loading LV2 plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.load_lv2_plugin(&resolved_plugin_uri, instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        if let Some(instance) = track.lv2_plugins.last()
            && let Some(stderr) = instance.processor.take_stderr()
        {
            let source = format!("lv2:{resolved_plugin_uri}");
            self.spawn_plugin_host_stderr_reader(stderr, source);
        }
        false
    }

    #[cfg(unix)]
    pub(crate) async fn handle_track_unload_lv2_plugin(
        &mut self,
        track_name: &str,
        plugin_uri: &str,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "LV2 plugin unloading")
            .await
        {
            return true;
        }
        let resolved_plugin_uri = match self.resolve_plugin_identifier(PluginKind::Lv2, plugin_uri)
        {
            Ok(uri) => uri,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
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
                "Track '{}' is currently processing audio; stop playback before unloading LV2 plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.unload_lv2_plugin(&resolved_plugin_uri) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        false
    }

    #[cfg(unix)]
    pub(crate) async fn handle_track_unload_lv2_plugin_instance(
        &mut self,
        track_name: &str,
        instance_id: usize,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "LV2 plugin unloading")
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
                "Track '{}' is currently processing audio; stop playback before unloading LV2 plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.unload_lv2_plugin_instance(instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        false
    }
}
