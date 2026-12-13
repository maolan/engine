use super::*;

impl Engine {
    pub(crate) async fn handle_transport_request(&mut self, a: Action) -> bool {
        match a {
            Action::Play => {
                if Self::box_bool(self.handle_play(a.clone())).await {
                    return true;
                }
            }
            Action::Pause => {
                if Self::box_bool(self.handle_pause(a.clone())).await {
                    return true;
                }
            }
            Action::Stop => {
                if Self::box_bool(self.handle_stop(a.clone())).await {
                    return true;
                }
            }
            Action::SessionPlay => {
                if Self::box_bool(self.handle_session_play(a.clone())).await {
                    return true;
                }
            }
            Action::JumpToEnd => {
                self.transport.transport_sample =
                    self.normalize_transport_position(self.session_end_sample());
                self.restart_render_clock();
                self.bump_prepare_generation();
                self.publish_transport_snapshot();
                self.notify_event(Event::TransportPosition(self.audible_transport_sample()))
                    .await;
            }
            Action::TransportPosition(..) => {
                if Self::box_bool(self.handle_transport_position(a.clone())).await {
                    return true;
                }
            }
            Action::SetLoopEnabled(enabled) => {
                self.transport.loop_enabled =
                    enabled && self.transport.loop_range_samples.is_some();
                self.restart_render_clock();
                self.bump_prepare_generation();
                self.transport.notified_loop_wrap_sample = None;
            }
            Action::SetLoopRange(..) => {
                if Self::box_bool(self.handle_set_loop_range(a.clone())).await {
                    return true;
                }
            }
            Action::SetPunchEnabled(enabled) => {
                self.transport.punch_enabled =
                    enabled && self.transport.punch_range_samples.is_some();
            }
            Action::SetPunchRange(range) => {
                self.transport.punch_range_samples = range.and_then(|(start, end)| {
                    if end > start {
                        Some((start, end))
                    } else {
                        None
                    }
                });
                self.transport.punch_enabled = self.transport.punch_range_samples.is_some();
            }
            Action::SetMetronomeEnabled(enabled) => {
                self.transport.metronome_enabled = enabled;
                if enabled {
                    self.ensure_metronome_track().await;
                }
                if let Some(track) = self
                    .state_snapshot
                    .load_full()
                    .tracks
                    .get(Self::METRONOME_TRACK)
                    .cloned()
                {
                    track.lock().set_metronome_enabled(enabled);
                }
            }
            Action::SetTempo(bpm) => {
                self.transport.tempo_bpm = bpm.max(1.0);
                self.reset_midi_clock_output();
                self.bump_prepare_generation();
                self.publish_transport_snapshot();
            }
            Action::SetTimeSignature {
                numerator,
                denominator,
            } => {
                self.transport.tsig_num = numerator.max(1);
                self.transport.tsig_denom = denominator.max(1);
            }
            Action::SetTempoMap {
                ref tempo_points,
                ref time_signature_points,
            } => {
                self.transport.tempo_points = tempo_points.clone();
                self.transport.time_signature_points = time_signature_points.clone();
                self.update_global_tempo_from_map();
                self.reset_midi_clock_output();
                self.publish_transport_snapshot();
            }
            Action::SetOscEnabled(enabled) => {
                if let Err(err) = self.set_osc_enabled_with(enabled, OscServer::start) {
                    self.notify_clients(Err(err)).await;
                }
            }
            Action::SetMidiTimecodeEnabled(enabled) => {
                self.hw_midi.timecode_enabled = enabled;
                self.hw_midi.timecode_decoders.clear();
                self.hw_midi.timecode_active_device = None;
                self.hw_midi.timecode_last_received = None;
                self.hw_midi.timecode_running = false;
                self.restart_render_clock();
                self.bump_prepare_generation();
            }
            Action::SetMidiTimecodeOffset(offset_seconds) => {
                if !offset_seconds.is_finite() {
                    return false;
                }
                let offset_seconds = offset_seconds.clamp(-86_400.0, 86_400.0);
                self.hw_midi.timecode_offset_seconds = offset_seconds;
                if let Some(generator) = self.hw_midi.timecode_output_generator.as_mut() {
                    generator.set_offset_seconds(offset_seconds);
                }
                self.reset_midi_timecode_output(true);
            }
            Action::SetMidiTimecodeOutput {
                enabled,
                frame_rate,
            } => {
                self.hw_midi.master_frame_rate = frame_rate;
                self.hw_midi.timecode_output_enabled = enabled;
                self.hw_midi.timecode_output_generator = enabled.then(|| {
                    let mut generator = crate::midi::mtc::Generator::new(
                        self.sample_rate(),
                        frame_rate,
                        self.transport.transport_sample,
                    );
                    generator.set_offset_seconds(self.hw_midi.timecode_offset_seconds);
                    generator
                });
                self.reset_midi_timecode_output(true);
            }
            Action::SetMidiClockEnabled(enabled) => {
                self.hw_midi.midi_clock_input_enabled = enabled;
                self.hw_midi.midi_clock_receivers.clear();
                self.hw_midi.midi_clock_active_device = None;
                self.hw_midi.midi_clock_position_pending = false;
                self.hw_midi.midi_clock_started_at = None;
                if !enabled {
                    self.transport.external_tempo_bpm = None;
                    self.update_global_tempo_from_map();
                    self.publish_transport_snapshot();
                }
                self.restart_render_clock();
                self.bump_prepare_generation();
            }
            Action::SetMidiClockOutput(enabled) => {
                let was_enabled = self.hw_midi.midi_clock_output_enabled;
                self.hw_midi.midi_clock_output_enabled = enabled;
                self.hw_midi.midi_clock_output_generator =
                    enabled.then(|| crate::midi::clock::Generator::new(self.sample_rate()));
                if enabled {
                    if self.transport.transport_running {
                        self.start_midi_clock_output();
                    } else {
                        self.send_midi_clock_song_position();
                    }
                } else if was_enabled {
                    self.queue_midi_timecode_events(vec![crate::midi::io::MidiEvent::new(
                        0,
                        vec![0xFC],
                    )]);
                }
            }
            _ => {}
        }
        self.update_hardware_master();
        false
    }
}
