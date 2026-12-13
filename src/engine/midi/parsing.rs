use super::*;

impl Engine {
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
}
