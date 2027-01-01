use std::{
    collections::{HashMap, VecDeque},
    net::{SocketAddr, UdpSocket},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64},
    },
    time::Instant,
};
use tokio::sync::Notify;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::task::JoinHandle;

mod automation;
mod bounce;
mod fields;
mod hardware;
pub(crate) mod history;
mod inline;
mod lifecycle;
mod meters;
mod midi;
#[cfg(feature = "plugins")]
mod plugins;
mod queries;
mod recording;
mod runtime;
mod session;
mod topology;
mod transport;

type HwDeviceInfo = (usize, usize, usize, ((usize, usize), (usize, usize)));
type RecordingFlushResult = Result<Option<Action>, String>;
type PendingRecordingFlush = (String, JoinHandle<RecordingFlushResult>);

pub fn parse_automation_lanes(
    value: &serde_json::Value,
) -> Vec<crate::message::OfflineAutomationLane> {
    serde_json::from_value(value.clone()).unwrap_or_else(|_| {
        if let Some(array) = value.as_array() {
            array
                .iter()
                .filter_map(|item| serde_json::from_value(item.clone()).ok())
                .collect()
        } else {
            vec![]
        }
    })
}

#[cfg(target_os = "linux")]
use crate::hw::alsa::{HwDriver, MidiHub};
#[cfg(target_os = "macos")]
use crate::hw::coreaudio::HwDriver;
#[cfg(target_os = "macos")]
use crate::hw::coremidi::MidiHub;
#[cfg(unix)]
use crate::hw::jack::JackRuntime;
#[cfg(target_os = "freebsd")]
use crate::hw::oss::{HwDriver, MidiHub};
#[cfg(target_os = "openbsd")]
use crate::hw::sndio::{HwDriver, MidiHub};
#[cfg(target_os = "windows")]
use crate::hw::wasapi::MidiHub;
#[cfg(target_os = "windows")]
use crate::hw::windows::HwDriver;
use crate::{
    history::UndoEntry,
    kind::Kind,
    message::{
        Action, DEFAULT_FADE_SAMPLES, Event, HwMidiEvent, Message, MidiControllerData,
        MidiNoteData, QueryReply, clamp_fade_samples,
    },
    midi::io::MidiEvent,
    osc::OscServer,
    state::{State, StateSlot},
    workers::worker::NodeJobResult,
};

struct RtProducer<T>(rtrb::Producer<T>);

// Safety: each producer is owned only by the engine task and is never shared
// with the consumer thread. The `Sync` impl only permits the engine future to
// remain `Send` across `.await`; no concurrent access is introduced.
unsafe impl<T: Send> Send for RtProducer<T> {}
unsafe impl<T: Send> Sync for RtProducer<T> {}

impl<T> RtProducer<T> {
    fn push(&mut self, value: T) -> Result<(), rtrb::PushError<T>> {
        self.0.push(value)
    }
}

struct RtConsumer<T>(rtrb::Consumer<T>);

// Safety: each consumer is owned only by the engine task and is never shared
// with the producer thread. See `RtProducer` for the `Sync` rationale.
unsafe impl<T: Send> Send for RtConsumer<T> {}
unsafe impl<T: Send> Sync for RtConsumer<T> {}

impl<T> RtConsumer<T> {
    fn pop(&mut self) -> Result<T, rtrb::PopError> {
        self.0.pop()
    }
}

struct WorkerData {
    tx: Sender<Message>,
    handle: Option<JoinHandle<()>>,
    node_job_tx: Option<RtProducer<crate::executor::NodeJob>>,
    node_result_rx: Option<RtConsumer<NodeJobResult>>,
    node_thread: Option<std::thread::Thread>,
    node_quit: Option<Arc<AtomicBool>>,
}

impl WorkerData {
    pub fn new(tx: Sender<Message>, handle: JoinHandle<()>) -> Self {
        Self {
            tx,
            handle: Some(handle),
            node_job_tx: None,
            node_result_rx: None,
            node_thread: None,
            node_quit: None,
        }
    }

