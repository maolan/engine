use super::*;
use crate::{
    audio::clip::AudioClip,
    kind::Kind,
    message::{Action, DEFAULT_FADE_SAMPLES},
};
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
mod writer;

pub(crate) use writer::RecordingSession;
