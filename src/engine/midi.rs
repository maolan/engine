use super::*;
#[cfg(target_os = "openbsd")]
use crate::hw::sndio::{HwDriver, HwOptions, MidiHub};
#[cfg(feature = "midi")]
use crate::message::{MpeExpressionPoint, MpeNoteExpression};
#[cfg(target_os = "openbsd")]
use crate::workers::sndio_worker::HwWorker;
use crate::{
    message::{Action, HwMidiEvent, Message, MidiControllerData, MidiNoteData},
    midi::io::MidiEvent,
};
#[cfg(feature = "midi")]
use midly::{MetaMessage, Smf, Timing, TrackEventKind, live::LiveEvent};
use std::{collections::HashMap, path::Path, time::Duration};
use tracing::error;

impl Engine {
    pub(crate) fn note_off_events_for_track(&mut self, track_name: &str) -> Vec<HwMidiEvent> {
        let Some(active) = self.hw_midi.active_hw_notes_by_track.remove(track_name) else {
            return vec![];
        };
        let mut channels = std::collections::HashSet::<(String, u8)>::new();
        let mut events = Vec::with_capacity(active.len() * 2);
        for (device, channel, pitch) in active {
            channels.insert((device.clone(), channel));
            events.push(HwMidiEvent {
                device,
                event: MidiEvent::new(0, vec![0x80 | channel.min(15), pitch.min(127), 64]),
            });
        }
        for (device, channel) in channels {
            events.push(HwMidiEvent {
                device,
                event: MidiEvent::new(
                    0,
                    vec![0xB0 | channel.min(15), Self::MIDI_CC_SUSTAIN_PEDAL, 0],
                ),
            });
        }
        events
    }

    pub(crate) fn update_active_hw_notes_for_track(
        &mut self,
        track_name: &str,
        device: &str,
        data: &[u8],
    ) {
        let Some(status) = data.first().copied() else {
            return;
        };
        let channel = status & 0x0F;
        match status & 0xF0 {
            0x80 => {
                if let Some(&pitch) = data.get(1)
                    && let Some(active) = self.hw_midi.active_hw_notes_by_track.get_mut(track_name)
                {
                    active.remove(&(device.to_string(), channel, pitch));
                    if active.is_empty() {
                        self.hw_midi.active_hw_notes_by_track.remove(track_name);
                    }
                }
            }
            0x90 => {
                let Some(&pitch) = data.get(1) else {
                    return;
                };
                let velocity = data.get(2).copied().unwrap_or(0);
                if velocity == 0 {
                    if let Some(active) = self.hw_midi.active_hw_notes_by_track.get_mut(track_name)
                    {
                        active.remove(&(device.to_string(), channel, pitch));
                        if active.is_empty() {
                            self.hw_midi.active_hw_notes_by_track.remove(track_name);
                        }
                    }
                } else {
                    self.hw_midi
                        .active_hw_notes_by_track
                        .entry(track_name.to_string())
                        .or_default()
                        .insert((device.to_string(), channel, pitch));
                }
            }
            _ => {}
        }
    }

    pub(crate) fn note_off_events_for_all_active_tracks(&mut self) -> Vec<HwMidiEvent> {
        let track_names: Vec<String> = self
            .hw_midi
            .active_hw_notes_by_track
            .keys()
            .cloned()
            .collect();
        let mut events = Vec::new();
        for track_name in track_names {
            events.extend(self.note_off_events_for_track(&track_name));
        }
        events
    }

    pub(crate) fn panic_events_for_all_hw_midi_outputs(&self) -> Vec<HwMidiEvent> {
        let mut active_channels = std::collections::HashSet::<(String, u8)>::new();
        for active in self.hw_midi.active_hw_notes_by_track.values() {
            for (device, channel, _pitch) in active {
                active_channels.insert((device.clone(), *channel));
            }
        }
        let mut events = Vec::with_capacity(active_channels.len());
        for (device, channel) in active_channels {
            events.push(HwMidiEvent {
                device,
                event: MidiEvent::new(0, vec![0xB0 | channel, Self::MIDI_CC_ALL_SOUND_OFF, 0]),
            });
        }
        events
    }

    pub(crate) fn note_off_events_for_active_snapshot(
        &self,
        snapshot: &HashMap<String, std::collections::HashSet<(String, u8, u8)>>,
        frame: u32,
    ) -> Vec<HwMidiEvent> {
        let mut channels = std::collections::HashSet::<(String, u8)>::new();
        let mut events = Vec::new();
        for active in snapshot.values() {
            for (device, channel, pitch) in active {
                channels.insert((device.clone(), *channel));
                events.push(HwMidiEvent {
                    device: device.clone(),
                    event: MidiEvent::new(
                        frame,
                        vec![0x80 | (*channel).min(15), (*pitch).min(127), 64],
                    ),
                });
            }
        }
        for (device, channel) in channels {
            events.push(HwMidiEvent {
                device,
                event: MidiEvent::new(
                    frame,
                    vec![0xB0 | channel.min(15), Self::MIDI_CC_SUSTAIN_PEDAL, 0],
                ),
            });
        }
        events
    }

    #[cfg(not(feature = "midi"))]
    pub(crate) fn parse_midi_clip_for_edit(
        path: &Path,
        sample_rate: f64,
        clip_start: usize,
    ) -> Result<MidiEditParseResult, String> {
        let _ = (path, sample_rate, clip_start);
        Err("midi file support is disabled (enable the `midi` cargo feature)".to_string())
    }

    #[cfg(feature = "midi")]
    pub(crate) fn parse_midi_clip_for_edit(
        path: &Path,
        sample_rate: f64,
        clip_start: usize,
    ) -> Result<MidiEditParseResult, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let smf = Smf::parse(&bytes).map_err(|e| e.to_string())?;
        let Timing::Metrical(ppq) = smf.header.timing else {
            return Ok((vec![], vec![], vec![]));
        };
        let ppq = u64::from(ppq.as_int().max(1));

        let mut tempo_changes: Vec<(u64, u32)> = vec![(0, 500_000)];
        for track in &smf.tracks {
            let mut tick = 0_u64;
            for event in track {
                tick = tick.saturating_add(event.delta.as_int() as u64);
                if let TrackEventKind::Meta(MetaMessage::Tempo(us_per_q)) = event.kind {
                    tempo_changes.push((tick, us_per_q.as_int()));
                }
            }
        }
        tempo_changes.sort_by_key(|(tick, _)| *tick);
        let mut normalized_tempos: Vec<(u64, u32)> = Vec::with_capacity(tempo_changes.len());
        for (tick, tempo) in tempo_changes {
            if let Some(last) = normalized_tempos.last_mut()
                && last.0 == tick
            {
                last.1 = tempo;
            } else {
                normalized_tempos.push((tick, tempo));
            }
        }
        let tempo_changes = normalized_tempos;

        let ticks_to_samples = |tick: u64| -> usize {
            let mut total_us: u128 = 0;
            let mut prev_tick = 0_u64;
            let mut current_tempo_us = 500_000_u32;
            for (change_tick, tempo_us) in &tempo_changes {
                if *change_tick > tick {
                    break;
                }
                let seg_ticks = change_tick.saturating_sub(prev_tick);
                total_us = total_us.saturating_add(
                    u128::from(seg_ticks).saturating_mul(u128::from(current_tempo_us))
                        / u128::from(ppq),
                );
                prev_tick = *change_tick;
                current_tempo_us = *tempo_us;
            }
            let rem = tick.saturating_sub(prev_tick);
            total_us = total_us.saturating_add(
                u128::from(rem).saturating_mul(u128::from(current_tempo_us)) / u128::from(ppq),
            );
            ((total_us as f64 / 1_000_000.0) * sample_rate).round() as usize
        };

        let mut notes = Vec::<MidiNoteData>::new();
        let mut controllers = Vec::<MidiControllerData>::new();
        let mut passthrough_events = Vec::<(u64, Vec<u8>)>::new();
        let mut active_notes: HashMap<(u8, u8), Vec<(u64, u8)>> = HashMap::new();
        // For per-note MPE expression we track the most recent active note on
        // each channel; expression events on that channel are attached to it.
        let mut active_mpe_by_channel: [Option<(u8, MpeNoteExpression)>; 16] = [const { None }; 16];

        for track in &smf.tracks {
            let mut tick = 0_u64;
            for event in track {
                tick = tick.saturating_add(event.delta.as_int() as u64);
                match event.kind {
                    TrackEventKind::Midi { channel, message } => {
                        let channel_u8 = channel.as_int();
                        match message {
                            midly::MidiMessage::NoteOn { key, vel } => {
                                let pitch = key.as_int();
                                let velocity = vel.as_int();
                                if velocity == 0 {
                                    if let Some(starts) = active_notes.get_mut(&(channel_u8, pitch))
                                        && let Some((start_tick, start_vel)) = starts.pop()
                                    {
                                        let start_sample = ticks_to_samples(start_tick);
                                        let end_sample = ticks_to_samples(tick);
                                        let mpe = active_mpe_by_channel[channel_u8 as usize]
                                            .take()
                                            .filter(|(active_pitch, _)| *active_pitch == pitch)
                                            .map(|(_, mpe)| mpe)
                                            .unwrap_or_default();
                                        notes.push(MidiNoteData {
                                            start_sample,
                                            length_samples: end_sample
                                                .saturating_sub(start_sample)
                                                .max(1),
                                            pitch,
                                            velocity: start_vel,
                                            channel: channel_u8,
                                            mpe,
                                        });
                                    }
                                } else {
                                    active_notes
                                        .entry((channel_u8, pitch))
                                        .or_default()
                                        .push((tick, velocity));
                                    active_mpe_by_channel[channel_u8 as usize] =
                                        Some((pitch, MpeNoteExpression::default()));
                                }
                            }
                            midly::MidiMessage::NoteOff { key, .. } => {
                                let pitch = key.as_int();
                                if let Some(starts) = active_notes.get_mut(&(channel_u8, pitch))
                                    && let Some((start_tick, start_vel)) = starts.pop()
                                {
                                    let start_sample = ticks_to_samples(start_tick);
                                    let end_sample = ticks_to_samples(tick);
                                    let mpe = active_mpe_by_channel[channel_u8 as usize]
                                        .take()
                                        .filter(|(active_pitch, _)| *active_pitch == pitch)
                                        .map(|(_, mpe)| mpe)
                                        .unwrap_or_default();
                                    notes.push(MidiNoteData {
                                        start_sample,
                                        length_samples: end_sample
                                            .saturating_sub(start_sample)
                                            .max(1),
                                        pitch,
                                        velocity: start_vel,
                                        channel: channel_u8,
                                        mpe,
                                    });
                                }
                            }
                            midly::MidiMessage::Controller { controller, value } => {
                                let controller_u8 = controller.as_int();
                                if controller_u8 == 74
                                    && let Some((active_pitch, expr)) =
                                        active_mpe_by_channel[channel_u8 as usize].as_mut()
                                {
                                    expr.timbre.points.push(MpeExpressionPoint {
                                        sample_offset: ticks_to_samples(tick).saturating_sub(
                                            ticks_to_samples(
                                                active_notes
                                                    .get(&(channel_u8, *active_pitch))
                                                    .and_then(|v| v.last())
                                                    .map(|(t, _)| *t)
                                                    .unwrap_or(tick),
                                            ),
                                        ),
                                        value: value.as_int() as u16,
                                    });
                                    // MPE per-note timbre is note-attached; do not also emit
                                    // it as a track controller event.
                                    continue;
                                }
                                controllers.push(MidiControllerData {
                                    sample: ticks_to_samples(tick),
                                    controller: controller_u8,
                                    value: value.as_int(),
                                    channel: channel_u8,
                                });
                            }
                            midly::MidiMessage::PitchBend { bend } => {
                                if let Some((active_pitch, expr)) =
                                    active_mpe_by_channel[channel_u8 as usize].as_mut()
                                {
                                    expr.pitch_bend.points.push(MpeExpressionPoint {
                                        sample_offset: ticks_to_samples(tick).saturating_sub(
                                            ticks_to_samples(
                                                active_notes
                                                    .get(&(channel_u8, *active_pitch))
                                                    .and_then(|v| v.last())
                                                    .map(|(t, _)| *t)
                                                    .unwrap_or(tick),
                                            ),
                                        ),
                                        // midly returns pitch bend as a signed offset around 8192.
                                        value: (bend.as_int() + 8192).clamp(0, 16383) as u16,
                                    });
                                    // MPE per-note pitch bend is note-attached; do not also emit
                                    // it as a passthrough event.
                                    continue;
                                }
                                let mut data = Vec::with_capacity(3);
                                if (LiveEvent::Midi { channel, message })
                                    .write(&mut data)
                                    .is_ok()
                                {
                                    passthrough_events.push((ticks_to_samples(tick) as u64, data));
                                }
                            }
                            midly::MidiMessage::ChannelAftertouch { vel } => {
                                if let Some((active_pitch, expr)) =
                                    active_mpe_by_channel[channel_u8 as usize].as_mut()
                                {
                                    expr.pressure.points.push(MpeExpressionPoint {
                                        sample_offset: ticks_to_samples(tick).saturating_sub(
                                            ticks_to_samples(
                                                active_notes
                                                    .get(&(channel_u8, *active_pitch))
                                                    .and_then(|v| v.last())
                                                    .map(|(t, _)| *t)
                                                    .unwrap_or(tick),
                                            ),
                                        ),
                                        value: vel.as_int() as u16,
                                    });
                                    // MPE per-note pressure is note-attached; do not also emit it
                                    // as a passthrough event.
                                    continue;
                                }
                                let mut data = Vec::with_capacity(3);
                                if (LiveEvent::Midi { channel, message })
                                    .write(&mut data)
                                    .is_ok()
                                {
                                    passthrough_events.push((ticks_to_samples(tick) as u64, data));
                                }
                            }
                            _ => {
                                let mut data = Vec::with_capacity(3);
                                if (LiveEvent::Midi { channel, message })
                                    .write(&mut data)
                                    .is_ok()
                                {
                                    passthrough_events.push((ticks_to_samples(tick) as u64, data));
                                }
                            }
                        }
                    }
                    TrackEventKind::SysEx(payload) => {
                        let mut data = Vec::with_capacity(payload.len() + 2);
                        data.push(0xF0);
                        data.extend_from_slice(payload);
                        if data.last().copied() != Some(0xF7) {
                            data.push(0xF7);
                        }
                        passthrough_events.push((ticks_to_samples(tick) as u64, data));
                    }
                    TrackEventKind::Escape(payload) => {
                        let mut data = Vec::with_capacity(payload.len() + 1);
                        data.push(0xF7);
                        data.extend_from_slice(payload);
                        passthrough_events.push((ticks_to_samples(tick) as u64, data));
                    }
                    _ => {}
                }
            }
        }

