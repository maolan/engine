use super::*;

impl Engine {
    pub(crate) fn clear_processing_buffers_before_playback(&mut self) {
        let state = self.state_snapshot.load_full();
        for track in state.tracks.values() {
            track.lock().clear_processing_buffers();
        }
        let plan = self.plan_slot.load();
        plan.clear_processing_buffers();
    }

    pub(crate) const TRACK_PROCESS_TIMEOUT: Duration = Duration::from_millis(250);

    #[cfg(not(unix))]
    pub(crate) fn jack_cycle_samples(&self) -> Option<usize> {
        None
    }

    pub(crate) async fn dispatch_request(&mut self, a: Action) {
        match a {
            Action::TrackOfflineBounceCancel { track_name } => {
                if let Some(job) = self.dispatch.offline_bounce_jobs.get(&track_name) {
                    job.cancel.store(true, Ordering::Relaxed);
                }
            }
            Action::TrackOfflineBounceCancelAll => {
                for job in self.dispatch.offline_bounce_jobs.values() {
                    job.cancel.store(true, Ordering::Relaxed);
                }
            }
            _ if !self.dispatch.offline_bounce_jobs.is_empty() => {
                self.dispatch.pending_requests.push_back(a);
            }
            Action::OpenAudioDevice { .. }
            | Action::OpenMidiInputDevice(_)
            | Action::OpenMidiOutputDevice(_)
            | Action::RequestMeterSnapshot
            | Action::RequestRecordingPeaks
            | Action::RequestTrackList
            | Action::RequestTransportState
            | Action::Quit
            | Action::Play
            | Action::Pause
            | Action::TransportPosition(_)
            | Action::JumpToEnd
            | Action::SetLoopEnabled(_)
            | Action::SetLoopRange(_)
            | Action::SetPunchEnabled(_)
            | Action::SetPunchRange(_)
            | Action::SetMetronomeEnabled(_)
            | Action::SetTempo(_)
            | Action::SetTimeSignature { .. }
            | Action::SetTempoMap { .. }
            | Action::SetOscEnabled(_)
            | Action::SetMidiTimecodeEnabled(_)
            | Action::SetMidiTimecodeOffset(_)
            | Action::SetMidiTimecodeOutput { .. }
            | Action::SetMidiClockEnabled(_)
            | Action::SetMidiClockOutput(_)
            | Action::SetClipPlaybackEnabled(_)
            | Action::SetRecordEnabled(_)
            | Action::SetStepRecording(_)
            | Action::SetClipIdentity { .. }
            | Action::SetClipGainDb { .. }
            | Action::SetSessionPath(_)
            | Action::ClearHistory
            | Action::BeginSessionRestore
            | Action::PianoKey { .. }
            | Action::ModifyMidiNotes { .. }
            | Action::ModifyMidiControllers { .. }
            | Action::DeleteMidiControllers { .. }
            | Action::InsertMidiControllers { .. }
            | Action::DeleteMidiNotes { .. }
            | Action::InsertMidiNotes { .. }
            | Action::SetMidiSysExEvents { .. }
            | Action::Session(_) => {
                self.handle_request(a).await;
            }
            #[cfg(all(unix, feature = "plugins"))]
            Action::ListLv2Plugins => {
                self.handle_request(a).await;
            }
            #[cfg(feature = "plugins")]
            Action::ListVst3Plugins => {
                self.handle_request(a).await;
            }
            #[cfg(feature = "plugins")]
            Action::ListClapPlugins => {
                self.handle_request(a).await;
            }
            #[cfg(feature = "plugins")]
            Action::ListClapPluginsWithCapabilities => {
                self.handle_request(a).await;
            }
            _ => {
                self.dispatch.pending_requests.push_back(a);
                if self.can_schedule_hw_cycle() {
                    self.request_hw_cycle().await;
                } else {
                    self.drain_pending_requests_if_idle().await;
                }
            }
        };
        #[cfg(feature = "plugins")]
        self.publish_clap_state_dirty().await;
    }

