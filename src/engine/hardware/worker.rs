use super::*;

impl Engine {
    pub(crate) fn hw_device_info<D: HwDevice>(d: &D) -> HwDeviceInfo {
        (
            d.input_channels(),
            d.output_channels(),
            d.sample_rate() as usize,
            d.latency_ranges(),
        )
    }

    pub(crate) async fn publish_hw_infos(
        &mut self,
        input_channels: usize,
        output_channels: usize,
        rate: usize,
    ) {
        self.notify_event(Event::HWInfo {
            channels: input_channels,
            rate,
            input: true,
        })
        .await;
        self.notify_event(Event::HWInfo {
            channels: output_channels,
            rate,
            input: false,
        })
        .await;
    }

    #[cfg(unix)]
    pub(crate) fn jack_runtime_is_some(&self) -> bool {
        self.jack_runtime.is_some()
    }

    #[cfg(not(unix))]
    pub(crate) fn jack_runtime_is_some(&self) -> bool {
        false
    }

    pub(crate) fn can_schedule_hw_cycle(&self) -> bool {
        self.transport.playing && (self.hw_worker.is_some() || self.jack_runtime_is_some())
    }

    pub(crate) async fn ensure_hw_worker_running(&mut self) {
        if self.hw_worker.is_some() || self.hw_driver.is_none() {
            return;
        }
        let (tx, rx) = channel::<Message>(32);
        let hw = self.hw_driver.take().unwrap();
        let midi_hub = self.midi_hub.take().unwrap_or_default();
        let tx_engine = self.tx.clone();
        self.hw_capture_frame.store(
            crate::workers::hw_worker::CAPTURE_FRAME_UNKNOWN,
            std::sync::atomic::Ordering::Relaxed,
        );
        let capture_frame = self.hw_capture_frame.clone();
        let inline_render = self.rt_inline_enabled.then(|| self.inline_render.clone());
        let worker = HwWorker::new(hw, midi_hub, rx, tx_engine, capture_frame, inline_render);
        self.hw_midi.service = worker.midi_service.clone();
        self.hw_midi.master_routes_dirty = true;
        self.hw_midi.master = None;
        let handler = tokio::spawn(async move {
            worker.work().await;
        });
        self.hw_worker = Some(WorkerData::new(tx, handler));
    }

    /// Last capture-frame position reported by the HW driver, if the backend
    /// provides one. `None` = unknown; callers fall back to the input-latency
    /// heuristic.
    pub(crate) fn current_capture_frame(&self) -> Option<i64> {
        let raw = self
            .hw_capture_frame
            .load(std::sync::atomic::Ordering::Relaxed);
        (raw >= 0).then_some(raw)
    }

    pub(crate) fn build_hw_options(
        exclusive: bool,
        period_frames: usize,
        nperiods: usize,
        sync_mode: bool,
        input_channels: usize,
        output_channels: usize,
    ) -> HwOptions {
        HwOptions {
            exclusive,
            period_frames: period_frames.max(1).next_power_of_two(),
            nperiods: nperiods.max(1),
            sync_mode,
            input_channels,
            output_channels,
            ..Default::default()
        }
    }