    pub fn with_node_mailbox(
        tx: Sender<Message>,
        handle: JoinHandle<()>,
        node_job_tx: rtrb::Producer<crate::executor::NodeJob>,
        node_result_rx: rtrb::Consumer<NodeJobResult>,
        node_thread: std::thread::Thread,
        node_quit: Arc<AtomicBool>,
    ) -> Self {
        Self {
            tx,
            handle: Some(handle),
            node_job_tx: Some(RtProducer(node_job_tx)),
            node_result_rx: Some(RtConsumer(node_result_rx)),
            node_thread: Some(node_thread),
            node_quit: Some(node_quit),
        }
    }
}

impl Drop for WorkerData {
    fn drop(&mut self) {
        if let Some(quit) = &self.node_quit {
            quit.store(true, std::sync::atomic::Ordering::Release);
        }
        if let Some(thread) = &self.node_thread {
            thread.unpark();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HwDriverInfo {
    pub cycle_samples: usize,
    pub sample_rate: i32,
    pub input_channels: usize,
    pub output_channels: usize,
    pub sample_bits: i32,
    pub frame_size_bytes: usize,
    /// Total capture buffer capacity in frames. The backend's capture
    /// position counter is monotonic since device open and does not follow
    /// transport rewinds, so it bounds the region of captured-but-not-yet-
    /// valid audio at a take start. `0` = unknown (no clamping).
    pub capture_buffer_frames: usize,
    /// Backend supplies a fresh capture window on each (re)start.
    pub fresh_capture: bool,
}

pub(crate) use recording::RecordingSession;

const RECORDING_STRIPE_FRAMES: usize = 256;

#[derive(Debug, Clone)]
pub struct MidiRecordingSession {
    start_sample: usize,
    events: Vec<(u64, Vec<u8>)>,
    file_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MidiHwInRoute {
    device: String,
    to_track: String,
    to_port: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MidiHwOutRoute {
    from_track: String,
    from_port: usize,
    device: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MidiHwThruRoute {
    from_device: String,
    to_device: String,
}

pub struct OfflineBounceJob {
    cancel: Arc<AtomicBool>,
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JackTransportPlaySync {
    Start,
    Stop,
}

#[derive(Clone, Copy)]
#[cfg(unix)]
pub(crate) struct AudioOpenRequest<'a> {
    device: &'a str,
    input_device: Option<&'a str>,
    sample_rate_hz: i32,
    bits: i32,
    exclusive: bool,
    period_frames: usize,
    nperiods: usize,
    sync_mode: bool,
    io_latency_calibration: Option<(usize, usize)>,
    ring_buffer_multiplier: usize,
}

pub(crate) struct ClipAddRequest<'a> {
    clip_id: &'a str,
    name: &'a str,
    track_name: &'a str,
    start: usize,
    length: usize,
    offset: usize,
    input_channel: usize,
    muted: bool,
    reversed: bool,
    groove: Option<crate::groove::GrooveSettings>,
    gain_db: f32,
    peaks_file: Option<String>,
    kind: Kind,
    fade_enabled: bool,
    fade_in_samples: usize,
    fade_out_samples: usize,
    source_name: Option<String>,
    source_offset: Option<usize>,
    source_length: Option<usize>,
    preview_name: Option<String>,
    pitch_correction_points: Vec<crate::message::PitchCorrectionPointData>,
    pitch_correction_frame_likeness: Option<f32>,
    pitch_correction_inertia_ms: Option<u16>,
    pitch_correction_formant_compensation: Option<bool>,
    #[cfg(feature = "plugins")]
    plugin_graph_json: Option<serde_json::Value>,
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JackTransportSyncDecision {
    play_sync: Option<JackTransportPlaySync>,
    position_sync: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MidiLearnSlot {
    Track(String, crate::message::TrackMidiLearnTarget),
    Global(crate::message::GlobalMidiLearnTarget),
    Session(crate::message::SessionMidiLearnTarget),
}

pub struct Engine {
    clients: Vec<Sender<Message>>,
    rx: Receiver<Message>,
    state: Arc<State>,
    state_snapshot: Arc<StateSlot>,
    tx: Sender<Message>,
    workers: Vec<WorkerData>,
    hw_driver: Option<HwDriver>,
    hw_driver_info: Option<HwDriverInfo>,
    /// Mirror of the HW worker driver's last reported capture frame
    /// (`CAPTURE_FRAME_UNKNOWN` when the backend reports none). Shared with
    /// the worker; read when seeding the record-start discard counter.
    hw_capture_frame: Arc<AtomicI64>,
    hw_input_ports: Vec<Arc<crate::audio::io::AudioIO>>,
    hw_output_ports: Vec<Arc<crate::audio::io::AudioIO>>,
    #[cfg(unix)]
    jack_runtime: Option<JackRuntime>,
    midi_hub: Option<MidiHub>,
    /// Whether `finalize_open_audio_device` auto-opens discovered MIDI
    /// hardware devices. Set from `Action::OpenAudioDevice`.
    auto_open_midi_devices: bool,
    hw_worker: Option<WorkerData>,
    osc_server: Option<OscServer>,
    osc_reply_socket: Option<UdpSocket>,
    osc_reply_target: Option<SocketAddr>,
    pub automation: fields::AutomationFields,
    pub hw_midi: fields::HwMidiFields,
    pub dispatch: fields::DispatchFields,
    pub transport: fields::TransportFields,
    pub recording: fields::RecordingFields,
    pub session: fields::SessionFields,
    pub meters: fields::MeterFields,
    /// RT-inline render context shared with the audio driver and the hw
    /// worker (see `inline_render.rs`). Also carries the shared audio
    /// preview, which both render paths mix into the hardware-output arena.
    pub(crate) inline_render: Arc<crate::inline_render::InlineRender>,
    /// Whether the currently open audio device runs the render plan inline
    /// on the cycle thread (set when the device opens with the mid-cycle
    /// hook and `MAOLAN_RT_INLINE` is not `0`). When false the worker-pool
    /// pipeline runs unchanged.
    pub(crate) rt_inline_enabled: bool,
    /// Phase 2 render-plan machinery (see `LOCKLESS.md`): the executor
    /// drives per-cycle node dispatch, the builder thread recompiles and
    /// publishes plans, `pending_node_jobs` buffers jobs when no worker is
    /// free, and `hw_ports` is the snapshot the builder compiles against.
    executor: crate::executor::CycleExecutor,
    plan_slot: Arc<crate::render_plan::PlanSlot>,
    hw_ports: Arc<arc_swap::ArcSwap<crate::plan_builder::HwPorts>>,
    pending_node_jobs: VecDeque<crate::executor::NodeJob>,
    plan_builder: crate::plan_builder::PlanBuilder,
    history: history::History,
    history_group: Option<UndoEntry>,
    #[cfg(feature = "plugins")]
    clap_parameter_gestures: std::collections::HashSet<(String, usize, u32)>,
    #[cfg(feature = "plugins")]
    clap_parameter_gesture_owns_history_group: bool,
    history_suspended: bool,
    pub midi_learn: fields::MidiLearnFields,
    /// Wakes the dispatcher immediately when a node worker pushes a result,
    /// instead of waiting for the 1 ms periodic tick. This is critical on
    /// Windows, where the default timer quantum coarsens short waits.
    node_result_notify: Arc<Notify>,
    #[cfg(target_os = "windows")]
    _windows_timer_guard: Option<crate::WindowsTimerResolutionGuard>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        crate::cycle_trace::dump_histogram();
    }
}

impl Engine {
    pub(crate) const METRONOME_TRACK: &'static str = "metronome";
    pub(crate) const METRONOME_DEFAULT_LEVEL_DB: f32 = -10.0;
    pub(crate) const MIDI_CC_ALL_SOUND_OFF: u8 = 120;
    pub(crate) const MIDI_CC_SUSTAIN_PEDAL: u8 = 64;
}

type MidiEditParseResult = (
    Vec<MidiNoteData>,
    Vec<MidiControllerData>,
    Vec<(u64, Vec<u8>)>,
);

#[cfg(test)]
mod tests;
