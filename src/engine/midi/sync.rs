use super::*;

impl Engine {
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

    pub(super) async fn handle_midi_clock_input(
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

    pub(super) async fn handle_midi_timecode_message(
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
}
