use super::*;

impl Engine {
    pub(crate) fn append_recorded_cycle(&mut self) {
        if !self.transport.playing || !self.recording.record_enabled {
            return;
        }
        let state = self.state_snapshot.load_full();
        let mut discard_leftover: Option<usize> = None;
        for (name, track_handle) in &state.tracks {
            let track = track_handle.lock();
            if !track.armed() {
                continue;
            }
            let audio_channels = track.rt.record_tap_outs.len();
            let audio_frames = track
                .rt
                .record_tap_outs
                .first()
                .map(|ch| ch.len())
                .unwrap_or(0);
            let frames = audio_frames.max(self.current_cycle_samples());
            if frames == 0 {
                continue;
            }
            let segments = self.recording_segments_for_cycle(frames);
            // The discard counter is global to the take; every armed track
            // shares the same take timeline, so consume it once (from the
            // first track's pass) and reuse the same skips for the rest.
            let mut discard = discard_leftover.unwrap_or(self.recording.discard_remaining_frames);
            for (segment_start, segment_end, frame_offset) in segments {
                let segment_len = segment_end.saturating_sub(segment_start);
                if segment_len == 0 {
                    continue;
                }
                let (skip, start, offset, keep) =
                    Self::segment_discard_split(discard, segment_start, frame_offset, segment_len);
                discard -= skip;

                if audio_channels > 0 && audio_frames > 0 {
                    if !self.recording.audio_recordings.contains_key(name.as_str())
                        && self.recording.discard_remaining_frames == 0
                    {
                        // A new take is starting (punch-in or loop-wrap
                        // restart) and the previous discard is exhausted:
                        // seed a fresh one for this take.
                        self.seed_record_start_discard();
                        discard = self.recording.discard_remaining_frames;
                    }
                    let audio_entry = self
                        .recording
                        .audio_recordings
                        .entry(name.clone())
                        .or_insert_with(|| RecordingSession {
                            start_sample: start,
                            samples: Vec::with_capacity(keep * audio_channels * 2),
                            channels: audio_channels,
                            file_name: Self::next_recording_file_name(name),
                            stripe_peaks: vec![Vec::new(); audio_channels],
                            current_stripe_frames: 0,
                        });
                    if audio_entry.channels != audio_channels {
                        continue;
                    }
                    if let Some(entry) = self.recording.audio_recordings.get_mut(name.as_str())
                        && keep > 0
                    {
                        let from = offset.min(audio_frames);
                        let to = offset.saturating_add(keep).min(audio_frames);
                        for (frame, _) in track.rt.record_tap_outs[0][from..to].iter().enumerate() {
                            let frame = from + frame;
                            let is_new_stripe =
                                entry.current_stripe_frames % RECORDING_STRIPE_FRAMES == 0;
                            for ch in 0..audio_channels {
                                let sample = track.rt.record_tap_outs[ch][frame].clamp(-1.0, 1.0);
                                if is_new_stripe {
                                    entry.stripe_peaks[ch].push([sample, sample]);
                                } else {
                                    let idx = entry.stripe_peaks[ch].len() - 1;
                                    entry.stripe_peaks[ch][idx][0] =
                                        entry.stripe_peaks[ch][idx][0].min(sample);
                                    entry.stripe_peaks[ch][idx][1] =
                                        entry.stripe_peaks[ch][idx][1].max(sample);
                                }
                                entry.samples.push(track.rt.record_tap_outs[ch][frame]);
                            }
                            entry.current_stripe_frames += 1;
                        }
                    }
                }

                if keep > 0 {
                    if !self.recording.midi_recordings.contains_key(name.as_str())
                        && self.recording.discard_remaining_frames == 0
                    {
                        // MIDI-only fresh take (see the audio branch above).
                        self.seed_record_start_discard();
                        discard = self.recording.discard_remaining_frames;
                    }
                    let entry = self
                        .recording
                        .midi_recordings
                        .entry(name.clone())
                        .or_insert_with(|| MidiRecordingSession {
                            start_sample: start,
                            events: Vec::new(),
                            file_name: Self::next_midi_recording_file_name(name),
                        });
                    let from = offset;
                    let to = offset.saturating_add(keep);
                    for event in &track.rt.record_tap_midi_in {
                        let frame = event.frame as usize;
                        if frame < from || frame >= to {
                            continue;
                        }
                        let abs_sample = start as u64 + (frame - from) as u64;
                        entry.events.push((abs_sample, event.data.to_vec()));
                    }
                }

                if self.transport.punch_enabled
                    && let Some((_, punch_end)) = self.transport.punch_range_samples
                    && segment_end == punch_end
                {
                    if let Some(done) = self.recording.audio_recordings.remove(name.as_str()) {
                        self.recording
                            .completed_audio_recordings
                            .push((name.clone(), done));
                    }
                    if let Some(done) = self.recording.midi_recordings.remove(name.as_str()) {
                        self.recording
                            .completed_midi_recordings
                            .push((name.clone(), done));
                    }
                } else if self.transport_loop_enabled()
                    && let Some((_, loop_end)) = self.transport.loop_range_samples
                    && segment_end == loop_end
                {
                    if let Some(done) = self.recording.audio_recordings.remove(name.as_str()) {
                        self.recording
                            .completed_audio_recordings
                            .push((name.clone(), done));
                    }
                    if let Some(done) = self.recording.midi_recordings.remove(name.as_str()) {
                        self.recording
                            .completed_midi_recordings
                            .push((name.clone(), done));
                    }
                }
            }
            if discard_leftover.is_none() {
                discard_leftover = Some(discard);
            }
        }
        if let Some(leftover) = discard_leftover {
            self.recording.discard_remaining_frames = leftover;
        }
    }

