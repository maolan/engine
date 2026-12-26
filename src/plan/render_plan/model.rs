use super::*;
use crate::audio::io::AudioIO;
use crate::message::ProcessTask;
use crate::state::{StateSnapshot, TrackHandle};
use std::cell::UnsafeCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub type SharedPlan = Arc<basedrop::Owned<RenderPlan>>;
/// The atomically published plan slot. The dispatcher pulls with
/// `load_full()` at cycle start; the builder stores newly compiled plans.
pub type PlanSlot = arc_swap::ArcSwap<basedrop::Owned<RenderPlan>>;

/// Index into [`RenderPlan::buffers`].
pub type BufferId = u32;
/// Index into [`RenderPlan::nodes`].
pub type NodeId = u32;

/// What a plan node does when executed.
#[derive(Debug)]
pub enum Op {
    /// Fill `output` with silence for an unconnected consumer port.
    Zero { output: BufferId },
    /// Sum all `inputs` into `output` for a connected consumer port.
    Sum {
        inputs: Vec<BufferId>,
        delays: Vec<UnsafeCell<DelayLine>>,
        output: BufferId,
    },
    /// Engine task: track / folder section / plugin processing. Keeps the
    /// transitional `TrackHandle` until Phase 5's `TrackRt` split lands;
    /// `ins`/`outs` are the arena buffers this task reads (post-`Sum`) and
    /// produces.
    Task {
        task: ProcessTask,
        ins: Vec<BufferId>,
        outs: Vec<BufferId>,
    },
    /// Hardware input bridge: the driver thread writes `output` directly each
    /// block (JACK `copy_audio_inputs`, `fill_ports_from_interleaved_buffer`).
    /// A pure source — no plan node produces it.
    HwInput { channel: usize, output: BufferId },
    /// In-engine MTDM measurement component (`iodelay_node.rs`): writes the
    /// multitone test signal into `output` and demodulates `input` against
    /// the same absolute stream index. Tone out and measure in are separate
    /// ports with no internal feed-through — the measured latency is defined
    /// purely by where the session wires those ports.
    IoDelayGenerator {
        node: Arc<crate::iodelay_node::IoDelayRt>,
        output: BufferId,
    },
    IoDelayMeasurement {
        node: Arc<crate::iodelay_node::IoDelayMeasurementRt>,
        input: BufferId,
    },
}

/// A compiled, immutable render plan. Owns the whole buffer arena.
#[derive(Debug)]
pub struct RenderPlan {
    /// Samples per port buffer (the driver block size at compile time).
    pub buffer_size: usize,
    /// The arena: one buffer per `AudioIO` port, owned by the plan. Replaces
    /// shared mutable buffer wrappers on the real-time path.
    ///
    /// Interior mutability is required because workers execute disjoint nodes
    /// of the same plan concurrently. Soundness rests on the
    /// single-producer-chain invariant enforced by [`RenderPlan::verify`]:
    /// two nodes that may run concurrently never touch the same buffer, and
    /// every buffer access goes through the node currently executing on this
    /// thread. This is the one audited `unsafe` cell of the design.
    pub buffers: Vec<UnsafeCell<Vec<f32>>>,
    pub buffer_latencies: Vec<AtomicUsize>,
    /// Nodes in topological order (producers before consumers).
    pub nodes: Vec<Op>,
    /// `indegree[i]` = number of nodes that must finish before `nodes[i]`.
    pub indegree: Vec<u32>,
    /// `dependents[i]` = nodes that may run once `nodes[i]` has finished.
    pub dependents: Vec<Vec<NodeId>>,
    /// Nodes with `indegree == 0` — the cycle seeds.
    pub sources: Vec<NodeId>,
    /// `(hw channel, buffer)` — the driver fills these before dispatch.
    pub hw_in_map: Vec<(usize, BufferId)>,
    /// `(buffer, hw channel)` — the driver drains these after the cycle.
    pub hw_out_map: Vec<(BufferId, usize)>,
    /// `Arc` pointer identity of each `AudioIO` port → its arena buffer.
    /// Transition aid so control code can resolve ports without re-walking.
    pub port_map: HashMap<usize, BufferId>,
    /// `(writer task, reader task)` pairs derived from MIDI connections
    /// (Phase 3, see `LOCKLESS.md`). Event payloads stay in the `MIDIIO`
    /// port buffers; these edges only guarantee that a port's producer task
    /// completes before any task that merges it. Checked by `verify()`.
    pub midi_edges: Vec<(NodeId, NodeId)>,
    /// Nodes whose dependencies may never be satisfied (feedback loops).
    /// The executor force-completes them after the task timeout, mirroring
    /// today's `!progressed` fallback in the dynamic scheduler.
    pub forced: Vec<NodeId>,
}

