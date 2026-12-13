use super::*;

impl<B: Backend> HwWorker<B> {
    /// Handle one worker message in the legacy loop. Returns true when the
    /// worker should exit (Quit or a failed cycle task).
    pub(super) async fn handle_legacy_msg(&mut self, msg: Message) -> bool {
        match msg {
            Message::Request(crate::message::Action::Quit) => {
                self.driver_mut().request_stop();
                self.flush_pending_midi_out().await;
                self.shutdown_midi();
                self.driver_mut().close_fds();
                self.driver_mut().request_stop();
                return true;
            }
            Message::TracksFinished => {
                crate::cycle_trace::mark(crate::cycle_trace::TracePoint::GoReceived);
                if self.inline_render.is_none() {
                    self.drain_midi_input().await;
                }
                // The cycle blocks for a full audio period; run it on a
                // blocking thread with per-cycle RT priority instead of
                // stalling the async worker task (see work_async).
                let stop_signaller = self.driver.as_ref().and_then(|d| d.stop_signaller());
                let driver = self
                    .driver
                    .take()
                    .expect("driver is only absent while a cycle is running");
                let inline = self.inline_render.clone();
                let mut cycle =
                    tokio::task::spawn_blocking(move || Self::run_cycle_blocking(driver, inline));
                self.flush_pending_midi_out().await;
                // Watch for Quit while the cycle runs: a cycle blocked on
                // device I/O would otherwise deadlock shutdown, because
                // request_stop is only reachable from message handling.
                // Non-Quit messages are buffered and handled once the
                // cycle returns.
                let mut quit_pending = false;
                let mut buffered: Vec<Message> = Vec::new();
                let outcome = loop {
                    tokio::select! {
                        res = &mut cycle => break res,
                        msg = self.rx.recv() => match msg {
                            Some(m) => {
                                if matches!(m, Message::Request(crate::message::Action::Quit)) {
                                    if !quit_pending
                                        && let Some(flag) = &stop_signaller {
                                            flag.store(true, Ordering::Release);
                                        }
                                    quit_pending = true;
                                }
                                buffered.push(m);
                            }
                            None => {
                                if !quit_pending
                                    && let Some(flag) = &stop_signaller {
                                        flag.store(true, Ordering::Release);
                                    }
                                quit_pending = true;
                            }
                        },
                    }
                };
                match outcome {
                    Ok((driver, result)) => {
                        self.driver = Some(driver);
                        self.publish_capture_frame();
                        self.publish_xruns().await;
                        if let Err(e) = result {
                            error!("{} assist cycle error: {}", B::LABEL, e);
                            if let Err(send_error) = self
                                .tx
                                .send(Message::Response(Err(format!(
                                    "{} assist cycle error: {}",
                                    B::LABEL,
                                    e
                                ))))
                                .await
                            {
                                error!(
                                    "{} failed to report assist cycle error: {send_error}",
                                    B::LABEL
                                );
                            }
                        }
                    }
                    Err(e) => {
                        error!("{} cycle task failed: {}", B::LABEL, e);
                        return true;
                    }
                }
                if quit_pending {
                    self.driver_mut().request_stop();
                    self.flush_pending_midi_out().await;
                    self.shutdown_midi();
                    self.driver_mut().close_fds();
                    self.driver_mut().request_stop();
                    return true;
                }
                crate::cycle_trace::mark(crate::cycle_trace::TracePoint::HwCycleEnd);
                crate::cycle_trace::mark(crate::cycle_trace::TracePoint::HwFinishedSent);
                if let Err(e) = self.tx.send(Message::HWFinished).await {
                    error!(
                        "{} worker failed to send HWFinished to engine: {}",
                        B::LABEL,
                        e
                    );
                }
                for m in buffered {
                    // Boxed to allow the recursive call (async fn).
                    if Box::pin(self.handle_legacy_msg(m)).await {
                        return true;
                    }
                }
            }
            Message::HWMidiOutEvents(mut events) => {
                self.pending_midi_out_events.append(&mut events);
                self.pending_midi_out_sorted = false;
                // Stopped transport means no cycles and no TracksFinished
                // to flush on; write immediately (panic All-Sound-Off).
                if !self.playing {
                    self.flush_pending_midi_out().await;
                }
            }
            Message::ClearHWMidiOutEvents => {
                if let Some(service) = &self.midi_service {
                    service.clear_track();
                }
                self.midi_out_generation.fetch_add(1, Ordering::AcqRel);
                self.pending_midi_out_events.clear();
                self.pending_midi_out_sorted = true;
            }
            Message::HWSetPlaying(playing) => {
                self.playing = playing;
                if !playing {
                    self.midi_out_generation.fetch_add(1, Ordering::AcqRel);
                }
                self.driver_mut().set_playing(playing);
            }
            Message::HWZeroFillBuffers => {
                self.driver_mut().zero_fill_hw_buffers();
            }
            Message::HWSetOutputGainBalance { gain, balance } => {
                self.driver_mut().set_output_gain_balance(gain, balance);
            }
            Message::HWOpenMidiInputDevice(device) => {
                let result = self.lock_midi_hub().open_input(&device);
                let action = crate::message::Action::OpenMidiInputDevice(device);
                if let Err(e) = self
                    .tx
                    .send(Message::Response(result.map(|_| action)))
                    .await
                {
                    error!("{} failed to report MIDI input open result: {e}", B::LABEL);
                }
            }
            Message::HWOpenMidiOutputDevice(device) => {
                let result = self.lock_midi_hub().open_output(&device);
                let action = crate::message::Action::OpenMidiOutputDevice(device);
                if let Err(e) = self
                    .tx
                    .send(Message::Response(result.map(|_| action)))
                    .await
                {
                    error!("{} failed to report MIDI output open result: {e}", B::LABEL);
                }
            }
            Message::HWCloseMidiDevices => {
                self.lock_midi_hub().close_all();
            }
            _ => {}
        }
        false
    }

