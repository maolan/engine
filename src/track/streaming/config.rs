#[cfg(all(test, feature = "audio"))]
use std::sync::atomic::{AtomicUsize, Ordering};

pub const DEFAULT_RING_BUFFER_MULTIPLIER: usize = 8;
/// Minimum/maximum accepted ring capacity multiplier.
const MIN_RING_BUFFER_MULTIPLIER: usize = 2;
const MAX_RING_BUFFER_MULTIPLIER: usize = 32;

/// Clamp a user-provided multiplier: 0 means "use the default" (8),
/// otherwise clamp into 2..=32.
pub fn clamp_ring_buffer_multiplier(multiplier: usize) -> usize {
    match multiplier {
        0 => DEFAULT_RING_BUFFER_MULTIPLIER,
        m => m.clamp(MIN_RING_BUFFER_MULTIPLIER, MAX_RING_BUFFER_MULTIPLIER),
    }
}

/// Retain the device-setting entry point for protocol compatibility. Preloaded
/// decoded buffers do not require a playback ring.
pub fn set_ring_buffer_multiplier(multiplier: usize) {
    let _ = clamp_ring_buffer_multiplier(multiplier);
}

/// Frames decoded per producer iteration.
#[cfg(feature = "audio")]
pub(crate) const DECODE_CHUNK_FRAMES: usize = 4096;

/// Hard cap on live streaming producer threads across the engine.
#[cfg(all(test, feature = "audio"))]
pub(crate) const MAX_STREAMING_PRODUCERS: usize = 128;

/// Number of currently live streaming producer threads.
#[cfg(all(test, feature = "audio"))]
static LIVE_PRODUCERS: AtomicUsize = AtomicUsize::new(0);

/// Try to reserve one streaming producer slot.
#[cfg(all(test, feature = "audio"))]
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
#[cfg(all(test, feature = "audio"))]
pub(crate) fn release_producer_slot() {
    LIVE_PRODUCERS.fetch_sub(1, Ordering::Relaxed);
}