// Safety: the only interior mutability is the buffer arena. Access to it goes
// through `buffer`/`buffer_ptr`, whose safety contract is the
// single-producer-chain invariant checked by `verify()`: concurrently running
// nodes never touch the same buffer, and each buffer access is performed by
// the thread executing the node that owns it this cycle. Everything else in
// the plan is plain immutable data (plus `Arc` handles that are already
// `Send + Sync`).
unsafe impl Sync for RenderPlan {}

#[derive(Clone, Debug)]
pub struct DelayLine {
    pub(super) buffer: Vec<f32>,
    pub(super) pos: usize,
    pub(super) delay: usize,
}

impl DelayLine {
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            pos: 0,
            delay: 0,
        }
    }

    pub fn process(&mut self, input: &[f32], delay: usize, output: &mut [f32], add: bool) {
        if self.delay != delay || self.buffer.len() != delay {
            self.process_with_transition(input, delay, output, add);
            return;
        }
        self.process_direct(input, delay, output, add);
    }

    fn process_with_transition(
        &mut self,
        input: &[f32],
        delay: usize,
        output: &mut [f32],
        add: bool,
    ) {
        let mut old_line = self.clone();
        let mut old_output = vec![0.0; output.len()];
        old_line.process_direct(input, self.delay, &mut old_output, false);

        self.reset(delay);
        let mut new_output = vec![0.0; output.len()];
        self.process_direct(input, delay, &mut new_output, false);

        let frames = output.len().min(input.len());
        let fade_frames = frames.clamp(1, 128);
        for frame in 0..frames {
            let t = ((frame + 1) as f32 / fade_frames as f32).clamp(0.0, 1.0);
            let sample = old_output[frame] * (1.0 - t) + new_output[frame] * t;
            if add {
                output[frame] += sample;
            } else {
                output[frame] = sample;
            }
        }
        if !add && frames < output.len() {
            output[frames..].fill(0.0);
        }
    }

    pub(super) fn reset(&mut self, delay: usize) {
        self.delay = delay;
        self.pos = 0;
        self.buffer.resize(delay, 0.0);
        self.buffer.fill(0.0);
    }

    /// Zero the line in place, keeping its length. Transport-boundary
    /// hygiene: stale delayed samples must not leak into a new run.
    pub(crate) fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.pos = 0;
    }

    fn process_direct(&mut self, input: &[f32], delay: usize, output: &mut [f32], add: bool) {
        if delay == 0 {
            if add {
                crate::simd::add_sanitized_inplace(output, input);
            } else {
                crate::simd::copy_sanitized_inplace(output, input);
                if input.len() < output.len() {
                    output[input.len()..].fill(0.0);
                }
            }
            self.delay = 0;
            self.buffer.clear();
            self.pos = 0;
            return;
        }

        let frames = output.len().min(input.len());
        // The ring wrap means the block covers at most two contiguous spans
        // of the ring. Read each span out (sanitizing, as the scalar loop
        // did) before overwriting it with the raw input.
        let len = self.buffer.len();
        let mut pos = self.pos;
        let mut done = 0;
        while done < frames {
            let span = (len - pos).min(frames - done);
            if add {
                crate::simd::add_sanitized_inplace(
                    &mut output[done..done + span],
                    &self.buffer[pos..pos + span],
                );
            } else {
                crate::simd::copy_sanitized_inplace(
                    &mut output[done..done + span],
                    &self.buffer[pos..pos + span],
                );
            }
            self.buffer[pos..pos + span].copy_from_slice(&input[done..done + span]);
            pos += span;
            if pos == len {
                pos = 0;
            }
            done += span;
        }
        self.pos = pos;
        if !add && frames < output.len() {
            output[frames..].fill(0.0);
        }
    }
}

