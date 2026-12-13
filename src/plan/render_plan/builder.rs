use super::*;
use crate::audio::io::AudioIO;
use crate::connectable::{ConnectableConnection, ConnectableRef};
#[cfg(feature = "plugins")]
use crate::message::PluginKind;
use crate::message::ProcessTask;
use crate::state::TrackHandle;
use crate::track::TrackData;
use std::cell::UnsafeCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

/// Mutable compile-time state. Not part of the plan.
pub(super) struct Builder {
    pub(super) buffer_size: usize,
    pub(super) buffers: Vec<UnsafeCell<Vec<f32>>>,
    pub(super) port_map: HashMap<usize, BufferId>,
    pub(super) nodes: Vec<Op>,
    pub(super) edges: HashSet<(NodeId, NodeId)>,
    /// Buffers that need a `Sum`/`Zero` node (consumer ports).
    pub(super) consumer_ports: Vec<Arc<AudioIO>>,
    /// Task nodes that read each consumer buffer.
    pub(super) port_readers: HashMap<BufferId, Vec<NodeId>>,
    /// Task nodes that also write each consumer buffer in place.
    pub(super) port_inplace_writers: HashMap<BufferId, Vec<NodeId>>,
    /// Producer node per buffer, filled as producer nodes are created.
    pub(super) producer: HashMap<BufferId, NodeId>,
    pub(super) hw_in_map: Vec<(usize, BufferId)>,
    pub(super) hw_out_map: Vec<(BufferId, usize)>,
    /// `Arc` pointer identity of a MIDI port → the task that writes its
    /// event buffer this cycle.
    pub(super) midi_writers: HashMap<usize, NodeId>,
    /// `Arc` pointer identity of a MIDI port → the task that reads/merges it.
    pub(super) midi_readers: HashMap<usize, NodeId>,
    /// Every registered MIDI port; walked in `finish` to derive MIDI edges.
    pub(super) midi_ports: Vec<Arc<crate::midi::io::MIDIIO>>,
    pub(super) midi_edges: Vec<(NodeId, NodeId)>,
}

impl Builder {
    pub(super) fn new(buffer_size: usize) -> Self {
        Self {
            buffer_size,
            buffers: Vec::new(),
            port_map: HashMap::new(),
            nodes: Vec::new(),
            edges: HashSet::new(),
            consumer_ports: Vec::new(),
            port_readers: HashMap::new(),
            port_inplace_writers: HashMap::new(),
            producer: HashMap::new(),
            hw_in_map: Vec::new(),
            hw_out_map: Vec::new(),
            midi_writers: HashMap::new(),
            midi_readers: HashMap::new(),
            midi_ports: Vec::new(),
            midi_edges: Vec::new(),
        }
    }

    /// Register a track's own MIDI ports: inputs are written and read by the
    /// track's first task (folder input / track body), outputs by its last
    /// task (folder output / track body).
    pub(super) fn register_midi_track_ports(&mut self, t: &TrackData, first: NodeId, last: NodeId) {
        for p in &t.midi.ins {
            let key = Arc::as_ptr(p) as usize;
            self.midi_writers.insert(key, first);
            self.midi_readers.insert(key, first);
            self.midi_ports.push(p.clone());
        }
        for p in &t.midi.outs {
            let key = Arc::as_ptr(p) as usize;
            self.midi_writers.insert(key, last);
            self.midi_readers.insert(key, last);
            self.midi_ports.push(p.clone());
        }
    }

