use super::Worker;
use crate::message::{
    Action, Message, OfflineAutomationLane, OfflineAutomationPoint, OfflineAutomationTarget,
    OfflineBounceWork,
};
use crate::state::State;
use crate::track::Track;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use tokio::sync::mpsc::channel;

fn make_state_with_track(track: Track) -> State {
    let mut state = State::default();
    state.tracks.insert(track.name.clone(), Arc::new(track));
    state
}

fn unique_temp_wav(name: &str) -> PathBuf {
    static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);
    let id = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("maolan_{name}_{id}.wav"))
}

mod bounce;
mod freeze;
mod node;
mod stems;
