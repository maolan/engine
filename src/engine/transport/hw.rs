use super::*;

impl Engine {
    /// Shared `HWFinished` handling for the hw-worker path
    /// (`Message::HWFinished`) and the JACK poll path
    /// (`poll_jack_hw_finished`). Post-cycle work runs here: record taps,
    /// meters/notifications (may lag a cycle on the inline path), transport
    /// advance, then the next cycle is scheduled — a plan dispatch on the
    /// pool path, a Go on the RT-inline path.
    pub(crate) async fn handle_hw_finished(&mut self) {
        if !self.transport.awaiting_hwfinished {
            tracing::debug!(
                playing = self.transport.playing,
                transport_running = self.transport.transport_running,
                transport_sample = self.transport.transport_sample,
                session_transport_sample = self.transport.session_transport_sample,
                cycle_samples = self.current_cycle_samples(),
                "HWFinished ignored because engine was not awaiting it"
            );
            return;
        }
        crate::cycle_trace::mark(crate::cycle_trace::TracePoint::HwFinishedReceived);
        tracing::debug!(
            playing = self.transport.playing,
            transport_running = self.transport.transport_running,
            transport_sample = self.transport.transport_sample,
            session_transport_sample = self.transport.session_transport_sample,
            cycle_samples = self.current_cycle_samples(),
            "HWFinished handling"
        );
        self.transport.handling_hwfinished = true;
        self.transport.awaiting_hwfinished = false;
        if self.rt_inline_enabled {
            // Collect the cycle thread's outcome (meters, parameter echoes,
            // forwarded MIDI-in) and hand deferred bounce jobs to their
            // workers — both replace `on_all_tracks_finished`, which only
            // runs on the pool path.
            self.drain_inline_outcome().await;
            self.handoff_pending_bounce_starts().await;
        }
        #[cfg(unix)]
        let mut jack_timecode_events = Vec::new();
        #[cfg(unix)]
        {
            if let Some(jack) = self.jack_runtime.as_mut() {
                if !self.hw_midi.pending_hw_midi_out_events.is_empty() {
                    let out_events = std::mem::take(&mut self.hw_midi.pending_hw_midi_out_events);
                    jack.write_events(&out_events);
                }
                let mut in_events = vec![];
                jack.read_events_into(&mut in_events);
                if !in_events.is_empty() {
                    jack_timecode_events = in_events
                        .iter()
                        .map(|event| HwMidiEvent {
                            device: "jack".to_string(),
                            event: event.clone(),
                        })
                        .collect();
                    self.hw_midi.pending_hw_midi_events.extend(in_events);
                }
                let dropped = jack.take_midi_events_dropped();
                if dropped > 0 {
                    tracing::warn!(
                        "JACK MIDI ring full; {dropped} events dropped since last cycle"
                    );
                }
            }
            if !jack_timecode_events.is_empty() {
                self.handle_midi_sync_events(&jack_timecode_events).await;
            }
        }
        #[cfg(unix)]
        if self.jack_runtime.is_some() && self.dispatch.offline_bounce_jobs.is_empty() {
            self.sync_from_jack_transport().await;
        }
        self.drain_pending_requests_if_idle().await;
        if !self.dispatch.offline_bounce_jobs.is_empty() {
            // The bounce owns the live track bodies, including setup, MIDI,
            // meters, and automation state. Resume those on a later cycle.
            self.transport.handling_hwfinished = false;
            self.request_hw_cycle().await;
            #[cfg(unix)]
            if self.jack_runtime.is_some() {
                self.transport.awaiting_hwfinished = true;
            }
            return;
        }
        self.apply_mute_solo_policy();
        self.append_recorded_cycle();
        self.flush_completed_recordings().await;
        if self.rt_inline_enabled {
            // MIDI-out collection replaces `on_all_tracks_finished`; it must
            // run before the transport advance (the loop-wrap note-off math
            // is relative to the position the cycle just rendered).
            self.collect_hw_midi_out_for_next_cycle();
        }
        let hw_in_routes = self.hw_midi.midi_hw_in_routes.clone();
        let pending_hw_in_by_device = self.hw_midi.pending_hw_midi_events_by_device.clone();
        let mut reconfigured_tracks = Vec::new();
        let state = self.state_snapshot.load_full();
        for (track_name, track) in state.tracks.iter() {
            let mut track_lock = track.lock();
            if self.jack_runtime_is_some() {
                if !self.hw_midi.pending_hw_midi_events.is_empty() {
                    track_lock.push_hw_midi_events(&self.hw_midi.pending_hw_midi_events);
                }
            } else if !self.rt_inline_enabled {
                // Inline: the Go sender delivers buffered MIDI-in events to
                // the ports right before the cycle that renders them.
                for route in hw_in_routes.iter().filter(|r| &r.to_track == track_name) {
                    if let Some(events) = pending_hw_in_by_device.get(&route.device) {
                        track_lock.push_hw_midi_events_to_port(route.to_port, events);
                    }
                }
            }
            if track_lock.setup() {
                reconfigured_tracks.push(track_name.clone());
            }
        }
        self.publish_track_meters().await;
        self.publish_session_runtime_reports().await;
        #[cfg(feature = "plugins")]
        self.publish_clap_state_dirty().await;
        #[cfg(feature = "plugins")]
        for track_name in reconfigured_tracks {
            let track = state.tracks.get(&track_name).cloned();
            if let Some(track) = track {
                let (plugins, connections, connectable_connections) = {
                    let track_lock = track.lock();
                    (
                        track_lock.plugin_graph_plugins(false),
                        track_lock.plugin_graph_connections(),
                        track_lock.connectable_connections(),
                    )
                };
                self.notify_query_reply(QueryReply::TrackPluginGraph {
                    track_name: track_name.clone(),
                    plugins,
                    connections,
                    connectable_connections,
                })
                .await;
            }
        }
        self.hw_midi.pending_hw_midi_events.clear();
        if !self.rt_inline_enabled {
            self.hw_midi.pending_hw_midi_events_by_device.clear();
        }
        let cycle_samples = self.current_cycle_samples();
        if self.transport.transport_running {
            // An inline cycle has already rendered the current transport
            // block. Pool-mode priming must not repeat it: a duplicate WAV
            // read requests a seek while old read-ahead data is still queued.
            // A seek received during this cycle leaves buffer clearing pending;
            // retain priming then, until a cycle renders the new position.
            if self.rt_inline_enabled && !self.transport.clear_processing_buffers_pending {
                self.transport.transport_panic_flush_pending = false;
                self.transport.transport_restart_pending = false;
            }
            if self.transport.transport_panic_flush_pending {
                self.transport.transport_panic_flush_pending = false;
                // The transport did not advance: the next Go repeats the
                // tag while the device moved on. Re-anchor the inline
                // staleness check so the repeated tag is not flagged stale.
                self.inline_render.invalidate_anchor();
            } else if self.transport.transport_restart_pending {
                self.transport.transport_restart_pending = false;
                // Same re-anchoring for the transport-restart priming cycle.
                self.inline_render.invalidate_anchor();
            } else {
                let audible_before = self.audible_transport_sample();
                let before = self.transport.transport_sample;
                let next = self
                    .transport
                    .transport_sample
                    .saturating_add(cycle_samples);
                let normalized = self.normalize_transport_position(next);
                let wrapped = normalized != next;
                self.transport.transport_sample = normalized;
                if wrapped {
                    self.invalidate_master();
                    self.update_hardware_master();
                    // Capture keeps advancing while the transport loops back.
                    // Re-anchor before the next render so the loop length is
                    // not mistaken for missed device periods.
                    self.inline_render.invalidate_anchor();
                }
                self.advance_render_clock(cycle_samples);
                // The per-cycle advance reaches tracks through the mirrored
                // lock-free snapshot, so no generation bump is needed here.
                tracing::debug!(
                    before,
                    delta = cycle_samples,
                    next,
                    normalized,
                    wrapped,
                    "transport advanced after HWFinished"
                );
                self.publish_transport_snapshot();
                if self.audible_transport_sample() < audible_before {
                    if self.transport.notified_loop_wrap_sample
                        == Some(self.audible_transport_sample())
                    {
                        self.transport.notified_loop_wrap_sample = None;
                    } else {
                        self.notify_event(Event::TransportPosition(
                            self.audible_transport_sample(),
                        ))
                        .await;
                    }
                }
            }
        } else {
            tracing::debug!(
                playing = self.transport.playing,
                cycle_samples,
                "transport not advanced because transport_running is false"
            );
        }
        if self.transport.session_clip_playback_enabled && self.transport.playing {
            let before = self.transport.session_transport_sample;
            self.transport.session_transport_sample = self
                .transport
                .session_transport_sample
                .saturating_add(cycle_samples);
            tracing::debug!(
                before,
                delta = cycle_samples,
                after = self.transport.session_transport_sample,
                "session transport advanced after HWFinished"
            );
        }
        crate::cycle_trace::mark(crate::cycle_trace::TracePoint::TransportAdvanced);
        if let Some(due) = crate::cycle_trace::take_summary_due() {
            crate::cycle_trace::log_summary(due);
        }
        {
            let echoes = self.apply_modulators(self.active_transport_sample());
            self.dispatch_automation_echoes(echoes).await;
        }
        self.apply_mixosc_automation(self.active_transport_sample());
        let cycle_started = self.start_plan_cycle().await;
        // If a plan cycle is still running, its completion will request the
        // hardware cycle. Requesting here would replay stale arena buffers.
        if self.hw_worker.is_some()
            && !cycle_started
            && (self.transport.playing || self.inline_render.preview_active())
            && self.executor.cycle_complete()
        {
            self.request_hw_cycle().await;
        }
        tracing::debug!(
            cycle_started,
            hw_worker = self.hw_worker.is_some(),
            awaiting_hwfinished = self.transport.awaiting_hwfinished,
            executor_complete = self.executor.cycle_complete(),
            "HWFinished rearm decision"
        );
        #[cfg(unix)]
        {
            if self.jack_runtime.is_some() {
                self.transport.awaiting_hwfinished = true;
            }
        }
        self.transport.handling_hwfinished = false;
    }