impl Default for DelayLine {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderPlan {
    /// Clear every arena buffer and every routing delay line. The caller must
    /// invoke this only between cycles, when no plan node is running (the
    /// engine does it from `start_plan_cycle` with no cycle in flight, before
    /// dispatch).
    pub fn clear_processing_buffers(&self) {
        for buffer in &self.buffers {
            // Safety: the caller invokes this only between cycles, before the
            // plan is dispatched, so no node can access the arena buffers.
            unsafe { (&mut *buffer.get()).fill(0.0) };
        }
        for node in &self.nodes {
            if let Op::Sum { delays, .. } = node {
                for delay in delays {
                    // Safety: same between-cycles invariant as the arena.
                    unsafe { &mut *delay.get() }.clear();
                }
            }
        }
    }

    /// Mutable access to an arena buffer, as a raw pointer.
    ///
    /// Returns a pointer rather than a `&mut` because the aliasing discipline
    /// is dynamic (enforced by the plan's dependency graph, not the borrow
    /// checker) — this is the same shape as `UnsafeCell::get`.
    ///
    /// # Safety
    /// The caller must be executing (or have already completed) the unique
    /// node chain that writes buffer `id` in this cycle, per the plan's
    /// single-producer-chain invariant: no other concurrently running node
    /// may read or write the same buffer. The returned pointer is valid for
    /// the lifetime of the plan.
    pub unsafe fn buffer_ptr(&self, id: BufferId) -> *mut Vec<f32> {
        self.buffers[id as usize].get()
    }

    /// Read access to an arena buffer.
    ///
    /// # Safety
    /// Same discipline as [`RenderPlan::buffer_ptr`]: the buffer's producer
    /// chain must have completed, and no concurrent writer may exist.
    pub unsafe fn buffer(&self, id: BufferId) -> &[f32] {
        unsafe { &*self.buffers[id as usize].get() }
    }

    pub fn buffer_latency(&self, id: BufferId) -> usize {
        self.buffer_latencies[id as usize].load(Ordering::Acquire)
    }

    pub fn set_buffer_latency(&self, id: BufferId, latency: usize) {
        self.buffer_latencies[id as usize].store(latency, Ordering::Release);
    }

    /// Number of arena buffers.
    pub fn buffer_count(&self) -> usize {
        self.buffers.len()
    }
    /// Compile the current topology (tracks, folders, plugins, port wiring,
    /// HW bridges) into an immutable plan. Runs on the control thread; may
    /// allocate freely.
    ///
    /// Track visit order is sorted by name so plans are deterministic — the
    /// legacy scheduler iterated `State.tracks` in HashMap order.
    pub fn compile(
        state: &StateSnapshot,
        hw_inputs: &[Arc<AudioIO>],
        hw_outputs: &[Arc<AudioIO>],
        buffer_size: usize,
    ) -> Self {
        let mut b = Builder::new(buffer_size);
        b.add_hw(hw_inputs, hw_outputs);
        if let Some(iodelay) = &state.iodelay {
            b.add_iodelay(iodelay);
        }

        let mut ordered: Vec<(String, TrackHandle)> = state
            .tracks
            .iter()
            .map(|(name, track)| (name.clone(), track.clone()))
            .collect();
        ordered.sort_by(|a, b| a.0.cmp(&b.0));

        for (_name, track) in &ordered {
            if track.lock().parent_track.is_some() {
                continue;
            }
            b.append_track(track.clone(), None);
        }

        b.finish()
    }

