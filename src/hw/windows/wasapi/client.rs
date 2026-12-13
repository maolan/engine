use super::*;

pub(super) struct WasapiClient {
    pub(super) client: IAudioClient,
    pub(super) event: HANDLE,
    pub(super) actual_buffer_frames: usize,
    pub(super) sample_rate: usize,
    pub(super) channels: usize,
    pub(super) period_frames: usize,
    pub(super) latency_frames: usize,
}

impl WasapiClient {
    pub(super) fn info(&self) -> StreamInfo {
        StreamInfo {
            sample_rate: self.sample_rate,
            channels: self.channels,
            period_frames: self.period_frames,
            actual_buffer_frames: self.actual_buffer_frames,
            latency_frames: self.latency_frames,
        }
    }
}

impl Drop for WasapiClient {
    fn drop(&mut self) {
        unsafe {
            crate::report_error(
                CloseHandle(self.event),
                "Failed to close WASAPI event handle",
            );
        }
    }
}

pub(super) fn open_client(
    device: &IMMDevice,
    flow: windows::Win32::Media::Audio::EDataFlow,
    requested_rate: u32,
    period_frames: usize,
    mode: WasapiMode,
) -> Result<WasapiClient, String> {
    let client = unsafe {
        device
            .Activate::<IAudioClient>(CLSCTX_ALL, None)
            .map_err(|e| format!("Failed to activate WASAPI client: {e}"))?
    };
    let format = build_float_mix_format(&client, requested_rate, mode)?;
    let sample_rate = format.Format.nSamplesPerSec;
    let stream_flags = match mode {
        WasapiMode::SharedLowLatency => {
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
        }
        WasapiMode::Exclusive => AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    };

    let actual_period_frames = match mode {
        WasapiMode::SharedLowLatency => initialise_low_latency(&client, &format, period_frames)?,
        WasapiMode::Exclusive => {
            initialise_exclusive(&client, &format, period_frames, stream_flags)?
        }
    } as usize;

    let actual_buffer_frames = unsafe {
        client
            .GetBufferSize()
            .map_err(|e| format!("Failed to query WASAPI buffer size: {e}"))?
    } as usize;
    let latency_hns = unsafe { client.GetStreamLatency().unwrap_or_default() };
    let latency_frames = ref_time_to_frames(latency_hns, sample_rate) as usize;
    let event = if flow == eRender {
        create_event("WASAPI render event", false)?
    } else if flow == eCapture {
        create_event("WASAPI capture event", false)?
    } else {
        create_event("WASAPI event", false)?
    };
    let channels = format.Format.nChannels;
    warn!(
        flow = if flow == eRender { "render" } else { "capture" },
        actual_buffer_frames,
        sample_rate,
        actual_period_frames,
        channels,
        latency_frames,
        "WASAPI stream opened"
    );

    Ok(WasapiClient {
        client,
        event,
        actual_buffer_frames,
        sample_rate: sample_rate as usize,
        channels: format.Format.nChannels as usize,
        period_frames: actual_period_frames,
        latency_frames,
    })
}

pub(super) fn initialise_low_latency(
    client: &IAudioClient,
    format: &WAVEFORMATEXTENSIBLE,
    period_frames: usize,
) -> Result<u32, String> {
    let client3 = client
        .cast::<IAudioClient3>()
        .map_err(|_| "WASAPI shared low-latency mode requires IAudioClient3".to_string())?;
    let mut default_period = 0;
    let mut fundamental_period = 0;
    let mut min_period = 0;
    let mut max_period = 0;
    unsafe {
        client3
            .GetSharedModeEnginePeriod(
                &format.Format,
                &mut default_period,
                &mut fundamental_period,
                &mut min_period,
                &mut max_period,
            )
            .map_err(|e| format!("Failed to query WASAPI shared low-latency periods: {e}"))?;
    }
    let period = align_low_latency_period(
        period_frames as u32,
        default_period,
        fundamental_period,
        min_period,
        max_period,
    );
    warn!(
        requested_period_frames = period_frames,
        default_period,
        fundamental_period,
        min_period,
        max_period,
        selected_period = period,
        "WASAPI shared low-latency period selection"
    );
    unsafe {
        client3
            .InitializeSharedAudioStream(
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                period,
                &format.Format,
                None,
            )
            .map_err(|e| format!("Failed to initialize WASAPI shared low-latency stream: {e}"))?;
    }
    Ok(period)
}

