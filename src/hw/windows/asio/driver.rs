use super::*;

/// Windows ASIO `HwWorkerDriver` implementation.
pub struct HwDriver {
    pub(super) control_tx: Option<mpsc::Sender<ControlMsg>>,
    pub(super) owner_thread: Option<JoinHandle<()>>,
    pub(super) output_producer: Producer<f32>,
    pub(super) output_shared: Arc<OutputShared>,
    pub(super) input_shared: Option<Arc<InputShared>>,
    pub(super) audio_ins: Vec<Arc<AudioIO>>,
    pub(super) audio_outs: Vec<Arc<AudioIO>>,
    pub(super) input_queue: Vec<f32>,
    /// Reusable ring-drain scratch: draining never allocates the retained
    /// queue while the consumer mutex is held.
    pub(super) input_drain: Vec<f32>,
    /// Reusable interleaved output period; fed to the ring without any
    /// intermediate VecDeque copy.
    pub(super) output_period: Vec<f32>,
    pub(super) output_gain_linear: f32,
    pub(super) output_balance: f32,
    pub(super) sample_rate: usize,
    pub(super) period_frames: usize,
    pub(super) input_channels: usize,
    pub(super) output_channels: usize,
    pub(super) input_latency_frames: usize,
    pub(super) output_latency_frames: usize,
    pub(super) playing: bool,
    pub(super) closed: bool,
    pub(super) stop_requested: Arc<AtomicBool>,
    pub(super) plan_slot: Option<Arc<crate::render_plan::PlanSlot>>,
}

impl HwDriver {
    pub fn new_with_options(
        device: &str,
        input_device: Option<&str>,
        rate: i32,
        _bits: i32,
        options: HwOptions,
    ) -> Result<Self, String> {
        let requested_name = strip_asio_prefix(device);
        let info = resolve_driver_info(requested_name)?;
        if let Some(input_device) = input_device {
            let input_name = strip_asio_prefix(input_device);
            if !input_name.eq_ignore_ascii_case(requested_name) {
                debug!(
                    device,
                    input_device,
                    "ASIO is a single full-duplex device; ignoring the separate input device"
                );
            }
        }
        let params = StreamParams {
            requested_rate: f64::from(rate.max(1)),
            requested_period: options.period_frames.max(1),
            nperiods: options.nperiods.max(1),
            min_inputs: options.input_channels,
            min_outputs: options.output_channels,
        };
        let (report_tx, report_rx) = mpsc::sync_channel::<Result<OpenReport, String>>(1);
        let (control_tx, control_rx) = mpsc::channel::<ControlMsg>();
        let owner_thread = std::thread::Builder::new()
            .name("maolan-asio".to_string())
            .spawn(move || asio_thread_main(info, params, report_tx, control_rx))
            .map_err(|e| format!("Failed to spawn ASIO thread: {e}"))?;
        let report = match report_rx.recv() {
            Ok(Ok(report)) => report,
            Ok(Err(e)) => {
                if let Err(error) = owner_thread.join() {
                    tracing::error!("ASIO owner thread panicked after open failure: {error:?}");
                }
                return Err(e);
            }
            Err(_) => {
                if let Err(error) = owner_thread.join() {
                    tracing::error!("ASIO owner thread panicked during failed open: {error:?}");
                }
                return Err("ASIO thread terminated during device open".to_string());
            }
        };

        let audio_outs = (0..report.output_channels)
            .map(|_| Arc::new(AudioIO::new(report.period_frames)))
            .collect();
        let audio_ins = (0..report.input_channels)
            .map(|_| Arc::new(AudioIO::new(report.period_frames)))
            .collect();
        let input_latency_frames = report
            .input_latency_frames
            .saturating_add(options.input_latency_frames);
        let output_latency_frames = report
            .output_latency_frames
            .saturating_add(options.output_latency_frames);

        debug!(
            driver = requested_name,
            input_channels = report.input_channels,
            output_channels = report.output_channels,
            sample_rate = report.sample_rate,
            period_frames = report.period_frames,
            "ASIO backend opened"
        );

        Ok(Self {
            control_tx: Some(control_tx),
            owner_thread: Some(owner_thread),
            output_producer: report.output_producer,
            output_shared: report.output_shared,
            input_shared: report.input_shared,
            audio_ins,
            audio_outs,
            input_queue: Vec::new(),
            input_drain: Vec::with_capacity(
                report
                    .period_frames
                    .saturating_mul(report.input_channels.max(1))
                    .saturating_mul(4),
            ),
            output_period: vec![
                0.0_f32;
                report.period_frames.saturating_mul(report.output_channels)
            ],
            output_gain_linear: 1.0,
            output_balance: 0.0,
            sample_rate: report.sample_rate,
            period_frames: report.period_frames,
            input_channels: report.input_channels,
            output_channels: report.output_channels,
            input_latency_frames,
            output_latency_frames,
            playing: false,
            closed: false,
            stop_requested: Arc::new(AtomicBool::new(false)),
            plan_slot: None,
        })
    }