    /// Register a plugin's MIDI ports at the task that processes it (its own
    /// node for folder plugins, the track task for inline plugins).
    #[cfg(feature = "plugins")]
    pub(super) fn register_plugin_midi_ports(
        &mut self,
        t: &TrackData,
        kind: PluginKind,
        index: usize,
        node: NodeId,
    ) {
        let (midi_ins, midi_outs): (
            Vec<Arc<crate::midi::io::MIDIIO>>,
            Vec<Arc<crate::midi::io::MIDIIO>>,
        ) = match kind {
            PluginKind::Clap => {
                let proc = t.clap_plugins[index].processor.clone();
                (
                    proc.midi_input_ports().to_vec(),
                    proc.midi_output_ports().to_vec(),
                )
            }
            PluginKind::Vst3 => {
                let proc = t.vst3_plugins[index].processor.clone();
                (
                    proc.midi_input_ports().to_vec(),
                    proc.midi_output_ports().to_vec(),
                )
            }
            #[cfg(target_os = "macos")]
            PluginKind::Au => {
                let proc = t.au_plugins[index].processor.clone();
                (
                    proc.midi_input_ports().to_vec(),
                    proc.midi_output_ports().to_vec(),
                )
            }
            #[cfg(unix)]
            PluginKind::Lv2 => {
                let proc = t.lv2_plugins[index].processor.clone();
                (
                    proc.midi_input_ports().to_vec(),
                    proc.midi_output_ports().to_vec(),
                )
            }
        };
        for p in midi_ins {
            let key = Arc::as_ptr(&p) as usize;
            self.midi_writers.insert(key, node);
            self.midi_readers.insert(key, node);
            self.midi_ports.push(p);
        }
        for p in midi_outs {
            let key = Arc::as_ptr(&p) as usize;
            self.midi_writers.insert(key, node);
            self.midi_ports.push(p);
        }
    }

    /// Arena buffer for a port, registering it (at silence) on first sight.
    pub(super) fn buffer_for(&mut self, port: &Arc<AudioIO>) -> BufferId {
        let key = Arc::as_ptr(port) as usize;
        if let Some(&id) = self.port_map.get(&key) {
            return id;
        }
        let id = self.buffers.len() as BufferId;
        self.buffers
            .push(UnsafeCell::new(vec![0.0; self.buffer_size]));
        self.port_map.insert(key, id);
        id
    }

    pub(super) fn push_node(&mut self, op: Op) -> NodeId {
        self.nodes.push(op);
        (self.nodes.len() - 1) as NodeId
    }

    /// Register the shared tone source and each independent MTDM return input.
    pub(super) fn add_iodelay(&mut self, node: &Arc<crate::iodelay_node::IoDelayRt>) {
        let output = self.buffer_for(&node.out_port);
        let generator = self.push_node(Op::IoDelayGenerator {
            node: node.clone(),
            output,
        });
        self.producer.insert(output, generator);

        for measurement in node.measurements() {
            let input = self.buffer_for(&measurement.in_port);
            self.consumer_ports.push(measurement.in_port.clone());
            let reader = self.push_node(Op::IoDelayMeasurement {
                node: measurement,
                input,
            });
            self.port_readers.entry(input).or_default().push(reader);
        }
    }

    pub(super) fn add_hw(&mut self, hw_inputs: &[Arc<AudioIO>], hw_outputs: &[Arc<AudioIO>]) {
        for (channel, port) in hw_inputs.iter().enumerate() {
            let output = self.buffer_for(port);
            let node = self.push_node(Op::HwInput { channel, output });
            self.producer.insert(output, node);
            self.hw_in_map.push((channel, output));
        }
        for (channel, port) in hw_outputs.iter().enumerate() {
            let buffer = self.buffer_for(port);
            self.consumer_ports.push(port.clone());
            self.hw_out_map.push((buffer, channel));
        }
    }

