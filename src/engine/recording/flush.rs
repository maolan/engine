use super::*;

impl Engine {
    pub(crate) async fn flush_recording_entry(
        &mut self,
        audio_dir: &Path,
        rate: i32,
        track_name: String,
        rec: RecordingSession,
    ) {
        if rec.samples.is_empty() || rec.channels == 0 {
            return;
        }

        // Placement was compensated at capture time. Trimming output latency
        // here would compensate it twice and discard the start of the take.
        let samples = &rec.samples[..];
        if samples.is_empty() {
            return;
        }
        let file_path = audio_dir.join(&rec.file_name);
        #[cfg(feature = "audio")]
        let write_result =
            crate::audio_codec::write_wav_f32(&file_path, samples, rec.channels, rate as u32);
        #[cfg(not(feature = "audio"))]
        let write_result: Result<(), String> = {
            let _ = (&file_path, samples, rec.channels, rate);
            Err("audio codec support is disabled (enable the `audio` cargo feature)".to_string())
        };
        if let Err(e) = write_result {
            tracing::error!("flush_recording_entry: WAV write failed: {}", e);
            self.notify_clients(Err(format!(
                "Failed to write recording {}: {}",
                file_path.display(),
                e
            )))
            .await;
            return;
        }

        let total_frames = rec.current_stripe_frames;
        let peaks_json =
            Self::compute_peaks_from_stripes(&rec.stripe_peaks, total_frames, rec.channels);
        let peaks_file_name = format!("{}.json", rec.file_name);
        let peaks_rel = format!("peaks/{}", peaks_file_name);
        let peaks_path = self.session_peaks_dir().map(|d| d.join(&peaks_file_name));
        if let Some(peaks_dir) = self.session_peaks_dir()
            && let Err(e) = std::fs::create_dir_all(&peaks_dir)
        {
            tracing::warn!(
                "Failed to create peaks directory {}: {e}",
                peaks_dir.display()
            );
        }
        if let Some(ref path) = peaks_path
            && let Err(e) = std::fs::write(
                path,
                serde_json::to_string_pretty(&peaks_json).unwrap_or_default(),
            )
        {
            tracing::warn!("Failed to write peaks file {}: {}", path.display(), e);
        }
        let length = samples.len() / rec.channels;
        let start_sample = rec.start_sample;
        let clip_rel_name = format!("audio/{}", rec.file_name);
        let mut clip = AudioClip::new(
            clip_rel_name.clone(),
            start_sample,
            start_sample.saturating_add(length.max(1)),
        );
        #[cfg(feature = "plugins")]
        let (audio_ins, audio_outs) =
            if let Some(track) = self.state_snapshot.load_full().tracks.get(&track_name) {
                let track = track.lock();
                let audio_ins = track.audio.ins.len();
                let audio_outs = track.audio.outs.len();
                track.audio.push_clip(clip.clone());
                (audio_ins, audio_outs)
            } else {
                tracing::warn!(
                    "flush_recording_entry: track '{}' not found in engine state",
                    track_name
                );
                (0, 0)
            };
        #[cfg(not(feature = "plugins"))]
        if let Some(track) = self.state_snapshot.load_full().tracks.get(&track_name) {
            track.lock().audio.push_clip(clip.clone());
        } else {
            tracing::warn!(
                "flush_recording_entry: track '{}' not found in engine state",
                track_name
            );
        }
        let clip_id = crate::message::generate_clip_id();
        clip.id.clone_from(&clip_id);
        self.notify_clients(Ok(Action::AddClip {
            clip_id,
            name: clip_rel_name,
            track_name: track_name.clone(),
            start: start_sample,
            length,
            offset: 0,
            input_channel: 0,
            muted: false,
            reversed: false,
            groove: None,
            gain_db: 0.0,
            peaks_file: peaks_path.is_some().then_some(peaks_rel),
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
            plugin_graph_json: {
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
            },
        }))
        .await;
        if let Some(track) = self
            .state_snapshot
            .load_full()
            .tracks
            .get(&track_name)
            .cloned()
        {
            // Track::lock() is not a mutex. Finish cache mutations at this
            // cycle boundary before another request or audio cycle can use the track.
            track.lock().preload_clips();
            tracing::debug!("Preloaded clips for track '{}' after recording", track_name);
        }
    }

