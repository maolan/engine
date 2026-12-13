use super::*;
use crate::audio::clip::AudioClip;
use crate::audio::io::AudioIO;
use crate::history::{create_inverse_action, create_inverse_actions, should_record};
use crate::kind::Kind;
use crate::message::{ClipMoveFrom, ClipMoveTo, MidiLearnBinding, TrackMidiLearnTarget};
#[cfg(feature = "plugins")]
use crate::plugins::types::Vst3PluginState;
use crate::state::State;
use crate::track::Track;
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn make_state_with_track(track: Track) -> State {
    let mut state = State::default();
    state.tracks.insert(track.name.clone(), Arc::new(track));
    state
}

fn binding(cc: u8) -> MidiLearnBinding {
    MidiLearnBinding {
        device: Some("midi".to_string()),
        channel: 1,
        cc,
    }
}

mod clip_bounds;
mod core;
mod grouped;
mod track_bindings;
