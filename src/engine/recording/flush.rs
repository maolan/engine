use super::*;

impl Engine {
    fn recording_track_io(&self, track_name: &str) -> (usize, usize) {
        self.state_snapshot
            .load_full()
            .tracks
            .get(track_name)
            .map(|track| {
                let track = track.lock();
                (track.audio.ins.len(), track.audio.outs.len())
            })
            .unwrap_or((0, 0))
    }

    async fn finish_audio_recording(
        audio_dir: Option<PathBuf>,
        peaks_dir: Option<PathBuf>,
        track_name: String,
        mut rec: RecordingSession,
        rate: i32,
        audio_ins: usize,
        audio_outs: usize,
    ) -> RecordingFlushResult {
        #[cfg(not(feature = "plugins"))]
        let _ = (audio_ins, audio_outs);
        tokio::task::spawn_blocking(move || {
            let Some(audio_dir) = audio_dir else {
                return Err("Recording stopped: session path is not set".to_string());
            };
            rec.finish(&audio_dir, rate.max(1) as u32)
                .map_err(|error| {
                    format!(
                        "Failed to write recording {}: {}",
                        audio_dir.join(&rec.file_name).display(),
                        error
                    )
                })?;
            if rec.current_stripe_frames == 0 || rec.channels == 0 {
                let _ = std::fs::remove_file(audio_dir.join(&rec.file_name));
                return Ok(None);
            }

            let peaks_json = Self::compute_peaks_from_stripes(
                &rec.stripe_peaks,
                rec.current_stripe_frames,
                rec.channels,
            );
            let peaks_file_name = format!("{}.json", rec.file_name);
            let peaks_rel = format!("peaks/{peaks_file_name}");
            let peaks_path = peaks_dir.as_ref().map(|dir| dir.join(&peaks_file_name));
            if let Some(dir) = peaks_dir
                && let Err(error) = std::fs::create_dir_all(&dir)
            {
                tracing::warn!(
                    "Failed to create peaks directory {}: {error}",
                    dir.display()
                );
            }
            if let Some(path) = peaks_path
                && let Err(error) = std::fs::write(
                    &path,
                    serde_json::to_string_pretty(&peaks_json).unwrap_or_default(),
                )
            {
                tracing::warn!("Failed to write peaks file {}: {}", path.display(), error);
            }

            let length = rec.current_stripe_frames;
            let start_sample = rec.start_sample;
            let clip_rel_name = format!("audio/{}", rec.file_name);
            let clip = AudioClip::new(
                clip_rel_name.clone(),
                start_sample,
                start_sample.saturating_add(length.max(1)),
            );
            let clip_id = crate::message::generate_clip_id();
            #[cfg(feature = "plugins")]
            let plugin_graph_json = {
                let connections = (0..audio_ins.min(audio_outs))
                    .map(|port| {
                        serde_json::json!({
                            "from_node": "TrackInput",
                            "from_port": port,
                            "to_node": "TrackOutput",
                            "to_port": port,
                            "kind": "Audio",
                        })
                    })
                    .collect::<Vec<_>>();
                Some(serde_json::json!({
                    "plugins": [],
                    "connections": connections,
                }))
            };
            Ok(Some(Action::AddClip {
                clip_id,
                name: clip_rel_name,
                track_name,
                start: start_sample,
                length,
                offset: 0,
                input_channel: 0,
                muted: false,
                reversed: false,
                groove: None,
                gain_db: 0.0,
                peaks_file: Some(peaks_rel),
                kind: Kind::Audio,
                fade_enabled: clip.fade_enabled,
                fade_in_samples: clip.fade_in_samples,
                fade_out_samples: clip.fade_out_samples,
                source_name: None,
                source_offset: None,
                source_length: None,
                preview_name: None,
                pitch_correction_points: vec![],
                pitch_correction_frame_likeness: None,
                pitch_correction_inertia_ms: None,
                pitch_correction_formant_compensation: None,
                pitch_correction_detector: Default::default(),
                pitch_correction_mode: Default::default(),
                #[cfg(feature = "plugins")]
                plugin_graph_json,
            }))
        })
        .await
        .map_err(|error| format!("Recording finalization task failed: {error}"))?
    }

