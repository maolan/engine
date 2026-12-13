use super::*;

/// Body of the dedicated ASIO owner thread: owns the COM guard, the driver,
/// and the stream; bridges them to the engine through SPSC rings.
pub(super) fn asio_thread_main(
    info: maolan_asio::DriverInfo,
    params: StreamParams,
    report_tx: SyncSender<Result<OpenReport, String>>,
    control_rx: Receiver<ControlMsg>,
) {
    if let Err(e) = asio_thread_run(info, params, &report_tx, control_rx)
        && report_tx.send(Err(e)).is_err()
    {
        // The constructor went away; nothing left to notify.
    }
}

pub(super) fn asio_thread_run(
    info: maolan_asio::DriverInfo,
    params: StreamParams,
    report_tx: &SyncSender<Result<OpenReport, String>>,
    control_rx: Receiver<ControlMsg>,
) -> Result<(), String> {
    let guard = maolan_asio::com::initialize()
        .map_err(|e| format!("Failed to initialize COM for ASIO: {e:?}"))?;
    let mut driver = maolan_asio::Driver::open(&info, &guard)
        .map_err(|e| format!("Failed to open ASIO driver '{}': {e}", info.name))?;
    let (device_inputs, device_outputs) = driver
        .channels()
        .map_err(|e| format!("ASIO driver '{}' channel query failed: {e}", info.name))?;
    let num_inputs = choose_channels(device_inputs as usize, params.min_inputs);
    let num_outputs = choose_channels(device_outputs as usize, params.min_outputs);
    if num_outputs == 0 {
        return Err(format!(
            "ASIO driver '{}' reports no output channels",
            info.name
        ));
    }
    let (driver_in_latency, driver_out_latency) = driver.latencies().unwrap_or((0, 0));

    // The rings carry sample streams independent of the negotiated period
    // size, so they are sized from the request; the callback paces itself
    // by the negotiated `ctx.frames()`.
    let out_samples = params
        .requested_period
        .saturating_mul(num_outputs)
        .max(num_outputs);
    let out_capacity = params
        .nperiods
        .saturating_mul(out_samples)
        .max(out_samples)
        .max(1);
    let (output_producer, mut output_consumer) = RingBuffer::<f32>::new(out_capacity);
    let input = if num_inputs > 0 {
        let in_samples = params
            .requested_period
            .saturating_mul(num_inputs)
            .max(num_inputs);
        let in_capacity = in_samples.saturating_mul(4).max(in_samples).max(1);
        let (input_producer, input_consumer) = RingBuffer::<f32>::new(in_capacity);
        let shared = Arc::new(InputShared {
            consumer: Mutex::new(input_consumer),
            channels: num_inputs,
            overflow_drops: AtomicUsize::new(0),
            xruns: AtomicUsize::new(0),
        });
        Some((input_producer, shared))
    } else {
        None
    };
    let output_shared = Arc::new(OutputShared {
        gate: Mutex::new(OutputGate {
            stopped: false,
            started: false,
        }),
        condvar: Condvar::new(),
        playing: AtomicBool::new(false),
        xruns: AtomicUsize::new(0),
        idle_timeout: Duration::from_millis(2),
    });

    let stream_config = maolan_asio::StreamConfig {
        sample_rate: params.requested_rate,
        buffer_size: params.requested_period,
        num_inputs,
        num_outputs,
    };
    let callback_shared = output_shared.clone();
    let report_input_shared = input.as_ref().map(|(_, shared)| shared.clone());
    let mut callback_input = input;
    let mut out_scratch: Vec<f32> = Vec::with_capacity(out_samples);
    let mut in_scratch: Vec<f32> = Vec::with_capacity(
        params
            .requested_period
            .saturating_mul(num_inputs)
            .max(num_inputs),
    );
    let mut stream = driver
        .stream(&stream_config, move |mut ctx| {
            let frames = ctx.frames();
            // Outputs: backpressured drain of the interleaved ring into the
            // per-channel driver buffers. While the transport is playing,
            // block briefly for the engine to catch up (a small fixed
            // grace — the callback must return well within the buffer
            // period or the driver stalls); once stopped (or at startup),
            // only wait a short jitter grace and then emit silence.
            let out_shared = &callback_shared;
            let channels = ctx.num_outputs();
            let needed = frames.saturating_mul(channels);
            out_scratch.clear();
            let popped = {
                let Ok(mut gate) = out_shared.gate.lock() else {
                    return;
                };
                gate.started = true;
                loop {
                    while out_scratch.len() < needed
                        && let Ok(sample) = output_consumer.pop()
                    {
                        out_scratch.push(sample);
                    }
                    if out_scratch.len() >= needed || gate.stopped {
                        break;
                    }
                    let wait = if out_shared.playing.load(Ordering::Acquire) {
                        STARVED_GRACE
                    } else {
                        out_shared.idle_timeout
                    };
                    if wait.is_zero() {
                        break;
                    }
                    let (guard, timeout) = match out_shared.condvar.wait_timeout(gate, wait) {
                        Ok(pair) => pair,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    gate = guard;
                    if timeout.timed_out() {
                        break;
                    }
                }
                out_scratch.len()
            };
            let mut copied = 0_usize;
            for frame in 0..frames {
                for ch in 0..channels {
                    let sample = if copied < popped {
                        out_scratch.get(copied).copied().unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    if let Some(dst) = ctx.output(ch).get_mut(frame) {
                        *dst = sample;
                    }
                    copied += 1;
                }
            }
            if copied < needed {
                out_shared.xruns.fetch_add(1, Ordering::Relaxed);
            }
            // Wake a producer blocked on a full ring.
            out_shared.condvar.notify_all();

            // Inputs: interleave the per-channel driver buffers into the
            // ring. The callback must never block: if the ring cannot hold
            // the whole switch, drop the oldest complete frames in ONE
            // bounded mutex acquisition (keeping the newest data and frame
            // alignment), then push without any retry loop. A single
            // producer (this callback) and the room just made guarantee the
            // pushes succeed; the residual failures only defend against a
            // poisoned mutex and drop the newest sample rather than wait.
            if let Some((producer, in_shared)) = callback_input.as_mut()
                && in_shared.channels > 0
            {
                in_scratch.clear();
                for frame in 0..frames {
                    for ch in 0..in_shared.channels {
                        in_scratch.push(ctx.input(ch).get(frame).copied().unwrap_or(0.0));
                    }
                }
                let deficit = in_scratch.len().saturating_sub(producer.slots());
                if deficit > 0 {
                    let dropped_frames = deficit.div_ceil(in_shared.channels);
                    let dropped_samples = dropped_frames.saturating_mul(in_shared.channels);
                    if let Ok(mut consumer) = in_shared.consumer.lock() {
                        for _ in 0..dropped_samples {
                            if consumer.pop().is_err() {
                                break;
                            }
                        }
                    }
                    in_shared
                        .overflow_drops
                        .fetch_add(dropped_frames, Ordering::Relaxed);
                    in_shared.xruns.fetch_add(dropped_frames, Ordering::Relaxed);
                }
                for sample in &in_scratch {
                    if producer.push(*sample).is_err() {
                        // Unreachable while the mutex above succeeded; drop
                        // the newest sample rather than block the switch.
                        in_shared.overflow_drops.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        })
        .map_err(|e| format!("Failed to create ASIO stream on '{}': {e}", info.name))?;
    let period_frames = stream.buffer_size;
    let sample_rate = stream.current_sample_rate().round().max(1.0) as usize;
    stream
        .start()
        .map_err(|e| format!("Failed to start ASIO stream on '{}': {e}", info.name))?;

    wait_for_stream_start(&output_shared, STARTUP_TIMEOUT)?;

    let report = OpenReport {
        output_producer,
        output_shared: output_shared.clone(),
        input_shared: report_input_shared,
        sample_rate,
        period_frames,
        input_channels: num_inputs,
        output_channels: num_outputs,
        input_latency_frames: driver_in_latency.max(0) as usize,
        output_latency_frames: driver_out_latency.max(0) as usize,
    };
    if report_tx.send(Ok(report)).is_err() {
        // Constructor went away mid-open; unwind and dispose on this
        // thread (the stream drop below stops and disposes).
        return Ok(());
    }

    // Event pump: the buffer-switch callback runs on the driver's own
    // thread; here we only drain accumulated driver events until shutdown.
    loop {
        match control_rx.recv_timeout(EVENT_POLL_INTERVAL) {
            Ok(ControlMsg::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let events = stream.take_events();
                if events & maolan_asio::stream::event::OVERLOAD != 0 {
                    output_shared.xruns.fetch_add(1, Ordering::Relaxed);
                }
                if events & maolan_asio::stream::event::RESET_REQUESTED != 0 {
                    warn!(
                        driver = info.name,
                        "ASIO driver requested a reset; continuing with current parameters"
                    );
                }
                if events & maolan_asio::stream::event::BUFFER_SIZE_CHANGED != 0 {
                    warn!(
                        driver = info.name,
                        "ASIO driver changed its buffer size; continuing with current parameters"
                    );
                }
                if events & maolan_asio::stream::event::RESYNC_REQUESTED != 0 {
                    debug!(driver = info.name, "ASIO resync request");
                }
                if events & maolan_asio::stream::event::SAMPLE_RATE_CHANGED != 0 {
                    warn!(
                        driver = info.name,
                        rate = stream.current_sample_rate(),
                        "ASIO sample rate changed mid-stream"
                    );
                }
            }
        }
    }
    crate::report_error(stream.stop(), "Failed to stop ASIO stream");
    Ok(())
}
