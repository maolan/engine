use super::*;

pub struct BufferedDriver {
    output_unit: AudioUnitRef,
    input_unit: Option<AudioUnitRef>,
    output_context: Option<*mut OutputCallbackContext>,
    input_context: Option<*mut InputCallbackContext>,
    pub(super) output_shared: Arc<OutputShared>,
    output_producer: Producer<f32>,
    input_shared: Option<Arc<InputShared>>,
    audio_ins: Vec<Arc<AudioIO>>,
    audio_outs: Vec<Arc<AudioIO>>,
    input_queue: Vec<f32>,
    /// Reusable interleaved output period; fed to the ring without any
    /// intermediate VecDeque copy.
    output_period: Vec<f32>,
    output_gain_linear: f32,
    output_balance: f32,
    sample_rate: usize,
    period_frames: usize,
    nperiods: usize,
    input_channels: usize,
    output_channels: usize,
    input_latency_frames: usize,
    output_latency_frames: usize,
    playing: bool,
    closed: bool,
    pub(super) stop_requested: Arc<AtomicBool>,
    plan_slot: Option<Arc<crate::render_plan::PlanSlot>>,
}

impl BufferedDriver {
    pub fn new_with_options(
        device: &str,
        input_device: Option<&str>,
        rate: i32,
        _bits: i32,
        options: HwOptions,
    ) -> Result<Self, String> {
        let requested_rate = f64::from(rate.max(1));
        let requested_period = (options.period_frames.max(1)) as u32;
        let nperiods = options.nperiods.max(1);
        let stop_requested = Arc::new(AtomicBool::new(false));

        let output_id = resolve_device_id(
            device,
            K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
            "kAudioHardwarePropertyDefaultOutputDevice",
        )?;
        let input_id = if input_device.is_some() {
            Some(resolve_device_id(
                input_device.unwrap_or("default"),
                K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE,
                "kAudioHardwarePropertyDefaultInputDevice",
            )?)
        } else {
            None
        };
        let duplex_same_device = input_id == Some(output_id);

        // Pin the device nominal rate before unit configuration when it
        // differs from the requested rate; failure is non-fatal.
        if let Some(current) = device_nominal_sample_rate(output_id)
            && (current - requested_rate).abs() > 1.0
            && !set_device_nominal_sample_rate(output_id, requested_rate)
        {
            warn!(
                device = output_id,
                requested = requested_rate,
                current,
                "CoreAudio: failed to set output device nominal sample rate; continuing"
            );
        }
        if !duplex_same_device
            && let Some(in_id) = input_id
            && let Some(current) = device_nominal_sample_rate(in_id)
            && (current - requested_rate).abs() > 1.0
            && !set_device_nominal_sample_rate(in_id, requested_rate)
        {
            warn!(
                device = in_id,
                requested = requested_rate,
                current,
                "CoreAudio: failed to set input device nominal sample rate; continuing"
            );
        }

        // ---- output unit -------------------------------------------------
        let mut unit_guard = UnitGuard::new(create_hal_output_unit()?);
        let unit = unit_guard.unit;
        let input_on_primary = input_id.is_some() && duplex_same_device;
        set_enable_io(unit, K_AUDIO_UNIT_SCOPE_INPUT, 1, input_on_primary)?;
        set_enable_io(unit, K_AUDIO_UNIT_SCOPE_OUTPUT, 0, true)?;
        set_current_device(unit, output_id)?;
        let output_format = get_stream_format(
            unit,
            K_AUDIO_UNIT_SCOPE_OUTPUT,
            0,
            "kAudioUnitProperty_StreamFormat (output)",
        )?;
        let output_channels = output_format.m_channels_per_frame as usize;
        if output_channels == 0 {
            return Err("CoreAudio output device reports zero channels".to_string());
        }
        set_stream_format(
            unit,
            K_AUDIO_UNIT_SCOPE_OUTPUT,
            0,
            requested_rate,
            output_channels as u32,
        )?;
        set_sample_rate(unit, requested_rate)?;
        let input_channels = if input_on_primary {
            let input_format = get_stream_format(
                unit,
                K_AUDIO_UNIT_SCOPE_INPUT,
                1,
                "kAudioUnitProperty_StreamFormat (input)",
            )?;
            let channels = input_format.m_channels_per_frame as usize;
            if channels > 0 {
                set_stream_format(
                    unit,
                    K_AUDIO_UNIT_SCOPE_INPUT,
                    1,
                    requested_rate,
                    channels as u32,
                )?;
            }
            channels
        } else {
            0
        };
        set_maximum_frames_per_slice(unit, requested_period)?;

        let period_frames = tune_device_buffer(output_id, requested_period) as usize;
        let sample_rate = device_nominal_sample_rate(output_id)
            .filter(|r| *r > 0.0)
            .unwrap_or(requested_rate) as usize;
        let period_samples = period_frames.saturating_mul(output_channels);
        let output_capacity = nperiods.saturating_mul(period_samples).max(period_samples);
        let wait_timeout = Duration::from_millis(
            ((period_frames as u64) * 1_000 / sample_rate.max(1) as u64).max(2),
        );
        let (output_producer, output_consumer) = RingBuffer::<f32>::new(output_capacity.max(1));
        let output_shared = Arc::new(OutputShared {
            gate: Mutex::new(OutputGate { stopped: false }),
            condvar: Condvar::new(),
            playing: AtomicBool::new(false),
            xruns: AtomicUsize::new(0),
            wait_timeout,
            idle_timeout: Duration::from_millis(2),
        });
        let output_context = Box::into_raw(Box::new(OutputCallbackContext {
            shared: output_shared.clone(),
            consumer: output_consumer,
            scratch: RefCell::new(Vec::with_capacity(period_samples)),
            last_sample_time: Cell::new(None),
        }));
        let render_result = set_render_callback(unit, output_context.cast::<c_void>());
        if let Err(err) = render_result {
            // SAFETY: the unit was never started; the box is uniquely owned.
            unsafe {
                drop(Box::from_raw(output_context));
            }
            return Err(err);
        }

        // ---- input -------------------------------------------------------
        let (input_shared, input_context) = if input_on_primary {
            let in_capacity = period_samples.saturating_mul(4).max(period_samples).max(1);
            let (producer, consumer) = RingBuffer::<f32>::new(in_capacity);
            let shared = Arc::new(InputShared {
                consumer: Mutex::new(consumer),
                channels: input_channels.max(1),
                overflow_drops: AtomicUsize::new(0),
                xruns: AtomicUsize::new(0),
            });
            let context = Box::into_raw(Box::new(InputCallbackContext {
                shared: shared.clone(),
                producer,
                scratch: RefCell::new(Vec::with_capacity(period_samples)),
                last_sample_time: Cell::new(None),
            }));
            if let Err(err) = set_input_callback(unit, context.cast::<c_void>()) {
                // SAFETY: same uniqueness invariant as the render context.
                unsafe {
                    drop(Box::from_raw(context));
                }
                return Err(err);
            }
            (Some(shared), Some(context))
        } else {
            (None, None)
        };

        // Everything device-dependent is configured; initialize and start.
        set_start_timestamps_at_zero(unit);
        // SAFETY: `unit` is valid and all pre-initialize properties are set.
        let init_status = unsafe { AudioUnitInitialize(unit) };
        if init_status != 0 {
            return Err(os_error("AudioUnitInitialize (output)", init_status));
        }
        unit_guard.mark_initialized();
        start_unit(unit, "AudioOutputUnitStart (output)")?;

        // ---- optional second input-only unit ------------------------------
        let mut input_unit = None;
        let mut final_input_channels = input_channels;
        let mut final_input_shared = input_shared;
        let mut final_input_context = input_context;
        if let (Some(in_id), false) = (input_id, duplex_same_device) {
            let in_channels = device_channel_count(in_id, true);
            if in_channels == 0 {
                warn!("CoreAudio input device has no input streams; input disabled");
            } else {
                let mut in_guard = UnitGuard::new(create_hal_output_unit()?);
                let in_unit = in_guard.unit;
                set_enable_io(in_unit, K_AUDIO_UNIT_SCOPE_OUTPUT, 0, false)?;
                set_enable_io(in_unit, K_AUDIO_UNIT_SCOPE_INPUT, 1, true)?;
                set_current_device(in_unit, in_id)?;
                set_stream_format(
                    in_unit,
                    K_AUDIO_UNIT_SCOPE_INPUT,
                    1,
                    requested_rate,
                    in_channels as u32,
                )?;
                set_maximum_frames_per_slice(in_unit, requested_period)?;
                let in_period = tune_device_buffer(in_id, requested_period) as usize;
                let in_capacity = in_period
                    .saturating_mul(in_channels)
                    .saturating_mul(4)
                    .max(1);
                let (producer, consumer) = RingBuffer::<f32>::new(in_capacity);
                let shared = Arc::new(InputShared {
                    consumer: Mutex::new(consumer),
                    channels: in_channels.max(1),
                    overflow_drops: AtomicUsize::new(0),
                    xruns: AtomicUsize::new(0),
                });
                let context = Box::into_raw(Box::new(InputCallbackContext {
                    shared: shared.clone(),
                    producer,
                    scratch: RefCell::new(Vec::with_capacity(in_capacity)),
                    last_sample_time: Cell::new(None),
                }));
                if let Err(err) = set_input_callback(in_unit, context.cast::<c_void>()) {
                    // SAFETY: the unit was never started; the box is uniquely
                    // owned here.
                    unsafe {
                        drop(Box::from_raw(context));
                    }
                    return Err(err);
                }
                set_start_timestamps_at_zero(in_unit);
                // SAFETY: `in_unit` is valid and configured.
                let init_status = unsafe { AudioUnitInitialize(in_unit) };
                if init_status != 0 {
                    return Err(os_error("AudioUnitInitialize (input)", init_status));
                }
                in_guard.mark_initialized();
                start_unit(in_unit, "AudioOutputUnitStart (input)")?;
                input_unit = Some(in_guard.disarm());
                final_input_channels = in_channels;
                final_input_shared = Some(shared);
                final_input_context = Some(context);
            }
        }

        let audio_outs = (0..output_channels)
            .map(|_| Arc::new(AudioIO::new(period_frames)))
            .collect();
        let audio_ins = (0..final_input_channels)
            .map(|_| Arc::new(AudioIO::new(period_frames)))
            .collect();

        let input_hw_latency = match input_id {
            Some(in_id) if final_input_channels > 0 => device_latency_frames(in_id),
            _ => 0,
        };
        let output_hw_latency = device_latency_frames(output_id);
        let input_latency_frames = input_hw_latency.saturating_add(options.input_latency_frames);
        let output_latency_frames = output_hw_latency.saturating_add(options.output_latency_frames);

        debug!(
            output_device = device,
            input_channels = final_input_channels,
            output_channels,
            sample_rate,
            period_frames,
            "CoreAudio backend opened"
        );

        Ok(Self {
            output_unit: unit_guard.disarm(),
            input_unit,
            output_context: Some(output_context),
            input_context: final_input_context,
            output_shared,
            output_producer,
            input_shared: final_input_shared,
            audio_ins,
            audio_outs,
            input_queue: Vec::new(),
            output_period: vec![0.0_f32; period_samples],
            output_gain_linear: 1.0,
            output_balance: 0.0,
            sample_rate,
            period_frames,
            nperiods,
            input_channels: final_input_channels,
            output_channels,
            input_latency_frames,
            output_latency_frames,
            playing: false,
            closed: false,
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
        if let Some(shared) = &self.input_shared
            && let Ok(mut consumer) = shared.consumer.lock()
        {
            while let Ok(sample) = consumer.pop() {
                self.input_queue.push(sample);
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
            .map_err(|_| "CoreAudio output gate poisoned".to_string())?;
        let mut offset = 0_usize;
        while offset < period.len() {
            if self.stop_requested.load(Ordering::Acquire) || gate.stopped {
                return Ok(());
            }
            while offset < period.len() {
                match producer.push(period[offset]) {
                    Ok(()) => offset += 1,
                    // Ring full: the HAL render callback paces the engine
                    // cycle; wait for it to drain below capacity.
                    Err(_) => break,
                }
            }
            if offset >= period.len() {
                break;
            }
            let (guard, timeout) = shared
                .condvar
                .wait_timeout(gate, Duration::from_millis(500))
                .map_err(|_| "CoreAudio output gate poisoned".to_string())?;
            gate = guard;
            if timeout.timed_out() {
                return Err("Timed out waiting for CoreAudio render callback".to_string());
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
        // The render callback uses this flag to decide whether it may block
        // waiting for engine data (playing) or must fall back to silence
        // immediately (stopped), so the HAL IO thread never overruns the
        // buffer deadline on a starved queue.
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
        // SAFETY: stopping a HALOutput unit is synchronous with respect to
        // its IO thread, so no callback is running once Stop returns.
        unsafe {
            if !self.output_unit.is_null() {
                crate::report_status(
                    AudioOutputUnitStop(self.output_unit),
                    "Failed to stop CoreAudio output unit",
                );
                crate::report_status(
                    AudioUnitUninitialize(self.output_unit),
                    "Failed to uninitialize CoreAudio output unit",
                );
                crate::report_status(
                    AudioComponentInstanceDispose(self.output_unit),
                    "Failed to dispose CoreAudio output unit",
                );
                self.output_unit = ptr::null_mut();
            }
            if let Some(unit) = &mut self.input_unit
                && !unit.is_null()
            {
                crate::report_status(AudioOutputUnitStop(*unit), "Failed to stop CoreAudio unit");
                crate::report_status(
                    AudioUnitUninitialize(*unit),
                    "Failed to uninitialize CoreAudio unit",
                );
                crate::report_status(
                    AudioComponentInstanceDispose(*unit),
                    "Failed to dispose CoreAudio unit",
                );
                *unit = ptr::null_mut();
            }
        }
        if let Some(context) = self.output_context.take()
            // SAFETY: the unit is stopped and disposed, so no callback can
            // run; the box is uniquely owned here.
            && !context.is_null()
        {
            unsafe {
                drop(Box::from_raw(context));
            }
        }
        if let Some(context) = self.input_context.take()
            && !context.is_null()
        {
            unsafe {
                drop(Box::from_raw(context));
            }
        }
    }

    pub fn latency_ranges(&self) -> ((usize, usize), (usize, usize)) {
        latency::latency_ranges(
            self.cycle_samples(),
            self.nperiods,
            true,
            self.input_latency_frames,
            self.output_latency_frames,
        )
    }
}

unsafe impl Send for BufferedDriver {}

impl Drop for BufferedDriver {
    fn drop(&mut self) {
        self.close_fds();
    }
}

impl traits::HwWorkerDriver for BufferedDriver {
    fn cycle_samples(&self) -> usize {
        self.cycle_samples()
    }

    fn sample_rate(&self) -> i32 {
        self.sample_rate()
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

    fn stop_signaller(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        Some(self.stop_requested.clone())
    }
}

crate::impl_hw_device_for_driver!(BufferedDriver);