        for ((channel, pitch), starts) in active_notes {
            for (start_tick, velocity) in starts {
                let start_sample = ticks_to_samples(start_tick);
                let end_sample = ticks_to_samples(start_tick.saturating_add(ppq / 8));
                let mpe = active_mpe_by_channel[channel as usize]
                    .take()
                    .filter(|(active_pitch, _)| *active_pitch == pitch)
                    .map(|(_, mpe)| mpe)
                    .unwrap_or_default();
                notes.push(MidiNoteData {
                    start_sample,
                    length_samples: end_sample.saturating_sub(start_sample).max(1),
                    pitch,
                    velocity,
                    channel,
                    mpe,
                });
            }
        }

        notes.sort_by_key(|n| (n.start_sample, n.pitch));
        controllers.sort_by_key(|c| (c.sample, c.controller));
        passthrough_events.sort_by_key(|(sample, _)| *sample);

        let min_sample = notes
            .iter()
            .map(|n| n.start_sample)
            .chain(controllers.iter().map(|c| c.sample))
            .chain(passthrough_events.iter().map(|(s, _)| *s as usize))
            .min()
            .unwrap_or(0);
        if min_sample >= clip_start && clip_start > 0 {
            for note in &mut notes {
                note.start_sample = note.start_sample.saturating_sub(clip_start);
            }
            for ctrl in &mut controllers {
                ctrl.sample = ctrl.sample.saturating_sub(clip_start);
            }
            for (sample, _) in &mut passthrough_events {
                *sample = sample.saturating_sub(clip_start as u64);
            }
        }

