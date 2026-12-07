use super::{audio::track::AudioTrack, midi::mpe::MpeState, midi::track::MIDITrack};
#[cfg(feature = "plugins")]
use crate::message::{PluginGraphConnection, PluginGraphNode, PluginKind};
use crate::pitch_shift::LivePitchShifter;

use crate::kind::Kind;
use crate::{
    audio::{clip::AudioClip, io::AudioIO},
    midi::{
        clip::MIDIClip,
        io::{MIDIIO, MidiEvent},
    },
};
use arc_swap::{ArcSwap, ArcSwapOption};
use std::{
    cell::UnsafeCell,
    collections::{HashMap, HashSet},
    fmt,
    marker::PhantomData,
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
};

mod clip_render;
#[cfg(feature = "plugins")]
mod instances;
mod midi_io;
#[cfg(feature = "plugins")]
mod plugins;
mod process;
mod seekable_streaming;
mod session;
mod streaming;
mod track_routing;
#[cfg(all(target_os = "macos", feature = "plugins"))]
pub use instances::AuInstance;
#[cfg(all(unix, feature = "plugins"))]
pub use instances::Lv2Instance;
#[cfg(feature = "plugins")]
pub use instances::{ClapInstance, Vst3Instance};
pub use process::TrackMonitorKind;
pub(crate) use streaming::{DEFAULT_RING_BUFFER_MULTIPLIER, set_ring_buffer_multiplier};

type MidiClipEvents = Arc<Vec<(usize, Vec<u8>)>>;

/// A single slot in the live/session grid.
#[derive(Debug, Clone)]
pub struct SessionSlot {
    /// Identifier of the clip assigned to this slot.
    pub clip_id: String,
    /// Groove applied only when this slot plays the referenced clip.
    pub groove: Option<crate::groove::GrooveSettings>,
    /// Whether this slot takes part in scene launches.
    pub play_enabled: bool,
    /// Whether this slot stops the track on scene launches. When neither
    /// `play_enabled` nor `stop_enabled` is set, scene launches inherit the
    /// behavior of the previously playing scene's slot on the same track.
    pub stop_enabled: bool,
}

impl SessionSlot {
    pub fn new(clip_id: String) -> Self {
        Self {
            clip_id,
            groove: None,
            play_enabled: true,
            stop_enabled: false,
        }
    }
}

pub(crate) struct TrackIoCounts {
    audio_ins: usize,
    audio_outs: usize,
    midi_ins: usize,
    midi_outs: usize,
}

#[derive(Debug, Clone)]
pub(crate) enum AudioClipBuffer {
    /// Whole file decoded into memory (fallback when streaming setup fails,
    /// and used directly by tests/fixtures).
    #[cfg(any(feature = "audio", test))]
    Buffered { channels: usize, samples: Vec<f32> },
    /// Incrementally decoded by a producer thread into per-channel rings.
    #[cfg(feature = "audio")]
    Streaming(Arc<streaming::StreamingClipBuffer>),
    /// Engine-rate PCM/WAV file served by a producer thread that can seek
    /// to any frame in O(1); reads/writes go through per-channel rings.
    SeekableStreaming(Arc<seekable_streaming::SeekableStreamingClipBuffer>),
}

#[derive(Debug)]
pub(crate) struct ClipPitchShifter {
    start: usize,
    end: usize,
    offset: usize,
    input_channel: usize,
    reversed: bool,
    shifter: LivePitchShifter,
}

pub(crate) struct CachedClipGrooveShifter {
    start: usize,
    end: usize,
    offset: usize,
    settings: crate::groove::GrooveSettings,
    bpm: f64,
    shifter: crate::groove::LiveGrooveShifter,
}

#[cfg(feature = "plugins")]
#[derive(Debug)]
pub(crate) struct ClipPluginRuntime {
    input_sources: Vec<Arc<AudioIO>>,
    outputs: Vec<Arc<AudioIO>>,
    clap_plugins: Vec<ClapInstance>,
    vst3_plugins: Vec<Vst3Instance>,
    #[cfg(target_os = "macos")]
    au_plugins: Vec<AuInstance>,
    #[cfg(unix)]
    lv2_plugins: Vec<Lv2Instance>,
    plugin_midi_connections: Vec<PluginGraphConnection>,
}

#[cfg(feature = "plugins")]
#[derive(Clone, Copy)]
struct ClipRuntimeProcessContext {}

#[cfg(feature = "plugins")]
impl ClipPluginRuntime {
    fn setup_ports(&self) {
        for source in &self.input_sources {
            source.setup();
        }
        for output in &self.outputs {
            output.setup();
        }
    }

    fn connect_audio(
        &mut self,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    ) -> Result<(), String> {
        let source = self.source_io(&from_node, from_port)?;
        let target = self.target_io(&to_node, to_port)?;
        Track::connect_directed_audio(&source, &target);
        Ok(())
    }

    fn connect_midi(
        &mut self,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    ) {
        self.plugin_midi_connections.push(PluginGraphConnection {
            from_node,
            from_port,
            to_node,
            to_port,
            kind: Kind::MIDI,
        });
    }

    fn source_io(&self, node: &PluginGraphNode, port: usize) -> Result<Arc<AudioIO>, String> {
        match node {
            PluginGraphNode::TrackInput => self
                .input_sources
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Invalid clip input port: {port}")),

            PluginGraphNode::ClapPluginInstance(id) => self
                .clap_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip CLAP output port: {id}:{port}")),
            PluginGraphNode::Vst3PluginInstance(id) => self
                .vst3_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip VST3 output port: {id}:{port}")),
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(id) => self
                .au_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip AU output port: {id}:{port}")),
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(id) => self
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_outputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip LV2 output port: {id}:{port}")),
            PluginGraphNode::TrackOutput => Err("Clip output cannot be audio source".to_string()),
        }
    }

    fn target_io(&self, node: &PluginGraphNode, port: usize) -> Result<Arc<AudioIO>, String> {
        match node {
            PluginGraphNode::TrackOutput => self
                .outputs
                .get(port)
                .cloned()
                .ok_or_else(|| format!("Invalid clip output port: {port}")),

            PluginGraphNode::ClapPluginInstance(id) => self
                .clap_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip CLAP input port: {id}:{port}")),
            PluginGraphNode::Vst3PluginInstance(id) => self
                .vst3_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip VST3 input port: {id}:{port}")),
            #[cfg(target_os = "macos")]
            PluginGraphNode::AuPluginInstance(id) => self
                .au_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip AU input port: {id}:{port}")),
            #[cfg(unix)]
            PluginGraphNode::Lv2PluginInstance(id) => self
                .lv2_plugins
                .iter()
                .find(|instance| instance.id == *id)
                .and_then(|instance| instance.processor.audio_inputs().get(port).cloned())
                .ok_or_else(|| format!("Invalid clip LV2 input port: {id}:{port}")),
            PluginGraphNode::TrackInput => Err("Clip input cannot be audio target".to_string()),
        }
    }

    fn process(
        &mut self,
        input_blocks: &[Vec<f32>],
        request_len: usize,
        _context: ClipRuntimeProcessContext,
    ) -> Vec<Vec<f32>> {
        self.setup_ports();
        let mut midi_node_events = HashMap::new();
        let plugin_outputs =
            self.process_plugins_in_graph_order(request_len, input_blocks, &mut midi_node_events);

        self.outputs
            .iter()
            .map(|output| {
                Self::sum_clip_audio_port(
                    output,
                    request_len,
                    &self.input_sources,
                    input_blocks,
                    &plugin_outputs,
                )
            })
            .collect()
    }

