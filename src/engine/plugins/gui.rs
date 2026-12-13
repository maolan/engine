use super::*;

impl Engine {
    pub(crate) async fn handle_track_show_clap_gui(&mut self, a: Action) -> bool {
        let Action::TrackShowClapGui {
            ref track_name,
            instance_id,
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
        if let Err(e) = track.lock().show_clap_gui(instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_track_show_vst3_gui(&mut self, a: Action) -> bool {
        let Action::TrackShowVst3Gui {
            ref track_name,
            instance_id,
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
        if let Err(e) = track.lock().show_vst3_gui(instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        self.notify_clients(Ok(a.clone())).await;

        false
    }

    pub(crate) async fn handle_clip_show_clap_gui(&mut self, a: Action) -> bool {
        let Action::ClipShowClapGui {
            ref track_name,
            clip_idx,
            instance_id,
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
        if let Err(e) = track.lock().clip_show_clap_gui(clip_idx, instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }

        false
    }

    pub(crate) async fn handle_clip_show_vst3_gui(&mut self, a: Action) -> bool {
        let Action::ClipShowVst3Gui {
            ref track_name,
            clip_idx,
            instance_id,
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
        if let Err(e) = track.lock().clip_show_vst3_gui(clip_idx, instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        self.notify_clients(Ok(a.clone())).await;

        false
    }

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_track_show_au_gui(&mut self, a: Action) -> bool {
        let Action::TrackShowAuGui {
            ref track_name,
            instance_id,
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
        if let Err(e) = track.lock().show_au_gui(instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        self.notify_clients(Ok(a.clone())).await;

        false
    }

    #[cfg(target_os = "macos")]
    pub(crate) async fn handle_clip_show_au_gui(&mut self, a: Action) -> bool {
        let Action::ClipShowAuGui {
            ref track_name,
            clip_idx,
            instance_id,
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
        if let Err(e) = track.lock().clip_show_au_gui(clip_idx, instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        self.notify_clients(Ok(a.clone())).await;

        false
    }

    #[cfg(unix)]
    pub(crate) async fn handle_track_show_lv2_gui(&mut self, a: Action) -> bool {
        let Action::TrackShowLv2Gui {
            ref track_name,
            instance_id,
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
        if let Err(e) = track.lock().show_lv2_gui(instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        self.notify_clients(Ok(a.clone())).await;

        false
    }

    #[cfg(unix)]
    pub(crate) async fn handle_clip_show_lv2_gui(&mut self, a: Action) -> bool {
        let Action::ClipShowLv2Gui {
            ref track_name,
            clip_idx,
            instance_id,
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
        if let Err(e) = track.lock().clip_show_lv2_gui(clip_idx, instance_id) {
            self.notify_clients(Err(e)).await;
            return true;
        }
        self.notify_clients(Ok(a.clone())).await;

        false
    }
}
