use super::*;

impl Engine {
    pub(crate) fn add_clip_to_track(&self, request: ClipAddRequest<'_>) {
        if let Some(track) = self.state.lock().tracks.get(request.track_name) {
            let mut track = track.lock();
            if track.is_master() || track.is_folder {
                return;
            }
            match request.kind {
                Kind::Audio => {
                    let mut clip = AudioClip::new(
                        request.name.to_string(),
                        request.start,
                        request.start.saturating_add(request.length.max(1)),
                    );
                    clip.id = request.clip_id.to_string();
                    clip.content_kind = track.content_kind;
                    clip.offset = request.offset;
                    let max_lane = track.audio.ins.len().saturating_sub(1);
                    clip.input_channel = request.input_channel.min(max_lane);
                    clip.muted = request.muted;
                    clip.reversed = request.reversed;
                    clip.groove = request.groove;
                    clip.gain_db = request.gain_db;
                    clip.peaks_file = request.peaks_file;
                    clip.fade_enabled = request.fade_enabled;
                    clip.fade_in_samples =
                        clamp_fade_samples(request.fade_enabled, request.fade_in_samples);
                    clip.fade_out_samples =
                        clamp_fade_samples(request.fade_enabled, request.fade_out_samples);
                    clip.pitch_correction_preview_name = request.preview_name;
                    clip.pitch_correction_source_name = request.source_name;
                    clip.pitch_correction_source_offset = request.source_offset;
                    clip.pitch_correction_source_length = request.source_length;
                    clip.pitch_correction_points = request.pitch_correction_points;
                    clip.pitch_correction_frame_likeness = request.pitch_correction_frame_likeness;
                    clip.pitch_correction_inertia_ms = request.pitch_correction_inertia_ms;
                    clip.pitch_correction_formant_compensation =
                        request.pitch_correction_formant_compensation;
                    #[cfg(feature = "plugins")]
                    {
                        clip.plugin_graph_json = request.plugin_graph_json;
                    }
                    track.audio.push_clip(clip);
                    #[cfg(unix)]
                    track.rt.clip_pitch_shifters.clear();
                }
                Kind::MIDI => {
                    let mut clip = MIDIClip::new(
                        request.name.to_string(),
                        request.start,
                        request.start.saturating_add(request.length.max(1)),
                    );
                    clip.id = request.clip_id.to_string();
                    clip.offset = request.offset;
                    let max_lane = track.midi.ins.len().saturating_sub(1);
                    clip.input_channel = request.input_channel.min(max_lane);
                    clip.muted = request.muted;
                    clip.reversed = request.reversed;
                    clip.groove = request.groove;
                    track.midi.push_clip(clip);
                }
            }
            track
                .rt
                .session_clip_pool_audio
                .retain(|clip| clip.id != request.clip_id);
            track
                .rt
                .session_clip_pool_midi
                .retain(|clip| clip.id != request.clip_id);
            self.take_clip_from_unused(request.clip_id);
        }
    }

    pub(crate) fn audio_clip_from_data(data: &crate::message::AudioClipData) -> AudioClip {
        let mut clip = AudioClip::new(
            data.name.clone(),
            data.start,
            data.start.saturating_add(data.length.max(1)),
        );
        clip.id = data.id.clone();
        clip.offset = data.offset;
        clip.input_channel = data.input_channel;
        clip.muted = data.muted;
        clip.reversed = data.reversed;
        clip.groove = data.groove.clone();
        clip.gain_db = data.gain_db;
        clip.peaks_file = data.peaks_file.clone();
        clip.fade_enabled = data.fade_enabled;
        clip.fade_in_samples = clamp_fade_samples(data.fade_enabled, data.fade_in_samples);
        clip.fade_out_samples = clamp_fade_samples(data.fade_enabled, data.fade_out_samples);
        clip.pitch_correction_preview_name = data.preview_name.clone();
        clip.pitch_correction_source_name = data.source_name.clone();
        clip.pitch_correction_source_offset = data.source_offset;
        clip.pitch_correction_source_length = data.source_length;
        clip.pitch_correction_points = data.pitch_correction_points.clone();
        clip.pitch_correction_frame_likeness = data.pitch_correction_frame_likeness;
        clip.pitch_correction_inertia_ms = data.pitch_correction_inertia_ms;
        clip.pitch_correction_formant_compensation = data.pitch_correction_formant_compensation;
        #[cfg(feature = "plugins")]
        {
            clip.plugin_graph_json = data.plugin_graph_json.clone();
        }
        clip.grouped_clips = data
            .grouped_clips
            .iter()
            .map(Self::audio_clip_from_data)
            .collect();
        for child in &mut clip.grouped_clips {
            child.gain_db = 0.0;
            child.fade_enabled = false;
            child.fade_in_samples = 0;
            child.fade_out_samples = 0;
        }
        clip.layers = data
            .layers
            .iter()
            .map(|layer| crate::audio::clip::AudioClipLayer {
                id: layer.id.clone(),
                name: layer.name.clone(),
                role: layer.role.clone(),
                color: layer.color,
                kind: layer.kind.clone(),
                muted: layer.muted,
                solo: layer.solo,
                donor_point_indices: layer.donor_point_indices.clone(),
                clip: Self::audio_clip_from_data(&layer.clip),
            })
            .collect();
        for layer in &mut clip.layers {
            layer.clip.gain_db = 0.0;
            layer.clip.fade_enabled = false;
            layer.clip.fade_in_samples = 0;
            layer.clip.fade_out_samples = 0;
        }
        clip.content_kind = data.content_kind;
        clip.layer_manifest = data.layer_manifest.clone();
        clip
    }

