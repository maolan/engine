use super::*;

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
    pub(super) main: AtomicU64,
    pub(super) session: AtomicU64,
    pub(super) use_session: AtomicBool,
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
pub(super) struct CachedClipPluginKey {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) offset: usize,
    pub(super) input_channel: usize,
    pub(super) reversed: bool,
    pub(super) input_count: usize,
    pub(super) output_count: usize,
    pub(super) graph: Option<serde_json::Value>,
    pub(super) key: Arc<str>,
}

#[cfg(feature = "plugins")]
#[derive(Default)]
pub(crate) struct PluginGraphScratch {
    pub(super) order: Vec<(PluginKind, usize)>,
    pub(super) processed: HashSet<(PluginKind, usize)>,
    pub(super) output_buffers: HashMap<usize, Vec<f32>>,
    pub(super) source_latencies: HashMap<usize, usize>,
    pub(super) output_keys: HashSet<usize>,
    pub(super) ready_outputs: HashSet<usize>,
    pub(super) input_buffers: Vec<Vec<f32>>,
    // Slice lifetimes are unbound only for the current plugin call. Clear
    // these vectors before mutating their backing buffers or output map.
    pub(super) input_slices: Vec<&'static [f32]>,
    pub(super) output_ptrs: Vec<*mut Vec<f32>>,
    pub(super) output_slices: Vec<&'static mut [f32]>,
}

pub struct ClipCache<T> {
    values: Arc<ArcSwap<HashMap<String, Arc<T>>>>,
}

impl<T> Clone for ClipCache<T> {
    fn clone(&self) -> Self {
        Self {
            values: self.values.clone(),
        }
    }
}

impl<T> Default for ClipCache<T> {
    fn default() -> Self {
        Self {
            values: Arc::new(ArcSwap::from_pointee(HashMap::new())),
        }
    }
}

impl<T> ClipCache<T> {
    pub fn get(&self, name: &str) -> Option<Arc<T>> {
        self.values.load().get(name).cloned()
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.values.load().contains_key(name)
    }

    pub fn insert(&self, name: String, value: Arc<T>) {
        self.values.rcu(|current| {
            let mut next = (**current).clone();
            next.insert(name.clone(), value.clone());
            Arc::new(next)
        });
    }

    pub fn remove(&self, name: &str) {
        self.values.rcu(|current| {
            let mut next = (**current).clone();
            next.remove(name);
            Arc::new(next)
        });
    }

    pub fn clear(&self) {
        self.values.store(Arc::new(HashMap::new()));
    }
}

pub struct TrackRt {
    pub echoed_parameter_updates: Vec<crate::message::Action>,
    pub pending_hw_midi_out_events: Vec<HwMidiOutEvent>,
    pub pending_modulator_midi_events: Vec<MidiEvent>,
    pub pending_automation_midi_events: Vec<MidiEvent>,
    pub(super) last_render_block_silent: bool,
    pub process_epoch: usize,
    pub transport_sample: usize,
    pub loop_enabled: bool,
    pub loop_range_samples: Option<(usize, usize)>,
    pub tempo_bpm: f64,
    pub tsig_num: u16,
    pub tsig_denom: u16,
    pub clip_playback_enabled: bool,
    pub(super) session_clip_playback_enabled: bool,
    pub(super) output_meter_linear_cache: Vec<f32>,
    pub(super) meter_peak_hold_linear: Vec<f32>,
    pub(super) last_audio_outputs: Vec<Vec<f32>>,
    pub record_tap_outs: Vec<Vec<f32>>,
    pub record_tap_midi_in: Vec<MidiEvent>,
    pub(super) record_tap_enabled: bool,
    pub(super) audio_clip_cache: ClipCache<AudioClipBuffer>,
    #[cfg(feature = "plugins")]
    pub(super) clip_plugin_tracks: HashMap<String, ClipPluginRuntime>,
    #[cfg(feature = "plugins")]
    pub(super) clip_plugin_runtime_keys: HashMap<String, CachedClipPluginKey>,
    #[cfg(feature = "plugins")]
    pub(super) active_clip_plugin_keys: HashSet<Arc<str>>,
    pub(crate) clip_pitch_shifters: HashMap<String, ClipPitchShifter>,
    pub(crate) clip_groove_shifters: HashMap<String, CachedClipGrooveShifter>,
    pub(super) midi_clip_cache: ClipCache<Vec<(usize, Vec<u8>)>>,
    pub(super) internal_output_routes_cache: Vec<Vec<Arc<AudioIO>>>,
    pub(super) audio_route_cache_dirty: bool,
    pub(super) midi_input_to_out_routes_cache: Vec<Vec<usize>>,
    pub(super) midi_out_external_targets_cache: Vec<Vec<Arc<MIDIIO>>>,
    pub(super) midi_route_cache_dirty: bool,
    pub pending_session_launches: Vec<PendingSessionLaunch>,
    pub playing_session_clips: Vec<PlayingSessionClip>,
    pub(super) pending_session_midi_note_offs: Vec<MidiEvent>,
    pub session_slots: HashMap<usize, SessionSlot>,
    pub mpe_voice_allocator: Option<crate::midi::mpe::MpeVoiceAllocator>,
    /// Clips that left the timeline but are still referenced by session
    /// slots; session playback falls back to these when the track itself no
    /// longer holds a clip with the slot's clip id.
    pub session_clip_pool_audio: Vec<Arc<AudioClip>>,
    pub session_clip_pool_midi: Vec<Arc<MIDIClip>>,
    pub(super) folder_input_midi_events: Vec<Vec<MidiEvent>>,
    #[cfg(feature = "plugins")]
    pub(super) folder_plugin_midi_node_events: HashMap<(PluginGraphNode, usize), Vec<MidiEvent>>,
    #[cfg(feature = "plugins")]
    pub(super) folder_processed_midi_plugins: HashSet<PluginGraphNode>,
    pub(super) folder_clip_playback_active: bool,
    pub(super) folder_record_tap_input_snapshots: Vec<Vec<f32>>,
    pub(super) input_delay_lines: Vec<crate::render_plan::DelayLine>,
    pub(super) output_delay_lines: Vec<crate::render_plan::DelayLine>,
    pub(super) delay_scratch: Vec<f32>,
    #[cfg(feature = "plugins")]
    pub(super) plugin_graph_scratch: PluginGraphScratch,
    pub(super) plugin_delay_lines: HashMap<(usize, usize), crate::render_plan::DelayLine>,
    /// Reusable render target for `render_audio_clip_segment` (grown on
    /// demand, cleared per use). Passed down recursion as `out`; never
    /// aliased across tasks because clip rendering for a track is sequential
    /// under `&mut self`.
    pub(super) clip_render_scratch: Vec<Vec<f32>>,
    /// Reusable accumulation buffer for grouped (take-lane) clips; taken
    /// from `self.rt` only for the duration of one grouped render so nested
    /// groups fall back to a fresh allocation.
    pub(super) clip_render_group_scratch: Vec<Vec<f32>>,
    pub(super) clip_render_layer_scratch: Vec<Vec<f32>>,
    /// Reusable temporary for streaming clip decode (source channel planes).
    pub(super) clip_render_stream_scratch: Vec<Vec<f32>>,
    pub(super) clip_window_scratch: Vec<Vec<f32>>,
    pub(super) clip_window_bytes: Vec<u8>,
    pub(super) clip_window_interleaved: Vec<f32>,
    pub(super) cycle_segments_scratch: Vec<(usize, usize, usize)>,
}

