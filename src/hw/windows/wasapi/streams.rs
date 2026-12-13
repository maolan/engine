use super::*;

pub(super) fn start_output_stream(
    requested_device: String,
    requested_rate: u32,
    period_frames: usize,
    mode: WasapiMode,
    output_rx: Receiver<Vec<f32>>,
    output_recycle_tx: SyncSender<Vec<f32>>,
    cycle_tick_tx: SyncSender<()>,
) -> Result<(OutputStream, StreamInfo), String> {
    let shutdown_event = create_event("WASAPI output shutdown", true)?;
    let shutdown_event_raw = shutdown_event.0 as usize;
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let thread = thread::Builder::new()
        .name("maolan-wasapi-output".to_string())
        .spawn(move || {
            let shutdown_event = HANDLE(shutdown_event_raw as *mut c_void);
            let result = run_output_thread(
                requested_device,
                requested_rate,
                period_frames,
                mode,
                OutputThreadChannels {
                    output_rx,
                    output_recycle_tx,
                    cycle_tick_tx,
                    ready_tx: ready_tx.clone(),
                    shutdown_event,
                },
            );
            if let Err(err) = &result {
                error!("WASAPI output thread failed: {err}");
                crate::report_error(
                    ready_tx.try_send(Err(err.clone())),
                    "Failed to report WASAPI output thread startup error",
                );
            }
        })
        .map_err(|e| format!("Failed to spawn WASAPI output thread: {e}"))?;

    match ready_rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| format!("Timed out opening {}", mode.label()))?
    {
        Ok(info) => Ok((
            OutputStream {
                shutdown_event,
                thread: Some(thread),
            },
            info,
        )),
        Err(err) => {
            unsafe {
                crate::report_error(
                    SetEvent(shutdown_event),
                    "Failed to signal WASAPI output shutdown",
                );
            }
            if let Err(error) = thread.join() {
                tracing::error!("WASAPI output thread panicked during startup cleanup: {error:?}");
            }
            unsafe {
                crate::report_error(
                    CloseHandle(shutdown_event),
                    "Failed to close WASAPI output shutdown event",
                );
            }
            Err(err)
        }
    }
}

pub(super) fn start_input_stream(
    requested_device: String,
    sample_rate: u32,
    period_frames: usize,
    mode: WasapiMode,
) -> Result<(InputStream, Receiver<Vec<f32>>, StreamInfo), String> {
    let shutdown_event = create_event("WASAPI input shutdown", true)?;
    let shutdown_event_raw = shutdown_event.0 as usize;
    let (input_tx, input_rx) = mpsc::sync_channel::<Vec<f32>>(8);
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let thread = thread::Builder::new()
        .name("maolan-wasapi-input".to_string())
        .spawn(move || {
            let shutdown_event = HANDLE(shutdown_event_raw as *mut c_void);
            let result = run_input_thread(
                requested_device,
                sample_rate,
                period_frames,
                mode,
                input_tx,
                ready_tx.clone(),
                shutdown_event,
            );
            if let Err(err) = &result {
                error!("WASAPI input thread failed: {err}");
                crate::report_error(
                    ready_tx.try_send(Err(err.clone())),
                    "Failed to report WASAPI input thread startup error",
                );
            }
        })
        .map_err(|e| format!("Failed to spawn WASAPI input thread: {e}"))?;

    match ready_rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| format!("Timed out opening {} input", mode.label()))?
    {
        Ok(info) => Ok((
            InputStream {
                shutdown_event,
                thread: Some(thread),
            },
            input_rx,
            info,
        )),
        Err(err) => {
            unsafe {
                crate::report_error(
                    SetEvent(shutdown_event),
                    "Failed to signal WASAPI input shutdown",
                );
            }
            if let Err(error) = thread.join() {
                tracing::error!("WASAPI input thread panicked during startup cleanup: {error:?}");
            }
            unsafe {
                crate::report_error(
                    CloseHandle(shutdown_event),
                    "Failed to close WASAPI input shutdown event",
                );
            }
            Err(err)
        }
    }
}

