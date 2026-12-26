use super::{Action, SessionMidiLearnTarget, SessionSlotState};
/// Engine state reports and unsolicited events. Formerly `Action` variants
/// the engine echoed back wrapped in `Ok(...)`; now delivered as
/// `Message::Event`.
///
/// `TransportPosition` here is the engine's position *report*; the seek
/// *command* remains `Action::TransportPosition`.
#[derive(Clone, Debug)]
pub enum Event {
    TransportPositionAt {
        sample: usize,
        after_frames: usize,
    },
    HistoryState {
        dirty: bool,
    },
    Log {
        source: String,
        message: String,
    },
    #[cfg(feature = "plugins")]
    TrackClapStateDirty {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    ClipClapStateDirty {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    SessionMidiLearnTriggered {
        target: SessionMidiLearnTarget,
    },
    SessionRuntimeReport {
        track_name: String,
        scene_index: usize,
        state: SessionSlotState,
        play_position_samples: usize,
        elapsed_samples: usize,
    },
    StepRecordMidiNote {
        device: String,
        channel: u8,
        pitch: u8,
        velocity: u8,
    },
    HWInfo {
        channels: usize,
        rate: usize,
        input: bool,
    },
    #[cfg(feature = "plugins")]
    TrackClapStateSnapshot {
        track_name: String,
        instance_id: usize,
        plugin_id: String,
        state: Box<crate::clap::ClapPluginState>,
    },
    #[cfg(feature = "plugins")]
    ClipClapStateSnapshot {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        plugin_id: String,
        state: Box<crate::clap::ClapPluginState>,
    },
    #[cfg(feature = "plugins")]
    TrackVst3StateSnapshot {
        track_name: String,
        instance_id: usize,
        state: Box<crate::vst3::state::Vst3PluginState>,
    },
    #[cfg(feature = "plugins")]
    ClipVst3StateSnapshot {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        state: Box<crate::vst3::state::Vst3PluginState>,
    },
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackAuStateSnapshot {
        track_name: String,
        instance_id: usize,
        state: Box<crate::au::AuPluginState>,
    },
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    ClipAuStateSnapshot {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        state: Box<crate::au::AuPluginState>,
    },
    #[cfg(all(unix, feature = "plugins"))]
    TrackLv2StateSnapshot {
        track_name: String,
        instance_id: usize,
        state: Vec<u8>,
    },
    #[cfg(all(unix, feature = "plugins"))]
    ClipLv2StateSnapshot {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        state: Vec<u8>,
    },
    #[cfg(feature = "plugins")]
    TrackSnapshotAllClapStatesDone {
        track_name: String,
    },
    #[cfg(feature = "plugins")]
    TrackClapResourceFiles {
        track_name: String,
        instance_id: usize,
        files: Vec<(u32, String)>,
    },
    #[cfg(feature = "plugins")]
    ClipClapResourceFiles {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        files: Vec<(u32, String)>,
    },
    TransportPosition(usize),
    /// Per-track meter report emitted from the throttled meter publish
    /// path. The bulk meter flow is the shared-memory
    /// `meter_snapshot_producer` triple buffer plus
    /// `QueryReply::MeterSnapshot`; this event keeps the message-channel
    /// path honest for clients that only consume `Event`s.
    TrackMeters {
        track_name: String,
        output_db: Vec<f32>,
    },
    /// Playback lead and recording offset calibrated for the open device.
    IoDelayCalibrated {
        measurement_id: u64,
        frames: usize,
        playback_lead: usize,
        record_back: usize,
    },
    /// Cumulative hardware xruns since the current device was opened.
    AudioXruns {
        count: u64,
    },
    /// Live report from the in-engine MTDM latency measurement component
    /// (see `iodelay_node.rs`), emitted about every 250 ms of stream time.
    IoDelayReport {
        measurement_id: u64,
        report: crate::mtdm::IoDelayReport,
    },
    /// Active device-wide calibration used as the baseline for extra latency.
    IoDelayEngineLatency {
        input_frames: usize,
        output_frames: usize,
    },
    /// Engine automation/modulator level echo. The *command* twin (GUI
    /// fader, OSC `/track/automation_level`) remains
    /// `Action::TrackAutomationLevel`.
    TrackAutomationLevel {
        track_name: String,
        level: f32,
    },
    /// Engine automation/modulator balance echo. The *command* twin (GUI
    /// fader, OSC `/track/automation_balance`) remains
    /// `Action::TrackAutomationBalance`.
    TrackAutomationBalance {
        track_name: String,
        balance: f32,
    },
    /// Result of an offline (freeze/export) bounce job. The inner `Action`
    /// is the finished or canceled `TrackOfflineBounce` command (those stay
    /// `Action` variants since the GUI also sends them).
    OfflineBounceFinished(Box<Result<Action, String>>),
}