    pub fn input_channels(&self) -> usize {
        self.input_channels
    }

    pub fn output_channels(&self) -> usize {
        self.output_channels
    }

    pub fn sample_rate(&self) -> i32 {
        self.sample_rate as i32
    }

    pub fn cycle_samples(&self) -> usize {
        self.period_frames
    }

    pub fn sample_bits(&self) -> i32 {
        32
    }

    pub fn frame_size_bytes(&self) -> usize {
        self.output_channels * 4
    }

    pub fn input_port(&self, idx: usize) -> Option<Arc<AudioIO>> {
        self.audio_ins.get(idx).cloned()
    }

    pub fn output_port(&self, idx: usize) -> Option<Arc<AudioIO>> {
        self.audio_outs.get(idx).cloned()
    }

    pub fn set_output_gain_balance(&mut self, gain: f32, balance: f32) {
        self.output_gain_linear = gain.max(0.0);
        self.output_balance = balance.clamp(-1.0, 1.0);
    }

    pub fn set_plan_slot(&mut self, slot: Arc<crate::render_plan::PlanSlot>) {
        self.plan_slot = Some(slot);
    }

    pub fn output_meter_db(&self, gain: f32, balance: f32) -> Vec<f32> {
        common::output_meter_db(self.audio_outs.len(), gain, balance)
    }

    pub fn output_meter_linear(&self, gain: f32, balance: f32) -> Vec<f32> {
        if let Some(slot) = &self.plan_slot {
            let plan = slot.load();
            common::output_meter_linear_from_plan(&plan, gain, balance)
        } else {
            common::output_meter_linear(self.audio_outs.len(), gain, balance)
        }
    }

    pub fn run_cycle(&mut self) -> Result<(), String> {
        let input_frames = self.period_frames;
        let input_channels = self.input_channels.max(1);
        let needed_samples = input_frames.saturating_mul(input_channels);
        if let Some(shared) = &self.input_shared {
            // Drain into a reusable scratch so no allocation of the
            // retained queue (or anything else) happens while the consumer
            // mutex is held — the callback takes the same lock on overflow
            // and must never wait on a heap lock.
            self.input_drain.clear();
            if let Ok(mut consumer) = shared.consumer.lock() {
                while let Ok(sample) = consumer.pop() {
                    self.input_drain.push(sample);
                }
            }
            self.input_queue.extend_from_slice(&self.input_drain);
            // Keep at most the freshest period: a device that outpaces the
            // engine must not grow the queue without bound, and the arena
            // must always see recent input, not an ever-growing delay.
            if self.input_queue.len() > needed_samples {
                let dropped_frames = (self.input_queue.len() - needed_samples) / input_channels;
                self.input_queue
                    .drain(..self.input_queue.len() - needed_samples);
                shared.xruns.fetch_add(dropped_frames, Ordering::Relaxed);
            }
        }

        let have_samples = self.input_queue.len();
        let consume_frames = (have_samples / input_channels).min(input_frames);
        let consume_samples = consume_frames.saturating_mul(input_channels);

        if let Some(slot) = &self.plan_slot {
            let plan = slot.load();
            crate::hw::ports::fill_arena_from_interleaved(
                &plan,
                input_frames,
                &self.input_queue[..consume_samples],
                input_channels,
            );
        } else {
            for io_port in &self.audio_ins {
                io_port.finished.store(true, Ordering::Release);
            }
        }

        if consume_samples > 0 {
            self.input_queue.drain(..consume_samples);
        }

        let frames = self.period_frames;
        let channels = self.output_channels;
        let gain = self.output_gain_linear;
        let balance = self.output_balance;
        self.output_period.fill(0.0);
        if self.playing
            && let Some(slot) = &self.plan_slot
        {
            let plan = slot.load();
            crate::hw::ports::write_interleaved_from_arena(
                &plan,
                frames,
                gain,
                balance,
                |ch, frame, sample| {
                    let idx = frame * channels + ch;
                    if let Some(dst) = self.output_period.get_mut(idx) {
                        *dst = sample;
                    }
                },
            );
        }

        let period = std::mem::take(&mut self.output_period);
        let result = self.queue_output_period(&period);
        self.output_period = period;
        result
    }

