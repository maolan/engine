mod action;
mod automation;
mod bounce;
mod clips;
mod data;
mod event;
mod plugins;
mod query;
mod session;
mod transport;

pub use action::*;
pub use automation::*;
pub use bounce::*;
pub use clips::*;
pub use data::*;
pub use event::*;
pub use plugins::*;
pub use query::*;
pub use session::*;
pub use transport::*;

pub use crate::connectable::{ConnectableConnection, ConnectableRef};
use crate::midi::io::MidiEvent;

#[derive(Clone, Debug)]
pub struct HwMidiEvent {
    pub device: String,
    pub event: MidiEvent,
}
