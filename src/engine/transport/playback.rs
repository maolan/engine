use super::*;

impl Engine {
    pub(crate) async fn handle_play(&mut self, action: Action) -> bool {
        let Action::Play = action else {
            return false;
        };

        tracing::debug!(
            "Action::Play pressed, transport_sample={} awaiting={} handling={}",
            self.transport.transport_sample,
            self.transport.awaiting_hwfinished,
            self.transport.handling_hwfinished
        );
        // Cold caches can require file I/O and decoder/thread setup. Finish
        // that work before starting hardware or publishing a running transport.
        self.preload_track_clips().await;
        self.meters.meter_decay_after_stop = None;
        self.restart_render_clock();
        self.transport.playing = true;
        self.reset_midi_timecode_output(true);
        self.start_midi_clock_output();
        self.bump_prepare_generation();
        self.transport.clear_processing_buffers_pending = true;
        if self.recording.record_enabled {
            self.seed_record_start_discard();
        }
        self.transport.transport_running = true;
        self.update_hardware_master();
        self.transport.transport_restart_pending = true;
        self.transport.notified_loop_wrap_sample = None;
        self.publish_transport_snapshot();
        self.set_hw_playing(true).await;
        #[cfg(unix)]
        if let Some(jack) = &self.jack_runtime
            && let Err(e) = jack.transport_start()
        {
            self.notify_clients(Err(e)).await;
        }
        self.notify_clients(Ok(Action::Play)).await;
        self.notify_event(Event::TransportPosition(self.audible_transport_sample()))
            .await;
        {
            let echoes = self.apply_modulators(self.active_transport_sample());
            self.dispatch_automation_echoes(echoes).await;
        }
        if !self.transport.awaiting_hwfinished && !self.transport.handling_hwfinished {
            let completed = self.start_plan_cycle().await;
            if completed {
                self.transport.transport_restart_pending = false;
            }
        }

        false
    }

    pub(crate) async fn handle_pause(&mut self, action: Action) -> bool {
        let Action::Pause = action else {
            return false;
        };

        self.invalidate_master();
        self.stop_render_clock();
        self.reset_midi_timecode_output(true);
        self.send_midi_clock_transport(0xFC);
        self.reset_midi_clock_output();
        self.transport.clip_playback_enabled = false;
        self.transport.session_clip_playback_enabled = false;
        self.bump_prepare_generation();
        for track in self.state_snapshot.load_full().tracks.values() {
            let mut t = track.lock();
            t.set_clip_playback_enabled(false);
            t.set_session_clip_playback_enabled(false);
        }
        self.transport.transport_running = false;
        self.publish_transport_snapshot();
        if !self.transport.playing {
            self.preload_track_clips().await;
            self.transport.playing = true;
            self.start_midi_clock_output();
            self.bump_prepare_generation();
            self.transport.clear_processing_buffers_pending = true;
            if self.recording.record_enabled {
                self.seed_record_start_discard();
            }
            self.transport.transport_restart_pending = true;
            self.transport.notified_loop_wrap_sample = None;
            self.publish_transport_snapshot();
            self.set_hw_playing(true).await;
            #[cfg(unix)]
            if let Some(jack) = &self.jack_runtime
                && let Err(e) = jack.transport_start()
            {
                self.notify_clients(Err(e)).await;
            }
            if !self.transport.awaiting_hwfinished && !self.transport.handling_hwfinished {
                let completed = self.start_plan_cycle().await;
                if completed {
                    self.transport.transport_restart_pending = false;
                }
            }
        }
        self.notify_clients(Ok(Action::Pause)).await;
        self.notify_event(Event::TransportPosition(self.audible_transport_sample()))
            .await;

        false
    }

    pub(crate) async fn handle_stop(&mut self, action: Action) -> bool {
        let Action::Stop = action else {
            return false;
        };

        self.invalidate_master();
        self.stop_render_clock();
        self.transport.playing = false;
        self.send_midi_clock_transport(0xFC);
        self.reset_midi_timecode_output(true);
        self.reset_midi_clock_output();
        crate::cycle_trace::dump_histogram();
        self.bump_prepare_generation();
        self.transport.transport_running = false;
        self.transport.transport_panic_flush_pending = false;
        self.transport.transport_restart_pending = false;
        self.transport.notified_loop_wrap_sample = None;
        self.transport.clip_playback_enabled = true;
        self.transport.session_clip_playback_enabled = false;
        self.transport.session_transport_sample = 0;
        self.bump_prepare_generation();
        self.session.session_scene_queue = None;
        self.session.session_scene_queue_length_samples = 0;
        self.session.session_current_scene = None;
        self.session.session_current_scene_previous_scene = None;
        self.session.session_current_scene_start_sample = 0;
        self.session.session_current_scene_length_samples = 0;
        self.session.session_completed_clip_passes.clear();
        self.session.session_reported_clip_passes.clear();
        for track in self.state_snapshot.load_full().tracks.values() {
            let mut t = track.lock();
            t.set_clip_playback_enabled(true);
            t.set_session_clip_playback_enabled(false);
            t.stop_all_session_clips_immediate();
        }
        self.publish_transport_snapshot();
        self.set_hw_playing(false).await;
        // Silence by construction: zero every engine-side buffer (tracks,
        // scrubs, plugin/midi ports via TrackData::clear_processing_buffers,
        // render-plan arena and routing delay lines) and tell the hw worker
        // to write its persistent zero buffer into the device ring. The
        // queued stop drains after the in-flight cycle, so this lands
        // between cycles — at most one period of skew.
        self.clear_processing_buffers_before_playback();
        if let Some(worker) = &self.hw_worker
            && let Err(e) = worker.tx.send(Message::HWZeroFillBuffers).await
        {
            error!("Error requesting hardware buffer zero fill: {e}");
        }
        #[cfg(unix)]
        if let Some(jack) = &self.jack_runtime
            && let Err(e) = jack.transport_stop()
        {
            self.notify_clients(Err(e)).await;
        }
        let panic_events = self.note_off_events_for_all_active_tracks();
        if let Some(worker) = &self.hw_worker {
            if !panic_events.is_empty()
                && let Err(e) = worker.tx.send(Message::HWMidiOutEvents(panic_events)).await
            {
                error!("Error sending stop MIDI panic events {e}");
            }
        } else {
            self.hw_midi
                .pending_hw_midi_out_events_by_device
                .extend(panic_events);
        }
        self.reset_meters_after_stop();
        self.flush_recordings().await;
        self.notify_event(Event::TransportPosition(self.audible_transport_sample()))
            .await;

        false
    }

