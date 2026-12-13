use crate::audio::io::AudioIO;
use crate::hw::{common, options::HwOptions, traits};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tracing::{debug, warn};

mod driver;
mod thread;
mod types;

use thread::*;
use types::*;

pub use driver::HwDriver;
pub(crate) use types::is_asio_device_id;
pub use types::{AsioDeviceDescriptor, discover_asio_audio_devices};
#[cfg(test)]
mod tests;