pub(super) fn initialise_exclusive(
    client: &IAudioClient,
    format: &WAVEFORMATEXTENSIBLE,
    period_frames: usize,
    stream_flags: u32,
) -> Result<u32, String> {
    let period_hns = frames_to_ref_time(period_frames as u32, format.Format.nSamplesPerSec);
    unsafe {
        client
            .Initialize(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                stream_flags,
                period_hns,
                period_hns,
                &format.Format,
                None,
            )
            .map_err(|e| format!("Failed to initialize WASAPI exclusive stream: {e}"))?;
    }
    Ok(period_frames as u32)
}

pub(super) fn build_float_mix_format(
    client: &IAudioClient,
    requested_rate: u32,
    mode: WasapiMode,
) -> Result<WAVEFORMATEXTENSIBLE, String> {
    let mix_ptr = unsafe {
        client
            .GetMixFormat()
            .map_err(|e| format!("Failed to query WASAPI mix format: {e}"))?
    };
    if mix_ptr.is_null() {
        return Err("WASAPI returned a null mix format".to_string());
    }

    let mix = unsafe { *mix_ptr };
    unsafe {
        CoTaskMemFree(Some(mix_ptr.cast::<c_void>()));
    }
    let channels = mix.nChannels.max(1);
    let sample_rate = requested_rate.max(1);
    let block_align = channels.saturating_mul(4);
    let channel_mask = if channels <= 32 {
        (1_u32 << channels) - 1
    } else {
        0
    };

    let mut format = WAVEFORMATEXTENSIBLE::default();
    format.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE as u16;
    format.Format.nChannels = channels;
    format.Format.nSamplesPerSec = sample_rate;
    format.Format.nAvgBytesPerSec = sample_rate.saturating_mul(block_align as u32);
    format.Format.nBlockAlign = block_align;
    format.Format.wBitsPerSample = 32;
    format.Format.cbSize =
        (std::mem::size_of::<WAVEFORMATEXTENSIBLE>() - std::mem::size_of::<WAVEFORMATEX>()) as u16;
    format.Samples.wValidBitsPerSample = 32;
    format.dwChannelMask = channel_mask;
    format.SubFormat = KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;

    let mut closest: *mut WAVEFORMATEX = ptr::null_mut();
    let share_mode = match mode {
        WasapiMode::SharedLowLatency => AUDCLNT_SHAREMODE_SHARED,
        WasapiMode::Exclusive => AUDCLNT_SHAREMODE_EXCLUSIVE,
    };
    let closest_out = match mode {
        WasapiMode::SharedLowLatency => Some(&mut closest as *mut *mut WAVEFORMATEX),
        WasapiMode::Exclusive => None,
    };
    let supported = unsafe { client.IsFormatSupported(share_mode, &format.Format, closest_out) };
    if supported.is_err() && share_mode == AUDCLNT_SHAREMODE_EXCLUSIVE {
        // Exclusive mode validates the channel mask strictly: for more than
        // eight channels the generated contiguous mask contains undefined
        // speaker positions (multichannel USB interfaces reject it). Retry
        // with a DIRECTOUT mask, which is the standard way to stream an
        // arbitrary channel count without positional semantics.
        format.dwChannelMask = 0;
        let supported_directout =
            unsafe { client.IsFormatSupported(share_mode, &format.Format, None) };
        if supported_directout.is_ok() {
            return Ok(format);
        }
    }
    if !closest.is_null() {
        unsafe {
            CoTaskMemFree(Some(closest.cast::<c_void>()));
        }
    }
    if supported.is_err() {
        return Err(format!(
            "WASAPI device does not support 32-bit float at {sample_rate} Hz"
        ));
    }

    Ok(format)
}

