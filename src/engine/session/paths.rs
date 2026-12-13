use super::*;

impl Engine {
    #[cfg(unix)]
    pub(crate) fn session_plugins_dir(&self) -> Option<PathBuf> {
        self.session.session_dir.as_ref().map(|d| d.join("plugins"))
    }

    pub(crate) fn session_audio_dir(&self) -> Option<PathBuf> {
        self.session.session_dir.as_ref().map(|d| d.join("audio"))
    }

    pub(crate) fn session_midi_dir(&self) -> Option<PathBuf> {
        self.session.session_dir.as_ref().map(|d| d.join("midi"))
    }

    pub(crate) fn session_peaks_dir(&self) -> Option<PathBuf> {
        self.session.session_dir.as_ref().map(|d| d.join("peaks"))
    }

    pub(crate) fn ensure_session_subdirs(&self) {
        if let Some(root) = &self.session.session_dir {
            for name in ["plugins", "audio", "midi", "peaks"] {
                if let Err(e) = std::fs::create_dir_all(root.join(name)) {
                    tracing::error!("Failed to create session {name} directory: {e}");
                }
            }
        }
    }

    pub(crate) fn session_end_sample(&self) -> usize {
        self.state
            .lock()
            .tracks
            .values()
            .map(|track| {
                let track = track.lock();
                let audio_end = track
                    .audio
                    .clips()
                    .iter()
                    .map(|clip| clip.end)
                    .max()
                    .unwrap_or(0);
                let midi_end = track
                    .midi
                    .clips()
                    .iter()
                    .map(|clip| clip.end)
                    .max()
                    .unwrap_or(0);
                audio_end.max(midi_end)
            })
            .max()
            .unwrap_or(0)
    }

    pub(super) fn record_session_completed_clip_pass(
        &mut self,
        track_name: String,
        scene_index: usize,
        clip_id: String,
        pass_index: usize,
        start_sample: usize,
        length_samples: usize,
    ) {
        let key = (
            track_name.clone(),
            scene_index,
            clip_id.clone(),
            pass_index,
            start_sample,
        );
        if self.session.session_reported_clip_passes.insert(key) {
            self.session.session_completed_clip_passes.push(
                crate::meter::SessionCompletedClipPass {
                    track_name,
                    scene_index,
                    clip_id,
                    pass_index,
                    start_sample,
                    length_samples,
                },
            );
        }
    }

    pub(super) fn record_completed_session_scene_span(
        &mut self,
        tracks: &HashMap<String, crate::state::TrackHandle>,
        scene_index: usize,
        previous_scene: Option<usize>,
        scene_start_sample: usize,
        elapsed_samples: usize,
    ) {
        for (track_name, track) in tracks {
            let track = track.lock();
            let slot = track.rt.session_slots.get(&scene_index);
            let prev_slot = previous_scene.and_then(|scene| track.rt.session_slots.get(&scene));
            let playing_clip_id = track
                .rt
                .playing_session_clips
                .last()
                .map(|clip| clip.clip_id.as_str());
            let clip_id = match (slot, prev_slot) {
                (Some(slot), _) if slot.play_enabled => Some(slot.clip_id.as_str()),
                (Some(slot), _) if slot.stop_enabled => None,
                (_, Some(prev_slot)) if prev_slot.play_enabled => Some(prev_slot.clip_id.as_str()),
                (_, Some(prev_slot)) if prev_slot.stop_enabled => None,
                _ => playing_clip_id,
            }
            .filter(|clip_id| !clip_id.is_empty());
            let Some(clip_id) = clip_id else { continue };
            let clip_length = track
                .session_clip_length(clip_id, crate::kind::Kind::Audio)
                .or_else(|| track.session_clip_length(clip_id, crate::kind::Kind::MIDI))
                .unwrap_or(0);
            if clip_length == 0 {
                continue;
            }
            let completed_passes = elapsed_samples / clip_length;
            for pass_index in 0..completed_passes {
                self.record_session_completed_clip_pass(
                    track_name.clone(),
                    scene_index,
                    clip_id.to_string(),
                    pass_index,
                    scene_start_sample.saturating_add(pass_index * clip_length),
                    clip_length,
                );
            }
        }
    }
}