    fn queue_output_period(&mut self, period: &[f32]) -> Result<(), String> {
        let shared = &self.output_shared;
        let producer = &mut self.output_producer;
        let mut gate = shared
            .gate
            .lock()
            .map_err(|_| "ASIO output gate poisoned".to_string())?;
        let mut offset = 0_usize;
        while offset < period.len() {
            if self.stop_requested.load(Ordering::Acquire) || gate.stopped {
                return Ok(());
            }
            while offset < period.len() {
                match producer.push(period[offset]) {
                    Ok(()) => offset += 1,
                    // Ring full: the buffer-switch callback paces the engine
                    // cycle; wait for it to drain below capacity.
                    Err(_) => break,
                }
            }
            if offset >= period.len() {
                break;
            }
            let (guard, timeout) = shared
                .condvar
                .wait_timeout(
                    gate,
                    queue_wait_timeout(self.period_frames, self.sample_rate),
                )
                .map_err(|_| "ASIO output gate poisoned".to_string())?;
            gate = guard;
            if timeout.timed_out() {
                return Err("Timed out waiting for ASIO buffer switch".to_string());
            }
        }
        shared.condvar.notify_all();
        Ok(())
    }

    pub fn run_assist_step(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    pub fn channel(&mut self) -> &mut Self {
        self
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        // The buffer-switch callback uses this flag to decide whether it may
        // block waiting for engine data (playing) or must fall back to
        // silence immediately (stopped), so the driver's callback thread
        // never overruns the buffer deadline on a starved queue.
        self.output_shared.playing.store(playing, Ordering::Release);
    }

    pub fn close_fds(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.stop_requested.store(true, Ordering::Release);
        if let Ok(mut gate) = self.output_shared.gate.lock() {
            gate.stopped = true;
        }
        self.output_shared.condvar.notify_all();
        if let Some(tx) = self.control_tx.take() {
            crate::report_error(
                tx.send(ControlMsg::Shutdown),
                "Failed to send ASIO shutdown command",
            );
        }
        if let Some(handle) = self.owner_thread.take()
            && let Err(error) = handle.join()
        {
            tracing::error!("ASIO owner thread panicked during shutdown: {error:?}");
        }
    }

    pub fn latency_ranges(&self) -> ((usize, usize), (usize, usize)) {
        (
            (self.input_latency_frames, self.input_latency_frames),
            (self.output_latency_frames, self.output_latency_frames),
        )
    }

    pub fn xrun_count(&self) -> u64 {
        let output = self.output_shared.xruns.load(Ordering::Relaxed) as u64;
        let input = self
            .input_shared
            .as_ref()
            .map_or(0, |shared| shared.xruns.load(Ordering::Relaxed) as u64);
        output + input
    }
}

impl Drop for HwDriver {
    fn drop(&mut self) {
        self.close_fds();
    }
}

impl traits::HwWorkerDriver for HwDriver {
    fn cycle_samples(&self) -> usize {
        self.cycle_samples()
    }

    fn sample_rate(&self) -> i32 {
        self.sample_rate()
    }

    fn xrun_count(&self) -> Option<u64> {
        Some(self.xrun_count())
    }

    fn close_fds(&mut self) {
        self.close_fds();
    }

    fn set_playing(&mut self, playing: bool) {
        self.set_playing(playing)
    }

    fn set_output_gain_balance(&mut self, gain: f32, balance: f32) {
        self.set_output_gain_balance(gain, balance)
    }

    fn run_cycle_for_worker(&mut self) -> Result<(), String> {
        self.channel().run_cycle()
    }

    fn run_assist_step_for_worker(&mut self) -> Result<bool, String> {
        self.run_assist_step()
    }

    fn set_plan_slot(&mut self, slot: Arc<crate::render_plan::PlanSlot>) {
        self.set_plan_slot(slot);
    }

    fn request_stop(&mut self) {
        self.stop_requested.store(true, Ordering::Release);
        self.close_fds();
    }

    fn stop_signaller(&self) -> Option<Arc<AtomicBool>> {
        Some(self.stop_requested.clone())
    }
}

crate::impl_hw_device_for_driver!(HwDriver);
