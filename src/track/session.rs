use super::*;
use crate::kind::Kind;
use crate::midi::io::MidiEvent;
use std::collections::HashSet;

impl TrackData {
    pub fn quantize_sample_to_boundary(
        sample: usize,
        quantization: crate::message::LaunchQuantization,
        bpm: f64,
        tsig_num: u16,
        tsig_denom: u16,
        sample_rate: f64,
    ) -> usize {
        use crate::message::LaunchQuantization;
        match quantization {
            LaunchQuantization::None => sample,
            _ => {
                let denom = tsig_denom.max(1) as f64;
                let beats_per_bar = tsig_num.max(1) as f64;
                let samples_per_beat = ((sample_rate * 60.0) / bpm.max(1.0)) * (4.0 / denom);
                if !samples_per_beat.is_finite() || samples_per_beat <= 0.0 {
                    return sample;
                }
                let interval = match quantization {
                    LaunchQuantization::Beat => samples_per_beat,
                    LaunchQuantization::Bar => samples_per_beat * beats_per_bar,
                    LaunchQuantization::TwoBars => samples_per_beat * beats_per_bar * 2.0,
                    LaunchQuantization::FourBars => samples_per_beat * beats_per_bar * 4.0,
                    LaunchQuantization::EightBars => samples_per_beat * beats_per_bar * 8.0,
                    LaunchQuantization::Eighth => samples_per_beat / 2.0,
                    LaunchQuantization::Sixteenth => samples_per_beat / 4.0,
                    LaunchQuantization::ThirtySecond => samples_per_beat / 8.0,
                    LaunchQuantization::SixtyFourth => samples_per_beat / 16.0,
                    LaunchQuantization::None => return sample,
                };
                ((sample as f64 / interval).ceil() * interval).max(0.0) as usize
            }
        }
    }

    pub fn launch_quantization_interval_samples(
        quantization: crate::message::LaunchQuantization,
        bpm: f64,
        tsig_num: u16,
        tsig_denom: u16,
        sample_rate: f64,
    ) -> usize {
        use crate::message::LaunchQuantization;
        let denom = tsig_denom.max(1) as f64;
        let beats_per_bar = tsig_num.max(1) as f64;
        let samples_per_beat = ((sample_rate * 60.0) / bpm.max(1.0)) * (4.0 / denom);
        if !samples_per_beat.is_finite() || samples_per_beat <= 0.0 {
            return 1;
        }
        let interval = match quantization {
            LaunchQuantization::None => 1.0,
            LaunchQuantization::Beat => samples_per_beat,
            LaunchQuantization::Bar => samples_per_beat * beats_per_bar,
            LaunchQuantization::TwoBars => samples_per_beat * beats_per_bar * 2.0,
            LaunchQuantization::FourBars => samples_per_beat * beats_per_bar * 4.0,
            LaunchQuantization::EightBars => samples_per_beat * beats_per_bar * 8.0,
            LaunchQuantization::Eighth => samples_per_beat / 2.0,
            LaunchQuantization::Sixteenth => samples_per_beat / 4.0,
            LaunchQuantization::ThirtySecond => samples_per_beat / 8.0,
            LaunchQuantization::SixtyFourth => samples_per_beat / 16.0,
        };
        interval.max(1.0) as usize
    }

    /// Length in samples of a clip playable in a session slot, resolved from
    /// the timeline clips or the session clip pool. `None` when unknown.
    pub fn session_clip_length(&self, clip_id: &str, kind: Kind) -> Option<usize> {
        match kind {
            Kind::Audio => {
                if let Some(clip) = self.audio.clips().iter().find(|c| c.id == clip_id) {
                    return Some(clip.end.saturating_sub(clip.start));
                }
                self.rt
                    .session_clip_pool_audio
                    .iter()
                    .find(|c| c.id == clip_id)
                    .map(|c| c.end.saturating_sub(c.start))
            }
            Kind::MIDI => {
                if let Some(clip) = self.midi.clips().iter().find(|c| c.id == clip_id) {
                    return Some(clip.end.saturating_sub(clip.start));
                }
                self.rt
                    .session_clip_pool_midi
                    .iter()
                    .find(|c| c.id == clip_id)
                    .map(|c| c.end.saturating_sub(c.start))
            }
        }
    }

