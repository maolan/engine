use super::*;
#[cfg(target_os = "openbsd")]
use crate::hw::sndio::{HwDriver, HwOptions, MidiHub};
#[cfg(target_os = "openbsd")]
use crate::workers::sndio_worker::HwWorker;
use crate::{
    history::UndoEntry,
    message::{Action, Message, ProcessTask},
    state::TrackHandle,
};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tracing::error;

impl Engine {
    /// Zero every track's reusable buffers and the current render plan's
    /// arena/delay lines. Only callable with no plan cycle in flight; the
    /// engine invokes it from `start_plan_cycle` (dispatcher thread) when a
    /// transport-start path requested it, never mid-cycle from the async
    /// transport path.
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

    pub(crate) async fn start_plan_cycle(&mut self) -> bool {
        if self.rt_inline_enabled {
            // The render executes on the cycle thread; the Go sender
            // prepares the plan's task tracks and arms the render flag.
            self.request_inline_cycle().await;
            return false;
        }
        // While a bounce job exists, plan cycles are suspended: the bounce
        // worker renders through live track bodies and must be their only
        // mutator (LOCKLESS.md Phase 5, 5b-iii).
        if !self.transport.playing
            || !self.executor.cycle_complete()
            || !self.dispatch.offline_bounce_jobs.is_empty()
        {
            return false;
        }
        self.refresh_realtime_infection();
        self.ensure_metronome_wiring();
        if self.transport.clear_processing_buffers_pending {
            // No cycle can be in flight here (`cycle_complete` was checked
            // above), so zeroing track/plan buffers is race-free. This is the
            // cycle-safe counterpart of the transport-start request.
            self.transport.clear_processing_buffers_pending = false;
            self.clear_processing_buffers_before_playback();
        }
        let jobs = self.executor.start_cycle(Instant::now());
        let completed = self.dispatch_node_jobs(jobs).await;
        crate::cycle_trace::mark(crate::cycle_trace::TracePoint::RenderDispatched);
        if completed {
            self.on_all_tracks_finished().await;
            return true;
        }
        false
    }

    /// Handle a worker completion: cascade the executor, publish meters and
    /// parameter echoes, force timed-out nodes, and finish the cycle when
    /// all nodes are done.
    pub(crate) async fn on_node_done(
        &mut self,
        worker_id: usize,
        epoch: u64,
        node: u32,
        parameter_updates: Vec<Action>,
        latency_changed: bool,
    ) {
        self.push_ready_worker(worker_id);
        let mut complete = self.dispatch_node_jobs(Vec::new()).await;
        if epoch != self.executor.epoch() {
            tracing::debug!(
                "dropping stale NodeDone (epoch {} vs {}) for node {}",
                epoch,
                self.executor.epoch(),
                node
            );
            return;
        }
        if latency_changed {
            self.publish_state_snapshot();
            self.plan_builder.mark_dirty();
        }
        let plan = self.executor.plan().clone();
        if let Some(crate::render_plan::Op::Task { task, .. }) = plan.nodes.get(node as usize) {
            let output_linear = Self::task_track(task).lock().output_meter_linear();
            let track_name = Self::task_track_name(task);
            self.meters
                .track_meter_linear_by_track
                .insert(track_name, output_linear);
        }
        for action in parameter_updates {
            self.notify_clients(Ok(action)).await;
        }
        let now = Instant::now();
        let (jobs, done) = self.executor.on_node_done(epoch, node, now);
        complete |= done;
        complete |= self.dispatch_node_jobs(jobs).await;
        let outcome = self
            .executor
            .force_timeouts(now, Self::TRACK_PROCESS_TIMEOUT);
        self.log_silenced_nodes(&outcome.silenced);
        complete |= self.dispatch_node_jobs(outcome.jobs).await;
        complete |= outcome.cycle_complete;
        if complete {
            self.on_all_tracks_finished().await;
        }
    }

    pub(crate) async fn poll_node_worker_results(&mut self) {
        let mut results = Vec::new();
        for worker in &mut self.workers {
            if let Some(rx) = worker.node_result_rx.as_mut() {
                while let Ok(result) = rx.pop() {
                    results.push(result);
                }
            }
        }
        for result in results {
            self.on_node_done(
                result.worker_id,
                result.epoch,
                result.node,
                result.parameter_updates,
                result.latency_changed,
            )
            .await;
        }
    }

