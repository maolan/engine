use super::*;
use crate::{
    audio::clip::AudioClip,
    kind::Kind,
    message::{Action, DEFAULT_FADE_SAMPLES},
    midi::clip::MIDIClip,
};
#[cfg(feature = "midi")]
use midly::{
    Arena, Format, Header, MetaMessage, Smf, Timing, TrackEvent, TrackEventKind,
    live::LiveEvent,
    num::{u15, u24, u28},
};
#[cfg(feature = "midi")]
use std::fs::File;
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

mod capture;
mod flush;
mod peaks;
mod requests;
#[cfg(test)]
mod tests;
mod timing;
