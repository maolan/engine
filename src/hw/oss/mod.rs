use crate::audio::io::AudioIO;
use crate::hw::convert_policy;
use nix::libc;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use std::{
    fs::File,
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::fs::OpenOptionsExt,
    },
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub use super::midi_hub::MidiHub;

mod audio_core;
mod channel;
pub(crate) mod consts;
mod convert;
mod driver;
pub mod freebsd;
mod io_util;
pub(crate) mod ioctl;
mod kqueue;
pub(crate) mod position;
mod sync;

pub use self::channel::OSSChannel;
pub use self::consts::*;
pub use self::driver::HwDriver;
pub use self::ioctl::{BufferInfo, add_to_sync_group, start_sync_group};
pub use crate::hw::options::HwOptions;

use self::audio_core::DoubleBufferedChannel;
use self::convert::*;
use self::io_util::*;
use self::ioctl::*;
use self::position::{MmapProgress, stream_frame};
use self::sync::{DuplexSync, FrameClock, get_or_create_duplex_sync};

#[cfg(target_endian = "little")]
const AFMT_S16_FOREIGN: u32 = AFMT_S16_BE;
#[cfg(target_endian = "big")]
const AFMT_S16_FOREIGN: u32 = AFMT_S16_LE;
#[cfg(target_endian = "little")]
const AFMT_S24_FOREIGN: u32 = AFMT_S24_BE;
#[cfg(target_endian = "big")]
const AFMT_S24_FOREIGN: u32 = AFMT_S24_LE;
#[cfg(target_endian = "little")]
const AFMT_S32_FOREIGN: u32 = AFMT_S32_BE;
#[cfg(target_endian = "big")]
const AFMT_S32_FOREIGN: u32 = AFMT_S32_LE;

mod config;
mod control;
mod open;
mod ports;

pub use config::Audio;
#[cfg(test)]
mod tests;