    fn clip_source_slice<'a>(
        source: &Arc<AudioIO>,
        input_sources: &'a [Arc<AudioIO>],
        input_blocks: &'a [Vec<f32>],
        output_buffers: &'a HashMap<usize, Vec<f32>>,
    ) -> Option<&'a [f32]> {
        let key = Arc::as_ptr(source) as usize;
        if let Some((idx, _)) = input_sources
            .iter()
            .enumerate()
            .find(|(_, input)| Arc::as_ptr(input) as usize == key)
        {
            return input_blocks.get(idx).map(Vec::as_slice);
        }
        output_buffers.get(&key).map(Vec::as_slice)
    }

    fn sum_clip_audio_port(
        port: &Arc<AudioIO>,
        frames: usize,
        input_sources: &[Arc<AudioIO>],
        input_blocks: &[Vec<f32>],
        output_buffers: &HashMap<usize, Vec<f32>>,
    ) -> Vec<f32> {
        let mut dst = vec![0.0; frames];
        let mut seeded = false;
        for source in port.connections().iter() {
            let Some(src) =
                Self::clip_source_slice(source, input_sources, input_blocks, output_buffers)
            else {
                continue;
            };
            if !seeded {
                crate::simd::copy_sanitized_inplace(&mut dst, src);
                seeded = true;
            } else {
                crate::simd::add_sanitized_inplace(&mut dst, src);
            }
        }
        dst
    }

    fn clip_audio_inputs_ready(
        input_ports: &[Arc<AudioIO>],
        plugin_output_keys: &HashSet<usize>,
        output_buffers: &HashMap<usize, Vec<f32>>,
    ) -> bool {
        input_ports.iter().all(|input| {
            input.connections().iter().all(|source| {
                let key = Arc::as_ptr(source) as usize;
                !plugin_output_keys.contains(&key) || output_buffers.contains_key(&key)
            })
        })
    }

    fn clip_plugin_output_keys(&self) -> HashSet<usize> {
        let mut keys = HashSet::new();
        for instance in &self.clap_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        for instance in &self.vst3_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        #[cfg(target_os = "macos")]
        for instance in &self.au_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        #[cfg(unix)]
        for instance in &self.lv2_plugins {
            keys.extend(
                instance
                    .processor
                    .audio_outputs()
                    .iter()
                    .map(|port| Arc::as_ptr(port) as usize),
            );
        }
        keys
    }

    fn process_plugins_in_graph_order(
        &self,
        frames: usize,
        input_blocks: &[Vec<f32>],
        midi_node_events: &mut HashMap<(PluginGraphNode, usize), Vec<MidiEvent>>,
    ) -> HashMap<usize, Vec<f32>> {
        let mut output_buffers = HashMap::<usize, Vec<f32>>::new();
        let plugin_output_keys = self.clip_plugin_output_keys();
        let mut clap_processed = vec![false; self.clap_plugins.len()];
        let mut vst3_processed = vec![false; self.vst3_plugins.len()];
        #[cfg(target_os = "macos")]
        let mut au_processed = vec![false; self.au_plugins.len()];
        #[cfg(unix)]
        let mut lv2_processed = vec![false; self.lv2_plugins.len()];
        #[cfg(target_os = "macos")]
        let mut remaining =
            clap_processed.len() + vst3_processed.len() + au_processed.len() + lv2_processed.len();
        #[cfg(all(unix, not(target_os = "macos")))]
        let mut remaining = clap_processed.len() + vst3_processed.len() + lv2_processed.len();
        #[cfg(not(unix))]
        let mut remaining = clap_processed.len() + vst3_processed.len();

        while remaining > 0 {
            let mut progressed = false;

            for (idx, done) in clap_processed.iter_mut().enumerate() {
                if *done {
                    continue;
                }
                let processor = self.clap_plugins[idx].processor.clone();
                let midi_ready = Self::plugin_midi_inputs_ready(processor.midi_input_ports());
                let node = PluginGraphNode::ClapPluginInstance(self.clap_plugins[idx].id);
                let input_ports = processor.audio_inputs();
                if !midi_ready
                    || !Self::clip_audio_inputs_ready(
                        &input_ports,
                        &plugin_output_keys,
                        &output_buffers,
                    )
                {
                    continue;
                }
                let _midi_inputs = Self::prepare_plugin_midi_inputs(processor.midi_input_ports());
                let input_buffers = input_ports
                    .iter()
                    .map(|input| {
                        Self::sum_clip_audio_port(
                            input,
                            frames,
                            &self.input_sources,
                            input_blocks,
                            &output_buffers,
                        )
                    })
                    .collect::<Vec<_>>();
                let mut output_buffers_for_plugin =
                    vec![vec![0.0; frames]; processor.audio_outputs().len()];
                let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
                let mut outputs = output_buffers_for_plugin
                    .iter_mut()
                    .map(Vec::as_mut_slice)
                    .collect::<Vec<_>>();
                let midi_outputs = processor.process_with_audio_buffers(
                    frames,
                    &[],
                    crate::plugins::types::ClapTransportInfo::default(),
                    &inputs,
                    &mut outputs,
                );
                for (port, buffer) in processor
                    .audio_outputs()
                    .iter()
                    .zip(output_buffers_for_plugin)
                {
                    output_buffers.insert(Arc::as_ptr(port) as usize, buffer);
                }
                for evt in midi_outputs {
                    midi_node_events
                        .entry((node.clone(), evt.port))
                        .or_default()
                        .push(evt.event);
                }
                *done = true;
                remaining = remaining.saturating_sub(1);
                progressed = true;
            }

            for (idx, done) in vst3_processed.iter_mut().enumerate() {
                if *done {
                    continue;
                }
                let processor = self.vst3_plugins[idx].processor.clone();
                let midi_ready = Self::plugin_midi_inputs_ready(processor.midi_input_ports());
                let node = PluginGraphNode::Vst3PluginInstance(self.vst3_plugins[idx].id);
                if !midi_ready
                    || !Self::clip_audio_inputs_ready(
                        processor.audio_inputs(),
                        &plugin_output_keys,
                        &output_buffers,
                    )
                {
                    continue;
                }
                let _midi_inputs = Self::prepare_plugin_midi_inputs(processor.midi_input_ports());
                let input_buffers = processor
                    .audio_inputs()
                    .iter()
                    .map(|input| {
                        Self::sum_clip_audio_port(
                            input,
                            frames,
                            &self.input_sources,
                            input_blocks,
                            &output_buffers,
                        )
                    })
                    .collect::<Vec<_>>();
                let mut output_buffers_for_plugin =
                    vec![vec![0.0; frames]; processor.audio_outputs().len()];
                let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
                let mut outputs = output_buffers_for_plugin
                    .iter_mut()
                    .map(Vec::as_mut_slice)
                    .collect::<Vec<_>>();
                let midi_outputs =
                    processor.process_with_audio_buffers(frames, &inputs, &mut outputs);
                for (port, buffer) in processor
                    .audio_outputs()
                    .iter()
                    .zip(output_buffers_for_plugin)
                {
                    output_buffers.insert(Arc::as_ptr(port) as usize, buffer);
                }
                if !midi_outputs.is_empty() {
                    midi_node_events.insert((node.clone(), 0), midi_outputs);
                }
                *done = true;
                remaining = remaining.saturating_sub(1);
                progressed = true;
            }

            #[cfg(target_os = "macos")]
            for (idx, done) in au_processed.iter_mut().enumerate() {
                if *done {
                    continue;
                }
                let processor = self.au_plugins[idx].processor.clone();
                let midi_ready = Self::plugin_midi_inputs_ready(processor.midi_input_ports());
                let node = PluginGraphNode::AuPluginInstance(self.au_plugins[idx].id);
                if !midi_ready
                    || !Self::clip_audio_inputs_ready(
                        processor.audio_inputs(),
                        &plugin_output_keys,
                        &output_buffers,
                    )
                {
                    continue;
                }
                let _midi_inputs = Self::prepare_plugin_midi_inputs(processor.midi_input_ports());
                let input_buffers = processor
                    .audio_inputs()
                    .iter()
                    .map(|input| {
                        Self::sum_clip_audio_port(
                            input,
                            frames,
                            &self.input_sources,
                            input_blocks,
                            &output_buffers,
                        )
                    })
                    .collect::<Vec<_>>();
                let mut output_buffers_for_plugin =
                    vec![vec![0.0; frames]; processor.audio_outputs().len()];
                let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
                let mut outputs = output_buffers_for_plugin
                    .iter_mut()
                    .map(Vec::as_mut_slice)
                    .collect::<Vec<_>>();
                let midi_outputs =
                    processor.process_with_audio_buffers(frames, &inputs, &mut outputs);
                for (port, buffer) in processor
                    .audio_outputs()
                    .iter()
                    .zip(output_buffers_for_plugin)
                {
                    output_buffers.insert(Arc::as_ptr(port) as usize, buffer);
                }
                if !midi_outputs.is_empty() {
                    midi_node_events.insert((node.clone(), 0), midi_outputs);
                }
                *done = true;
                remaining = remaining.saturating_sub(1);
                progressed = true;
            }

            #[cfg(unix)]
            for (idx, done) in lv2_processed.iter_mut().enumerate() {
                if *done {
                    continue;
                }
                let processor = self.lv2_plugins[idx].processor.clone();
                let midi_ready = Self::plugin_midi_inputs_ready(processor.midi_input_ports());
                let node = PluginGraphNode::Lv2PluginInstance(self.lv2_plugins[idx].id);
                if !midi_ready
                    || !Self::clip_audio_inputs_ready(
                        processor.audio_inputs(),
                        &plugin_output_keys,
                        &output_buffers,
                    )
                {
                    continue;
                }
                let _midi_inputs = Self::prepare_plugin_midi_inputs(processor.midi_input_ports());
                let input_buffers = processor
                    .audio_inputs()
                    .iter()
                    .map(|input| {
                        Self::sum_clip_audio_port(
                            input,
                            frames,
                            &self.input_sources,
                            input_blocks,
                            &output_buffers,
                        )
                    })
                    .collect::<Vec<_>>();
                let mut output_buffers_for_plugin =
                    vec![vec![0.0; frames]; processor.audio_outputs().len()];
                let inputs = input_buffers.iter().map(Vec::as_slice).collect::<Vec<_>>();
                let mut outputs = output_buffers_for_plugin
                    .iter_mut()
                    .map(Vec::as_mut_slice)
                    .collect::<Vec<_>>();
                let midi_outputs = processor.process_with_audio_buffers(
                    frames,
                    crate::plugins::types::Lv2TransportInfo::default(),
                    &inputs,
                    &mut outputs,
                );
                for (port, buffer) in processor
                    .audio_outputs()
                    .iter()
                    .zip(output_buffers_for_plugin)
                {
                    output_buffers.insert(Arc::as_ptr(port) as usize, buffer);
                }
                if !midi_outputs.is_empty() {
                    midi_node_events.insert((node.clone(), 0), midi_outputs);
                }
                *done = true;
                remaining = remaining.saturating_sub(1);
                progressed = true;
            }

            if !progressed {
                break;
            }
        }

        output_buffers
    }

    fn plugin_midi_inputs_ready(ports: &[Arc<MIDIIO>]) -> bool {
        ports.iter().all(|port| port.ready())
    }

    fn prepare_plugin_midi_inputs(ports: &[Arc<MIDIIO>]) -> Vec<Vec<MidiEvent>> {
        ports
            .iter()
            .map(|port| {
                // Safety: plan single-writer invariant — this task is the sole
                // writer of its own ports this cycle; sources it reads were
                // produced by earlier plan nodes (LOCKLESS.md Phase 3).
                unsafe { port.process() };
                // Safety: as above — this task just produced the buffer.
                unsafe { port.buffer() }.to_vec()
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct HwMidiOutEvent {
    pub port: usize,
    pub event: MidiEvent,
}

#[derive(Debug, Clone)]
pub struct PendingSessionLaunch {
    pub scene_index: usize,
    pub clip_id: String,
    pub kind: Kind,
    pub launch_at_sample: usize,
    pub loop_enabled: bool,
    pub loop_start_samples: usize,
    pub loop_end_samples: usize,
}

#[derive(Debug, Clone)]
pub struct PlayingSessionClip {
    pub scene_index: usize,
    pub clip_id: String,
    pub kind: Kind,
    pub play_position_samples: usize,
    pub elapsed_samples: usize,
    pub loop_enabled: bool,
    pub loop_start_samples: usize,
    pub loop_end_samples: usize,
    pub stop_at_sample: Option<usize>,
    pub active_midi_notes: HashSet<(u8, u8)>,
}

/// Lock-free snapshot of the engine transport position, shared between the
/// engine dispatcher (sole writer) and all tracks (readers).
///
/// `Engine::prepare_task_track` mirrors the engine's `transport_sample` and
/// `session_transport_sample` fields into the snapshot on every dispatch,
/// without bumping `prepare_generation` and without taking any track lock;
/// RT task entry points then copy the snapshot into `TrackRt::transport_sample`
/// at task start. This replaces the old per-generation `set_transport_sample`
/// push, so a per-cycle transport advance no longer invalidates the
/// generation fast path.
///
/// Ordering: the dispatcher stores with `Release` before enqueueing the
/// cycle's node jobs; the worker loads with `Acquire` at task start. The
/// node-job channel push/pop provides the happens-before edge, so the worker
/// observes the sample mirrored for the dispatch in which its job was
/// enqueued — the same "value at dispatch time" semantics the old per-task
/// push had.
#[derive(Debug)]
pub struct TransportSampleSnapshot {
    main: AtomicU64,
    session: AtomicU64,
    use_session: AtomicBool,
}

impl TransportSampleSnapshot {
    pub fn new() -> Self {
        Self {
            main: AtomicU64::new(0),
            session: AtomicU64::new(0),
            use_session: AtomicBool::new(false),
        }
    }

    /// Mirrors the engine's transport positions into the snapshot. Called by
    /// the dispatcher on every task dispatch.
    pub fn mirror(&self, main: usize, session: usize) {
        self.main.store(main as u64, Ordering::Release);
        self.session.store(session as u64, Ordering::Release);
    }

    /// Selects which mirrored position `load` returns. The dispatcher stores
    /// this only when the pushed transport generation changes (the choice is
    /// derived from `session_clip_playback_enabled`/`playing`, which already
    /// bump the generation).
    pub fn set_use_session(&self, use_session: bool) {
        self.use_session.store(use_session, Ordering::Release);
    }

    /// Current transport position in samples, as last mirrored by the
    /// dispatcher.
    pub fn load(&self) -> usize {
        let source = if self.use_session.load(Ordering::Acquire) {
            &self.session
        } else {
            &self.main
        };
        source.load(Ordering::Acquire) as usize
    }
}

impl Default for TransportSampleSnapshot {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-cycle (real-time) state of a [`Track`].
#[derive(Debug)]
#[cfg(feature = "plugins")]
struct CachedClipPluginKey {
    start: usize,
    end: usize,
    offset: usize,
    input_channel: usize,
    reversed: bool,
    input_count: usize,
    output_count: usize,
    graph: Option<serde_json::Value>,
    key: Arc<str>,
}

#[cfg(feature = "plugins")]
#[derive(Default)]
pub(crate) struct PluginGraphScratch {
    order: Vec<(PluginKind, usize)>,
    processed: HashSet<(PluginKind, usize)>,
    output_buffers: HashMap<usize, Vec<f32>>,
    source_latencies: HashMap<usize, usize>,
    output_keys: HashSet<usize>,
    ready_outputs: HashSet<usize>,
    input_buffers: Vec<Vec<f32>>,
    // Slice lifetimes are unbound only for the current plugin call. Clear
    // these vectors before mutating their backing buffers or output map.
    input_slices: Vec<&'static [f32]>,
    output_ptrs: Vec<*mut Vec<f32>>,
    output_slices: Vec<&'static mut [f32]>,
}

pub struct TrackRt {
    pub echoed_parameter_updates: Vec<crate::message::Action>,
    pub pending_hw_midi_out_events: Vec<HwMidiOutEvent>,
    pub pending_modulator_midi_events: Vec<MidiEvent>,
    pub pending_automation_midi_events: Vec<MidiEvent>,
    last_render_block_silent: bool,
    pub process_epoch: usize,
    pub transport_sample: usize,
    pub loop_enabled: bool,
    pub loop_range_samples: Option<(usize, usize)>,
    pub tempo_bpm: f64,
    pub tsig_num: u16,
    pub tsig_denom: u16,
    pub clip_playback_enabled: bool,
    session_clip_playback_enabled: bool,
    output_meter_linear_cache: Vec<f32>,
    meter_peak_hold_linear: Vec<f32>,
    last_audio_outputs: Vec<Vec<f32>>,
    pub record_tap_outs: Vec<Vec<f32>>,
    pub record_tap_midi_in: Vec<MidiEvent>,
    record_tap_enabled: bool,
    audio_clip_cache: HashMap<String, Arc<AudioClipBuffer>>,
    #[cfg(feature = "plugins")]
    clip_plugin_tracks: HashMap<String, ClipPluginRuntime>,
    #[cfg(feature = "plugins")]
    clip_plugin_runtime_keys: HashMap<String, CachedClipPluginKey>,
    #[cfg(feature = "plugins")]
    active_clip_plugin_keys: HashSet<Arc<str>>,
    pub(crate) clip_pitch_shifters: HashMap<String, ClipPitchShifter>,
    pub(crate) clip_groove_shifters: HashMap<String, CachedClipGrooveShifter>,
    midi_clip_cache: HashMap<String, MidiClipEvents>,
    internal_output_routes_cache: Vec<Vec<Arc<AudioIO>>>,
    audio_route_cache_dirty: bool,
    midi_input_to_out_routes_cache: Vec<Vec<usize>>,
    midi_out_external_targets_cache: Vec<Vec<Arc<MIDIIO>>>,
    midi_route_cache_dirty: bool,
    pub pending_session_launches: Vec<PendingSessionLaunch>,
    pub playing_session_clips: Vec<PlayingSessionClip>,
    pending_session_midi_note_offs: Vec<MidiEvent>,
    pub session_slots: HashMap<usize, SessionSlot>,
    pub mpe_voice_allocator: Option<crate::midi::mpe::MpeVoiceAllocator>,
    /// Clips that left the timeline but are still referenced by session
    /// slots; session playback falls back to these when the track itself no
    /// longer holds a clip with the slot's clip id.
    pub session_clip_pool_audio: Vec<Arc<AudioClip>>,
    pub session_clip_pool_midi: Vec<Arc<MIDIClip>>,
    folder_input_midi_events: Vec<Vec<MidiEvent>>,
    #[cfg(feature = "plugins")]
    folder_plugin_midi_node_events: HashMap<(PluginGraphNode, usize), Vec<MidiEvent>>,
    #[cfg(feature = "plugins")]
    folder_processed_midi_plugins: HashSet<PluginGraphNode>,
    folder_clip_playback_active: bool,
    folder_record_tap_input_snapshots: Vec<Vec<f32>>,
    output_delay_scratch: Vec<f32>,
    #[cfg(feature = "plugins")]
    plugin_graph_scratch: PluginGraphScratch,
    plugin_delay_lines: HashMap<(usize, usize), crate::render_plan::DelayLine>,
    /// Reusable render target for `render_audio_clip_segment` (grown on
    /// demand, cleared per use). Passed down recursion as `out`; never
    /// aliased across tasks because clip rendering for a track is sequential
    /// under `&mut self`.
    clip_render_scratch: Vec<Vec<f32>>,
    /// Reusable accumulation buffer for grouped (take-lane) clips; taken
    /// from `self.rt` only for the duration of one grouped render so nested
    /// groups fall back to a fresh allocation.
    clip_render_group_scratch: Vec<Vec<f32>>,
    /// Reusable temporary for streaming clip decode (source channel planes).
    clip_render_stream_scratch: Vec<Vec<f32>>,
    clip_window_scratch: Vec<Vec<f32>>,
    clip_window_bytes: Vec<u8>,
    clip_window_interleaved: Vec<f32>,
    cycle_segments_scratch: Vec<(usize, usize, usize)>,
}

impl TrackRt {
    fn new(audio_outs: usize, buffer_size: usize) -> Self {
        Self {
            echoed_parameter_updates: Vec::new(),
            pending_hw_midi_out_events: vec![],
            pending_modulator_midi_events: vec![],
            pending_automation_midi_events: vec![],
            last_render_block_silent: true,
            process_epoch: 0,
            transport_sample: 0,
            loop_enabled: false,
            loop_range_samples: None,
            tempo_bpm: 120.0,
            tsig_num: 4,
            tsig_denom: 4,
            clip_playback_enabled: true,
            session_clip_playback_enabled: false,
            output_meter_linear_cache: vec![0.0; audio_outs],
            meter_peak_hold_linear: vec![0.0; audio_outs],
            last_audio_outputs: vec![vec![0.0; buffer_size]; audio_outs],
            record_tap_outs: vec![vec![0.0; buffer_size]; audio_outs],
            record_tap_midi_in: vec![],
            record_tap_enabled: false,
            audio_clip_cache: HashMap::new(),
            #[cfg(feature = "plugins")]
            clip_plugin_tracks: HashMap::new(),
            #[cfg(feature = "plugins")]
            clip_plugin_runtime_keys: HashMap::new(),
            #[cfg(feature = "plugins")]
            active_clip_plugin_keys: HashSet::new(),
            clip_pitch_shifters: HashMap::new(),
            clip_groove_shifters: HashMap::new(),
            midi_clip_cache: HashMap::new(),
            internal_output_routes_cache: Vec::new(),
            audio_route_cache_dirty: true,
            midi_input_to_out_routes_cache: Vec::new(),
            midi_out_external_targets_cache: Vec::new(),
            midi_route_cache_dirty: true,
            pending_session_launches: Vec::new(),
            playing_session_clips: Vec::new(),
            pending_session_midi_note_offs: Vec::new(),
            session_slots: HashMap::new(),
            mpe_voice_allocator: None,
            session_clip_pool_audio: Vec::new(),
            session_clip_pool_midi: Vec::new(),
            folder_input_midi_events: Vec::new(),
            #[cfg(feature = "plugins")]
            folder_plugin_midi_node_events: HashMap::new(),
            #[cfg(feature = "plugins")]
            folder_processed_midi_plugins: HashSet::new(),
            folder_clip_playback_active: false,
            folder_record_tap_input_snapshots: Vec::new(),
            output_delay_scratch: vec![0.0; buffer_size],
            #[cfg(feature = "plugins")]
            plugin_graph_scratch: PluginGraphScratch::default(),
            plugin_delay_lines: HashMap::new(),
            clip_render_scratch: Vec::new(),
            clip_render_group_scratch: Vec::new(),
            clip_render_stream_scratch: Vec::new(),
            clip_window_scratch: Vec::new(),
            clip_window_bytes: Vec::new(),
            clip_window_interleaved: Vec::new(),
            cycle_segments_scratch: Vec::new(),
        }
    }

    /// Drops pooled session clips that are no longer referenced by any slot.
    pub(crate) fn prune_session_clip_pool(&mut self) {
        let referenced: HashSet<&str> = self
            .session_slots
            .values()
            .map(|slot| slot.clip_id.as_str())
            .collect();
        self.session_clip_pool_audio
            .retain(|clip| referenced.contains(clip.id.as_str()));
        self.session_clip_pool_midi
            .retain(|clip| referenced.contains(clip.id.as_str()));
    }
}

#[derive(Debug)]
pub struct TrackRtCell(UnsafeCell<TrackRt>);

impl TrackRtCell {
    fn new(rt: TrackRt) -> Self {
        Self(UnsafeCell::new(rt))
    }

    /// Mutable RT access is valid only in writer windows guaranteed by the
    /// render plan: dispatcher cycle setup, one track/folder task body, or
    /// the offline bounce worker while live plan cycles are suspended.
    #[allow(clippy::mut_from_ref)]
    pub(crate) fn with_rt<R>(&self, f: impl FnOnce(&mut TrackRt) -> R) -> R {
        f(unsafe { &mut *self.0.get() })
    }

    /// Read-only RT access is for plan windows where no writer is active,
    /// primarily the folder plugin fan-out between FolderInput and
    /// FolderOutput.
    pub(crate) fn rt_read(&self) -> &TrackRt {
        unsafe { &*self.0.get() }
    }
}

impl Deref for TrackRtCell {
    type Target = TrackRt;

    fn deref(&self) -> &Self::Target {
        self.rt_read()
    }
}

impl DerefMut for TrackRtCell {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.get_mut()
    }
}

type HardwareMidiQueue =
    std::sync::OnceLock<crossbeam_queue::ArrayQueue<(usize, std::time::Instant, MidiEvent)>>;

pub struct Track {
    hardware_input: Arc<HardwareMidiQueue>,
    inner: UnsafeCell<TrackData>,
}

/// Control-side MIDI-learn bindings for a track (dispatcher-read only;
/// never touched by the render path).
#[derive(Debug, Default)]
pub struct TrackMidiLearnBindings {
    pub volume: Option<crate::message::MidiLearnBinding>,
    pub balance: Option<crate::message::MidiLearnBinding>,
    pub mute: Option<crate::message::MidiLearnBinding>,
    pub solo: Option<crate::message::MidiLearnBinding>,
    pub arm: Option<crate::message::MidiLearnBinding>,
    pub input_monitor: Option<crate::message::MidiLearnBinding>,
    pub disk_monitor: Option<crate::message::MidiLearnBinding>,
}

#[derive(Debug)]
pub struct TrackData {
    hardware_input: Arc<HardwareMidiQueue>,
    pub rt: TrackRtCell,
    pub midi_learn: TrackMidiLearnBindings,
    pub name: String,
    // Atomic scalars (5b-iv-1): single-location control values written by the
    // dispatcher and read by the RT plan. Relaxed ordering is sufficient —
    // cross-thread happens-before comes from the plan-dispatch channel and
    // cycle barriers (see LOCKLESS.md).
    pub level: AtomicU32,
    pub balance: AtomicU32,
    pub armed: AtomicBool,
    pub muted: AtomicBool,
    pub phase_inverted: AtomicBool,
    pub soloed: AtomicBool,
    pub is_master: AtomicBool,
    /// Set by the offline bounce worker: read seekable (engine-rate PCM) clips
    /// by random access (blocking disk read) instead of the real-time rings,
    /// so a bounce never silence-fills on a producer underrun.
    pub offline_random_access: AtomicBool,
    input_monitor: ArcSwap<Vec<bool>>,
    disk_monitor: ArcSwap<Vec<bool>>,
    midi_input_monitor: ArcSwap<Vec<bool>>,
    midi_disk_monitor: ArcSwap<Vec<bool>>,
    pub color: Option<crate::message::TrackColor>,
    pub is_folder: bool,
    pub folder_open: AtomicBool,
    pub parent_track: Option<String>,
    pub child_tracks: Vec<Arc<Track>>,
    pub automation_lanes: serde_json::Value,
    pub automation_mode: AtomicU8,
    pub mixosc_addr: Option<String>,
    pub frozen: AtomicBool,
    midi_lane_channels: ArcSwap<Vec<Option<u8>>>,
    primary_audio_ins: usize,
    primary_audio_outs: usize,
    pub audio: AudioTrack,
    pub midi: MIDITrack,
    #[cfg(feature = "plugins")]
    pub clap_plugins: Vec<ClapInstance>,
    #[cfg(feature = "plugins")]
    pub vst3_plugins: Vec<Vst3Instance>,
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    pub au_plugins: Vec<AuInstance>,
    #[cfg(all(unix, feature = "plugins"))]
    pub lv2_plugins: Vec<Lv2Instance>,
    #[cfg(feature = "plugins")]
    pub plugin_midi_connections: Vec<PluginGraphConnection>,

    #[cfg(feature = "plugins")]
    pub next_clap_instance_id: AtomicUsize,
    #[cfg(feature = "plugins")]
    pub next_vst3_instance_id: AtomicUsize,
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    pub next_au_instance_id: AtomicUsize,
    #[cfg(all(unix, feature = "plugins"))]
    pub next_lv2_instance_id: AtomicUsize,
    #[cfg(feature = "plugins")]
    pub next_plugin_instance_id: AtomicUsize,
    pub mpe_state: MpeState,
    pub sample_rate: f64,
    process_block_size: AtomicUsize,
    force_realtime_domain: bool,
    shared_realtime_mixed: bool,
    pub output_enabled: AtomicBool,
    pub metronome_enabled: AtomicBool,
    pub session_base_dir: Option<PathBuf>,
    metronome_source: ArcSwapOption<AudioIO>,
    /// Last `Engine::prepare_generation` whose transport state was pushed
    /// into this track by `Engine::prepare_task_track`. When it equals the
    /// engine's current generation the dispatcher skips both the push and
    /// the track lock. See `Engine::prepare_task_track` for the invariant.
    pub(crate) last_prepare_generation: AtomicU64,
    /// Lock-free transport-position snapshot handed out by the engine
    /// (`Engine::prepare_task_track`). While `Some`, RT task entry points
    /// copy the snapshot into `rt.transport_sample` at task start instead of
    /// relying on the per-generation push. Explicit per-block repositioning
    /// (offline bounce, freeze render) detaches it so the manually set
    /// `rt.transport_sample` wins; the next dispatch re-attaches it.
    transport_sample_snapshot: ArcSwapOption<TransportSampleSnapshot>,
}

pub struct TrackGuard<'a> {
    ptr: *mut TrackData,
    _marker: PhantomData<&'a mut TrackData>,
}

unsafe impl Send for TrackGuard<'_> {}

impl fmt::Debug for Track {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        TrackData::fmt(self, f)
    }
}

impl Deref for Track {
    type Target = TrackData;

    fn deref(&self) -> &Self::Target {
        unsafe { &*self.inner.get() }
    }
}

impl DerefMut for Track {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.inner.get_mut()
    }
}