    pub(crate) async fn check_midi_timecode_timeout(&mut self) {
        let timed_out = self.hw_midi.timecode_enabled
            && self
                .hw_midi
                .timecode_last_received
                .is_some_and(|last| last.elapsed() >= std::time::Duration::from_millis(250));
        if timed_out {
            let stop = self.hw_midi.timecode_running && self.transport.playing;
            self.hw_midi.timecode_last_received = None;
            self.hw_midi.timecode_active_device = None;
            self.hw_midi.timecode_decoders.clear();
            self.hw_midi.timecode_running = false;
            if stop {
                self.handle_stop(Action::Stop).await;
            }
        }
    }

    pub(crate) fn publish_transport_snapshot(&mut self) {
        let audible_sample = self.audible_transport_sample();
        let snapshot = self.transport.transport_snapshot_producer.write_buffer();
        snapshot.sample = audible_sample;
        snapshot.tempo_bpm = self.transport.tempo_bpm;
        snapshot.external_tempo_bpm = self.transport.external_tempo_bpm;
        snapshot.playing = self.transport.playing;
        snapshot.transport_running = self.transport.transport_running;
        snapshot.tsig_num = self.transport.tsig_num;
        snapshot.tsig_denom = self.transport.tsig_denom;
        self.transport.transport_snapshot_producer.publish();
    }
}