pub(super) struct OutputThreadChannels {
    pub(super) output_rx: Receiver<Vec<f32>>,
    pub(super) output_recycle_tx: SyncSender<Vec<f32>>,
    pub(super) cycle_tick_tx: SyncSender<()>,
    pub(super) ready_tx: SyncSender<Result<StreamInfo, String>>,
    pub(super) shutdown_event: HANDLE,
}

pub(super) fn run_output_thread(
    requested_device: String,
    requested_rate: u32,
    period_frames: usize,
    mode: WasapiMode,
    channels: OutputThreadChannels,
) -> Result<(), String> {
    let OutputThreadChannels {
        output_rx,
        output_recycle_tx,
        cycle_tick_tx,
        ready_tx,
        shutdown_event,
    } = channels;
    let _com = ComApartment::new()?;
    let device = select_device(eRender, &requested_device)?;
    let client = open_client(&device, eRender, requested_rate, period_frames, mode)?;
    let render_client = unsafe {
        client
            .client
            .GetService::<IAudioRenderClient>()
            .map_err(|e| format!("Failed to get WASAPI render client: {e}"))?
    };
    unsafe {
        client
            .client
            .SetEventHandle(client.event)
            .map_err(|e| format!("Failed to set WASAPI render event: {e}"))?;
    }
    prime_output_with_silence(&client, &render_client)?;
    let info = client.info();
    unsafe {
        client
            .client
            .Start()
            .map_err(|e| format!("Failed to start WASAPI output: {e}"))?;
    }
    crate::report_error(
        ready_tx.try_send(Ok(info)),
        "Failed to report WASAPI output readiness",
    );

    let mut pending = VecDeque::<f32>::new();
    loop {
        let handles = [shutdown_event, client.event];
        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            break;
        }
        if wait.0 != WAIT_OBJECT_0.0 + 1 {
            return Err("WASAPI output wait failed".to_string());
        }

        fill_output_available(
            &client,
            &render_client,
            &output_rx,
            &output_recycle_tx,
            &cycle_tick_tx,
            &mut pending,
        )?;
    }

    unsafe {
        crate::report_error(client.client.Stop(), "Failed to stop WASAPI output client");
    }
    Ok(())
}

pub(super) fn run_input_thread(
    requested_device: String,
    sample_rate: u32,
    period_frames: usize,
    mode: WasapiMode,
    input_tx: SyncSender<Vec<f32>>,
    ready_tx: SyncSender<Result<StreamInfo, String>>,
    shutdown_event: HANDLE,
) -> Result<(), String> {
    let _com = ComApartment::new()?;
    let device = select_device(eCapture, &requested_device)?;
    let client = open_client(&device, eCapture, sample_rate, period_frames, mode)?;
    let capture_client = unsafe {
        client
            .client
            .GetService::<IAudioCaptureClient>()
            .map_err(|e| format!("Failed to get WASAPI capture client: {e}"))?
    };
    unsafe {
        client
            .client
            .SetEventHandle(client.event)
            .map_err(|e| format!("Failed to set WASAPI capture event: {e}"))?;
        client
            .client
            .Start()
            .map_err(|e| format!("Failed to start WASAPI input: {e}"))?;
    }

    let info = client.info();
    crate::report_error(
        ready_tx.try_send(Ok(info)),
        "Failed to report WASAPI input readiness",
    );
    let chunk_samples = period_frames.saturating_mul(client.channels);
    let mut reservoir = VecDeque::<f32>::with_capacity(chunk_samples.saturating_mul(2));
    loop {
        let handles = [shutdown_event, client.event];
        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            break;
        }
        if wait.0 != WAIT_OBJECT_0.0 + 1 {
            return Err("WASAPI input wait failed".to_string());
        }

        drain_input_available(&capture_client, client.channels, &mut reservoir)?;
        while reservoir.len() >= chunk_samples {
            let mut chunk = Vec::with_capacity(chunk_samples);
            for _ in 0..chunk_samples {
                if let Some(sample) = reservoir.pop_front() {
                    chunk.push(sample);
                }
            }
            if let Err(error) = input_tx.try_send(chunk) {
                tracing::warn!("WASAPI input queue rejected an audio chunk: {error}");
            }
        }
    }

    unsafe {
        crate::report_error(client.client.Stop(), "Failed to stop WASAPI input client");
    }
    Ok(())
}
