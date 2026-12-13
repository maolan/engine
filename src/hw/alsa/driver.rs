use super::*;

pub struct HwDriver {
    pub(super) duplex_linked: bool,
    pub(super) capture_mmap: bool,
    pub(super) playback_mmap: bool,
    pub(super) capture: PCM,
    pub(super) playback: PCM,
    pub(super) audio_ins: Vec<Arc<AudioIO>>,
    pub(super) audio_outs: Vec<Arc<AudioIO>>,
    pub(super) output_gain_linear: f32,
    pub(super) output_balance: f32,
    pub(super) sample_rate: usize,
    pub(super) period_frames: usize,
    pub(super) channels_in: usize,
    pub(super) channels_out: usize,
    pub(super) nperiods: usize,
    pub(super) sync_mode: bool,
    pub(super) input_latency_frames: usize,
    pub(super) output_latency_frames: usize,
    pub(super) capture_format: SampleFormat,
    pub(super) playback_format: SampleFormat,
    pub(super) capture_buffer_i8: Vec<i8>,
    pub(super) capture_buffer_i16: Vec<i16>,
    pub(super) capture_buffer_i32: Vec<i32>,
    pub(super) capture_temp_i32: Vec<i32>,
    pub(super) capture_f32_buffer: Vec<f32>,
    pub(super) playback_buffer_i8: Vec<i8>,
    pub(super) playback_buffer_i16: Vec<i16>,
    pub(super) playback_buffer_i32: Vec<i32>,
    pub(super) playback_f32_buffer: Vec<f32>,
    pub(super) playing: Arc<AtomicBool>,
    pub(super) stop_requested: Arc<AtomicBool>,
    pub(super) xrun_count: u64,
    /// Current render plan; when set, the RT cycle reads/writes plan arena
    /// buffers instead of the legacy port buffers.
    pub(super) plan_slot: Option<Arc<crate::render_plan::PlanSlot>>,
}

impl Default for HwOptions {
    fn default() -> Self {
        Self {
            exclusive: false,
            period_frames: 1024,
            nperiods: 2,
            input_channels: 0,
            output_channels: 0,
            ignore_hwbuf: false,
            sync_mode: false,
            input_latency_frames: 0,
            output_latency_frames: 0,
        }
    }
}

impl std::fmt::Debug for HwDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HwDriver")
            .field("audio_ins", &self.audio_ins.len())
            .field("audio_outs", &self.audio_outs.len())
            .field("output_gain_linear", &self.output_gain_linear)
            .field("output_balance", &self.output_balance)
            .field("sample_rate", &self.sample_rate)
            .field("period_frames", &self.period_frames)
            .field("channels_in", &self.channels_in)
            .field("channels_out", &self.channels_out)
            .field("nperiods", &self.nperiods)
            .field("sync_mode", &self.sync_mode)
            .field("input_latency_frames", &self.input_latency_frames)
            .field("output_latency_frames", &self.output_latency_frames)
            .finish()
    }
}

