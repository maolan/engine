use super::{AudioClipBuffer, HwMidiOutEvent, Track};
use crate::audio::clip::AudioClip;
use crate::audio::io::AudioIO;
use crate::kind::Kind;
#[cfg(feature = "plugins")]
use crate::message::PluginGraphNode;
use crate::midi::clip::MIDIClip;
use crate::midi::io::{MIDIIO, MidiEvent};
use std::sync::Arc;
use std::sync::atomic::Ordering;

mod arrangement;
mod connectable;
mod direct_graph;
mod folder;
mod groove;
mod grouped;
mod input;
mod master;
mod midi;
mod playback;
mod quantize;
mod routing;
mod session_audio;
mod session_midi;
mod stop;
mod transport;