impl Deref for TrackGuard<'_> {
    type Target = TrackData;

    fn deref(&self) -> &Self::Target {
        unsafe { &*self.ptr }
    }
}

impl DerefMut for TrackGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *self.ptr }
    }
}

impl Track {
    pub fn new(
        name: String,
        audio_ins: usize,
        audio_outs: usize,
        midi_ins: usize,
        midi_outs: usize,
        buffer_size: usize,
        sample_rate: f64,
    ) -> Self {
        let data = TrackData::new(
            name,
            audio_ins,
            audio_outs,
            midi_ins,
            midi_outs,
            buffer_size,
            sample_rate,
        );
        Self {
            hardware_input: data.hardware_input.clone(),
            inner: UnsafeCell::new(data),
        }
    }

    pub fn new_folder(
        name: String,
        audio_ins: usize,
        audio_outs: usize,
        midi_ins: usize,
        midi_outs: usize,
        buffer_size: usize,
        sample_rate: f64,
    ) -> Self {
        let data = TrackData::new_folder(
            name,
            audio_ins,
            audio_outs,
            midi_ins,
            midi_outs,
            buffer_size,
            sample_rate,
        );
        Self {
            hardware_input: data.hardware_input.clone(),
            inner: UnsafeCell::new(data),
        }
    }

