use super::*;

pub(super) struct OutputGate {
    pub(super) stopped: bool,
}

pub(super) struct OutputShared {
    pub(super) gate: Mutex<OutputGate>,
    pub(super) condvar: Condvar,
    pub(super) playing: AtomicBool,
    pub(super) xruns: AtomicUsize,
    pub(super) wait_timeout: Duration,
    pub(super) idle_timeout: Duration,
}

pub(super) struct OutputCallbackContext {
    pub(super) shared: Arc<OutputShared>,
    pub(super) consumer: Consumer<f32>,
    /// Reusable de-interleave scratch for one HAL slice; avoids any
    /// per-callback allocation or mutex-protected sample reservoir.
    pub(super) scratch: RefCell<Vec<f32>>,
    pub(super) last_sample_time: Cell<Option<f64>>,
}

pub(super) struct InputShared {
    pub(super) consumer: Mutex<Consumer<f32>>,
    pub(super) channels: usize,
    /// Full-period drops caused by input overflow (oldest frames dropped).
    pub(super) overflow_drops: AtomicUsize,
    pub(super) xruns: AtomicUsize,
}

pub(super) struct InputCallbackContext {
    pub(super) shared: Arc<InputShared>,
    pub(super) producer: Producer<f32>,
    /// Reusable interleave scratch for one HAL slice.
    pub(super) scratch: RefCell<Vec<f32>>,
    pub(super) last_sample_time: Cell<Option<f64>>,
}

/// Resolve an `AudioBufferList` into per-channel (base, stride, offset)
/// triples, covering both the single interleaved buffer and the
/// per-channel (non-interleaved) layouts.
pub(super) fn channel_layouts(io_data: *mut AudioBufferList) -> Vec<(*mut f32, usize, usize)> {
    if io_data.is_null() {
        return Vec::new();
    }
    // SAFETY: `io_data` is a valid AudioBufferList provided by the HAL with
    // m_number_buffers buffers. We index past the nominal 1-element array
    // using the documented variable-length layout.
    unsafe {
        let list = &*io_data;
        let count = list.m_number_buffers as usize;
        let first = ptr::addr_of!(list.m_buffers[0]).cast::<AudioBuffer>();
        let buffers = std::slice::from_raw_parts(first, count);
        let mut layouts = Vec::new();
        for buffer in buffers {
            if buffer.m_data.is_null() {
                continue;
            }
            let stride = buffer.m_number_channels.max(1) as usize;
            for channel in 0..stride {
                layouts.push((buffer.m_data.cast::<f32>(), stride, channel));
            }
        }
        layouts
    }
}

