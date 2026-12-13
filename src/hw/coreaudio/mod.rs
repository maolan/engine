//! CoreAudio native HAL IOProc backend with HALOutput AudioUnit fallback.
//!
//! The direct path in `direct` renders into HAL buffers in the device callback
//! for native float32 output and same-device duplex. The description below
//! applies to the compatibility AudioUnit path.
//!
//! Callback-driven like WASAPI: the engine's cycle is paced by the HAL
//! render callback consuming interleaved f32 periods from bounded rtrb
//! SPSC rings (backpressure mirrors `wasapi::HwDriver`). The producer half
//! of the output ring lives in `BufferedDriver`; the consumer half lives in the
//! render callback context. For input the halves are swapped. Tiny
//! mutex+condvar gates cover wake/backpressure signalling only; sample
//! data itself is moved through the lock-free rings.
//! All CoreAudio/CoreFoundation interaction is raw FFI — no cpal,
//! coreaudio-rs, or other device-access crates.
//!
//! Ownership invariants (all `unsafe` below hinges on these):
//! - Each render/input callback receives one heap allocation via its
//!   refcon; it stays valid until `AudioOutputUnitStop` returns (stop is
//!   synchronous with respect to the IO thread) and the box is reclaimed
//!   in `close_fds`.
//! - The callback only locks the small shared gate mutex (and, on input
//!   overflow only, the consumer mutex); it never calls into driver code
//!   that could re-enter the HAL IO thread.

pub mod midi;

use crate::audio::io::AudioIO;
use crate::hw::{common, latency, options::HwOptions, traits};
use rtrb::{Consumer, Producer, RingBuffer};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_void};
use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tracing::{debug, warn};

mod buffered;
mod callbacks;
mod devices;
mod direct;
mod driver;
mod ffi;
mod unit;

use callbacks::*;
use devices::*;
use unit::*;

pub use buffered::BufferedDriver;
pub use devices::{
    AudioDeviceDescriptor, default_input_device_id, default_output_device_id,
    discover_coreaudio_audio_devices,
};
pub use driver::HwDriver;
use ffi::*;
#[cfg(test)]
mod tests;
