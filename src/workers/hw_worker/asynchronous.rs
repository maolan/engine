use super::*;

impl<B: Backend> HwWorker<B> {
    /// Handle one worker message outside of a running cycle. `cycle_tx` and
    /// `cycle_running` let `TracksFinished` launch a cycle. Returns true when
    /// the worker should exit (Quit or a closed channel).
    #[cfg(unix)]
    pub(super) async fn handle_async_msg(
        &mut self,
        msg: Message,
        cycle_tx: &tokio::sync::mpsc::Sender<(B::Driver, Result<(), String>)>,
        cycle_running: &mut bool,
    ) -> bool {
        match msg {
            Message::Request(crate::message::Action::Quit) => {
                self.driver_mut().request_stop();
                self.shutdown_quit().await;
                return true;
            }
            Message::TracksFinished => {
                crate::cycle_trace::mark(crate::cycle_trace::TracePoint::GoReceived);
                // Inline render drains MIDI input on the cycle thread, right
                // after the capture read, so events reach the render in the
                // same cycle instead of one cycle late.
                if self.inline_render.is_none() {
                    self.drain_midi_input().await;
                }
                if !*cycle_running {
                    *cycle_running = true;
                    let tx = cycle_tx.clone();
                    let driver = self
                        .driver
                        .take()
                        .expect("driver is only absent while a cycle is running");
                    let inline = self.inline_render.clone();
                    tokio::task::spawn_blocking(move || {
                        if let Err(e) = tx.blocking_send(Self::run_cycle_blocking(driver, inline)) {
                            error!(
                                "{} failed to return completed hardware cycle: {e}",
                                B::LABEL
                            );
                        }
                    });
                }
                self.flush_pending_midi_out().await;
            }
            Message::HWMidiOutEvents(mut events) => {
                self.pending_midi_out_events.append(&mut events);
                self.pending_midi_out_sorted = false;
                // Stopped transport means no cycles and no
                // TracksFinished to flush on; write immediately so
                // e.g. panic All-Sound-Off reaches the device.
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

    #[cfg(unix)]
    pub(super) async fn work_async(&mut self) {
        let mut cycle_running = false;
        let mut quit_pending = false;
        // Messages received while a cycle is in flight cannot be handled (the
        // driver lives on the blocking thread), so they are buffered here and
        // replayed once the cycle returns. Dropping them instead would lose
        // e.g. MIDI device opens sent right after the audio device opens.
        let mut buffered: Vec<Message> = Vec::new();
        // Stop flag the worker can raise while a cycle owns the driver, so
        // a cycle blocked on device I/O unwinds promptly instead of
        // deadlocking shutdown (Quit cannot reach `request_stop` while the
        // message handler waits for the cycle to finish).
        let stop_signaller = self.driver.as_ref().and_then(|d| d.stop_signaller());
        let (cycle_tx, mut cycle_rx) =
            tokio::sync::mpsc::channel::<(B::Driver, Result<(), String>)>(1);
        let mut midi_input_poll = tokio::time::interval(MIDI_INPUT_POLL_INTERVAL);
        loop {
            tokio::select! {
                // While a cycle is in flight the driver lives on the blocking
                // thread, so regular messages are handled once the cycle
                // returns. Quit is the exception: it must interrupt a cycle
                // that never returns (e.g. a stalled device), so it is
                // received here and turned into the shared stop flag the
                // cycle polls.
                msg = self.rx.recv() => {
                    if cycle_running {
                        match msg {
                            Some(Message::Request(crate::message::Action::Quit)) | None => {
                                if let Some(flag) = &stop_signaller {
                                    flag.store(true, Ordering::Release);
                                }
                                quit_pending = true;
                            }
                            Some(m) => buffered.push(m),
                        }
                        continue;
                    }
                    let msg = match msg {
                        Some(m) => m,
                        None => {
                            self.driver_mut().request_stop();
                            self.shutdown_channel_closed();
                            return;
                        }
                    };
                    if self
                        .handle_async_msg(msg, &cycle_tx, &mut cycle_running)
                        .await
                    {
                        return;
                    }
                }
                result = cycle_rx.recv(), if cycle_running => {
                    cycle_running = false;
                    if let Some((driver, result)) = result {
                        self.driver = Some(driver);
                        if let Err(e) = result {
                            error!("{} cycle error: {}", B::LABEL, e);
                            if let Err(send_error) = self.tx.send(Message::Response(Err(format!(
                                "{} cycle error: {}", B::LABEL, e
                            )))).await {
                                error!("{} failed to report cycle error: {send_error}", B::LABEL);
                            }
                        }
                    }
                    if quit_pending {
                        self.shutdown_quit().await;
                        return;
                    }
                    self.publish_capture_frame();
                        self.publish_xruns().await;
                    crate::cycle_trace::mark(crate::cycle_trace::TracePoint::HwCycleEnd);
                    crate::cycle_trace::mark(crate::cycle_trace::TracePoint::HwFinishedSent);
                    if let Err(e) = self.tx.send(Message::HWFinished).await {
                        error!("{} worker failed to send HWFinished: {}", B::LABEL, e);
                    }
                    for m in std::mem::take(&mut buffered) {
                        if self
                            .handle_async_msg(m, &cycle_tx, &mut cycle_running)
                            .await
                        {
                            return;
                        }
                        if cycle_running {
                            // A buffered TracksFinished started a new cycle;
                            // the rest waits for it to return.
                            break;
                        }
                    }
                }
                // Hardware MIDI input must flow even while the transport is
                // stopped (MIDI learn, monitoring, external controllers);
                // while playing, input is drained every cycle on
                // TracksFinished and this is an extra non-blocking read.
                _ = midi_input_poll.tick(), if !cycle_running => {
                    self.drain_midi_input().await;
                }
            }
        }
    }

    pub(super) async fn work_legacy(&mut self) {
        let mut midi_input_poll = tokio::time::interval(MIDI_INPUT_POLL_INTERVAL);
        loop {
            let msg = tokio::select! {
                msg = self.rx.recv() => match msg {
                    Some(msg) => msg,
                    None => {
                        self.driver_mut().request_stop();
                        self.shutdown_midi();
                        self.driver_mut().close_fds();
                        return;
                    }
                },
                // Keep hardware MIDI input flowing while the transport is
                // stopped; see work_async.
                _ = midi_input_poll.tick() => {
                    self.drain_midi_input().await;
                    continue;
                }
            };
            if self.handle_legacy_msg(msg).await {
                return;
            }
        }
    }
}