    pub(crate) async fn request_hw_cycle(&mut self) {
        if self.rt_inline_enabled {
            self.request_inline_cycle().await;
            return;
        }
        if self.transport.awaiting_hwfinished {
            tracing::debug!(
                playing = self.transport.playing,
                transport_running = self.transport.transport_running,
                transport_sample = self.transport.transport_sample,
                session_transport_sample = self.transport.session_transport_sample,
                cycle_samples = self.current_cycle_samples(),
                "request_hw_cycle skipped because HWFinished is still pending"
            );
            return;
        }
        crate::inline_render::mix_preview_into_hw_outs(
            &self.inline_render,
            self.executor.plan(),
            self.current_cycle_samples(),
        );
        tracing::debug!(
            playing = self.transport.playing,
            transport_running = self.transport.transport_running,
            transport_sample = self.transport.transport_sample,
            session_transport_sample = self.transport.session_transport_sample,
            cycle_samples = self.current_cycle_samples(),
            "request_hw_cycle sending TracksFinished"
        );
        self.apply_hw_out_gain_and_meter().await;
        self.publish_meter_snapshot_if_due();
        if let Some((after_frames, loop_start, cycle_end_sample)) =
            self.scheduled_loop_wrap_for_next_cycle()
        {
            self.transport.notified_loop_wrap_sample = Some(cycle_end_sample);
            self.notify_event(Event::TransportPositionAt {
                sample: loop_start,
                after_frames,
            })
            .await;
        } else {
            self.transport.notified_loop_wrap_sample = None;
        }
        if let Some(worker) = &self.hw_worker {
            if !self.hw_midi.pending_hw_midi_out_events_by_device.is_empty() {
                let out_events =
                    std::mem::take(&mut self.hw_midi.pending_hw_midi_out_events_by_device);
                if let Some(service) = &self.hw_midi.service {
                    service.track(self.sample_rate(), out_events);
                } else if let Err(e) = worker.tx.send(Message::HWMidiOutEvents(out_events)).await {
                    error!("Error sending HWMidiOutEvents {e}");
                }
            }
            match worker.tx.send(Message::TracksFinished).await {
                Ok(_) => {
                    self.transport.awaiting_hwfinished = true;
                    crate::cycle_trace::mark(crate::cycle_trace::TracePoint::GoSent);
                }
                Err(e) => {
                    error!("Error sending TracksFinished {e}");
                }
            }
        }
    }

    pub(crate) fn task_track(task: &ProcessTask) -> &TrackHandle {
        match task {
            ProcessTask::Track(t) | ProcessTask::FolderInput(t) | ProcessTask::FolderOutput(t) => t,
            #[cfg(feature = "plugins")]
            ProcessTask::Plugin { track, .. } => track,
        }
    }

    pub(crate) fn task_track_name(task: &ProcessTask) -> String {
        Self::task_track(task).lock().name.clone()
    }