    pub(crate) fn hardware_midi_input(
        &self,
    ) -> &crossbeam_queue::ArrayQueue<(usize, std::time::Instant, MidiEvent)> {
        self.hardware_input
            .get_or_init(|| crossbeam_queue::ArrayQueue::new(1024))
    }

    pub fn lock(&self) -> TrackGuard<'_> {
        TrackGuard {
            ptr: self.inner.get(),
            _marker: PhantomData,
        }
    }

    pub fn connect_directed_audio(from: &Arc<AudioIO>, to: &Arc<AudioIO>) {
        TrackData::connect_directed_audio(from, to);
    }

    pub fn quantize_sample_to_boundary(
        sample: usize,
        quantization: crate::message::LaunchQuantization,
        bpm: f64,
        tsig_num: u16,
        tsig_denom: u16,
        sample_rate: f64,
    ) -> usize {
        TrackData::quantize_sample_to_boundary(
            sample,
            quantization,
            bpm,
            tsig_num,
            tsig_denom,
            sample_rate,
        )
    }

    #[cfg(feature = "plugins")]
    pub fn process_direct_clip_graph(
        graph: &serde_json::Value,
        track_inputs: &[Vec<f32>],
        block_size: usize,
    ) -> Vec<Vec<f32>> {
        TrackData::process_direct_clip_graph(graph, track_inputs, block_size)
    }

    #[cfg(feature = "plugins")]
    pub fn clip_graph_uses_plugin_runtime(graph: &serde_json::Value) -> bool {
        TrackData::clip_graph_uses_plugin_runtime(graph)
    }

    #[cfg(feature = "plugins")]
    pub fn clip_plugin_runtime_key(
        clip: &crate::audio::clip::AudioClip,
        input_count: usize,
        output_count: usize,
    ) -> String {
        TrackData::clip_plugin_runtime_key(clip, input_count, output_count)
    }
}

unsafe impl Sync for Track {}
unsafe impl Send for Track {}

impl crate::connectable::AudioPorts for TrackData {
    fn audio_inputs(&self) -> Vec<Arc<crate::audio::io::AudioIO>> {
        self.audio.ins.clone()
    }

    fn audio_outputs(&self) -> Vec<Arc<crate::audio::io::AudioIO>> {
        self.audio.outs.clone()
    }
}

impl crate::connectable::MidiPorts for TrackData {
    fn midi_inputs(&self) -> Vec<Arc<crate::midi::io::MIDIIO>> {
        self.midi.ins.clone()
    }

    fn midi_outputs(&self) -> Vec<Arc<crate::midi::io::MIDIIO>> {
        self.midi.outs.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{AudioClipBuffer, HwMidiOutEvent, Track};
    use crate::audio::clip::AudioClip;
    use crate::audio::io::AudioIO;
    use crate::kind::Kind;
    #[cfg(feature = "plugins")]
    use crate::message::PluginGraphNode;
    use crate::midi::clip::MIDIClip;
    use crate::midi::io::{MIDIIO, MidiEvent};
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    #[test]
    fn default_audio_passthrough_uses_minimum_port_count() {
        let track = Track::new("t".to_string(), 1, 2, 0, 0, 64, 48_000.0);

        assert_eq!(track.audio.ins.len(), 1);
        assert_eq!(track.audio.outs.len(), 2);
        assert!(
            track.audio.outs[0]
                .connections()
                .iter()
                .any(|conn| Arc::ptr_eq(conn, &track.audio.ins[0]))
        );
        assert!(
            track.audio.outs[1]
                .connections()
                .iter()
                .any(|conn| Arc::ptr_eq(conn, &track.audio.ins[0]))
        );
    }

    #[test]
    fn default_midi_passthrough_uses_minimum_port_count() {
        let track = Track::new("t".to_string(), 0, 0, 1, 2, 64, 48_000.0);

        assert_eq!(track.midi.ins.len(), 1);
        assert_eq!(track.midi.outs.len(), 2);
        assert!(
            track.midi.ins[0]
                .connections()
                .iter()
                .any(|conn| Arc::ptr_eq(conn, &track.midi.outs[0]))
        );
        assert!(
            track.midi.ins[0]
                .connections()
                .iter()
                .all(|conn| !Arc::ptr_eq(conn, &track.midi.outs[1]))
        );
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn plugin_graph_includes_default_track_midi_passthrough() {
        let track = Track::new("t".to_string(), 0, 0, 1, 2, 64, 48_000.0);
        let connections = track.plugin_graph_connections();

        assert!(connections.iter().any(|c| {
            c.kind == Kind::MIDI
                && c.from_node == PluginGraphNode::TrackInput
                && c.from_port == 0
                && c.to_node == PluginGraphNode::TrackOutput
                && c.to_port == 0
        }));
        assert!(connections.iter().all(|c| {
            !(c.kind == Kind::MIDI
                && c.from_node == PluginGraphNode::TrackInput
                && c.from_port == 0
                && c.to_node == PluginGraphNode::TrackOutput
                && c.to_port == 1)
        }));
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn disconnect_plugin_audio_removes_default_track_passthrough() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);

        track
            .disconnect_plugin_audio(
                PluginGraphNode::TrackInput,
                0,
                PluginGraphNode::TrackOutput,
                0,
            )
            .unwrap();

        assert!(
            track.audio.outs[0]
                .connections()
                .iter()
                .all(|conn| !Arc::ptr_eq(conn, &track.audio.ins[0]))
        );
        assert!(track.plugin_graph_connections().iter().all(|conn| {
            !(conn.kind == Kind::Audio
                && conn.from_node == PluginGraphNode::TrackInput
                && conn.from_port == 0
                && conn.to_node == PluginGraphNode::TrackOutput
                && conn.to_port == 0)
        }));
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn connect_plugin_audio_recreates_default_track_passthrough() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track
            .disconnect_plugin_audio(
                PluginGraphNode::TrackInput,
                0,
                PluginGraphNode::TrackOutput,
                0,
            )
            .unwrap();

        track
            .connect_plugin_audio(
                PluginGraphNode::TrackInput,
                0,
                PluginGraphNode::TrackOutput,
                0,
            )
            .unwrap();

        assert!(
            track.audio.outs[0]
                .connections()
                .iter()
                .any(|conn| Arc::ptr_eq(conn, &track.audio.ins[0]))
        );
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn plugin_cycle_detection_assumes_track_passthrough() {
        let mut track = Track::new("t".to_string(), 1, 1, 1, 1, 8, 48_000.0);
        track.clear_default_passthrough();

        assert!(
            track
                .plugin_connected_neighbors(Kind::Audio, &PluginGraphNode::TrackInput)
                .contains(&PluginGraphNode::TrackOutput)
        );
        assert!(
            track
                .plugin_connected_neighbors(Kind::MIDI, &PluginGraphNode::TrackInput)
                .contains(&PluginGraphNode::TrackOutput)
        );
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn disconnect_plugin_midi_removes_default_track_passthrough() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);

        track
            .disconnect_plugin_midi(
                PluginGraphNode::TrackInput,
                0,
                PluginGraphNode::TrackOutput,
                0,
            )
            .unwrap();

        assert!(
            track.midi.outs[0]
                .sources()
                .iter()
                .all(|source| !Arc::ptr_eq(source, &track.midi.ins[0]))
        );
        assert!(track.plugin_graph_connections().iter().all(|conn| {
            !(conn.kind == Kind::MIDI
                && conn.from_node == PluginGraphNode::TrackInput
                && conn.from_port == 0
                && conn.to_node == PluginGraphNode::TrackOutput
                && conn.to_port == 0)
        }));
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn connect_plugin_midi_recreates_default_track_passthrough() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track
            .disconnect_plugin_midi(
                PluginGraphNode::TrackInput,
                0,
                PluginGraphNode::TrackOutput,
                0,
            )
            .unwrap();

        track
            .connect_plugin_midi(
                PluginGraphNode::TrackInput,
                0,
                PluginGraphNode::TrackOutput,
                0,
            )
            .unwrap();

        assert!(
            track.midi.outs[0]
                .sources()
                .iter()
                .any(|source| Arc::ptr_eq(source, &track.midi.ins[0]))
        );
    }

    #[test]
    fn track_input_passthrough_respects_input_monitor() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        let input = [0.5, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];

        track.set_input_monitor(vec![false]);
        track.process_with_audio_input_blocks(&[&input]);
        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.0);
        assert_eq!(out[1], 0.0);

