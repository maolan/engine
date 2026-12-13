use super::*;
#[cfg(target_os = "linux")]
use crate::hw::alsa::{HwDriver, HwOptions, MidiHub};
#[cfg(target_os = "macos")]
use crate::hw::coreaudio::HwDriver;
#[cfg(target_os = "macos")]
use crate::hw::coremidi::MidiHub;
#[cfg(unix)]
use crate::hw::jack::JackRuntime;
#[cfg(target_os = "macos")]
use crate::hw::options::HwOptions;
#[cfg(target_os = "windows")]
use crate::hw::options::HwOptions;
#[cfg(target_os = "freebsd")]
use crate::hw::oss::{HwDriver, HwOptions};
#[cfg(target_os = "openbsd")]
use crate::hw::sndio::{HwDriver, HwOptions, MidiHub};
use crate::hw::traits::HwWorkerDriver;
#[cfg(target_os = "windows")]
use crate::hw::wasapi;
#[cfg(target_os = "windows")]
use crate::hw::windows::HwDriver;
use crate::track::set_ring_buffer_multiplier;
#[cfg(target_os = "linux")]
use crate::workers::alsa_worker::HwWorker;
#[cfg(target_os = "macos")]
use crate::workers::coreaudio_worker::HwWorker;
#[cfg(target_os = "freebsd")]
use crate::workers::oss_worker::HwWorker;
#[cfg(target_os = "openbsd")]
use crate::workers::sndio_worker::HwWorker;
#[cfg(target_os = "windows")]
use crate::workers::windows_worker::HwWorker;
use crate::{
    audio::io::AudioIO,
    engine::HwDriverInfo,
    hw::{config, traits::HwDevice},
    message::{Action, Message},
};
#[cfg(any(target_os = "freebsd", target_os = "linux", target_os = "openbsd"))]
use std::fs::read_dir;
use std::sync::Arc;
use tokio::sync::mpsc::channel;
use tracing::error;

mod discovery;
mod dispatch;
mod jack_transport;
mod open;
mod ports;
mod worker;
