mod bounce;
mod bounce_workers;
mod clip_history;
mod clips;
mod folder_plugins;
mod folders;
mod history_osc;
mod modulator;
mod playback;
mod recording;
mod routing;
mod session_queue;
mod session_queue_more;
mod session_runtime;
mod stop;
mod transport;

use super::*;
use crate::audio::clip::AudioClip;
#[cfg(feature = "plugins")]
use crate::message::PluginKind;
use crate::message::ProcessTask;
use crate::midi::clip::MIDIClip;
use crate::track::Track;
#[cfg(feature = "plugins")]
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc::channel;
use tokio::time::{Duration as TokioDuration, timeout};

fn make_engine_with_client() -> (Engine, tokio::sync::mpsc::Receiver<Message>) {
    let (engine_tx, engine_rx) = channel(16);
    let mut engine = Engine::new(engine_rx, engine_tx);
    let (client_tx, client_rx) = channel(16);
    engine.clients.push(client_tx);
    (engine, client_rx)
}
fn insert_track(engine: &mut Engine, track: Track) {
    engine
        .state
        .lock()
        .tracks
        .insert(track.name.clone(), Arc::new(track));
    engine.publish_state_snapshot();
}

fn insert_track_for_modulator_test(engine: &mut Engine, track: Track) {
    engine
        .state
        .lock()
        .tracks
        .insert(track.name.clone(), Arc::new(track));
    engine.publish_state_snapshot();
}

async fn engine_with_playing_and_slotted_clip() -> Engine {
    let (mut engine, _client_rx) = make_engine_with_client();
    let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
    let mut playing_clip = AudioClip::new("audio/playing.wav".to_string(), 0, 200);
    playing_clip.id = "clip-playing".to_string();
    let mut queued_clip = AudioClip::new("audio/queued.wav".to_string(), 0, 100);
    queued_clip.id = "clip-queued".to_string();
    track.audio.push_clip(playing_clip);
    track.audio.push_clip(queued_clip);
    insert_track(&mut engine, track);

    for (scene_index, clip_id) in [(0, "clip-playing"), (1, "clip-queued")] {
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index,
                clip_id: Some(clip_id.to_string()),
            })
            .await;
    }

    engine.transport.playing = true;
    engine.transport.session_clip_playback_enabled = true;
    engine.transport.session_transport_sample = 1_000;
    {
        let state = engine.state.lock();
        let mut track = state.tracks.get("track").expect("track exists").lock();
        track
            .rt
            .playing_session_clips
            .push(crate::track::PlayingSessionClip {
                scene_index: 0,
                clip_id: "clip-playing".to_string(),
                kind: Kind::Audio,
                play_position_samples: 150,
                elapsed_samples: 150,
                loop_enabled: true,
                loop_start_samples: 0,
                loop_end_samples: 0,
                stop_at_sample: None,
                active_midi_notes: std::collections::HashSet::new(),
            });
    }
    engine
}

fn plan_task_node(
    plan: &crate::render_plan::RenderPlan,
    name: &str,
    want: fn(&crate::message::ProcessTask) -> bool,
) -> usize {
    use crate::message::ProcessTask;
    use crate::render_plan::Op;
    plan.nodes
        .iter()
        .enumerate()
        .find_map(|(i, op)| match op {
            Op::Task { task, .. } => {
                let track = match task {
                    ProcessTask::Track(t)
                    | ProcessTask::FolderInput(t)
                    | ProcessTask::FolderOutput(t) => t,
                    #[cfg(feature = "plugins")]
                    ProcessTask::Plugin { track, .. } => track,
                };
                if track.lock().name == name && want(task) {
                    Some(i)
                } else {
                    None
                }
            }
            _ => None,
        })
        .expect("task node not found")
}

fn plan_reachable(plan: &crate::render_plan::RenderPlan, from: usize, to: usize) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::from([from as u32]);
    while let Some(n) = queue.pop_front() {
        for &d in &plan.dependents[n as usize] {
            if d as usize == to {
                return true;
            }
            if seen.insert(d) {
                queue.push_back(d);
            }
        }
    }
    false
}