impl TrackRt {
    pub(super) fn new(audio_outs: usize, buffer_size: usize) -> Self {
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
            audio_clip_cache: ClipCache::default(),
            #[cfg(feature = "plugins")]
            clip_plugin_tracks: HashMap::new(),
            #[cfg(feature = "plugins")]
            clip_plugin_runtime_keys: HashMap::new(),
            #[cfg(feature = "plugins")]
            active_clip_plugin_keys: HashSet::new(),
            clip_pitch_shifters: HashMap::new(),
            clip_groove_shifters: HashMap::new(),
            midi_clip_cache: ClipCache::default(),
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
            input_delay_lines: Vec::new(),
            output_delay_lines: Vec::new(),
            delay_scratch: vec![0.0; buffer_size],
            #[cfg(feature = "plugins")]
            plugin_graph_scratch: PluginGraphScratch::default(),
            plugin_delay_lines: HashMap::new(),
            clip_render_scratch: Vec::new(),
            clip_render_group_scratch: Vec::new(),
            clip_render_layer_scratch: Vec::new(),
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
    pub(super) fn new(rt: TrackRt) -> Self {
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

pub(super) type HardwareMidiQueue =
    std::sync::OnceLock<crossbeam_queue::ArrayQueue<(usize, std::time::Instant, MidiEvent)>>;

pub struct Track {
    pub(super) hardware_input: Arc<HardwareMidiQueue>,
    pub(super) inner: UnsafeCell<TrackData>,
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
    pub(super) hardware_input: Arc<HardwareMidiQueue>,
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
    pub extra_input_latency: AtomicUsize,
    pub extra_output_latency: AtomicUsize,
    /// Set by the offline bounce worker: read clips independently of the
    /// real-time rings, so a bounce never silence-fills on a producer underrun.
    pub offline_random_access: AtomicBool,
    pub(super) input_monitor: ArcSwap<Vec<bool>>,
    pub(super) disk_monitor: ArcSwap<Vec<bool>>,
    pub(super) midi_input_monitor: ArcSwap<Vec<bool>>,
    pub(super) midi_disk_monitor: ArcSwap<Vec<bool>>,
    pub color: Option<crate::message::TrackColor>,
    pub content_kind: crate::message::PitchContentKind,
    pub is_folder: bool,
    pub folder_open: AtomicBool,
    pub parent_track: Option<String>,
    pub child_tracks: Vec<Arc<Track>>,
    pub automation_lanes: serde_json::Value,
    pub automation_mode: AtomicU8,
    pub mixosc_addr: Option<String>,
    pub frozen: AtomicBool,
    pub(super) midi_lane_channels: ArcSwap<Vec<Option<u8>>>,
    pub(super) primary_audio_ins: usize,
    pub(super) primary_audio_outs: usize,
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
    pub(super) process_block_size: AtomicUsize,
    pub(super) force_realtime_domain: bool,
    pub(super) shared_realtime_mixed: bool,
    pub output_enabled: AtomicBool,
    pub metronome_enabled: AtomicBool,
    pub session_base_dir: Option<PathBuf>,
    pub(super) metronome_source: ArcSwapOption<AudioIO>,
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
    pub(super) transport_sample_snapshot: ArcSwapOption<TransportSampleSnapshot>,
}

pub struct TrackGuard<'a> {
    pub(super) ptr: *mut TrackData,
    pub(super) _marker: PhantomData<&'a mut TrackData>,
}

unsafe impl Send for TrackGuard<'_> {}
