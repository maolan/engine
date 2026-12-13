use super::*;

impl Engine {
    #[cfg(unix)]
    pub(crate) async fn maybe_open_jack_runtime(
        &mut self,
        request: AudioOpenRequest<'_>,
    ) -> Option<()> {
        if !request.device.eq_ignore_ascii_case("jack") {
            return None;
        }
        match JackRuntime::new(
            "maolan",
            crate::hw::jack::Config::default(),
            self.plan_slot.clone(),
        ) {
            Ok(runtime) => {
                let input_channels = runtime.input_channels();
                let output_channels = runtime.output_channels();
                let midi_inputs = runtime.midi_input_devices();
                let midi_outputs = runtime.midi_output_devices();
                let rate = runtime.sample_rate;
                if let Some(mut worker) = self.hw_worker.take() {
                    self.hw_midi.service = None;
                    self.hw_midi.master = None;
                    if let Some(hw) = self.hw_driver.as_mut() {
                        hw.request_stop();
                    }
                    if let Err(e) = worker.tx.send(Message::Request(Action::Quit)).await {
                        tracing::error!("Error stopping hardware worker for JACK: {e}");
                    }
                    if let Some(handle) = worker.handle.take()
                        && let Err(e) = handle.await
                    {
                        tracing::error!("Error joining hardware worker for JACK: {e}");
                    }
                }
                self.hw_driver = None;
                self.hw_driver_info = None;
                #[cfg(feature = "plugins")]
                crate::plugins::ipc::reset_plugin_wait_bound();
                self.hw_input_ports.clear();
                self.hw_output_ports.clear();
                if self.midi_hub.is_none() {
                    self.midi_hub = Some(MidiHub::default());
                }
                self.jack_runtime = Some(runtime);
                let sample_rate = self.sample_rate();
                let position = self.transport.transport_sample;
                if let Some(generator) = self.hw_midi.timecode_output_generator.as_mut() {
                    generator.set_sample_rate(sample_rate, position);
                }
                if let Some(generator) = self.hw_midi.midi_clock_output_generator.as_mut() {
                    generator.set_sample_rate(sample_rate);
                }
                self.publish_hw_ports();
                self.publish_hw_infos(input_channels, output_channels, rate)
                    .await;
                for device in midi_inputs {
                    self.notify_clients(Ok(Action::OpenMidiInputDevice(device)))
                        .await;
                }
                for device in midi_outputs {
                    self.notify_clients(Ok(Action::OpenMidiOutputDevice(device)))
                        .await;
                }
                self.notify_clients(Ok(Action::OpenAudioDevice {
                    device: request.device.to_string(),
                    input_device: request.input_device.map(ToOwned::to_owned),
                    sample_rate_hz: request.sample_rate_hz,
                    bits: request.bits,
                    exclusive: request.exclusive,
                    period_frames: request.period_frames,
                    nperiods: request.nperiods,
                    sync_mode: request.sync_mode,
                    io_latency_calibration: request.io_latency_calibration,
                    actual_period_frames: request.period_frames,
                    input_channels,
                    output_channels,
                    bytes_per_frame: 0,
                    ring_buffer_multiplier: request.ring_buffer_multiplier,
                    auto_open_midi_devices: self.auto_open_midi_devices,
                }))
                .await;
                self.transport.awaiting_hwfinished = true;
            }
            Err(e) => {
                error!("Failed to open JACK runtime: {e}");
                self.notify_clients(Err(e)).await;
            }
        }
        Some(())
    }

    pub(crate) fn hw_driver_input_audio_port(&self, from_port: usize) -> Option<Arc<AudioIO>> {
        self.hw_input_ports.get(from_port).cloned()
    }

    pub(crate) fn hw_driver_output_audio_port(&self, to_port: usize) -> Option<Arc<AudioIO>> {
        self.hw_output_ports.get(to_port).cloned()
    }