    pub(crate) async fn poll_jack_hw_finished(&mut self) {
        #[cfg(unix)]
        {
            let finished = self
                .jack_runtime
                .as_ref()
                .map(|jack| jack.take_hw_finished_count())
                .unwrap_or(0);
            if finished > 0 {
                self.handle_hw_finished().await;
            }
        }
    }

    /// Periodic tick (called from the engine loop's interval): force
    /// timed-out nodes even when no worker message arrives.
    pub(crate) async fn on_executor_tick(&mut self) {
        if self.executor.cycle_complete() {
            return;
        }
        let outcome = self
            .executor
            .force_timeouts(Instant::now(), Self::TRACK_PROCESS_TIMEOUT);
        self.log_silenced_nodes(&outcome.silenced);
        let mut complete = self.dispatch_node_jobs(outcome.jobs).await;
        complete |= outcome.cycle_complete;
        if complete {
            self.on_all_tracks_finished().await;
        }
    }

    pub(crate) fn log_silenced_nodes(&self, silenced: &[u32]) {
        for &node in silenced {
            let plan = self.executor.plan();
            let name = match plan.nodes.get(node as usize) {
                Some(crate::render_plan::Op::Task { task, .. }) => Self::task_track_name(task),
                _ => format!("node {node}"),
            };
            tracing::warn!(
                "Node {} ('{}') exceeded process timeout ({} ms); forced silent completion for cycle",
                node,
                name,
                Self::TRACK_PROCESS_TIMEOUT.as_millis()
            );
        }
    }

    pub(crate) async fn on_all_tracks_finished(&mut self) {
        crate::cycle_trace::mark(crate::cycle_trace::TracePoint::RenderEnd);
        // Hand deferred bounce jobs to their workers now that no plan cycle
        // is in flight (see handle_track_offline_bounce).
        self.collect_hw_midi_out_for_next_cycle();
        self.handoff_pending_bounce_starts().await;
        self.request_hw_cycle().await;
    }

    pub(crate) async fn handle_request(&mut self, a: Action) {
        match a {
            Action::Log { source, message } => {
                self.notify_event(Event::Log { source, message }).await;
            }
            Action::Undo => {
                let actions = match self.history.undo() {
                    Some(actions) => actions,
                    None => {
                        self.notify_clients(Ok(Action::Undo)).await;
                        self.notify_event(Event::HistoryState {
                            dirty: self.history.is_dirty(),
                        })
                        .await;
                        return;
                    }
                };

                let was_suspended = self.history_suspended;
                self.history_suspended = true;
                for action in actions {
                    self.handle_request_inner(action, false).await;
                }
                self.history_suspended = was_suspended;
                self.notify_clients(Ok(Action::Undo)).await;
                self.notify_event(Event::HistoryState {
                    dirty: self.history.is_dirty(),
                })
                .await;
            }
            Action::Redo => {
                let actions = match self.history.redo() {
                    Some(actions) => actions,
                    None => {
                        self.notify_clients(Ok(Action::Redo)).await;
                        self.notify_event(Event::HistoryState {
                            dirty: self.history.is_dirty(),
                        })
                        .await;
                        return;
                    }
                };

                let was_suspended = self.history_suspended;
                self.history_suspended = true;
                for action in actions {
                    self.handle_request_inner(action, false).await;
                }
                self.history_suspended = was_suspended;
                self.notify_clients(Ok(Action::Redo)).await;
                self.notify_event(Event::HistoryState {
                    dirty: self.history.is_dirty(),
                })
                .await;
            }
            Action::ApplyGroupedActions(actions) => {
                self.handle_request_inner(Action::BeginHistoryGroup, true)
                    .await;
                for action in actions {
                    self.handle_request_inner(action, true).await;
                }
                self.handle_request_inner(Action::EndHistoryGroup, true)
                    .await;
            }
            Action::Session(_) => {
                self.handle_request_inner(a, false).await;
            }
            other => {
                self.handle_request_inner(other, true).await;
            }
        }
        self.publish_state_snapshot();
    }