impl HwDriver {
    pub fn new_with_options(
        output_device: &str,
        input_device: Option<&str>,
        rate: i32,
        bits: i32,
        options: HwOptions,
    ) -> Result<Self, String> {
        let input_device = input_device.unwrap_or(output_device);
        let capture = PCM::new(input_device, Direction::Capture, false)
            .map_err(|e| error_fmt::backend_open_error("ALSA", "capture", input_device, e))?;
        let playback = PCM::new(output_device, Direction::Playback, false)
            .map_err(|e| error_fmt::backend_open_error("ALSA", "playback", output_device, e))?;

        let period = options.period_frames.max(1);
        let nperiods = options.nperiods.max(1);
        let buffer_frames = period.saturating_mul(nperiods);

        let capture_target = desired_channels(
            &capture,
            rate as usize,
            period,
            buffer_frames,
            options.input_channels,
        );
        let playback_target = desired_channels(
            &playback,
            rate as usize,
            period,
            buffer_frames,
            options.output_channels,
        );

        let (channels_in, capture_format, capture_period) = configure_pcm(
            &capture,
            rate as usize,
            capture_target,
            period,
            buffer_frames,
            bits,
        )?;
        let (channels_out, playback_format, playback_period) = configure_pcm(
            &playback,
            rate as usize,
            playback_target,
            period,
            buffer_frames,
            bits,
        )?;

        let actual_period = capture_period.max(playback_period).max(1);
        if actual_period != period || capture_period != playback_period {
            tracing::info!(
                "ALSA requested period {} adjusted to {} (capture={}, playback={})",
                period,
                actual_period,
                capture_period,
                playback_period
            );
        }

        let actual_rate = capture
            .hw_params_current()
            .map_err(|e| e.to_string())?
            .get_rate()
            .map_err(|e| e.to_string())?;

        let sample_rate = actual_rate as usize;
        let audio_ins: Vec<Arc<AudioIO>> = (0..channels_in)
            .map(|_| Arc::new(AudioIO::new(actual_period)))
            .collect();
        let audio_outs: Vec<Arc<AudioIO>> = (0..channels_out)
            .map(|_| Arc::new(AudioIO::new(actual_period)))
            .collect();

        let capture_mmap = capture
            .hw_params_current()
            .map_err(|e| e.to_string())?
            .get_access()
            .map_err(|e| e.to_string())?
            == Access::MMapInterleaved;
        let playback_mmap = playback
            .hw_params_current()
            .map_err(|e| e.to_string())?
            .get_access()
            .map_err(|e| e.to_string())?
            == Access::MMapInterleaved;
        tracing::info!(capture_mmap, playback_mmap, "ALSA access modes");
        let duplex_linked = playback.link(&capture).is_ok();
        let mut driver = Self {
            duplex_linked,
            capture_mmap,
            playback_mmap,
            capture,
            playback,
            audio_ins,
            audio_outs,
            output_gain_linear: 1.0,
            output_balance: 0.0,
            sample_rate,
            period_frames: actual_period,
            channels_in,
            channels_out,
            nperiods,
            sync_mode: options.sync_mode,
            input_latency_frames: options.input_latency_frames,
            output_latency_frames: options.output_latency_frames,
            capture_format,
            playback_format,
            capture_buffer_i8: vec![0; actual_period * channels_in],
            capture_buffer_i16: vec![0; actual_period * channels_in],
            capture_buffer_i32: vec![0; actual_period * channels_in],
            capture_temp_i32: vec![0; actual_period * channels_in],
            capture_f32_buffer: vec![0.0; actual_period * channels_in],
            playback_buffer_i8: vec![0; actual_period * channels_out],
            playback_buffer_i16: vec![0; actual_period * channels_out],
            playback_buffer_i32: vec![0; actual_period * channels_out],
            playback_f32_buffer: vec![0.0; actual_period * channels_out],
            playing: Arc::new(AtomicBool::new(false)),
            stop_requested: Arc::new(AtomicBool::new(false)),
            xrun_count: 0,
            plan_slot: None,
        };
        driver.start_duplex()?;
        Ok(driver)
    }

    pub fn new(device: &str, rate: i32, bits: i32) -> Result<Self, String> {
        Self::new_with_options(device, None, rate, bits, HwOptions::default())
    }

    pub fn close_fds(&mut self) {
        // ALSA does not need explicit fd closing before process exit.
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.playing.store(playing, Ordering::Relaxed);
        if playing {
            if (self.capture.state() != State::Running || self.playback.state() != State::Running)
                && let Err(error) = self.restart_duplex()
            {
                tracing::error!(%error, "ALSA duplex restart failed");
            }
        } else {
            self.force_silence_now();
        }
    }

    pub(super) fn force_silence_now(&mut self) {
        self.capture_buffer_i8.fill(0);
        self.capture_buffer_i16.fill(0);
        self.capture_buffer_i32.fill(0);
        self.capture_temp_i32.fill(0);
        self.capture_f32_buffer.fill(0.0);
        self.playback_buffer_i8.fill(0);
        self.playback_buffer_i16.fill(0);
        self.playback_buffer_i32.fill(0);
        self.playback_f32_buffer.fill(0.0);
        if let Some(slot) = &self.plan_slot {
            let plan = slot.load();
            ports::clear_hw_arena_buffers(&plan);
        }
    }