    /// Select a track's output task and all of its prerequisites for an
    /// offline bounce. Follow plan edges, rather than track names or audio
    /// wiring alone, so folder, plugin, sidechain and MIDI dependencies stay
    /// intact. Preserve the plan's execution order, including feedback nodes.
    pub(crate) fn nodes_for_track_output(&self, target: &TrackHandle) -> Vec<NodeId> {
        let mut prerequisites = vec![Vec::new(); self.nodes.len()];
        for (from, dependents) in self.dependents.iter().enumerate() {
            for &to in dependents {
                prerequisites[to as usize].push(from as NodeId);
            }
        }
        let mut pending: Vec<_> = self
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(id, op)| match op {
                Op::Task {
                    task: ProcessTask::Track(track) | ProcessTask::FolderOutput(track),
                    ..
                } if Arc::ptr_eq(track, target) => Some(id as NodeId),
                _ => None,
            })
            .collect();
        let mut required = vec![false; self.nodes.len()];
        while let Some(node) = pending.pop() {
            if std::mem::replace(&mut required[node as usize], true) {
                continue;
            }
            pending.extend(&prerequisites[node as usize]);
        }
        required
            .into_iter()
            .enumerate()
            .filter_map(|(id, required)| required.then_some(id as NodeId))
            .collect()
    }

    /// Verify the plan invariants (see the module docs). Called by `compile`
    /// (violations are logged) and by tests. Returns the first violation.
    pub fn verify(&self) -> Result<(), String> {
        let forced: HashSet<NodeId> = self.forced.iter().copied().collect();

        // Non-forced edges must point forward (topological order).
        for (from, dependents) in self.dependents.iter().enumerate() {
            for &to in dependents {
                if from as NodeId >= to
                    && !(forced.contains(&(from as NodeId)) && forced.contains(&to))
                {
                    return Err(format!("edge {from} -> {to} violates topological order"));
                }
            }
        }

        // MIDI edges (producer task -> merging task) obey the same order.
        for &(from, to) in &self.midi_edges {
            if from >= to && !(forced.contains(&from) && forced.contains(&to)) {
                return Err(format!(
                    "midi edge {from} -> {to} violates topological order"
                ));
            }
        }

        // Collect writers per buffer. `Track` and `FolderInput` tasks also
        // write their input buffers in place (clip audio is mixed into the
        // summed input today), so they count as chained writers of `ins`.
        let mut writers: HashMap<BufferId, Vec<NodeId>> = HashMap::new();
        for (idx, op) in self.nodes.iter().enumerate() {
            let idx = idx as NodeId;
            match op {
                Op::Zero { output }
                | Op::Sum { output, .. }
                | Op::HwInput { output, .. }
                | Op::IoDelayGenerator { output, .. } => {
                    writers.entry(*output).or_default().push(idx);
                }
                Op::IoDelayMeasurement { .. } => {}
                Op::Task { task, ins, outs } => {
                    let writes_ins =
                        matches!(task, ProcessTask::Track(_) | ProcessTask::FolderInput(_));
                    for b in outs {
                        writers.entry(*b).or_default().push(idx);
                    }
                    if writes_ins {
                        for b in ins {
                            writers.entry(*b).or_default().push(idx);
                        }
                    }
                }
            }
        }

        for buffer in 0..self.buffers.len() as BufferId {
            let ws = writers.get(&buffer).cloned().unwrap_or_default();
            if ws.is_empty() {
                return Err(format!("buffer {buffer} has no writer"));
            }
            // Multiple writers must be chain-ordered: each consecutive pair
            // (in node order) must have a dependency path between them.
            let mut sorted = ws;
            sorted.sort_unstable();
            for pair in sorted.windows(2) {
                if !self.reachable(pair[0], pair[1]) {
                    return Err(format!(
                        "buffer {buffer} written by unordered nodes {} ({:?}) and {} ({:?})",
                        pair[0],
                        self.nodes[pair[0] as usize],
                        pair[1],
                        self.nodes[pair[1] as usize]
                    ));
                }
            }
        }
        Ok(())
    }

    /// Is there a dependency path from `from` to `to`?
    pub(super) fn reachable(&self, from: NodeId, to: NodeId) -> bool {
        if from == to {
            return true;
        }
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([from]);
        seen.insert(from);
        while let Some(n) = queue.pop_front() {
            for &d in &self.dependents[n as usize] {
                if d == to {
                    return true;
                }
                if seen.insert(d) {
                    queue.push_back(d);
                }
            }
        }
        false
    }
}