    /// Pushes the current transport state into the task's track before the
    /// task is dispatched.
    ///
    /// The transport sample itself is NOT pushed here: it travels through the
    /// shared lock-free `transport_sample_snapshot`, which is mirrored from
    /// `transport_sample`/`session_transport_sample` on every dispatch (also
    /// on the generation fast path) and read by the worker at task start.
    /// Only the session-vs-main choice and the remaining pushed fields are
    /// generation-gated.
    ///
    /// INVARIANT: `self.transport.prepare_generation` must be bumped (via
    /// `bump_prepare_generation`) at every mutation of any field pushed
    /// here — `session_clip_playback_enabled`, `playing`,
    /// `loop_enabled`, `loop_range_samples`, `tempo_bpm`, `tsig_num`,
    /// `tsig_denom`, `clip_playback_enabled`, and `record_enabled`. A missed
    /// bump leaves tracks holding stale transport state until some other
    /// bump; an extra bump only costs one redundant push per track. A
    /// per-cycle advance of `transport_sample`/`session_transport_sample`
    /// does NOT bump the generation; the mirrored snapshot carries it.
    ///
    /// The atomic loads/stores below and the stores inside the lock all run
    /// on the dispatcher thread; workers only reach `last_prepare_generation`
    /// through this same path, so a stale comparison (e.g. a track added
    /// mid-generation) self-heals on the next dispatch.
    pub(crate) fn prepare_task_track(&self, task: &ProcessTask) {
        let track = match task {
            ProcessTask::Track(t) | ProcessTask::FolderInput(t) | ProcessTask::FolderOutput(t) => t,
            #[cfg(feature = "plugins")]
            ProcessTask::Plugin { track, .. } => track,
        };
        // Mirror the dispatcher-thread transport positions into the shared
        // snapshot before this dispatch's tasks can run. Release stores; the
        // worker's Acquire load at task start is ordered by the node-job
        // channel handoff.
        self.transport.transport_sample_snapshot.mirror(
            self.transport.transport_sample,
            self.transport.session_transport_sample,
        );
        if track.transport_sample_snapshot().is_none() {
            // First dispatch after an explicit detach (offline bounce or
            // freeze render repositioned the track): re-attach. Cheap atomic
            // check on the fast path.
            track
                .attach_transport_sample_snapshot(self.transport.transport_sample_snapshot.clone());
        }
        if track.last_prepare_generation() == self.transport.prepare_generation {
            // Already pushed for this generation; skip the track lock. The
            // RT worker marks the track `processing` at task start, so the
            // `set_processing(true)` below (and the lock) are unnecessary
            // here.
            return;
        }
        let mut t = track.lock();
        self.transport.transport_sample_snapshot.set_use_session(
            self.transport.session_clip_playback_enabled && self.transport.playing,
        );
        t.set_loop_config(
            self.transport_loop_enabled(),
            self.transport.loop_range_samples,
        );
        t.set_transport_timing(
            self.transport.tempo_bpm,
            self.transport.tsig_num,
            self.transport.tsig_denom,
        );
        t.set_clip_playback_enabled(self.transport.clip_playback_enabled && self.transport.playing);
        t.set_session_clip_playback_enabled(
            self.transport.session_clip_playback_enabled && self.transport.playing,
        );
        t.set_record_tap_enabled(self.transport.playing && self.recording.record_enabled);
        t.audio.set_processing(true);
        t.mark_prepare_pushed(self.transport.prepare_generation);
    }

    pub(crate) fn bump_prepare_generation(&mut self) {
        self.transport.prepare_generation += 1;
    }

    /// Dispatch queued node jobs to ready workers, buffering the rest until
    /// a worker reports `Ready`. Returns true if the cycle completed while
    /// dispatching (only possible via abandoned nodes).
    pub(crate) async fn dispatch_node_jobs(&mut self, jobs: Vec<crate::executor::NodeJob>) -> bool {
        self.pending_node_jobs.extend(jobs);
        let mut cycle_complete = false;
        while !self.pending_node_jobs.is_empty() {
            let Some(worker_index) = self.take_ready_worker_index() else {
                break;
            };
            let Some(job) = self.pending_node_jobs.pop_front() else {
                break;
            };
            if let Some(crate::render_plan::Op::Task { task, .. }) =
                job.plan.nodes.get(job.node as usize)
            {
                self.prepare_task_track(task);
            }
            let worker = &mut self.workers[worker_index];
            if let Some(node_job_tx) = worker.node_job_tx.as_mut() {
                match node_job_tx.push(job) {
                    Ok(()) => {
                        if let Some(thread) = &worker.node_thread {
                            thread.unpark();
                        }
                    }
                    Err(rtrb::PushError::Full(job)) => {
                        self.pending_node_jobs.push_front(job);
                        self.push_ready_worker(worker_index);
                        break;
                    }
                }
            } else {
                let node = job.node;
                error!("Worker {worker_index} has no node-job mailbox");
                let outcome = self.executor.abandon_node(node, Instant::now());
                self.log_silenced_nodes(&outcome.silenced);
                cycle_complete |= outcome.cycle_complete;
                self.pending_node_jobs.extend(outcome.jobs);
            }
        }
        cycle_complete
    }
}
