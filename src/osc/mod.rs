use crate::connectable::ConnectableRef;
use crate::kind::Kind;
#[cfg(feature = "plugins")]
use crate::message::PluginGraphNode;
use crate::message::{
    Action, AudioClipData, ClipMoveFrom, ClipMoveTo, GlobalMidiLearnTarget, LaunchQuantization,
    Message, MidiClipData, MidiControllerData, MidiLearnBinding, MidiNoteData, MidiRawEventData,
    MpeExpressionCurve, MpeExpressionPoint, MpeNoteExpression, OfflineAutomationLane,
    OfflineAutomationTarget, PitchCorrectionPointData, SessionMidiLearnTarget, TempoPoint,
    TimeSignaturePoint, TrackAutomationMode, TrackColor, TrackMidiLearnTarget,
};
use crate::modulator::Modulator;
use std::{
    net::{SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tokio::sync::mpsc::Sender;

const OSC_LISTEN_ADDR: &str = "0.0.0.0:9000";
const WAKEUP_PACKET: &[u8] = b"\0";

mod clips;
mod codec;
mod devices;
mod graph;
mod helpers;
mod learn;
mod midi;
#[cfg(feature = "plugins")]
mod plugins;
mod protocol;
mod router;
mod server;

use clips::*;
use devices::*;
use graph::*;
use helpers::*;
use learn::*;
use midi::*;
use router::*;

pub use codec::{OscArg, build_error_packet, build_osc_packet};
use protocol::OscArgs;
use protocol::parse_osc_request;
pub use server::OscServer;
#[cfg(test)]
mod tests;

#[cfg(feature = "plugins")]
use plugins::*;