    pub fn schedule_session_launch(&mut self, launch: PendingSessionLaunch) {
        self.rt.pending_session_launches.push(launch);
    }

    pub fn schedule_session_stop(&mut self, scene_index: usize, stop_at_sample: usize) {
        if let Some(clip) = self
            .rt
            .playing_session_clips
            .iter_mut()
            .find(|c| c.scene_index == scene_index && c.stop_at_sample.is_none())
        {
            clip.stop_at_sample = Some(stop_at_sample);
        }
    }

    /// Immediately stops every playing session clip and drops pending
    /// launches. Unlike [`schedule_session_stop`], which takes effect at a
    /// quantized position on the session timeline, this removes the clips
    /// right away so session audio cannot leak into arrangement playback
    /// started afterwards. Note-offs for active MIDI notes are queued and
    /// flushed on the next processed cycle.
    pub fn stop_all_session_clips_immediate(&mut self) {
        self.rt.pending_session_launches.clear();
        let arrangement_note_offs = self.arrangement_midi_note_offs_at_position();
        let mut note_offs = Vec::new();
        for clip in self.rt.playing_session_clips.drain(..) {
            if clip.kind == Kind::MIDI {
                for (channel, note) in &clip.active_midi_notes {
                    note_offs.push(MidiEvent::new(
                        0,
                        vec![0x80 | (*channel).min(15), (*note).min(127), 64],
                    ));
                }
            }
        }
        self.rt
            .pending_session_midi_note_offs
            .extend(arrangement_note_offs);
        self.rt.pending_session_midi_note_offs.extend(note_offs);
    }

    pub fn process_session_clips(&mut self, cycle_start: usize, cycle_end: usize, _frames: usize) {
        let _ = cycle_end;
        let mut activated = Vec::new();
        self.rt.pending_session_launches.retain(|launch| {
            if launch.launch_at_sample <= cycle_start {
                activated.push(launch.clone());
                false
            } else {
                true
            }
        });
        for launch in activated {
            let exists = match launch.kind {
                Kind::Audio => {
                    self.audio.clips().iter().any(|c| c.id == launch.clip_id)
                        || self
                            .rt
                            .session_clip_pool_audio
                            .iter()
                            .any(|c| c.id == launch.clip_id)
                }
                Kind::MIDI => {
                    self.midi.clips().iter().any(|c| c.id == launch.clip_id)
                        || self
                            .rt
                            .session_clip_pool_midi
                            .iter()
                            .any(|c| c.id == launch.clip_id)
                }
            };
            if !exists {
                tracing::warn!(
                    "Session launch references missing clip {} on track {}",
                    launch.clip_id,
                    self.name
                );
                continue;
            }
            self.rt
                .playing_session_clips
                .retain(|c| c.scene_index != launch.scene_index);
            self.rt.playing_session_clips.push(PlayingSessionClip {
                scene_index: launch.scene_index,
                clip_id: launch.clip_id,
                kind: launch.kind,
                play_position_samples: 0,
                elapsed_samples: 0,
                loop_enabled: launch.loop_enabled,
                loop_start_samples: launch.loop_start_samples,
                loop_end_samples: launch.loop_end_samples,
                stop_at_sample: None,
                active_midi_notes: HashSet::new(),
            });
        }

        let mut note_offs = Vec::new();
        let mut remove_indices = Vec::new();
        for (i, clip) in self.rt.playing_session_clips.iter().enumerate() {
            let should_stop = if let Some(stop_at) = clip.stop_at_sample {
                stop_at <= cycle_start
            } else {
                false
            };
            if should_stop {
                if clip.kind == Kind::MIDI {
                    for (channel, note) in &clip.active_midi_notes {
                        note_offs.push(MidiEvent::new(
                            0,
                            vec![0x80 | (*channel).min(15), (*note).min(127), 64],
                        ));
                    }
                }
                remove_indices.push(i);
            }
        }
        for i in remove_indices.into_iter().rev() {
            self.rt.playing_session_clips.remove(i);
        }
        self.rt.pending_session_midi_note_offs.extend(note_offs);
    }

