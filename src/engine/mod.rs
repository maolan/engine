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
use crate::hw::sndio::{HwDriver, HwOptions, MidiHub};
#[cfg(target_os = "windows")]
use crate::hw::wasapi::MidiHub;
#[cfg(target_os = "windows")]
use crate::hw::windows::HwDriver;
#[cfg(target_os = "openbsd")]
use crate::workers::sndio_worker::HwWorker;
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

#[derive(Debug, Clone)]
pub struct RecordingSession {
    start_sample: usize,
    samples: Vec<f32>,
    channels: usize,
    file_name: String,

    stripe_peaks: Vec<Vec<[f32; 2]>>,

    current_stripe_frames: usize,
}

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
mod tests {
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

    #[test]
    #[cfg(unix)]
    fn jack_transport_sync_decision_starts_and_syncs_position_on_external_play() {
        let decision = Engine::jack_transport_sync_decision(false, 128, true, 256, 64);

        assert_eq!(decision.play_sync, Some(JackTransportPlaySync::Start));
        assert_eq!(decision.position_sync, Some(256));
    }

    #[test]
    #[cfg(unix)]
    fn jack_transport_sync_decision_stops_and_syncs_position_on_external_stop() {
        let decision = Engine::jack_transport_sync_decision(true, 512, false, 96, 64);

        assert_eq!(decision.play_sync, Some(JackTransportPlaySync::Stop));
        assert_eq!(decision.position_sync, Some(96));
    }

    #[test]
    #[cfg(unix)]
    fn jack_transport_sync_decision_ignores_small_rolling_drift() {
        let decision = Engine::jack_transport_sync_decision(true, 1024, true, 1040, 64);

        assert_eq!(decision.play_sync, None);
        assert_eq!(decision.position_sync, None);
    }

    #[test]
    #[cfg(unix)]
    fn jack_transport_sync_decision_syncs_large_rolling_jump() {
        let decision = Engine::jack_transport_sync_decision(true, 1024, true, 1200, 64);

        assert_eq!(decision.play_sync, None);
        assert_eq!(decision.position_sync, Some(1200));
    }

    #[test]
    #[cfg(unix)]
    fn jack_transport_sync_decision_syncs_locate_while_stopped() {
        let decision = Engine::jack_transport_sync_decision(false, 400, false, 900, 64);

        assert_eq!(decision.play_sync, None);
        assert_eq!(decision.position_sync, Some(900));
    }

    fn make_engine_with_client() -> (Engine, tokio::sync::mpsc::Receiver<Message>) {
        let (engine_tx, engine_rx) = channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        let (client_tx, client_rx) = channel(16);
        engine.clients.push(client_tx);
        (engine, client_rx)
    }

