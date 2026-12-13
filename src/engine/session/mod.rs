use super::*;
use crate::engine::fields::SessionFields;
use crate::{
    kind::Kind,
    message::SessionSlotState,
    message::{Action, LaunchQuantization, SessionAction},
    track::{SessionSlot, Track, TrackData},
};
use std::path::Path;

#[derive(Clone, Copy)]
struct SessionSceneLengthTiming {
    launch_quantization: LaunchQuantization,
    bpm: f64,
    tsig_num: u16,
    tsig_denom: u16,
    sample_rate: f64,
}

mod actions;
mod diagnostics;
mod dispatch;
mod paths;
mod reports;
mod slots;

pub(crate) use dispatch::{undo_inverse, undo_inverse_actions, undo_should_record};
