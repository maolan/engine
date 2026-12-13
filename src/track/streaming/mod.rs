//! Streaming audio clip playback.
//!
//! A [`StreamingClipBuffer`] decodes an audio file incrementally on a
//! producer thread, resamples to the engine sample rate when needed, and
//! pushes per-channel planes into one SPSC `rtrb` ring per channel. The
//! audio-thread consumer ([`StreamingClipBuffer::read_frames`]) reads frames
//! sequentially out of the rings and silence-fills on underrun.
//!
//! Seek semantics (v1): the rings act as a pure delay line. The consumer
//! tracks the next expected source frame; when a read arrives whose start
//! frame is not the sequential continuation (a transport seek, loop wrap, or
//! clip re-launch), it posts the requested absolute source frame to the
//! producer. The producer restarts its incremental decoder from the
//! beginning of the file and decodes-and-discards until the requested frame
//! (container seeking is not used), then resumes pushing at the next free
//! slot in the rings without clearing them. The audio already buffered in
//! the rings is therefore played once more before the new position lands —
//! that latency is accepted for v1. Sequential playback (the common player
//! case) never posts a seek and pays no seek cost.
//!
//! Lockstep invariant: the producer always writes the exact same frame count
//! to every channel ring, so `min(slots)` across rings is the readable frame
//! count for all channels at once.

/// Default ring capacity multiplier (× period frames per channel ring).
mod buffer;
mod config;
mod offline;
mod producer;
mod resampler;

#[cfg(feature = "audio")]
pub use buffer::StreamingClipBuffer;
pub(crate) use config::{DECODE_CHUNK_FRAMES, release_producer_slot, try_acquire_producer_slot};
pub use config::{
    DEFAULT_RING_BUFFER_MULTIPLIER, ring_buffer_multiplier, set_ring_buffer_multiplier,
};
#[cfg(feature = "audio")]
pub(crate) use offline::OfflineReader;
#[cfg(all(test, feature = "audio"))]
mod tests;

#[cfg(feature = "audio")]
use offline::*;
#[cfg(feature = "audio")]
use producer::*;
#[cfg(feature = "audio")]
use resampler::*;