        track.set_input_monitor(vec![true]);
        track.process_with_audio_input_blocks(&[&input]);
        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.5);
        assert_eq!(out[1], -0.25);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri execution exceeds one minute")]
    fn offline_subset_matches_full_render_and_skips_unrelated_work() {
        use crate::audio::clip::AudioClip;
        use crate::executor::NodeJob;
        use crate::render_plan::RenderPlan;
        use crate::state::State;
        use crate::track::AudioClipBuffer;
        use crate::workers::worker::Worker;
        use std::time::Instant;

        let mut state = State::default();
        for index in 0..64 {
            let mut track = Track::new(format!("track-{index}"), 1, 1, 0, 0, 64, 48_000.0);
            let mut clip = AudioClip::new("clip".into(), 0, 64);
            clip.fade_enabled = false;
            track.audio.push_clip(clip);
            track.rt.audio_clip_cache.insert(
                "clip".into(),
                Arc::new(AudioClipBuffer::Buffered {
                    channels: 1,
                    samples: vec![0.25; 64],
                }),
            );
            state.tracks.insert(track.name.clone(), Arc::new(track));
        }
        let state = state.snapshot();
        let target = state.tracks["track-0"].clone();
        let collector = basedrop::Collector::new();
        let plan = RenderPlan::compile(&state, &[], &[], 64);
        let selected = plan.nodes_for_track_output(&target);
        let all: Vec<_> = (0..plan.nodes.len() as u32).collect();
        assert_eq!(selected.len() * 64, all.len());
        let plan = Arc::new(basedrop::Owned::new(&collector.handle(), plan));
        let mut outputs = Vec::new();
        for nodes in [&all, &selected] {
            let start = Instant::now();
            for _ in 0..128 {
                for &node in nodes {
                    Worker::process_node_job_result(
                        0,
                        NodeJob {
                            epoch: 0,
                            plan: plan.clone(),
                            node,
                        },
                    );
                }
            }
            eprintln!(
                "offline render: {} nodes/block, 128 blocks in {:?}",
                nodes.len(),
                start.elapsed()
            );
            outputs.push(target.lock().last_audio_outputs().to_vec());
        }
        assert!(outputs[0][0].iter().any(|&sample| sample != 0.0));
        assert_eq!(outputs[0], outputs[1]);
    }

    #[test]
    fn clip_playback_audible_with_input_monitor_off() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        let mut clip = AudioClip::new("clip".to_string(), 0, 4);
        clip.fade_enabled = false;
        track.audio.push_clip(clip);
        track.rt.audio_clip_cache.insert(
            "clip".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.8, 0.0, 0.0, 0.0],
            }),
        );

        track.process();
        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.8);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn clip_direct_graph_accepts_capitalized_audio_kind() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        let mut clip = AudioClip::new("clip".to_string(), 0, 4);
        clip.fade_enabled = false;
        clip.plugin_graph_json = Some(serde_json::json!({
            "plugins": [],
            "connections": [{
                "from_node": "TrackInput",
                "from_port": 0,
                "to_node": "TrackOutput",
                "to_port": 0,
                "kind": "Audio"
            }]
        }));
        track.audio.push_clip(clip);
        track.rt.audio_clip_cache.insert(
            "clip".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.8, 0.0, 0.0, 0.0],
            }),
        );

        track.process();

        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.8);
    }

    #[test]
    fn record_tap_captures_live_input_with_disk_monitor_on_and_input_monitor_off() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.armed.store(true, Ordering::Relaxed);
        track.rt.record_tap_enabled = true;
        let input = [0.5, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];

        track.process_with_audio_input_blocks(&[&input]);

        assert_eq!(track.rt.record_tap_outs[0][0], 0.5);
        assert_eq!(track.rt.record_tap_outs[0][1], -0.25);
    }

    #[test]
    fn record_tap_falls_back_to_direct_input_when_no_internal_route_exists() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.armed.store(true, Ordering::Relaxed);
        track.rt.record_tap_enabled = true;
        track.clear_default_passthrough();
        let input = [0.25, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];

        track.process_with_audio_input_blocks(&[&input]);

        assert_eq!(track.rt.record_tap_outs[0][0], 0.25);
        assert_eq!(track.rt.record_tap_outs[0][1], -0.5);
    }

    #[test]
    fn clip_playback_respects_clip_playback_enabled_flag() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = false;
        let mut clip = AudioClip::new("clip".to_string(), 0, 4);
        clip.fade_enabled = false;
        track.audio.push_clip(clip);
        track.rt.audio_clip_cache.insert(
            "clip".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.8, 0.0, 0.0, 0.0],
            }),
        );

        track.process();
        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.0);

        track.rt.clip_playback_enabled = true;
        track.process();
        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.8);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn disconnecting_one_stereo_internal_channel_mutes_only_that_channel() {
        let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 8, 48_000.0);
        let left = [0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let right = [0.75, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        track.set_input_monitor(vec![true; 2]);
        track.set_disk_monitor(vec![false; 2]);

        track.process_with_audio_input_blocks(&[&left, &right]);
        let out_l = track.last_audio_outputs()[0].clone();
        let out_r = track.last_audio_outputs()[1].clone();
        assert_eq!(out_l[0], 0.25);
        assert_eq!(out_r[0], 0.75);

        track
            .disconnect_plugin_audio(
                PluginGraphNode::TrackInput,
                1,
                PluginGraphNode::TrackOutput,
                1,
            )
            .unwrap();
        track.process_with_audio_input_blocks(&[&left, &right]);
        let out_l = track.last_audio_outputs()[0].clone();
        let out_r = track.last_audio_outputs()[1].clone();
        assert_eq!(out_l[0], 0.25);
        assert_eq!(out_r[0], 0.0);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn direct_clip_graph_passthrough_is_audible_with_input_monitor_off() {
        let graph = serde_json::json!({
            "plugins": [],
            "connections": [
                {
                    "from_node": {"type":"track_input"},
                    "from_port": 0,
                    "to_node": {"type":"track_output"},
                    "to_port": 0,
                    "kind": "audio"
                }
            ]
        });
        let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
        assert_eq!(outputs, vec![vec![0.5, -0.25]]);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn direct_clip_graph_accepts_legacy_string_track_nodes() {
        let graph = serde_json::json!({
            "plugins": [],
            "connections": [
                {
                    "from_node": "TrackInput",
                    "from_port": 0,
                    "to_node": "TrackOutput",
                    "to_port": 0,
                    "kind": "Audio"
                }
            ]
        });
        let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
        assert_eq!(outputs, vec![vec![0.5, -0.25]]);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn direct_clip_graph_empty_connections_produces_silence() {
        let graph = serde_json::json!({
            "plugins": [],
            "connections": []
        });
        let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
        assert_eq!(outputs, vec![vec![0.0, 0.0]]);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn direct_clip_graph_respects_connection_port_fields_for_stereo() {
        let graph = serde_json::json!({
            "plugins": [],
            "connections": [
                {
                    "from_node": {"type":"track_input"},
                    "from_port": 0,
                    "to_node": {"type":"track_output"},
                    "to_port": 0,
                    "kind": "audio"
                },
                {
                    "from_node": {"type":"track_input"},
                    "from_port": 1,
                    "to_node": {"type":"track_output"},
                    "to_port": 1,
                    "kind": "audio"
                }
            ]
        });
        let outputs =
            Track::process_direct_clip_graph(&graph, &[vec![0.25, 0.0], vec![0.75, 0.0]], 2);
        assert_eq!(outputs, vec![vec![0.25, 0.0], vec![0.75, 0.0]]);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn direct_clip_graph_ignores_non_audio_and_non_track_io_connections() {
        let graph = serde_json::json!({
            "plugins": [],
            "connections": [
                {
                    "from_node": {"type":"track_input"},
                    "from_port": 0,
                    "to_node": {"type":"track_output"},
                    "to_port": 0,
                    "kind": "midi"
                },
                {
                    "from_node": {"type":"plugin", "plugin_index": 0},
                    "from_port": 0,
                    "to_node": {"type":"track_output"},
                    "to_port": 0,
                    "kind": "audio"
                }
            ]
        });
        let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
        assert_eq!(outputs, vec![vec![0.0, 0.0]]);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn clip_graph_uses_plugin_runtime_only_when_plugins_are_present() {
        let no_plugins = serde_json::json!({
            "plugins": [],
            "connections": []
        });
        let with_plugin = serde_json::json!({
            "plugins": [
                {"format":"LV2","uri":"http://example.test/plugin"}
            ],
            "connections": []
        });

        assert!(!Track::clip_graph_uses_plugin_runtime(&no_plugins));
        assert!(Track::clip_graph_uses_plugin_runtime(&with_plugin));
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn clip_plugin_runtime_key_changes_when_graph_changes() {
        let mut clip = crate::audio::clip::AudioClip::new("clip.wav".to_string(), 0, 128);
        clip.plugin_graph_json = Some(serde_json::json!({
            "plugins": [],
            "connections": [
                {
                    "from_node": {"type":"track_input"},
                    "from_port": 0,
                    "to_node": {"type":"track_output"},
                    "to_port": 0,
                    "kind": "audio"
                }
            ]
        }));
        let key_before = Track::clip_plugin_runtime_key(&clip, 2, 2);

        clip.plugin_graph_json = Some(serde_json::json!({
            "plugins": [],
            "connections": []
        }));
        let key_after = Track::clip_plugin_runtime_key(&clip, 2, 2);

        assert_ne!(key_before, key_after);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn clip_plugin_runtime_key_changes_when_channel_shape_changes() {
        let mut clip = crate::audio::clip::AudioClip::new("clip.wav".to_string(), 0, 128);
        clip.plugin_graph_json = Some(serde_json::json!({
            "plugins": [],
            "connections": []
        }));

        let stereo_key = Track::clip_plugin_runtime_key(&clip, 2, 2);
        let mono_key = Track::clip_plugin_runtime_key(&clip, 1, 1);

        assert_ne!(stereo_key, mono_key);
    }

    #[test]
    fn transport_timing_and_loop_config_clamp_invalid_values() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);

        track.set_transport_timing(0.0, 0, 0);
        assert_eq!(track.rt.tempo_bpm, 1.0);
        assert_eq!(track.rt.tsig_num, 1);
        assert_eq!(track.rt.tsig_denom, 1);

        track.set_loop_config(true, Some((128, 256)));
        assert!(track.rt.loop_enabled);
        assert_eq!(track.rt.loop_range_samples, Some((128, 256)));
    }

    #[test]
    fn metronome_synthesis_reaches_track_output_port() {
        let mut track = Track::new("metronome".to_string(), 0, 1, 0, 0, 512, 48_000.0);
        track.set_metronome_enabled(true);
        track.set_transport_timing(120.0, 4, 4);
        track.set_clip_playback_enabled(true);
        track.rt.transport_sample = 0;
        let (source, _) = track.ensure_metronome_source(512);
        assert!(source.is_some());

        // Mirror the worker's Track-task seeding: `sources` holds only the
        // audio-input placeholders (none here) — the metronome side-output is
        // passed separately.
        let mut side = vec![0.0_f32; 512];
        let mut out = vec![0.0_f32; 512];
        let mut inputs: Vec<&mut [f32]> = Vec::new();
        let mut outputs: Vec<&mut [f32]> = vec![&mut out];
        let mut sources: Vec<(usize, &[f32], usize)> = Vec::new();
        track.process_render_block_with_audio_buffers_and_metronome(
            &mut inputs,
            &mut outputs,
            &mut sources,
            Some(&mut side),
        );

        let side_peak = side.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
        let out_peak = out.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
        assert!(side_peak > 0.0, "metronome side buffer is silent");
        assert!(out_peak > 0.0, "metronome output port is silent");
    }

    #[test]
    fn cycle_segments_wrap_across_loop_boundary() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.rt.transport_sample = 14;
        track.rt.loop_enabled = true;
        track.rt.loop_range_samples = Some((10, 16));

        let segments = track.cycle_segments(6);
        assert_eq!(segments, vec![(14, 16, 0), (10, 14, 2)]);
    }

    #[test]
    fn offline_bounce_restores_transport_and_monitor_state() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.rt.transport_sample = 123;
        track.set_disk_monitor(vec![false]);
        track.set_input_monitor(vec![true]);
        track.rt.clip_playback_enabled = false;
        track.set_output_enabled(false);
        track.rt.loop_enabled = true;
        track.rt.loop_range_samples = Some((32, 64));
        track.armed.store(true, Ordering::Relaxed);
        track.rt.pending_hw_midi_out_events.push(HwMidiOutEvent {
            port: 0,
            event: crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100]),
        });

        let (channels, rendered) = track.offline_bounce_interleaved(0, 4);
        assert_eq!(channels, 1);
        assert_eq!(rendered.len(), 4);

        assert_eq!(track.rt.transport_sample, 123);
        assert!(!track.disk_monitor().first().copied().unwrap_or(false));
        assert!(track.input_monitor().first().copied().unwrap_or(false));
        assert!(!track.rt.clip_playback_enabled);
        assert!(!track.output_enabled());
        assert!(track.rt.loop_enabled);
        assert_eq!(track.rt.loop_range_samples, Some((32, 64)));
        assert!(track.armed());
        assert_eq!(track.rt.pending_hw_midi_out_events.len(), 1);
    }

    #[test]
    fn midi_only_track_clip_playback_generates_hw_midi_events() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            8,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100])]),
        );

        track.process();

        assert_eq!(track.rt.pending_hw_midi_out_events.len(), 2);
        assert_eq!(track.rt.pending_hw_midi_out_events[0].port, 0);
        assert_eq!(
            track.rt.pending_hw_midi_out_events[0].event,
            crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100])
        );
        assert_eq!(
            track.rt.pending_hw_midi_out_events[1].event,
            crate::midi::io::MidiEvent::new(7, vec![0x80, 60, 64])
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Timestretch DSP interpretation exceeds one minute")]
    fn audio_groove_renders_buffered_clip() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 256, 48_000.0);
        let samples = (0..24_000)
            .map(|index| (index as f32 * 0.01).sin())
            .collect();
        track.insert_audio_clip_buffer_for_test(
            "clip.wav",
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples,
            }),
        );
        let mut clip = AudioClip::new("clip.wav".to_string(), 0, 12_000);
        clip.id = "grooved".to_string();
        clip.fade_enabled = false;
        clip.groove = Some(crate::groove::GrooveSettings::default());
        let mut out = Vec::new();
        #[cfg(feature = "plugins")]
        let mut active_clip_plugin_keys = std::collections::HashSet::new();

        track
            .render_audio_clip_segment(
                &clip,
                0,
                0,
                256,
                #[cfg(feature = "plugins")]
                &mut active_clip_plugin_keys,
                &mut out,
            )
            .expect("first grooved block");
        track
            .render_audio_clip_segment(
                &clip,
                0,
                256,
                256,
                #[cfg(feature = "plugins")]
                &mut active_clip_plugin_keys,
                &mut out,
            )
            .expect("second grooved block");

        assert_eq!(out.len(), 1);
        assert_eq!(out[0].len(), 256);
        assert!(out[0].iter().all(|sample| sample.is_finite()));
        assert!(out[0].iter().any(|sample| sample.abs() > f32::EPSILON));
    }

    #[test]
    fn midi_groove_delays_events_into_later_render_blocks() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 1024, 48_000.0);
        track.set_disk_monitor(vec![true]);
        let mut clip = crate::midi::clip::MIDIClip::new("clip.mid".to_string(), 0, 12_000);
        clip.id = "grooved".to_string();
        clip.groove = Some(crate::groove::GrooveSettings {
            template: Some(Box::new(crate::groove::GrooveTemplate {
                name: "Test".to_string(),
                length_beats: 1.0,
                notes: [0.0, 0.36, 0.5, 0.75]
                    .into_iter()
                    .map(|time_beats| crate::groove::GrooveNote {
                        time_beats,
                        velocity: 100.0,
                    })
                    .collect(),
            })),
            ..crate::groove::GrooveSettings::default()
        });
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![
                (6_000, vec![0x90, 60, 100]),
                (6_100, vec![0x80, 60, 64]),
            ]),
        );
        let mut events = vec![Vec::new()];

        track.collect_midi_clip_events_recursive(&clip, 0, &mut events, 1024, &[(8_192, 9_216, 0)]);

        assert_eq!(events[0].len(), 2);
        assert_eq!(events[0][0].frame, 448);
        assert_eq!(events[0][1].frame, 504);
    }

    #[test]
    fn midi_clip_emits_note_off_at_exact_clip_end() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            8,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100]), (8, vec![0x80, 60, 64])]),
        );

        track.process();

        assert_eq!(track.rt.pending_hw_midi_out_events.len(), 2);
        assert_eq!(
            track.rt.pending_hw_midi_out_events[0].event,
            crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100])
        );
        assert_eq!(
            track.rt.pending_hw_midi_out_events[1].event,
            crate::midi::io::MidiEvent::new(7, vec![0x80, 60, 64])
        );
    }

    #[test]
    fn midi_clip_emits_note_off_at_exact_loop_end() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.rt.loop_enabled = true;
        track.rt.loop_range_samples = Some((0, 8));
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            8,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100]), (8, vec![0x80, 60, 64])]),
        );

        track.process();

        assert_eq!(track.rt.pending_hw_midi_out_events.len(), 2);
        assert_eq!(
            track.rt.pending_hw_midi_out_events[0].event,
            crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100])
        );
        assert_eq!(
            track.rt.pending_hw_midi_out_events[1].event,
            crate::midi::io::MidiEvent::new(7, vec![0x80, 60, 64])
        );
    }

    #[test]
    fn midi_clip_orders_loop_boundary_note_off_before_next_note_on() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 4, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.rt.transport_sample = 6;
        track.rt.loop_enabled = true;
        track.rt.loop_range_samples = Some((0, 8));
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            8,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100]), (8, vec![0x80, 60, 64])]),
        );

        track.process();

        assert_eq!(track.rt.pending_hw_midi_out_events.len(), 2);
        assert_eq!(
            track.rt.pending_hw_midi_out_events[0].event,
            crate::midi::io::MidiEvent::new(2, vec![0x80, 60, 64])
        );
        assert_eq!(
            track.rt.pending_hw_midi_out_events[1].event,
            crate::midi::io::MidiEvent::new(2, vec![0x90, 60, 100])
        );
    }

    #[test]
    fn midi_clip_sends_note_off_at_clip_end_when_source_note_ends_later() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            8,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100]), (12, vec![0x80, 60, 64])]),
        );

        track.process();

        assert_eq!(track.rt.pending_hw_midi_out_events.len(), 2);
        assert_eq!(
            track.rt.pending_hw_midi_out_events[0].event,
            crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100])
        );
        assert_eq!(
            track.rt.pending_hw_midi_out_events[1].event,
            crate::midi::io::MidiEvent::new(7, vec![0x80, 60, 64])
        );
    }

    #[test]
    fn midi_clip_orders_synthetic_loop_note_off_before_next_note_on() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 4, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.rt.transport_sample = 6;
        track.rt.loop_enabled = true;
        track.rt.loop_range_samples = Some((0, 8));
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            8,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100]), (12, vec![0x80, 60, 64])]),
        );

        track.process();

        assert_eq!(track.rt.pending_hw_midi_out_events.len(), 2);
        assert_eq!(
            track.rt.pending_hw_midi_out_events[0].event,
            crate::midi::io::MidiEvent::new(2, vec![0x80, 60, 64])
        );
        assert_eq!(
            track.rt.pending_hw_midi_out_events[1].event,
            crate::midi::io::MidiEvent::new(2, vec![0x90, 60, 100])
        );
    }

    #[test]
    fn midi_clip_sends_note_off_at_transport_loop_end_before_clip_end() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 4, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.rt.transport_sample = 6;
        track.rt.loop_enabled = true;
        track.rt.loop_range_samples = Some((0, 8));
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            16,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100]), (12, vec![0x80, 60, 64])]),
        );

        track.process();

        assert_eq!(track.rt.pending_hw_midi_out_events.len(), 2);
        assert_eq!(
            track.rt.pending_hw_midi_out_events[0].event,
            crate::midi::io::MidiEvent::new(2, vec![0x80, 60, 64])
        );
        assert_eq!(
            track.rt.pending_hw_midi_out_events[1].event,
            crate::midi::io::MidiEvent::new(2, vec![0x90, 60, 100])
        );
    }

    #[test]
    fn midi_clip_sends_note_off_when_cycle_ends_at_transport_loop_end() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 4, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.rt.transport_sample = 4;
        track.rt.loop_enabled = true;
        track.rt.loop_range_samples = Some((0, 8));
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            16,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100]), (12, vec![0x80, 60, 64])]),
        );

        track.process();

        assert_eq!(track.rt.pending_hw_midi_out_events.len(), 1);
        assert_eq!(
            track.rt.pending_hw_midi_out_events[0].event,
            crate::midi::io::MidiEvent::new(3, vec![0x80, 60, 64])
        );
    }

    #[test]
    fn midi_clip_with_mpe_allocates_note_to_member_channel() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.set_mpe_zone(0, 2);
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            8,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100])]),
        );

        track.process();

        assert!(
            track
                .rt
                .pending_hw_midi_out_events
                .iter()
                .any(|e| e.event.data == vec![0x91, 60, 100])
        );
    }

    #[test]
    fn midi_clip_with_mpe_matches_note_off_to_allocated_member_channel() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.set_mpe_zone(0, 2);
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            8,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100]), (4, vec![0x80, 60, 64])]),
        );

        track.process();

        assert!(
            track
                .rt
                .pending_hw_midi_out_events
                .iter()
                .any(|e| e.event.data == vec![0x91, 60, 100])
        );
        assert!(
            track
                .rt
                .pending_hw_midi_out_events
                .iter()
                .any(|e| e.event.data == vec![0x81, 60, 64])
        );
    }

    #[test]
    fn hardware_input_queue_delivers_to_one_lane_once() {
        let mut track = Track::new("synth".into(), 0, 0, 2, 2, 512, 48_000.0);
        track.set_midi_input_monitor(vec![true, true]);
        let note = crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100]);
        track
            .hardware_midi_input()
            .push((1, std::time::Instant::now(), note.clone()))
            .unwrap();
        let lanes = track.collect_track_input_midi_events();
        assert!(lanes[0].is_empty());
        assert_eq!(lanes[1].len(), 1);
        assert_eq!(lanes[1][0].data, note.data);
        assert!(lanes[1][0].frame < 512);
        assert!(
            track
                .collect_track_input_midi_events()
                .iter()
                .all(Vec::is_empty)
        );
    }

    #[test]
    fn midi_lane_channel_filters_monitored_input() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_midi_input_monitor(vec![true]);
        track.set_midi_lane_channel(0, Some(1));
        track.push_hw_midi_events_to_port(
            0,
            &[
                crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100]),
                crate::midi::io::MidiEvent::new(1, vec![0x91, 61, 101]),
                crate::midi::io::MidiEvent::new(2, vec![0xF8]),
            ],
        );

        let events = track.collect_track_input_midi_events();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].len(), 2);
        assert_eq!(
            events[0][0],
            crate::midi::io::MidiEvent::new(1, vec![0x91, 61, 101])
        );
        assert_eq!(events[0][1], crate::midi::io::MidiEvent::new(2, vec![0xF8]));
        assert_eq!(track.rt.record_tap_midi_in.len(), 3);
    }

    #[test]
    fn midi_lane_channel_omni_does_not_filter_input() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_midi_input_monitor(vec![true]);
        track.set_midi_lane_channel(0, None);
        track.push_hw_midi_events_to_port(
            0,
            &[
                crate::midi::io::MidiEvent::new(0, vec![0x90, 60, 100]),
                crate::midi::io::MidiEvent::new(1, vec![0x91, 61, 101]),
            ],
        );

        let events = track.collect_track_input_midi_events();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].len(), 2);
    }

    #[test]
    fn grouped_audio_playback_sums_child_buffers() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);

        let mut active_child = AudioClip::new("active".to_string(), 0, 4);
        active_child.fade_enabled = false;
        let mut muted_child = AudioClip::new("muted".to_string(), 0, 4);
        muted_child.fade_enabled = false;
        muted_child.muted = true;

        let mut group = AudioClip::new("group".to_string(), 0, 4);
        group.fade_enabled = false;
        group.grouped_clips = vec![active_child, muted_child];
        track.audio.push_clip(group);
        track.rt.audio_clip_cache.insert(
            "active".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.6, 0.0, 0.0, 0.0],
            }),
        );
        track.rt.audio_clip_cache.insert(
            "muted".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.9, 0.0, 0.0, 0.0],
            }),
        );

        track.process();

        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 1.5);
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn direct_clip_graph_ignores_malformed_track_nodes() {
        let graph = serde_json::json!({
            "plugins": [],
            "connections": [
                {
                    "from_node": {"type":"track_input"},
                    "from_port": 0,
                    "to_node": {"type":"unknown"},
                    "to_port": 0,
                    "kind": "audio"
                }
            ]
        });
        let outputs = Track::process_direct_clip_graph(&graph, &[vec![0.5, -0.25]], 2);
        assert_eq!(outputs, vec![vec![0.0, 0.0]]);
    }

    #[test]
    fn connectable_connections_reports_default_audio_passthrough() {
        let track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        let connections = track.connectable_connections();

        assert!(connections.iter().any(|c| {
            c.kind == Kind::Audio
                && c.from == crate::connectable::ConnectableRef::TrackInput
                && c.from_port == 0
                && c.to == crate::connectable::ConnectableRef::TrackOutput
                && c.to_port == 0
        }));
    }

    #[test]
    fn connectable_connections_reports_child_to_folder_output() {
        let mut folder = Track::new_folder("Folder".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        let child = Arc::new(Track::new("Child".to_string(), 1, 1, 0, 0, 8, 48_000.0));
        {
            let child_lock = child.lock();
            AudioIO::connect(&child_lock.audio.outs[0], &folder.audio.outs[0]);
        }
        folder.child_tracks.push(child);

        let connections = folder.connectable_connections();
        assert!(connections.iter().any(|c| {
            c.kind == Kind::Audio
                && c.from == crate::connectable::ConnectableRef::ChildTrack("Child".to_string())
                && c.from_port == 0
                && c.to == crate::connectable::ConnectableRef::TrackOutput
                && c.to_port == 0
        }));
    }

    #[test]
    fn connect_audio_connectable_links_child_output_to_track_input() {
        let mut track = Track::new("Parent".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.clear_default_passthrough();
        let child = Arc::new(Track::new("Child".to_string(), 1, 1, 0, 0, 8, 48_000.0));
        track.child_tracks.push(child);

        track
            .connect_audio_connectable(
                crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
                0,
                crate::connectable::ConnectableRef::TrackInput,
                0,
            )
            .unwrap();

        let child_out = track.child_tracks[0].lock().audio.outs[0].clone();
        assert!(
            track.audio.ins[0]
                .connections()
                .iter()
                .any(|c| Arc::ptr_eq(c, &child_out))
        );
    }

    #[test]
    fn connect_midi_connectable_links_child_output_to_track_input() {
        let mut track = Track::new("Parent".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.clear_default_passthrough();
        let child = Arc::new(Track::new("Child".to_string(), 0, 0, 1, 1, 8, 48_000.0));
        track.child_tracks.push(child);

        track
            .connect_midi_connectable(
                crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
                0,
                crate::connectable::ConnectableRef::TrackInput,
                0,
            )
            .unwrap();

        let child_out = track.child_tracks[0].lock().midi.outs[0].clone();
        assert!(
            track.midi.ins[0]
                .sources()
                .iter()
                .any(|s| Arc::ptr_eq(s, &child_out))
        );
    }

    #[test]
    fn connect_audio_connectable_links_track_input_to_child_input() {
        let mut track = Track::new_folder("Parent".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        let child = Arc::new(Track::new("Child".to_string(), 1, 1, 0, 0, 8, 48_000.0));
        track.child_tracks.push(child);

        track
            .connect_audio_connectable(
                crate::connectable::ConnectableRef::TrackInput,
                0,
                crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
                0,
            )
            .unwrap();

        let parent_in = track.audio.ins[0].clone();
        assert!(
            track.child_tracks[0].lock().audio.ins[0]
                .connections()
                .iter()
                .any(|c| Arc::ptr_eq(c, &parent_in))
        );
    }

    #[test]
    fn connect_midi_connectable_links_track_input_to_child_input() {
        let mut track = Track::new_folder("Parent".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        let child = Arc::new(Track::new("Child".to_string(), 0, 0, 1, 1, 8, 48_000.0));
        track.child_tracks.push(child);

        track
            .connect_midi_connectable(
                crate::connectable::ConnectableRef::TrackInput,
                0,
                crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
                0,
            )
            .unwrap();

        let parent_in = track.midi.ins[0].clone();
        assert!(
            track.child_tracks[0].lock().midi.ins[0]
                .sources()
                .iter()
                .any(|s| Arc::ptr_eq(s, &parent_in))
        );
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn connect_audio_connectable_rejects_track_input_as_source() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        let err = track
            .connect_audio_connectable(
                crate::connectable::ConnectableRef::TrackInput,
                0,
                crate::connectable::ConnectableRef::ClapPlugin(0),
                0,
            )
            .unwrap_err();
        assert!(err.contains("cannot be used as an audio source"));
    }

    #[test]
    fn disconnect_audio_connectable_allows_track_input_source() {
        let mut track = Track::new("Parent".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        let child = Arc::new(Track::new("Child".to_string(), 1, 1, 0, 0, 8, 48_000.0));
        {
            let child_lock = child.lock();
            AudioIO::connect(&track.audio.ins[0], &child_lock.audio.ins[0]);
        }
        track.child_tracks.push(child);

        track
            .disconnect_audio_connectable(
                crate::connectable::ConnectableRef::TrackInput,
                0,
                crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
                0,
            )
            .unwrap();

        assert!(
            track.child_tracks[0].lock().audio.ins[0]
                .connections()
                .is_empty()
        );
    }

    #[test]
    fn connect_audio_connectable_recreates_default_track_passthrough() {
        let mut track = Track::new("Parent".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.clear_default_passthrough();

        track
            .connect_audio_connectable(
                crate::connectable::ConnectableRef::TrackInput,
                0,
                crate::connectable::ConnectableRef::TrackOutput,
                0,
            )
            .unwrap();

        assert!(
            track.audio.outs[0]
                .connections()
                .iter()
                .any(|c| Arc::ptr_eq(c, &track.audio.ins[0]))
        );
        assert!(
            track.audio.ins[0]
                .connections()
                .iter()
                .all(|c| !Arc::ptr_eq(c, &track.audio.outs[0]))
        );
    }

    #[test]
    fn disconnect_midi_connectable_allows_track_input_source() {
        let mut track = Track::new("Parent".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        let child = Arc::new(Track::new("Child".to_string(), 0, 0, 1, 1, 8, 48_000.0));
        {
            let child_lock = child.lock();
            MIDIIO::connect(&track.midi.ins[0], &child_lock.midi.ins[0]);
        }
        track.child_tracks.push(child);

        track
            .disconnect_midi_connectable(
                crate::connectable::ConnectableRef::TrackInput,
                0,
                crate::connectable::ConnectableRef::ChildTrack("Child".to_string()),
                0,
            )
            .unwrap();

        assert!(
            track.child_tracks[0].lock().midi.ins[0]
                .sources()
                .is_empty()
        );
    }

    #[test]
    fn connect_midi_connectable_recreates_default_track_passthrough() {
        let mut track = Track::new("Parent".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.clear_default_passthrough();

        track
            .connect_midi_connectable(
                crate::connectable::ConnectableRef::TrackInput,
                0,
                crate::connectable::ConnectableRef::TrackOutput,
                0,
            )
            .unwrap();

        assert!(
            track.midi.outs[0]
                .sources()
                .iter()
                .any(|s| Arc::ptr_eq(s, &track.midi.ins[0]))
        );
    }

    #[test]
    fn folder_track_cannot_become_master() {
        let track = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        assert!(!track.is_master());

        track.toggle_master();
        assert!(!track.is_master());

        track.set_master(true);
        assert!(!track.is_master());
    }

    #[test]
    fn master_track_can_be_unmastered_even_when_folder() {
        let track = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        track.is_master.store(true, Ordering::Relaxed);

        track.toggle_master();
        assert!(!track.is_master());

        track.set_master(true);
        assert!(!track.is_master());
    }

    #[test]
    fn child_track_cannot_become_master() {
        let mut track = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        track.parent_track = Some("folder".to_string());
        assert!(!track.is_master());

        track.toggle_master();
        assert!(!track.is_master());

        track.set_master(true);
        assert!(!track.is_master());
    }

    #[test]
    fn master_track_can_be_unmastered_even_when_child() {
        let mut track = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        track.parent_track = Some("folder".to_string());
        track.is_master.store(true, Ordering::Relaxed);

        track.toggle_master();
        assert!(!track.is_master());

        track.set_master(true);
        assert!(!track.is_master());
    }

    #[test]
    fn normal_track_can_be_toggled_master() {
        let track = Track::new("t".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        assert!(!track.is_master());

        track.toggle_master();
        assert!(track.is_master());

        track.toggle_master();
        assert!(!track.is_master());
    }

    #[test]
    fn quantize_sample_to_boundary_beat() {
        let sample_rate = 48_000.0;
        let bpm = 120.0;
        // One quarter note at 120 BPM, 48 kHz = 24000 samples.
        assert_eq!(
            Track::quantize_sample_to_boundary(
                100,
                crate::message::LaunchQuantization::Beat,
                bpm,
                4,
                4,
                sample_rate
            ),
            24_000
        );
    }

    #[test]
    fn quantize_sample_to_boundary_bar() {
        let sample_rate = 48_000.0;
        let bpm = 120.0;
        // One bar (4 beats) = 96000 samples.
        assert_eq!(
            Track::quantize_sample_to_boundary(
                100,
                crate::message::LaunchQuantization::Bar,
                bpm,
                4,
                4,
                sample_rate
            ),
            96_000
        );
    }

    #[test]
    fn quantize_sample_to_boundary_two_bars() {
        let sample_rate = 48_000.0;
        let bpm = 120.0;
        // Two bars = 192000 samples.
        assert_eq!(
            Track::quantize_sample_to_boundary(
                100,
                crate::message::LaunchQuantization::TwoBars,
                bpm,
                4,
                4,
                sample_rate
            ),
            192_000
        );
    }

    #[test]
    fn quantize_sample_to_boundary_none_returns_input() {
        let sample_rate = 48_000.0;
        let bpm = 120.0;
        assert_eq!(
            Track::quantize_sample_to_boundary(
                12345,
                crate::message::LaunchQuantization::None,
                bpm,
                4,
                4,
                sample_rate
            ),
            12345
        );
    }

    #[test]
    fn quantize_sample_to_boundary_uses_min_bpm_when_zero() {
        // Zero BPM is clamped to 1.0 inside the function, so one beat at 48 kHz
        // becomes 2_880_000 samples and sample 100 rounds up to that boundary.
        assert_eq!(
            Track::quantize_sample_to_boundary(
                100,
                crate::message::LaunchQuantization::Beat,
                0.0,
                4,
                4,
                48_000.0
            ),
            2_880_000
        );
    }

    #[test]
    fn session_audio_launch_plays_referenced_clip() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        // Place the arrangement clip far after the current transport so only the
        // session playback path contributes audio.
        let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1004);
        clip.id = "clip-1".to_string();
        clip.fade_enabled = false;
        track.audio.push_clip(clip);

        track.rt.audio_clip_cache.insert(
            "session_clip".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.8, 0.0, 0.0, 0.0],
            }),
        );

        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "clip-1".to_string(),
            kind: Kind::Audio,
            launch_at_sample: 0,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        track.process();

        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.8);
    }

    #[test]
    fn session_audio_stop_at_boundary_halts_playback() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1016);
        clip.id = "clip-1".to_string();
        clip.fade_enabled = false;
        track.audio.push_clip(clip);

        track.rt.audio_clip_cache.insert(
            "session_clip".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.5; 16],
            }),
        );

        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "clip-1".to_string(),
            kind: Kind::Audio,
            launch_at_sample: 0,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        track.process();
        assert_eq!(track.rt.playing_session_clips.len(), 1);
        assert_eq!(track.rt.playing_session_clips[0].play_position_samples, 8);

        track.rt.transport_sample = 8;
        track.schedule_session_stop(0, 8);
        track.process();

        assert!(track.rt.playing_session_clips.is_empty());
    }

    #[test]
    fn session_audio_loop_repeats_clip_content() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1004);
        clip.id = "clip-1".to_string();
        clip.fade_enabled = false;
        track.audio.push_clip(clip);

        track.rt.audio_clip_cache.insert(
            "session_clip".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.1, 0.2, 0.3, 0.4],
            }),
        );

        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "clip-1".to_string(),
            kind: Kind::Audio,
            launch_at_sample: 0,
            loop_enabled: true,
            loop_start_samples: 0,
            loop_end_samples: 4,
        });

        track.process();

        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.1);
        assert_eq!(out[1], 0.2);
        assert_eq!(out[2], 0.3);
        assert_eq!(out[3], 0.4);
        assert_eq!(out[4], 0.1);
        assert_eq!(out[5], 0.2);
        assert_eq!(out[6], 0.3);
        assert_eq!(out[7], 0.4);
    }

    #[test]
    fn session_audio_loop_with_zero_end_loops_full_clip() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1004);
        clip.id = "clip-1".to_string();
        clip.fade_enabled = false;
        track.audio.push_clip(clip);

        track.rt.audio_clip_cache.insert(
            "session_clip".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.1, 0.2, 0.3, 0.4],
            }),
        );

        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "clip-1".to_string(),
            kind: Kind::Audio,
            launch_at_sample: 0,
            loop_enabled: true,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        track.process();

        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.1);
        assert_eq!(out[1], 0.2);
        assert_eq!(out[2], 0.3);
        assert_eq!(out[3], 0.4);
        assert_eq!(out[4], 0.1);
        assert_eq!(out[5], 0.2);
        assert_eq!(out[6], 0.3);
        assert_eq!(out[7], 0.4);
    }

    #[test]
    fn session_multiple_clips_mix_together() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        let mut clip1 = AudioClip::new("clip1".to_string(), 1000, 1004);
        clip1.id = "id1".to_string();
        clip1.fade_enabled = false;
        track.audio.push_clip(clip1);

        let mut clip2 = AudioClip::new("clip2".to_string(), 1000, 1004);
        clip2.id = "id2".to_string();
        clip2.fade_enabled = false;
        track.audio.push_clip(clip2);

        track.rt.audio_clip_cache.insert(
            "clip1".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.5, 0.0, 0.0, 0.0],
            }),
        );
        track.rt.audio_clip_cache.insert(
            "clip2".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.3, 0.0, 0.0, 0.0],
            }),
        );

        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "id1".to_string(),
            kind: Kind::Audio,
            launch_at_sample: 0,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });
        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 1,
            clip_id: "id2".to_string(),
            kind: Kind::Audio,
            launch_at_sample: 0,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        track.process();

        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.8);
    }

    #[test]
    fn session_midi_launch_plays_referenced_clip() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        let mut clip = crate::midi::clip::MIDIClip::new("session_clip".to_string(), 0, 8);
        clip.id = "clip-1".to_string();
        track.midi.push_clip(clip);

        track.rt.midi_clip_cache.insert(
            "session_clip".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100])]),
        );

        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "clip-1".to_string(),
            kind: Kind::MIDI,
            launch_at_sample: 0,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        track.process();

        assert!(
            track
                .rt
                .pending_hw_midi_out_events
                .iter()
                .any(|e| e.event.data == vec![0x90, 60, 100])
        );
    }

    #[test]
    fn session_slots_override_source_groove_independently() {
        let groove = crate::groove::GrooveSettings {
            template: Some(Box::new(crate::groove::GrooveTemplate {
                name: "Test".to_string(),
                length_beats: 1.0,
                notes: [0.0, 0.36, 0.5, 0.75]
                    .into_iter()
                    .map(|time_beats| crate::groove::GrooveNote {
                        time_beats,
                        velocity: 100.0,
                    })
                    .collect(),
            })),
            ..crate::groove::GrooveSettings::default()
        };
        let make_track = |scene_index, play_position_samples, slot_groove| {
            let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 1024, 48_000.0);
            let mut clip = crate::midi::clip::MIDIClip::new("clip.mid".to_string(), 0, 12_000);
            clip.id = "shared-id".to_string();
            clip.groove = Some(groove.clone());
            track.midi.push_clip(clip);
            track.rt.midi_clip_cache.insert(
                "clip.mid".to_string(),
                Arc::new(vec![(6_000, vec![0x90, 60, 100])]),
            );
            let mut slot = super::SessionSlot::new("shared-id".to_string());
            slot.groove = slot_groove;
            track.rt.session_slots.insert(scene_index, slot);
            track
                .rt
                .playing_session_clips
                .push(super::PlayingSessionClip {
                    scene_index,
                    clip_id: "shared-id".to_string(),
                    kind: Kind::MIDI,
                    play_position_samples,
                    elapsed_samples: play_position_samples,
                    loop_enabled: false,
                    loop_start_samples: 0,
                    loop_end_samples: 0,
                    stop_at_sample: None,
                    active_midi_notes: std::collections::HashSet::new(),
                });
            track
        };

        let mut straight = make_track(0, 6_000, None);
        let mut straight_events = vec![Vec::new()];
        straight.mix_session_midi_into_inputs(&mut straight_events, 64);
        assert_eq!(straight_events[0][0].frame, 0);
        assert!(straight.midi.clips()[0].groove.is_some());

        let mut grooved = make_track(1, 8_192, Some(groove.clone()));
        let mut grooved_events = vec![Vec::new()];
        grooved.mix_session_midi_into_inputs(&mut grooved_events, 1024);
        assert_eq!(grooved_events[0][0].frame, 448);
    }

    #[test]
    fn session_midi_stop_emits_note_off_for_active_notes() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        let mut clip = crate::midi::clip::MIDIClip::new("session_clip".to_string(), 0, 16);
        clip.id = "clip-1".to_string();
        track.midi.push_clip(clip);

        track.rt.midi_clip_cache.insert(
            "session_clip".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100])]),
        );

        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "clip-1".to_string(),
            kind: Kind::MIDI,
            launch_at_sample: 0,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        track.process();
        assert!(
            track
                .rt
                .pending_hw_midi_out_events
                .iter()
                .any(|e| e.event.data == vec![0x90, 60, 100])
        );

        track.rt.transport_sample = 8;
        track.schedule_session_stop(0, 8);
        track.process();

        assert!(
            track
                .rt
                .pending_hw_midi_out_events
                .iter()
                .any(|e| e.event.data == vec![0x80, 60, 64])
        );
    }

    #[test]
    fn stop_all_session_clips_immediate_clears_clips_and_flushes_note_offs() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        track
            .rt
            .playing_session_clips
            .push(super::PlayingSessionClip {
                scene_index: 0,
                clip_id: "clip-1".to_string(),
                kind: Kind::MIDI,
                play_position_samples: 4,
                elapsed_samples: 4,
                loop_enabled: false,
                loop_start_samples: 0,
                loop_end_samples: 0,
                stop_at_sample: None,
                active_midi_notes: std::collections::HashSet::from([(0, 60)]),
            });
        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 1,
            clip_id: "clip-2".to_string(),
            kind: Kind::MIDI,
            launch_at_sample: 16,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        track.stop_all_session_clips_immediate();

        assert!(track.rt.playing_session_clips.is_empty());
        assert!(track.rt.pending_session_launches.is_empty());

        // The queued note-off is flushed on the next cycle even though no
        // session clip is active anymore.
        track.process();
        assert!(
            track
                .rt
                .pending_hw_midi_out_events
                .iter()
                .any(|e| e.event.data == vec![0x80, 60, 64])
        );
    }

    #[test]
    fn stop_queues_note_offs_for_arrangement_midi_notes() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;
        track.rt.transport_sample = 8;
        track.midi.push_clip(crate::midi::clip::MIDIClip::new(
            "clip.mid".to_string(),
            0,
            16,
        ));
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![(0, vec![0x90, 60, 100]), (12, vec![0x80, 60, 64])]),
        );

        track.stop_all_session_clips_immediate();

        assert_eq!(track.rt.pending_session_midi_note_offs.len(), 1);
        assert_eq!(
            track.rt.pending_session_midi_note_offs[0].data,
            vec![0x80, 60, 64]
        );
        track.process();
        assert!(
            track
                .rt
                .pending_hw_midi_out_events
                .iter()
                .any(|event| event.event.data == vec![0x80, 60, 64])
        );
    }

    #[test]
    fn session_launch_with_missing_clip_is_ignored() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "missing-id".to_string(),
            kind: Kind::Audio,
            launch_at_sample: 0,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        track.process();

        assert!(track.rt.playing_session_clips.is_empty());
        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.0);
    }

    #[test]
    fn session_launch_same_scene_replaces_playing_clip() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        let mut clip1 = AudioClip::new("clip1".to_string(), 1000, 1008);
        clip1.id = "id1".to_string();
        clip1.fade_enabled = false;
        track.audio.push_clip(clip1);

        let mut clip2 = AudioClip::new("clip2".to_string(), 1000, 1008);
        clip2.id = "id2".to_string();
        clip2.fade_enabled = false;
        track.audio.push_clip(clip2);

        track.rt.audio_clip_cache.insert(
            "clip1".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.1; 8],
            }),
        );
        track.rt.audio_clip_cache.insert(
            "clip2".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.7; 8],
            }),
        );

        track
            .rt
            .playing_session_clips
            .push(super::PlayingSessionClip {
                scene_index: 0,
                clip_id: "id1".to_string(),
                kind: Kind::Audio,
                play_position_samples: 4,
                elapsed_samples: 4,
                loop_enabled: false,
                loop_start_samples: 0,
                loop_end_samples: 0,
                stop_at_sample: None,
                active_midi_notes: std::collections::HashSet::new(),
            });

        track.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "id2".to_string(),
            kind: Kind::Audio,
            launch_at_sample: 0,
            loop_enabled: false,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        track.process();

        assert_eq!(track.rt.playing_session_clips.len(), 1);
        assert_eq!(track.rt.playing_session_clips[0].clip_id, "id2");
        let out = track.last_audio_outputs()[0].clone();
        assert_eq!(out[0], 0.7);
    }

    #[test]
    fn folder_output_passes_child_session_clip_audio() {
        let mut child = Track::new("child".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        child.set_input_monitor(vec![false]);
        child.set_disk_monitor(vec![true]);
        child.rt.clip_playback_enabled = false;
        child.rt.session_clip_playback_enabled = true;

        let mut clip = AudioClip::new("session_clip".to_string(), 1000, 1004);
        clip.id = "clip-1".to_string();
        clip.fade_enabled = false;
        child.audio.push_clip(clip);
        child.rt.audio_clip_cache.insert(
            "session_clip".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.1, 0.2, 0.3, 0.4],
            }),
        );
        child.schedule_session_launch(super::PendingSessionLaunch {
            scene_index: 0,
            clip_id: "clip-1".to_string(),
            kind: Kind::Audio,
            launch_at_sample: 0,
            loop_enabled: true,
            loop_start_samples: 0,
            loop_end_samples: 0,
        });

        child.process();
        assert_eq!(child.last_audio_outputs()[0][0], 0.1);
        let child_source = child.last_audio_outputs()[0].clone();

        let mut folder = Track::new_folder("folder".to_string(), 1, 1, 0, 0, 8, 48_000.0);
        folder.rt.clip_playback_enabled = false;
        folder.rt.session_clip_playback_enabled = true;
        let child_arc = Arc::new(child);
        let child_out_key = {
            let child_lock = child_arc.lock();
            AudioIO::connect(&child_lock.audio.outs[0], &folder.audio.outs[0]);
            Arc::as_ptr(&child_lock.audio.outs[0]) as usize
        };
        folder.child_tracks.push(child_arc);
        let mut folder_output_buffers = [vec![0.0_f32; 8]];
        let mut folder_outputs = folder_output_buffers
            .iter_mut()
            .map(|buffer| buffer.as_mut_slice())
            .collect::<Vec<_>>();
        folder.process_folder_output_with_audio_buffers(
            &mut folder_outputs,
            &[(child_out_key, child_source.as_slice(), 0)],
        );

        let folder_out = folder.last_audio_outputs()[0].clone();
        assert!(
            folder_out.iter().any(|&s| s > 0.0),
            "folder output should carry child session clip audio, got {:?}",
            folder_out
        );
    }

    #[test]
    fn arrangement_audio_clip_stops_at_absolute_end() {
        let mut track = Track::new("t".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        track.set_input_monitor(vec![false]);
        track.set_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        // Engine clips store `end` as an absolute position (start + length).
        // The source is deliberately longer than the clip: playback must
        // stop at the clip end, not run to the end of the file.
        let mut clip = AudioClip::new("clip.wav".to_string(), 1000, 1500);
        clip.fade_enabled = false;
        track.audio.push_clip(clip);
        track.rt.audio_clip_cache.insert(
            "clip.wav".to_string(),
            Arc::new(AudioClipBuffer::Buffered {
                channels: 1,
                samples: vec![0.5; 4096],
            }),
        );

        track.rt.transport_sample = 1200;
        track.process();
        assert!(
            track.last_audio_outputs()[0].iter().any(|&s| s > 0.1),
            "clip audio should sound inside the clip"
        );

        track.rt.transport_sample = 2000;
        track.process();
        assert!(
            track.last_audio_outputs()[0]
                .iter()
                .all(|&s| s.abs() < 1e-6),
            "clip audio must stop at the clip end, not play the whole file"
        );
    }

    #[test]
    fn moved_trimmed_clip_releases_note_before_adjacent_clip_retriggers_it() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 8, 48_000.0);
        track.set_midi_disk_monitor(vec![true]);
        track
            .midi
            .push_clip(MIDIClip::new("next.mid".into(), 4, 16));
        track
            .midi
            .push_clip(MIDIClip::new("moved.mid".into(), 0, 4));
        track
            .rt
            .midi_clip_cache
            .insert("next.mid".into(), Arc::new(vec![(0, vec![0x90, 60, 100])]));
        track.rt.midi_clip_cache.insert(
            "moved.mid".into(),
            Arc::new(vec![
                (0, vec![0x90, 60, 100]),
                (4, vec![0x90, 62, 100]),
                (12, vec![0x80, 60, 64]),
            ]),
        );
        let mut lanes = vec![Vec::new()];
        track.mix_clip_midi_into_inputs(&mut lanes, 8);
        assert_eq!(
            lanes[0],
            [
                MidiEvent::new(0, vec![0x90, 60, 100]),
                MidiEvent::new(4, vec![0x80, 60, 64]),
                MidiEvent::new(4, vec![0x90, 60, 100]),
            ]
        );
    }

    #[test]
    fn arrangement_midi_clip_stops_at_absolute_end() {
        let mut track = Track::new("t".to_string(), 0, 0, 1, 1, 64, 48_000.0);
        track.set_midi_input_monitor(vec![false]);
        track.set_midi_disk_monitor(vec![true]);
        track.rt.clip_playback_enabled = true;

        // Clip [1000, 3000) (end is absolute). One note-on inside the clip
        // and one past the real end but inside the doubly-offset range a
        // length-typed reading of `end` would produce ([1000, 4000)).
        let mut clip = MIDIClip::new("clip.mid".to_string(), 1000, 3000);
        clip.id = "clip-1".to_string();
        track.midi.push_clip(clip);
        track.rt.midi_clip_cache.insert(
            "clip.mid".to_string(),
            Arc::new(vec![
                (200, vec![0x90, 60, 100]),
                (2500, vec![0x90, 62, 100]),
            ]),
        );

        track.rt.transport_sample = 1200;
        track.process();
        let note_ons_at_1200 = track
            .rt
            .pending_hw_midi_out_events
            .iter()
            .filter(|e| e.event.data.starts_with(&[0x90]))
            .count();
        assert_eq!(note_ons_at_1200, 1, "note-on inside the clip fires");

        track.rt.pending_hw_midi_out_events.clear();
        track.rt.transport_sample = 3500;
        track.process();
        assert!(
            track
                .rt
                .pending_hw_midi_out_events
                .iter()
                .all(|e| !e.event.data.starts_with(&[0x90])),
            "no note-on past the clip end"
        );
    }
}
