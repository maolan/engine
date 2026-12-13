use super::*;

impl Engine {
    pub(crate) async fn handle_track_set_plugin_resource_dir(&mut self, a: Action) -> bool {
        let Action::TrackSetPluginResourceDir {
            ref track_name,
            instance_id,
            ref format,
            ref directory,
            shared,
        } = a
        else {
            return false;
        };

        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let dir = std::path::Path::new(directory);
        let result = if format.eq_ignore_ascii_case("CLAP") {
            track
                .lock()
                .set_clap_plugin_resource_dir(instance_id, dir, shared)
        } else if format.eq_ignore_ascii_case("LV2") {
            #[cfg(unix)]
            {
                track
                    .lock()
                    .set_lv2_plugin_resource_dir(instance_id, dir, shared)
            }
            #[cfg(not(unix))]
            Err("LV2 is not supported on this platform".to_string())
        } else {
            Err(format!(
                "Unsupported plugin format for resource dir: {format}"
            ))
        };
        if let Err(e) = result {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_clip_set_plugin_resource_dir(&mut self, a: Action) -> bool {
        let Action::ClipSetPluginResourceDir {
            ref track_name,
            clip_idx,
            instance_id,
            ref format,
            ref directory,
            shared,
        } = a
        else {
            return false;
        };

        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        let dir = std::path::Path::new(directory);
        let mut track = track.lock();
        let result = if format.eq_ignore_ascii_case("CLAP") {
            track.clip_set_clap_plugin_resource_dir(clip_idx, instance_id, dir, shared)
        } else if format.eq_ignore_ascii_case("LV2") {
            #[cfg(unix)]
            {
                track.clip_set_lv2_plugin_resource_dir(clip_idx, instance_id, dir, shared)
            }
            #[cfg(not(unix))]
            Err("LV2 is not supported on this platform".to_string())
        } else {
            Err(format!(
                "Unsupported plugin format for resource dir: {format}"
            ))
        };
        if let Err(e) = result {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_clip_clap_collect_resources(&mut self, a: Action) -> bool {
        let Action::ClipClapCollectResources {
            ref track_name,
            clip_idx,
            instance_id,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                let mut track = track.lock();
                let files = track
                    .clip_clap_collect_resources(clip_idx, instance_id)
                    .unwrap_or_else(|e| {
                        tracing::warn!(
                            track_name = %track_name,
                            clip_idx,
                            instance_id,
                            error = %e,
                            "Failed to collect clip CLAP resources"
                        );
                        Vec::new()
                    });
                self.notify_event(Event::ClipClapResourceFiles {
                    track_name: track_name.clone(),
                    clip_idx,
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
}
