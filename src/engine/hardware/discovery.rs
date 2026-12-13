use super::*;

impl Engine {
    pub(crate) fn finalize_midi_hw_devices(mut devices: Vec<String>) -> Vec<String> {
        devices.sort();
        devices.dedup();
        devices
    }

    #[cfg(any(target_os = "freebsd", target_os = "linux", target_os = "openbsd"))]
    pub(crate) fn discover_midi_hw_devices_from_dir(path: &str, prefixes: &[&str]) -> Vec<String> {
        let devices = read_dir(path)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter_map(|path| {
                        let name = path.file_name()?.to_str()?;
                        prefixes
                            .iter()
                            .any(|prefix| name.starts_with(prefix))
                            .then(|| path.to_string_lossy().into_owned())
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self::finalize_midi_hw_devices(devices)
    }

    pub(crate) fn discover_midi_hw_devices() -> Vec<String> {
        #[cfg(target_os = "freebsd")]
        let devices = Self::discover_midi_hw_devices_from_dir("/dev", &["umidi", "midi"]);
        #[cfg(target_os = "linux")]
        let devices = Self::discover_midi_hw_devices_from_dir("/dev/snd", &["midiC"]);
        #[cfg(target_os = "openbsd")]
        let devices = Self::discover_midi_hw_devices_from_dir("/dev", &["midi"]);
        #[cfg(target_os = "windows")]
        let devices = {
            let mut devices = wasapi::list_midi_input_devices();
            devices.extend(wasapi::list_midi_output_devices());
            Self::finalize_midi_hw_devices(devices)
        };
        #[cfg(target_os = "macos")]
        let devices = {
            let mut devices = crate::hw::coremidi::list_midi_input_devices();
            devices.extend(crate::hw::coremidi::list_midi_output_devices());
            Self::finalize_midi_hw_devices(devices)
        };
        devices
    }

    pub(crate) fn open_hw_driver(
        device: &str,
        _input_device: Option<&str>,
        sample_rate_hz: i32,
        bits: i32,
        hw_opts: HwOptions,
    ) -> Result<HwDriver, String> {
        #[cfg(any(
            target_os = "windows",
            target_os = "freebsd",
            target_os = "linux",
            target_os = "macos"
        ))]
        {
            HwDriver::new_with_options(device, _input_device, sample_rate_hz, bits, hw_opts)
                .map_err(|e| e.to_string())
        }
        #[cfg(target_os = "openbsd")]
        {
            HwDriver::new_with_options(device, sample_rate_hz, bits, hw_opts)
                .map_err(|e| e.to_string())
        }
    }

    pub(crate) fn hw_profile_backend_label(_device: &str) -> &'static str {
        #[cfg(target_os = "windows")]
        let label = if crate::hw::asio::is_asio_device_id(_device) {
            "ASIO"
        } else {
            "WASAPI"
        };
        #[cfg(target_os = "macos")]
        let label = "CoreAudio";
        #[cfg(target_os = "linux")]
        let label = "ALSA";
        #[cfg(target_os = "freebsd")]
        let label = "OSS";
        #[cfg(target_os = "openbsd")]
        let label = "sndio";
        label
    }

    #[cfg(target_os = "freebsd")]
    pub(crate) fn maybe_start_freebsd_sync_group(&self) {
        if let Some(oss) = &self.hw_driver
            && !oss.start_duplex_sync()
        {
            tracing::warn!("Failed to start OSS duplex synchronization");
        }
    }

    #[cfg(not(target_os = "freebsd"))]
    pub(crate) fn maybe_start_freebsd_sync_group(&self) {}

    pub(crate) async fn open_discovered_midi_hw_devices(&mut self) {
        for device in Self::discover_midi_hw_devices() {
            // Prefixed ids (e.g. `coremidi:in:0:name`, `wasapi:out:1:name`)
            // are direction-specific; opening them the other way is a
            // spurious failure. Plain device nodes (e.g. /dev/snd/midiC0D0)
            // support both directions.
            let is_input = device.contains(":in:");
            let is_output = device.contains(":out:");
            let (want_input, want_output) = if is_input || is_output {
                (is_input, is_output)
            } else {
                (true, true)
            };
            if let Some(worker) = &self.hw_worker {
                // The worker performs the actual open and responds with the
                // real result via Message::Response, which is forwarded to
                // clients; notifying an optimistic Ok here would produce a
                // spurious success followed by a contradictory Err when the
                // open fails in the worker.
                if want_input
                    && let Err(e) = worker
                        .tx
                        .send(Message::HWOpenMidiInputDevice(device.clone()))
                        .await
                {
                    tracing::warn!("Error requesting MIDI input open for {device}: {e}");
                }
                if want_output
                    && let Err(e) = worker
                        .tx
                        .send(Message::HWOpenMidiOutputDevice(device.clone()))
                        .await
                {
                    tracing::warn!("Error requesting MIDI output open for {device}: {e}");
                }
            } else {
                let opened_in = want_input
                    && self
                        .midi_hub
                        .as_mut()
                        .and_then(|midi_hub| midi_hub.open_input(&device).ok())
                        .is_some();
                let opened_out = want_output
                    && self
                        .midi_hub
                        .as_mut()
                        .and_then(|midi_hub| midi_hub.open_output(&device).ok())
                        .is_some();
                if opened_in {
                    self.notify_clients(Ok(Action::OpenMidiInputDevice(device.clone())))
                        .await;
                }
                if opened_out {
                    self.notify_clients(Ok(Action::OpenMidiOutputDevice(device.clone())))
                        .await;
                }
            }
        }
    }
}