    pub(crate) fn mix_session_audio_into_input_buffers(&mut self, inputs: &mut [&mut [f32]]) {
        let frames = inputs.first().map(|input| input.len()).unwrap_or(0);
        if frames == 0 || inputs.is_empty() {
            return;
        }
        #[cfg(feature = "plugins")]
        let mut active_clip_plugin_keys = std::mem::take(&mut self.rt.active_clip_plugin_keys);
        #[cfg(feature = "plugins")]
        active_clip_plugin_keys.clear();
        let channel_count = inputs.len();
        let clip_count = self.rt.playing_session_clips.len();
        let mut position_updates = Vec::new();
        let mut remove_indices = Vec::new();

        for i in 0..clip_count {
            if self.rt.playing_session_clips[i].kind != Kind::Audio {
                continue;
            }
            let clip_id = self.rt.playing_session_clips[i].clip_id.clone();
            let mut arrangement_clip = match self
                .audio
                .clips()
                .iter()
                .find(|c| c.id == clip_id)
                .cloned()
                .or_else(|| {
                    self.rt
                        .session_clip_pool_audio
                        .iter()
                        .find(|c| c.id == clip_id)
                        .cloned()
                }) {
                Some(c) => c,
                None => {
                    remove_indices.push(i);
                    continue;
                }
            };
            std::sync::Arc::make_mut(&mut arrangement_clip).groove = self
                .rt
                .session_slots
                .get(&self.rt.playing_session_clips[i].scene_index)
                .and_then(|slot| slot.groove.clone());
            let clip_length = arrangement_clip.end.saturating_sub(arrangement_clip.start);
            if clip_length == 0 {
                remove_indices.push(i);
                continue;
            }
            let loop_enabled = self.rt.playing_session_clips[i].loop_enabled;
            let loop_start = self.rt.playing_session_clips[i].loop_start_samples;
            let loop_end = if self.rt.playing_session_clips[i].loop_end_samples == 0 && loop_enabled
            {
                clip_length
            } else {
                self.rt.playing_session_clips[i]
                    .loop_end_samples
                    .max(loop_start.saturating_add(1))
                    .min(clip_length)
            };
            let mut play_position = self.rt.playing_session_clips[i].play_position_samples;
            let mut elapsed_samples = self.rt.playing_session_clips[i].elapsed_samples;
            let mut out_offset = 0usize;
            let mut rendered_any = false;
            // Reusable render target across loop iterations; restored to
            // `self.rt` after the loop.
            let mut clip_scratch = std::mem::take(&mut self.rt.clip_render_scratch);

            while out_offset < frames {
                if play_position >= clip_length {
                    if loop_enabled && loop_end > loop_start {
                        play_position =
                            loop_start + ((play_position - loop_start) % (loop_end - loop_start));
                    } else {
                        break;
                    }
                }
                let segment_end = if loop_enabled { loop_end } else { clip_length };
                let remaining_segment = segment_end.saturating_sub(play_position);
                if remaining_segment == 0 {
                    break;
                }
                let segment_len = (frames - out_offset).min(remaining_segment);

                if self
                    .render_audio_clip_segment_range(
                        arrangement_clip.as_ref(),
                        (0, clip_length),
                        play_position,
                        segment_len,
                        #[cfg(feature = "plugins")]
                        &mut active_clip_plugin_keys,
                        &mut clip_scratch,
                    )
                    .is_none()
                {
                    break;
                }
                let processed: &[Vec<f32>] = &clip_scratch;
                for (ch, in_samples) in inputs.iter_mut().enumerate().take(channel_count) {
                    let src = processed.get(ch).or_else(|| processed.first());
                    if let Some(src) = src {
                        let len = src
                            .len()
                            .min(segment_len)
                            .min(in_samples.len().saturating_sub(out_offset));
                        crate::simd::add_inplace(
                            &mut in_samples[out_offset..out_offset + len],
                            &src[..len],
                        );
                    }
                }
                rendered_any = true;
                play_position += segment_len;
                elapsed_samples += segment_len;
                out_offset += segment_len;
            }
            self.rt.clip_render_scratch = clip_scratch;

            if rendered_any {
                position_updates.push((i, play_position, elapsed_samples));
            } else if play_position >= clip_length && !loop_enabled {
                remove_indices.push(i);
            } else {
                position_updates.push((i, play_position, elapsed_samples));
            }
        }

        for (idx, pos, elapsed) in position_updates {
            if let Some(clip) = self.rt.playing_session_clips.get_mut(idx) {
                clip.play_position_samples = pos;
                clip.elapsed_samples = elapsed;
            }
        }
        for idx in remove_indices.into_iter().rev() {
            if idx < self.rt.playing_session_clips.len() {
                self.rt.playing_session_clips.remove(idx);
            }
        }
        #[cfg(feature = "plugins")]
        self.rt
            .clip_plugin_tracks
            .retain(|key, _| active_clip_plugin_keys.contains(key.as_str()));
        #[cfg(feature = "plugins")]
        {
            self.rt.active_clip_plugin_keys = active_clip_plugin_keys;
        }
        let peak = inputs
            .iter()
            .map(|input| crate::simd::peak_abs(input))
            .fold(0.0_f32, f32::max);
        tracing::debug!(
            "mix_session_audio_into_inputs track={} playing_clips={} input_peak={}",
            self.name,
            self.rt.playing_session_clips.len(),
            peak
        );
    }

