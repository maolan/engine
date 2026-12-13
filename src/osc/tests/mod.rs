use super::{OscArg, build_error_packet, build_osc_packet, parse_osc_request};
#[cfg(feature = "plugins")]
use crate::connectable::ConnectableRef;
use crate::kind::Kind;
#[cfg(feature = "plugins")]
use crate::message::PluginGraphNode;
use crate::message::{Action, OfflineAutomationTarget, TrackAutomationMode, TrackMidiLearnTarget};

fn osc_packet(address: &str) -> Vec<u8> {
    build_osc_packet(address, "", &[])
}

fn osc_packet_with_args(address: &str, type_tags: &str, args: &[OscArg]) -> Vec<u8> {
    build_osc_packet(address, type_tags, args)
}

mod clips;
mod misc;
#[cfg(feature = "plugins")]
mod parameters;
#[cfg(feature = "plugins")]
mod plugin_state;
#[cfg(feature = "plugins")]
mod plugins;
#[cfg(feature = "plugins")]
mod queries;
mod track;
mod transport;