    #[test]
    fn prepare_task_track_pushes_transport_state_and_marks_generation() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let handle = Arc::new(Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0));
        engine.transport.transport_sample = 1234;
        engine.transport.tempo_bpm = 133.0;
        engine.transport.tsig_num = 7;
        engine.transport.tsig_denom = 8;

        let task = ProcessTask::Track(handle.clone());
        engine.prepare_task_track(&task);

        assert_eq!(
            handle.last_prepare_generation(),
            engine.transport.prepare_generation
        );
        let t = handle.lock();
        // The transport sample travels through the shared lock-free snapshot
        // rather than a pushed field; the track picks it up at task start.
        t.apply_transport_sample_snapshot();
        assert_eq!(t.rt.transport_sample, 1234);
        assert_eq!(t.rt.tempo_bpm, 133.0);
        assert_eq!(t.rt.tsig_num, 7);
        assert_eq!(t.rt.tsig_denom, 8);
    }

    #[test]
    fn prepare_task_track_skips_push_until_generation_bumps() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let handle = Arc::new(Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0));
        engine.transport.tempo_bpm = 133.0;
        let generation_before = engine.transport.prepare_generation;

        let task = ProcessTask::Track(handle.clone());
        engine.prepare_task_track(&task);
        assert_eq!(handle.last_prepare_generation(), generation_before);

        // No generation bump: a changed pushed field (tempo) must NOT reach
        // the track (the dispatcher takes the early-exit path), but the
        // lock-free transport snapshot still tracks the engine fields.
        engine.transport.transport_sample = 999;
        engine.transport.tempo_bpm = 200.0;
        engine.prepare_task_track(&task);
        assert_eq!(handle.last_prepare_generation(), generation_before);
        {
            let t = handle.lock();
            t.apply_transport_sample_snapshot();
            assert_eq!(t.rt.transport_sample, 999);
            assert_eq!(t.rt.tempo_bpm, 133.0);
        }

        // A transport mutation that affects pushed fields bumps the
        // generation, so the next prepare pushes again.
        engine.bump_prepare_generation();
        assert_ne!(engine.transport.prepare_generation, generation_before);
        engine.prepare_task_track(&task);
        assert_eq!(
            handle.last_prepare_generation(),
            engine.transport.prepare_generation
        );
        let t = handle.lock();
        t.apply_transport_sample_snapshot();
        assert_eq!(t.rt.transport_sample, 999);
        assert_eq!(t.rt.tempo_bpm, 200.0);
    }

    #[test]
    fn transport_sample_advance_updates_snapshot_without_generation_bump() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let handle = Arc::new(Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0));
        let task = ProcessTask::Track(handle.clone());
        engine.prepare_task_track(&task);
        let generation = engine.transport.prepare_generation;

        // Simulate the per-cycle advance in `handle_hw_finished`: the sample
        // moves but the generation must stay constant, and the track must
        // observe the advanced sample at task start.
        engine.transport.transport_sample = engine.transport.transport_sample.saturating_add(256);
        engine.prepare_task_track(&task);

        assert_eq!(engine.transport.prepare_generation, generation);
        assert_eq!(handle.last_prepare_generation(), generation);
        let t = handle.lock();
        t.apply_transport_sample_snapshot();
        assert_eq!(t.rt.transport_sample, 256);
    }

    #[test]
    fn transport_snapshot_uses_session_sample_when_session_playback_active() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let handle = Arc::new(Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0));
        let task = ProcessTask::Track(handle.clone());
        engine.transport.transport_sample = 100;
        engine.transport.session_transport_sample = 1_000;
        engine.prepare_task_track(&task);
        handle.lock().apply_transport_sample_snapshot();
        assert_eq!(handle.lock().rt.transport_sample, 100);

        // Enabling session clip playback changes the pushed choice and bumps
        // the generation; the snapshot now follows the session position.
        engine.transport.playing = true;
        engine.transport.session_clip_playback_enabled = true;
        engine.bump_prepare_generation();
        let generation = engine.transport.prepare_generation;
        engine.prepare_task_track(&task);
        handle.lock().apply_transport_sample_snapshot();
        assert_eq!(handle.lock().rt.transport_sample, 1_000);

        // A per-cycle session advance must not bump the generation.
        engine.transport.session_transport_sample = 1_256;
        engine.prepare_task_track(&task);
        assert_eq!(engine.transport.prepare_generation, generation);
        handle.lock().apply_transport_sample_snapshot();
        assert_eq!(handle.lock().rt.transport_sample, 1_256);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn inline_completion_advances_without_replaying_startup_block() {
        for (inline, seek_pending, advances) in [
            (true, false, true),
            (false, false, false),
            (true, true, false),
        ] {
            let (mut engine, _client_rx) = make_engine_with_client();
            engine.rt_inline_enabled = inline;
            engine.transport.transport_running = true;
            engine.transport.awaiting_hwfinished = true;
            engine.transport.transport_restart_pending = true;
            engine.transport.clear_processing_buffers_pending = seek_pending;
            let period = engine.current_cycle_samples();
            engine.handle_hw_finished().await;
            assert_eq!(
                engine.transport.transport_sample,
                if advances { period } else { 0 }
            );
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn inline_loop_wrap_reanchors_capture_without_silencing_audio() {
        let (mut engine, _client_rx) = make_engine_with_client();
        engine.hw_driver_info = Some(HwDriverInfo {
            cycle_samples: 512,
            sample_rate: 48_000,
            input_channels: 1,
            output_channels: 1,
            sample_bits: 32,
            frame_size_bytes: 4,
            capture_buffer_frames: 2048,
            fresh_capture: true,
        });
        engine.rt_inline_enabled = true;
        engine.transport.transport_running = true;
        engine.transport.loop_enabled = true;
        let period = engine.current_cycle_samples();
        engine.transport.loop_range_samples = Some((period, 4 * period));
        engine.transport.transport_sample = 3 * period;
        engine.inline_render.publish_go((3 * period) as i64, true);
        engine.inline_render.render_cycle(period as u32, Some(0));
        engine.transport.awaiting_hwfinished = true;
        engine.handle_hw_finished().await;
        assert_eq!(engine.transport.transport_sample, period);

        engine.inline_render.publish_go(period as i64, false);
        engine
            .inline_render
            .render_cycle(period as u32, Some(period as i64));
        let outcome = engine.inline_render.take_outcome().unwrap();
        assert!(!outcome.stale, "loop wrap is not a missed audio deadline");
        assert_eq!(outcome.skipped_frames, 0);
        assert!(!engine.inline_render.take_stale_silence());

        // A genuine missed period must still be detected after the wrap.
        engine.inline_render.publish_go((2 * period) as i64, false);
        engine
            .inline_render
            .render_cycle(period as u32, Some((3 * period) as i64));
        assert!(engine.inline_render.take_outcome().unwrap().stale);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn recording_peaks_query_reports_real_take_bounds_and_channel_extrema() {
        let (mut engine, mut rx) = make_engine_with_client();
        engine.transport.playing = true;
        engine.recording.record_enabled = true;
        engine.recording.audio_recordings.insert(
            "capture".into(),
            RecordingSession {
                start_sample: 4096,
                samples: vec![0.0; 257 * 2],
                channels: 2,
                file_name: "unfinished.wav".into(),
                stripe_peaks: vec![
                    vec![[-0.3, 0.7], [-0.9, 0.1]],
                    vec![[-0.2, 0.8], [-0.6, 0.4]],
                ],
                current_stripe_frames: 257,
            },
        );
        engine
            .handle_query_request(Action::RequestRecordingPeaks)
            .await;
        let Message::QueryReply(QueryReply::RecordingPeaks(previews)) = rx.try_recv().unwrap()
        else {
            panic!("expected recording peaks");
        };
        assert_eq!(previews.len(), 1);
        let preview = &previews[0];
        assert_eq!(preview.track_name, "capture");
        assert_eq!(preview.start_sample, 4096);
        assert_eq!(preview.length_samples, 257);
        assert_eq!(preview.peaks.len(), 2);
        assert!(preview.peaks[0].len() <= 4096);
        assert_eq!(preview.peaks[0].first(), Some(&[-0.3, 0.7]));
        assert_eq!(preview.peaks[0].last(), Some(&[-0.9, 0.1]));
        assert_eq!(preview.peaks[1].last(), Some(&[-0.6, 0.4]));
        engine.recording.record_enabled = false;
        assert!(engine.recording_peak_previews().is_empty());
    }

    #[test]
    fn playback_leads_audible_cursor_and_capture_is_behind_it() {
        let (mut engine, _rx) = make_engine_with_client();
        engine.transport.transport_running = true;
        engine.transport.playing = true;
        engine.transport.hw_output_latency_frames = 384;
        engine.transport.hw_input_latency_frames = 128;
        engine.transport.transport_sample = 1000;
        engine.restart_render_clock();
        // Playback starts at the requested sample, not 384 samples into it.
        let track = Arc::new(Track::new("lead".into(), 1, 1, 0, 0, 128, 48_000.0));
        let task = ProcessTask::Track(track.clone());
        engine.prepare_task_track(&task);
        track.lock().apply_transport_sample_snapshot();
        assert_eq!(track.lock().rt.transport_sample, 1000);
        assert_eq!(engine.audible_transport_sample(), 1000);
        assert!(engine.recording_segments_for_cycle(128).is_empty());
        engine.advance_render_clock(768);
        engine.transport.transport_sample = 1768;
        engine.prepare_task_track(&task);
        track.lock().apply_transport_sample_snapshot();
        assert_eq!(track.lock().rt.transport_sample, 1768);
        assert_eq!(engine.audible_transport_sample(), 1384);
        assert_eq!(
            engine.recording_segments_for_cycle(128),
            vec![(1256, 1384, 0)]
        );
    }

    #[test]
    fn delayed_capture_clips_startup_and_wraps_at_its_own_loop_boundary() {
        let (mut engine, _rx) = make_engine_with_client();
        engine.transport.transport_running = true;
        engine.transport.hw_output_latency_frames = 384;
        engine.transport.hw_input_latency_frames = 128;
        engine.transport.loop_enabled = true;
        engine.transport.loop_range_samples = Some((1000, 2000));
        engine.transport.render_clock = Some((1000, 450));
        assert_eq!(
            engine.recording_segments_for_cycle(128),
            vec![(1000, 1066, 62)]
        );
        engine.transport.render_clock = Some((1000, 1480));
        assert_eq!(engine.audible_transport_sample(), 1096);
        assert_eq!(
            engine.recording_segments_for_cycle(128),
            vec![(1968, 2000, 0), (1000, 1096, 32)]
        );
        engine.transport.punch_enabled = true;
        engine.transport.punch_range_samples = Some((1010, 1080));
        assert_eq!(
            engine.recording_segments_for_cycle(128),
            vec![(1010, 1080, 42)]
        );
        // A seek starts a new preroll and cannot retain the previous loop epoch.
        engine.transport.transport_sample = 1500;
        engine.restart_render_clock();
        assert_eq!(engine.audible_transport_sample(), 1500);
        assert!(engine.recording_segments_for_cycle(128).is_empty());
    }

    #[cfg(feature = "audio")]
    #[cfg_attr(
        miri,
        ignore = "test writes temporary audio files, which Miri isolation does not support"
    )]
    #[tokio::test]
    async fn recording_flush_preserves_compensated_start_and_all_samples() {
        let (mut engine, mut rx) = make_engine_with_client();
        engine.transport.hw_output_latency_frames = 384;
        let dir =
            std::env::temp_dir().join(format!("maolan-calibrated-flush-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let samples: Vec<f32> = (0..1024).map(|i| i as f32 / 1024.0).collect();
        let rec = RecordingSession {
            start_sample: 1256,
            samples: samples.clone(),
            channels: 1,
            file_name: "take.wav".into(),
            stripe_peaks: vec![vec![[0.0, 1.0]; 4]],
            current_stripe_frames: 1024,
        };
        engine
            .flush_recording_entry(&dir, 48_000, "test".into(), rec)
            .await;
        assert!(matches!(
            rx.try_recv(),
            Ok(Message::Response(Ok(Action::AddClip {
                start: 1256,
                length: 1024,
                ..
            })))
        ));
        let (saved, channels, _) =
            crate::audio_codec::decode_audio_to_f32_interleaved_sync(&dir.join("take.wav"))
                .unwrap();
        assert_eq!(channels, 1);
        assert_eq!(saved, samples);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restored_io_calibration_replaces_baseline_including_zero_totals() {
        let (mut engine, _rx) = make_engine_with_client();
        engine.transport.hw_input_latency_frames = 512;
        engine.transport.hw_output_latency_frames = 160;
        engine.apply_io_latency_calibration(615, 616);
        assert_eq!(engine.transport.hw_input_latency_frames, 615);
        assert_eq!(engine.transport.hw_output_latency_frames, 616);
        engine.apply_io_latency_calibration(615, 616);
        assert_eq!(
            engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
            1231
        );
        engine.apply_io_latency_calibration(0, 0);
        assert_eq!(
            engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
            0
        );
    }

    #[cfg(target_os = "linux")]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[cfg_attr(
        all(miri, target_os = "linux"),
        ignore = "ALSA device syscalls are not supported by Miri on Linux"
    )]
    #[tokio::test]
    async fn alsa_device_open_keeps_worker_pool_rendering_enabled() {
        let (mut engine, _client_rx) = make_engine_with_client();
        engine
            .open_non_jack_audio_device("null", Some("null"), 48_000, 16, Default::default())
            .await
            .unwrap();
        assert!(engine.hw_driver_info.is_some());
        assert!(!engine.rt_inline_enabled);
    }

    #[cfg_attr(miri, ignore = "TODO: figure out why it's stuck in miri")]
    #[tokio::test]
    async fn iodelay_calibration_applies_measured_total_and_blocks_during_recording() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        engine.hw_driver_info = Some(HwDriverInfo {
            cycle_samples: 128,
            sample_rate: 48_000,
            input_channels: 1,
            output_channels: 1,
            sample_bits: 32,
            frame_size_bytes: 4,
            capture_buffer_frames: 512,
            fresh_capture: true,
        });
        engine.transport.hw_input_latency_frames = 128;
        engine.transport.hw_output_latency_frames = 128;
        let node = Arc::new(crate::iodelay_node::IoDelayRt::new(1.0, 128, 48_000));
        let mut input = vec![0.0; 128];
        let mut output = vec![0.0; 128];
        for _ in 0..2000 {
            node.process(&input, &mut output);
            input.copy_from_slice(&output);
        }
        engine.state.lock().iodelay = Some(node);
        engine.recording.record_enabled = true;
        engine.handle_iodelay_calibrate(0).await;
        assert!(matches!(
            client_rx.try_recv(),
            Ok(Message::Response(Err(_)))
        ));
        assert_eq!(engine.transport.hw_output_latency_frames, 128);
        engine.recording.record_enabled = false;
        engine.handle_iodelay_calibrate(0).await;
        assert!(matches!(
            client_rx.try_recv(),
            Ok(Message::Event(Event::IoDelayCalibrated {
                measurement_id: 0,
                frames: 128,
                playback_lead: 64,
                record_back: 64
            }))
        ));
        assert_eq!(
            engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
            128
        );
        // Applying again must not accumulate the measured delay.
        engine.handle_iodelay_calibrate(0).await;
        assert_eq!(
            engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
            128
        );
        engine.handle_iodelay_configure(false, 1.0).await;
        assert_eq!(
            engine.transport.hw_input_latency_frames + engine.transport.hw_output_latency_frames,
            128
        );
    }

    #[test]
    fn fresh_capture_does_not_discard_kernel_uptime_or_ring_capacity() {
        let (mut engine, _client_rx) = make_engine_with_client();
        engine.hw_driver_info = Some(HwDriverInfo {
            cycle_samples: 128,
            sample_rate: 48_000,
            input_channels: 32,
            output_channels: 32,
            sample_bits: 32,
            frame_size_bytes: 128,
            capture_buffer_frames: 512,
            fresh_capture: true,
        });
        engine.recording.discard_remaining_frames = 512;
        engine.seed_record_start_discard();
        assert_eq!(engine.recording.discard_remaining_frames, 0);
        engine.transport.transport_sample = 48_000;
        engine.seed_record_start_discard();
        assert_eq!(engine.recording.discard_remaining_frames, 0);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[cfg_attr(
        all(miri, target_os = "linux"),
        ignore = "Audio clip path lookup uses statx, which Miri isolation does not support"
    )]
    #[tokio::test]
    async fn overlapping_added_clips_preserve_supplied_fades() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("takes".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );
        for (index, (start, length, fade)) in [
            (384_007, 382_976, 240),
            (384_000, 382_976, 240),
            (384_000, 62_983, 240),
            (480_000, 200_000, 960),
        ]
        .into_iter()
        .enumerate()
        {
            engine
                .handle_request(Action::AddClip {
                    clip_id: format!("take-{index}"),
                    name: format!("audio/take-{index}.wav"),
                    track_name: "takes".to_string(),
                    start,
                    length,
                    offset: 0,
                    input_channel: 0,
                    muted: false,
                    reversed: false,
                    groove: None,
                    gain_db: 0.0,
                    peaks_file: None,
                    kind: Kind::Audio,
                    fade_enabled: true,
                    fade_in_samples: fade,
                    fade_out_samples: fade,
                    source_name: None,
                    source_offset: None,
                    source_length: None,
                    preview_name: None,
                    pitch_correction_points: vec![],
                    pitch_correction_frame_likeness: None,
                    pitch_correction_inertia_ms: None,
                    pitch_correction_formant_compensation: None,
                    pitch_correction_detector: Default::default(),
                    pitch_correction_mode: Default::default(),
                    #[cfg(feature = "plugins")]
                    plugin_graph_json: None,
                })
                .await;
        }
        let state = engine.state.lock();
        let track = state.tracks.get("takes").unwrap().lock();
        let clips = track.audio.clips();
        assert_eq!(clips.len(), 4);
        for (clip, expected) in clips.iter().zip([240, 240, 240, 960]) {
            assert_eq!(clip.fade_in_samples, expected);
            assert_eq!(clip.fade_out_samples, expected);
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[cfg_attr(
        all(miri, target_os = "linux"),
        ignore = "Audio clip path lookup uses statx, which Miri isolation does not support"
    )]
    #[tokio::test]
    async fn enabled_fades_are_clamped_to_minimum_on_add_and_set() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("fades".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );
        engine
            .plan_builder
            .rebuild()
            .await
            .expect("initial render plan rebuild");
        engine
            .handle_request(Action::AddClip {
                clip_id: "short".to_string(),
                name: "audio/short.wav".to_string(),
                track_name: "fades".to_string(),
                start: 0,
                length: 10_000,
                offset: 0,
                input_channel: 0,
                muted: false,
                reversed: false,
                groove: None,
                gain_db: 0.0,
                peaks_file: None,
                kind: Kind::Audio,
                fade_enabled: true,
                fade_in_samples: 10,
                fade_out_samples: 10,
                source_name: None,
                source_offset: None,
                source_length: None,
                preview_name: None,
                pitch_correction_points: vec![],
                pitch_correction_frame_likeness: None,
                pitch_correction_inertia_ms: None,
                pitch_correction_formant_compensation: None,
                pitch_correction_detector: Default::default(),
                pitch_correction_mode: Default::default(),
                #[cfg(feature = "plugins")]
                plugin_graph_json: None,
            })
            .await;
        {
            let state = engine.state.lock();
            let track = state.tracks.get("fades").unwrap().lock();
            let clip = &track.audio.clips()[0];
            assert_eq!(clip.fade_in_samples, DEFAULT_FADE_SAMPLES);
            assert_eq!(clip.fade_out_samples, DEFAULT_FADE_SAMPLES);
        }

        engine
            .handle_request(Action::SetClipFade {
                track_name: "fades".to_string(),
                clip_index: 0,
                kind: Kind::Audio,
                fade_enabled: true,
                fade_in_samples: 10,
                fade_out_samples: DEFAULT_FADE_SAMPLES,
            })
            .await;
        {
            let state = engine.state.lock();
            let track = state.tracks.get("fades").unwrap().lock();
            let clip = &track.audio.clips()[0];
            assert_eq!(clip.fade_in_samples, DEFAULT_FADE_SAMPLES);
            assert_eq!(clip.fade_out_samples, DEFAULT_FADE_SAMPLES);
        }

        engine
            .handle_request(Action::SetClipFade {
                track_name: "fades".to_string(),
                clip_index: 0,
                kind: Kind::Audio,
                fade_enabled: false,
                fade_in_samples: 10,
                fade_out_samples: 0,
            })
            .await;
        let state = engine.state.lock();
        let track = state.tracks.get("fades").unwrap().lock();
        let clip = &track.audio.clips()[0];
        assert!(!clip.fade_enabled);
        assert_eq!(
            clip.fade_in_samples, 10,
            "disabled fades keep stored values"
        );
        assert_eq!(clip.fade_out_samples, 0);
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

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[test]
    fn reset_meters_after_stop_decays_to_silence_over_one_second() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );
        engine.meters.hw_out_peak_hold_linear = vec![1.0];
        engine
            .meters
            .track_meter_linear_by_track
            .insert("track".to_string(), vec![1.0]);

        engine.reset_meters_after_stop();

        assert!(engine.meters.meter_decay_after_stop.is_some());
        assert!(engine.meters.latest_hw_out_meter_db[0] > -0.1);
        assert!(engine.meters.latest_track_meter_snapshot[0].1[0] > -0.1);

        engine
            .meters
            .meter_decay_after_stop
            .as_mut()
            .expect("meter decay")
            .started_at = Instant::now() - Duration::from_millis(500);
        engine.update_meter_decay_after_stop();

        assert!(
            engine.meters.latest_hw_out_meter_db[0] < -5.5
                && engine.meters.latest_hw_out_meter_db[0] > -6.5
        );
        assert!(
            engine.meters.latest_track_meter_snapshot[0].1[0] < -5.5
                && engine.meters.latest_track_meter_snapshot[0].1[0] > -6.5
        );

        engine
            .meters
            .meter_decay_after_stop
            .as_mut()
            .expect("meter decay")
            .started_at = Instant::now() - Duration::from_millis(1_100);
        engine.update_meter_decay_after_stop();

        assert!(engine.meters.meter_decay_after_stop.is_none());
        assert_eq!(engine.meters.latest_hw_out_meter_db.as_slice(), &[-90.0]);
        assert_eq!(
            engine.meters.latest_track_meter_snapshot[0].1.as_slice(),
            &[-90.0]
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn same_track_audio_connect_creates_internal_passthrough() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let mut track = Track::new("Synth".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        track.clear_default_passthrough();
        insert_track(&mut engine, track);

        engine
            .handle_connect("Synth", 0, "Synth", 0, Kind::Audio)
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("Synth").unwrap().lock();
        assert!(
            track.audio.outs[0]
                .connections()
                .iter()
                .any(|conn| std::sync::Arc::ptr_eq(conn, &track.audio.ins[0]))
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn same_track_midi_connect_creates_internal_passthrough() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let mut track = Track::new("Synth".to_string(), 0, 0, 1, 1, 64, 48_000.0);
        track.clear_default_passthrough();
        insert_track(&mut engine, track);

        engine
            .handle_connect("Synth", 0, "Synth", 0, Kind::MIDI)
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("Synth").unwrap().lock();
        assert!(
            track.midi.outs[0]
                .sources()
                .iter()
                .any(|source| std::sync::Arc::ptr_eq(source, &track.midi.ins[0]))
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn folder_inner_connections_restore_like_session_load() {
        use crate::connectable::ConnectableRef;

        let (mut engine, _client_rx) = make_engine_with_client();
        engine.hw_driver_info = Some(HwDriverInfo {
            cycle_samples: 128,
            sample_rate: 48_000,
            input_channels: 1,
            output_channels: 2,
            sample_bits: 32,
            frame_size_bytes: 4,
            capture_buffer_frames: 512,
            fresh_capture: true,
        });

        // The session's track list, in saved order, with saved port counts.
        let tracks = [
            ("metronome", 0, 1, false),
            ("rec", 1, 1, false),
            ("guitar 1", 0, 2, true),
            ("left 1", 1, 1, false),
            ("right 1", 1, 1, false),
            ("left 2", 1, 1, false),
            ("right 2", 1, 1, false),
        ];
        for (name, audio_ins, audio_outs, folder) in tracks {
            engine
                .handle_add_track(Action::AddTrack {
                    name: name.to_string(),
                    audio_ins,
                    audio_outs,
                    midi_ins: 0,
                    midi_outs: 0,
                    folder,
                    mixosc_addr: None,
                })
                .await;
        }
        engine
            .handle_track_set_folder(Action::TrackSetFolder {
                track_name: "guitar 1".to_string(),
                is_folder: true,
            })
            .await;
        for child in ["left 1", "right 1", "left 2", "right 2"] {
            engine
                .handle_track_set_parent(child, Some("guitar 1"))
                .await;
        }

        // The folder's saved user (connectable) connections: both left
        // children feed folder output 0, both right children output 1.
        {
            let state = engine.state.lock();
            let folder = state.tracks.get("guitar 1").unwrap().clone();
            let mut folder = folder.lock();
            for (child, to_port) in [("left 1", 0), ("left 2", 0), ("right 1", 1), ("right 2", 1)] {
                folder
                    .connect_audio_connectable(
                        ConnectableRef::ChildTrack(child.to_string()),
                        0,
                        ConnectableRef::TrackOutput,
                        to_port,
                    )
                    .unwrap_or_else(|e| panic!("connect {child} -> folder out {to_port}: {e}"));
            }
            // The saved disabled defaults: right children must not feed the
            // folder's output 0. The default may not exist at all (the
            // folder/child output counts differ), in which case the
            // disconnect is a no-op.
            for child in ["right 1", "right 2"] {
                let _ = folder.disconnect_audio_connectable(
                    ConnectableRef::ChildTrack(child.to_string()),
                    0,
                    ConnectableRef::TrackOutput,
                    0,
                );
            }
        }

        let state = engine.state.lock();
        let folder = state.tracks.get("guitar 1").unwrap().lock();
        let reported = folder.connectable_connections();
        for (child, to_port) in [("left 1", 0), ("left 2", 0), ("right 1", 1), ("right 2", 1)] {
            assert!(
                reported.iter().any(|conn| {
                    conn.kind == Kind::Audio
                        && conn.from == ConnectableRef::ChildTrack(child.to_string())
                        && conn.from_port == 0
                        && conn.to == ConnectableRef::TrackOutput
                        && conn.to_port == to_port
                }),
                "folder reports {child} -> folder output {to_port}, got {reported:?}"
            );
        }
        for child in ["right 1", "right 2"] {
            assert!(
                !reported.iter().any(|conn| {
                    conn.from == ConnectableRef::ChildTrack(child.to_string())
                        && conn.to == ConnectableRef::TrackOutput
                        && conn.to_port == 0
                }),
                "folder does not report the disabled {child} -> output 0, got {reported:?}"
            );
        }
    }

    fn osc_packet(address: &str) -> Vec<u8> {
        fn push_padded_osc_string(packet: &mut Vec<u8>, value: &str) {
            packet.extend_from_slice(value.as_bytes());
            packet.push(0);
            while !packet.len().is_multiple_of(4) {
                packet.push(0);
            }
        }

        let mut packet = Vec::new();
        push_padded_osc_string(&mut packet, address);
        push_padded_osc_string(&mut packet, ",");
        packet
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[cfg_attr(
        all(miri, target_os = "linux"),
        ignore = "UDP socket syscalls are not supported by Miri isolation"
    )]
    #[tokio::test]
    async fn set_osc_enabled_starts_and_stops_server() {
        let (mut engine, _client_rx) = make_engine_with_client();

        engine
            .set_osc_enabled_with(true, |tx| OscServer::start_on_addr(tx, "127.0.0.1:0"))
            .expect("start osc server on ephemeral port");
        assert!(engine.osc_server.is_some());

        engine
            .set_osc_enabled_with(false, OscServer::start)
            .expect("stop osc server");
        assert!(engine.osc_server.is_none());
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn set_tempo_map_is_recorded_and_undone() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let original_tempo_points = engine.transport.tempo_points.clone();
        let original_time_signature_points = engine.transport.time_signature_points.clone();

        let new_tempo_points = vec![crate::message::TempoPoint {
            sample: 0,
            bpm: 140.0,
        }];
        let new_time_signature_points = vec![crate::message::TimeSignaturePoint {
            sample: 0,
            numerator: 3,
            denominator: 4,
        }];

        engine
            .handle_request(Action::SetTempoMap {
                tempo_points: new_tempo_points.clone(),
                time_signature_points: new_time_signature_points.clone(),
            })
            .await;

        assert_eq!(engine.transport.tempo_points, new_tempo_points);
        assert_eq!(
            engine.transport.time_signature_points,
            new_time_signature_points
        );
        assert_eq!(engine.transport.tempo_bpm, 140.0);
        assert_eq!(engine.transport.tsig_num, 3);
        assert_eq!(engine.transport.tsig_denom, 4);
        assert!(engine.history.is_dirty());

        engine.handle_request(Action::Undo).await;

        assert_eq!(engine.transport.tempo_points, original_tempo_points);
        assert_eq!(
            engine.transport.time_signature_points,
            original_time_signature_points
        );
        assert_eq!(engine.transport.tempo_bpm, 120.0);
        assert_eq!(engine.transport.tsig_num, 4);
        assert_eq!(engine.transport.tsig_denom, 4);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn apply_grouped_actions_undoes_as_one_history_entry() {
        let (mut engine, _client_rx) = make_engine_with_client();

        engine
            .handle_request(Action::ApplyGroupedActions(vec![
                Action::SetTempo(130.0),
                Action::SetTempo(140.0),
            ]))
            .await;
        assert_eq!(engine.transport.tempo_bpm, 140.0);

        // A single undo must revert the whole group, not just the last
        // inner action.
        engine.handle_request(Action::Undo).await;
        assert_eq!(
            engine.transport.tempo_bpm, 120.0,
            "one undo restores every action of the group"
        );

        engine.handle_request(Action::Redo).await;
        assert_eq!(engine.transport.tempo_bpm, 140.0);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[cfg_attr(
        all(miri, target_os = "linux"),
        ignore = "UDP socket syscalls are not supported by Miri isolation"
    )]
    #[tokio::test]
    async fn osc_server_forwards_transport_packets_to_engine_channel() {
        let (tx, mut rx) = channel(4);
        let mut server =
            OscServer::start_on_addr(tx, "127.0.0.1:0").expect("start osc test server");
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind sender socket");
        let packet = osc_packet("/transport/play");
        socket
            .send_to(&packet, server.listen_addr())
            .expect("send osc packet");

        let message = timeout(TokioDuration::from_secs(1), rx.recv())
            .await
            .expect("packet delivery timeout")
            .expect("osc message");
        match message {
            Message::OscRequest {
                action: Action::Play,
                ..
            } => {}
            other => panic!("unexpected osc message: {other:?}"),
        }

        server.stop();
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_offline_bounce_rejects_zero_length_requests() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );

        engine
            .handle_request(Action::TrackOfflineBounce {
                track_name: "track".to_string(),
                output_path: "/tmp/out.wav".to_string(),
                start_sample: 0,
                length_samples: 0,
                automation_lanes: vec![],
                apply_fader: false,
            })
            .await;

        match client_rx.recv().await.expect("response") {
            Message::Response(Err(err)) => {
                assert!(err.contains("has no renderable content for offline bounce"));
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_offline_bounce_rejects_when_same_track_is_active() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        engine.dispatch.offline_bounce_jobs.insert(
            "other".to_string(),
            OfflineBounceJob {
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );

        engine
            .handle_request(Action::TrackOfflineBounce {
                track_name: "other".to_string(),
                output_path: "/tmp/out.wav".to_string(),
                start_sample: 0,
                length_samples: 128,
                automation_lanes: vec![],
                apply_fader: false,
            })
            .await;

        match client_rx.recv().await.expect("response") {
            Message::Response(Err(err)) => {
                assert!(err.contains("already in progress"));
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_offline_bounce_queues_different_track() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );
        engine.dispatch.offline_bounce_jobs.insert(
            "other".to_string(),
            OfflineBounceJob {
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        let (worker_tx, mut worker_rx) = channel(1);
        engine
            .workers
            .push(WorkerData::new(worker_tx, tokio::spawn(async {})));
        engine.dispatch.ready_workers.push(0);

        engine
            .handle_request(Action::TrackOfflineBounce {
                track_name: "track".to_string(),
                output_path: "/tmp/out.wav".to_string(),
                start_sample: 0,
                length_samples: 128,
                automation_lanes: vec![],
                apply_fader: false,
            })
            .await;

        assert!(engine.dispatch.offline_bounce_jobs.contains_key("other"));
        assert_eq!(engine.dispatch.offline_bounce_jobs.len(), 1);
        assert!(worker_rx.try_recv().is_err());
        assert_eq!(engine.dispatch.pending_requests.len(), 1);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn offline_bounce_queue_starts_only_one_stem_at_a_time() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let mut receivers = Vec::new();
        for (index, name) in ["first", "second", "third"].into_iter().enumerate() {
            insert_track(
                &mut engine,
                Track::new(name.into(), 1, 1, 0, 0, 64, 48_000.0),
            );
            let (tx, rx) = channel(1);
            engine
                .workers
                .push(WorkerData::new(tx, tokio::spawn(async {})));
            engine.dispatch.ready_workers.push(index);
            receivers.push(rx);
            engine
                .dispatch
                .pending_requests
                .push_back(Action::TrackOfflineBounce {
                    track_name: name.into(),
                    output_path: format!("/tmp/{name}.wav"),
                    start_sample: 0,
                    length_samples: 128,
                    automation_lanes: vec![],
                    apply_fader: false,
                });
        }

        for (remaining, name) in [(2, "first"), (1, "second"), (0, "third")] {
            engine.drain_pending_requests_if_idle().await;
            assert_eq!(engine.dispatch.offline_bounce_jobs.len(), 1);
            assert!(engine.dispatch.offline_bounce_jobs.contains_key(name));
            assert_eq!(engine.dispatch.pending_requests.len(), remaining);
            let (worker, _) = engine.dispatch.bounce_worker_tracks.iter().next().unwrap();
            let worker = *worker;
            assert!(
                matches!(receivers[worker].try_recv(), Ok(Message::ProcessOfflineBounce(job)) if job.track_name == name)
            );
            for rx in &mut receivers {
                assert!(rx.try_recv().is_err());
            }
            // Repeated dispatcher wakeups must leave later stems queued.
            engine.drain_pending_requests_if_idle().await;
            assert_eq!(engine.dispatch.pending_requests.len(), remaining);
            engine.dispatch.bounce_worker_tracks.remove(&worker);
            engine.dispatch.offline_bounce_jobs.remove(name);
            engine.push_ready_worker(worker);
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn offline_bounce_queue_without_ready_worker_returns() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("track".into(), 1, 1, 0, 0, 64, 48_000.0),
        );
        engine
            .dispatch
            .pending_requests
            .push_back(Action::TrackOfflineBounce {
                track_name: "track".into(),
                output_path: "/tmp/queued.wav".into(),
                start_sample: 0,
                length_samples: 128,
                automation_lanes: vec![],
                apply_fader: false,
            });
        engine.drain_pending_requests_if_idle().await;
        assert_eq!(engine.dispatch.pending_requests.len(), 1);
        assert!(engine.dispatch.offline_bounce_jobs.is_empty());
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn reject_if_track_frozen_sends_error_and_blocks_operation() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        track.set_frozen(true);
        insert_track(&mut engine, track);

        let rejected = engine
            .reject_if_track_frozen("track", "arming/disarming")
            .await;

        assert!(rejected);
        match client_rx.recv().await.expect("response") {
            Message::Response(Err(err)) => {
                assert_eq!(err, "Track 'track' is frozen; arming/disarming is blocked");
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn dispatcher_track_mutations_publish_state_snapshot() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("snap".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );
        engine.publish_state_snapshot();

        let snapshot = engine.state_snapshot.load_full();
        assert!(snapshot.tracks.contains_key("snap"));

        engine
            .handle_request(Action::TrackToggleArm("snap".to_string()))
            .await;

        let snapshot = engine.state_snapshot.load_full();
        assert!(snapshot.tracks.get("snap").unwrap().lock().armed());

        engine
            .handle_request(Action::RemoveTrack("snap".to_string()))
            .await;

        let snapshot = engine.state_snapshot.load_full();
        assert!(!snapshot.tracks.contains_key("snap"));
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn copied_clip_inherits_groove_and_plugins_but_groove_edits_are_instance_scoped() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 0, 48_000);
        clip.id = "shared-id".to_string();
        clip.groove = Some(crate::groove::GrooveSettings::default());
        clip.plugin_graph_json = Some(serde_json::json!({
            "plugins": [{"format": "CLAP", "uri": "example.clap"}],
            "connections": []
        }));
        let expected_groove = clip.groove.clone();
        let expected_plugins = clip.plugin_graph_json.clone();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);

        engine
            .handle_request(Action::ClipMove {
                kind: Kind::Audio,
                from: crate::message::ClipMoveFrom {
                    track_name: "track".to_string(),
                    clip_index: 0,
                },
                to: crate::message::ClipMoveTo {
                    track_name: "track".to_string(),
                    sample_offset: 48_000,
                    input_channel: 0,
                },
                copy: true,
            })
            .await;

        {
            let state = engine.state.lock();
            let track = state.tracks.get("track").expect("track exists").lock();
            let clips = track.audio.clips();
            assert_eq!(clips.len(), 2);
            assert_eq!(clips[0].id, clips[1].id);
            assert_eq!(clips[1].groove, expected_groove);
            assert_eq!(clips[1].plugin_graph_json, expected_plugins);
        }

        engine
            .handle_request(Action::SetClipGroove {
                track_name: "track".to_string(),
                clip_index: 1,
                kind: Kind::Audio,
                groove: None,
            })
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        let clips = track.audio.clips();
        assert_eq!(clips[0].groove, expected_groove);
        assert_eq!(clips[1].groove, None);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn undo_restores_original_clip_bounds_after_stretch_style_group() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/original.wav".to_string(), 100, 220);
        clip.offset = 12;
        clip.fade_in_samples = 20;
        clip.fade_out_samples = 30;
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);

        engine.handle_request(Action::BeginHistoryGroup).await;
        engine
            .handle_request(Action::SetClipBounds {
                track_name: "track".to_string(),
                clip_index: 0,
                kind: Kind::Audio,
                start: 120,
                length: 180,
                offset: 0,
            })
            .await;
        engine
            .handle_request(Action::SetClipSourceName {
                track_name: "track".to_string(),
                clip_index: 0,
                kind: Kind::Audio,
                name: "audio/stretched.wav".to_string(),
            })
            .await;
        engine
            .handle_request(Action::SetClipFade {
                track_name: "track".to_string(),
                clip_index: 0,
                kind: Kind::Audio,
                fade_enabled: true,
                fade_in_samples: 12,
                fade_out_samples: 12,
            })
            .await;
        engine.handle_request(Action::EndHistoryGroup).await;

        engine.handle_request(Action::Undo).await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        let clips = track.audio.clips();
        let clip = clips.first().expect("clip exists");
        assert_eq!(clip.name, "audio/original.wav");
        assert_eq!(clip.start, 100);
        assert_eq!(clip.end, 220);
        assert_eq!(clip.end.saturating_sub(clip.start), 120);
        assert_eq!(clip.offset, 12);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[cfg_attr(
        all(miri, target_os = "linux"),
        ignore = "Audio clip path lookup uses statx, which Miri isolation does not support"
    )]
    #[tokio::test]
    async fn move_clip_to_unused_stores_clip_and_undo_restores_it() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
        clip.id = "clip-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);
        engine
            .plan_builder
            .rebuild()
            .await
            .expect("initial render plan rebuild");

        engine
            .handle_request(Action::MoveClipToUnused {
                track_name: "track".to_string(),
                kind: Kind::Audio,
                clip_indices: vec![0],
            })
            .await;

        {
            let state = engine.state.lock();
            let track = state.tracks.get("track").expect("track exists").lock();
            assert!(track.audio.clips().is_empty());
            assert_eq!(state.unused_audio_clips.len(), 1);
            assert_eq!(state.unused_audio_clips[0].id, "clip-1");
            assert_eq!(state.unused_audio_clips[0].name, "audio/clip.wav");
        }

        engine.handle_request(Action::Undo).await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        let clips = track.audio.clips();
        let clip = clips.first().expect("clip restored");
        assert_eq!(clip.id, "clip-1");
        assert_eq!(clip.name, "audio/clip.wav");
        assert!(state.unused_audio_clips.is_empty());
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn move_clip_to_unused_keeps_slot_referenced_clip_in_session_pool() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
        clip.id = "clip-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);

        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: Some("clip-1".to_string()),
            })
            .await;
        engine
            .handle_request(Action::MoveClipToUnused {
                track_name: "track".to_string(),
                kind: Kind::Audio,
                clip_indices: vec![0],
            })
            .await;

        {
            let state = engine.state.lock();
            let track = state.tracks.get("track").expect("track exists").lock();
            assert!(track.audio.clips().is_empty());
            assert_eq!(state.unused_audio_clips.len(), 1);
            // Still referenced by a session slot: playback fallback keeps it.
            assert_eq!(track.rt.session_clip_pool_audio.len(), 1);
            assert_eq!(track.rt.session_clip_pool_audio[0].id, "clip-1");
        }

        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: None,
            })
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.rt.session_clip_pool_audio.is_empty());
        assert_eq!(state.unused_audio_clips.len(), 1);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn launch_clip_accepts_clip_from_session_pool() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
        clip.id = "clip-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);

        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: Some("clip-1".to_string()),
            })
            .await;
        engine
            .handle_request(Action::MoveClipToUnused {
                track_name: "track".to_string(),
                kind: Kind::Audio,
                clip_indices: vec![0],
            })
            .await;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::LaunchClip {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: "clip-1".to_string(),
                launch_quantization: crate::message::LaunchQuantization::Bar,
                loop_enabled: true,
                loop_start_samples: 0,
                loop_end_samples: 0,
            }))
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.audio.clips().is_empty());
        assert_eq!(track.rt.pending_session_launches.len(), 1);
        assert_eq!(track.rt.pending_session_launches[0].clip_id, "clip-1");
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn launch_scene_accepts_clip_from_session_pool() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
        clip.id = "clip-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);

        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: Some("clip-1".to_string()),
            })
            .await;
        engine
            .handle_request(Action::MoveClipToUnused {
                track_name: "track".to_string(),
                kind: Kind::Audio,
                clip_indices: vec![0],
            })
            .await;

        engine
            .handle_request(Action::Session(
                crate::message::SessionAction::LaunchScene {
                    scene_index: 0,
                    launch_quantization: crate::message::LaunchQuantization::Bar,
                },
            ))
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.audio.clips().is_empty());
        assert_eq!(track.rt.pending_session_launches.len(), 1);
        assert_eq!(track.rt.pending_session_launches[0].clip_id, "clip-1");
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn stop_clears_playing_session_clips_and_pending_launches() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
        clip.id = "clip-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);

        engine
            .handle_request(Action::Session(crate::message::SessionAction::LaunchClip {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: "clip-1".to_string(),
                launch_quantization: crate::message::LaunchQuantization::Bar,
                loop_enabled: true,
                loop_start_samples: 0,
                loop_end_samples: 0,
            }))
            .await;
        {
            let state = engine.state.lock();
            let mut track = state.tracks.get("track").expect("track exists").lock();
            track
                .rt
                .playing_session_clips
                .push(crate::track::PlayingSessionClip {
                    scene_index: 0,
                    clip_id: "clip-1".to_string(),
                    kind: Kind::Audio,
                    play_position_samples: 4,
                    elapsed_samples: 4,
                    loop_enabled: true,
                    loop_start_samples: 0,
                    loop_end_samples: 0,
                    stop_at_sample: None,
                    active_midi_notes: std::collections::HashSet::new(),
                });
        }

        engine.handle_request(Action::Stop).await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.rt.playing_session_clips.is_empty());
        assert!(track.rt.pending_session_launches.is_empty());
    }

    /// Shared setup for QueueScene tests: one track with a 200-sample clip
    /// playing in scene 0 (at position 150) and a 100-sample clip slotted in
    /// scene 1, session transport at 1_000.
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

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_launches_when_longest_playing_clip_pass_ends() {
        let mut engine = engine_with_playing_and_slotted_clip().await;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;

        {
            let state = engine.state.lock();
            let track = state.tracks.get("track").expect("track exists").lock();
            // The 200-sample playing clip is at position 150, so the queued
            // scene fires 50 samples from now and the current clip stops
            // then.
            assert_eq!(track.rt.pending_session_launches.len(), 1);
            let launch = &track.rt.pending_session_launches[0];
            assert_eq!(launch.scene_index, 1);
            assert_eq!(launch.clip_id, "clip-queued");
            assert_eq!(launch.launch_at_sample, 1_050);
            assert_eq!(
                track.rt.playing_session_clips[0].stop_at_sample,
                Some(1_050)
            );
        }
        assert_eq!(engine.session.session_scene_queue, Some((1, 1_050)));
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_unmarked_slot_keeps_previous_clip_when_inheriting_play() {
        let mut engine = engine_with_playing_and_slotted_clip().await;
        // Scene 1 slot is unmarked (neither play nor stop) but has its own
        // clip; scene 0 slot keeps its default play mark. Inheriting play
        // plays the previous scene's clip — the slot's own clip is not
        // launched and the playing clip is not stopped.
        engine
            .handle_request(Action::TrackSetSessionSlotPlayEnabled {
                track_name: "track".to_string(),
                scene_index: 1,
                enabled: false,
            })
            .await;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.rt.pending_session_launches.is_empty());
        assert_eq!(track.rt.playing_session_clips[0].stop_at_sample, None);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_inherited_play_starts_previous_clip_when_track_silent() {
        let mut engine = engine_with_playing_and_slotted_clip().await;
        // The track is silent but scene 0 was the last current scene and
        // its slot is play-marked; scene 1's slot is unmarked and clipless.
        // Inheriting play starts the previous scene's clip.
        {
            let state = engine.state.lock();
            state
                .tracks
                .get("track")
                .expect("track exists")
                .lock()
                .rt
                .playing_session_clips
                .clear();
        }
        engine.session.session_current_scene = Some(0);
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 1,
                clip_id: None,
            })
            .await;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert_eq!(track.rt.pending_session_launches.len(), 1);
        let launch = &track.rt.pending_session_launches[0];
        assert_eq!(launch.clip_id, "clip-playing");
        assert_eq!(launch.scene_index, 0);
        // A current scene marker exists, so the queued scene waits until
        // the current scene boundary even though the track is silent.
        assert_eq!(launch.launch_at_sample, 96_000);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_unmarked_slot_inherits_stop_from_playing_scene() {
        let mut engine = engine_with_playing_and_slotted_clip().await;
        // Scene 0 slot is marked stop; scene 1 slot is unmarked.
        engine
            .handle_request(Action::TrackSetSessionSlotPlayEnabled {
                track_name: "track".to_string(),
                scene_index: 0,
                enabled: false,
            })
            .await;
        engine
            .handle_request(Action::TrackSetSessionSlotStopEnabled {
                track_name: "track".to_string(),
                scene_index: 0,
                enabled: true,
            })
            .await;
        engine
            .handle_request(Action::TrackSetSessionSlotPlayEnabled {
                track_name: "track".to_string(),
                scene_index: 1,
                enabled: false,
            })
            .await;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.rt.pending_session_launches.is_empty());
        assert_eq!(
            track.rt.playing_session_clips[0].stop_at_sample,
            Some(1_050)
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_unmarked_slot_continues_when_previous_scene_also_unmarked() {
        let mut engine = engine_with_playing_and_slotted_clip().await;
        // Both scenes' slots are unmarked: the track keeps playing whatever
        // it was playing through the scene switch.
        for scene_index in [0, 1] {
            engine
                .handle_request(Action::TrackSetSessionSlotPlayEnabled {
                    track_name: "track".to_string(),
                    scene_index,
                    enabled: false,
                })
                .await;
        }

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.rt.pending_session_launches.is_empty());
        assert_eq!(track.rt.playing_session_clips[0].stop_at_sample, None);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_inherited_play_without_clip_keeps_current_clip() {
        let mut engine = engine_with_playing_and_slotted_clip().await;
        // Scene 1's slot is unmarked and has no clip (removed entirely).
        // The previous scene's slot is play-marked, so the inherited
        // behavior is "play" — with no clip of its own, the currently
        // playing clip keeps going instead of the track going silent.
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 1,
                clip_id: None,
            })
            .await;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.rt.pending_session_launches.is_empty());
        assert_eq!(track.rt.playing_session_clips[0].stop_at_sample, None);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_replaces_previous_queue() {
        let mut engine = engine_with_playing_and_slotted_clip().await;
        for scene_index in [1, 0] {
            engine
                .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                    scene_index,
                    launch_quantization: crate::message::LaunchQuantization::Bar,
                }))
                .await;
        }

        {
            let state = engine.state.lock();
            let track = state.tracks.get("track").expect("track exists").lock();
            // Only the replacement scene's launch remains pending.
            assert_eq!(track.rt.pending_session_launches.len(), 1);
            let launch = &track.rt.pending_session_launches[0];
            assert_eq!(launch.scene_index, 0);
            assert_eq!(launch.launch_at_sample, 1_050);
            assert_eq!(
                track.rt.playing_session_clips[0].stop_at_sample,
                Some(1_050)
            );
        }
        assert_eq!(engine.session.session_scene_queue, Some((0, 1_050)));
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_fire_marks_scene_as_current() {
        let mut engine = engine_with_playing_and_slotted_clip().await;
        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;
        assert_eq!(engine.session.session_current_scene, None);

        // Simulate the fire: the pending launch is consumed and the
        // scheduled stop has happened, so nothing references the queue's
        // launch time anymore.
        {
            let state = engine.state_snapshot.load_full();
            let mut track = state.tracks.get("track").expect("track exists").lock();
            track.rt.pending_session_launches.clear();
            track.rt.playing_session_clips[0].stop_at_sample = None;
        }
        engine.transport.session_transport_sample = 1_050;
        engine.publish_session_runtime_reports().await;

        assert_eq!(engine.session.session_scene_queue, None);
        assert_eq!(engine.session.session_current_scene, Some(1));
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_clipless_stop_marked_slot_stops_track() {
        let mut engine = engine_with_playing_and_slotted_clip().await;
        // Scene 1's slot is clipless but stop-marked. The mark action must
        // create the slot so the stop survives without a clip.
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 1,
                clip_id: None,
            })
            .await;
        engine
            .handle_request(Action::TrackSetSessionSlotStopEnabled {
                track_name: "track".to_string(),
                scene_index: 1,
                enabled: true,
            })
            .await;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert!(track.rt.pending_session_launches.is_empty());
        assert_eq!(
            track.rt.playing_session_clips[0].stop_at_sample,
            Some(1_050)
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_marker_holds_until_launch_time_when_nothing_scheduled() {
        let mut engine = engine_with_playing_and_slotted_clip().await;
        // Scene 1's slot is unmarked and clipless; the playing scene's slot
        // is play-marked, so the track continues and nothing is scheduled.
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 1,
                clip_id: None,
            })
            .await;
        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;
        assert_eq!(engine.session.session_scene_queue, Some((1, 1_050)));

        // The session transport (1_000) has not reached the launch time:
        // the marker holds and the scene is not current yet.
        engine.publish_session_runtime_reports().await;
        assert_eq!(engine.session.session_scene_queue, Some((1, 1_050)));
        assert_eq!(engine.session.session_current_scene, None);

        // Once the transport passes the launch time, the scene becomes
        // current even though nothing was scheduled.
        engine.transport.session_transport_sample = 1_050;
        engine.session.last_session_report_publish = None;
        engine.publish_session_runtime_reports().await;
        assert_eq!(engine.session.session_scene_queue, None);
        assert_eq!(engine.session.session_current_scene, Some(1));
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_with_nothing_playing_launches_immediately() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
        clip.id = "clip-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: Some("clip-1".to_string()),
            })
            .await;
        engine.transport.playing = true;
        engine.transport.session_clip_playback_enabled = true;
        engine.transport.session_transport_sample = 500;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 0,
                launch_quantization: crate::message::LaunchQuantization::Bar,
            }))
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert_eq!(track.rt.pending_session_launches.len(), 1);
        assert_eq!(track.rt.pending_session_launches[0].launch_at_sample, 500);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_after_clipless_current_scene_waits_for_snap_length() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
        clip.id = "clip-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 1,
                clip_id: Some("clip-1".to_string()),
            })
            .await;

        engine.transport.playing = true;
        engine.transport.session_clip_playback_enabled = true;
        engine.transport.session_transport_sample = 600;
        engine.session.session_current_scene = Some(0);
        engine.session.session_current_scene_start_sample = 500;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Beat,
            }))
            .await;

        let expected_launch = 500 + 24_000;
        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert_eq!(track.rt.pending_session_launches.len(), 1);
        assert_eq!(
            track.rt.pending_session_launches[0].launch_at_sample,
            expected_launch
        );
        assert_eq!(
            engine.session.session_scene_queue,
            Some((1, expected_launch)),
            "clipless current scene should hold for the selected snap length"
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queue_scene_current_scene_length_uses_longest_clip_when_longer_than_snap() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut current_clip = AudioClip::new("audio/current.wav".to_string(), 0, 36_000);
        current_clip.id = "clip-current".to_string();
        let mut queued_clip = AudioClip::new("audio/queued.wav".to_string(), 0, 12_000);
        queued_clip.id = "clip-queued".to_string();
        track.audio.push_clip(current_clip);
        track.audio.push_clip(queued_clip);
        insert_track(&mut engine, track);
        for (scene_index, clip_id) in [(0, "clip-current"), (1, "clip-queued")] {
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
        engine.transport.session_transport_sample = 10_000;
        engine.session.session_current_scene = Some(0);
        engine.session.session_current_scene_start_sample = 1_000;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Beat,
            }))
            .await;

        let expected_launch = 1_000 + 36_000;
        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert_eq!(track.rt.pending_session_launches.len(), 1);
        assert_eq!(
            track.rt.pending_session_launches[0].launch_at_sample,
            expected_launch
        );
        assert_eq!(
            engine.session.session_scene_queue,
            Some((1, expected_launch))
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn queued_scene_length_includes_inherited_clip_when_longer_than_scene_clip() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let synth = Track::new("Synth".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut audio_clip = AudioClip::new("audio/synth.wav".to_string(), 0, 48_000);
        audio_clip.id = "audio-clip".to_string();
        synth.audio.push_clip(audio_clip);
        insert_track(&mut engine, synth);

        let midi_track = Track::new("sdfv".to_string(), 0, 0, 1, 1, 64, 48_000.0);
        let midi_clip = MIDIClip {
            id: "midi-clip".to_string(),
            name: "midi/sdfv.mid".to_string(),
            start: 0,
            end: 12_000,
            ..MIDIClip::default()
        };
        midi_track.midi.push_clip(midi_clip);
        insert_track(&mut engine, midi_track);

        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "Synth".to_string(),
                scene_index: 0,
                clip_id: Some("audio-clip".to_string()),
            })
            .await;
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "sdfv".to_string(),
                scene_index: 1,
                clip_id: Some("midi-clip".to_string()),
            })
            .await;

        engine.transport.playing = true;
        engine.transport.session_clip_playback_enabled = true;
        engine.transport.session_transport_sample = 10_000;
        engine.session.session_current_scene = Some(0);
        engine.session.session_current_scene_start_sample = 0;
        engine.session.session_current_scene_length_samples = 48_000;

        engine
            .handle_request(Action::Session(crate::message::SessionAction::QueueScene {
                scene_index: 1,
                launch_quantization: crate::message::LaunchQuantization::Beat,
            }))
            .await;

        assert_eq!(engine.session.session_scene_queue_length_samples, 48_000);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn session_runtime_reports_completed_scene_span_not_each_short_clip_loop() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 0, 1_000);
        clip.id = "clip-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: Some("clip-1".to_string()),
            })
            .await;
        engine.transport.session_transport_sample = 1_000;
        engine.session.session_current_scene = Some(0);
        engine.session.session_current_scene_start_sample = 0;
        engine.session.session_current_scene_length_samples = 1_000;
        {
            let state = engine.state.lock();
            let mut track = state.tracks.get("track").expect("track exists").lock();
            track
                .rt
                .playing_session_clips
                .push(crate::track::PlayingSessionClip {
                    scene_index: 0,
                    clip_id: "clip-1".to_string(),
                    kind: Kind::Audio,
                    play_position_samples: 0,
                    elapsed_samples: 1_000,
                    loop_enabled: true,
                    loop_start_samples: 0,
                    loop_end_samples: 0,
                    stop_at_sample: None,
                    active_midi_notes: std::collections::HashSet::new(),
                });
        }

        engine.publish_session_runtime_reports().await;

        assert_eq!(engine.session.session_completed_clip_passes.len(), 1);
        let pass = &engine.session.session_completed_clip_passes[0];
        assert_eq!(pass.scene_index, 0);
        assert_eq!(pass.clip_id, "clip-1");
        assert_eq!(pass.start_sample, 0);
        assert_eq!(pass.length_samples, 1_000);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn session_runtime_reports_repeated_scene_occurrences_as_separate_passes() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 0, 1_000);
        clip.id = "clip-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: Some("clip-1".to_string()),
            })
            .await;
        {
            let state = engine.state.lock();
            let mut track = state.tracks.get("track").expect("track exists").lock();
            track
                .rt
                .playing_session_clips
                .push(crate::track::PlayingSessionClip {
                    scene_index: 0,
                    clip_id: "clip-1".to_string(),
                    kind: Kind::Audio,
                    play_position_samples: 0,
                    elapsed_samples: 1_000,
                    loop_enabled: true,
                    loop_start_samples: 0,
                    loop_end_samples: 0,
                    stop_at_sample: None,
                    active_midi_notes: std::collections::HashSet::new(),
                });
        }

        engine.session.session_current_scene = Some(0);
        engine.session.session_current_scene_start_sample = 0;
        engine.session.session_current_scene_length_samples = 1_000;
        engine.transport.session_transport_sample = 1_000;
        engine.publish_session_runtime_reports().await;

        engine.session.session_current_scene = Some(0);
        engine.session.session_current_scene_start_sample = 2_000;
        engine.session.session_current_scene_length_samples = 1_000;
        engine.transport.session_transport_sample = 3_000;
        engine.publish_session_runtime_reports().await;

        let starts: Vec<_> = engine
            .session
            .session_completed_clip_passes
            .iter()
            .map(|pass| pass.start_sample)
            .collect();
        assert_eq!(starts, vec![0, 2_000]);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn session_runtime_reports_scene_that_ended_at_queued_launch_boundary() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut scene_1_clip = AudioClip::new("audio/scene-1.wav".to_string(), 0, 1_000);
        scene_1_clip.id = "clip-scene-1".to_string();
        let mut scene_2_clip = AudioClip::new("audio/scene-2.wav".to_string(), 0, 1_000);
        scene_2_clip.id = "clip-scene-2".to_string();
        track.audio.push_clip(scene_1_clip);
        track.audio.push_clip(scene_2_clip);
        insert_track(&mut engine, track);
        for (scene_index, clip_id) in [(0, "clip-scene-1"), (1, "clip-scene-2")] {
            engine
                .handle_request(Action::TrackSetSessionSlot {
                    track_name: "track".to_string(),
                    scene_index,
                    clip_id: Some(clip_id.to_string()),
                })
                .await;
        }

        engine.session.session_current_scene = Some(0);
        engine.session.session_current_scene_start_sample = 0;
        engine.session.session_current_scene_length_samples = 1_000;
        engine.session.session_scene_queue = Some((1, 1_000));
        engine.session.session_scene_queue_length_samples = 1_000;
        engine.transport.session_transport_sample = 1_000;

        engine.publish_session_runtime_reports().await;

        assert_eq!(engine.session.session_current_scene, Some(1));
        assert_eq!(engine.session.session_completed_clip_passes.len(), 1);
        let pass = &engine.session.session_completed_clip_passes[0];
        assert_eq!(pass.scene_index, 0);
        assert_eq!(pass.clip_id, "clip-scene-1");
        assert_eq!(pass.start_sample, 0);
        assert_eq!(pass.length_samples, 1_000);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn session_runtime_reports_inherited_clip_and_own_length_midi_passes() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let synth = Track::new("Synth".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut audio_clip = AudioClip::new("audio/synth.wav".to_string(), 0, 48_000);
        audio_clip.id = "audio-clip".to_string();
        synth.audio.push_clip(audio_clip);
        insert_track(&mut engine, synth);

        let midi_track = Track::new("sdfv".to_string(), 0, 0, 1, 1, 64, 48_000.0);
        let midi_clip = MIDIClip {
            id: "midi-clip".to_string(),
            name: "midi/sdfv.mid".to_string(),
            start: 0,
            end: 24_000,
            ..MIDIClip::default()
        };
        midi_track.midi.push_clip(midi_clip);
        insert_track(&mut engine, midi_track);

        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "Synth".to_string(),
                scene_index: 0,
                clip_id: Some("audio-clip".to_string()),
            })
            .await;
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "sdfv".to_string(),
                scene_index: 1,
                clip_id: Some("midi-clip".to_string()),
            })
            .await;

        engine.session.session_current_scene = Some(1);
        engine.session.session_current_scene_previous_scene = Some(0);
        engine.session.session_current_scene_start_sample = 48_000;
        engine.session.session_current_scene_length_samples = 48_000;
        engine.transport.session_transport_sample = 96_000;
        engine.publish_session_runtime_reports().await;

        let mut passes: Vec<_> = engine
            .session
            .session_completed_clip_passes
            .iter()
            .map(|pass| {
                (
                    pass.track_name.as_str(),
                    pass.clip_id.as_str(),
                    pass.start_sample,
                    pass.length_samples,
                )
            })
            .collect();
        passes.sort_unstable();
        assert_eq!(
            passes,
            vec![
                ("Synth", "audio-clip", 48_000, 48_000),
                ("sdfv", "midi-clip", 48_000, 24_000),
                ("sdfv", "midi-clip", 72_000, 24_000),
            ]
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[cfg_attr(
        all(miri, target_os = "linux"),
        ignore = "Audio clip path lookup uses statx, which Miri isolation does not support"
    )]
    #[tokio::test]
    async fn session_play_clears_stale_scene_state_before_recording() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let mut clip = AudioClip::new("audio/scene-1.wav".to_string(), 0, 1_000);
        clip.id = "clip-scene-1".to_string();
        track.audio.push_clip(clip);
        insert_track(&mut engine, track);
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: Some("clip-scene-1".to_string()),
            })
            .await;

        engine.session.session_current_scene = Some(1);
        engine.session.session_current_scene_previous_scene = Some(0);
        engine.session.session_current_scene_start_sample = 500;
        engine.session.session_current_scene_length_samples = 1_000;
        engine.session.session_scene_queue = Some((0, 1_000));
        engine.session.session_scene_queue_length_samples = 1_000;
        engine.transport.session_transport_sample = 500;
        engine
            .session
            .session_completed_clip_passes
            .push(crate::meter::SessionCompletedClipPass {
                track_name: "track".to_string(),
                scene_index: 1,
                clip_id: "stale-clip".to_string(),
                pass_index: 0,
                start_sample: 0,
                length_samples: 1_000,
            });
        {
            let state = engine.state.lock();
            let mut track = state.tracks.get("track").expect("track exists").lock();
            track
                .rt
                .pending_session_launches
                .push(crate::track::PendingSessionLaunch {
                    scene_index: 1,
                    clip_id: "clip-scene-1".to_string(),
                    kind: Kind::Audio,
                    launch_at_sample: 1_000,
                    loop_enabled: true,
                    loop_start_samples: 0,
                    loop_end_samples: 0,
                });
            track
                .rt
                .playing_session_clips
                .push(crate::track::PlayingSessionClip {
                    scene_index: 1,
                    clip_id: "clip-scene-1".to_string(),
                    kind: Kind::Audio,
                    play_position_samples: 500,
                    elapsed_samples: 500,
                    loop_enabled: true,
                    loop_start_samples: 0,
                    loop_end_samples: 0,
                    stop_at_sample: None,
                    active_midi_notes: std::collections::HashSet::new(),
                });
        }

        engine.handle_request(Action::SessionPlay).await;

        assert_eq!(engine.session.session_current_scene, None);
        assert_eq!(engine.session.session_scene_queue, None);
        assert!(engine.session.session_completed_clip_passes.is_empty());
        {
            let state = engine.state.lock();
            let track = state.tracks.get("track").expect("track exists").lock();
            assert!(track.rt.pending_session_launches.is_empty());
            assert!(track.rt.playing_session_clips.is_empty());
        }

        engine
            .handle_request(Action::Session(
                crate::message::SessionAction::LaunchScene {
                    scene_index: 0,
                    launch_quantization: crate::message::LaunchQuantization::None,
                },
            ))
            .await;
        engine.transport.session_transport_sample = 1_000;
        engine.publish_session_runtime_reports().await;

        assert_eq!(engine.session.session_completed_clip_passes.len(), 1);
        let pass = &engine.session.session_completed_clip_passes[0];
        assert_eq!(pass.scene_index, 0);
        assert_eq!(pass.clip_id, "clip-scene-1");
        assert_eq!(pass.start_sample, 0);
        assert_eq!(pass.length_samples, 1_000);
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn set_unused_clips_populates_session_pool_for_slot_referenced_clips() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );

        // Session restore order: slots are assigned before the unused pool.
        engine
            .handle_request(Action::TrackSetSessionSlot {
                track_name: "track".to_string(),
                scene_index: 0,
                clip_id: Some("clip-1".to_string()),
            })
            .await;
        let mut clip = AudioClip::new("audio/clip.wav".to_string(), 48, 144);
        clip.id = "clip-1".to_string();
        let data = crate::history::audio_clip_to_data(&clip);
        engine
            .handle_request(Action::SetUnusedClips {
                audio: vec![data],
                midi: vec![],
            })
            .await;

        let state = engine.state.lock();
        let track = state.tracks.get("track").expect("track exists").lock();
        assert_eq!(track.rt.session_clip_pool_audio.len(), 1);
        assert_eq!(track.rt.session_clip_pool_audio[0].id, "clip-1");
        assert_eq!(track.rt.session_clip_pool_audio[0].name, "audio/clip.wav");
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_offline_bounce_queues_when_no_worker_is_ready() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );

        engine
            .handle_request(Action::TrackOfflineBounce {
                track_name: "track".to_string(),
                output_path: "/tmp/out.wav".to_string(),
                start_sample: 0,
                length_samples: 128,
                automation_lanes: vec![],
                apply_fader: false,
            })
            .await;

        assert!(engine.dispatch.offline_bounce_jobs.is_empty());
        assert_eq!(engine.dispatch.pending_requests.len(), 1);
        assert!(matches!(
            engine.dispatch.pending_requests.front(),
            Some(Action::TrackOfflineBounce { track_name, length_samples, .. })
                if track_name == "track" && *length_samples == 128
        ));
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_offline_bounce_returns_missing_track_error() {
        let (mut engine, mut client_rx) = make_engine_with_client();

        engine
            .handle_request(Action::TrackOfflineBounce {
                track_name: "missing".to_string(),
                output_path: "/tmp/out.wav".to_string(),
                start_sample: 0,
                length_samples: 128,
                automation_lanes: vec![],
                apply_fader: false,
            })
            .await;

        match client_rx.recv().await.expect("response") {
            Message::Response(Err(err)) => {
                assert_eq!(err, "Track not found: missing");
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_offline_bounce_clears_job_when_worker_send_fails() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );
        let (worker_tx, worker_rx) = channel(1);
        drop(worker_rx);
        engine
            .workers
            .push(WorkerData::new(worker_tx, tokio::spawn(async {})));
        engine.dispatch.ready_workers.push(0);

        engine
            .handle_request(Action::TrackOfflineBounce {
                track_name: "track".to_string(),
                output_path: "/tmp/out.wav".to_string(),
                start_sample: 0,
                length_samples: 128,
                automation_lanes: vec![],
                apply_fader: false,
            })
            .await;

        assert!(engine.dispatch.offline_bounce_jobs.is_empty());
        match client_rx.recv().await.expect("response") {
            Message::Response(Err(err)) => {
                assert!(err.contains("Failed to schedule offline bounce"));
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn offline_bounce_waits_for_inline_workers_to_retire() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("track".into(), 1, 1, 0, 0, 64, 48_000.0),
        );
        let (worker_tx, mut worker_rx) = channel(1);
        engine
            .workers
            .push(WorkerData::new(worker_tx, tokio::spawn(async {})));
        engine.dispatch.ready_workers.push(0);
        engine.rt_inline_enabled = true;
        engine.transport.awaiting_hwfinished = true;
        engine
            .handle_track_offline_bounce(Action::TrackOfflineBounce {
                track_name: "track".into(),
                output_path: "/tmp/out.wav".into(),
                start_sample: 0,
                length_samples: 128,
                automation_lanes: vec![],
                apply_fader: false,
            })
            .await;
        assert!(worker_rx.try_recv().is_err());
        assert_eq!(engine.dispatch.pending_bounce_starts.len(), 1);
        // HWFinished is published only after the late-writer barrier.
        engine.transport.awaiting_hwfinished = false;
        engine.handoff_pending_bounce_starts().await;
        assert!(matches!(
            worker_rx.recv().await,
            Some(Message::ProcessOfflineBounce(_))
        ));
    }

    #[cfg_attr(
        miri,
        ignore = "test creates temporary audio files, which Miri isolation does not support"
    )]
    #[cfg(feature = "audio")]
    #[tokio::test]
    async fn play_stop_play_keeps_clip_output_audible() {
        use crate::audio::clip::AudioClip;
        use crate::audio_codec::write_wav_f32;

        let (engine_tx, engine_rx) = channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        let state = engine.state();
        let (client_tx, mut client_rx) = channel(16);
        engine.clients.push(client_tx);
        engine.init().await;

        let tmp_dir = std::env::temp_dir().join("maolan_play_stop_play_test");
        std::fs::create_dir_all(&tmp_dir).expect("create engine test directory");
        let wav_path = tmp_dir.join("tone.wav");
        let sample_rate = 48_000u32;
        let clip_samples = sample_rate as usize;
        let mut samples = Vec::with_capacity(clip_samples);
        for i in 0..clip_samples {
            let phase = i as f32 / sample_rate as f32 * 2.0 * std::f32::consts::PI * 440.0;
            samples.push(phase.sin() * 0.5);
        }
        write_wav_f32(&wav_path, &samples, 1, sample_rate).expect("write wav");

        let mut track = Track::new("track".to_string(), 1, 1, 0, 0, 1024, sample_rate as f64);
        let mut clip = AudioClip::new(wav_path.to_string_lossy().to_string(), 0, clip_samples);
        clip.fade_enabled = false;
        track.audio.push_clip(clip);
        track.session_base_dir = Some(tmp_dir.clone());
        insert_track(&mut engine, track);

        let _plan_slot = engine.plan_slot.clone();
        let tx = engine.tx.clone();
        let work_handle = tokio::spawn(async move {
            engine.work().await;
        });

        // Wait for the work loop to come up by sending a benign request and
        // awaiting its response with a deadline (event-driven instead of a
        // fixed sleep, so slow CI machines under parallel test load do not
        // race the worker startup).
        tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
            .await
            .unwrap();
        let startup_deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match tokio::time::timeout(TokioDuration::from_secs(1), client_rx.recv()).await {
                Ok(Some(_)) => break,
                Ok(None) => panic!("engine client channel closed during startup"),
                Err(_) if Instant::now() >= startup_deadline => {
                    panic!("engine did not respond within startup deadline")
                }
                Err(_) => {}
            }
        }

        async fn drain_responses(
            client_rx: &mut tokio::sync::mpsc::Receiver<Message>,
            count: usize,
        ) {
            for _ in 0..count {
                tokio::time::timeout(TokioDuration::from_secs(2), client_rx.recv())
                    .await
                    .expect("timed out waiting for engine test message")
                    .expect("engine test message channel closed");
            }
        }

        async fn wait_for_audible_track(
            tx: &tokio::sync::mpsc::Sender<Message>,
            client_rx: &mut tokio::sync::mpsc::Receiver<Message>,
            state: &State,
        ) -> Option<f32> {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut last_retrigger: Option<Instant> = None;
            while Instant::now() < deadline {
                {
                    let state = state.lock();
                    let peak = state
                        .tracks
                        .get("track")
                        .map(|t| {
                            t.lock()
                                .output_meter_linear()
                                .into_iter()
                                .fold(0.0_f32, f32::max)
                        })
                        .unwrap_or(0.0);
                    if peak > 0.001 {
                        return Some(peak);
                    }
                }
                // Without a hardware device the engine runs a single plan
                // cycle per Play request. If the clip's streaming decoder
                // underruns on that first cycle (slow machine or parallel
                // test load), retrigger Play to run another cycle at the
                // same transport position rather than depending on decode
                // timing luck.
                let needs_retrigger = match last_retrigger {
                    None => true,
                    Some(t) => t.elapsed() >= Duration::from_millis(200),
                };
                if needs_retrigger {
                    last_retrigger = Some(Instant::now());
                    tx.send(Message::Request(Action::Play))
                        .await
                        .expect("send play request");
                }
                match tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await {
                    Ok(Some(_)) | Err(_) => {}
                    Ok(None) => panic!("engine test message channel closed"),
                }
                tokio::time::sleep(TokioDuration::from_millis(10)).await;
            }
            None
        }

        tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
            .await
            .unwrap();
        tx.send(Message::Request(Action::Play)).await.unwrap();
        let first_peak = wait_for_audible_track(&tx, &mut client_rx, &state)
            .await
            .unwrap_or(0.0);
        assert!(
            first_peak > 0.001,
            "expected audible output on first play, got {first_peak}"
        );

        tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
            .await
            .unwrap();
        tx.send(Message::Request(Action::Stop)).await.unwrap();
        drain_responses(&mut client_rx, 2).await;

        tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
            .await
            .unwrap();
        tx.send(Message::Request(Action::Play)).await.unwrap();
        let second_peak = wait_for_audible_track(&tx, &mut client_rx, &state)
            .await
            .unwrap_or(0.0);
        assert!(
            second_peak > 0.001,
            "expected audible output on second play after stop, got {second_peak}"
        );

        tx.send(Message::Request(Action::Quit))
            .await
            .expect("send quit request");
        tokio::time::sleep(TokioDuration::from_millis(200)).await;
        work_handle.abort();
        std::fs::remove_dir_all(&tmp_dir).expect("remove temporary test directory");
    }

    #[test]
    fn modulator_sets_track_volume() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("vol-track".to_string(), 0, 2, 0, 0, 128, 48_000.0);
        insert_track_for_modulator_test(&mut engine, track);

        engine.automation.modulators = vec![crate::modulator::Modulator {
            id: 1,
            name: "LFO".to_string(),
            shape: crate::modulator::ModulatorShape::Sine,
            rate: crate::modulator::ModulatorRate::Hz(1.0),
            phase: 0.0,
            enabled: true,
            targets: vec![crate::modulator::ModulatorTarget::TrackVolume {
                track_name: "vol-track".to_string(),
                min: -90.0,
                max: 20.0,
            }],
        }];

        // At sample 12000 (1/4 period at 48kHz/1Hz), sine value maps to 1.0 -> max 20 dB.
        let echoes = engine.apply_modulators(12_000);
        let state_guard = engine.state.lock();
        let track = state_guard.tracks["vol-track"].lock();
        assert!(
            (track.level() - 20.0).abs() < 0.01,
            "expected 20 dB, got {}",
            track.level()
        );
        assert!(
            echoes.iter().any(
                |a| matches!(a, crate::engine::automation::AutomationEcho::Level { track_name, .. } if track_name == "vol-track")
            )
        );
    }

    #[test]
    fn modulator_sets_track_balance() {
        let (mut engine, _client_rx) = make_engine_with_client();
        let track = Track::new("pan-track".to_string(), 0, 2, 0, 0, 128, 48_000.0);
        insert_track_for_modulator_test(&mut engine, track);

        engine.automation.modulators = vec![crate::modulator::Modulator {
            id: 1,
            name: "LFO".to_string(),
            shape: crate::modulator::ModulatorShape::Sine,
            rate: crate::modulator::ModulatorRate::Hz(1.0),
            phase: 0.0,
            enabled: true,
            targets: vec![crate::modulator::ModulatorTarget::TrackBalance {
                track_name: "pan-track".to_string(),
                min: -1.0,
                max: 1.0,
            }],
        }];

        // At sample 12000 (1/4 period), sine value maps to 1.0 -> max balance 1.0.
        let echoes = engine.apply_modulators(12_000);
        let state_guard = engine.state.lock();
        let track = state_guard.tracks["pan-track"].lock();
        assert!(
            (track.balance() - 1.0).abs() < 0.01,
            "expected balance 1.0, got {}",
            track.balance()
        );
        assert!(
            echoes.iter().any(|a| matches!(
                a,
                crate::engine::automation::AutomationEcho::Balance { track_name, .. } if track_name == "pan-track"
            ))
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_set_parent_wires_folder_input_to_child_input_and_child_output_to_folder_output()
    {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        let child = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        insert_track(&mut engine, folder);
        insert_track(&mut engine, child);

        engine
            .handle_request_inner(
                Action::TrackSetParent {
                    track_name: "child".to_string(),
                    parent_name: Some("folder".to_string()),
                },
                false,
            )
            .await;

        // Drain client messages so the channel does not block later drops.
        while let Ok(Some(_)) =
            tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
        {}

        let state = engine.state.lock();
        let folder = state.tracks.get("folder").unwrap().lock();
        let child = state.tracks.get("child").unwrap().lock();

        assert!(folder.child_tracks.iter().any(|c| c.lock().name == "child"));
        assert_eq!(child.parent_track.as_deref(), Some("folder"));

        // Folder input -> child input.
        for (i, (parent_in, child_in)) in folder.audio.ins.iter().zip(&child.audio.ins).enumerate()
        {
            assert!(
                child_in
                    .connections()
                    .iter()
                    .any(|c| Arc::ptr_eq(c, parent_in)),
                "folder input {i} is not routed to child input {i}"
            );
            assert!(
                !parent_in
                    .connections()
                    .iter()
                    .any(|c| Arc::ptr_eq(c, child_in)),
                "folder input {i} should not read from child input {i}"
            );
        }

        // Child output -> folder output.
        for (i, (child_out, parent_out)) in
            child.audio.outs.iter().zip(&folder.audio.outs).enumerate()
        {
            assert!(
                parent_out
                    .connections()
                    .iter()
                    .any(|c| Arc::ptr_eq(c, child_out)),
                "child output {i} is not routed to folder output {i}"
            );
        }

        // Child passthrough is restored so audio can flow through.
        for (i, child_out) in child.audio.outs.iter().enumerate() {
            assert!(
                child_out.connections().iter().any(|c| {
                    child
                        .audio
                        .ins
                        .get(i)
                        .is_some_and(|inp| Arc::ptr_eq(c, inp))
                }),
                "child output {i} is not connected to child input {i}"
            );
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_set_parent_to_none_restores_root_passthrough() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        let child = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        insert_track(&mut engine, folder);
        insert_track(&mut engine, child);

        engine
            .handle_request_inner(
                Action::TrackSetParent {
                    track_name: "child".to_string(),
                    parent_name: Some("folder".to_string()),
                },
                false,
            )
            .await;
        engine
            .handle_request_inner(
                Action::TrackSetParent {
                    track_name: "child".to_string(),
                    parent_name: None,
                },
                false,
            )
            .await;

        while let Ok(Some(_)) =
            tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
        {}

        let state = engine.state.lock();
        let folder = state.tracks.get("folder").unwrap().lock();
        let child = state.tracks.get("child").unwrap().lock();

        assert!(folder.child_tracks.is_empty());
        assert!(child.parent_track.is_none());

        for (i, child_out) in child.audio.outs.iter().enumerate() {
            assert!(
                child_out.connections().iter().any(|c| {
                    child
                        .audio
                        .ins
                        .get(i)
                        .is_some_and(|inp| Arc::ptr_eq(c, inp))
                }),
                "child output {i} should be connected to child input {i} after moving to root"
            );
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_set_parent_wires_folder_midi_to_child_midi() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let folder = Track::new_folder("folder".to_string(), 0, 0, 1, 1, 64, 48_000.0);
        let child = Track::new("child".to_string(), 0, 0, 1, 1, 64, 48_000.0);
        insert_track(&mut engine, folder);
        insert_track(&mut engine, child);

        engine
            .handle_request_inner(
                Action::TrackSetParent {
                    track_name: "child".to_string(),
                    parent_name: Some("folder".to_string()),
                },
                false,
            )
            .await;

        while let Ok(Some(_)) =
            tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
        {}

        let state = engine.state.lock();
        let folder = state.tracks.get("folder").unwrap().lock();
        let child = state.tracks.get("child").unwrap().lock();

        let folder_midi_in = &folder.midi.ins[0];
        let child_midi_in = &child.midi.ins[0];
        assert!(
            child_midi_in
                .connections()
                .iter()
                .any(|c| Arc::ptr_eq(c, folder_midi_in)),
            "folder MIDI input should be routed to child MIDI input"
        );

        let child_midi_out = &child.midi.outs[0];
        let folder_midi_out = &folder.midi.outs[0];
        assert!(
            child_midi_out
                .connections()
                .iter()
                .any(|c| Arc::ptr_eq(c, folder_midi_out)),
            "child MIDI output should be routed to folder MIDI output"
        );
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

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn moving_nested_folder_preserves_child_routes() {
        let (mut engine, _client_rx) = make_engine_with_client();
        for name in ["outer", "inner"] {
            insert_track(
                &mut engine,
                Track::new_folder(name.to_string(), 2, 2, 1, 1, 64, 48_000.0),
            );
        }
        insert_track(
            &mut engine,
            Track::new("leaf".to_string(), 2, 2, 1, 1, 64, 48_000.0),
        );
        engine.handle_track_set_parent("leaf", Some("inner")).await;
        for parent in [Some("outer"), None, Some("outer")] {
            engine.handle_track_set_parent("inner", parent).await;
            let state = engine.state.lock();
            let inner = state.tracks.get("inner").unwrap().lock();
            let leaf = state.tracks.get("leaf").unwrap().lock();
            assert_eq!(leaf.parent_track.as_deref(), Some("inner"));
            for i in 0..2 {
                assert!(
                    leaf.audio.ins[i]
                        .connections()
                        .iter()
                        .any(|port| Arc::ptr_eq(port, &inner.audio.ins[i]))
                );
                assert!(
                    leaf.audio.outs[i]
                        .connections()
                        .iter()
                        .any(|port| Arc::ptr_eq(port, &inner.audio.outs[i]))
                );
            }
            assert!(
                leaf.midi.ins[0]
                    .connections()
                    .iter()
                    .any(|port| Arc::ptr_eq(port, &inner.midi.ins[0]))
            );
            assert!(
                leaf.midi.outs[0]
                    .connections()
                    .iter()
                    .any(|port| Arc::ptr_eq(port, &inner.midi.outs[0]))
            );
        }
    }

    #[test]
    fn nested_folder_expands_in_render_plan() {
        use crate::message::ProcessTask;

        let state = crate::state::State::default();
        let outer = Arc::new(Track::new_folder(
            "outer".to_string(),
            2,
            2,
            0,
            0,
            64,
            48_000.0,
        ));
        let inner = Arc::new(Track::new_folder(
            "inner".to_string(),
            2,
            2,
            0,
            0,
            64,
            48_000.0,
        ));
        let leaf = Arc::new(Track::new("leaf".to_string(), 2, 2, 0, 0, 64, 48_000.0));
        outer.lock().child_tracks.push(inner.clone());
        inner.lock().child_tracks.push(leaf.clone());
        inner.lock().parent_track = Some("outer".to_string());
        leaf.lock().parent_track = Some("inner".to_string());
        {
            let mut state = state.lock();
            state.tracks.insert("outer".to_string(), outer);
            state.tracks.insert("inner".to_string(), inner);
            state.tracks.insert("leaf".to_string(), leaf);
        }

        let plan = crate::render_plan::RenderPlan::compile(&state.snapshot(), &[], &[], 64);
        plan.verify().expect("plan invariants");

        let is_fi = |t: &ProcessTask| matches!(t, ProcessTask::FolderInput(_));
        let is_fo = |t: &ProcessTask| matches!(t, ProcessTask::FolderOutput(_));
        let is_track = |t: &ProcessTask| matches!(t, ProcessTask::Track(_));
        let in_outer = plan_task_node(&plan, "outer", is_fi);
        let in_inner = plan_task_node(&plan, "inner", is_fi);
        let track_leaf = plan_task_node(&plan, "leaf", is_track);
        let out_inner = plan_task_node(&plan, "inner", is_fo);
        let out_outer = plan_task_node(&plan, "outer", is_fo);

        assert!(
            in_outer < in_inner
                && in_inner < track_leaf
                && track_leaf < out_inner
                && out_inner < out_outer,
            "nested folder tasks should expand in topological order"
        );
        for (a, b) in [
            (in_outer, in_inner),
            (in_inner, track_leaf),
            (track_leaf, out_inner),
            (out_inner, out_outer),
        ] {
            assert!(plan_reachable(&plan, a, b), "{a} should reach {b}");
        }
        assert!(plan.forced.is_empty(), "no feedback cycle");
    }

    #[cfg_attr(
        miri,
        ignore = "uses filesystem metadata, which Miri isolation does not support"
    )]
    #[cfg(feature = "plugins")]
    #[test]
    fn child_to_plugin_to_folder_output_render_plan_has_no_cycle() {
        use crate::message::{ConnectableRef, ProcessTask};

        let plugin_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("daw")
            .join("plugin-host")
            .join("tests")
            .join("test_passthrough.clap");
        if !plugin_path.exists() {
            return;
        }
        if crate::plugins::ipc::find_plugin_host_binary().is_none() {
            return;
        }

        let (mut engine, _client_rx) = make_engine_with_client();
        let mut folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        let child = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);

        folder
            .load_clap_plugin(
                &format!("{}::com.maolan.test.passthrough", plugin_path.display()),
                None,
            )
            .expect("should load CLAP plugin on folder");
        folder.clap_plugins[0].processor.setup_audio_ports();
        let plugin_id = folder.clap_plugins[0].id;

        insert_track(&mut engine, folder);
        insert_track(&mut engine, child);

        {
            let state = engine.state.lock();
            let folder = state.tracks.get("folder").unwrap().clone();
            let child = state.tracks.get("child").unwrap().clone();
            folder.lock().child_tracks.push(child.clone());
            child.lock().parent_track = Some("folder".to_string());

            folder
                .lock()
                .connect_audio_connectable(
                    ConnectableRef::ChildTrack("child".to_string()),
                    0,
                    ConnectableRef::ClapPlugin(plugin_id),
                    0,
                )
                .expect("connect child L to plugin L");
            folder
                .lock()
                .connect_audio_connectable(
                    ConnectableRef::ChildTrack("child".to_string()),
                    1,
                    ConnectableRef::ClapPlugin(plugin_id),
                    1,
                )
                .expect("connect child R to plugin R");
            folder
                .lock()
                .connect_audio_connectable(
                    ConnectableRef::ClapPlugin(plugin_id),
                    0,
                    ConnectableRef::TrackOutput,
                    0,
                )
                .expect("connect plugin L to folder output L");
            folder
                .lock()
                .connect_audio_connectable(
                    ConnectableRef::ClapPlugin(plugin_id),
                    1,
                    ConnectableRef::TrackOutput,
                    1,
                )
                .expect("connect plugin R to folder output R");
        }

        let plan = {
            let state = engine.state.lock();
            crate::render_plan::RenderPlan::compile(&state.snapshot(), &[], &[], 64)
        };
        plan.verify().expect("plan invariants");

        let folder_in = plan_task_node(&plan, "folder", |t| {
            matches!(t, ProcessTask::FolderInput(_))
        });
        let child_task = plan_task_node(&plan, "child", |t| matches!(t, ProcessTask::Track(_)));
        let plugin = plan_task_node(&plan, "folder", |t| {
            matches!(
                t,
                ProcessTask::Plugin {
                    kind: PluginKind::Clap,
                    index: 0,
                    ..
                }
            )
        });
        let folder_out = plan_task_node(&plan, "folder", |t| {
            matches!(t, ProcessTask::FolderOutput(_))
        });

        assert!(
            plan_reachable(&plan, folder_in, child_task),
            "child task should depend on folder input"
        );
        assert!(
            plan_reachable(&plan, folder_in, plugin) && plan_reachable(&plan, child_task, plugin),
            "plugin task should depend on folder input and child"
        );
        assert!(
            plan_reachable(&plan, folder_in, folder_out)
                && plan_reachable(&plan, plugin, folder_out)
                && plan_reachable(&plan, child_task, folder_out),
            "folder output should depend on folder input, plugin, and child"
        );
        assert!(
            plan.forced.is_empty(),
            "render plan should not contain a cycle when a plugin reads from a child track"
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_set_parent_wires_child_io_to_folder_even_after_addtrack() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        let child = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        insert_track(&mut engine, folder);
        insert_track(&mut engine, child);

        engine
            .handle_request_inner(
                Action::TrackSetParent {
                    track_name: "child".to_string(),
                    parent_name: Some("folder".to_string()),
                },
                false,
            )
            .await;

        while let Ok(Some(_)) =
            tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
        {}

        let state = engine.state.lock();
        let folder = state.tracks.get("folder").unwrap().lock();
        let child = state.tracks.get("child").unwrap().lock();

        // Folder input -> child input.
        for (i, (parent_in, child_in)) in folder.audio.ins.iter().zip(&child.audio.ins).enumerate()
        {
            assert!(
                child_in
                    .connections()
                    .iter()
                    .any(|c| Arc::ptr_eq(c, parent_in)),
                "folder input {i} is not routed to child input {i}"
            );
        }

        // Child output -> folder output.
        for (i, (child_out, parent_out)) in
            child.audio.outs.iter().zip(&folder.audio.outs).enumerate()
        {
            assert!(
                parent_out
                    .connections()
                    .iter()
                    .any(|c| Arc::ptr_eq(c, child_out)),
                "child output {i} is not routed to folder output {i}"
            );
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn folder_child_audio_passes_through() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let folder = Track::new_folder("folder".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let child = Track::new("child".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        insert_track(&mut engine, folder);
        insert_track(&mut engine, child);
        engine
            .plan_builder
            .rebuild()
            .await
            .expect("initial folder render plan rebuild");

        engine
            .handle_request_inner(
                Action::TrackSetParent {
                    track_name: "child".to_string(),
                    parent_name: Some("folder".to_string()),
                },
                false,
            )
            .await;
        while let Ok(Some(_)) =
            tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
        {}

        {
            let state = engine.state.lock();
            let folder = state.tracks.get("folder").unwrap().clone();
            let child = state.tracks.get("child").unwrap().clone();

            folder.lock().set_input_monitor(vec![true]);
            child.lock().set_input_monitor(vec![true]);

            // Feed a signal into the folder input from a fake hardware source
            // and execute the compiled render plan once.
            let source = Arc::new(crate::audio::io::AudioIO::new(64));
            crate::audio::io::AudioIO::connect(&source, &folder.lock().audio.ins[0]);
            let plan =
                crate::render_plan::RenderPlan::compile(&state.snapshot(), &[source], &[], 64);
            plan.verify().expect("plan invariants");
            let (_, hw_buf) = plan.hw_in_map[0];
            // Safety: test thread, no node is running yet; the fake driver owns
            // the hardware-input buffer before the cycle starts.
            unsafe { (&mut *plan.buffer_ptr(hw_buf)).fill(0.75) };
            let mut collector = basedrop::Collector::new();
            let shared = Arc::new(basedrop::Owned::new(&collector.handle(), plan));
            for node in 0..shared.nodes.len() {
                crate::workers::worker::Worker::process_node_job_result(
                    0,
                    crate::executor::NodeJob {
                        epoch: 0,
                        plan: shared.clone(),
                        node: node as u32,
                    },
                );
            }

            let folder_lock = folder.lock();
            let output = folder_lock.last_audio_outputs()[0].clone();
            assert!(
                output.iter().any(|s| (*s - 0.75).abs() < 1e-5),
                "folder output should contain the child-processed folder input signal, got {:?}",
                output.iter().take(8).collect::<Vec<_>>()
            );
            drop(shared);
            collector.collect();
            assert!(collector.try_cleanup().is_ok());
        }
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn remove_folder_track_deletes_descendants_recursively() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let folder = Track::new_folder("folder".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let child = Track::new_folder("child".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        let grandchild = Track::new("grandchild".to_string(), 1, 1, 0, 0, 64, 48_000.0);
        insert_track(&mut engine, folder);
        insert_track(&mut engine, child);
        insert_track(&mut engine, grandchild);

        engine
            .handle_request(Action::TrackSetParent {
                track_name: "child".to_string(),
                parent_name: Some("folder".to_string()),
            })
            .await;
        engine
            .handle_request(Action::TrackSetParent {
                track_name: "grandchild".to_string(),
                parent_name: Some("child".to_string()),
            })
            .await;

        // Drain TrackSetParent notifications so we can inspect the removal notifications.
        while let Ok(Some(_)) =
            tokio::time::timeout(TokioDuration::from_millis(10), client_rx.recv()).await
        {}

        engine
            .handle_request(Action::RemoveTrack("folder".to_string()))
            .await;

        {
            let state = engine.state.lock();
            assert!(
                !state.tracks.contains_key("folder"),
                "folder should have been removed"
            );
            assert!(
                !state.tracks.contains_key("child"),
                "child should have been removed"
            );
            assert!(
                !state.tracks.contains_key("grandchild"),
                "grandchild should have been removed"
            );
        }

        let mut removed_names = Vec::new();
        for _ in 0..3 {
            let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
            if let Ok(Some(Message::Response(Ok(Action::RemoveTrack(name))))) = msg {
                removed_names.push(name);
            }
        }
        assert_eq!(
            removed_names,
            vec!["grandchild", "child", "folder"],
            "descendants should be removed before the folder and clients notified"
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_set_folder_rejects_master_track() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let track = Track::new("master".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        track.is_master.store(true, Ordering::Relaxed);
        insert_track(&mut engine, track);

        engine
            .handle_request_inner(
                Action::TrackSetFolder {
                    track_name: "master".to_string(),
                    is_folder: true,
                },
                false,
            )
            .await;

        {
            let state = engine.state.lock();
            assert!(!state.tracks.get("master").unwrap().lock().is_folder);
        }

        let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
        assert!(
            matches!(msg, Ok(Some(Message::Response(Err(_))))),
            "master track folder conversion should report an error"
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_toggle_master_ignored_for_folder_track() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        insert_track(&mut engine, folder);

        engine
            .handle_request_inner(Action::TrackToggleMaster("folder".to_string()), false)
            .await;

        {
            let state = engine.state.lock();
            assert!(!state.tracks.get("folder").unwrap().lock().is_master());
        }

        let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
        assert!(
            matches!(
                msg,
                Ok(Some(Message::Response(Ok(Action::TrackToggleMaster(ref name)))))
                    if name == "folder"
            ),
            "folder track master toggle should still be echoed to clients: {msg:?}"
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_toggle_master_ignored_for_child_track() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let mut child = Track::new("child".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        child.parent_track = Some("folder".to_string());
        insert_track(&mut engine, child);

        engine
            .handle_request_inner(Action::TrackToggleMaster("child".to_string()), false)
            .await;

        {
            let state = engine.state.lock();
            assert!(!state.tracks.get("child").unwrap().lock().is_master());
        }

        let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
        assert!(
            matches!(
                msg,
                Ok(Some(Message::Response(Ok(Action::TrackToggleMaster(ref name)))))
                    if name == "child"
            ),
            "child track master toggle should still be echoed to clients: {msg:?}"
        );
    }

    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn track_set_parent_rejects_master_track() {
        let (mut engine, mut client_rx) = make_engine_with_client();
        let folder = Track::new_folder("folder".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        insert_track(&mut engine, folder);
        let track = Track::new("master".to_string(), 2, 2, 0, 0, 64, 48_000.0);
        track.is_master.store(true, Ordering::Relaxed);
        insert_track(&mut engine, track);

        engine
            .handle_request_inner(
                Action::TrackSetParent {
                    track_name: "master".to_string(),
                    parent_name: Some("folder".to_string()),
                },
                false,
            )
            .await;

        {
            let state = engine.state.lock();
            assert!(
                state
                    .tracks
                    .get("master")
                    .unwrap()
                    .lock()
                    .parent_track
                    .is_none()
            );
        }

        let msg = tokio::time::timeout(TokioDuration::from_millis(100), client_rx.recv()).await;
        assert!(
            matches!(msg, Ok(Some(Message::Response(Err(_))))),
            "setting master track as folder child should report an error"
        );
    }

    /// Stop is queued (not handled inline) when a hw cycle can be scheduled,
    /// and drains at the cycle boundary with the full silence broadcast:
    /// transport stops, hw worker receives HWSetPlaying(false) AND
    /// HWZeroFillBuffers.
    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn stop_is_queued_and_broadcasts_zero_fill_at_cycle_boundary() {
        let (mut engine, _client_rx) = make_engine_with_client();
        insert_track(
            &mut engine,
            Track::new("track".to_string(), 1, 1, 0, 0, 64, 48_000.0),
        );
        // Simulate an active transport with a hw worker: the stop must
        // queue instead of being handled inline.
        let (worker_tx, mut worker_rx) = channel::<Message>(32);
        engine.hw_worker = Some(WorkerData::new(worker_tx, tokio::spawn(async {})));
        engine.transport.playing = true;

        engine.dispatch_request(Action::Stop).await;

        assert!(
            engine.transport.playing,
            "stop must not be handled inline while a hw cycle can be scheduled"
        );
        assert_eq!(engine.dispatch.pending_requests.len(), 1);
        assert!(matches!(
            engine.dispatch.pending_requests.front(),
            Some(Action::Stop)
        ));

        // Cycle boundary: drain the queue like the HWFinished handler does.
        while let Some(a) = engine.dispatch.pending_requests.pop_front() {
            engine.handle_request(a).await;
        }

        assert!(!engine.transport.playing);
        let mut saw_set_playing_false = false;
        let mut saw_zero_fill = false;
        while let Ok(msg) = worker_rx.try_recv() {
            match msg {
                Message::HWSetPlaying(false) => saw_set_playing_false = true,
                Message::HWZeroFillBuffers => saw_zero_fill = true,
                _ => {}
            }
        }
        assert!(saw_set_playing_false, "HWSetPlaying(false) not sent");
        assert!(saw_zero_fill, "HWZeroFillBuffers not broadcast on stop");
    }

    /// Without an active transport (nothing can schedule a hw cycle), the
    /// queued stop drains immediately.
    #[cfg_attr(
        all(miri, any(target_os = "freebsd", target_os = "macos")),
        ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
    )]
    #[cfg_attr(
        all(miri, target_os = "windows"),
        ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
    )]
    #[tokio::test]
    async fn stop_without_active_transport_is_handled_immediately() {
        let (mut engine, _client_rx) = make_engine_with_client();
        engine.dispatch_request(Action::Stop).await;
        assert!(!engine.transport.playing);
        assert!(engine.dispatch.pending_requests.is_empty());
    }

    /// Device-gated (skips when unavailable; OSS_TEST_DEVICE, default
    /// /dev/dsp5): open the real device, play a tone, stop (queued; the
    /// zero-fill broadcast silences the output), play again — audio must
    /// return (no trigger ioctls, no halt/resync stall).
    #[cfg(feature = "audio")]
    #[cfg_attr(
        miri,
        ignore = "OSS device and filesystem syscalls are not supported by Miri isolation"
    )]
    #[tokio::test]
    async fn oss_play_stop_play_resumes_output() {
        use crate::audio::clip::AudioClip;
        use crate::audio_codec::write_wav_f32;

        let device = std::env::var("OSS_TEST_DEVICE").unwrap_or_else(|_| "/dev/dsp5".to_string());
        let (engine_tx, engine_rx) = channel(16);
        let mut engine = Engine::new(engine_rx, engine_tx);
        let state = engine.state();
        let (client_tx, mut client_rx) = channel(64);
        engine.clients.push(client_tx);
        engine.init().await;

        let tmp_dir = std::env::temp_dir().join("maolan_oss_resume_test");
        std::fs::create_dir_all(&tmp_dir).expect("create engine test directory");
        let wav_path = tmp_dir.join("tone.wav");
        let sample_rate = 48_000u32;
        let clip_samples = sample_rate as usize;
        let mut samples = Vec::with_capacity(clip_samples);
        for i in 0..clip_samples {
            let phase = i as f32 / sample_rate as f32 * 2.0 * std::f32::consts::PI * 440.0;
            samples.push(phase.sin() * 0.5);
        }
        write_wav_f32(&wav_path, &samples, 1, sample_rate).expect("write wav");
        let mut track = Track::new("track".to_string(), 1, 1, 0, 0, 1024, sample_rate as f64);
        let mut clip = AudioClip::new(wav_path.to_string_lossy().to_string(), 0, clip_samples);
        clip.fade_enabled = false;
        track.audio.push_clip(clip);
        track.session_base_dir = Some(tmp_dir.clone());
        insert_track(&mut engine, track);

        let tx = engine.tx.clone();
        let work_handle = tokio::spawn(async move {
            engine.work().await;
        });

        tx.send(Message::Request(Action::OpenAudioDevice {
            device: device.clone(),
            input_device: Some(device.clone()),
            sample_rate_hz: 48_000,
            bits: 32,
            exclusive: false,
            period_frames: 512,
            nperiods: 1,
            sync_mode: false,
            io_latency_calibration: None,
            actual_period_frames: 0,
            input_channels: 0,
            output_channels: 0,
            bytes_per_frame: 0,
            ring_buffer_multiplier: 0,
            auto_open_midi_devices: false,
        }))
        .await
        .unwrap();
        let open_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let open = tokio::time::timeout(std::time::Duration::from_secs(5), client_rx.recv())
                .await
                .expect("timeout opening audio device");
            match open {
                Some(Message::Response(Err(e))) => {
                    eprintln!("audio device {device} unavailable ({e}); skipping");
                    work_handle.abort();
                    return;
                }
                Some(Message::Response(Ok(_))) => break,
                Some(_) if Instant::now() < open_deadline => continue,
                other => panic!("unexpected open response: {other:?}"),
            }
        }

        async fn peak_of(state: &State) -> f32 {
            let state = state.lock();
            state
                .tracks
                .get("track")
                .map(|t| {
                    t.lock()
                        .output_meter_linear()
                        .into_iter()
                        .fold(0.0_f32, f32::max)
                })
                .unwrap_or(0.0)
        }

        async fn wait_peak(
            tx: &tokio::sync::mpsc::Sender<Message>,
            client_rx: &mut tokio::sync::mpsc::Receiver<Message>,
            state: &State,
            what: &str,
        ) -> f32 {
            tx.send(Message::Request(Action::Play))
                .await
                .expect("send play request");
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                let peak = peak_of(state).await;
                if peak > 0.001 {
                    return peak;
                }
                match tokio::time::timeout(std::time::Duration::from_millis(50), client_rx.recv())
                    .await
                {
                    Ok(Some(_)) | Err(_) => {}
                    Ok(None) => panic!("engine test message channel closed"),
                }
            }
            panic!("no audible output {what}");
        }

        tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
            .await
            .unwrap();
        wait_peak(&tx, &mut client_rx, &state, "on first play").await;

        // GUI stop: SetClipPlaybackEnabled + Stop (queued; drains at the
        // next cycle boundary and broadcasts the zero-fill).
        tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
            .await
            .unwrap();
        tx.send(Message::Request(Action::Stop)).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        for _ in 0..8 {
            match tokio::time::timeout(std::time::Duration::from_millis(20), client_rx.recv()).await
            {
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }

        tx.send(Message::Request(Action::SetClipPlaybackEnabled(true)))
            .await
            .unwrap();
        wait_peak(&tx, &mut client_rx, &state, "after stop+play").await;

        tx.send(Message::Request(Action::Quit))
            .await
            .expect("send quit request");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        work_handle.abort();
        std::fs::remove_dir_all(&tmp_dir).expect("remove temporary test directory");
    }
}