    pub(crate) async fn flush_track_recording(&mut self, track_name: &str) {
        let Some(audio_dir) = self.session_audio_dir() else {
            self.recording.audio_recordings.remove(track_name);
            self.recording.midi_recordings.remove(track_name);
            self.recording
                .completed_audio_recordings
                .retain(|(name, _)| name != track_name);
            self.recording
                .completed_midi_recordings
                .retain(|(name, _)| name != track_name);
            return;
        };
        let Some(midi_dir) = self.session_midi_dir() else {
            self.recording.audio_recordings.remove(track_name);
            self.recording.midi_recordings.remove(track_name);
            self.recording
                .completed_audio_recordings
                .retain(|(name, _)| name != track_name);
            self.recording
                .completed_midi_recordings
                .retain(|(name, _)| name != track_name);
            return;
        };
        if std::fs::create_dir_all(&audio_dir).is_err()
            || std::fs::create_dir_all(&midi_dir).is_err()
        {
            return;
        }
        let rate = self
            .hw_driver_info
            .map(|info| info.sample_rate)
            .unwrap_or(48_000);
        let mut i = 0;
        while i < self.recording.completed_audio_recordings.len() {
            if self.recording.completed_audio_recordings[i].0 == track_name {
                let (name, rec) = self.recording.completed_audio_recordings.remove(i);
                self.flush_recording_entry(&audio_dir, rate, name, rec)
                    .await;
            } else {
                i += 1;
            }
        }
        let mut j = 0;
        while j < self.recording.completed_midi_recordings.len() {
            if self.recording.completed_midi_recordings[j].0 == track_name {
                let (name, rec) = self.recording.completed_midi_recordings.remove(j);
                self.flush_midi_recording_entry(&midi_dir, rate as u32, name, rec)
                    .await;
            } else {
                j += 1;
            }
        }

        let Some(rec) = self.recording.audio_recordings.remove(track_name) else {
            if let Some(mrec) = self.recording.midi_recordings.remove(track_name) {
                self.flush_midi_recording_entry(
                    &midi_dir,
                    rate as u32,
                    track_name.to_string(),
                    mrec,
                )
                .await;
            }
            return;
        };
        self.flush_recording_entry(&audio_dir, rate, track_name.to_string(), rec)
            .await;
        if let Some(mrec) = self.recording.midi_recordings.remove(track_name) {
            self.flush_midi_recording_entry(&midi_dir, rate as u32, track_name.to_string(), mrec)
                .await;
        }
    }

    pub(crate) async fn flush_midi_recording_entry(
        &mut self,
        midi_dir: &Path,
        sample_rate: u32,
        track_name: String,
        mut rec: MidiRecordingSession,
    ) {
        if rec.events.is_empty() {
            return;
        }
        rec.events.sort_by_key(|(sample, _)| *sample);
        let clip_rel_name = format!("midi/{}", rec.file_name);
        let clip_len_samples = rec
            .events
            .last()
            .map(|(s, _)| s.saturating_sub(rec.start_sample as u64) as usize + 1)
            .unwrap_or(1);

        for (sample, _) in &mut rec.events {
            *sample = sample.saturating_sub(rec.start_sample as u64);
        }
        let path = midi_dir.join(&rec.file_name);
        if let Err(e) = Self::write_midi_file(&path, sample_rate, &rec.events) {
            self.notify_clients(Err(format!(
                "Failed to write MIDI recording {}: {}",
                path.display(),
                e
            )))
            .await;
            return;
        }
        let mut clip = MIDIClip::new(
            clip_rel_name.clone(),
            rec.start_sample,
            rec.start_sample.saturating_add(clip_len_samples.max(1)),
        );
        clip.offset = 0;
        let clip_id = crate::message::generate_clip_id();
        clip.id.clone_from(&clip_id);
        if let Some(track) = self.state_snapshot.load_full().tracks.get(&track_name) {
            track.lock().midi.push_clip(clip);
        }
        self.notify_clients(Ok(Action::AddClip {
            clip_id,
            name: clip_rel_name,
            track_name: track_name.clone(),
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
        .await;
        if let Some(track) = self
            .state_snapshot
            .load_full()
            .tracks
            .get(&track_name)
            .cloned()
        {
            // Track::lock() is not a mutex. Finish cache mutations at this
            // cycle boundary before another request or audio cycle can use the track.
            track.lock().preload_clips();
            tracing::debug!(
                "Preloaded clips for track '{}' after MIDI recording",
                track_name
            );
        }
    }

    #[cfg(not(feature = "midi"))]
    pub(crate) fn write_midi_file(
        path: &Path,
        sample_rate: u32,
        events: &[(u64, Vec<u8>)],
    ) -> Result<(), String> {
        let _ = (path, sample_rate, events);
        Err("midi file support is disabled (enable the `midi` cargo feature)".to_string())
    }

    #[cfg(feature = "midi")]
    pub(crate) fn write_midi_file(
        path: &Path,
        sample_rate: u32,
        events: &[(u64, Vec<u8>)],
    ) -> Result<(), String> {
        let ppq: u16 = 480;
        let ticks_per_second: u64 = 960;
        let arena = Arena::new();
        let mut track_events: Vec<TrackEvent<'_>> = vec![TrackEvent {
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
        let mut file = File::create(path).map_err(|e| e.to_string())?;
        smf.write_std(&mut file).map_err(|e| e.to_string())
    }
}