pub(super) fn fill_output_available(
    client: &WasapiClient,
    render_client: &IAudioRenderClient,
    output_rx: &Receiver<Vec<f32>>,
    output_recycle_tx: &SyncSender<Vec<f32>>,
    cycle_tick_tx: &SyncSender<()>,
    pending: &mut VecDeque<f32>,
) -> Result<usize, String> {
    let available_frames = unsafe {
        let padding = client
            .client
            .GetCurrentPadding()
            .map_err(|e| format!("Failed to query WASAPI output padding: {e}"))?;
        client.actual_buffer_frames.saturating_sub(padding as usize)
    };
    if available_frames == 0 {
        return Ok(0);
    }

    while pending.len() < available_frames.saturating_mul(client.channels) {
        match output_rx.try_recv() {
            Ok(period) => {
                pending.extend(period.iter().copied());
                let _ = output_recycle_tx.try_send(period);
                if let Err(TrySendError::Disconnected(())) = cycle_tick_tx.try_send(()) {
                    tracing::debug!("WASAPI cycle tick receiver has been dropped");
                }
            }
            Err(_) => break,
        }
    }

    let sample_count = available_frames.saturating_mul(client.channels);
    let buffer = unsafe {
        render_client
            .GetBuffer(available_frames as u32)
            .map_err(|e| format!("Failed to get WASAPI output buffer: {e}"))?
    };
    let dst = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<f32>(), sample_count) };
    let mut underrun = false;
    for sample in dst.iter_mut() {
        if let Some(src) = pending.pop_front() {
            *sample = src;
        } else {
            *sample = 0.0;
            underrun = true;
        }
    }
    unsafe {
        render_client
            .ReleaseBuffer(available_frames as u32, 0)
            .map_err(|e| format!("Failed to release WASAPI output buffer: {e}"))?;
    }
    if underrun {
        debug!(available_frames, "WASAPI output underrun");
    }
    Ok(available_frames)
}

pub(super) fn prime_output_with_silence(
    client: &WasapiClient,
    render_client: &IAudioRenderClient,
) -> Result<(), String> {
    let buffer = unsafe {
        render_client
            .GetBuffer(client.actual_buffer_frames as u32)
            .map_err(|e| format!("Failed to prime WASAPI output: {e}"))?
    };
    let sample_count = client.actual_buffer_frames.saturating_mul(client.channels);
    unsafe {
        ptr::write_bytes(buffer.cast::<f32>(), 0, sample_count);
        render_client
            .ReleaseBuffer(
                client.actual_buffer_frames as u32,
                AUDCLNT_BUFFERFLAGS_SILENT.0 as u32,
            )
            .map_err(|e| format!("Failed to release primed WASAPI output: {e}"))?;
    }
    Ok(())
}

pub(super) fn drain_input_available(
    capture_client: &IAudioCaptureClient,
    channels: usize,
    reservoir: &mut VecDeque<f32>,
) -> Result<(), String> {
    loop {
        let mut data = ptr::null_mut();
        let mut frames = 0_u32;
        let mut flags = 0_u32;
        let result =
            unsafe { capture_client.GetBuffer(&mut data, &mut frames, &mut flags, None, None) };
        if result.is_err() || frames == 0 {
            break;
        }
        let samples = frames as usize * channels;
        if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 {
            reservoir.extend(std::iter::repeat_n(0.0, samples));
        } else {
            let src = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), samples) };
            reservoir.extend(src.iter().copied());
        }
        if (flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32) != 0 {
            debug!(frames, "WASAPI input discontinuity");
        }
        unsafe {
            capture_client
                .ReleaseBuffer(frames)
                .map_err(|e| format!("Failed to release WASAPI input buffer: {e}"))?;
        }
    }
    Ok(())
}
