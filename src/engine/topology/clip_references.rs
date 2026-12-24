use super::*;

impl Engine {
    pub(crate) fn rename_clip_references(
        &self,
        track_name: &str,
        kind: Kind,
        clip_index: usize,
        new_name: &str,
    ) {
        let Some(track) = self.state.lock().tracks.get(track_name).cloned() else {
            return;
        };
        let track = track.lock();
        let old_name = match kind {
            Kind::Audio => {
                if clip_index >= track.audio.clips().len() {
                    return;
                }
                track.audio.clips().get(clip_index).unwrap().name.clone()
            }
            Kind::MIDI => {
                if clip_index >= track.midi.clips().len() {
                    return;
                }
                track.midi.clips().get(clip_index).unwrap().name.clone()
            }
        };

        let new_file_name = match kind {
            Kind::Audio => format!("audio/{}.wav", new_name),
            Kind::MIDI => {
                let ext = std::path::Path::new(&old_name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .filter(|e| e == "mid" || e == "midi")
                    .unwrap_or_else(|| "mid".to_string());
                format!("midi/{}.{}", new_name, ext)
            }
        };
        let _ = track;

        for other_track in self.state.lock().tracks.values() {
            let other_track = other_track.lock();
            match kind {
                Kind::Audio => {
                    let clips = other_track.audio.clips();
                    for idx in 0..clips.len() {
                        other_track.audio.update_clip(idx, |clip| {
                            if clip.name == old_name {
                                clip.name = new_file_name.clone();
                            }
                            if clip.pitch_correction_source_name.as_deref()
                                == Some(old_name.as_str())
                            {
                                clip.pitch_correction_source_name = Some(new_file_name.clone());
                            }
                        });
                    }
                }
                Kind::MIDI => {
                    let clips = other_track.midi.clips();
                    for idx in 0..clips.len() {
                        other_track.midi.update_clip(idx, |clip| {
                            if clip.name == old_name {
                                clip.name = new_file_name.clone();
                            }
                        });
                    }
                }
            }
        }
    }

    pub(crate) fn set_clip_identity(
        &self,
        track_name: &str,
        kind: Kind,
        clip_index: usize,
        new_id: &str,
        new_name: &str,
    ) {
        let Some(track) = self.state.lock().tracks.get(track_name).cloned() else {
            return;
        };
        let track = track.lock();
        match kind {
            Kind::Audio => {
                track.audio.update_clip(clip_index, |clip| {
                    clip.id = new_id.to_string();
                    clip.name = new_name.to_string();
                });
                #[cfg(unix)]
                {
                    let mut track = track;
                    track.rt.clip_pitch_shifters.clear();
                }
            }
            Kind::MIDI => {
                track.midi.update_clip(clip_index, |clip| {
                    clip.id = new_id.to_string();
                    clip.name = new_name.to_string();
                });
            }
        }
    }

    pub(crate) fn set_clip_fade(
        &self,
        track_name: &str,
        clip_index: usize,
        kind: Kind,
        fade_enabled: bool,
        fade_in_samples: usize,
        fade_out_samples: usize,
    ) {
        let Some(track) = self.state.lock().tracks.get(track_name).cloned() else {
            return;
        };
        let track = track.lock();
        match kind {
            Kind::Audio => {
                track.audio.update_clip(clip_index, |clip| {
                    clip.fade_enabled = fade_enabled;
                    clip.fade_in_samples = clamp_fade_samples(fade_enabled, fade_in_samples);
                    clip.fade_out_samples = clamp_fade_samples(fade_enabled, fade_out_samples);
                });
            }
            Kind::MIDI => {}
        }
    }

    pub(crate) fn set_clip_groove(
        &self,
        track_name: &str,
        clip_index: usize,
        kind: Kind,
        groove: Option<crate::groove::GrooveSettings>,
    ) {
        let Some(track) = self.state.lock().tracks.get(track_name).cloned() else {
            return;
        };
        let mut track = track.lock();
        match kind {
            Kind::Audio => {
                track.audio.update_clip(clip_index, |clip| {
                    clip.groove = groove;
                });
                track.rt.clip_groove_shifters.clear();
            }
            Kind::MIDI => {
                track.midi.update_clip(clip_index, |clip| {
                    clip.groove = groove;
                });
            }
        }
    }

    pub(crate) fn set_clip_bounds(
        &self,
        track_name: &str,
        clip_index: usize,
        kind: Kind,
        start: usize,
        length: usize,
        offset: usize,
    ) {
        let Some(track) = self.state.lock().tracks.get(track_name).cloned() else {
            return;
        };
        let track = track.lock();
        match kind {
            Kind::Audio => {
                track.audio.update_clip(clip_index, |clip| {
                    clip.start = start;
                    clip.end = start.saturating_add(length.max(1));
                    clip.offset = offset;
                    clip.pitch_correction_preview_name = None;
                    clip.pitch_correction_source_name = None;
                    clip.pitch_correction_source_offset = None;
                    clip.pitch_correction_source_length = None;
                    clip.pitch_correction_points.clear();
                    clip.pitch_correction_frame_likeness = None;
                    clip.pitch_correction_inertia_ms = None;
                    clip.pitch_correction_formant_compensation = None;
                });
                #[cfg(unix)]
                {
                    let mut track = track;
                    track.rt.clip_pitch_shifters.clear();
                }
            }
            Kind::MIDI => {
                track.midi.update_clip(clip_index, |clip| {
                    clip.start = start;
                    clip.end = start.saturating_add(length.max(1));
                    clip.offset = offset;
                });
            }
        }
    }

    pub(crate) fn set_clip_source_name(
        &self,
        track_name: &str,
        clip_index: usize,
        kind: Kind,
        name: String,
    ) {
        let Some(track) = self.state.lock().tracks.get(track_name).cloned() else {
            return;
        };
        let track = track.lock();
        match kind {
            Kind::Audio => {
                track.audio.update_clip(clip_index, |clip| {
                    clip.name = name;
                });
                #[cfg(unix)]
                {
                    let mut track = track;
                    track.rt.clip_pitch_shifters.clear();
                }
            }
            Kind::MIDI => {
                track.midi.update_clip(clip_index, |clip| {
                    clip.name = name;
                });
            }
        }
    }

    pub(crate) fn set_clip_muted(
        &self,
        track_name: &str,
        clip_index: usize,
        kind: Kind,
        muted: bool,
    ) {
        let Some(track) = self.state.lock().tracks.get(track_name).cloned() else {
            return;
        };
        let track = track.lock();
        match kind {
            Kind::Audio => {
                track.audio.update_clip(clip_index, |clip| {
                    clip.muted = muted;
                });
            }
            Kind::MIDI => {
                track.midi.update_clip(clip_index, |clip| {
                    clip.muted = muted;
                });
            }
        }
    }

    pub(crate) fn set_clip_gain_db(
        &self,
        track_name: &str,
        clip_index: usize,
        kind: Kind,
        gain_db: f32,
    ) {
        let Some(track) = self.state.lock().tracks.get(track_name).cloned() else {
            return;
        };
        let track = track.lock();
        if kind == Kind::Audio {
            track.audio.update_clip(clip_index, |clip| {
                clip.gain_db = gain_db.clamp(-48.0, 24.0);
            });
        }
    }

    pub(crate) fn set_clip_reversed(
        &self,
        track_name: &str,
        clip_index: usize,
        kind: Kind,
        reversed: bool,
    ) {
        let Some(track) = self.state.lock().tracks.get(track_name).cloned() else {
            return;
        };
        let track = track.lock();
        match kind {
            Kind::Audio => {
                track.audio.update_clip(clip_index, |clip| {
                    clip.reversed = reversed;
                    clip.pitch_correction_preview_name = None;
                    clip.pitch_correction_source_name = None;
                    clip.pitch_correction_source_offset = None;
                    clip.pitch_correction_source_length = None;
                    clip.pitch_correction_points.clear();
                    clip.pitch_correction_frame_likeness = None;
                    clip.pitch_correction_inertia_ms = None;
                    clip.pitch_correction_formant_compensation = None;
                });
                #[cfg(unix)]
                {
                    let mut track = track;
                    track.rt.clip_pitch_shifters.clear();
                }
            }
            Kind::MIDI => {
                track.midi.update_clip(clip_index, |clip| {
                    clip.reversed = reversed;
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_clip_pitch_correction(
        &self,
        track_name: &str,
        clip_index: usize,
        layer_id: Option<String>,
        preview_name: Option<String>,
        source_name: Option<String>,
        source_offset: Option<usize>,
        source_length: Option<usize>,
        pitch_correction_points: Vec<crate::message::PitchCorrectionPointData>,
        pitch_correction_frame_likeness: Option<f32>,
        pitch_correction_inertia_ms: Option<u16>,
        pitch_correction_formant_compensation: Option<bool>,
    ) {
        if let Some(track) = self.state.lock().tracks.get(track_name) {
            let track = track.lock();
            track.audio.update_clip(clip_index, |clip| {
                if let Some(layer_id) = layer_id {
                    if let Some(layer) = clip.layers.iter_mut().find(|layer| layer.id == layer_id) {
                        layer.clip.pitch_correction_preview_name = preview_name;
                        layer.clip.pitch_correction_source_name = source_name;
                        layer.clip.pitch_correction_source_offset = source_offset;
                        layer.clip.pitch_correction_source_length = source_length;
                        layer.clip.pitch_correction_points = pitch_correction_points;
                        layer.clip.pitch_correction_frame_likeness =
                            pitch_correction_frame_likeness;
                        layer.clip.pitch_correction_inertia_ms = pitch_correction_inertia_ms;
                        layer.clip.pitch_correction_formant_compensation =
                            pitch_correction_formant_compensation;
                    }
                } else {
                    clip.pitch_correction_preview_name = preview_name;
                    clip.pitch_correction_source_name = source_name;
                    clip.pitch_correction_source_offset = source_offset;
                    clip.pitch_correction_source_length = source_length;
                    clip.pitch_correction_points = pitch_correction_points;
                    clip.pitch_correction_frame_likeness = pitch_correction_frame_likeness;
                    clip.pitch_correction_inertia_ms = pitch_correction_inertia_ms;
                    clip.pitch_correction_formant_compensation =
                        pitch_correction_formant_compensation;
                }
            });
            #[cfg(unix)]
            {
                let mut track = track;
                track.rt.clip_pitch_shifters.clear();
            }
        }
    }
}