    pub(super) async fn flush_pending_midi_out(&mut self) {
        if self.pending_midi_out_events.is_empty() {
            return;
        }
        if !self.pending_midi_out_sorted {
            self.pending_midi_out_events.sort_by(|a, b| {
                a.event
                    .frame
                    .cmp(&b.event.frame)
                    .then_with(|| a.device.cmp(&b.device))
            });
            self.pending_midi_out_sorted = true;
        }
        let events = std::mem::take(&mut self.pending_midi_out_events);
        if let Some(service) = &self.midi_service {
            if self.playing {
                service.track(
                    self.driver
                        .as_ref()
                        .map_or(48_000.0, |d| f64::from(d.sample_rate().max(1))),
                    events,
                );
            } else {
                service.immediate(events);
            }
            return;
        }
        if !self.playing {
            self.lock_midi_hub()
                .write_events_blocking(&events, Duration::from_millis(10));
            return;
        }
        let sample_rate = self
            .driver
            .as_ref()
            .map_or(48_000.0, |driver| f64::from(driver.sample_rate().max(1)));
        let midi_hub = self.midi_hub.clone();
        let midi_out_generation = self.midi_out_generation.clone();
        let generation = midi_out_generation.load(Ordering::Acquire);
        tokio::spawn(async move {
            let start = tokio::time::Instant::now();
            let mut index = 0;
            while index < events.len() {
                let frame = events[index].event.frame;
                let target = start + Duration::from_secs_f64(f64::from(frame) / sample_rate);
                tokio::time::sleep_until(target).await;
                if midi_out_generation.load(Ordering::Acquire) != generation {
                    return;
                }
                let mut end = index + 1;
                while end < events.len() && events[end].event.frame == frame {
                    end += 1;
                }
                midi_hub
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .write_events_blocking(&events[index..end], Duration::from_millis(10));
                index = end;
            }
        });
    }

    pub(super) async fn drain_midi_input(&mut self) {
        if B::SEPARATE_MIDI {
            return;
        }
        let mut midi_in_events = Vec::with_capacity(64);
        self.lock_midi_hub().read_events_into(&mut midi_in_events);
        if midi_in_events.is_empty() {
            return;
        }
        spread_hw_event_frames(&mut midi_in_events, self.cycle_frames);
        if let Err(e) = self.tx.send(Message::HWMidiEvents(midi_in_events)).await {
            error!("{} failed to forward hardware MIDI input: {e}", B::LABEL);
        }
    }

    pub(super) fn shutdown_midi(&mut self) {
        if let Some(service) = self.midi_service.take() {
            service.shutdown();
        }
        self.midi_stop.store(true, Ordering::Release);
        self.midi_out_generation.fetch_add(1, Ordering::AcqRel);
        let mut hub = self.lock_midi_hub();
        hub.wake_input_waiter();
        hub.close_all();
    }

    #[cfg(unix)]
    pub(super) async fn shutdown_quit(&mut self) {
        self.driver_mut().request_stop();
        self.flush_pending_midi_out().await;
        self.shutdown_midi();
        self.driver_mut().close_fds();
        self.driver_mut().request_stop();
    }

    #[cfg(unix)]
    pub(super) fn shutdown_channel_closed(&mut self) {
        self.driver_mut().request_stop();
        self.shutdown_midi();
        self.driver_mut().close_fds();
        self.driver_mut().request_stop();
    }
}
