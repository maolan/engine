use super::*;

impl<B: Backend> HwWorker<B> {
    pub fn new(
        driver: B::Driver,
        midi_hub: B::MidiHub,
        rx: Receiver<Message>,
        tx: Sender<Message>,
        capture_frame: Arc<AtomicI64>,
        inline_render: Option<Arc<crate::inline_render::InlineRender>>,
    ) -> Self {
        let cycle_frames = driver.cycle_samples() as u32;
        let midi_hub = Arc::new(Mutex::new(midi_hub));
        if !B::SEPARATE_MIDI
            && let Some(ctx) = inline_render.as_ref()
        {
            let source: Arc<Mutex<dyn crate::inline_render::MidiInSource + Send>> =
                midi_hub.clone();
            ctx.set_midi_source(&source);
        }
        let midi_stop = Arc::new(AtomicBool::new(false));
        let midi_out_generation = Arc::new(AtomicU64::new(0));
        let midi_service = B::SEPARATE_MIDI.then(|| {
            crate::workers::midi_service::MidiService::start(
                midi_hub.clone(),
                tx.clone(),
                midi_stop.clone(),
            )
        });
        Self {
            driver: Some(driver),
            midi_hub,
            rx,
            tx,
            cycle_frames,
            pending_midi_out_events: vec![],
            pending_midi_out_sorted: true,
            midi_out_generation,
            midi_stop,
            midi_service,
            playing: false,
            last_xrun_count: None,
            last_xrun_report: None,
            capture_frame,
            inline_render,
        }
    }

    pub(super) async fn publish_xruns(&mut self) {
        let count = self.driver.as_ref().and_then(|driver| driver.xrun_count());
        if count != self.last_xrun_count
            || self
                .last_xrun_report
                .is_none_or(|last| last.elapsed() >= Duration::from_millis(250))
        {
            self.last_xrun_report = Some(std::time::Instant::now());
            self.last_xrun_count = count;
            if let Some(count) = count
                && let Err(e) = self
                    .tx
                    .send(Message::Event(crate::message::Event::AudioXruns { count }))
                    .await
            {
                error!("{} failed to publish audio xrun event: {e}", B::LABEL);
            }
        }
    }

    /// Refresh the shared capture-frame mirror from the driver, if it reports
    /// one. Runs on the worker thread between cycles, when the driver is back
    /// in hand.
    pub(super) fn publish_capture_frame(&self) {
        if let Some(driver) = self.driver.as_ref() {
            let frame = driver
                .current_capture_frame()
                .unwrap_or(CAPTURE_FRAME_UNKNOWN);
            self.capture_frame.store(frame, Ordering::Relaxed);
        }
    }

    pub(super) fn driver_mut(&mut self) -> &mut B::Driver {
        self.driver
            .as_mut()
            .expect("driver is only absent while a cycle runs on the blocking thread")
    }

    pub(super) fn lock_midi_hub(&self) -> std::sync::MutexGuard<'_, B::MidiHub> {
        self.midi_hub.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run one audio cycle on a tokio blocking thread. The blocking pool
    /// thread does not inherit the async worker thread's realtime priority,
    /// so configure it for every cycle — the pool may hand each cycle to a
    /// different thread.
    pub(super) fn run_cycle_blocking(
        mut driver: B::Driver,
        inline: Option<Arc<crate::inline_render::InlineRender>>,
    ) -> (B::Driver, Result<(), String>) {
        let rt_start = std::time::Instant::now();
        if let Err(e) = Self::configure_rt_thread(B::WORKER_THREAD_NAME, RT_PRIORITY_WORKER) {
            static WARNED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!(
                    "{} cycle thread realtime priority not enabled: {}",
                    B::LABEL,
                    e
                );
            }
        }
        let _rt_us = rt_start.elapsed().as_micros() as u64;
        let _cycle_start = std::time::Instant::now();
        crate::cycle_trace::begin_cycle();
        crate::cycle_trace::mark(crate::cycle_trace::TracePoint::HwCycleStart);
        let result = driver.run_cycle_for_worker();
        if let Some(inline) = inline {
            inline.finish_pending_render();
        }
        let _cycle_us = _cycle_start.elapsed().as_micros() as u64;
        (driver, result)
    }

    pub async fn work(mut self) {
        crate::enable_flush_denormals_to_zero();
        #[cfg(unix)]
        {
            if let Err(e) = Self::lock_memory_pages() {
                error!("{} worker memory lock not enabled: {}", B::LABEL, e);
            }
        }
        if let Err(e) = Self::configure_rt_thread(B::WORKER_THREAD_NAME, RT_PRIORITY_WORKER) {
            error!("{} worker realtime priority not enabled: {}", B::LABEL, e);
        }
        #[cfg(unix)]
        {
            let has_fds = self
                .driver
                .as_ref()
                .is_some_and(|d| d.capture_fd().is_some() && d.playback_fd().is_some());
            if has_fds {
                self.work_async().await;
                return;
            }
        }

        self.work_legacy().await;
    }
}
