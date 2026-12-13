use super::*;
use crate::audio::io::AudioIO;
use crate::message::ProcessTask;
use crate::state::{StateSnapshot, TrackHandle};
#[cfg(test)]
use crate::track::Track;
use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use crate::connectable::connect_audio;
use crate::state::State;

fn make_track(name: &str, ins: usize, outs: usize) -> TrackHandle {
    Arc::new(Track::new(name.to_string(), ins, outs, 0, 0, 64, 48_000.0))
}

fn state_with(tracks: Vec<TrackHandle>) -> StateSnapshot {
    let mut state = State::default();
    for t in tracks {
        state.tracks.insert(t.lock().name.clone(), t);
    }
    state.snapshot()
}

/// Connect `a`'s output `a_port` to `b`'s input `b_port`.
fn connect(a: &TrackHandle, a_port: usize, b: &TrackHandle, b_port: usize) {
    let src = a.lock();
    let dst = b.lock();
    connect_audio(&*src, a_port, &*dst, b_port).expect("connect");
}

fn task_nodes(plan: &RenderPlan, name: &str) -> Vec<usize> {
    plan.nodes
        .iter()
        .enumerate()
        .filter_map(|(i, op)| match op {
            Op::Task { task, .. } => {
                let track = match task {
                    ProcessTask::Track(t)
                    | ProcessTask::FolderInput(t)
                    | ProcessTask::FolderOutput(t) => t,
                    #[cfg(feature = "plugins")]
                    ProcessTask::Plugin { track, .. } => track,
                };
                if track.lock().name == name {
                    Some(i)
                } else {
                    None
                }
            }
            _ => None,
        })
        .collect()
}