    /// Mirror of the legacy `append_track_tasks`: emits the task nodes for a
    /// track (folder sections, plugins, children) and returns the first and
    /// last node of the track's subgraph, for chaining by the caller.
    pub(super) fn append_track(
        &mut self,
        track: TrackHandle,
        predecessor: Option<NodeId>,
    ) -> (NodeId, NodeId) {
        let t = track.lock();
        let ins: Vec<BufferId> = t.audio.ins.iter().map(|p| self.buffer_for(p)).collect();
        let outs: Vec<BufferId> = t.audio.outs.iter().map(|p| self.buffer_for(p)).collect();
        let metronome_source = t.metronome_source();
        let metronome_out = metronome_source.as_ref().map(|p| self.buffer_for(p));
        for p in &t.audio.ins {
            self.consumer_ports.push(p.clone());
        }

        if t.is_folder {
            let mut folder_input_outs = Vec::new();
            if let Some(out) = metronome_out {
                folder_input_outs.push(out);
            }
            let folder_input = self.push_node(Op::Task {
                task: ProcessTask::FolderInput(track.clone()),
                ins: ins.clone(),
                outs: folder_input_outs,
            });
            if let Some(pred) = predecessor {
                self.edges.insert((pred, folder_input));
            }
            self.register_task_ports(folder_input, &ins, true);
            if let Some(out) = metronome_out {
                self.producer.insert(out, folder_input);
            }

            let mut source_keys: HashMap<ConnectableRef, NodeId> = HashMap::new();
            let mut target_keys: HashMap<ConnectableRef, NodeId> = HashMap::new();
            source_keys.insert(ConnectableRef::TrackInput, folder_input);
            target_keys.insert(ConnectableRef::TrackInput, folder_input);

            #[cfg(feature = "plugins")]
            let mut plugin_nodes: Vec<NodeId> = Vec::new();
            #[cfg(feature = "plugins")]
            for idx in 0..t.clap_plugins.len() {
                let node = self.push_plugin(&track, &t, PluginKind::Clap, idx, folder_input);
                let id = t.clap_plugins[idx].id;
                source_keys.insert(ConnectableRef::ClapPlugin(id), node);
                target_keys.insert(ConnectableRef::ClapPlugin(id), node);
                plugin_nodes.push(node);
            }
            #[cfg(feature = "plugins")]
            for idx in 0..t.vst3_plugins.len() {
                let node = self.push_plugin(&track, &t, PluginKind::Vst3, idx, folder_input);
                let id = t.vst3_plugins[idx].id;
                source_keys.insert(ConnectableRef::Vst3Plugin(id), node);
                target_keys.insert(ConnectableRef::Vst3Plugin(id), node);
                plugin_nodes.push(node);
            }
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            for idx in 0..t.au_plugins.len() {
                let node = self.push_plugin(&track, &t, PluginKind::Au, idx, folder_input);
                let id = t.au_plugins[idx].id;
                source_keys.insert(ConnectableRef::AuPlugin(id), node);
                target_keys.insert(ConnectableRef::AuPlugin(id), node);
                plugin_nodes.push(node);
            }
            #[cfg(all(unix, feature = "plugins"))]
            for idx in 0..t.lv2_plugins.len() {
                let node = self.push_plugin(&track, &t, PluginKind::Lv2, idx, folder_input);
                let id = t.lv2_plugins[idx].id;
                source_keys.insert(ConnectableRef::Lv2Plugin(id), node);
                target_keys.insert(ConnectableRef::Lv2Plugin(id), node);
                plugin_nodes.push(node);
            }

            let mut child_lasts: Vec<NodeId> = Vec::new();
            for child_track in &t.child_tracks {
                let (child_first, child_last) =
                    self.append_track(child_track.clone(), Some(folder_input));
                let child_name = child_track.lock().name.clone();
                source_keys.insert(ConnectableRef::ChildTrack(child_name.clone()), child_last);
                target_keys.insert(ConnectableRef::ChildTrack(child_name), child_first);
                child_lasts.push(child_last);
            }

            let folder_output = self.push_node(Op::Task {
                task: ProcessTask::FolderOutput(track.clone()),
                ins: Vec::new(),
                outs: outs.clone(),
            });
            self.edges.insert((folder_input, folder_output));
            #[cfg(feature = "plugins")]
            for &p in &plugin_nodes {
                self.edges.insert((p, folder_output));
            }
            for &c in &child_lasts {
                self.edges.insert((c, folder_output));
            }
            for &out in &outs {
                self.producer.insert(out, folder_output);
            }
            self.register_midi_track_ports(&t, folder_input, folder_output);

            // Cross-connectable edges within this folder's routing graph,
            // exactly as the legacy builder derived them.
            for conn in t.connectable_connections() {
                let ConnectableConnection { from, to, .. } = conn;
                let (Some(&source), Some(&target)) = (source_keys.get(&from), target_keys.get(&to))
                else {
                    continue;
                };
                if source != target {
                    self.edges.insert((source, target));
                }
            }

            (folder_input, folder_output)
        } else {
            let mut task_outs = outs.clone();
            if let Some(out) = metronome_out {
                task_outs.push(out);
            }
            let task = self.push_node(Op::Task {
                task: ProcessTask::Track(track.clone()),
                ins: ins.clone(),
                outs: task_outs,
            });
            if let Some(pred) = predecessor {
                self.edges.insert((pred, task));
            }
            self.register_task_ports(task, &ins, true);
            for &out in &outs {
                self.producer.insert(out, task);
            }
            if let Some(out) = metronome_out {
                self.producer.insert(out, task);
            }
            self.register_midi_track_ports(&t, task, task);
            // Inline plugins are processed inside the track task body.
            #[cfg(feature = "plugins")]
            for idx in 0..t.clap_plugins.len() {
                self.register_plugin_midi_ports(&t, PluginKind::Clap, idx, task);
            }
            #[cfg(feature = "plugins")]
            for idx in 0..t.vst3_plugins.len() {
                self.register_plugin_midi_ports(&t, PluginKind::Vst3, idx, task);
            }
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            for idx in 0..t.au_plugins.len() {
                self.register_plugin_midi_ports(&t, PluginKind::Au, idx, task);
            }
            #[cfg(all(unix, feature = "plugins"))]
            for idx in 0..t.lv2_plugins.len() {
                self.register_plugin_midi_ports(&t, PluginKind::Lv2, idx, task);
            }
            (task, task)
        }
    }

