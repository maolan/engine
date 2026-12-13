use super::*;

impl Engine {
    #[cfg(unix)]
    pub(crate) async fn handle_track_set_lv2_plugin_state(&mut self, a: Action) -> bool {
        let Action::TrackSetLv2PluginState {
            ref track_name,
            instance_id,
            ref state,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track.lock().lv2_restore_state(instance_id, state) {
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

    #[cfg(unix)]
    pub(crate) async fn handle_track_set_lv2_control_value(&mut self, a: Action) -> bool {
        let Action::TrackSetLv2ControlValue {
            ref track_name,
            instance_id,
            index,
            value,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track.lock().set_lv2_control_value(
                    instance_id,
                    index as usize,
                    f64::from(value),
                ) {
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

    #[cfg(unix)]
    pub(crate) async fn handle_clip_set_lv2_control_value(&mut self, a: Action) -> bool {
        let Action::ClipSetLv2ControlValue {
            ref track_name,
            clip_idx,
            instance_id,
            index,
            value,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track.lock().clip_set_lv2_control_value(
                    clip_idx,
                    instance_id,
                    index as usize,
                    f64::from(value),
                ) {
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

    pub(crate) async fn handle_track_vst3_restore_state(&mut self, a: Action) -> bool {
        let Action::TrackVst3RestoreState {
            ref track_name,
            instance_id,
            ref state,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track.lock().vst3_restore_state(instance_id, state) {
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

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_track_au_restore_state(&mut self, a: Action) -> bool {
        let Action::TrackAuRestoreState {
            ref track_name,
            instance_id,
            ref state,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track.lock().au_restore_state(instance_id, state) {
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

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_clip_au_restore_state(&mut self, a: Action) -> bool {
        let Action::ClipAuRestoreState {
            ref track_name,
            clip_idx,
            instance_id,
            ref state,
        } = a
        else {
            return false;
        };
        match self.track_handle_or_err(track_name) {
            Ok(track) => {
                if let Err(e) = track
                    .lock()
                    .clip_au_restore_state(clip_idx, instance_id, state)
                {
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
}
