use super::{audio::track::AudioTrack, midi::mpe::MpeState, midi::track::MIDITrack};
#[cfg(feature = "plugins")]
use crate::message::{PluginGraphConnection, PluginGraphNode, PluginKind};
use crate::pitch_shift::LivePitchShifter;

use crate::kind::Kind;
use crate::{
    audio::{clip::AudioClip, io::AudioIO},
    midi::{
        clip::MIDIClip,
        io::{MIDIIO, MidiEvent},
    },
};
use arc_swap::{ArcSwap, ArcSwapOption};
use std::{
    cell::UnsafeCell,
    collections::{HashMap, HashSet},
    fmt,
    marker::PhantomData,
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
};

mod clip_render;
#[cfg(feature = "plugins")]
mod instances;
mod midi_io;
#[cfg(feature = "plugins")]
mod plugins;
mod process;
#[cfg(any(test, not(feature = "audio")))]
mod seekable_streaming;
mod session;
mod streaming;
mod track_routing;
#[cfg(all(target_os = "macos", feature = "plugins"))]
pub use instances::AuInstance;
#[cfg(all(unix, feature = "plugins"))]
pub use instances::Lv2Instance;
#[cfg(feature = "plugins")]
pub use instances::{ClapInstance, Vst3Instance};
#[cfg(feature = "plugins")]
pub(crate) use plugins::clap_parameter_event_action;
pub use process::TrackMonitorKind;
pub(crate) use streaming::{DEFAULT_RING_BUFFER_MULTIPLIER, set_ring_buffer_multiplier};

type MidiClipEvents = Arc<Vec<(usize, Vec<u8>)>>;

/// A single slot in the live/session grid.
#[derive(Debug, Clone)]
pub struct SessionSlot {
    /// Identifier of the clip assigned to this slot.
    pub clip_id: String,
    /// Groove applied only when this slot plays the referenced clip.
    pub groove: Option<crate::groove::GrooveSettings>,
    /// Whether this slot takes part in scene launches.
    pub play_enabled: bool,
    /// Whether this slot stops the track on scene launches. When neither
    /// `play_enabled` nor `stop_enabled` is set, scene launches inherit the
    /// behavior of the previously playing scene's slot on the same track.
    pub stop_enabled: bool,
}

impl SessionSlot {
    pub fn new(clip_id: String) -> Self {
        Self {
            clip_id,
            groove: None,
            play_enabled: true,
            stop_enabled: false,
        }
    }
}

pub(crate) struct TrackIoCounts {
    pub(crate) audio_ins: usize,
    pub(crate) audio_outs: usize,
    pub(crate) midi_ins: usize,
    pub(crate) midi_outs: usize,
}

mod clip_plugin;
mod construction;
mod guards;
mod runtime;

pub(crate) use clip_plugin::{AudioClipBuffer, CachedClipGrooveShifter, ClipPitchShifter};
use runtime::*;
pub use runtime::{
    HwMidiOutEvent, PendingSessionLaunch, PlayingSessionClip, Track, TrackData, TrackGuard,
    TrackRt, TrackRtCell, TransportSampleSnapshot,
};
#[cfg(test)]
mod tests;
#[cfg(feature = "plugins")]
pub(crate) use clip_plugin::ClipPluginRuntime;

#[cfg(feature = "plugins")]
use clip_plugin::*;
