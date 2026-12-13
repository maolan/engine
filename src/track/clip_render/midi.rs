use super::*;

impl TrackData {
    pub(crate) fn collect_midi_clip_events_recursive(
        &mut self,
        clip: &crate::midi::clip::MIDIClip,
        parent_start: usize,
        input_events: &mut [Vec<MidiEvent>],
        frames: usize,
        segments: &[(usize, usize, usize)],
    ) {
        let clip_start = parent_start.saturating_add(clip.start);
        // `end` is absolute (see the audio render path); length is `end -
        // start`.
        let clip_len = clip.end.saturating_sub(clip.start);
        if clip_len == 0 || clip.muted {
            return;
        }
        if !clip.grouped_clips.is_empty() {
            for child in &clip.grouped_clips {
                self.collect_midi_clip_events_recursive(
                    child,
                    clip_start,
                    input_events,
                    frames,
                    segments,
                );
            }
            return;
        }
        if input_events.is_empty() {
            return;
        }
        let input_lane = clip.input_channel.min(input_events.len().saturating_sub(1));
        if !self
            .midi_disk_monitor()
            .get(input_lane)
            .copied()
            .unwrap_or(true)
        {
            return;
        }
        let clip_end = clip_start.saturating_add(clip_len);
        let Some(events) = self.rt.midi_clip_cache.get(&clip.name).cloned() else {
            return;
        };
        for (segment_start, segment_end, out_offset) in segments {
            if clip_end <= *segment_start || clip_start >= *segment_end {
                continue;
            }
            let from = (*segment_start).max(clip_start);
            let to = (*segment_end).min(clip_end);
            let local_from = from.saturating_sub(clip_start);
            let local_to = to.saturating_sub(clip_start);
            let (source_from, source_to) = if clip.reversed {
                (
                    clip.offset
                        .saturating_add(clip_len.saturating_sub(local_to)),
                    clip.offset
                        .saturating_add(clip_len.saturating_sub(local_from)),
                )
            } else {
                (
                    local_from.saturating_add(clip.offset),
                    local_to.saturating_add(clip.offset),
                )
            };
            for (source_sample, data) in events.iter() {
                if let Some(groove) = clip.groove.as_ref().filter(|_| !clip.reversed) {
                    let local_sample = source_sample.saturating_sub(clip.offset);
                    if local_sample >= clip_len {
                        continue;
                    }
                    let source_absolute = clip_start.saturating_add(local_sample);
                    let grid_samples = groove.grid_samples(self.sample_rate, self.rt.tempo_bpm);
                    let voice = data.get(1).copied().unwrap_or(0);
                    let absolute_sample =
                        groove.map_midi_sample(source_absolute, grid_samples, &clip.id, voice);
                    if absolute_sample < from || absolute_sample >= to {
                        continue;
                    }
                    let mut data = data.clone();
                    if data.len() >= 3 && data[0] & 0xf0 == 0x90 && data[2] > 0 {
                        let scale = groove.midi_velocity_scale(*source_sample, grid_samples);
                        data[2] = (f32::from(data[2]) * scale).round().clamp(1.0, 127.0) as u8;
                    }
                    let frame_idx =
                        out_offset.saturating_add(absolute_sample.saturating_sub(*segment_start));
                    if frame_idx < frames {
                        input_events[input_lane].extend(
                            self.allocate_mpe_event(MidiEvent::new(frame_idx as u32, data)),
                        );
                    }
                    continue;
                }
                if *source_sample < source_from {
                    continue;
                }
                let at_clip_end = *source_sample == clip.offset.saturating_add(clip_len);
                let boundary_note_off =
                    at_clip_end && *source_sample == source_to && Self::is_midi_note_off(data);
                if *source_sample >= source_to && !boundary_note_off {
                    // Other events at the trim edge can precede a note-off
                    // with the same timestamp in the source file.
                    if at_clip_end && *source_sample == source_to {
                        continue;
                    }
                    break;
                }
                let local_sample = source_sample.saturating_sub(clip.offset);
                let absolute_sample = if clip.reversed {
                    if local_sample >= clip_len {
                        continue;
                    }
                    clip_start.saturating_add(clip_len.saturating_sub(local_sample + 1))
                } else {
                    clip_start.saturating_add(local_sample)
                };
                let mut frame_idx = out_offset.saturating_add(absolute_sample - *segment_start);
                if boundary_note_off {
                    frame_idx = frame_idx.min(frames.saturating_sub(1));
                }
                if frame_idx < frames {
                    input_events[input_lane].extend(
                        self.allocate_mpe_event(MidiEvent::new(frame_idx as u32, data.clone())),
                    );
                }
            }
            let at_loop_end = self.rt.loop_enabled
                && self
                    .rt
                    .loop_range_samples
                    .is_some_and(|(_, loop_end)| loop_end == to);
            if to == clip_end || at_loop_end {
                let frame_idx = out_offset
                    .saturating_add(to.saturating_sub(*segment_start))
                    .min(frames.saturating_sub(1));
                let (synthetic_from, synthetic_to) = if clip.reversed {
                    (source_from, clip.offset.saturating_add(clip_len))
                } else {
                    (clip.offset, source_to)
                };
                for data in Self::synthetic_note_offs_in_range(
                    events.as_ref(),
                    synthetic_from,
                    synthetic_to,
                ) {
                    input_events[input_lane]
                        .extend(self.allocate_mpe_event(MidiEvent::new(frame_idx as u32, data)));
                }
            }
        }
    }