    #[inline]
    pub(crate) fn box_bool<'a>(
        fut: impl std::future::Future<Output = bool> + Send + 'a,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        Box::pin(fut)
    }

    pub(crate) async fn handle_request_inner(
        &mut self,
        mut action_to_process: Action,
        record_history: bool,
    ) {
        let a = action_to_process.clone();
        let suppress_timing_history = self.transport.playing
            && matches!(
                &action_to_process,
                Action::SetTempo(_) | Action::SetTimeSignature { .. } | Action::SetTempoMap { .. }
            );
        let mut inverse_actions = self.prepare_inverse_actions(
            &action_to_process,
            record_history,
            suppress_timing_history,
        );

        match action_to_process {
            // Transport: play/pause/stop, position, loop, punch, metronome,
            // tempo/tempo map, OSC enable.
            Action::Play
            | Action::Pause
            | Action::Stop
            | Action::SessionPlay
            | Action::JumpToEnd
            | Action::TransportPosition(..)
            | Action::SetLoopEnabled(_)
            | Action::SetLoopRange(..)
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
            | Action::SetMidiClockOutput(_) => {
                if self.handle_transport_request(a.clone()).await {
                    return;
                }
            }
            // Recording: record enable, step recording, input arming.
            Action::SetRecordEnabled(..)
            | Action::SetStepRecording(_)
            | Action::TrackToggleArm(..) => {
                if self.handle_recording_request(a.clone()).await {
                    return;
                }
            }
            // Session view: clip/scene runtime, session path, session slots.
            Action::Session(_)
            | Action::SetClipPlaybackEnabled(_)
            | Action::SetSessionClipPlaybackEnabled(_)
            | Action::SetSessionPath(_)
            | Action::SessionArmMidiLearn { .. }
            | Action::TrackSetSessionSlot { .. }
            | Action::TrackSetSessionSlotGroove { .. }
            | Action::TrackSetSessionSlotPlayEnabled { .. }
            | Action::TrackSetSessionSlotStopEnabled { .. } => {
                if self.handle_session_request(a.clone()).await {
                    return;
                }
            }
            // Offline bounce.
            Action::TrackOfflineBounce { .. }
            | Action::TrackOfflineBounceCancel { .. }
            | Action::TrackOfflineBounceCancelAll
            | Action::TrackOfflineBounceCanceled { .. }
            | Action::TrackOfflineBounceProgress { .. }
            | Action::StemsOfflineBounce { .. }
            | Action::StemsOfflineBounced { .. }
            | Action::StemsOfflineBounceCanceled
            | Action::StemsOfflineBounceProgress { .. } => {
                if self.handle_bounce_request(a.clone()).await {
                    return;
                }
            }
            // Meters.
            Action::RequestMeterSnapshot => {
                if self.handle_meter_request(a.clone()).await {
                    return;
                }
            }
            // Modulators and track automation.
            Action::SetModulators(_)
            | Action::SetTrackAutomationLanes { .. }
            | Action::TrackAutomationToggleLane { .. }
            | Action::TrackAutomationInsertPoint { .. }
            | Action::TrackAutomationDeletePoint { .. }
            | Action::TrackAutomationSetMode { .. }
            | Action::TrackAutomationLevel(..)
            | Action::TrackAutomationBalance(..) => {
                if self.handle_automation_request(a.clone()).await {
                    return;
                }
            }
            // Read-only queries.
            Action::RequestRecordingPeaks
            | Action::RequestTrackList
            | Action::RequestTransportState
            | Action::RequestSessionDiagnostics
            | Action::RequestMidiLearnMappingsReport => {
                if self.handle_query_request(a.clone()).await {
                    return;
                }
            }
            // History and session restore.
            Action::BeginHistoryGroup
            | Action::EndHistoryGroup
            | Action::MarkHistorySavePoint
            | Action::ClearHistory
            | Action::BeginSessionRestore
            | Action::EndSessionRestore
            | Action::Undo
            | Action::Redo
            | Action::ApplyGroupedActions(_) => {
                if self.handle_history_request(a.clone()).await {
                    return;
                }
            }
            // In-engine MTDM latency measurement component.
            Action::IoDelayCalibrate { measurement_id } => {
                self.handle_iodelay_calibrate(measurement_id).await;
            }
            Action::IoDelayConfigure { enabled, gain } => {
                self.handle_iodelay_configure(enabled, gain).await;
            }
            Action::IoDelayAddMeasurement {
                measurement_id,
                gain,
            } => {
                self.handle_iodelay_add_measurement(measurement_id, gain)
                    .await;
            }
            // MIDI: piano key input, MIDI clip edits, MIDI learn, hardware
            // MIDI device open, panic.
            Action::Panic
            | Action::TrackMidiCc { .. }
            | Action::TrackArmMidiLearn { .. }
            | Action::GlobalArmMidiLearn { .. }
            | Action::TrackSetMidiLearnBinding { .. }
            | Action::SetGlobalMidiLearnBinding { .. }
            | Action::SetSessionMidiLearnBinding { .. }
            | Action::PianoKey { .. }
            | Action::ModifyMidiNotes { .. }
            | Action::ModifyMidiControllers { .. }
            | Action::DeleteMidiControllers { .. }
            | Action::InsertMidiControllers { .. }
            | Action::DeleteMidiNotes { .. }
            | Action::InsertMidiNotes { .. }
            | Action::SetMidiSysExEvents { .. }
            | Action::OpenMidiInputDevice(_)
            | Action::OpenMidiOutputDevice(_)
            | Action::ClearAllMidiLearnBindings => {
                if self.handle_midi_request(a.clone()).await {
                    return;
                }
            }
            // Topology: tracks, routing, connections, clips.
            Action::AddTrack { .. }
            | Action::TrackAddAudioInput(..)
            | Action::TrackAddAudioOutput(..)
            | Action::TrackRemoveAudioInput(..)
            | Action::TrackRemoveAudioOutput(..)
            | Action::RenameTrack { .. }
            | Action::TrackLevel(..)
            | Action::TrackBalance(..)
            | Action::TrackToggleMute(..)
            | Action::TrackTogglePhase(..)
            | Action::TrackToggleSolo(..)
            | Action::TrackToggleMaster(..)
            | Action::TrackToggleInputMonitor { .. }
            | Action::TrackToggleDiskMonitor { .. }
            | Action::TrackToggleMidiInputMonitor { .. }
            | Action::TrackToggleMidiDiskMonitor { .. }
            | Action::TrackSetColor { .. }
            | Action::TrackSetFolder { .. }
            | Action::TrackSetParent { .. }
            | Action::TrackToggleFolder { .. }
            | Action::TrackSetMidiLaneChannel { .. }
            | Action::TrackSetMpeZone { .. }
            | Action::TrackSetMpePitchBendSensitivity { .. }
            | Action::TrackSetFrozen { .. }
            | Action::TrackClearDefaultPassthrough { .. }
            | Action::ClipMove { .. }
            | Action::AddClip { .. }
            | Action::AddGroupedClip { .. }
            | Action::RemoveClip { .. }
            | Action::MoveClipToUnused { .. }
            | Action::DeleteUnusedClips { .. }
            | Action::SetUnusedClips { .. }
            | Action::RenameClip { .. }
            | Action::SetClipIdentity { .. }
            | Action::SetClipSourceName { .. }
            | Action::SetClipFade { .. }
            | Action::SetClipBounds { .. }
            | Action::SyncClipBounds { .. }
            | Action::SetClipMuted { .. }
            | Action::SetClipReversed { .. }
            | Action::SetClipGroove { .. }
            | Action::SetClipGainDb { .. }
            | Action::SetClipPitchCorrection { .. }
            | Action::Connect { .. }
            | Action::Disconnect { .. } => {
                if self.handle_topology_request(a.clone()).await {
                    return;
                }
            }
            // Plugins (non-LV2).
            #[cfg(feature = "plugins")]
            Action::TrackClearPlugins { .. }
            | Action::TrackGetClapNoteNames { .. }
            | Action::TrackGetPluginGraph { .. }
            | Action::TrackConnectPluginAudio { .. }
            | Action::TrackConnectPluginMidi { .. }
            | Action::TrackDisconnectPluginAudio { .. }
            | Action::TrackDisconnectPluginMidi { .. }
            | Action::TrackConnectAudio { .. }
            | Action::TrackDisconnectAudio { .. }
            | Action::TrackConnectMidi { .. }
            | Action::TrackDisconnectMidi { .. }
            | Action::ListVst3Plugins
            | Action::ListClapPlugins
            | Action::ListClapPluginsWithCapabilities
            | Action::TrackLoadClapPlugin { .. }
            | Action::TrackUnloadClapPlugin { .. }
            | Action::TrackUnloadClapPluginInstance { .. }
            | Action::TrackShowClapGui { .. }
            | Action::ClipShowClapGui { .. }
            | Action::TrackLoadVst3Plugin { .. }
            | Action::TrackUnloadVst3Plugin { .. }
            | Action::TrackUnloadVst3PluginInstance { .. }
            | Action::TrackShowVst3Gui { .. }
            | Action::ClipShowVst3Gui { .. }
            | Action::TrackSetPluginResourceDir { .. }
            | Action::TrackClapCollectResources { .. }
            | Action::ClipSetPluginResourceDir { .. }
            | Action::ClipClapCollectResources { .. }
            | Action::TrackSetClapParameter { .. }
            | Action::ClipSetClapParameter { .. }
            | Action::ClipGetClapParameters { .. }
            | Action::TrackSetClapParameterAt { .. }
            | Action::TrackBeginClapParameterEdit { .. }
            | Action::TrackEndClapParameterEdit { .. }
            | Action::TrackGetClapParameters { .. }
            | Action::TrackClapSnapshotState { .. }
            | Action::ClipClapSnapshotState { .. }
            | Action::TrackClapRestoreState { .. }
            | Action::ClipClapRestoreState { .. }
            | Action::TrackSnapshotAllClapStates { .. }
            | Action::TrackGetVst3Graph { .. }
            | Action::TrackSetVst3Parameter { .. }
            | Action::ClipSetVst3Parameter { .. }
            | Action::TrackSetPluginBypassed { .. }
            | Action::TrackGetVst3Parameters { .. }
            | Action::ClipGetVst3Parameters { .. }
            | Action::TrackVst3SnapshotState { .. }
            | Action::ClipVst3SnapshotState { .. }
            | Action::TrackVst3RestoreState { .. }
            | Action::TrackConnectVst3Audio { .. }
            | Action::TrackDisconnectVst3Audio { .. } => {
                if self.handle_plugin_request(a.clone()).await {
                    return;
                }
            }
            // Plugins (AU, macOS only).
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            Action::ListAuPlugins
            | Action::TrackLoadAuPlugin { .. }
            | Action::TrackUnloadAuPlugin { .. }
            | Action::TrackUnloadAuPluginInstance { .. }
            | Action::TrackShowAuGui { .. }
            | Action::ClipShowAuGui { .. }
            | Action::TrackSetAuParameter { .. }
            | Action::ClipSetAuParameter { .. }
            | Action::TrackGetAuParameters { .. }
            | Action::ClipGetAuParameters { .. }
            | Action::TrackAuSnapshotState { .. }
            | Action::ClipAuSnapshotState { .. }
            | Action::TrackAuRestoreState { .. }
            | Action::ClipAuRestoreState { .. } => {
                if self.handle_plugin_request(a.clone()).await {
                    return;
                }
            }
            // Plugins (LV2, Unix only).
            #[cfg(all(unix, feature = "plugins"))]
            Action::TrackSetLv2PluginState { .. }
            | Action::ClipSetLv2PluginState { .. }
            | Action::TrackGetLv2Midnam { .. }
            | Action::ListLv2Plugins
            | Action::TrackLoadLv2Plugin { .. }
            | Action::TrackUnloadLv2Plugin { .. }
            | Action::TrackUnloadLv2PluginInstance { .. }
            | Action::TrackShowLv2Gui { .. }
            | Action::ClipShowLv2Gui { .. }
            | Action::TrackSetLv2ControlValue { .. }
            | Action::ClipSetLv2ControlValue { .. }
            | Action::TrackGetLv2PluginControls { .. }
            | Action::ClipGetLv2PluginControls { .. }
            | Action::TrackLv2SnapshotState { .. }
            | Action::ClipLv2SnapshotState { .. } => {
                if self.handle_plugin_request(a.clone()).await {
                    return;
                }
            }
            // Hardware: JACK graph operations.
            Action::JackAddAudioInputPort
            | Action::JackRemoveAudioInputPort(..)
            | Action::JackAddAudioOutputPort
            | Action::JackRemoveAudioOutputPort(..)
            | Action::JackGetGraph
            | Action::JackConnect { .. }
            | Action::JackDisconnect { .. } => {
                if self.handle_hardware_request(a.clone()).await {
                    return;
                }
            }
            Action::Quit => {
                self.handle_quit(a.clone()).await;
                return;
            }
            Action::RemoveTrack(ref name) => {
                self.handle_remove_track(name.clone(), record_history).await;
                inverse_actions = None;
            }
            Action::OpenAudioDevice { .. } => {
                let (done, updated) = self.handle_open_audio_device(a.clone()).await;
                if done {
                    return;
                }
                if let Some(action) = updated {
                    action_to_process = action;
                }
            }
            _ => {}
        }

        if let Some(inverse) = inverse_actions {
            if let Some(group) = self.history_group.as_mut() {
                group.forward_actions.push(action_to_process.clone());
                group.inverse_actions.splice(0..0, inverse);
            } else {
                self.history.record(UndoEntry {
                    forward_actions: vec![action_to_process.clone()],
                    inverse_actions: inverse,
                });
            }
        }

        self.notify_clients(Ok(action_to_process)).await;
    }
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
