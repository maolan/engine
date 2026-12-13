use crate::audio::track::AudioTrack;
#[cfg(feature = "plugins")]
use crate::message::{PluginGraphNode, PluginKind};
use crate::midi::track::MIDITrack;

/// Selects one of the four per-lane monitor vectors on a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackMonitorKind {
    Input,
    Disk,
    MidiInput,
    MidiDisk,
}

use super::*;
use crate::{audio::io::AudioIO, midi::io::MIDIIO};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

mod automation;
mod construction;
mod folder;
mod metronome;
mod offline;
mod plugins;
mod render;
mod routing;
mod state;