    pub(crate) fn midi_clip_from_data(data: &crate::message::MidiClipData) -> MIDIClip {
        let mut clip = MIDIClip::new(
            data.name.clone(),
            data.start,
            data.start.saturating_add(data.length.max(1)),
        );
        clip.id = data.id.clone();
        clip.offset = data.offset;
        clip.input_channel = data.input_channel;
        clip.muted = data.muted;
        clip.reversed = data.reversed;
        clip.groove = data.groove.clone();
        clip.grouped_clips = data
            .grouped_clips
            .iter()
            .map(Self::midi_clip_from_data)
            .collect();
        clip
    }

    pub(crate) fn add_grouped_clip_to_track(
        &self,
        track_name: &str,
        kind: Kind,
        audio_clip: Option<Box<crate::message::AudioClipData>>,
        midi_clip: Option<crate::message::MidiClipData>,
    ) {
        if let Some(track) = self.state.lock().tracks.get(track_name) {
            let mut track = track.lock();
            if track.is_master() {
                return;
            }
            match kind {
                Kind::Audio => {
                    if let Some(mut clip) = audio_clip.map(|clip| Self::audio_clip_from_data(&clip))
                    {
                        let max_lane = track.audio.ins.len().saturating_sub(1);
                        clip.input_channel = clip.input_channel.min(max_lane);
                        let clip_id = clip.id.clone();
                        track.audio.push_clip(clip);
                        #[cfg(unix)]
                        track.rt.clip_pitch_shifters.clear();
                        track
                            .rt
                            .session_clip_pool_audio
                            .retain(|clip| clip.id != clip_id);
                        self.take_clip_from_unused(&clip_id);
                    }
                }
                Kind::MIDI => {
                    if let Some(mut clip) = midi_clip.map(|clip| Self::midi_clip_from_data(&clip)) {
                        let max_lane = track.midi.ins.len().saturating_sub(1);
                        clip.input_channel = clip.input_channel.min(max_lane);
                        let clip_id = clip.id.clone();
                        track.midi.push_clip(clip);
                        track
                            .rt
                            .session_clip_pool_midi
                            .retain(|clip| clip.id != clip_id);
                        self.take_clip_from_unused(&clip_id);
                    }
                }
            }
        }
    }