    // Like JACK2's ALSA startup: silence and commit the complete playback
    // ring before starting the linked duplex pair. Respect each mmap region
    // rather than assuming the whole ring is contiguous.
    pub(super) fn start_duplex(&mut self) -> Result<(), String> {
        if self.playback_mmap {
            let io = self.playback.io_bytes();
            let frame_bytes = self.playback.frames_to_bytes(1) as usize;
            let frames = self
                .playback
                .hw_params_current()
                .map_err(|e| e.to_string())?
                .get_buffer_size()
                .map_err(|e| e.to_string())? as usize;
            let mut done = 0;
            while done < frames {
                self.playback.avail_update().map_err(|e| e.to_string())?;
                let mut copied = 0;
                let committed = io
                    .mmap(frames - done, |area| {
                        area.fill(0);
                        copied = area.len() / frame_bytes;
                        copied
                    })
                    .map_err(|e| e.to_string())?;
                if committed == 0 || committed != copied {
                    return Err("ALSA could not prefill the playback ring".into());
                }
                done += committed;
            }
        } else {
            let frames = self
                .playback
                .hw_params_current()
                .map_err(|e| e.to_string())?
                .get_buffer_size()
                .map_err(|e| e.to_string())?;
            let silence = vec![0u8; self.playback.frames_to_bytes(frames) as usize];
            let io = self.playback.io_bytes();
            let mut done = 0;
            while done < frames as usize {
                let offset = self.playback.frames_to_bytes(done as i64) as usize;
                let written = io.writei(&silence[offset..]).map_err(|e| e.to_string())?;
                if written == 0 {
                    return Err("ALSA playback prefill made no progress".into());
                }
                done += written;
            }
        }
        if self.playback.state() == State::Prepared {
            self.playback.start().map_err(|e| e.to_string())?;
        }
        if !self.duplex_linked && self.capture.state() == State::Prepared {
            self.capture.start().map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) fn restart_duplex(&mut self) -> Result<(), String> {
        crate::report_error(
            self.playback.drop(),
            "Failed to drop ALSA playback device before restart",
        );
        if !self.duplex_linked {
            crate::report_error(
                self.capture.drop(),
                "Failed to drop ALSA capture device before restart",
            );
        }
        self.playback.prepare().map_err(|e| e.to_string())?;
        if self.capture.state() != State::Prepared {
            self.capture.prepare().map_err(|e| e.to_string())?;
        }
        self.force_silence_now();
        self.start_duplex()
    }

    pub fn input_channels(&self) -> usize {
        self.channels_in
    }

    pub fn output_channels(&self) -> usize {
        self.channels_out
    }

    pub fn sample_rate(&self) -> i32 {
        self.sample_rate as i32
    }

    pub fn cycle_samples(&self) -> usize {
        self.period_frames
    }

    pub fn sample_bits(&self) -> i32 {
        self.playback_format.bits()
    }

    pub fn frame_size_bytes(&self) -> usize {
        self.channels_out * (self.playback_format.bits() as usize / 8)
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

    pub fn output_meter_linear(&self, gain: f32, balance: f32) -> Vec<f32> {
        if let Some(slot) = &self.plan_slot {
            let plan = slot.load();
            common::output_meter_linear_from_plan(&plan, gain, balance)
        } else {
            common::output_meter_linear(self.audio_outs.len(), gain, balance)
        }
    }

    pub fn run_cycle(&mut self) -> Result<(), String> {
        if self.stop_requested.load(Ordering::Acquire) {
            return Ok(());
        }
        let result = self.run_active_cycle();
        // The worker raises this flag to interrupt an in-flight mmap transfer
        // during Quit. The transfer must unwind without processing partial
        // capture data, but cancellation is not a hardware failure.
        if self.stop_requested.load(Ordering::Acquire) {
            Ok(())
        } else if result.is_err()
            && (matches!(self.capture.state(), State::XRun | State::Suspended)
                || matches!(self.playback.state(), State::XRun | State::Suspended)
                || result
                    .as_ref()
                    .is_err_and(|error| error.contains("short mmap")))
        {
            self.xrun_count += 1;
            tracing::warn!(
                count = self.xrun_count,
                "ALSA duplex xrun; restarting both streams"
            );
            self.restart_duplex()
        } else {
            result
        }
    }
}