    pub(crate) fn mix_session_midi_into_inputs(
        &mut self,
        input_events: &mut [Vec<MidiEvent>],
        frames: usize,
    ) {
        if frames == 0 || input_events.is_empty() {
            return;
        }
        for event in self.rt.pending_session_midi_note_offs.drain(..) {
            for lane in input_events.iter_mut() {
                lane.push(event.clone());
            }
        }

        let clip_count = self.rt.playing_session_clips.len();
        let mut position_updates = Vec::new();
        let mut remove_indices = Vec::new();

        for i in 0..clip_count {
            if self.rt.playing_session_clips[i].kind != Kind::MIDI {
                continue;
            }
            let clip_id = self.rt.playing_session_clips[i].clip_id.clone();
            let mut arrangement_clip = match self
                .midi
                .clips()
                .iter()
                .find(|c| c.id == clip_id)
                .cloned()
                .or_else(|| {
                    self.rt
                        .session_clip_pool_midi
                        .iter()
                        .find(|c| c.id == clip_id)
                        .cloned()
                }) {
                Some(c) => c,
                None => {
                    remove_indices.push(i);
                    continue;
                }
            };
            std::sync::Arc::make_mut(&mut arrangement_clip).groove = self
                .rt
                .session_slots
                .get(&self.rt.playing_session_clips[i].scene_index)
                .and_then(|slot| slot.groove.clone());
            let clip_length = arrangement_clip.end.saturating_sub(arrangement_clip.start);
            if clip_length == 0 {
                remove_indices.push(i);
                continue;
            }
            let loop_enabled = self.rt.playing_session_clips[i].loop_enabled;
            let loop_start = self.rt.playing_session_clips[i].loop_start_samples;
            let loop_end = if self.rt.playing_session_clips[i].loop_end_samples == 0 && loop_enabled
            {
                clip_length
            } else {
                self.rt.playing_session_clips[i]
                    .loop_end_samples
                    .max(loop_start.saturating_add(1))
                    .min(clip_length)
            };
            let mut play_position = self.rt.playing_session_clips[i].play_position_samples;
            let mut elapsed_samples = self.rt.playing_session_clips[i].elapsed_samples;
            let input_lane = arrangement_clip
                .input_channel
                .min(input_events.len().saturating_sub(1));
            let events = match self.rt.midi_clip_cache.get(&arrangement_clip.name).cloned() {
                Some(e) => e,
                None => {
                    remove_indices.push(i);
                    continue;
                }
            };

            let mut out_offset = 0usize;
            let mut emitted_any = false;

            while out_offset < frames {
                if play_position >= clip_length {
                    if loop_enabled && loop_end > loop_start {
                        for (channel, note) in &self.rt.playing_session_clips[i].active_midi_notes {
                            input_events[input_lane].push(MidiEvent::new(
                                out_offset as u32,
                                vec![0x80 | (*channel).min(15), (*note).min(127), 64],
                            ));
                        }
                        self.rt.playing_session_clips[i].active_midi_notes.clear();
                        play_position =
                            loop_start + ((play_position - loop_start) % (loop_end - loop_start));
                    } else {
                        break;
                    }
                }
                let segment_end = if loop_enabled { loop_end } else { clip_length };
                let remaining_segment = segment_end.saturating_sub(play_position);
                if remaining_segment == 0 {
                    break;
                }
                let segment_len = (frames - out_offset).min(remaining_segment);
                let content_start = arrangement_clip.offset.saturating_add(play_position);
                let content_end = content_start.saturating_add(segment_len);

                for (source_sample, data) in events.iter() {
                    let (target_sample, data) = if let Some(groove) = arrangement_clip
                        .groove
                        .as_ref()
                        .filter(|_| !arrangement_clip.reversed)
                    {
                        let local_sample = source_sample.saturating_sub(arrangement_clip.offset);
                        if local_sample >= clip_length {
                            continue;
                        }
                        let grid_samples = groove.grid_samples(self.sample_rate, self.rt.tempo_bpm);
                        let voice = data.get(1).copied().unwrap_or(0);
                        let target_sample =
                            arrangement_clip
                                .offset
                                .saturating_add(groove.map_midi_sample(
                                    local_sample,
                                    grid_samples,
                                    &arrangement_clip.id,
                                    voice,
                                ));
                        let mut data = data.clone();
                        if data.len() >= 3 && data[0] & 0xf0 == 0x90 && data[2] > 0 {
                            let scale = groove.midi_velocity_scale(*source_sample, grid_samples);
                            data[2] = (f32::from(data[2]) * scale).round().clamp(1.0, 127.0) as u8;
                        }
                        (target_sample, data)
                    } else {
                        (*source_sample, data.clone())
                    };
                    if target_sample < content_start {
                        continue;
                    }
                    if target_sample >= content_end {
                        if arrangement_clip.groove.is_none() {
                            break;
                        }
                        continue;
                    }
                    let frame = out_offset + (target_sample - content_start);
                    if frame >= frames {
                        continue;
                    }
                    for allocated in self.allocate_mpe_event(MidiEvent::new(frame as u32, data)) {
                        let data = allocated.data.clone();
                        input_events[input_lane].push(allocated);
                        if let Some(&status) = data.first() {
                            let channel = status & 0x0F;
                            if let Some(&note) = data.get(1) {
                                if status & 0xF0 == 0x90 && data.get(2).copied().unwrap_or(0) > 0 {
                                    self.rt.playing_session_clips[i]
                                        .active_midi_notes
                                        .insert((channel, note));
                                } else if status & 0xF0 == 0x80
                                    || (status & 0xF0 == 0x90
                                        && data.get(2).copied().unwrap_or(0) == 0)
                                {
                                    self.rt.playing_session_clips[i]
                                        .active_midi_notes
                                        .remove(&(channel, note));
                                }
                            }
                        }
                    }
                }
                emitted_any = true;
                play_position += segment_len;
                elapsed_samples += segment_len;
                out_offset += segment_len;
            }

            if emitted_any {
                position_updates.push((i, play_position, elapsed_samples));
            } else if play_position >= clip_length && !loop_enabled {
                for (channel, note) in &self.rt.playing_session_clips[i].active_midi_notes {
                    input_events[input_lane].push(MidiEvent::new(
                        frames.saturating_sub(1) as u32,
                        vec![0x80 | (*channel).min(15), (*note).min(127), 64],
                    ));
                }
                remove_indices.push(i);
            } else {
                position_updates.push((i, play_position, elapsed_samples));
            }
        }

        for (idx, pos, elapsed) in position_updates {
            if let Some(clip) = self.rt.playing_session_clips.get_mut(idx) {
                clip.play_position_samples = pos;
                clip.elapsed_samples = elapsed;
            }
        }
        for idx in remove_indices.into_iter().rev() {
            if idx < self.rt.playing_session_clips.len() {
                self.rt.playing_session_clips.remove(idx);
            }
        }
        for events in input_events.iter_mut() {
            events.sort_by_key(|event| event.frame);
        }
    }
}