fn task_node(plan: &RenderPlan, name: &str, want: fn(&ProcessTask) -> bool) -> usize {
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

fn sum_nodes(plan: &RenderPlan) -> Vec<(usize, Vec<BufferId>, BufferId)> {
    plan.nodes
        .iter()
        .enumerate()
        .filter_map(|(i, op)| match op {
            Op::Sum { inputs, output, .. } => Some((i, inputs.clone(), *output)),
            _ => None,
        })
        .collect()
}

fn zero_count(plan: &RenderPlan) -> usize {
    plan.nodes
        .iter()
        .filter(|op| matches!(op, Op::Zero { .. }))
        .count()
}

fn is_track(t: &ProcessTask) -> bool {
    matches!(t, ProcessTask::Track(_))
}
fn is_folder_input(t: &ProcessTask) -> bool {
    matches!(t, ProcessTask::FolderInput(_))
}
fn is_folder_output(t: &ProcessTask) -> bool {
    matches!(t, ProcessTask::FolderOutput(_))
}

#[test]
fn offline_subset_keeps_audio_and_midi_sources_without_downstream_tracks() {
    let audio = make_track("audio", 1, 1);
    let midi = Arc::new(Track::new("midi".into(), 0, 0, 0, 1, 64, 48_000.0));
    let target = Arc::new(Track::new("target".into(), 1, 1, 1, 0, 64, 48_000.0));
    let downstream = make_track("downstream", 1, 1);
    let unrelated = make_track("unrelated", 1, 1);
    connect(&audio, 0, &target, 0);
    connect(&target, 0, &downstream, 0);
    crate::midi::io::MIDIIO::connect(&midi.lock().midi.outs[0], &target.lock().midi.ins[0]);
    let plan = RenderPlan::compile(
        &state_with(vec![audio, midi, target.clone(), downstream, unrelated]),
        &[],
        &[],
        64,
    );
    let selected = plan.nodes_for_track_output(&target);
    for name in ["audio", "midi", "target"] {
        assert!(selected.contains(&(task_node(&plan, name, is_track) as NodeId)));
    }
    for name in ["downstream", "unrelated"] {
        assert!(!selected.contains(&(task_node(&plan, name, is_track) as NodeId)));
    }
    // No selected node can read a producer omitted from the subset.
    for (from, dependents) in plan.dependents.iter().enumerate() {
        for to in dependents {
            if selected.contains(to) {
                assert!(selected.contains(&(from as NodeId)));
            }
        }
    }
}

#[test]
fn offline_subset_distinguishes_child_stems_from_folder_stems() {
    let folder = make_track("folder", 1, 1);
    folder.lock().is_folder = true;
    let child = make_track("child", 1, 1);
    let sibling = make_track("sibling", 1, 1);
    for track in [&child, &sibling] {
        track.lock().parent_track = Some("folder".into());
        folder.lock().child_tracks.push(track.clone());
    }
    let plan = RenderPlan::compile(
        &state_with(vec![folder.clone(), child.clone(), sibling]),
        &[],
        &[],
        64,
    );
    let child_nodes = plan.nodes_for_track_output(&child);
    assert!(child_nodes.contains(&(task_node(&plan, "folder", is_folder_input) as NodeId)));
    assert!(!child_nodes.contains(&(task_node(&plan, "folder", is_folder_output) as NodeId)));
    assert!(!child_nodes.contains(&(task_node(&plan, "sibling", is_track) as NodeId)));
    assert_eq!(plan.nodes_for_track_output(&folder).len(), plan.nodes.len());
}

#[test]
fn producer_chain_orders_zero_track_sum_track() {
    let a = make_track("a", 1, 1);
    let b = make_track("b", 1, 1);
    connect(&a, 0, &b, 0);
    let plan = RenderPlan::compile(&state_with(vec![a, b]), &[], &[], 64);
    plan.verify().expect("invariants");

    let sums = sum_nodes(&plan);
    assert_eq!(sums.len(), 1, "one connected input -> one Sum");
    assert_eq!(sums[0].1.len(), 1);

    let task_a = task_node(&plan, "a", is_track);
    let task_b = task_node(&plan, "b", is_track);
    let sum = sums[0].0;
    assert_eq!(zero_count(&plan), 1, "a's unconnected input -> Zero");
    let zero = plan
        .nodes
        .iter()
        .position(|op| matches!(op, Op::Zero { .. }))
        .expect("zero node");

    assert!(zero < task_a, "Zero before the task that reads it");
    assert!(task_a < sum, "producer before the Sum of its consumer");
    assert!(sum < task_b, "Sum before the consuming track");
    assert_eq!(plan.sources, vec![zero as NodeId]);
    assert_eq!(plan.indegree[task_b], 1);
    assert!(plan.forced.is_empty());
}

#[test]
fn default_passthrough_stays_inside_track_task() {
    let track = make_track("t", 1, 1);
    let plan = RenderPlan::compile(&state_with(vec![track]), &[], &[], 64);
    plan.verify().expect("invariants");

    let task = task_node(&plan, "t", is_track);
    let zeros = plan
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(idx, op)| match op {
            Op::Zero { .. } => Some(idx),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(zeros.len(), 1, "track input is not fed by its own output");
    assert!(zeros[0] < task, "input zero before the track task");
    assert!(plan.forced.is_empty());
}

#[test]
fn two_sources_insert_sum_with_two_inputs() {
    let a = make_track("a", 0, 1);
    let b = make_track("b", 0, 1);
    let c = make_track("c", 1, 1);
    connect(&a, 0, &c, 0);
    connect(&b, 0, &c, 0);
    let plan = RenderPlan::compile(&state_with(vec![a, b, c]), &[], &[], 64);
    plan.verify().expect("invariants");

    let sums = sum_nodes(&plan);
    assert_eq!(sums.len(), 1);
    assert_eq!(sums[0].1.len(), 2, "both sources summed");
    assert_eq!(plan.indegree[sums[0].0], 2);

    let task_a = task_node(&plan, "a", is_track);
    let task_b = task_node(&plan, "b", is_track);
    assert!(task_a < sums[0].0 && task_b < sums[0].0);
    // No Zero nodes: c's input is connected, a and b have no inputs.
    assert_eq!(zero_count(&plan), 0);
    assert_eq!(plan.sources.len(), 2, "two root tracks are sources");
}

#[test]
fn metronome_source_is_produced_by_track_task() {
    let metronome = make_track("metronome", 0, 1);
    let source = {
        let mut track = metronome.lock();
        let (source, changed) = track.ensure_metronome_source(64);
        assert!(changed);
        source.expect("metronome source")
    };
    let plan = RenderPlan::compile(&state_with(vec![metronome]), &[], &[], 64);
    plan.verify().expect("invariants");

    let source_key = Arc::as_ptr(&source) as usize;
    let source_buffer = *plan.port_map.get(&source_key).expect("source buffer");
    let task = task_node(&plan, "metronome", is_track);

    match &plan.nodes[task] {
        Op::Task { outs, .. } => assert!(outs.contains(&source_buffer)),
        _ => unreachable!(),
    }
}

#[test]
fn folder_track_emits_input_child_output_chain() {
    let folder = make_track("folder", 1, 1);
    let child = make_track("child", 1, 1);
    folder.lock().is_folder = true;
    child.lock().parent_track = Some("folder".to_string());
    folder.lock().child_tracks.push(child.clone());
    let plan = RenderPlan::compile(&state_with(vec![folder, child]), &[], &[], 64);
    plan.verify().expect("invariants");

    let fi = task_node(&plan, "folder", is_folder_input);
    let fo = task_node(&plan, "folder", is_folder_output);
    let child_task = task_node(&plan, "child", is_track);
    assert!(fi < child_task, "folder input before child");
    assert!(child_task < fo, "child before folder output");
    assert!(plan.dependents[fi].contains(&(child_task as NodeId)));
    assert!(plan.dependents[child_task].contains(&(fo as NodeId)));
    // Only the folder shows up at the top level; the child is not a root.
    assert_eq!(task_nodes(&plan, "child").len(), 1);
}

#[test]
fn midi_only_connection_inserts_ordering_edge() {
    // Two tracks with no audio at all, linked only by a MIDI connection.
    let a = Arc::new(Track::new("a".to_string(), 0, 0, 0, 1, 64, 48_000.0));
    let b = Arc::new(Track::new("b".to_string(), 0, 0, 1, 0, 64, 48_000.0));
    let a_out = a.lock().midi.outs[0].clone();
    let b_in = b.lock().midi.ins[0].clone();
    crate::midi::io::MIDIIO::connect(&a_out, &b_in);

    let plan = RenderPlan::compile(&state_with(vec![a, b]), &[], &[], 64);
    plan.verify().expect("invariants");

    let task_a = task_node(&plan, "a", is_track);
    let task_b = task_node(&plan, "b", is_track);
    assert_eq!(plan.midi_edges, vec![(task_a as NodeId, task_b as NodeId)]);
    assert!(task_a < task_b, "producer task ordered before consumer");
    assert!(plan.dependents[task_a].contains(&(task_b as NodeId)));
    assert!(plan.forced.is_empty());
}

#[test]
fn feedback_cycle_is_broken_and_marked_forced() {
    let a = make_track("a", 1, 1);
    let b = make_track("b", 1, 1);
    connect(&a, 0, &b, 0);
    connect(&b, 0, &a, 0);
    let plan = RenderPlan::compile(&state_with(vec![a, b]), &[], &[], 64);

    // Two tasks + two Sums, all in the cycle: nothing is a source.
    assert_eq!(plan.nodes.len(), 4);
    assert!(plan.sources.is_empty());
    assert_eq!(plan.forced.len(), 4, "whole cycle marked forced");
    // verify() tolerates forced nodes (edges among them may point any way).
    plan.verify().expect("invariants tolerate forced cycle");
}

#[test]
fn hw_bridges_become_source_and_sink_nodes() {
    let t = make_track("t", 1, 1);
    let hw_in = Arc::new(AudioIO::new(64));
    let hw_out = Arc::new(AudioIO::new(64));
    // Route: hw_in -> track input, track output -> hw_out.
    {
        let track = t.lock();
        AudioIO::connect(&hw_in, &track.audio.ins[0]);
        AudioIO::connect(&track.audio.outs[0], &hw_out);
    }
    let plan = RenderPlan::compile(
        &state_with(vec![t]),
        std::slice::from_ref(&hw_in),
        std::slice::from_ref(&hw_out),
        64,
    );
    plan.verify().expect("invariants");

    let hw_node = plan
        .nodes
        .iter()
        .position(|op| matches!(op, Op::HwInput { .. }))
        .expect("HwInput node");
    assert_eq!(plan.hw_in_map.len(), 1);
    assert_eq!(plan.hw_out_map.len(), 1);
    let (chan, buf) = plan.hw_in_map[0];
    assert_eq!(chan, 0);
    match &plan.nodes[hw_node] {
        Op::HwInput { output, .. } => assert_eq!(*output, buf),
        _ => unreachable!(),
    }
    // hw_in is a true source feeding the track input's Sum.
    assert!(plan.sources.contains(&(hw_node as NodeId)));
    let sums = sum_nodes(&plan);
    assert_eq!(sums.len(), 2, "track input sum + hw_out bridge sum");
    // hw_out bridge output buffer is mapped for draining.
    let (out_buf, out_chan) = plan.hw_out_map[0];
    assert_eq!(out_chan, 0);
    assert!(sums.iter().any(|(_, _, output)| *output == out_buf));
    assert!(plan.forced.is_empty());
}

fn state_with_iodelay(
    tracks: Vec<TrackHandle>,
    iodelay: Option<Arc<crate::iodelay_node::IoDelayRt>>,
) -> StateSnapshot {
    let mut snapshot = state_with(tracks);
    snapshot.iodelay = iodelay;
    snapshot
}

fn iodelay_node(plan: &RenderPlan) -> usize {
    plan.nodes
        .iter()
        .position(|op| matches!(op, Op::IoDelayGenerator { .. }))
        .expect("IoDelay node")
}

#[test]
fn iodelay_generator_and_measurement_have_independent_dependencies() {
    let t = make_track("t", 1, 1);
    let hw_in = Arc::new(AudioIO::new(64));
    let hw_out = Arc::new(AudioIO::new(64));
    let iodelay = Arc::new(crate::iodelay_node::IoDelayRt::new(1.0, 64, 48_000));
    // Topology A: iodelay -> hw_out, hw_in -> iodelay.
    AudioIO::connect(&iodelay.out_port, &hw_out);
    AudioIO::connect(&hw_in, &iodelay.in_port);
    let plan = RenderPlan::compile(
        &state_with_iodelay(vec![t], Some(iodelay)),
        std::slice::from_ref(&hw_in),
        std::slice::from_ref(&hw_out),
        64,
    );
    plan.verify().expect("invariants");

    let node = iodelay_node(&plan);
    let (measurement, measurement_input) = plan
        .nodes
        .iter()
        .enumerate()
        .find_map(|(index, op)| {
            if let Op::IoDelayMeasurement { input, .. } = op {
                Some((index, *input))
            } else {
                None
            }
        })
        .expect("measurement node");
    let hw_node = plan
        .nodes
        .iter()
        .position(|op| matches!(op, Op::HwInput { .. }))
        .expect("HwInput node");
    let sums = sum_nodes(&plan);
    // iodelay input sum + hw_out bridge sum (track input is unconnected).
    assert_eq!(sums.len(), 2);
    let in_sum = sums
        .iter()
        .find(|(_, _, output)| *output == measurement_input)
        .map(|(idx, _, _)| *idx)
        .expect("iodelay input sum fed by hw_in");
    let out_sum = sums
        .iter()
        .find(|(_, _, output)| *output == plan.hw_out_map[0].0)
        .map(|(idx, _, _)| *idx)
        .expect("hw_out sum");
    assert!(hw_node < in_sum, "hw_in before the iodelay input sum");
    assert!(in_sum < measurement, "input sum before measurement");
    assert!(node < out_sum, "IoDelay node before the hw_out sum");
    assert!(plan.reachable(hw_node as NodeId, measurement as NodeId));
    assert!(plan.reachable(node as NodeId, out_sum as NodeId));
    assert!(!plan.reachable(node as NodeId, measurement as NodeId));
    assert!(plan.forced.is_empty());
}

#[test]
fn iodelay_component_absent_or_unconnected_still_verifies() {
    let t = make_track("t", 1, 1);
    // Absent: no IoDelay node at all.
    let without = RenderPlan::compile(&state_with(vec![t.clone()]), &[], &[], 64);
    without.verify().expect("invariants");
    assert!(
        without
            .nodes
            .iter()
            .all(|op| !matches!(op, Op::IoDelayGenerator { .. }))
    );
    // Present but unconnected: Zero input, output drains nowhere.
    let iodelay = Arc::new(crate::iodelay_node::IoDelayRt::new(1.0, 64, 48_000));
    let with = RenderPlan::compile(&state_with_iodelay(vec![t], Some(iodelay)), &[], &[], 64);
    with.verify().expect("invariants");
    assert!(
        with.nodes.iter().any(|op| matches!(
            op,
            Op::IoDelayGenerator { .. } | Op::IoDelayMeasurement { .. }
        )),
        "unconnected component still participates"
    );
}

/// Build a plan by hand for `verify` negative tests.
fn hand_plan(
    buffers: usize,
    nodes: Vec<Op>,
    indegree: Vec<u32>,
    dependents: Vec<Vec<NodeId>>,
    sources: Vec<NodeId>,
) -> RenderPlan {
    RenderPlan {
        buffer_size: 64,
        buffers: (0..buffers)
            .map(|_| UnsafeCell::new(vec![0.0; 64]))
            .collect(),
        buffer_latencies: (0..buffers).map(|_| AtomicUsize::new(0)).collect(),
        nodes,
        indegree,
        dependents,
        sources,
        hw_in_map: vec![],
        hw_out_map: vec![],
        port_map: HashMap::new(),
        midi_edges: vec![],
        forced: vec![],
    }
}

#[test]
fn verify_rejects_backward_edge() {
    let plan = hand_plan(
        2,
        vec![
            Op::Sum {
                inputs: vec![1],
                delays: vec![UnsafeCell::new(DelayLine::new())],
                output: 0,
            },
            Op::HwInput {
                channel: 0,
                output: 1,
            },
        ],
        vec![1, 0],
        vec![vec![], vec![0]],
        vec![1],
    );
    // Node 1 (HwInput) sits after node 0 (Sum) but feeds it: fine topo-wise
    // (1 -> 0 is backward!) — this must be rejected.
    assert!(plan.verify().is_err());
}

#[test]
fn verify_rejects_racing_writers() {
    // Two Sum nodes write the same buffer with no path between them.
    let plan = hand_plan(
        3,
        vec![
            Op::HwInput {
                channel: 0,
                output: 1,
            },
            Op::HwInput {
                channel: 1,
                output: 2,
            },
            Op::Sum {
                inputs: vec![1],
                delays: vec![UnsafeCell::new(DelayLine::new())],
                output: 0,
            },
            Op::Sum {
                inputs: vec![2],
                delays: vec![UnsafeCell::new(DelayLine::new())],
                output: 0,
            },
        ],
        vec![2, 0, 0, 0],
        vec![vec![], vec![2], vec![], vec![]],
        vec![0, 1],
    );
    let err = plan.verify().expect_err("racing writers must fail");
    assert!(err.contains("unordered nodes"));
}

#[test]
fn buffers_are_sized_and_silent() {
    let t = make_track("t", 2, 1);
    let plan = RenderPlan::compile(&state_with(vec![t]), &[], &[], 256);
    assert_eq!(plan.buffer_size, 256);
    // 2 ins + 1 out = 3 port buffers.
    assert_eq!(plan.buffer_count(), 3);
    for i in 0..plan.buffer_count() as BufferId {
        // Safety: test thread, no node is executing.
        let buf = unsafe { plan.buffer(i) };
        assert_eq!(buf.len(), 256);
        assert!(buf.iter().all(|&s| s == 0.0));
    }
    // Two unconnected inputs -> two Zero nodes.
    assert_eq!(zero_count(&plan), 2);
    assert_eq!(plan.port_map.len(), 3);
}

mod hygiene;
