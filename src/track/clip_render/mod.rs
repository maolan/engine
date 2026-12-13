#[cfg(feature = "plugins")]
use crate::message::{PluginGraphNode, PluginKind};
use crate::pitch_shift::LivePitchShifter;

use super::*;
#[cfg(feature = "plugins")]
use crate::audio::io::AudioIO;
use crate::midi::io::MidiEvent;
#[cfg(feature = "midi")]
use midly::{MetaMessage, Smf, Timing, TrackEventKind, live::LiveEvent};
#[cfg(feature = "plugins")]
use serde_json::Value;
#[cfg(feature = "plugins")]
use std::collections::HashSet;
use std::{path::Path, sync::Arc};

mod audio;
mod cache;
mod fades;
mod helpers;
mod midi;
mod midi_cache;
mod mix;
mod runtime;
mod runtime_cache;
mod segments;
#[cfg(feature = "audio")]
pub(crate) use helpers::ClipStrategy;
use helpers::*;
#[cfg(all(test, feature = "audio"))]
mod tests;