    async fn finish_midi_recording(
        midi_dir: Option<PathBuf>,
        track_name: String,
        mut rec: MidiRecordingSession,
        sample_rate: u32,
    ) -> RecordingFlushResult {
        tokio::task::spawn_blocking(move || {
            let Some(midi_dir) = midi_dir else {
                return Err("Recording stopped: session path is not set".to_string());
            };
            if rec.events.is_empty() {
                return Ok(None);
            }
            std::fs::create_dir_all(&midi_dir).map_err(|error| error.to_string())?;
            rec.events.sort_by_key(|(sample, _)| *sample);
            let clip_rel_name = format!("midi/{}", rec.file_name);
            let clip_len_samples = rec
                .events
                .last()
                .map(|(sample, _)| sample.saturating_sub(rec.start_sample as u64) as usize + 1)
                .unwrap_or(1);
            for (sample, _) in &mut rec.events {
                *sample = sample.saturating_sub(rec.start_sample as u64);
            }
            let path = midi_dir.join(&rec.file_name);
            Self::write_midi_file(&path, sample_rate, &rec.events).map_err(|error| {
                format!(
                    "Failed to write MIDI recording {}: {}",
                    path.display(),
                    error
                )
            })?;
            Ok(Some(Action::AddClip {
                clip_id: crate::message::generate_clip_id(),
                name: clip_rel_name,
                track_name,
                start: rec.start_sample,
                length: clip_len_samples,
                offset: 0,
                input_channel: 0,
                muted: false,
                reversed: false,
                groove: None,
                gain_db: 0.0,
                peaks_file: None,
                kind: Kind::MIDI,
                fade_enabled: true,
                fade_in_samples: DEFAULT_FADE_SAMPLES,
                fade_out_samples: DEFAULT_FADE_SAMPLES,
                source_name: None,
                source_offset: None,
                source_length: None,
                preview_name: None,
                pitch_correction_points: vec![],
                pitch_correction_frame_likeness: None,
                pitch_correction_inertia_ms: None,
                pitch_correction_formant_compensation: None,
                pitch_correction_detector: Default::default(),
                pitch_correction_mode: Default::default(),
                #[cfg(feature = "plugins")]
                plugin_graph_json: None,
            }))
        })
        .await
        .map_err(|error| format!("MIDI recording finalization task failed: {error}"))?
    }

    async fn apply_recording_result(&mut self, result: RecordingFlushResult) {
        match result {
            Ok(Some(action)) => {
                self.handle_add_clip(action.clone()).await;
                self.notify_clients(Ok(action)).await;
            }
            Ok(None) => {}
            Err(error) => self.notify_clients(Err(error)).await,
        }
    }

    pub(super) async fn reap_finished_recordings(&mut self, wait: bool) {
        let mut index = 0;
        while index < self.recording.pending_recording_flushes.len() {
            if !wait
                && !self.recording.pending_recording_flushes[index]
                    .1
                    .is_finished()
            {
                index += 1;
                continue;
            }
            let (_, handle) = self.recording.pending_recording_flushes.remove(index);
            let result = handle
                .await
                .map_err(|error| format!("Recording finalization task failed: {error}"))
                .and_then(|result| result);
            self.apply_recording_result(result).await;
        }
    }

    pub(super) fn schedule_audio_recording(&mut self, track_name: String, rec: RecordingSession) {
        let (audio_ins, audio_outs) = self.recording_track_io(&track_name);
        let handle = tokio::spawn(Self::finish_audio_recording(
            self.session_audio_dir(),
            self.session_peaks_dir(),
            track_name.clone(),
            rec,
            self.hw_driver_info
                .map(|info| info.sample_rate)
                .unwrap_or(48_000),
            audio_ins,
            audio_outs,
        ));
        self.recording
            .pending_recording_flushes
            .push((track_name, handle));
    }

    pub(super) fn schedule_midi_recording(
        &mut self,
        track_name: String,
        rec: MidiRecordingSession,
    ) {
        let handle = tokio::spawn(Self::finish_midi_recording(
            self.session_midi_dir(),
            track_name.clone(),
            rec,
            self.sample_rate().max(1.0) as u32,
        ));
        self.recording
            .pending_recording_flushes
            .push((track_name, handle));
    }

    pub(crate) async fn flush_recording_entry(
        &mut self,
        audio_dir: &Path,
        rate: i32,
        track_name: String,
        rec: RecordingSession,
    ) {
        let (audio_ins, audio_outs) = self.recording_track_io(&track_name);
        let result = Self::finish_audio_recording(
            Some(audio_dir.to_path_buf()),
            self.session_peaks_dir(),
            track_name,
            rec,
            rate,
            audio_ins,
            audio_outs,
        )
        .await;
        self.apply_recording_result(result).await;
    }

    pub(crate) async fn flush_midi_recording_entry(
        &mut self,
        midi_dir: &Path,
        sample_rate: u32,
        track_name: String,
        rec: MidiRecordingSession,
    ) {
        let result =
            Self::finish_midi_recording(Some(midi_dir.to_path_buf()), track_name, rec, sample_rate)
                .await;
        self.apply_recording_result(result).await;
    }

