use super::*;

impl Engine {
    pub(crate) async fn handle_add_clip(&mut self, action: Action) -> bool {
        let Action::AddClip {
            ref clip_id,
            ref name,
            ref track_name,
            start,
            length,
            offset,
            input_channel,
            muted,
            reversed,
            groove,
            gain_db,
            ref peaks_file,
            kind,
            fade_enabled,
            fade_in_samples,
            fade_out_samples,
            ref source_name,
            source_offset,
            source_length,
            ref preview_name,
            ref pitch_correction_points,
            pitch_correction_frame_likeness,
            pitch_correction_inertia_ms,
            pitch_correction_formant_compensation,
            #[cfg(feature = "plugins")]
            ref plugin_graph_json,
            ..
        } = action
        else {
            return false;
        };

        self.add_clip_to_track(ClipAddRequest {
            clip_id,
            name,
            track_name,
            start,
            length,
            offset,
            input_channel,
            muted,
            reversed,
            groove: groove.clone(),
            gain_db,
            peaks_file: peaks_file.clone(),
            kind,
            fade_enabled,
            fade_in_samples,
            fade_out_samples,
            source_name: source_name.clone(),
            source_offset,
            source_length,
            preview_name: preview_name.clone(),
            pitch_correction_points: pitch_correction_points.clone(),
            pitch_correction_frame_likeness,
            pitch_correction_inertia_ms,
            pitch_correction_formant_compensation,
            #[cfg(feature = "plugins")]
            plugin_graph_json: plugin_graph_json.clone(),
        });
        if let Some(track) = self.state.lock().tracks.get(track_name).cloned() {
            // Track::lock() is not a mutex. Finish cache mutations at this
            // cycle boundary before another request or audio cycle can use the track.
            track.lock().preload_clips();
            tracing::debug!("Preloaded clips for track '{}' after AddClip", track_name);
        }

        false
    }
}