    #[cfg(feature = "plugins")]
    pub(super) fn push_plugin(
        &mut self,
        track: &TrackHandle,
        t: &TrackData,
        kind: PluginKind,
        index: usize,
        folder_input: NodeId,
    ) -> NodeId {
        let (input_ports, output_ports): (Vec<Arc<AudioIO>>, Vec<Arc<AudioIO>>) = match kind {
            PluginKind::Clap => {
                let proc = t.clap_plugins[index].processor.clone();
                (proc.audio_inputs().to_vec(), proc.audio_outputs().to_vec())
            }
            PluginKind::Vst3 => {
                let proc = t.vst3_plugins[index].processor.clone();
                (proc.audio_inputs().to_vec(), proc.audio_outputs().to_vec())
            }
            #[cfg(target_os = "macos")]
            PluginKind::Au => {
                let proc = t.au_plugins[index].processor.clone();
                (proc.audio_inputs().to_vec(), proc.audio_outputs().to_vec())
            }
            #[cfg(unix)]
            PluginKind::Lv2 => {
                let proc = t.lv2_plugins[index].processor.clone();
                (proc.audio_inputs().to_vec(), proc.audio_outputs().to_vec())
            }
        };
        for p in &input_ports {
            self.consumer_ports.push(p.clone());
        }
        let pins: Vec<BufferId> = input_ports.iter().map(|p| self.buffer_for(p)).collect();
        let pouts: Vec<BufferId> = output_ports.iter().map(|p| self.buffer_for(p)).collect();
        let node = self.push_node(Op::Task {
            task: ProcessTask::Plugin {
                track: track.clone(),
                kind,
                index,
            },
            ins: pins.clone(),
            outs: pouts.clone(),
        });
        self.edges.insert((folder_input, node));
        self.register_task_ports(node, &pins, false);
        for &out in &pouts {
            self.producer.insert(out, node);
        }
        self.register_plugin_midi_ports(t, kind, index, node);
        node
    }

    /// Record which task reads (and optionally writes in place) each port.
    pub(super) fn register_task_ports(&mut self, node: NodeId, ins: &[BufferId], in_place: bool) {
        for &b in ins {
            self.port_readers.entry(b).or_default().push(node);
            if in_place {
                self.port_inplace_writers.entry(b).or_default().push(node);
                self.producer.insert(b, node);
            }
        }
    }