    pub(crate) async fn handle_session_play(&mut self, action: Action) -> bool {
        let Action::SessionPlay = action else {
            return false;
        };

        self.preload_track_clips().await;
        self.invalidate_master();
        self.stop_render_clock();
        self.transport.playing = true;
        self.transport.transport_running = false;
        self.transport.transport_restart_pending = true;
        self.transport.notified_loop_wrap_sample = None;
        self.transport.clip_playback_enabled = false;
        self.transport.session_clip_playback_enabled = true;
        self.transport.session_transport_sample = 0;
        self.bump_prepare_generation();
        self.transport.clear_processing_buffers_pending = true;
        if self.recording.record_enabled {
            self.seed_record_start_discard();
        }
        self.session.session_scene_queue = None;
        self.session.session_scene_queue_length_samples = 0;
        self.session.session_current_scene = None;
        self.session.session_current_scene_previous_scene = None;
        self.session.session_current_scene_start_sample = 0;
        self.session.session_current_scene_length_samples = 0;
        self.session.session_completed_clip_passes.clear();
        self.session.session_reported_clip_passes.clear();
        for track in self.state_snapshot.load_full().tracks.values() {
            track.lock().stop_all_session_clips_immediate();
        }
        self.publish_transport_snapshot();
        self.set_hw_playing(true).await;
        #[cfg(unix)]
        if let Some(jack) = &self.jack_runtime
            && let Err(e) = jack.transport_start()
        {
            self.notify_clients(Err(e)).await;
        }
        self.notify_event(Event::TransportPosition(self.audible_transport_sample()))
            .await;
        {
            let echoes = self.apply_modulators(self.active_transport_sample());
            self.dispatch_automation_echoes(echoes).await;
        }
        if !self.transport.awaiting_hwfinished && !self.transport.handling_hwfinished {
            let completed = self.start_plan_cycle().await;
            if completed {
                self.transport.transport_restart_pending = false;
            }
        }

        false
    }

    pub(crate) async fn handle_transport_position(&mut self, a: Action) -> bool {
        let Action::TransportPosition(sample) = a else {
            return false;
        };

        self.transport.transport_sample = self.normalize_transport_position(sample);
        self.restart_render_clock();
        self.bump_prepare_generation();
        self.transport.notified_loop_wrap_sample = None;
        self.publish_transport_snapshot();
        {
            let echoes = self.apply_modulators(self.active_transport_sample());
            self.dispatch_automation_echoes(echoes).await;
        }
        #[cfg(unix)]
        if let Some(jack) = &self.jack_runtime
            && let Err(e) = jack.transport_locate(self.transport.transport_sample)
        {
            self.notify_clients(Err(e)).await;
        }
        if self.transport.playing {
            self.transport.transport_restart_pending = true;
            self.transport.transport_panic_flush_pending = self.hw_worker.is_some();
            self.transport.clear_processing_buffers_pending = true;
            if self.recording.record_enabled {
                self.seed_record_start_discard();
            }
            self.clear_hw_midi_output_state(true).await;
            // The running cycle (if any) finishes naturally — at most one
            // block at the old position; the next dispatch reads the new
            // transport sample.
            if !self.transport.awaiting_hwfinished && !self.transport.handling_hwfinished {
                let completed = self.start_plan_cycle().await;
                if completed {
                    self.transport.transport_restart_pending = false;
                }
            }
        }
        self.reset_midi_timecode_output(true);
        if self.transport.playing {
            self.send_midi_clock_transport(0xFC);
        }
        self.send_midi_clock_song_position();
        if self.transport.playing {
            let status = if self.transport.transport_sample == 0 {
                0xFA
            } else {
                0xFB
            };
            self.send_midi_clock_transport(status);
        }
        self.reset_midi_clock_output();
        self.update_hardware_master();

        false
    }

    pub(crate) async fn handle_set_loop_range(&mut self, a: Action) -> bool {
        let Action::SetLoopRange(range) = a else {
            return false;
        };

        self.transport.loop_range_samples = range.and_then(|(start, end)| {
            if end > start {
                Some((start, end))
            } else {
                None
            }
        });
        self.transport.loop_enabled = self.transport.loop_range_samples.is_some();
        self.restart_render_clock();
        self.bump_prepare_generation();
        self.transport.notified_loop_wrap_sample = None;
        if self.transport_loop_enabled()
            && let Some((loop_start, loop_end)) = self.transport.loop_range_samples
            && self.transport.transport_sample >= loop_end
        {
            self.transport.transport_sample = loop_start;
            self.restart_render_clock();
            self.bump_prepare_generation();
            self.notify_event(Event::TransportPosition(self.audible_transport_sample()))
                .await;
        }

        false
    }
}
