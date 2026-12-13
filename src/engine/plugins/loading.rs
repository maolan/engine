use super::*;

impl Engine {
    pub(crate) fn resolve_plugin_identifier(
        &self,
        kind: PluginKind,
        identifier: &str,
    ) -> Result<String, String> {
        if identifier.is_empty() {
            return Err("plugin identifier is empty".to_string());
        }
        if identifier.contains('/')
            || identifier.contains('\\')
            || identifier.contains("::")
            || identifier.contains('#')
            || identifier.contains("://")
            || identifier.starts_with("file:")
            || Path::new(identifier).exists()
        {
            return Ok(identifier.to_string());
        }

        match kind {
            PluginKind::Clap => {
                let plugins =
                    crate::plugins::scan_plugins::<crate::plugins::types::ClapPluginInfo>("clap")
                        .map_err(|e| format!("failed to scan CLAP plugins: {e}"))?;
                plugins
                    .into_iter()
                    .find(|p| !p.id.is_empty() && p.id == identifier)
                    .map(|p| p.path)
                    .ok_or_else(|| format!("CLAP plugin ID not found: {identifier}"))
            }
            PluginKind::Vst3 => {
                let plugins =
                    crate::plugins::scan_plugins::<crate::plugins::types::Vst3PluginInfo>("vst3")
                        .map_err(|e| format!("failed to scan VST3 plugins: {e}"))?;
                plugins
                    .into_iter()
                    .find(|p| !p.id.is_empty() && p.id == identifier)
                    .map(|p| p.path)
                    .ok_or_else(|| format!("VST3 plugin ID not found: {identifier}"))
            }
            #[cfg(unix)]
            PluginKind::Lv2 => {
                let plugins =
                    crate::plugins::scan_plugins::<crate::plugins::types::Lv2PluginInfo>("lv2")
                        .map_err(|e| format!("failed to scan LV2 plugins: {e}"))?;
                plugins
                    .into_iter()
                    .find(|p| p.uri == identifier)
                    .map(|p| p.uri)
                    .ok_or_else(|| format!("LV2 plugin URI not found: {identifier}"))
            }
            #[cfg(target_os = "macos")]
            PluginKind::Au => {
                let plugins =
                    crate::plugins::scan_plugins::<crate::plugins::types::AuPluginInfo>("au")
                        .map_err(|e| format!("failed to scan AU plugins: {e}"))?;
                plugins
                    .into_iter()
                    .find(|p| p.id == identifier)
                    .map(|p| p.id)
                    .ok_or_else(|| format!("AU plugin ID not found: {identifier}"))
            }
        }
    }

    pub(crate) async fn handle_track_load_clap_plugin(
        &mut self,
        track_name: &str,
        plugin_id: &str,
        instance_id: Option<usize>,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "CLAP plugin loading")
            .await
        {
            return true;
        }
        let resolved_plugin_path = match self.resolve_plugin_identifier(PluginKind::Clap, plugin_id)
        {
            Ok(path) => path,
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
                "Track '{}' is currently processing audio; stop playback before loading CLAP plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.load_clap_plugin(&resolved_plugin_path, instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        self.notify_event(Event::Log {
            source: "engine".to_string(),
            message: format!("CLAP plugin loaded on track '{track_name}': {resolved_plugin_path}"),
        })
        .await;
        if let Some(instance) = track.clap_plugins.last()
            && let Some(stderr) = instance.processor.take_stderr()
        {
            let source = format!("clap:{resolved_plugin_path}");
            self.spawn_plugin_host_stderr_reader(stderr, source);
            self.notify_event(Event::Log {
                source: "engine".to_string(),
                message: format!("Attached stderr reader for CLAP plugin on track '{track_name}'"),
            })
            .await;
        }
        false
    }

    pub(crate) async fn handle_track_unload_clap_plugin(
        &mut self,
        track_name: &str,
        plugin_id: &str,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "CLAP plugin unloading")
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
                "Track '{}' is currently processing audio; stop playback before unloading CLAP plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.unload_clap_plugin(plugin_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        false
    }

    pub(crate) async fn handle_track_unload_clap_plugin_instance(
        &mut self,
        track_name: &str,
        instance_id: usize,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "CLAP plugin unloading")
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
                "Track '{}' is currently processing audio; stop playback before unloading CLAP plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.unload_clap_plugin_instance(instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        false
    }

    pub(crate) async fn handle_track_load_vst3_plugin(
        &mut self,
        track_name: &str,
        plugin_id: &str,
        instance_id: Option<usize>,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "VST3 plugin loading")
            .await
        {
            return true;
        }
        let resolved_plugin_path = match self.resolve_plugin_identifier(PluginKind::Vst3, plugin_id)
        {
            Ok(path) => path,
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
                "Track '{}' is currently processing audio; stop playback before loading VST3 plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.load_vst3_plugin(plugin_id, &resolved_plugin_path, instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        if let Some(instance) = track.vst3_plugins.last()
            && let Some(stderr) = instance.processor.take_stderr()
        {
            let source = format!("vst3:{resolved_plugin_path}");
            self.spawn_plugin_host_stderr_reader(stderr, source);
        }
        false
    }

    pub(crate) async fn handle_track_unload_vst3_plugin(
        &mut self,
        track_name: &str,
        plugin_id: &str,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "VST3 plugin unloading")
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
                "Track '{}' is currently processing audio; stop playback before unloading VST3 plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.unload_vst3_plugin(plugin_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        false
    }

    pub(crate) async fn handle_track_unload_vst3_plugin_instance(
        &mut self,
        track_name: &str,
        instance_id: usize,
    ) -> bool {
        if self
            .reject_if_track_frozen(track_name, "VST3 plugin unloading")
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
                "Track '{}' is currently processing audio; stop playback before unloading VST3 plugins",
                track_name
            )))
            .await;
            return true;
        }
        if let Err(e) = track.unload_vst3_plugin_instance(instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        false
    }
}
