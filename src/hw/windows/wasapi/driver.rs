use super::*;

impl HwDriver {
    pub fn new_with_options(
        device: &str,
        input_device: Option<&str>,
        rate: i32,
        _bits: i32,
        options: HwOptions,
    ) -> Result<Self, String> {
        let mode = WasapiMode::from_options(&options);
        let requested_output = strip_wasapi_prefix(device);
        let requested_input = input_device
            .map(strip_wasapi_prefix)
            .unwrap_or(requested_output);
        let requested_rate = rate.max(1) as u32;
        let requested_period_frames = options.period_frames.max(1);
        let output_queue_periods = options.nperiods.max(4);
        let (output_tx, output_rx) = mpsc::sync_channel::<Vec<f32>>(output_queue_periods);
        let (output_recycle_tx, output_recycle_rx) =
            mpsc::sync_channel::<Vec<f32>>(output_queue_periods);
        let (cycle_tick_tx, cycle_tick_rx) =
            mpsc::sync_channel::<()>(output_queue_periods.saturating_mul(4));
        let stop_requested = Arc::new(AtomicBool::new(false));

        let (output_stream, output_info) = start_output_stream(
            requested_output.to_string(),
            requested_rate,
            requested_period_frames,
            mode,
            output_rx,
            output_recycle_tx,
            cycle_tick_tx,
        )?;

        let sample_rate = output_info.sample_rate;
        let period_frames = output_info.period_frames;
        let output_channels = output_info.channels;
        let audio_outs = (0..output_channels)
            .map(|_| Arc::new(AudioIO::new(period_frames)))
            .collect();

        let (input_stream, input_rx, input_channels, input_latency_frames) =
            match start_input_stream(
                requested_input.to_string(),
                sample_rate as u32,
                period_frames,
                mode,
            ) {
                Ok((stream, rx, info)) => {
                    (Some(stream), Some(rx), info.channels, info.latency_frames)
                }
                Err(err) => {
                    debug!(err, "WASAPI input disabled");
                    (None, None, 0, 0)
                }
            };

        let audio_ins = (0..input_channels)
            .map(|_| Arc::new(AudioIO::new(period_frames)))
            .collect();

        debug!(
            mode = mode.label(),
            period_frames,
            output_actual_buffer_frames = output_info.actual_buffer_frames,
            input_channels,
            output_channels,
            sample_rate,
            "WASAPI backend opened"
        );

        Ok(Self {
            input_stream,
            output_stream,
            input_rx,
            output_tx,
            output_recycle_rx,
            output_period_pool: Vec::new(),
            cycle_tick_rx,
            input_queue: Vec::new(),
            audio_ins,
            audio_outs,
            output_gain_linear: 1.0,
            output_balance: 0.0,
            sample_rate,
            period_frames,
            input_channels,
            output_channels,
            input_latency_frames,
            output_latency_frames: output_info.latency_frames,
            playing: false,
            stop_requested,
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

    pub fn close_fds(&mut self) {
        self.output_stream.stop();
        if let Some(stream) = &mut self.input_stream {
            stream.stop();
        }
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
        while let Ok(period) = self.output_recycle_rx.try_recv() {
            self.output_period_pool.push(period);
        }
        let input_frames = self.period_frames;
        let input_channels = self.input_channels.max(1);
        if let Some(rx) = &self.input_rx {
            while let Ok(chunk) = rx.try_recv() {
                self.input_queue.extend_from_slice(&chunk);
            }
        }

        let have_samples = self.input_queue.len();
        let have_frames = have_samples / input_channels;
        let consume_frames = have_frames.min(input_frames);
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
        let mut interleaved = self.output_period_pool.pop().unwrap_or_default();
        interleaved.clear();
        interleaved.resize(frames.saturating_mul(channels), 0.0);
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
                    if let Some(dst) = interleaved.get_mut(idx) {
                        *dst = sample;
                    }
                },
            );
        }

        if let Ok(path) = std::env::var("MAOLAN_WASAPI_DUMP")
            && let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
        {
            let mut bytes = Vec::with_capacity(interleaved.len() * 4);
            for sample in &interleaved {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            crate::report_error(
                file.write_all(&bytes),
                "Failed to write WASAPI device diagnostic file",
            );
        }

        self.queue_output_period(interleaved)
    }

    pub(super) fn queue_output_period(&mut self, mut interleaved: Vec<f32>) -> Result<(), String> {
        loop {
            if self.stop_requested.load(Ordering::Acquire) {
                return Ok(());
            }
            match self.output_tx.try_send(interleaved) {
                Ok(()) => {
                    return Ok(());
                }
                Err(TrySendError::Full(buffer)) => {
                    interleaved = buffer;
                    self.wait_for_cycle_tick()?;
                }
                Err(TrySendError::Disconnected(_)) => {
                    return Err("WASAPI output thread disconnected".to_string());
                }
            }
        }
    }

    pub(super) fn wait_for_cycle_tick(&mut self) -> Result<(), String> {
        let tick_deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < tick_deadline {
            if self.stop_requested.load(Ordering::Acquire) {
                return Ok(());
            }
            match self.cycle_tick_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(()) => {
                    return Ok(());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("WASAPI cycle clock disconnected".to_string());
                }
            }
        }
        Err("Timed out waiting for WASAPI render event".to_string())
    }

    pub fn run_assist_step(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    pub fn channel(&mut self) -> &mut Self {
        self
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
    }
}
