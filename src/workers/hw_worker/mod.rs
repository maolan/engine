use crate::{
    hw::traits::{HwMidiHub, HwWorkerDriver},
    message::{HwMidiEvent, Message},
};
#[cfg(unix)]
use nix::libc;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::{Receiver, Sender};
use tracing::error;

/// Sentinel stored in the capture-frame mirror when the backend reports no
/// capture position (or has not run a cycle yet).
mod asynchronous;
mod cycle;
mod events;
mod legacy;
mod types;

use events::*;
pub(crate) use types::CAPTURE_FRAME_UNKNOWN;
use types::*;
pub use types::{Backend, HwWorker};
#[cfg(test)]
mod tests;
