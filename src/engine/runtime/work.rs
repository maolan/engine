use super::*;

impl Engine {
    pub async fn work(&mut self) {
        // Wake immediately when a fixed-thread node worker pushes a result;
        // a slower periodic tick still force-completes timed-out nodes.
        let mut timeout_tick = tokio::time::interval(Duration::from_millis(10));
        timeout_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let message = tokio::select! {
                message = self.rx.recv() => {
                    let Some(message) = message else {
                        break;
                    };
                    tracing::debug!(?message, "engine work loop received message");
                    Some(message)
                }
                _ = self.node_result_notify.notified() => {
                    tracing::trace!("engine work loop woken by node result");
                    None
                }
                _ = timeout_tick.tick() => {
                    tracing::trace!("engine work loop timeout tick");
                    None
                }
            };
            self.poll_node_worker_results().await;
            self.poll_jack_hw_finished().await;
            #[cfg(feature = "plugins")]
            self.poll_stopped_plugin_parameter_echoes().await;
            #[cfg(feature = "plugins")]
            if !self.transport.playing && !self.transport.transport_running {
                self.publish_clap_state_dirty().await;
            }
            self.on_executor_tick().await;
            self.check_midi_timecode_timeout().await;
            let Some(message) = message else {
                continue;
            };
            match message {
                Message::Ready(id) => {
                    // A bounce worker's terminal Ready cleans up its job even
                    // when the OfflineBounceFinished payload was an Err
                    // without a track name.
                    if let Some(track_name) = self.dispatch.bounce_worker_tracks.remove(&id) {
                        self.dispatch.offline_bounce_jobs.remove(&track_name);
                    }
                    self.push_ready_worker(id);
                    if self.dispatch_node_jobs(Vec::new()).await {
                        self.on_all_tracks_finished().await;
                    }
                    self.drain_pending_requests_if_idle().await;
                }
                Message::NodeDone {
                    worker_id,
                    epoch,
                    node,
                    parameter_updates,
                    latency_changed,
                } => {
                    self.on_node_done(worker_id, epoch, node, parameter_updates, latency_changed)
                        .await;
                }
                Message::Channel(s) => {
                    self.clients.push(s);
                }
                Message::Response(result) => {
                    self.notify_clients(result).await;
                }

                Message::Request(a) => {
                    self.dispatch_request(a).await;
                    // Any request may have changed the topology; the builder
                    // coalesces bursts into a single plan rebuild.
                    self.plan_builder.mark_dirty();
                }
                Message::OscRequest { action, reply_to } => {
                    tracing::debug!(%reply_to, ?action, "engine received OscRequest");
                    self.osc_reply_target = Some(reply_to);
                    self.dispatch_request(action).await;
                    self.osc_reply_target = None;
                    self.plan_builder.mark_dirty();
                }
                Message::OfflineBounceFinished { result } => {
                    // The terminal Ready releases ownership of the graph on
                    // success, cancellation, and error alike.
                    self.notify_clients(result).await;
                }
                Message::Event(event @ Event::AudioXruns { .. }) => {
                    self.notify_event(event).await;
                }
                Message::HWFinished => {
                    self.handle_hw_finished().await;
                    self.drain_iodelay_report().await;
                }
                Message::TimedMidiInput(at, mut events) => {
                    self.handle_timed_sync_events(&events, at).await;
                    if self.transport.playing {
                        let state = self.state_snapshot.load_full();
                        for event in &events {
                            for route in self
                                .hw_midi
                                .midi_hw_in_routes
                                .iter()
                                .filter(|r| r.device == event.device)
                            {
                                if let Some(track) = state.tracks.get(&route.to_track)
                                    && track
                                        .hardware_midi_input()
                                        .push((route.to_port, at, event.event.clone()))
                                        .is_err()
                                {
                                    tracing::warn!("track MIDI input queue full");
                                }
                            }
                        }
                    }
                    self.route_hw_midi_input(&mut events, false).await;
                }
                Message::HWMidiEvents(mut events) => {
                    // Events from the hw worker's between-cycle drains; they
                    // are buffered for the track-port push (which the pool
                    // path runs in `handle_hw_finished` and the inline path
                    // runs in the Go sender). Events forwarded by the inline
                    // cycle thread arrive via `drain_inline_outcome` already
                    // delivered to the ports and call this with
                    // `buffer_for_ports = false`.
                    self.handle_hw_midi_in_events(&mut events, true).await;
                }
                Message::StartAudioPreview {
                    samples,
                    channels,
                    start_sample,
                } => {
                    self.inline_render
                        .publish_preview(samples, channels, start_sample);
                    self.meters.meter_decay_after_stop = None;
                    self.set_hw_playing(true).await;
                    if !self.transport.awaiting_hwfinished && self.executor.cycle_complete() {
                        self.request_hw_cycle().await;
                    }
                }
                Message::StopAudioPreview => {
                    self.inline_render.clear_preview();
                }
                _ => {}
            }
        }
    }
}
