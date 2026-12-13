use super::*;

impl Engine {
    pub(crate) async fn handle_open_audio_device(
        &mut self,
        action: Action,
    ) -> (bool, Option<Action>) {
        let Action::OpenAudioDevice {
            device,
            input_device,
            sample_rate_hz,
            bits,
            exclusive,
            period_frames,
            nperiods,
            sync_mode,
            input_channels,
            output_channels,
            io_latency_calibration,
            ring_buffer_multiplier,
            auto_open_midi_devices,
            ..
        } = action
        else {
            return (false, None);
        };
        set_ring_buffer_multiplier(ring_buffer_multiplier);
        self.auto_open_midi_devices = auto_open_midi_devices;
        #[cfg(unix)]
        {
            let request = AudioOpenRequest {
                device: &device,
                input_device: input_device.as_deref(),
                sample_rate_hz,
                bits,
                exclusive,
                period_frames,
                nperiods,
                sync_mode,
                io_latency_calibration,
                ring_buffer_multiplier,
            };
            if self.maybe_open_jack_runtime(request).await.is_some() {
                return (true, None);
            }
        }
        let hw_opts = Self::build_hw_options(
            exclusive,
            period_frames,
            nperiods,
            sync_mode,
            input_channels,
            output_channels,
        );
        let open_result = self
            .open_non_jack_audio_device(
                &device,
                input_device.as_deref(),
                sample_rate_hz,
                bits,
                hw_opts,
            )
            .await;
        match open_result {
            Ok(()) => {}
            Err(e) => {
                error!("Failed to open audio device: {e}");
                self.notify_clients(Err(e)).await;
                return (true, None);
            }
        }
        if let Some((input, output)) = io_latency_calibration {
            self.apply_io_latency_calibration(input, output);
        }
        self.finalize_open_audio_device().await;
        if let Some(info) = self.hw_driver_info {
            let effective_action = Action::OpenAudioDevice {
                device: device.clone(),
                input_device: input_device.clone(),
                sample_rate_hz: info.sample_rate,
                bits: info.sample_bits,
                exclusive,
                period_frames,
                nperiods,
                sync_mode,
                io_latency_calibration,
                actual_period_frames: info.cycle_samples,
                input_channels: info.input_channels,
                output_channels: info.output_channels,
                bytes_per_frame: info.frame_size_bytes,
                ring_buffer_multiplier,
                auto_open_midi_devices: self.auto_open_midi_devices,
            };
            return (false, Some(effective_action));
        }
        (false, None)
    }
}