    pub(crate) fn is_midi_note_off(data: &[u8]) -> bool {
        let Some(status) = data.first().copied() else {
            return false;
        };
        match status & 0xF0 {
            0x80 => true,
            0x90 => data.get(2).copied().unwrap_or(0) == 0,
            _ => false,
        }
    }

    pub(crate) fn synthetic_note_offs_in_range(
        events: &[(usize, Vec<u8>)],
        source_start: usize,
        source_end: usize,
    ) -> Vec<Vec<u8>> {
        let mut active = std::collections::BTreeSet::<(u8, u8)>::new();

        for (sample, data) in events {
            if *sample < source_start {
                continue;
            }
            if *sample > source_end {
                break;
            }
            let Some(status) = data.first().copied() else {
                continue;
            };
            let channel = status & 0x0F;
            let Some(note) = data.get(1).copied() else {
                continue;
            };
            match status & 0xF0 {
                0x80 => {
                    active.remove(&(channel, note));
                }
                0x90 => {
                    if data.get(2).copied().unwrap_or(0) == 0 {
                        active.remove(&(channel, note));
                    } else if *sample < source_end {
                        active.insert((channel, note));
                    }
                }
                _ => {}
            }
        }

        active
            .into_iter()
            .map(|(channel, note)| vec![0x80 | channel.min(15), note.min(127), 64])
            .collect()
    }

    pub(crate) fn arrangement_midi_note_offs_at_position(&mut self) -> Vec<MidiEvent> {
        let position = self.rt.transport_sample;
        let mut note_offs = Vec::new();
        for clip in self.midi.clips().iter() {
            self.collect_arrangement_note_offs_recursive(clip, 0, position, &mut note_offs);
        }
        note_offs
    }

    pub(super) fn collect_arrangement_note_offs_recursive(
        &mut self,
        clip: &crate::midi::clip::MIDIClip,
        parent_start: usize,
        position: usize,
        note_offs: &mut Vec<MidiEvent>,
    ) {
        let clip_start = parent_start.saturating_add(clip.start);
        let clip_len = clip.end.saturating_sub(clip.start);
        if clip_len == 0 || clip.muted {
            return;
        }
        if !clip.grouped_clips.is_empty() {
            for child in &clip.grouped_clips {
                self.collect_arrangement_note_offs_recursive(
                    child, clip_start, position, note_offs,
                );
            }
            return;
        }
        if position < clip_start || position >= clip_start.saturating_add(clip_len) {
            return;
        }
        let input_lane = clip.input_channel;
        if !self
            .midi_disk_monitor()
            .get(input_lane)
            .copied()
            .unwrap_or(true)
        {
            return;
        }
        let Some(events) = self.rt.midi_clip_cache.get(&clip.name).cloned() else {
            return;
        };
        let local_to = position.saturating_sub(clip_start);
        let (source_from, source_to) = if clip.reversed {
            (
                clip.offset
                    .saturating_add(clip_len.saturating_sub(local_to)),
                clip.offset.saturating_add(clip_len),
            )
        } else {
            (clip.offset, clip.offset.saturating_add(local_to))
        };
        for data in Self::synthetic_note_offs_in_range(events.as_ref(), source_from, source_to) {
            note_offs.extend(self.allocate_mpe_event(MidiEvent::new(0, data)));
        }
    }
}