    pub(crate) async fn flush_completed_recordings(&mut self) {
        if self.recording.completed_audio_recordings.is_empty()
            && self.recording.completed_midi_recordings.is_empty()
        {
            return;
        }
        let Some(audio_dir) = self.session_audio_dir() else {
            self.recording.completed_audio_recordings.clear();
            self.recording.completed_midi_recordings.clear();
            return;
        };
        let Some(midi_dir) = self.session_midi_dir() else {
            self.recording.completed_audio_recordings.clear();
            self.recording.completed_midi_recordings.clear();
            return;
        };
        if std::fs::create_dir_all(&audio_dir).is_err()
            || std::fs::create_dir_all(&midi_dir).is_err()
        {
            self.recording.completed_audio_recordings.clear();
            self.recording.completed_midi_recordings.clear();
            return;
        }
        let rate = self
            .hw_driver_info
            .map(|info| info.sample_rate)
            .unwrap_or(48_000);
        let completed_audio = std::mem::take(&mut self.recording.completed_audio_recordings);
        for (track_name, rec) in completed_audio {
            self.flush_recording_entry(&audio_dir, rate, track_name, rec)
                .await;
        }
        let completed_midi = std::mem::take(&mut self.recording.completed_midi_recordings);
        for (track_name, rec) in completed_midi {
            self.flush_midi_recording_entry(&midi_dir, rate as u32, track_name, rec)
                .await;
        }
    }

    pub(crate) async fn flush_recordings(&mut self) {
        let Some(audio_dir) = self.session_audio_dir() else {
            if !self.recording.audio_recordings.is_empty()
                || !self.recording.midi_recordings.is_empty()
                || !self.recording.completed_audio_recordings.is_empty()
                || !self.recording.completed_midi_recordings.is_empty()
            {
                self.notify_clients(Err("Recording stopped: session path is not set".to_string()))
                    .await;
            }
            self.recording.audio_recordings.clear();
            self.recording.midi_recordings.clear();
            self.recording.completed_audio_recordings.clear();
            self.recording.completed_midi_recordings.clear();
            return;
        };
        if std::fs::create_dir_all(&audio_dir).is_err() {
            self.notify_clients(Err(format!(
                "Recording stopped: failed to create audio directory {}",
                audio_dir.display()
            )))
            .await;
            self.recording.audio_recordings.clear();
            self.recording.midi_recordings.clear();
            self.recording.completed_audio_recordings.clear();
            self.recording.completed_midi_recordings.clear();
            return;
        }
        let Some(midi_dir) = self.session_midi_dir() else {
            self.recording.audio_recordings.clear();
            self.recording.midi_recordings.clear();
            self.recording.completed_audio_recordings.clear();
            self.recording.completed_midi_recordings.clear();
            return;
        };
        if std::fs::create_dir_all(&midi_dir).is_err() {
            self.recording.audio_recordings.clear();
            self.recording.midi_recordings.clear();
            self.recording.completed_audio_recordings.clear();
            self.recording.completed_midi_recordings.clear();
            return;
        }
        let rate = self
            .hw_driver_info
            .map(|info| info.sample_rate)
            .unwrap_or(48_000);
        let completed_audio = std::mem::take(&mut self.recording.completed_audio_recordings);
        for (track_name, rec) in completed_audio {
            self.flush_recording_entry(&audio_dir, rate, track_name, rec)
                .await;
        }
        let completed_midi = std::mem::take(&mut self.recording.completed_midi_recordings);
        for (track_name, rec) in completed_midi {
            self.flush_midi_recording_entry(&midi_dir, rate as u32, track_name, rec)
                .await;
        }
        let recordings = std::mem::take(&mut self.recording.audio_recordings);
        for (track_name, rec) in recordings {
            self.flush_recording_entry(&audio_dir, rate, track_name, rec)
                .await;
        }
        let midi_recordings = std::mem::take(&mut self.recording.midi_recordings);
        for (track_name, rec) in midi_recordings {
            self.flush_midi_recording_entry(&midi_dir, rate as u32, track_name, rec)
                .await;
        }
    }
}
