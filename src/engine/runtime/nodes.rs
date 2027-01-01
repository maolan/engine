use super::*;

impl Engine {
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
            self.handle_parameter_echo(action).await;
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
}