    /// Create the `Sum`/`Zero` nodes for every consumer port, wire the edges,
    /// topologically sort, and freeze into a `RenderPlan`.
    pub(super) fn finish(mut self) -> RenderPlan {
        // The same consumer port can be registered more than once (e.g. a
        // plugin input port referenced by multiple routing records). Each port
        // owns exactly one arena buffer, so only one Sum/Zero node may write
        // it; deduplicate by `Arc` pointer identity before emitting nodes.
        let mut seen = HashSet::new();
        self.consumer_ports
            .retain(|p| seen.insert(Arc::as_ptr(p) as usize));

        for port in self.consumer_ports.clone() {
            let output = self.buffer_for(&port);
            let readers = self.port_readers.get(&output).cloned().unwrap_or_default();
            let sources: Vec<BufferId> = {
                let conns = port.connections();
                conns
                    .iter()
                    .filter_map(|p| {
                        let src = self.buffer_for(p);
                        match self.producer.get(&src) {
                            Some(producer) if readers.contains(producer) => None,
                            _ => Some(src),
                        }
                    })
                    .collect()
            };
            let node = if sources.is_empty() {
                self.push_node(Op::Zero { output })
            } else {
                let node = self.push_node(Op::Sum {
                    inputs: sources.clone(),
                    delays: sources
                        .iter()
                        .map(|_| UnsafeCell::new(DelayLine::new()))
                        .collect(),
                    output,
                });
                for src in sources {
                    match self.producer.get(&src) {
                        Some(&prod) => {
                            self.edges.insert((prod, node));
                        }
                        None => {
                            tracing::warn!(
                                "render plan: connection source for buffer {src} has no producer; \
                                 treating as silent"
                            );
                        }
                    }
                }
                node
            };
            // Every task reading this port runs after its Sum/Zero node.
            for reader in readers {
                self.edges.insert((node, reader));
            }
        }

        // MIDI edges: for every registered port, order each source's writer
        // task before the task that merges this port (Phase 3). Unregistered
        // sources (e.g. ports outside any track) are skipped — their writers
        // are serialized by the cycle boundary.
        for port in self.midi_ports.clone() {
            let key = Arc::as_ptr(&port) as usize;
            let Some(&reader) = self.midi_readers.get(&key) else {
                continue;
            };
            for source in port.sources() {
                let src_key = Arc::as_ptr(&source) as usize;
                let Some(&writer) = self.midi_writers.get(&src_key) else {
                    continue;
                };
                if writer != reader && self.edges.insert((writer, reader)) {
                    self.midi_edges.push((writer, reader));
                }
            }
        }

        let n = self.nodes.len();
        let (order, forced) = topo_sort(n, &self.edges);
        let mut remap = vec![0u32; n];
        for (new_idx, &old_idx) in order.iter().enumerate() {
            remap[old_idx as usize] = new_idx as NodeId;
        }

        let mut nodes = Vec::with_capacity(n);
        for &old_idx in &order {
            nodes.push(std::mem::replace(
                &mut self.nodes[old_idx as usize],
                Op::Zero { output: 0 },
            ));
        }

        let mut indegree = vec![0u32; n];
        let mut dependents: Vec<Vec<NodeId>> = vec![Vec::new(); n];
        for &(from, to) in &self.edges {
            let (from, to) = (remap[from as usize], remap[to as usize]);
            indegree[to as usize] += 1;
            dependents[from as usize].push(to);
        }
        let sources: Vec<NodeId> = (0..n as NodeId)
            .filter(|&i| indegree[i as usize] == 0)
            .collect();
        let forced: Vec<NodeId> = forced.iter().map(|&f| remap[f as usize]).collect();
        let midi_edges: Vec<(NodeId, NodeId)> = self
            .midi_edges
            .iter()
            .map(|&(from, to)| (remap[from as usize], remap[to as usize]))
            .collect();

        let buffer_count = self.buffers.len();
        let plan = RenderPlan {
            buffer_size: self.buffer_size,
            buffers: self.buffers,
            buffer_latencies: (0..buffer_count).map(|_| AtomicUsize::new(0)).collect(),
            nodes,
            indegree,
            dependents,
            sources,
            hw_in_map: self.hw_in_map,
            hw_out_map: self.hw_out_map,
            port_map: self.port_map,
            midi_edges,
            forced,
        };
        if let Err(e) = plan.verify() {
            tracing::error!("render plan invariant violation: {e}");
        }
        plan
    }
}

/// Kahn's algorithm. Returns the topological order of all nodes — nodes left
/// over after the algorithm (feedback loops) are appended at the end and also
/// returned separately as `forced`.
fn topo_sort(n: usize, edges: &HashSet<(NodeId, NodeId)>) -> (Vec<NodeId>, Vec<NodeId>) {
    let mut indegree = vec![0u32; n];
    let mut dependents: Vec<Vec<NodeId>> = vec![Vec::new(); n];
    for &(from, to) in edges {
        indegree[to as usize] += 1;
        dependents[from as usize].push(to);
    }
    let mut queue: VecDeque<NodeId> = (0..n as NodeId)
        .filter(|&i| indegree[i as usize] == 0)
        .collect();
    let mut order = Vec::with_capacity(n);
    while let Some(node) = queue.pop_front() {
        order.push(node);
        for &d in &dependents[node as usize] {
            indegree[d as usize] -= 1;
            if indegree[d as usize] == 0 {
                queue.push_back(d);
            }
        }
    }
    let placed: HashSet<NodeId> = order.iter().copied().collect();
    let forced: Vec<NodeId> = (0..n as NodeId).filter(|i| !placed.contains(i)).collect();
    order.extend(forced.iter().copied());
    (order, forced)
}