    pub(crate) async fn flush_track_recording(&mut self, track_name: &str) {
        if self.transport.playing {
            let mut index = 0;
            while index < self.recording.completed_audio_recordings.len() {
                if self.recording.completed_audio_recordings[index].0 == track_name {
                    let (name, rec) = self.recording.completed_audio_recordings.remove(index);
                    self.schedule_audio_recording(name, rec);
                } else {
                    index += 1;
                }
            }
            let mut index = 0;
            while index < self.recording.completed_midi_recordings.len() {
                if self.recording.completed_midi_recordings[index].0 == track_name {
                    let (name, rec) = self.recording.completed_midi_recordings.remove(index);
                    self.schedule_midi_recording(name, rec);
                } else {
                    index += 1;
                }
            }
            if let Some(rec) = self.recording.audio_recordings.remove(track_name) {
                self.schedule_audio_recording(track_name.to_string(), rec);
            }
            if let Some(rec) = self.recording.midi_recordings.remove(track_name) {
                self.schedule_midi_recording(track_name.to_string(), rec);
            }
            return;
        }

        self.reap_finished_recordings(true).await;
        let Some(audio_dir) = self.session_audio_dir() else {
            self.recording.audio_recordings.remove(track_name);
            self.recording.midi_recordings.remove(track_name);
            return;
        };
        let Some(midi_dir) = self.session_midi_dir() else {
            self.recording.audio_recordings.remove(track_name);
            self.recording.midi_recordings.remove(track_name);
            return;
        };
        let rate = self
            .hw_driver_info
            .map(|info| info.sample_rate)
            .unwrap_or(48_000);
        let mut index = 0;
        while index < self.recording.completed_audio_recordings.len() {
            if self.recording.completed_audio_recordings[index].0 == track_name {
                let (name, rec) = self.recording.completed_audio_recordings.remove(index);
                self.flush_recording_entry(&audio_dir, rate, name, rec)
                    .await;
            } else {
                index += 1;
            }
        }
        let mut index = 0;
        while index < self.recording.completed_midi_recordings.len() {
            if self.recording.completed_midi_recordings[index].0 == track_name {
                let (name, rec) = self.recording.completed_midi_recordings.remove(index);
                self.flush_midi_recording_entry(&midi_dir, rate as u32, name, rec)
                    .await;
            } else {
                index += 1;
            }
        }
        if let Some(rec) = self.recording.audio_recordings.remove(track_name) {
            self.flush_recording_entry(&audio_dir, rate, track_name.to_string(), rec)
                .await;
        }
        if let Some(rec) = self.recording.midi_recordings.remove(track_name) {
            self.flush_midi_recording_entry(&midi_dir, rate as u32, track_name.to_string(), rec)
                .await;
        }
    }

    pub(crate) async fn flush_recordings(&mut self) {
        self.reap_finished_recordings(true).await;
        let Some(audio_dir) = self.session_audio_dir() else {
            self.recording.audio_recordings.clear();
            self.recording.midi_recordings.clear();
            self.recording.completed_audio_recordings.clear();
            self.recording.completed_midi_recordings.clear();
            return;
        };
        let Some(midi_dir) = self.session_midi_dir() else {
            self.recording.audio_recordings.clear();
            self.recording.midi_recordings.clear();
            self.recording.completed_audio_recordings.clear();
            self.recording.completed_midi_recordings.clear();
            return;
        };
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
        let recordings = std::mem::take(&mut self.recording.midi_recordings);
        for (track_name, rec) in recordings {
            self.flush_midi_recording_entry(&midi_dir, rate as u32, track_name, rec)
                .await;
        }
    }
}

#[cfg(not(feature = "midi"))]
impl Engine {
    pub(crate) fn write_midi_file(
        path: &Path,
        sample_rate: u32,
        events: &[(u64, Vec<u8>)],
    ) -> Result<(), String> {
        let _ = (path, sample_rate, events);
        Err("midi file support is disabled (enable the `midi` cargo feature)".to_string())
    }
}

#[cfg(feature = "midi")]
impl Engine {
    pub(crate) fn write_midi_file(
        path: &Path,
        sample_rate: u32,
        events: &[(u64, Vec<u8>)],
    ) -> Result<(), String> {
        use midly::{
            Arena, Format, Header, MetaMessage, Smf, Timing, TrackEvent, TrackEventKind,
            live::LiveEvent,
            num::{u15, u24, u28},
        };

        let ppq: u16 = 480;
        let ticks_per_second: u64 = 960;
        let arena = Arena::new();
        let mut track_events = vec![TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(500_000))),
        }];
        let mut prev_ticks = 0_u64;
        for (sample, data) in events {
            let ticks = sample.saturating_mul(ticks_per_second) / sample_rate.max(1) as u64;
            let delta = ticks.saturating_sub(prev_ticks).min(u32::MAX as u64) as u32;
            prev_ticks = ticks;
            let Ok(live) = LiveEvent::parse(data) else {
                continue;
            };
            let kind = live.as_track_event(&arena);
            track_events.push(TrackEvent {
                delta: u28::new(delta),
                kind,
            });
        }
        track_events.push(TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
        });

        let smf = Smf {
            header: Header::new(Format::SingleTrack, Timing::Metrical(u15::new(ppq))),
            tracks: vec![track_events],
        };
        let mut file = std::fs::File::create(path).map_err(|error| error.to_string())?;
        smf.write_std(&mut file).map_err(|error| error.to_string())
    }
}