    pub(crate) fn remove_clips_from_track(
        &self,
        track_name: &str,
        kind: Kind,
        clip_indices: &[usize],
    ) {
        if let Some(track) = self.state.lock().tracks.get(track_name) {
            let track = track.lock();
            let mut indices = clip_indices.to_vec();
            indices.sort_unstable();
            indices.dedup();
            match kind {
                Kind::Audio => {
                    for idx in indices.into_iter().rev() {
                        if idx < track.audio.clips().len() {
                            track.audio.remove_clip(idx);
                        }
                    }
                    #[cfg(unix)]
                    {
                        let mut track = track;
                        track.rt.clip_pitch_shifters.clear();
                    }
                }
                Kind::MIDI => {
                    for idx in indices.into_iter().rev() {
                        if idx < track.midi.clips().len() {
                            track.midi.remove_clip(idx);
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn move_clips_to_unused(
        &self,
        track_name: &str,
        kind: Kind,
        clip_indices: &[usize],
    ) {
        if let Some(track) = self.state.lock().tracks.get(track_name) {
            let mut track = track.lock();
            let mut indices = clip_indices.to_vec();
            indices.sort_unstable();
            indices.dedup();
            match kind {
                Kind::Audio => {
                    let mut moved = Vec::new();
                    for idx in indices.into_iter().rev() {
                        if idx < track.audio.clips().len()
                            && let Some(clip) = track.audio.remove_clip(idx)
                        {
                            if track
                                .rt
                                .session_slots
                                .values()
                                .any(|slot| slot.clip_id == clip.id)
                            {
                                track.rt.session_clip_pool_audio.push(clip.clone());
                            }
                            moved.push(audio_clip_to_data(&clip));
                        }
                    }
                    moved.reverse();
                    self.state.lock().unused_audio_clips.extend(moved);
                    #[cfg(unix)]
                    track.rt.clip_pitch_shifters.clear();
                }
                Kind::MIDI => {
                    let mut moved = Vec::new();
                    for idx in indices.into_iter().rev() {
                        if idx < track.midi.clips().len()
                            && let Some(clip) = track.midi.remove_clip(idx)
                        {
                            if track
                                .rt
                                .session_slots
                                .values()
                                .any(|slot| slot.clip_id == clip.id)
                            {
                                track.rt.session_clip_pool_midi.push(clip.clone());
                            }
                            moved.push(midi_clip_to_data(&clip));
                        }
                    }
                    moved.reverse();
                    self.state.lock().unused_midi_clips.extend(moved);
                }
            }
        }
    }

    pub(crate) fn delete_unused_clips(&self, clip_ids: &[String]) {
        let mut state = self.state.lock();
        state
            .unused_audio_clips
            .retain(|clip| !clip_ids.contains(&clip.id));
        state
            .unused_midi_clips
            .retain(|clip| !clip_ids.contains(&clip.id));
        for track in state.tracks.values() {
            let mut track = track.lock();
            track
                .rt
                .session_clip_pool_audio
                .retain(|clip| !clip_ids.contains(&clip.id));
            track
                .rt
                .session_clip_pool_midi
                .retain(|clip| !clip_ids.contains(&clip.id));
        }
    }

    pub(crate) fn set_unused_clips(
        &self,
        audio: Vec<crate::message::AudioClipData>,
        midi: Vec<crate::message::MidiClipData>,
    ) {
        let mut state = self.state.lock();
        state.unused_audio_clips = audio;
        state.unused_midi_clips = midi;
        // Session restore assigns slots before the unused pool arrives; give
        // each track a playback fallback for slot-referenced clips that are
        // not on its timeline.
        for track in state.tracks.values() {
            let mut track = track.lock();
            let slot_clip_ids: Vec<String> = track
                .rt
                .session_slots
                .values()
                .map(|slot| slot.clip_id.clone())
                .collect();
            for clip_id in slot_clip_ids {
                let on_track = track.audio.clips().iter().any(|clip| clip.id == clip_id)
                    || track.midi.clips().iter().any(|clip| clip.id == clip_id);
                let in_pool = track
                    .rt
                    .session_clip_pool_audio
                    .iter()
                    .any(|clip| clip.id == clip_id)
                    || track
                        .rt
                        .session_clip_pool_midi
                        .iter()
                        .any(|clip| clip.id == clip_id);
                if on_track || in_pool {
                    continue;
                }
                if let Some(data) = state
                    .unused_audio_clips
                    .iter()
                    .find(|clip| clip.id == clip_id)
                {
                    track
                        .rt
                        .session_clip_pool_audio
                        .push(Arc::new(Self::audio_clip_from_data(data)));
                } else if let Some(data) = state
                    .unused_midi_clips
                    .iter()
                    .find(|clip| clip.id == clip_id)
                {
                    track
                        .rt
                        .session_clip_pool_midi
                        .push(Arc::new(Self::midi_clip_from_data(data)));
                }
            }
            track.rt.prune_session_clip_pool();
        }
    }

    pub(crate) fn take_clip_from_unused(&self, clip_id: &str) {
        let mut state = self.state.lock();
        state.unused_audio_clips.retain(|clip| clip.id != clip_id);
        state.unused_midi_clips.retain(|clip| clip.id != clip_id);
    }
}
