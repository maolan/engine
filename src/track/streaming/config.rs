use std::sync::atomic::{AtomicUsize, Ordering};

pub const DEFAULT_RING_BUFFER_MULTIPLIER: usize = 8;
/// Minimum/maximum accepted ring capacity multiplier.
const MIN_RING_BUFFER_MULTIPLIER: usize = 2;
const MAX_RING_BUFFER_MULTIPLIER: usize = 32;

/// Engine-wide ring capacity multiplier, set from
/// `Action::OpenAudioDevice::ring_buffer_multiplier` when the audio device
/// is opened. The streaming clip loader reads it when sizing new rings.
static RING_BUFFER_MULTIPLIER: AtomicUsize = AtomicUsize::new(DEFAULT_RING_BUFFER_MULTIPLIER);

/// Clamp a user-provided multiplier: 0 means "use the default" (8),
/// otherwise clamp into 2..=32.
pub fn clamp_ring_buffer_multiplier(multiplier: usize) -> usize {
    match multiplier {
        0 => DEFAULT_RING_BUFFER_MULTIPLIER,
        m => m.clamp(MIN_RING_BUFFER_MULTIPLIER, MAX_RING_BUFFER_MULTIPLIER),
    }
}

/// Store the engine-wide ring capacity multiplier (already clamped).
pub fn set_ring_buffer_multiplier(multiplier: usize) {
    RING_BUFFER_MULTIPLIER.store(clamp_ring_buffer_multiplier(multiplier), Ordering::Relaxed);
}

/// Current engine-wide ring capacity multiplier.
pub fn ring_buffer_multiplier() -> usize {
    RING_BUFFER_MULTIPLIER.load(Ordering::Relaxed)
}

/// Frames decoded per producer iteration.
pub(crate) const DECODE_CHUNK_FRAMES: usize = 4096;

/// Hard cap on live streaming producer threads across the engine. Sessions
/// with very many clips would otherwise spawn one thread (and one set of
/// rings) per clip at preload time; beyond this cap new streaming-class
/// clips fall back to a whole-file buffered decode instead.
pub(crate) const MAX_STREAMING_PRODUCERS: usize = 128;

/// Number of currently live streaming producer threads.
static LIVE_PRODUCERS: AtomicUsize = AtomicUsize::new(0);

/// Try to reserve one streaming producer slot. Returns `false` when the cap
/// is reached; callers must then fall back to a buffered decode.
pub(crate) fn try_acquire_producer_slot() -> bool {
    let mut live = LIVE_PRODUCERS.load(Ordering::Relaxed);
    loop {
        if live >= MAX_STREAMING_PRODUCERS {
            return false;
        }
        match LIVE_PRODUCERS.compare_exchange_weak(
            live,
            live + 1,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return true,
            Err(current) => live = current,
        }
    }
}

/// Return a streaming producer slot claimed with [`try_acquire_producer_slot`].
pub(crate) fn release_producer_slot() {
    LIVE_PRODUCERS.fetch_sub(1, Ordering::Relaxed);
}
