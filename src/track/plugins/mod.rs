use crate::message::{PluginGraphConnection, PluginGraphNode, PluginGraphPlugin, PluginKind};

use super::*;
use crate::{
    audio::io::AudioIO,
    midi::io::{MIDIIO, MidiEvent},
};
use crate::{kind::Kind, routing};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    sync::Arc,
};

mod clap;
mod clap_parameters;
mod clap_state;
pub use clap_parameters::clap_parameter_event_action;
mod connections;
mod graphs;
mod io;
mod latency;
mod lv2;
mod midi;
mod plugin_routing;
mod processing;
#[cfg(test)]
mod tests;
mod vst3_au;