    #[cfg(unix)]
    pub(crate) fn jack_input_audio_port(&self, from_port: usize) -> Option<Arc<AudioIO>> {
        self.jack_runtime
            .as_ref()
            .and_then(|j| j.input_audio_port(from_port))
    }

    #[cfg(not(unix))]
    pub(crate) fn jack_input_audio_port(&self, _from_port: usize) -> Option<Arc<AudioIO>> {
        None
    }

    #[cfg(unix)]
    pub(crate) fn jack_output_audio_port(&self, to_port: usize) -> Option<Arc<AudioIO>> {
        self.jack_runtime
            .as_ref()
            .and_then(|j| j.output_audio_port(to_port))
    }

    #[cfg(not(unix))]
    pub(crate) fn jack_output_audio_port(&self, _to_port: usize) -> Option<Arc<AudioIO>> {
        None
    }

    #[cfg(unix)]
    pub(crate) fn jack_transport_sync_decision(
        current_playing: bool,
        current_sample: usize,
        jack_playing: bool,
        normalized_frame: usize,
        cycle_samples: usize,
    ) -> JackTransportSyncDecision {
        let play_sync = match (current_playing, jack_playing) {
            (false, true) => Some(JackTransportPlaySync::Start),
            (true, false) => Some(JackTransportPlaySync::Stop),
            _ => None,
        };
        let position_drift = normalized_frame.abs_diff(current_sample);
        let position_changed = normalized_frame != current_sample;
        let should_sync_position = position_changed
            && (!jack_playing || play_sync.is_some() || position_drift > cycle_samples.max(1));

        JackTransportSyncDecision {
            play_sync,
            position_sync: should_sync_position.then_some(normalized_frame),
        }
    }

    #[cfg(unix)]
    pub(crate) async fn sync_from_jack_transport(&mut self) {
        let Some(jack) = self.jack_runtime.as_ref() else {
            return;
        };
        let Ok((jack_state, jack_frame)) = jack.transport_state_and_frame() else {
            return;
        };

        let jack_playing = matches!(
            jack_state,
            jack::TransportState::Rolling | jack::TransportState::Starting
        );
        let normalized_frame = self.normalize_transport_position(jack_frame);
        let decision = Self::jack_transport_sync_decision(
            self.transport.playing,
            self.transport.transport_sample,
            jack_playing,
            normalized_frame,
            self.current_cycle_samples(),
        );

        if let Some(play_sync) = decision.play_sync {
            self.transport.playing = matches!(play_sync, JackTransportPlaySync::Start);
            self.bump_prepare_generation();
            self.transport.transport_running = self.transport.playing;
            self.reset_midi_timecode_output(true);
            if self.transport.playing {
                self.start_midi_clock_output();
            } else {
                self.send_midi_clock_transport(0xFC);
                self.reset_midi_clock_output();
            }
            if matches!(play_sync, JackTransportPlaySync::Start) {
                self.restart_render_clock();
                self.transport.transport_restart_pending = false;
                self.transport.transport_panic_flush_pending = false;
                self.notify_clients(Ok(Action::Play)).await;
            } else {
                self.transport.transport_panic_flush_pending = false;
                self.transport.transport_restart_pending = false;
                let panic_events = self.note_off_events_for_all_active_tracks();
                self.hw_midi
                    .pending_hw_midi_out_events_by_device
                    .extend(panic_events);
                self.flush_recordings().await;
                self.notify_clients(Ok(Action::Stop)).await;
            }
        }

        if let Some(sample) = decision.position_sync {
            self.transport.transport_sample = sample;
            self.restart_render_clock();
            self.reset_midi_timecode_output(true);
            if self.transport.playing {
                self.start_midi_clock_output();
            } else {
                self.send_midi_clock_song_position();
                self.reset_midi_clock_output();
            }
            self.bump_prepare_generation();
            self.notify_event(Event::TransportPosition(self.transport.transport_sample))
                .await;
        }
    }
}
