//! Incremental decoding and resampling used to preload immutable clip buffers.
//! Producer-ring playback remains compiled only for its legacy focused tests.

#[cfg(all(test, feature = "audio"))]
mod buffer;
mod config;
#[cfg(feature = "audio")]
mod offline;
#[cfg(feature = "audio")]
mod producer;
#[cfg(feature = "audio")]
mod resampler;

#[cfg(all(test, feature = "audio"))]
pub use buffer::StreamingClipBuffer;
#[cfg(feature = "audio")]
pub(crate) use config::DECODE_CHUNK_FRAMES;
pub use config::{DEFAULT_RING_BUFFER_MULTIPLIER, set_ring_buffer_multiplier};
#[cfg(all(test, feature = "audio"))]
pub(crate) use config::{release_producer_slot, try_acquire_producer_slot};
#[cfg(feature = "audio")]
pub(crate) use offline::OfflineReader;
#[cfg(all(test, feature = "audio"))]
mod tests;

#[cfg(all(test, feature = "audio"))]
use offline::*;
#[cfg(feature = "audio")]
use producer::*;
#[cfg(feature = "audio")]
use resampler::*;