/// Pull `frames * channels` samples from the ring into the HAL output
/// buffers. While the transport is playing, block up to one period for the
/// engine to catch up (device-paced backpressure); once stopped (or at
/// startup), only wait a short jitter grace and then emit silence — the HAL
/// render callback must return within the buffer period or the device
/// glitches.
pub(super) fn fill_output_buffers(
    context: &mut OutputCallbackContext,
    frames: usize,
    io_data: *mut AudioBufferList,
) {
    let shared = &context.shared;
    let layouts = channel_layouts(io_data);
    let needed = frames.saturating_mul(layouts.len().max(1));
    let mut scratch = context.scratch.borrow_mut();
    scratch.clear();
    let popped = {
        let Ok(mut gate) = shared.gate.lock() else {
            return;
        };
        loop {
            while scratch.len() < needed
                && let Ok(sample) = context.consumer.pop()
            {
                scratch.push(sample);
            }
            if scratch.len() >= needed || gate.stopped {
                break;
            }
            let wait = if shared.playing.load(Ordering::Acquire) {
                shared.wait_timeout
            } else {
                shared.idle_timeout
            };
            if wait.is_zero() {
                break;
            }
            let (guard, timeout) = match shared.condvar.wait_timeout(gate, wait) {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
            gate = guard;
            if timeout.timed_out() {
                break;
            }
        }
        scratch.len()
    };
    drop(scratch);
    let mut copied = 0_usize;
    if !layouts.is_empty() {
        let scratch = context.scratch.borrow();
        for frame in 0..frames {
            for (base, stride, offset) in &layouts {
                let sample = if copied < popped {
                    scratch.get(copied).copied().unwrap_or(0.0)
                } else {
                    0.0
                };
                // SAFETY: `base` points at a live f32 buffer of
                // frames * stride samples owned by the HAL for this callback.
                unsafe {
                    *base.add(frame.saturating_mul(*stride) + offset) = sample;
                }
                copied += 1;
            }
        }
    }
    if copied < needed {
        shared.xruns.fetch_add(1, Ordering::Relaxed);
    }
    // Wake a producer blocked on a full ring.
    shared.condvar.notify_all();
}

pub(super) unsafe extern "C" fn render_callback(
    in_ref_con: *mut c_void,
    _io_action_flags: *mut u32,
    in_time_stamp: *const c_void,
    _in_bus_number: u32,
    in_number_frames: u32,
    io_data: *mut AudioBufferList,
) -> i32 {
    if in_ref_con.is_null() {
        return 0;
    }
    // SAFETY: the refcon box lives until `close_fds` reclaims it after the
    // unit is stopped; the HAL guarantees io_data validity for the call.
    // The box is uniquely owned (never aliased), so `&mut` is sound.
    let context = unsafe { &mut *(in_ref_con as *mut OutputCallbackContext) };
    let (discontinuity, last) = sample_time_discontinuity(
        context.last_sample_time.get(),
        in_time_stamp,
        in_number_frames,
    );
    if let Some(last) = last {
        if discontinuity {
            context.shared.xruns.fetch_add(1, Ordering::Relaxed);
            if let Some(previous) = context.last_sample_time.get() {
                debug!(
                    dropped_frames = discontinuity_frames(previous, last, in_number_frames),
                    "CoreAudio: output sample-time discontinuity (xrun-class event)"
                );
            }
        }
        context.last_sample_time.set(Some(last));
    }
    fill_output_buffers(context, in_number_frames as usize, io_data);
    0
}

/// Interleave an incoming `AudioBufferList` and push it into the input
/// ring, dropping the oldest complete frames when full.
pub(super) fn push_input_buffers(
    context: &mut InputCallbackContext,
    frames: usize,
    io_data: *mut AudioBufferList,
) {
    let shared = &context.shared;
    let layouts = channel_layouts(io_data);
    if layouts.is_empty() {
        return;
    }
    let _channels = layouts.len();
    let mut chunk = context.scratch.borrow_mut();
    chunk.clear();
    for frame in 0..frames {
        for (base, stride, offset) in &layouts {
            // SAFETY: `base` points at a live f32 buffer of
            // frames * stride samples owned by the HAL for this callback.
            let sample = unsafe { *base.add(frame.saturating_mul(*stride) + offset) };
            chunk.push(sample);
        }
    }
    let mut offset = 0_usize;
    while offset < chunk.len() {
        match context.producer.push(chunk[offset]) {
            Ok(()) => offset += 1,
            Err(sample) => {
                // Ring full: drop the oldest complete frame and retry.
                chunk[offset] = match sample {
                    rtrb::PushError::Full(v) => v,
                };
                let Ok(mut consumer) = shared.consumer.lock() else {
                    return;
                };
                let frame_samples = shared.channels.max(1);
                for _ in 0..frame_samples {
                    if consumer.pop().is_err() {
                        break;
                    }
                }
                // This counter advances once per dropped complete frame; the
                // retry below always frees exactly one frame before pushing again.
                shared.overflow_drops.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

pub(super) unsafe extern "C" fn input_callback(
    in_ref_con: *mut c_void,
    _io_action_flags: *mut u32,
    in_time_stamp: *const c_void,
    _in_bus_number: u32,
    in_number_frames: u32,
    io_data: *mut AudioBufferList,
) -> i32 {
    if in_ref_con.is_null() {
        return 0;
    }
    // SAFETY: same ownership invariant as `render_callback`; the box is
    // uniquely owned, so `&mut` is sound.
    let context = unsafe { &mut *(in_ref_con as *mut InputCallbackContext) };
    let (discontinuity, last) = sample_time_discontinuity(
        context.last_sample_time.get(),
        in_time_stamp,
        in_number_frames,
    );
    if let Some(last) = last {
        if discontinuity {
            context.shared.xruns.fetch_add(1, Ordering::Relaxed);
        }
        context.last_sample_time.set(Some(last));
    }
    push_input_buffers(context, in_number_frames as usize, io_data);
    0
}