        Ok((notes, controllers, passthrough_events))
    }

    pub(crate) fn midi_events_from_notes_and_controllers(
        notes: &[MidiNoteData],
        controllers: &[MidiControllerData],
    ) -> Vec<(u64, Vec<u8>)> {
        let mut events: Vec<(u64, u8, Vec<u8>)> = Vec::new();
        for note in notes {
            let channel = note.channel.min(15);
            let pitch = note.pitch.min(127);
            let velocity = note.velocity.min(127);
            let start = note.start_sample as u64;
            let end = note.start_sample.saturating_add(note.length_samples).max(1) as u64;
            events.push((start, 2, vec![0x90 | channel, pitch, velocity]));
            events.push((end, 0, vec![0x80 | channel, pitch, 64]));
            for point in &note.mpe.pitch_bend.points {
                let sample = note
                    .start_sample
                    .saturating_add(point.sample_offset)
                    .min(end as usize) as u64;
                let value = point.value.min(16383);
                let lsb = (value & 0x7F) as u8;
                let msb = ((value >> 7) & 0x7F) as u8;
                events.push((sample, 1, vec![0xE0 | channel, lsb, msb]));
            }
            for point in &note.mpe.pressure.points {
                let sample = note
                    .start_sample
                    .saturating_add(point.sample_offset)
                    .min(end as usize) as u64;
                events.push((
                    sample,
                    1,
                    vec![0xD0 | channel, (point.value.min(127)) as u8],
                ));
            }
            for point in &note.mpe.timbre.points {
                let sample = note
                    .start_sample
                    .saturating_add(point.sample_offset)
                    .min(end as usize) as u64;
                events.push((
                    sample,
                    1,
                    vec![0xB0 | channel, 74, (point.value.min(127)) as u8],
                ));
            }
        }
        for ctrl in controllers {
            let channel = ctrl.channel.min(15);
            let controller = ctrl.controller.min(127);
            let value = ctrl.value.min(127);
            events.push((
                ctrl.sample as u64,
                1,
                vec![0xB0 | channel, controller, value],
            ));
        }
        events.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        events
            .into_iter()
            .map(|(sample, _, data)| (sample, data))
            .collect()
    }

    pub(crate) fn apply_midi_edit_action(&mut self, action: &Action) -> Result<(), String> {
        let (track_name, clip_index) = match action {
            Action::ModifyMidiNotes {
                track_name,
                clip_index,
                ..
            }
            | Action::InsertMidiNotes {
                track_name,
                clip_index,
                ..
            }
            | Action::DeleteMidiNotes {
                track_name,
                clip_index,
                ..
            }
            | Action::ModifyMidiControllers {
                track_name,
                clip_index,
                ..
            }
            | Action::InsertMidiControllers {
                track_name,
                clip_index,
                ..
            }
            | Action::DeleteMidiControllers {
                track_name,
                clip_index,
                ..
            }
            | Action::SetMidiSysExEvents {
                track_name,
                clip_index,
                ..
            } => (track_name, *clip_index),
            _ => return Ok(()),
        };

        let track_handle = self
            .state
            .lock()
            .tracks
            .get(track_name)
            .cloned()
            .ok_or_else(|| format!("Track not found: {track_name}"))?;
        let (clip_name, clip_path, sample_rate, clip_start) = {
            let track = track_handle.lock();
            if clip_index >= track.midi.clips().len() {
                return Err(format!(
                    "Invalid MIDI clip index {clip_index} for '{track_name}'"
                ));
            }
            let Some(clip) = track.midi.clips().get(clip_index).cloned() else {
                return Err(format!(
                    "Invalid MIDI clip index {clip_index} for '{track_name}'"
                ));
            };
            let clip_name = clip.name.clone();
            let clip_path = track.resolve_clip_path(&clip_name);
            (clip_name, clip_path, track.sample_rate, clip.start)
        };

        let (mut notes, mut controllers, mut passthrough_events) =
            Self::parse_midi_clip_for_edit(&clip_path, sample_rate, clip_start)?;

        match action {
            Action::ModifyMidiNotes {
                note_indices,
                new_notes,
                ..
            } => {
                for (idx, new_note) in note_indices.iter().zip(new_notes.iter()) {
                    if let Some(note) = notes.get_mut(*idx) {
                        *note = new_note.clone();
                    }
                }
            }
            Action::DeleteMidiNotes { note_indices, .. } => {
                let mut indices = note_indices.clone();
                indices.sort_unstable();
                indices.dedup();
                for idx in indices.into_iter().rev() {
                    if idx < notes.len() {
                        notes.remove(idx);
                    }
                }
            }
            Action::InsertMidiNotes {
                notes: inserted, ..
            } => {
                let mut sorted = inserted.clone();
                sorted.sort_unstable_by_key(|(idx, _)| *idx);
                for (idx, note) in sorted {
                    let at = idx.min(notes.len());
                    notes.insert(at, note);
                }
            }
            Action::ModifyMidiControllers {
                controller_indices,
                new_controllers,
                ..
            } => {
                for (idx, new_ctrl) in controller_indices.iter().zip(new_controllers.iter()) {
                    if let Some(ctrl) = controllers.get_mut(*idx) {
                        *ctrl = new_ctrl.clone();
                    }
                }
            }
            Action::DeleteMidiControllers {
                controller_indices, ..
            } => {
                let mut indices = controller_indices.clone();
                indices.sort_unstable();
                indices.dedup();
                for idx in indices.into_iter().rev() {
                    if idx < controllers.len() {
                        controllers.remove(idx);
                    }
                }
            }
            Action::InsertMidiControllers {
                controllers: inserted,
                ..
            } => {
                let mut sorted = inserted.clone();
                sorted.sort_unstable_by_key(|(idx, _)| *idx);
                for (idx, ctrl) in sorted {
                    let at = idx.min(controllers.len());
                    controllers.insert(at, ctrl);
                }
            }
            Action::SetMidiSysExEvents {
                new_sysex_events, ..
            } => {
                passthrough_events
                    .retain(|(_, data)| !matches!(data.first(), Some(0xF0) | Some(0xF7)));
                passthrough_events.extend(
                    new_sysex_events
                        .iter()
                        .map(|ev| (ev.sample as u64, ev.data.clone())),
                );
            }
            _ => {}
        }

        notes.sort_by_key(|n| (n.start_sample, n.pitch));
        controllers.sort_by_key(|c| (c.sample, c.controller));
        passthrough_events.sort_by_key(|(sample, _)| *sample);
        let mut events = Self::midi_events_from_notes_and_controllers(&notes, &controllers);
        events.extend(passthrough_events);
        events.sort_by_key(|(sample, _)| *sample);
        Self::write_midi_file(&clip_path, sample_rate.max(1.0) as u32, &events)?;
        let mut track = track_handle.lock();
        track.invalidate_midi_clip_cache(&clip_name);
        track.preload_midi_clip_cache();
        Ok(())
    }

    pub(crate) fn midi_hw_in_device(track: &str) -> Option<&str> {
        track.strip_prefix("midi:hw:in:")
    }

    pub(crate) fn midi_hw_out_device(track: &str) -> Option<&str> {
        track.strip_prefix("midi:hw:out:")
    }

    pub(crate) fn midi_binding_matches(
        a: &crate::message::MidiLearnBinding,
        b: &crate::message::MidiLearnBinding,
    ) -> bool {
        if a.channel != b.channel || a.cc != b.cc {
            return false;
        }
        match (&a.device, &b.device) {
            (Some(ad), Some(bd)) => ad == bd,
            _ => true,
        }
    }

    pub(crate) fn midi_learn_slot_conflicts(
        &self,
        binding: &crate::message::MidiLearnBinding,
        ignore: Option<MidiLearnSlot>,
    ) -> Vec<String> {
        let mut conflicts = Vec::<String>::new();
        let state = self.state_snapshot.load_full();
        let mut push_conflict = |slot: MidiLearnSlot, label: String| {
            if ignore.as_ref().is_some_and(|i| i == &slot) {
                return;
            }
            conflicts.push(label);
        };
        let check_global =
            |current: &Option<crate::message::MidiLearnBinding>,
             target: crate::message::GlobalMidiLearnTarget,
             label: &str,
             push_conflict: &mut dyn FnMut(MidiLearnSlot, String)| {
                if let Some(existing) = current
                    && Self::midi_binding_matches(binding, existing)
                {
                    push_conflict(MidiLearnSlot::Global(target), format!("Global {label}"));
                }
            };
        check_global(
            &self.midi_learn.global_midi_learn_play_pause,
            crate::message::GlobalMidiLearnTarget::PlayPause,
            "PlayPause",
            &mut push_conflict,
        );
        check_global(
            &self.midi_learn.global_midi_learn_stop,
            crate::message::GlobalMidiLearnTarget::Stop,
            "Stop",
            &mut push_conflict,
        );
        check_global(
            &self.midi_learn.global_midi_learn_record_toggle,
            crate::message::GlobalMidiLearnTarget::RecordToggle,
            "RecordToggle",
            &mut push_conflict,
        );
        for (track_name, track) in state.tracks.iter() {
            let t = track.lock();
            let mut check_track = |current: &Option<crate::message::MidiLearnBinding>,
                                   target: crate::message::TrackMidiLearnTarget,
                                   label: &str| {
                if let Some(existing) = current
                    && Self::midi_binding_matches(binding, existing)
                {
                    push_conflict(
                        MidiLearnSlot::Track(track_name.clone(), target),
                        format!("{track_name} {label}"),
                    );
                }
            };
            check_track(
                &t.midi_learn.volume,
                crate::message::TrackMidiLearnTarget::Volume,
                "Volume",
            );
            check_track(
                &t.midi_learn.balance,
                crate::message::TrackMidiLearnTarget::Balance,
                "Balance",
            );
            check_track(
                &t.midi_learn.mute,
                crate::message::TrackMidiLearnTarget::Mute,
                "Mute",
            );
            check_track(
                &t.midi_learn.solo,
                crate::message::TrackMidiLearnTarget::Solo,
                "Solo",
            );
            check_track(
                &t.midi_learn.arm,
                crate::message::TrackMidiLearnTarget::Arm,
                "Arm",
            );
            check_track(
                &t.midi_learn.input_monitor,
                crate::message::TrackMidiLearnTarget::InputMonitor,
                "InputMonitor",
            );
            check_track(
                &t.midi_learn.disk_monitor,
                crate::message::TrackMidiLearnTarget::DiskMonitor,
                "DiskMonitor",
            );
        }
        for (key, existing) in &self.midi_learn.session_midi_learn_slots {
            if Self::midi_binding_matches(binding, existing) {
                push_conflict(
                    MidiLearnSlot::Session(crate::message::SessionMidiLearnTarget::Slot {
                        track_name: key.0.clone(),
                        scene_index: key.1,
                    }),
                    format!("{} Slot {}", key.0, key.1 + 1),
                );
            }
        }
        for (scene_index, existing) in &self.midi_learn.session_midi_learn_scenes {
            if Self::midi_binding_matches(binding, existing) {
                push_conflict(
                    MidiLearnSlot::Session(crate::message::SessionMidiLearnTarget::Scene(
                        *scene_index,
                    )),
                    format!("Scene {}", scene_index + 1),
                );
            }
        }
        for (track_name, existing) in &self.midi_learn.session_midi_learn_stop_track {
            if Self::midi_binding_matches(binding, existing) {
                push_conflict(
                    MidiLearnSlot::Session(crate::message::SessionMidiLearnTarget::StopTrack(
                        track_name.clone(),
                    )),
                    format!("{track_name} Stop"),
                );
            }
        }
        if let Some(existing) = self.midi_learn.session_midi_learn_stop_all.as_ref()
            && Self::midi_binding_matches(binding, existing)
        {
            push_conflict(
                MidiLearnSlot::Session(crate::message::SessionMidiLearnTarget::StopAll),
                "Stop All Clips".to_string(),
            );
        }
        conflicts
    }

    pub(crate) fn queue_midi_timecode_events(&mut self, events: Vec<MidiEvent>) {
        if events.is_empty() {
            return;
        }
        if self.hw_worker.is_some() {
            let devices: std::collections::HashSet<String> = self
                .hw_midi
                .midi_hw_out_routes
                .iter()
                .map(|route| route.device.clone())
                .collect();
            if let Some(service) = &self.hw_midi.service {
                let mut batch = Vec::new();
                for event in events {
                    for device in &devices {
                        batch.push(HwMidiEvent {
                            device: device.clone(),
                            event: event.clone(),
                        });
                    }
                }
                if !batch.is_empty() {
                    service.immediate(batch);
                }
                return;
            }
            for event in events {
                for device in &devices {
                    self.hw_midi
                        .pending_hw_midi_out_events_by_device
                        .push(HwMidiEvent {
                            device: device.clone(),
                            event: event.clone(),
                        });
                }
            }
        } else {
            self.hw_midi.pending_hw_midi_out_events.extend(events);
        }
    }

    pub(crate) fn reset_midi_timecode_output(&mut self, send_full_frame: bool) {
        if !self.hw_midi.timecode_output_enabled {
            return;
        }
        let position = self.transport.transport_sample;
        if let Some(generator) = self.hw_midi.timecode_output_generator.as_mut() {
            let position = generator.reset(position);
            if send_full_frame {
                let event = generator.full_frame(position);
                self.queue_midi_timecode_events(vec![event]);
            }
        }
    }

    pub(crate) fn generate_midi_timecode_cycle(&mut self) -> Vec<MidiEvent> {
        if !self.hw_midi.timecode_output_enabled || !self.transport.transport_running {
            return vec![];
        }
        let position = self.transport.transport_sample;
        let frames = self.current_cycle_samples();
        self.hw_midi
            .timecode_output_generator
            .as_mut()
            .map(|generator| generator.generate(position, frames))
            .unwrap_or_default()
    }

    pub(crate) fn invalidate_master(&mut self) {
        if self.hw_midi.master.take().is_some()
            && let Some(service) = &self.hw_midi.service
        {
            service.configure(None, 0);
        }
    }

    pub(crate) fn reset_midi_clock_output(&mut self) {
        self.invalidate_master();
        if let Some(generator) = self.hw_midi.midi_clock_output_generator.as_mut() {
            generator.reset();
        }
    }

    pub(crate) fn send_midi_clock_transport(&mut self, status: u8) {
        if self.hw_midi.midi_clock_output_enabled {
            self.queue_midi_timecode_events(vec![MidiEvent::new(0, vec![status])]);
        }
    }

    pub(crate) fn send_midi_clock_song_position(&mut self) {
        if !self.hw_midi.midi_clock_output_enabled {
            return;
        }
        let position = self.transport.transport_sample;
        let event = self
            .hw_midi
            .midi_clock_output_generator
            .as_ref()
            .map(|generator| {
                generator.song_position(
                    position,
                    &self.transport.tempo_points,
                    self.transport.tempo_bpm,
                )
            });
        if let Some(event) = event {
            self.queue_midi_timecode_events(vec![event]);
        }
    }

    pub(crate) fn start_midi_clock_output(&mut self) {
        if !self.hw_midi.midi_clock_output_enabled {
            return;
        }
        self.send_midi_clock_song_position();
        let status = if self.transport.transport_sample == 0 {
            0xFA
        } else {
            0xFB
        };
        self.send_midi_clock_transport(status);
        self.reset_midi_clock_output();
    }

    pub(crate) fn generate_midi_clock_cycle(&mut self) -> Vec<MidiEvent> {
        if !self.hw_midi.midi_clock_output_enabled || !self.transport.transport_running {
            return vec![];
        }
        let position = self.transport.transport_sample;
        let frames = self.current_cycle_samples();
        let tempo_points = self.transport.tempo_points.clone();
        let fallback_bpm = self.transport.tempo_bpm;
        self.hw_midi
            .midi_clock_output_generator
            .as_mut()
            .map(|generator| generator.generate(position, frames, &tempo_points, fallback_bpm))
            .unwrap_or_default()
    }

    pub(crate) async fn handle_midi_sync_events(&mut self, events: &[HwMidiEvent]) {
        self.handle_timed_sync_events(events, std::time::Instant::now())
            .await;
    }
    pub(crate) async fn handle_timed_sync_events(
        &mut self,
        events: &[HwMidiEvent],
        now: std::time::Instant,
    ) {
        for event in events {
            let timecode = if self.hw_midi.timecode_enabled {
                self.hw_midi
                    .timecode_decoders
                    .entry(event.device.clone())
                    .or_default()
                    .feed(&event.event.data)
            } else {
                None
            };
            if let Some(message) = timecode {
                self.handle_midi_timecode_message(&event.device, message, now)
                    .await;
            }

            let clock = if self.hw_midi.midi_clock_input_enabled {
                self.hw_midi
                    .midi_clock_receivers
                    .entry(event.device.clone())
                    .or_default()
                    .feed(&event.event.data, now)
            } else {
                None
            };
            if let Some(input) = clock {
                self.handle_midi_clock_input(&event.device, input, now)
                    .await;
            }
        }
    }

    async fn handle_midi_clock_input(
        &mut self,
        device: &str,
        input: crate::midi::clock::InputEvent,
        now: std::time::Instant,
    ) {
        if self
            .hw_midi
            .midi_clock_active_device
            .as_ref()
            .is_some_and(|active| active != device)
        {
            return;
        }
        self.hw_midi.midi_clock_active_device = Some(device.to_string());
        match input {
            crate::midi::clock::InputEvent::Start => {
                self.hw_midi.midi_clock_started_at = Some(now);
                if !self.hw_midi.midi_clock_position_pending {
                    self.handle_transport_position(Action::TransportPosition(0))
                        .await;
                }
                self.hw_midi.midi_clock_position_pending = false;
                if !self.transport.transport_running {
                    self.handle_play(Action::Play).await;
                }
            }
            crate::midi::clock::InputEvent::Continue => {
                self.hw_midi.midi_clock_started_at = Some(now);
                self.hw_midi.midi_clock_position_pending = false;
                if !self.transport.transport_running {
                    self.handle_play(Action::Play).await;
                }
            }
            crate::midi::clock::InputEvent::Stop => {
                self.hw_midi.midi_clock_started_at = None;
                if self.transport.playing || self.transport.transport_running {
                    self.handle_stop(Action::Stop).await;
                }
            }
            crate::midi::clock::InputEvent::SongPosition(beats) => {
                if self.transport.transport_running {
                    return;
                }
                let sample = if let Some(bpm) = self.transport.external_tempo_bpm {
                    (f64::from(beats) * self.sample_rate() * 60.0 / (bpm * 4.0)).round() as usize
                } else {
                    crate::midi::clock::song_position_sample(
                        self.sample_rate(),
                        &self.transport.tempo_points,
                        self.transport.tempo_bpm,
                        beats,
                    )
                };
                self.handle_transport_position(Action::TransportPosition(sample))
                    .await;
                self.notify_clients(Ok(Action::TransportPosition(sample)))
                    .await;
                self.hw_midi.midi_clock_position_pending = true;
            }
            crate::midi::clock::InputEvent::Clock { bpm, .. } => {
                if let Some(bpm) = bpm.filter(|bpm| bpm.is_finite() && *bpm > 0.0)
                    && self.transport.external_tempo_bpm != Some(bpm)
                {
                    self.transport.external_tempo_bpm = Some(bpm);
                    self.transport.tempo_bpm = bpm;
                    if self.hw_midi.midi_clock_output_enabled {
                        self.update_hardware_master();
                    }
                    self.bump_prepare_generation();
                    self.publish_transport_snapshot();
                    self.notify_clients(Ok(Action::SetTempo(bpm))).await;
                }
            }
        }
    }

    async fn handle_midi_timecode_message(
        &mut self,
        device: &str,
        message: crate::midi::mtc::TimecodeMessage,
        now: std::time::Instant,
    ) {
        if self
            .hw_midi
            .timecode_active_device
            .as_ref()
            .is_some_and(|active| active != device)
        {
            return;
        }
        let started = self.hw_midi.timecode_active_device.is_none();
        self.hw_midi.timecode_active_device = Some(device.to_string());
        self.hw_midi.timecode_last_received = Some(now);
        self.hw_midi.timecode_running = message.running;

        let sample = ((message.position_seconds() - self.hw_midi.timecode_offset_seconds).max(0.0)
            * self.sample_rate())
        .round()
        .clamp(0.0, usize::MAX as f64) as usize;
        if !message.running {
            let resume_after_clock_start = self.transport.transport_running
                && self.hw_midi.midi_clock_started_at.is_some_and(|started| {
                    now.saturating_duration_since(started) <= std::time::Duration::from_millis(100)
                });
            self.hw_midi.midi_clock_started_at = None;
            if resume_after_clock_start {
                self.handle_transport_position(Action::TransportPosition(sample))
                    .await;
                self.notify_clients(Ok(Action::TransportPosition(sample)))
                    .await;
                self.hw_midi.midi_clock_position_pending = false;
                return;
            }
            if self.transport.playing || self.transport.transport_running {
                self.handle_stop(Action::Stop).await;
            }
            self.handle_transport_position(Action::TransportPosition(sample))
                .await;
            self.notify_clients(Ok(Action::TransportPosition(sample)))
                .await;
            self.hw_midi.midi_clock_position_pending = true;
            return;
        }
        if started || !self.transport.transport_running {
            self.handle_transport_position(Action::TransportPosition(sample))
                .await;
            if !self.transport.transport_running {
                self.handle_play(Action::Play).await;
            }
            return;
        }

        let drift = sample.abs_diff(self.audible_transport_sample());
        if drift <= self.current_cycle_samples().max(1) {
            return;
        }
        if drift > (self.sample_rate() / 4.0) as usize {
            self.handle_transport_position(Action::TransportPosition(sample))
                .await;
        } else {
            self.correct_external_transport_position(sample);
        }
    }

    pub(crate) async fn handle_incoming_hw_cc(
        &mut self,
        device: &str,
        channel: u8,
        cc: u8,
        value: u8,
    ) {
        let gate_key = (device.to_string(), channel, cc);
        let high = value >= 64;
        let prev_high = self
            .midi_learn
            .midi_cc_gate
            .get(&gate_key)
            .copied()
            .unwrap_or(false);
        self.midi_learn.midi_cc_gate.insert(gate_key, high);
        let rising = high && !prev_high;

        if let Some((track_name, target, armed_device)) = self.midi_learn.pending_midi_learn.clone()
        {
            let binding = crate::message::MidiLearnBinding {
                device: armed_device.or(Some(device.to_string())),
                channel,
                cc,
            };
            let conflicts = self.midi_learn_slot_conflicts(
                &binding,
                Some(MidiLearnSlot::Track(track_name.clone(), target)),
            );
            if !conflicts.is_empty() {
                self.midi_learn.pending_midi_learn = None;
                self.notify_clients(Err(format!(
                    "MIDI learn conflict for '{}' {:?}: {}",
                    track_name,
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return;
            }
            if let Some(track) = self.state_snapshot.load_full().tracks.get(&track_name) {
                match target {
                    crate::message::TrackMidiLearnTarget::Volume => {
                        track.lock().midi_learn.volume = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::Balance => {
                        track.lock().midi_learn.balance = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::Mute => {
                        track.lock().midi_learn.mute = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::Solo => {
                        track.lock().midi_learn.solo = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::Arm => {
                        track.lock().midi_learn.arm = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::InputMonitor => {
                        track.lock().midi_learn.input_monitor = Some(binding.clone());
                    }
                    crate::message::TrackMidiLearnTarget::DiskMonitor => {
                        track.lock().midi_learn.disk_monitor = Some(binding.clone());
                    }
                }
                self.midi_learn.pending_midi_learn = None;
                self.notify_clients(Ok(Action::TrackSetMidiLearnBinding {
                    track_name: track_name.clone(),
                    target,
                    binding: Some(binding),
                }))
                .await;
            } else {
                self.midi_learn.pending_midi_learn = None;
            }
        }
        if let Some(target) = self.midi_learn.pending_global_midi_learn.take() {
            let binding = crate::message::MidiLearnBinding {
                device: Some(device.to_string()),
                channel,
                cc,
            };
            let conflicts =
                self.midi_learn_slot_conflicts(&binding, Some(MidiLearnSlot::Global(target)));
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "Global MIDI learn conflict for {:?}: {}",
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return;
            }
            match target {
                crate::message::GlobalMidiLearnTarget::PlayPause => {
                    self.midi_learn.global_midi_learn_play_pause = Some(binding.clone());
                }
                crate::message::GlobalMidiLearnTarget::Stop => {
                    self.midi_learn.global_midi_learn_stop = Some(binding.clone());
                }
                crate::message::GlobalMidiLearnTarget::RecordToggle => {
                    self.midi_learn.global_midi_learn_record_toggle = Some(binding.clone());
                }
            }
            self.notify_clients(Ok(Action::SetGlobalMidiLearnBinding {
                target,
                binding: Some(binding),
            }))
            .await;
        }
        if let Some(target) = self.midi_learn.pending_session_midi_learn.take() {
            let binding = crate::message::MidiLearnBinding {
                device: Some(device.to_string()),
                channel,
                cc,
            };
            let conflicts = self
                .midi_learn_slot_conflicts(&binding, Some(MidiLearnSlot::Session(target.clone())));
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "Session MIDI learn conflict for {:?}: {}",
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return;
            }
            match target {
                crate::message::SessionMidiLearnTarget::Slot {
                    ref track_name,
                    scene_index,
                } => {
                    self.midi_learn
                        .session_midi_learn_slots
                        .insert((track_name.clone(), scene_index), binding.clone());
                }
                crate::message::SessionMidiLearnTarget::Scene(scene_index) => {
                    self.midi_learn
                        .session_midi_learn_scenes
                        .insert(scene_index, binding.clone());
                }
                crate::message::SessionMidiLearnTarget::StopTrack(ref track_name) => {
                    self.midi_learn
                        .session_midi_learn_stop_track
                        .insert(track_name.clone(), binding.clone());
                }
                crate::message::SessionMidiLearnTarget::StopAll => {
                    self.midi_learn.session_midi_learn_stop_all = Some(binding.clone());
                }
            }
            self.notify_clients(Ok(Action::SetSessionMidiLearnBinding {
                target,
                binding: Some(binding),
            }))
            .await;
        }

        let mut mapped_actions = Vec::<Action>::new();
        let mut monitor_sets = Vec::<(String, crate::track::TrackMonitorKind, bool)>::new();
        let state = self.state_snapshot.load_full();
        for (track_name, track) in state.tracks.iter() {
            let t = track.lock();
            if let Some(binding) = t.midi_learn.volume.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let level = -90.0 + (value as f32 / 127.0) * 110.0;
                    mapped_actions.push(Action::TrackLevel(track_name.clone(), level));
                }
            }
            if let Some(binding) = t.midi_learn.balance.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let balance = (value as f32 / 127.0) * 2.0 - 1.0;
                    mapped_actions.push(Action::TrackBalance(track_name.clone(), balance));
                }
            }
            if let Some(binding) = t.midi_learn.mute.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.muted() != wanted {
                        mapped_actions.push(Action::TrackToggleMute(track_name.clone()));
                    }
                }
            }
            if let Some(binding) = t.midi_learn.solo.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.soloed() != wanted {
                        mapped_actions.push(Action::TrackToggleSolo(track_name.clone()));
                    }
                }
            }
            if let Some(binding) = t.midi_learn.arm.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.armed() != wanted {
                        mapped_actions.push(Action::TrackToggleArm(track_name.clone()));
                    }
                }
            }
            if let Some(binding) = t.midi_learn.input_monitor.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.input_monitor().iter().any(|&monitor| monitor != wanted) {
                        monitor_sets.push((
                            track_name.clone(),
                            crate::track::TrackMonitorKind::Input,
                            wanted,
                        ));
                    }
                }
            }
            if let Some(binding) = t.midi_learn.disk_monitor.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    let wanted = value >= 64;
                    if t.disk_monitor().iter().any(|&monitor| monitor != wanted) {
                        monitor_sets.push((
                            track_name.clone(),
                            crate::track::TrackMonitorKind::Disk,
                            wanted,
                        ));
                    }
                }
            }
        }
        let device_matches =
            |binding: &crate::message::MidiLearnBinding| binding.device.as_deref() == Some(device);
        let mut mapped_global_actions = Vec::<Action>::new();
        let mut triggered_session_learns = Vec::<Event>::new();
        if let Some(binding) = self.midi_learn.global_midi_learn_play_pause.as_ref()
            && device_matches(binding)
            && binding.channel == channel
            && binding.cc == cc
            && rising
        {
            mapped_global_actions.push(if self.transport.playing {
                Action::Stop
            } else {
                Action::Play
            });
        }
        if let Some(binding) = self.midi_learn.global_midi_learn_stop.as_ref()
            && device_matches(binding)
            && binding.channel == channel
            && binding.cc == cc
            && rising
            && self.transport.playing
        {
            mapped_global_actions.push(Action::Stop);
        }
        if let Some(binding) = self.midi_learn.global_midi_learn_record_toggle.as_ref()
            && device_matches(binding)
            && binding.channel == channel
            && binding.cc == cc
            && rising
        {
            mapped_global_actions.push(Action::SetRecordEnabled(!self.recording.record_enabled));
        }
        if rising {
            for (key, binding) in &self.midi_learn.session_midi_learn_slots {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    triggered_session_learns.push(Event::SessionMidiLearnTriggered {
                        target: crate::message::SessionMidiLearnTarget::Slot {
                            track_name: key.0.clone(),
                            scene_index: key.1,
                        },
                    });
                }
            }
            for (scene_index, binding) in &self.midi_learn.session_midi_learn_scenes {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    triggered_session_learns.push(Event::SessionMidiLearnTriggered {
                        target: crate::message::SessionMidiLearnTarget::Scene(*scene_index),
                    });
                }
            }
            for (track_name, binding) in &self.midi_learn.session_midi_learn_stop_track {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    triggered_session_learns.push(Event::SessionMidiLearnTriggered {
                        target: crate::message::SessionMidiLearnTarget::StopTrack(
                            track_name.clone(),
                        ),
                    });
                }
            }
            if let Some(binding) = self.midi_learn.session_midi_learn_stop_all.as_ref() {
                let device_matches = binding.device.as_ref().is_none_or(|d| d.as_str() == device);
                if device_matches && binding.channel == channel && binding.cc == cc {
                    triggered_session_learns.push(Event::SessionMidiLearnTriggered {
                        target: crate::message::SessionMidiLearnTarget::StopAll,
                    });
                }
            }
        }
        let state = self.state_snapshot.load_full();
        for (track_name, kind, wanted) in monitor_sets {
            if let Some(track) = state.tracks.get(&track_name) {
                let changed_lanes = track.lock().set_all_monitors(kind, wanted);
                for lane in changed_lanes {
                    let action = match kind {
                        crate::track::TrackMonitorKind::Input => Action::TrackToggleInputMonitor {
                            track_name: track_name.clone(),
                            lane,
                        },
                        crate::track::TrackMonitorKind::Disk => Action::TrackToggleDiskMonitor {
                            track_name: track_name.clone(),
                            lane,
                        },
                        crate::track::TrackMonitorKind::MidiInput => {
                            Action::TrackToggleMidiInputMonitor {
                                track_name: track_name.clone(),
                                lane,
                            }
                        }
                        crate::track::TrackMonitorKind::MidiDisk => {
                            Action::TrackToggleMidiDiskMonitor {
                                track_name: track_name.clone(),
                                lane,
                            }
                        }
                    };
                    self.notify_clients(Ok(action)).await;
                }
            }
        }
        let state = self.state_snapshot.load_full();
        for action in mapped_actions {
            match action {
                Action::TrackLevel(ref track_name, level) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().set_level(level);
                        self.notify_clients(Ok(Action::TrackLevel(track_name.clone(), level)))
                            .await;
                    }
                }
                Action::TrackBalance(ref track_name, balance) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().set_balance(balance);
                        self.notify_clients(Ok(Action::TrackBalance(track_name.clone(), balance)))
                            .await;
                    }
                }
                Action::TrackToggleMute(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().mute();
                        self.notify_clients(Ok(Action::TrackToggleMute(track_name.clone())))
                            .await;
                    }
                }
                Action::TrackTogglePhase(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().invert_phase();
                        self.notify_clients(Ok(Action::TrackTogglePhase(track_name.clone())))
                            .await;
                    }
                }
                Action::TrackToggleSolo(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().solo();
                        self.notify_clients(Ok(Action::TrackToggleSolo(track_name.clone())))
                            .await;
                    }
                }
                Action::TrackToggleMaster(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        let can_toggle = {
                            let t = track.lock();
                            t.is_master() || (!t.is_folder && t.parent_track.is_none())
                        };
                        if can_toggle {
                            track.lock().toggle_master();
                            self.notify_clients(Ok(Action::TrackToggleMaster(track_name.clone())))
                                .await;
                        }
                    }
                }
                Action::TrackToggleArm(ref track_name) => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().arm();
                        self.notify_clients(Ok(Action::TrackToggleArm(track_name.clone())))
                            .await;
                    }
                }
                Action::TrackToggleInputMonitor {
                    ref track_name,
                    lane,
                } => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().toggle_input_monitor(lane);
                        self.notify_clients(Ok(Action::TrackToggleInputMonitor {
                            track_name: track_name.clone(),
                            lane,
                        }))
                        .await;
                    }
                }
                Action::TrackToggleDiskMonitor {
                    ref track_name,
                    lane,
                } => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().toggle_disk_monitor(lane);
                        self.notify_clients(Ok(Action::TrackToggleDiskMonitor {
                            track_name: track_name.clone(),
                            lane,
                        }))
                        .await;
                    }
                }
                Action::TrackToggleMidiInputMonitor {
                    ref track_name,
                    lane,
                } => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().toggle_midi_input_monitor(lane);
                        self.notify_clients(Ok(Action::TrackToggleMidiInputMonitor {
                            track_name: track_name.clone(),
                            lane,
                        }))
                        .await;
                    }
                }
                Action::TrackToggleMidiDiskMonitor {
                    ref track_name,
                    lane,
                } => {
                    if let Some(track) = state.tracks.get(track_name) {
                        track.lock().toggle_midi_disk_monitor(lane);
                        self.notify_clients(Ok(Action::TrackToggleMidiDiskMonitor {
                            track_name: track_name.clone(),
                            lane,
                        }))
                        .await;
                    }
                }
                _ => {}
            }
        }
        for action in mapped_global_actions {
            self.handle_request_inner(action, false).await;
        }
        for event in triggered_session_learns {
            self.notify_event(event).await;
        }
    }

    pub(crate) async fn clear_hw_midi_output_state(&mut self, send_panic: bool) {
        self.hw_midi.pending_hw_midi_out_events.clear();
        self.hw_midi.pending_hw_midi_out_events_by_device.clear();
        {
            let state = self.state_snapshot.load_full();
            for track in state.tracks.values() {
                track.lock().take_hw_midi_out_events();
            }
        }

        let panic_events = if send_panic {
            self.note_off_events_for_all_active_tracks()
        } else {
            vec![]
        };

        if let Some(service) = &self.hw_midi.service {
            service.clear_track();
            service.immediate(panic_events);
        } else if let Some(worker) = &self.hw_worker {
            if let Err(e) = worker.tx.send(Message::ClearHWMidiOutEvents).await {
                error!("Error clearing pending HWMidiOutEvents {e}");
            }
            if !panic_events.is_empty()
                && let Err(e) = worker.tx.send(Message::HWMidiOutEvents(panic_events)).await
            {
                error!("Error sending transport restart MIDI panic events {e}");
            }
        } else if !panic_events.is_empty() {
            self.hw_midi
                .pending_hw_midi_out_events_by_device
                .extend(panic_events);
        }
    }

    pub(crate) async fn handle_request_midi_learn_mappings_report(&mut self) {
        let mut lines = Vec::<String>::new();
        let fmt_binding = |b: &crate::message::MidiLearnBinding| {
            let device = b.device.as_deref().unwrap_or("*");
            format!("{device} CH{} CC{}", b.channel + 1, b.cc)
        };
        if let Some(b) = self.midi_learn.global_midi_learn_play_pause.as_ref() {
            lines.push(format!("Global PlayPause: {}", fmt_binding(b)));
        }
        if let Some(b) = self.midi_learn.global_midi_learn_stop.as_ref() {
            lines.push(format!("Global Stop: {}", fmt_binding(b)));
        }
        if let Some(b) = self.midi_learn.global_midi_learn_record_toggle.as_ref() {
            lines.push(format!("Global RecordToggle: {}", fmt_binding(b)));
        }
        let state = self.state_snapshot.load_full();
        for (track_name, track) in state.tracks.iter() {
            let t = track.lock();
            if let Some(b) = t.midi_learn.volume.as_ref() {
                lines.push(format!("{} Volume: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.balance.as_ref() {
                lines.push(format!("{} Balance: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.mute.as_ref() {
                lines.push(format!("{} Mute: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.solo.as_ref() {
                lines.push(format!("{} Solo: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.arm.as_ref() {
                lines.push(format!("{} Arm: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.input_monitor.as_ref() {
                lines.push(format!("{} InputMonitor: {}", track_name, fmt_binding(b)));
            }
            if let Some(b) = t.midi_learn.disk_monitor.as_ref() {
                lines.push(format!("{} DiskMonitor: {}", track_name, fmt_binding(b)));
            }
        }
        for ((track_name, scene_index), binding) in &self.midi_learn.session_midi_learn_slots {
            lines.push(format!(
                "{} Slot {}: {}",
                track_name,
                scene_index + 1,
                fmt_binding(binding)
            ));
        }
        for (scene_index, binding) in &self.midi_learn.session_midi_learn_scenes {
            lines.push(format!(
                "Scene {}: {}",
                scene_index + 1,
                fmt_binding(binding)
            ));
        }
        for (track_name, binding) in &self.midi_learn.session_midi_learn_stop_track {
            lines.push(format!("{} Stop: {}", track_name, fmt_binding(binding)));
        }
        if let Some(binding) = self.midi_learn.session_midi_learn_stop_all.as_ref() {
            lines.push(format!("Stop All Clips: {}", fmt_binding(binding)));
        }
        if lines.is_empty() {
            lines.push("No MIDI learn mappings configured".to_string());
        }
        self.notify_query_reply(QueryReply::MidiLearnMappingsReport { lines })
            .await;
    }

    pub(crate) async fn handle_track_set_midi_learn_binding(&mut self, action: Action) -> bool {
        let Action::TrackSetMidiLearnBinding {
            ref track_name,
            target,
            ref binding,
        } = action
        else {
            return false;
        };

        if let Some(binding) = binding.as_ref() {
            let conflicts = self.midi_learn_slot_conflicts(
                binding,
                Some(MidiLearnSlot::Track(track_name.clone(), target)),
            );
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "MIDI learn conflict for '{}' {:?}: {}",
                    track_name,
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return true;
            }
        }
        let track = match self.track_handle_or_err(track_name) {
            Ok(track) => track,
            Err(e) => {
                self.notify_clients(Err(e)).await;
                return true;
            }
        };
        match target {
            crate::message::TrackMidiLearnTarget::Volume => {
                track.lock().midi_learn.volume = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::Balance => {
                track.lock().midi_learn.balance = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::Mute => {
                track.lock().midi_learn.mute = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::Solo => {
                track.lock().midi_learn.solo = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::Arm => {
                track.lock().midi_learn.arm = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::InputMonitor => {
                track.lock().midi_learn.input_monitor = binding.clone();
            }
            crate::message::TrackMidiLearnTarget::DiskMonitor => {
                track.lock().midi_learn.disk_monitor = binding.clone();
            }
        }

        false
    }

    pub(crate) async fn handle_set_session_midi_learn_binding(&mut self, action: Action) -> bool {
        let Action::SetSessionMidiLearnBinding {
            ref target,
            ref binding,
        } = action
        else {
            return false;
        };

        if let Some(binding) = binding.as_ref() {
            let conflicts = self
                .midi_learn_slot_conflicts(binding, Some(MidiLearnSlot::Session(target.clone())));
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "Session MIDI learn conflict for {:?}: {}",
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return true;
            }
        }
        match target {
            crate::message::SessionMidiLearnTarget::Slot {
                track_name,
                scene_index,
            } => {
                if binding.is_some() {
                    self.midi_learn
                        .session_midi_learn_slots
                        .insert((track_name.clone(), *scene_index), binding.clone().unwrap());
                } else {
                    self.midi_learn
                        .session_midi_learn_slots
                        .remove(&(track_name.clone(), *scene_index));
                }
            }
            crate::message::SessionMidiLearnTarget::Scene(scene_index) => {
                if binding.is_some() {
                    self.midi_learn
                        .session_midi_learn_scenes
                        .insert(*scene_index, binding.clone().unwrap());
                } else {
                    self.midi_learn
                        .session_midi_learn_scenes
                        .remove(scene_index);
                }
            }
            crate::message::SessionMidiLearnTarget::StopTrack(track_name) => {
                if binding.is_some() {
                    self.midi_learn
                        .session_midi_learn_stop_track
                        .insert(track_name.clone(), binding.clone().unwrap());
                } else {
                    self.midi_learn
                        .session_midi_learn_stop_track
                        .remove(track_name);
                }
            }
            crate::message::SessionMidiLearnTarget::StopAll => {
                self.midi_learn.session_midi_learn_stop_all = binding.clone();
            }
        }

        false
    }

    pub(crate) async fn handle_set_global_midi_learn_binding(&mut self, a: Action) -> bool {
        let Action::SetGlobalMidiLearnBinding {
            target,
            ref binding,
        } = a
        else {
            return false;
        };

        if let Some(binding) = binding.as_ref() {
            let conflicts =
                self.midi_learn_slot_conflicts(binding, Some(MidiLearnSlot::Global(target)));
            if !conflicts.is_empty() {
                self.notify_clients(Err(format!(
                    "Global MIDI learn conflict for {:?}: {}",
                    target,
                    conflicts.join(", ")
                )))
                .await;
                return true;
            }
        }
        match target {
            crate::message::GlobalMidiLearnTarget::PlayPause => {
                self.midi_learn.global_midi_learn_play_pause = binding.clone();
            }
            crate::message::GlobalMidiLearnTarget::Stop => {
                self.midi_learn.global_midi_learn_stop = binding.clone();
            }
            crate::message::GlobalMidiLearnTarget::RecordToggle => {
                self.midi_learn.global_midi_learn_record_toggle = binding.clone();
            }
        }

        false
    }

    pub(crate) async fn handle_clear_all_midi_learn_bindings(&mut self, a: Action) -> bool {
        let Action::ClearAllMidiLearnBindings = a else {
            return false;
        };

        self.midi_learn.pending_midi_learn = None;
        self.midi_learn.pending_global_midi_learn = None;
        self.midi_learn.pending_session_midi_learn = None;
        self.midi_learn.global_midi_learn_play_pause = None;
        self.midi_learn.global_midi_learn_stop = None;
        self.midi_learn.global_midi_learn_record_toggle = None;
        self.midi_learn.session_midi_learn_slots.clear();
        self.midi_learn.session_midi_learn_scenes.clear();
        self.midi_learn.session_midi_learn_stop_track.clear();
        self.midi_learn.session_midi_learn_stop_all = None;
        self.midi_learn.midi_cc_gate.clear();
        for track in self.state_snapshot.load_full().tracks.values() {
            let mut t = track.lock();
            t.midi_learn.volume = None;
            t.midi_learn.balance = None;
            t.midi_learn.mute = None;
            t.midi_learn.solo = None;
            t.midi_learn.arm = None;
            t.midi_learn.input_monitor = None;
            t.midi_learn.disk_monitor = None;
        }

        false
    }

    pub(crate) async fn handle_panic(&mut self, a: Action) -> bool {
        let Action::Panic = a else {
            return false;
        };

        let panic_events = self.panic_events_for_all_hw_midi_outputs();
        if let Some(service) = &self.hw_midi.service {
            service.clear_track();
            service.immediate(panic_events);
        } else if let Some(worker) = &self.hw_worker {
            if !panic_events.is_empty() {
                if let Err(e) = worker.tx.send(Message::ClearHWMidiOutEvents).await {
                    error!("Error clearing HW MIDI queue for panic {e}");
                }
                if let Err(e) = worker.tx.send(Message::HWMidiOutEvents(panic_events)).await {
                    error!("Error sending HW MIDI panic events {e}");
                }
            }
        } else if !panic_events.is_empty() {
            if let Some(midi_hub) = self.midi_hub.as_mut() {
                midi_hub.write_events_blocking(&panic_events, Duration::from_millis(250));
            } else {
                self.hw_midi
                    .pending_hw_midi_out_events_by_device
                    .extend(panic_events);
            }
        }

        false
    }
}

impl Engine {
    /// MIDI request arms: piano key input, MIDI clip edits, MIDI learn,
    /// hardware MIDI device open/close, panic.
    pub(crate) async fn handle_midi_request(&mut self, a: Action) -> bool {
        match a {
            Action::Panic => {
                if Self::box_bool(self.handle_panic(a.clone())).await {
                    return true;
                }
            }
            Action::TrackMidiCc { .. } => {
                if Self::box_bool(self.handle_track_midi_cc(a.clone())).await {
                    return true;
                }
            }
            Action::TrackArmMidiLearn {
                ref track_name,
                target,
            } => {
                if let Err(e) = self.track_handle_or_err(track_name) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
                self.midi_learn.pending_midi_learn = Some((track_name.clone(), target, None));
            }
            Action::GlobalArmMidiLearn { target } => {
                self.midi_learn.pending_global_midi_learn = Some(target);
            }
            Action::TrackSetMidiLearnBinding { .. } => {
                if Self::box_bool(self.handle_track_set_midi_learn_binding(a.clone())).await {
                    return true;
                }
            }
            Action::SetGlobalMidiLearnBinding { .. } => {
                if Self::box_bool(self.handle_set_global_midi_learn_binding(a.clone())).await {
                    return true;
                }
            }
            Action::SetSessionMidiLearnBinding { .. } => {
                if Self::box_bool(self.handle_set_session_midi_learn_binding(a.clone())).await {
                    return true;
                }
            }
            Action::PianoKey {
                ref track_name,
                note,
                velocity,
                on,
            } => {
                if let Some(track) = self.state_snapshot.load_full().tracks.get(track_name) {
                    let status = if on { 0x90 } else { 0x80 };
                    let event = MidiEvent::new(0, vec![status, note.min(127), velocity.min(127)]);
                    if (self.transport.playing
                        || !self
                            .send_hw_midi_note_while_stopped(track_name, &event)
                            .await)
                        && track
                            .hardware_midi_input()
                            .push((0, std::time::Instant::now(), event))
                            .is_err()
                    {
                        self.notify_clients(Err("MIDI audition input queue is full".into()))
                            .await;
                    }
                }
            }
            Action::ModifyMidiNotes { .. }
            | Action::ModifyMidiControllers { .. }
            | Action::DeleteMidiControllers { .. }
            | Action::InsertMidiControllers { .. }
            | Action::DeleteMidiNotes { .. }
            | Action::InsertMidiNotes { .. } => {
                if let Err(e) = self.apply_midi_edit_action(&a) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            Action::SetMidiSysExEvents { .. } => {
                if let Err(e) = self.apply_midi_edit_action(&a) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            Action::OpenMidiInputDevice(ref device) => {
                if let Some(worker) = &self.hw_worker {
                    if let Err(e) = worker
                        .tx
                        .send(Message::HWOpenMidiInputDevice(device.clone()))
                        .await
                    {
                        self.notify_clients(Err(format!("Failed to send MIDI input open: {e}")))
                            .await;
                    }
                    return true;
                }
                let Some(midi_hub) = self.midi_hub.as_mut() else {
                    self.notify_clients(Err("Hardware MIDI hub is not available".to_string()))
                        .await;
                    return true;
                };
                if let Err(e) = midi_hub.open_input(device) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            Action::OpenMidiOutputDevice(ref device) => {
                if let Some(worker) = &self.hw_worker {
                    if let Err(e) = worker
                        .tx
                        .send(Message::HWOpenMidiOutputDevice(device.clone()))
                        .await
                    {
                        self.notify_clients(Err(format!("Failed to send MIDI output open: {e}")))
                            .await;
                    }
                    return true;
                }
                let Some(midi_hub) = self.midi_hub.as_mut() else {
                    self.notify_clients(Err("Hardware MIDI hub is not available".to_string()))
                        .await;
                    return true;
                };
                if let Err(e) = midi_hub.open_output(device) {
                    self.notify_clients(Err(e)).await;
                    return true;
                }
            }
            Action::ClearAllMidiLearnBindings
                if Self::box_bool(self.handle_clear_all_midi_learn_bindings(a.clone())).await =>
            {
                return true;
            }
            _ => {}
        }
        false
    }

    /// Deliver a live note straight to the hardware MIDI-out routes of
    /// `track_name` without going through a render cycle. While the
    /// transport is stopped no cycles run, so events pushed onto the track
    /// input would never reach the hardware; the hw worker flushes
    /// `HWMidiOutEvents` immediately while stopped. Returns false when there
    /// is no hw worker or no matching route, in which case the caller should
    /// keep the existing track-input behavior.
    pub(crate) async fn send_hw_midi_note_while_stopped(
        &mut self,
        track_name: &str,
        event: &MidiEvent,
    ) -> bool {
        let devices: Vec<String> = self
            .hw_midi
            .midi_hw_out_routes
            .iter()
            .filter(|route| route.from_track == track_name && route.from_port == 0)
            .map(|route| route.device.clone())
            .collect();
        if devices.is_empty() {
            return false;
        }
        let Some(worker) = &self.hw_worker else {
            return false;
        };
        let events: Vec<HwMidiEvent> = devices
            .into_iter()
            .map(|device| HwMidiEvent {
                device,
                event: event.clone(),
            })
            .collect();
        worker
            .tx
            .send(Message::HWMidiOutEvents(events))
            .await
            .is_ok()
    }
}

impl Engine {
    pub(crate) fn collect_hw_midi_output_events(&self) -> Vec<MidiEvent> {
        let mut events = vec![];
        for track in self.state_snapshot.load_full().tracks.values() {
            events.extend(
                track
                    .lock()
                    .take_hw_midi_out_events()
                    .into_iter()
                    .map(|evt| evt.event),
            );
        }
        events.sort_by_key(|a| a.frame);
        events
    }

    pub(crate) fn collect_hw_midi_output_events_by_device(&mut self) -> Vec<HwMidiEvent> {
        let mut events = Vec::<HwMidiEvent>::new();
        let routes = self.hw_midi.midi_hw_out_routes.clone();
        let mut events_by_track = HashMap::<String, Vec<crate::track::HwMidiOutEvent>>::new();
        {
            let state = self.state_snapshot.load_full();
            for route in &routes {
                if events_by_track.contains_key(&route.from_track) {
                    continue;
                }
                let Some(track) = state.tracks.get(&route.from_track) else {
                    continue;
                };
                events_by_track.insert(
                    route.from_track.clone(),
                    track.lock().take_hw_midi_out_events(),
                );
            }
        }

        for route in routes {
            let Some(track_events) = events_by_track.get(&route.from_track) else {
                continue;
            };
            for hw_event in track_events
                .iter()
                .filter(|evt| evt.port == route.from_port)
            {
                self.update_active_hw_notes_for_track(
                    &route.from_track,
                    &route.device,
                    &hw_event.event.data,
                );
                events.push(HwMidiEvent {
                    device: route.device.clone(),
                    event: hw_event.event.clone(),
                });
            }
        }
        events.sort_by(|a, b| {
            a.event
                .frame
                .cmp(&b.event.frame)
                .then_with(|| a.device.cmp(&b.device))
        });
        events
    }
}

// ---------- Undo/history support (colocated in Phase 4; formerly the crate::history matches) ----------
/// Whether `action` is an undoable command owned by this feature
/// (colocated from `crate::history::should_record` in Phase 4).
pub(crate) fn undo_should_record(action: &Action) -> bool {
    matches!(
        action,
        Action::TrackSetMidiLearnBinding { .. }
            | Action::SetGlobalMidiLearnBinding { .. }
            | Action::SetSessionMidiLearnBinding { .. }
            | Action::ClearAllMidiLearnBindings
            | Action::ModifyMidiNotes { .. }
            | Action::ModifyMidiControllers { .. }
            | Action::DeleteMidiControllers { .. }
            | Action::InsertMidiControllers { .. }
            | Action::DeleteMidiNotes { .. }
            | Action::InsertMidiNotes { .. }
            | Action::SetMidiSysExEvents { .. }
    )
}

/// State-based inverse constructor for this feature's commands
/// (colocated from `crate::history::create_inverse_action` in Phase 4).
pub(crate) fn undo_inverse(action: &Action, state: &State) -> Option<Action> {
    match action {
        Action::TrackSetMidiLearnBinding {
            track_name, target, ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let binding = match target {
                crate::message::TrackMidiLearnTarget::Volume => {
                    track_lock.midi_learn.volume.clone()
                }
                crate::message::TrackMidiLearnTarget::Balance => {
                    track_lock.midi_learn.balance.clone()
                }
                crate::message::TrackMidiLearnTarget::Mute => track_lock.midi_learn.mute.clone(),
                crate::message::TrackMidiLearnTarget::Solo => track_lock.midi_learn.solo.clone(),
                crate::message::TrackMidiLearnTarget::Arm => track_lock.midi_learn.arm.clone(),
                crate::message::TrackMidiLearnTarget::InputMonitor => {
                    track_lock.midi_learn.input_monitor.clone()
                }
                crate::message::TrackMidiLearnTarget::DiskMonitor => {
                    track_lock.midi_learn.disk_monitor.clone()
                }
            };
            Some(Action::TrackSetMidiLearnBinding {
                track_name: track_name.clone(),
                target: *target,
                binding,
            })
        }

        Action::ModifyMidiNotes {
            track_name,
            clip_index,
            note_indices,
            new_notes,
            old_notes,
        } => Some(Action::ModifyMidiNotes {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            note_indices: note_indices.clone(),
            new_notes: old_notes.clone(),
            old_notes: new_notes.clone(),
        }),

        Action::ModifyMidiControllers {
            track_name,
            clip_index,
            controller_indices,
            new_controllers,
            old_controllers,
        } => Some(Action::ModifyMidiControllers {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            controller_indices: controller_indices.clone(),
            new_controllers: old_controllers.clone(),
            old_controllers: new_controllers.clone(),
        }),

        Action::DeleteMidiControllers {
            track_name,
            clip_index,
            deleted_controllers,
            ..
        } => Some(Action::InsertMidiControllers {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            controllers: deleted_controllers.clone(),
        }),

        Action::InsertMidiControllers {
            track_name,
            clip_index,
            controllers,
        } => {
            let mut controller_indices: Vec<usize> =
                controllers.iter().map(|(idx, _)| *idx).collect();
            controller_indices.sort_unstable_by(|a, b| b.cmp(a));
            Some(Action::DeleteMidiControllers {
                track_name: track_name.clone(),
                clip_index: *clip_index,
                controller_indices,
                deleted_controllers: controllers.clone(),
            })
        }

        Action::DeleteMidiNotes {
            track_name,
            clip_index,
            deleted_notes,
            ..
        } => Some(Action::InsertMidiNotes {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            notes: deleted_notes.clone(),
        }),

        Action::InsertMidiNotes {
            track_name,
            clip_index,
            notes,
        } => {
            let mut note_indices: Vec<usize> = notes.iter().map(|(idx, _)| *idx).collect();
            note_indices.sort_unstable_by(|a, b| b.cmp(a));
            Some(Action::DeleteMidiNotes {
                track_name: track_name.clone(),
                clip_index: *clip_index,
                note_indices,
                deleted_notes: notes.clone(),
            })
        }

        Action::SetMidiSysExEvents {
            track_name,
            clip_index,
            new_sysex_events,
            old_sysex_events,
        } => Some(Action::SetMidiSysExEvents {
            track_name: track_name.clone(),
            clip_index: *clip_index,
            new_sysex_events: old_sysex_events.clone(),
            old_sysex_events: new_sysex_events.clone(),
        }),

        _ => None,
    }
}

/// Multi-action inverse constructor for this feature's commands
/// (colocated from `crate::history::create_inverse_actions` in Phase 4).
pub(crate) fn undo_inverse_actions(action: &Action, state: &State) -> Option<Vec<Action>> {
    if let Action::ClearAllMidiLearnBindings = action {
        let mut actions = Vec::<Action>::new();
        for (track_name, track) in &state.tracks {
            let t = track.lock();
            let mut push_if_some =
                |target: crate::message::TrackMidiLearnTarget,
                 binding: Option<crate::message::MidiLearnBinding>| {
                    if binding.is_some() {
                        actions.push(Action::TrackSetMidiLearnBinding {
                            track_name: track_name.clone(),
                            target,
                            binding,
                        });
                    }
                };
            push_if_some(
                crate::message::TrackMidiLearnTarget::Volume,
                t.midi_learn.volume.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Balance,
                t.midi_learn.balance.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Mute,
                t.midi_learn.mute.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Solo,
                t.midi_learn.solo.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Arm,
                t.midi_learn.arm.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::InputMonitor,
                t.midi_learn.input_monitor.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::DiskMonitor,
                t.midi_learn.disk_monitor.clone(),
            );
        }
        return Some(actions);
    }

    undo_inverse(action, state).map(|a| vec![a])
}

impl Engine {
    /// Engine-state inverses for global/session MIDI-learn bindings
    /// (colocated from `prepare_inverse_actions` in Phase 4).
    pub(crate) fn undo_engine_state_inverse_midi(&self, action: &Action) -> Option<Vec<Action>> {
        match action {
            Action::SetGlobalMidiLearnBinding { target, .. } => {
                let binding = match target {
                    crate::message::GlobalMidiLearnTarget::PlayPause => {
                        self.midi_learn.global_midi_learn_play_pause.clone()
                    }
                    crate::message::GlobalMidiLearnTarget::Stop => {
                        self.midi_learn.global_midi_learn_stop.clone()
                    }
                    crate::message::GlobalMidiLearnTarget::RecordToggle => {
                        self.midi_learn.global_midi_learn_record_toggle.clone()
                    }
                };
                Some(vec![Action::SetGlobalMidiLearnBinding {
                    target: *target,
                    binding,
                }])
            }
            Action::SetSessionMidiLearnBinding { target, .. } => {
                let binding = match target {
                    crate::message::SessionMidiLearnTarget::Slot {
                        track_name,
                        scene_index,
                    } => self
                        .midi_learn
                        .session_midi_learn_slots
                        .get(&(track_name.clone(), *scene_index))
                        .cloned(),
                    crate::message::SessionMidiLearnTarget::Scene(scene_index) => self
                        .midi_learn
                        .session_midi_learn_scenes
                        .get(scene_index)
                        .cloned(),
                    crate::message::SessionMidiLearnTarget::StopTrack(track_name) => self
                        .midi_learn
                        .session_midi_learn_stop_track
                        .get(track_name)
                        .cloned(),
                    crate::message::SessionMidiLearnTarget::StopAll => {
                        self.midi_learn.session_midi_learn_stop_all.clone()
                    }
                };
                Some(vec![Action::SetSessionMidiLearnBinding {
                    target: target.clone(),
                    binding,
                }])
            }
            _ => None,
        }
    }

    /// Extra inverse actions for `ClearAllMidiLearnBindings`: restore every
    /// bound global/session MIDI-learn binding (colocated from
    /// `prepare_inverse_actions` in Phase 4).
    pub(crate) fn undo_clear_midi_learn_extras(&self, out: &mut Vec<Action>) {
        if let Some(binding) = self.midi_learn.global_midi_learn_play_pause.clone() {
            out.push(Action::SetGlobalMidiLearnBinding {
                target: crate::message::GlobalMidiLearnTarget::PlayPause,
                binding: Some(binding),
            });
        }
        if let Some(binding) = self.midi_learn.global_midi_learn_stop.clone() {
            out.push(Action::SetGlobalMidiLearnBinding {
                target: crate::message::GlobalMidiLearnTarget::Stop,
                binding: Some(binding),
            });
        }
        if let Some(binding) = self.midi_learn.global_midi_learn_record_toggle.clone() {
            out.push(Action::SetGlobalMidiLearnBinding {
                target: crate::message::GlobalMidiLearnTarget::RecordToggle,
                binding: Some(binding),
            });
        }
        for (key, binding) in self.midi_learn.session_midi_learn_slots.clone() {
            out.push(Action::SetSessionMidiLearnBinding {
                target: crate::message::SessionMidiLearnTarget::Slot {
                    track_name: key.0,
                    scene_index: key.1,
                },
                binding: Some(binding),
            });
        }
        for (scene_index, binding) in self.midi_learn.session_midi_learn_scenes.clone() {
            out.push(Action::SetSessionMidiLearnBinding {
                target: crate::message::SessionMidiLearnTarget::Scene(scene_index),
                binding: Some(binding),
            });
        }
        for (track_name, binding) in self.midi_learn.session_midi_learn_stop_track.clone() {
            out.push(Action::SetSessionMidiLearnBinding {
                target: crate::message::SessionMidiLearnTarget::StopTrack(track_name),
                binding: Some(binding),
            });
        }
        if let Some(binding) = self.midi_learn.session_midi_learn_stop_all.clone() {
            out.push(Action::SetSessionMidiLearnBinding {
                target: crate::message::SessionMidiLearnTarget::StopAll,
                binding: Some(binding),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Engine;
    use crate::message::Action;
    #[cfg(feature = "midi")]
    use crate::message::{MpeExpressionCurve, MpeExpressionPoint, MpeNoteExpression};
    #[cfg(feature = "midi")]
    use std::path::PathBuf;
    use std::sync::Arc;

    #[test]
    fn midi_learn_monitor_toggle_flips_all_lanes() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);

            let track = Arc::new(crate::track::Track::new(
                "t1".to_string(),
                2,
                2,
                0,
                0,
                64,
                48_000.0,
            ));
            {
                let state = engine.state();
                let mut state = state.lock();
                state.tracks.insert("t1".to_string(), track.clone());
            }
            engine.publish_state_snapshot();
            track.lock().midi_learn.input_monitor = Some(crate::message::MidiLearnBinding {
                device: None,
                channel: 0,
                cc: 20,
            });
            track.lock().midi_learn.disk_monitor = Some(crate::message::MidiLearnBinding {
                device: None,
                channel: 0,
                cc: 21,
            });

            // Lane 1 of the input monitor starts out of sync with lane 0 to
            // catch single-lane toggles.
            track.lock().set_input_monitor(vec![false, true]);

            engine.handle_incoming_hw_cc("dev", 0, 20, 127).await;
            assert_eq!(
                track.lock().input_monitor().as_slice(),
                &[true, true],
                "input monitor toggle must apply to every lane"
            );

            engine.handle_incoming_hw_cc("dev", 0, 21, 0).await;
            assert_eq!(
                track.lock().disk_monitor().as_slice(),
                &[false, false],
                "disk monitor toggle must apply to every lane"
            );

            // Re-sending a value that matches all lanes must be a no-op.
            engine.handle_incoming_hw_cc("dev", 0, 20, 127).await;
            assert_eq!(track.lock().input_monitor().as_slice(), &[true, true]);
        });
    }

    #[test]
    fn midi_timecode_full_frame_locates_without_starting_transport() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (_engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let (client_tx, mut client_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, client_tx.clone());
            engine.clients.push(client_tx);
            engine.hw_midi.timecode_enabled = true;
            let mut events = vec![crate::message::HwMidiEvent {
                device: "mtc-source".to_string(),
                event: crate::midi::io::MidiEvent::new(
                    0,
                    vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 1, 0, 0xF7],
                ),
            }];

            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert!(!engine.transport.playing);
            assert_eq!(engine.transport.transport_sample, 48_000);
            assert_eq!(
                engine.hw_midi.timecode_active_device.as_deref(),
                Some("mtc-source")
            );
            let mut notified = false;
            while let Ok(message) = client_rx.try_recv() {
                notified |= matches!(
                    message,
                    crate::message::Message::Response(Ok(Action::TransportPosition(48_000)))
                );
            }
            assert!(notified);
        });
    }

    #[test]
    fn running_midi_timecode_starts_transport() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            engine.hw_midi.timecode_enabled = true;
            let values = [0, 0, 0, 0, 0, 0, 0, 6];
            let mut events: Vec<_> = values
                .into_iter()
                .enumerate()
                .map(|(piece, value)| crate::message::HwMidiEvent {
                    device: "mtc-source".to_string(),
                    event: crate::midi::io::MidiEvent::new(
                        0,
                        vec![0xF1, value | ((piece as u8) << 4)],
                    ),
                })
                .collect();

            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert!(engine.transport.playing);
            assert!(engine.hw_midi.timecode_running);
            assert_eq!(engine.transport.transport_sample, 3_200);
        });
    }

    #[test]
    fn midi_timecode_master_sends_full_frame_to_every_output_route() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            let (worker_tx, _worker_rx) = tokio::sync::mpsc::channel(16);
            engine.hw_worker = Some(super::super::WorkerData::new(
                worker_tx,
                tokio::spawn(async {}),
            ));
            for device in ["out-a", "out-b"] {
                engine
                    .hw_midi
                    .midi_hw_out_routes
                    .push(super::super::MidiHwOutRoute {
                        from_track: "track".to_string(),
                        from_port: 0,
                        device: device.to_string(),
                    });
            }
            engine.hw_midi.timecode_output_enabled = true;
            engine.hw_midi.timecode_output_generator = Some(crate::midi::mtc::Generator::new(
                48_000.0,
                crate::midi::mtc::FrameRate::Fps30,
                48_000,
            ));
            engine.transport.transport_sample = 48_000;

            engine.reset_midi_timecode_output(true);

            let events = &engine.hw_midi.pending_hw_midi_out_events_by_device;
            assert_eq!(events.len(), 2);
            assert!(events.iter().all(|event| event.event.data[0] == 0xF0));
            assert!(events.iter().any(|event| event.device == "out-a"));
            assert!(events.iter().any(|event| event.device == "out-b"));
        });
    }

    #[test]
    fn midi_clock_slave_handles_song_position_start_and_stop() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            engine
                .handle_request(Action::SetMidiClockEnabled(true))
                .await;
            let mut events = vec![
                crate::message::HwMidiEvent {
                    device: "clock-source".to_string(),
                    event: crate::midi::io::MidiEvent::new(0, vec![0xF2, 8, 0]),
                },
                crate::message::HwMidiEvent {
                    device: "clock-source".to_string(),
                    event: crate::midi::io::MidiEvent::new(0, vec![0xFA]),
                },
            ];

            engine.handle_hw_midi_in_events(&mut events, true).await;
            assert!(engine.transport.playing);
            assert_eq!(engine.transport.transport_sample, 48_000);
            assert!(!engine.hw_midi.midi_clock_position_pending);

            engine.transport.transport_sample = 123;
            let mut events = vec![crate::message::HwMidiEvent {
                device: "clock-source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xF2, 8, 0]),
            }];
            engine.handle_hw_midi_in_events(&mut events, true).await;
            assert_eq!(engine.transport.transport_sample, 123);

            let mut events = vec![crate::message::HwMidiEvent {
                device: "clock-source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xFC]),
            }];
            engine.handle_hw_midi_in_events(&mut events, true).await;
            assert!(!engine.transport.playing);

            let mut events = vec![crate::message::HwMidiEvent {
                device: "clock-source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xF2, 8, 0]),
            }];
            engine.handle_hw_midi_in_events(&mut events, true).await;
            assert_eq!(engine.transport.transport_sample, 48_000);
        });
    }

    #[test]
    fn midi_clock_start_without_song_position_begins_at_zero() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            engine
                .handle_request(Action::SetMidiClockEnabled(true))
                .await;
            engine.transport.transport_sample = 48_000;
            let mut events = vec![crate::message::HwMidiEvent {
                device: "clock-source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xFA]),
            }];

            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert!(engine.transport.playing);
            assert_eq!(engine.transport.transport_sample, 0);
        });
    }

    #[test]
    fn clock_start_preserves_full_frame_mtc_position_in_combined_mode() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);

            engine
                .handle_request(Action::SetMidiTimecodeEnabled(true))
                .await;
            engine
                .handle_request(Action::SetMidiClockEnabled(true))
                .await;
            assert!(engine.hw_midi.midi_clock_input_enabled);
            assert!(engine.hw_midi.timecode_enabled);

            let mut events = vec![
                crate::message::HwMidiEvent {
                    device: "clock-source".to_string(),
                    event: crate::midi::io::MidiEvent::new(
                        0,
                        vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 1, 0, 0xF7],
                    ),
                },
                crate::message::HwMidiEvent {
                    device: "clock-source".to_string(),
                    event: crate::midi::io::MidiEvent::new(0, vec![0xFA]),
                },
            ];
            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert!(engine.transport.playing);
            assert_eq!(engine.transport.transport_sample, 48_000);
        });
    }

    #[test]
    fn midi_sync_preserves_wire_order_and_position_across_stop() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            engine
                .handle_request(Action::SetMidiTimecodeEnabled(true))
                .await;
            engine
                .handle_request(Action::SetMidiClockEnabled(true))
                .await;
            let full_frame = |seconds| crate::message::HwMidiEvent {
                device: "source".to_string(),
                event: crate::midi::io::MidiEvent::new(
                    0,
                    vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, seconds, 0, 0xF7],
                ),
            };
            let clock = |status| crate::message::HwMidiEvent {
                device: "source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![status]),
            };

            let mut events = vec![clock(0xFA), full_frame(1)];
            engine.handle_hw_midi_in_events(&mut events, true).await;
            assert!(engine.transport.playing);
            assert_eq!(engine.transport.transport_sample, 48_000);

            let mut events = vec![full_frame(2), clock(0xFC), clock(0xFA)];
            engine.handle_hw_midi_in_events(&mut events, true).await;
            assert!(engine.transport.playing);
            assert_eq!(engine.transport.transport_sample, 96_000);
        });
    }

    #[test]
    fn full_frame_after_clock_start_locates_and_resumes() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            engine
                .handle_request(Action::SetMidiTimecodeEnabled(true))
                .await;
            engine
                .handle_request(Action::SetMidiClockEnabled(true))
                .await;
            let full_frame = |seconds, frames| crate::message::HwMidiEvent {
                device: "source".to_string(),
                event: crate::midi::io::MidiEvent::new(
                    0,
                    vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x20, 0, seconds, frames, 0xF7],
                ),
            };
            let clock = |status| crate::message::HwMidiEvent {
                device: "source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![status]),
            };

            let mut events = vec![clock(0xFA), full_frame(32, 0)];
            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert!(engine.transport.playing);
            assert!(engine.transport.transport_running);
            assert_eq!(engine.transport.transport_sample, 32 * 48_000);

            let mut events = vec![clock(0xFC), full_frame(14, 15)];
            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert!(!engine.transport.playing);
            assert_eq!(
                engine.transport.transport_sample,
                ((14.0 + 15.0 / 25.0) * 48_000.0) as usize
            );
        });
    }

    #[test]
    fn spp_and_full_frame_mtc_use_latest_explicit_locate() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (_engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let (client_tx, mut client_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, client_tx.clone());
            engine.clients.push(client_tx);
            engine
                .handle_request(Action::SetMidiTimecodeEnabled(true))
                .await;
            engine
                .handle_request(Action::SetMidiClockEnabled(true))
                .await;
            let full_frame = crate::message::HwMidiEvent {
                device: "source".to_string(),
                event: crate::midi::io::MidiEvent::new(
                    0,
                    vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 2, 0, 0xF7],
                ),
            };
            let spp = crate::message::HwMidiEvent {
                device: "source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xF2, 8, 0]),
            };

            let mut events = vec![spp.clone(), full_frame.clone()];
            engine.handle_hw_midi_in_events(&mut events, true).await;
            assert_eq!(engine.transport.transport_sample, 96_000);

            let mut events = vec![full_frame, spp];
            engine.handle_hw_midi_in_events(&mut events, true).await;
            assert_eq!(engine.transport.transport_sample, 48_000);
            let mut notified = false;
            while let Ok(message) = client_rx.try_recv() {
                notified |= matches!(
                    message,
                    crate::message::Message::Response(Ok(Action::TransportPosition(48_000)))
                );
            }
            assert!(notified);
        });
    }

    #[test]
    fn midi_clock_continue_resumes_paused_transport() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            engine
                .handle_request(Action::SetMidiClockEnabled(true))
                .await;
            engine.handle_play(Action::Play).await;
            engine.handle_pause(Action::Pause).await;
            assert!(engine.transport.playing);
            assert!(!engine.transport.transport_running);

            let mut events = vec![crate::message::HwMidiEvent {
                device: "source".to_string(),
                event: crate::midi::io::MidiEvent::new(0, vec![0xFB]),
            }];
            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert!(engine.transport.playing);
            assert!(engine.transport.transport_running);
        });
    }

    #[test]
    fn external_sync_position_is_not_wrapped_by_session_loop() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            engine.transport.loop_enabled = true;
            engine.transport.loop_range_samples = Some((0, 1_000));
            engine
                .handle_request(Action::SetMidiTimecodeEnabled(true))
                .await;

            let mut events = vec![crate::message::HwMidiEvent {
                device: "source".to_string(),
                event: crate::midi::io::MidiEvent::new(
                    0,
                    vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 1, 0, 0xF7],
                ),
            }];
            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert_eq!(engine.transport.transport_sample, 48_000);
            assert!(!engine.transport_loop_enabled());
        });
    }

    #[test]
    fn timecode_offset_is_subtracted_from_incoming_position() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            engine
                .handle_request(Action::SetMidiTimecodeEnabled(true))
                .await;
            engine
                .handle_request(Action::SetMidiTimecodeOffset(3_600.0))
                .await;

            let mut events = vec![crate::message::HwMidiEvent {
                device: "source".to_string(),
                event: crate::midi::io::MidiEvent::new(
                    0,
                    vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x61, 0, 0, 0, 0xF7],
                ),
            }];
            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert_eq!(engine.transport.transport_sample, 0);
        });
    }

    #[test]
    fn external_position_correction_is_bounded_and_does_not_restart_transport() {
        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        engine.hw_driver_info = Some(super::super::HwDriverInfo {
            cycle_samples: 64,
            sample_rate: 48_000,
            input_channels: 0,
            output_channels: 2,
            sample_bits: 32,
            frame_size_bytes: 4,
            capture_buffer_frames: 0,
            fresh_capture: true,
        });
        engine.transport.transport_sample = 10_000;
        engine.transport.transport_running = true;
        engine.transport.playing = true;
        engine.transport.render_clock = Some((10_000, 0));

        engine.correct_external_transport_position(10_128);

        assert_eq!(engine.transport.transport_sample, 10_064);
        assert_eq!(engine.transport.render_clock, Some((10_064, 0)));
        assert!(!engine.transport.transport_restart_pending);
    }

    #[test]
    fn midi_clock_master_sends_clocks_to_every_output_route() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            let (worker_tx, _worker_rx) = tokio::sync::mpsc::channel(16);
            engine.hw_worker = Some(super::super::WorkerData::new(
                worker_tx,
                tokio::spawn(async {}),
            ));
            for device in ["out-a", "out-b"] {
                engine
                    .hw_midi
                    .midi_hw_out_routes
                    .push(super::super::MidiHwOutRoute {
                        from_track: "track".to_string(),
                        from_port: 0,
                        device: device.to_string(),
                    });
            }
            engine
                .handle_request(Action::SetMidiClockOutput(true))
                .await;
            engine.hw_midi.pending_hw_midi_out_events_by_device.clear();
            engine.transport.transport_running = true;
            engine.hw_driver_info = Some(super::super::HwDriverInfo {
                cycle_samples: 24_000,
                sample_rate: 48_000,
                input_channels: 0,
                output_channels: 2,
                sample_bits: 32,
                frame_size_bytes: 4,
                capture_buffer_frames: 0,
                fresh_capture: true,
            });

            let events = engine.generate_midi_clock_cycle();
            engine.queue_midi_timecode_events(events);

            let events = &engine.hw_midi.pending_hw_midi_out_events_by_device;
            assert!(events.iter().any(|event| event.event.data[0] == 0xF8));
            assert!(events.iter().any(|event| event.event.data[0] == 0xFE));
            for device in ["out-a", "out-b"] {
                assert_eq!(
                    events.iter().filter(|event| event.device == device).count(),
                    events.len() / 2
                );
            }
        });
    }

    #[test]
    fn midi_clock_transport_sends_start_continue_stop_and_song_position() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            engine
                .handle_request(Action::SetMidiClockOutput(true))
                .await;
            engine.hw_midi.pending_hw_midi_out_events.clear();

            engine.handle_play(Action::Play).await;
            let statuses: Vec<_> = engine
                .hw_midi
                .pending_hw_midi_out_events
                .iter()
                .map(|event| event.data.to_vec())
                .collect();
            assert_eq!(statuses, vec![vec![0xF2, 0, 0], vec![0xFA]]);

            engine
                .handle_transport_position(Action::TransportPosition(48_000))
                .await;
            let statuses: Vec<_> = engine
                .hw_midi
                .pending_hw_midi_out_events
                .iter()
                .map(|event| event.data.to_vec())
                .collect();
            assert_eq!(statuses, vec![vec![0xFC], vec![0xF2, 8, 0], vec![0xFB]]);

            engine.handle_stop(Action::Stop).await;
            assert!(
                engine
                    .hw_midi
                    .pending_hw_midi_out_events
                    .iter()
                    .any(|event| event.data.as_ref() == [0xFC])
            );
        });
    }

    #[test]
    fn midi_timecode_is_ignored_when_disabled() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
            let mut engine = Engine::new(engine_rx, engine_tx);
            let mut events = vec![crate::message::HwMidiEvent {
                device: "mtc-source".to_string(),
                event: crate::midi::io::MidiEvent::new(
                    0,
                    vec![0xF0, 0x7F, 0x7F, 0x01, 0x01, 0x60, 0, 1, 0, 0xF7],
                ),
            }];

            engine.handle_hw_midi_in_events(&mut events, true).await;

            assert!(!engine.transport.playing);
            assert_eq!(engine.transport.transport_sample, 0);
            assert_eq!(
                engine.hw_midi.pending_hw_midi_events_by_device["mtc-source"].len(),
                1
            );
        });
    }

    #[cfg(feature = "midi")]
    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn mpe_expression_round_trips_through_midi_file() {
        let sample_rate = 48_000;
        let channel = 1; // MIDI channel 2 (0-indexed)
        let pitch = 60;
        let velocity = 100;
        let note_start = 4_800_usize;
        let note_length = 9_600_usize;

        let events: Vec<(u64, Vec<u8>)> = vec![
            (note_start as u64, vec![0x90 | channel, pitch, velocity]),
            (
                (note_start + 2_400) as u64,
                vec![0xE0 | channel, 0x10, 0x4E],
            ), // pitch bend 10000
            ((note_start + 4_800) as u64, vec![0xD0 | channel, 80]), // pressure
            ((note_start + 7_200) as u64, vec![0xB0 | channel, 74, 60]), // timbre CC74
            (
                (note_start + note_length) as u64,
                vec![0x80 | channel, pitch, 64],
            ),
        ];

        let path = PathBuf::from(format!(
            "{}/maolan_mpe_round_trip_{}.mid",
            std::env::temp_dir().display(),
            std::process::id()
        ));
        Engine::write_midi_file(&path, sample_rate, &events).expect("write midi file");

        let (notes, controllers, _passthrough) =
            Engine::parse_midi_clip_for_edit(&path, sample_rate as f64, 0)
                .expect("parse midi clip");

        assert_eq!(notes.len(), 1, "expected one parsed note");
        assert!(
            controllers.is_empty(),
            "CC74 on active member channel should be attached to note"
        );

        let note = &notes[0];
        assert_eq!(note.start_sample, note_start);
        assert_eq!(note.length_samples, note_length);
        assert_eq!(note.pitch, pitch);
        assert_eq!(note.velocity, velocity);
        assert_eq!(note.channel, channel);

        assert_eq!(
            note.mpe,
            MpeNoteExpression {
                pitch_bend: MpeExpressionCurve {
                    points: vec![MpeExpressionPoint {
                        sample_offset: 2_400,
                        value: 10_000,
                    }],
                },
                pressure: MpeExpressionCurve {
                    points: vec![MpeExpressionPoint {
                        sample_offset: 4_800,
                        value: 80,
                    }],
                },
                timbre: MpeExpressionCurve {
                    points: vec![MpeExpressionPoint {
                        sample_offset: 7_200,
                        value: 60,
                    }],
                },
            }
        );

        let emitted = Engine::midi_events_from_notes_and_controllers(&notes, &controllers);
        let note_on = emitted.iter().find(|(_, d)| {
            d.len() == 3 && d[0] == (0x90 | channel) && d[1] == pitch && d[2] == velocity
        });
        let note_off = emitted
            .iter()
            .find(|(_, d)| d.len() == 3 && d[0] == (0x80 | channel) && d[1] == pitch);
        let pitch_bend = emitted
            .iter()
            .find(|(_, d)| d.len() == 3 && d[0] == (0xE0 | channel));
        let pressure = emitted
            .iter()
            .find(|(_, d)| d.len() == 2 && d[0] == (0xD0 | channel));
        let timbre = emitted
            .iter()
            .find(|(_, d)| d.len() == 3 && d[0] == (0xB0 | channel) && d[1] == 74);

        assert!(note_on.is_some(), "missing note on");
        assert!(note_off.is_some(), "missing note off");
        assert_eq!(
            pitch_bend.map(|(_, d)| d.clone()),
            Some(vec![0xE0 | channel, 0x10, 0x4E]),
            "pitch bend mismatch"
        );
        assert_eq!(
            pressure.map(|(_, d)| d.clone()),
            Some(vec![0xD0 | channel, 80]),
            "pressure mismatch"
        );
        assert_eq!(
            timbre.map(|(_, d)| d.clone()),
            Some(vec![0xB0 | channel, 74, 60]),
            "timbre mismatch"
        );

        std::fs::remove_file(&path).expect("remove temporary test file");
    }

    #[cfg(feature = "midi")]
    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn midi_edit_reloads_clip_for_playback() {
        let sample_rate = 48_000;
        let path = PathBuf::from(format!(
            "{}/maolan_midi_edit_playback_{}.mid",
            std::env::temp_dir().display(),
            std::process::id()
        ));
        Engine::write_midi_file(
            &path,
            sample_rate,
            &[(0, vec![0x90, 36, 100]), (480, vec![0x80, 36, 64])],
        )
        .expect("write midi file");

        let (engine_tx, engine_rx) = tokio::sync::mpsc::channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        let track = Arc::new(crate::track::Track::new(
            "Drums".to_string(),
            0,
            0,
            1,
            1,
            8,
            f64::from(sample_rate),
        ));
        track.lock().set_disk_monitor(vec![true]);
        track
            .lock()
            .midi
            .push_clip(crate::midi::clip::MIDIClip::new(
                path.to_string_lossy().into_owned(),
                0,
                960,
            ));
        engine
            .state()
            .lock()
            .tracks
            .insert("Drums".to_string(), track.clone());
        track.lock().preload_midi_clip_cache();

        engine
            .apply_midi_edit_action(&Action::InsertMidiNotes {
                track_name: "Drums".to_string(),
                clip_index: 0,
                notes: vec![(
                    1,
                    crate::message::MidiNoteData {
                        start_sample: 0,
                        length_samples: 480,
                        pitch: 38,
                        velocity: 100,
                        channel: 0,
                        mpe: Default::default(),
                    },
                )],
            })
            .expect("insert midi note");

        let events = {
            let mut track = track.lock();
            track.process();
            track.take_hw_midi_out_events()
        };
        std::fs::remove_file(&path).expect("remove temporary test file");

        let note_ons: Vec<u8> = events
            .iter()
            .filter(|event| event.event.data.first() == Some(&0x90))
            .filter_map(|event| event.event.data.get(1).copied())
            .collect();
        assert_eq!(note_ons, vec![36, 38]);
    }
}
