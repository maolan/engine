use super::*;

pub(super) struct OutputShared {
    pub(super) gate: Mutex<()>,
    pub(super) condvar: Condvar,
    pub(super) stopped: AtomicBool,
    pub(super) playing: AtomicBool,
    pub(super) xruns: AtomicUsize,
}

pub(super) struct OutputCallbackContext {
    pub(super) shared: Arc<OutputShared>,
    pub(super) consumer: Consumer<f32>,
    /// Reusable de-interleave scratch for one HAL slice.
    pub(super) scratch: RefCell<Vec<f32>>,
    pub(super) layouts: RefCell<Vec<(*mut f32, usize, usize)>>,
    pub(super) last_sample_time: Cell<Option<f64>>,
}

pub(super) struct InputShared {
    pub(super) consumer: Mutex<Consumer<f32>>,
    /// Complete input frames discarded because the bounded ring was full.
    pub(super) overflow_drops: AtomicUsize,
    pub(super) xruns: AtomicUsize,
}

pub(super) struct InputCallbackContext {
    pub(super) shared: Arc<InputShared>,
    pub(super) producer: Producer<f32>,
    /// Reusable interleave scratch for one HAL slice.
    pub(super) scratch: RefCell<Vec<f32>>,
    pub(super) layouts: RefCell<Vec<(*mut f32, usize, usize)>>,
    pub(super) last_sample_time: Cell<Option<f64>>,
}

/// Resolve an `AudioBufferList` into per-channel (base, stride, offset)
/// triples, covering both the single interleaved buffer and the
/// per-channel (non-interleaved) layouts.
pub(super) fn channel_layouts_into(
    io_data: *mut AudioBufferList,
    layouts: &mut Vec<(*mut f32, usize, usize)>,
) {
    layouts.clear();
    if io_data.is_null() {
        return;
    }
    // SAFETY: `io_data` is a valid AudioBufferList provided by the HAL with
    // m_number_buffers buffers. We index past the nominal 1-element array
    // using the documented variable-length layout.
    unsafe {
        let list = &*io_data;
        let count = list.m_number_buffers as usize;
        let first = ptr::addr_of!(list.m_buffers[0]).cast::<AudioBuffer>();
        let buffers = std::slice::from_raw_parts(first, count);
        for buffer in buffers {
            if buffer.m_data.is_null() {
                continue;
            }
            let stride = buffer.m_number_channels.max(1) as usize;
            for channel in 0..stride {
                layouts.push((buffer.m_data.cast::<f32>(), stride, channel));
            }
        }
    }
}

/// Pull `frames * channels` samples from the ring into the HAL output
/// buffers. A starved ring emits silence immediately; the device callback
/// never waits for the engine or a mutex.
pub(super) fn fill_output_buffers(
    context: &mut OutputCallbackContext,
    frames: usize,
    io_data: *mut AudioBufferList,
) {
    let shared = &context.shared;
    let mut layouts = context.layouts.borrow_mut();
    channel_layouts_into(io_data, &mut layouts);
    let channels = layouts.len();
    let needed = frames.saturating_mul(channels);
    let mut scratch = context.scratch.borrow_mut();
    scratch.clear();
    if !shared.stopped.load(Ordering::Acquire) {
        // The producer publishes individual samples. Only consume complete
        // frames from this snapshot, leaving any partially published frame
        // for the next callback so channel alignment survives an underrun.
        let available = context.consumer.slots();
        let complete_samples = available
            .checked_div(channels)
            .unwrap_or(0)
            .saturating_mul(channels)
            .min(needed);
        while scratch.len() < complete_samples
            && let Ok(sample) = context.consumer.pop()
        {
            scratch.push(sample);
        }
    }
    let popped = scratch.len();
    drop(scratch);
    let scratch = context.scratch.borrow();
    for frame in 0..frames {
        for (channel, (base, stride, offset)) in layouts.iter().enumerate() {
            let index = frame.saturating_mul(channels).saturating_add(channel);
            let sample = if index < popped { scratch[index] } else { 0.0 };
            // SAFETY: `base` points at a live f32 buffer of
            // frames * stride samples owned by the HAL for this callback.
            unsafe {
                *base.add(frame.saturating_mul(*stride) + offset) = sample;
            }
        }
    }
    if popped < needed && shared.playing.load(Ordering::Acquire) {
        shared.xruns.fetch_add(1, Ordering::Relaxed);
    }
    // Wake the producer if it is waiting for ring space.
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
        }
        context.last_sample_time.set(Some(last));
    }
    fill_output_buffers(context, in_number_frames as usize, io_data);
    0
}

/// Interleave an incoming `AudioBufferList` and push complete frames into the
/// input ring. When full, discard the rest of this callback rather than
/// locking the consumer or splitting a frame across ring positions.
pub(super) fn push_input_buffers(
    context: &mut InputCallbackContext,
    frames: usize,
    io_data: *mut AudioBufferList,
) {
    let shared = &context.shared;
    let mut layouts = context.layouts.borrow_mut();
    channel_layouts_into(io_data, &mut layouts);
    let channels = layouts.len();
    if channels == 0 {
        return;
    }
    let mut chunk = context.scratch.borrow_mut();
    chunk.clear();
    for frame in 0..frames {
        for (base, stride, offset) in layouts.iter() {
            // SAFETY: `base` points at a live f32 buffer of
            // frames * stride samples owned by the HAL for this callback.
            let sample = unsafe { *base.add(frame.saturating_mul(*stride) + offset) };
            chunk.push(sample);
        }
    }
    for (frame, samples) in chunk.chunks_exact(channels).enumerate() {
        let free = context.producer.slots();
        if free < channels {
            shared
                .overflow_drops
                .fetch_add(frames - frame, Ordering::Relaxed);
            shared.xruns.fetch_add(1, Ordering::Relaxed);
            break;
        }
        for &sample in samples {
            if context.producer.push(sample).is_err() {
                shared.xruns.fetch_add(1, Ordering::Relaxed);
                return;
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