    pub(crate) async fn open_non_jack_audio_device(
        &mut self,
        device: &str,
        input_device: Option<&str>,
        sample_rate_hz: i32,
        bits: i32,
        hw_opts: HwOptions,
    ) -> Result<(), String> {
        let hw_profile_enabled = config::env_flag(config::HW_PROFILE_ENV);
        let mut d = Self::open_hw_driver(device, input_device, sample_rate_hz, bits, hw_opts)?;
        d.set_plan_slot(self.plan_slot.clone());
        // Enable inline processing only when the selected backend implements
        // capture -> render -> playback within one hardware cycle.
        #[cfg(target_os = "macos")]
        let supports_inline = d.supports_inline_render();
        #[cfg(not(target_os = "macos"))]
        let supports_inline = cfg!(target_os = "freebsd");
        self.rt_inline_enabled = supports_inline && !config::env_opt_out("MAOLAN_RT_INLINE");
        d.set_inline_render(self.rt_inline_enabled.then(|| self.inline_render.clone()));
        let (in_channels, out_channels, rate, (in_lat, out_lat)) = Self::hw_device_info(&d);
        self.inline_render
            .configure_parallel(!config::env_opt_out("MAOLAN_RT_PARALLEL"), rate as u64);
        if hw_profile_enabled {
            let label = Self::hw_profile_backend_label(device);
            error!(
                "{} config: exclusive={}, period={}, nperiods={}, ignore_hwbuf={}, sync_mode={}, in_latency_extra={}, out_latency_extra={}, input_range={:?}, output_range={:?}",
                label,
                hw_opts.exclusive,
                hw_opts.period_frames,
                hw_opts.nperiods,
                hw_opts.ignore_hwbuf,
                hw_opts.sync_mode,
                hw_opts.input_latency_frames,
                hw_opts.output_latency_frames,
                in_lat,
                out_lat
            );
        }
        self.transport.hw_input_latency_frames = in_lat.0;
        self.transport.hw_output_latency_frames = out_lat.0;
        self.restart_render_clock();
        self.hw_input_ports = (0..in_channels)
            .filter_map(|idx| d.input_port(idx))
            .collect();
        self.hw_output_ports = (0..out_channels)
            .filter_map(|idx| d.output_port(idx))
            .collect();
        #[cfg(target_os = "freebsd")]
        let capture_buffer_frames = d.capture_buffer_frames();
        #[cfg(not(target_os = "freebsd"))]
        let capture_buffer_frames = 0;
        #[cfg(target_os = "freebsd")]
        let fresh_capture = d.fresh_capture();
        #[cfg(not(target_os = "freebsd"))]
        let fresh_capture = false;
        self.hw_driver_info = Some(HwDriverInfo {
            cycle_samples: d.cycle_samples(),
            sample_rate: d.sample_rate(),
            input_channels: in_channels,
            output_channels: out_channels,
            sample_bits: d.sample_bits(),
            frame_size_bytes: d.frame_size_bytes(),
            capture_buffer_frames,
            fresh_capture,
        });
        let sample_rate = self.sample_rate();
        let position = self.transport.transport_sample;
        if let Some(generator) = self.hw_midi.timecode_output_generator.as_mut() {
            generator.set_sample_rate(sample_rate, position);
        }
        if let Some(generator) = self.hw_midi.midi_clock_output_generator.as_mut() {
            generator.set_sample_rate(sample_rate);
        }
        // Bound the plugin-host wait by the device period (ARCHITECTURE.md
        // Phase 3): min(100 ms, 2 × period).
        #[cfg(feature = "plugins")]
        crate::plugins::ipc::set_plugin_wait_bound(
            crate::plugins::ipc::plugin_wait_bound_for_period(
                d.cycle_samples(),
                d.sample_rate().max(1) as usize,
            ),
        );
        #[cfg(unix)]
        {
            self.jack_runtime = None;
        }
        self.hw_driver = Some(d);
        self.publish_hw_ports();
        self.publish_hw_infos(in_channels, out_channels, rate).await;
        Ok(())
    }

    /// Push the current hardware port list into the plan builder and request
    /// a new render plan. Until the new plan is published, the old one keeps
    /// executing.
    pub(crate) fn publish_hw_ports(&mut self) {
        let ports = crate::plan_builder::HwPorts {
            ins: self.all_hw_input_audio_ports(),
            outs: self.all_hw_output_audio_ports(),
            buffer_size: self.current_cycle_samples(),
        };
        self.hw_ports.store(Arc::new(ports));
        self.plan_builder.mark_dirty();
    }

    pub(crate) async fn finalize_open_audio_device(&mut self) {
        self.maybe_start_freebsd_sync_group();
        if self.transport.metronome_enabled {
            self.ensure_metronome_track().await;
        }
        if self.hw_worker.is_none() && (self.hw_driver.is_some() || self.hw_driver_info.is_some()) {
            self.ensure_hw_worker_running().await;
            self.request_hw_cycle().await;
        }
        if self.auto_open_midi_devices {
            self.open_discovered_midi_hw_devices().await;
        }
    }

    pub(crate) fn hw_input_audio_port(&self, from_port: usize) -> Option<Arc<AudioIO>> {
        self.hw_driver_input_audio_port(from_port)
            .or_else(|| self.jack_input_audio_port(from_port))
    }

    pub(crate) fn hw_output_audio_port(&self, to_port: usize) -> Option<Arc<AudioIO>> {
        self.hw_driver_output_audio_port(to_port)
            .or_else(|| self.jack_output_audio_port(to_port))
    }

    pub(crate) fn all_hw_output_audio_ports(&self) -> Vec<Arc<AudioIO>> {
        if !self.hw_output_ports.is_empty() {
            return self.hw_output_ports.clone();
        }
        #[cfg(unix)]
        if let Some(jack) = &self.jack_runtime {
            return jack.audio_outs();
        }
        Vec::new()
    }

    pub(crate) fn all_hw_input_audio_ports(&self) -> Vec<Arc<AudioIO>> {
        if !self.hw_input_ports.is_empty() {
            return self.hw_input_ports.clone();
        }
        #[cfg(unix)]
        if let Some(jack) = &self.jack_runtime {
            return jack.audio_ins();
        }
        Vec::new()
    }
}
