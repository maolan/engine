use super::*;
use crate::{connectable::ConnectableRef, kind::Kind, modulator::Modulator};
#[derive(Clone, Debug)]
pub enum Action {
    /// Seek command (jump the playhead). The engine's position *reports*
    /// are `Event::TransportPosition` / `Event::TransportPositionAt`.
    TransportPosition(usize),
    /// Seek with a sub-cycle anchor (OSC command; the report twin lives in
    /// `Event`).
    TransportPositionAt {
        sample: usize,
        after_frames: usize,
    },
    /// Step-recording note input (OSC/hardware command; engine reports use
    /// `Event::StepRecordMidiNote`).
    StepRecordMidiNote {
        device: String,
        channel: u8,
        pitch: u8,
        velocity: u8,
    },
    Quit,
    Log {
        source: String,
        message: String,
    },
    Play,
    Pause,
    Stop,
    SessionPlay,
    JumpToEnd,
    SetLoopEnabled(bool),
    SetLoopRange(Option<(usize, usize)>),
    SetPunchEnabled(bool),
    SetPunchRange(Option<(usize, usize)>),
    SetMetronomeEnabled(bool),
    SetTempo(f64),
    SetTimeSignature {
        numerator: u16,
        denominator: u16,
    },
    SetTempoMap {
        tempo_points: Vec<TempoPoint>,
        time_signature_points: Vec<TimeSignaturePoint>,
    },
    SetOscEnabled(bool),
    SetMidiTimecodeEnabled(bool),
    SetMidiTimecodeOffset(f64),
    SetMidiTimecodeOutput {
        enabled: bool,
        frame_rate: crate::midi::mtc::FrameRate,
    },
    SetMidiClockEnabled(bool),
    SetMidiClockOutput(bool),
    SetClipPlaybackEnabled(bool),
    SetSessionClipPlaybackEnabled(bool),
    SetRecordEnabled(bool),
    SetModulators(Vec<Modulator>),
    SetTrackAutomationLanes {
        track_name: String,
        lanes: serde_json::Value,
        mode: TrackAutomationMode,
    },
    TrackAutomationToggleLane {
        track_name: String,
        target: OfflineAutomationTarget,
    },
    TrackAutomationInsertPoint {
        track_name: String,
        target: OfflineAutomationTarget,
        sample: usize,
        value: f32,
    },
    TrackAutomationDeletePoint {
        track_name: String,
        target: OfflineAutomationTarget,
        sample: usize,
    },
    TrackAutomationSetMode {
        track_name: String,
        mode: TrackAutomationMode,
    },
    SetSessionPath(String),
    BeginHistoryGroup,
    EndHistoryGroup,
    ApplyGroupedActions(Vec<Action>),
    ClearHistory,
    BeginSessionRestore,
    EndSessionRestore,
    /// Create or remove the in-engine MTDM latency measurement component
    /// (the `"iodelay"` session endpoint; see `iodelay_node.rs`). Requires an
    /// open audio device. Not part of undo history.
    IoDelayConfigure {
        enabled: bool,
        gain: f32,
    },
    /// Add an independently routed MTDM measurement input to the active
    /// IO Delay generator.
    IoDelayAddMeasurement {
        measurement_id: u64,
        gain: f32,
    },
    /// Apply a resolved loopback measurement to playback/recording alignment.
    /// Valid until the audio device is reopened; rejected during playback or recording.
    IoDelayCalibrate {
        measurement_id: u64,
    },
    AddTrack {
        name: String,
        audio_ins: usize,
        midi_ins: usize,
        audio_outs: usize,
        midi_outs: usize,
        folder: bool,
        mixosc_addr: Option<String>,
    },
    TrackAddAudioInput(String),
    TrackAddAudioOutput(String),
    TrackRemoveAudioInput(String),
    TrackRemoveAudioOutput(String),
    AddClip {
        clip_id: String,
        name: String,
        track_name: String,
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
        pitch_correction_points: Vec<PitchCorrectionPointData>,
        pitch_correction_frame_likeness: Option<f32>,
        pitch_correction_inertia_ms: Option<u16>,
        pitch_correction_formant_compensation: Option<bool>,
        pitch_correction_detector: PitchCorrectionDetector,
        pitch_correction_mode: PitchCorrectionMode,
        #[cfg(feature = "plugins")]
        plugin_graph_json: Option<serde_json::Value>,
    },
    AddGroupedClip {
        track_name: String,
        kind: Kind,
        audio_clip: Option<Box<AudioClipData>>,
        midi_clip: Option<MidiClipData>,
    },
    RemoveClip {
        track_name: String,
        kind: Kind,
        clip_indices: Vec<usize>,
    },
    MoveClipToUnused {
        track_name: String,
        kind: Kind,
        clip_indices: Vec<usize>,
    },
    DeleteUnusedClips {
        clip_ids: Vec<String>,
    },
    SetUnusedClips {
        audio: Vec<AudioClipData>,
        midi: Vec<MidiClipData>,
    },
    SetClipFade {
        track_name: String,
        clip_index: usize,
        kind: Kind,
        fade_enabled: bool,
        fade_in_samples: usize,
        fade_out_samples: usize,
    },
    SetClipBounds {
        track_name: String,
        clip_index: usize,
        kind: Kind,
        start: usize,
        length: usize,
        offset: usize,
    },
    SyncClipBounds {
        track_name: String,
        clip_index: usize,
        kind: Kind,
        start: usize,
        length: usize,
        offset: usize,
    },
    SetClipMuted {
        track_name: String,
        clip_index: usize,
        kind: Kind,
        muted: bool,
    },
    SetClipReversed {
        track_name: String,
        clip_index: usize,
        kind: Kind,
        reversed: bool,
    },
    SetClipGroove {
        track_name: String,
        clip_index: usize,
        kind: Kind,
        groove: Option<crate::groove::GrooveSettings>,
    },
    SetClipGainDb {
        track_name: String,
        clip_index: usize,
        kind: Kind,
        gain_db: f32,
    },
    #[cfg(feature = "plugins")]
    SetClipPluginGraphJson {
        track_name: String,
        clip_index: usize,
        plugin_graph_json: Option<serde_json::Value>,
    },
    SetClipPitchCorrection {
        track_name: String,
        clip_index: usize,
        layer_id: Option<String>,
        preview_name: Option<String>,
        source_name: Option<String>,
        source_offset: Option<usize>,
        source_length: Option<usize>,
        pitch_correction_points: Vec<PitchCorrectionPointData>,
        pitch_correction_frame_likeness: Option<f32>,
        pitch_correction_inertia_ms: Option<u16>,
        pitch_correction_formant_compensation: Option<bool>,
    },
    RenameClip {
        track_name: String,
        kind: Kind,
        clip_index: usize,
        new_name: String,
    },
    SetClipIdentity {
        track_name: String,
        kind: Kind,
        clip_index: usize,
        new_id: String,
        new_name: String,
    },
    SetClipSourceName {
        track_name: String,
        kind: Kind,
        clip_index: usize,
        name: String,
    },
    RenameTrack {
        old_name: String,
        new_name: String,
    },
    RemoveTrack(String),
    TrackLevel(String, f32),
    TrackBalance(String, f32),
    /// Automation level command (GUI fader / OSC). The engine's automation
    /// *echoes* are `Event::TrackAutomationLevel`.
    TrackAutomationLevel(String, f32),
    /// Automation balance command (GUI fader / OSC). The engine's
    /// automation *echoes* are `Event::TrackAutomationBalance`.
    TrackAutomationBalance(String, f32),
    TrackMidiCc {
        track_name: String,
        channel: u8,
        cc: u8,
        value: u8,
    },
    RequestMeterSnapshot,
    RequestRecordingPeaks,
    RequestTrackList,
    RequestTransportState,
    TrackToggleArm(String),
    TrackToggleMute(String),
    TrackTogglePhase(String),
    TrackToggleSolo(String),
    TrackToggleMaster(String),
    TrackToggleInputMonitor {
        track_name: String,
        lane: usize,
    },
    TrackToggleDiskMonitor {
        track_name: String,
        lane: usize,
    },
    TrackToggleMidiInputMonitor {
        track_name: String,
        lane: usize,
    },
    TrackToggleMidiDiskMonitor {
        track_name: String,
        lane: usize,
    },
    TrackSetColor {
        track_name: String,
        color: Option<TrackColor>,
    },
    TrackSetExtraLatency {
        track_name: String,
        input_samples: usize,
        output_samples: usize,
    },
    TrackArmMidiLearn {
        track_name: String,
        target: TrackMidiLearnTarget,
    },
    GlobalArmMidiLearn {
        target: GlobalMidiLearnTarget,
    },
    SessionArmMidiLearn {
        target: SessionMidiLearnTarget,
    },
    TrackSetMidiLearnBinding {
        track_name: String,
        target: TrackMidiLearnTarget,
        binding: Option<MidiLearnBinding>,
    },
    SetGlobalMidiLearnBinding {
        target: GlobalMidiLearnTarget,
        binding: Option<MidiLearnBinding>,
    },
    SetSessionMidiLearnBinding {
        target: SessionMidiLearnTarget,
        binding: Option<MidiLearnBinding>,
    },
    TrackSetContentKind {
        track_name: String,
        content_kind: crate::message::PitchContentKind,
    },
    TrackSetFolder {
        track_name: String,
        is_folder: bool,
    },
    TrackSetParent {
        track_name: String,
        parent_name: Option<String>,
    },
    TrackToggleFolder {
        track_name: String,
    },
    TrackSetMidiLaneChannel {
        track_name: String,
        lane: usize,
        channel: Option<u8>,
    },
    TrackSetMpeZone {
        track_name: String,
        manager_channel: u8,
        member_count: u8,
    },
    TrackSetMpePitchBendSensitivity {
        track_name: String,
        channel: u8,
        semitones: u8,
    },
    TrackSetFrozen {
        track_name: String,
        frozen: bool,
    },
    TrackSetSessionSlot {
        track_name: String,
        scene_index: usize,
        clip_id: Option<String>,
    },
    TrackSetSessionSlotGroove {
        track_name: String,
        scene_index: usize,
        groove: Option<crate::groove::GrooveSettings>,
    },
    TrackSetSessionSlotPlayEnabled {
        track_name: String,
        scene_index: usize,
        enabled: bool,
    },
    TrackSetSessionSlotStopEnabled {
        track_name: String,
        scene_index: usize,
        enabled: bool,
    },
    TrackOfflineBounce {
        track_name: String,
        output_path: String,
        start_sample: usize,
        length_samples: usize,
        automation_lanes: Vec<OfflineAutomationLane>,
        apply_fader: bool,
    },
    TrackOfflineBounceCancel {
        track_name: String,
    },
    TrackOfflineBounceCancelAll,
    TrackOfflineBounceCanceled {
        track_name: String,
    },
    TrackOfflineBounceProgress {
        track_name: String,
        progress: f32,
        operation: Option<String>,
    },
    /// Render every listed track's output in a single offline pass,
    /// capturing all stems simultaneously like realtime playback.
    StemsOfflineBounce {
        stems: Vec<OfflineBounceStem>,
        mixdown_hw_out_ports: Option<Vec<usize>>,
    },
    /// Terminal report of a completed multi-stem bounce; echoes the stems
    /// (with `output_path` / `length_samples`) so callers can collect them.
    StemsOfflineBounced {
        stems: Vec<OfflineBounceStem>,
    },
    StemsOfflineBounceCanceled,
    StemsOfflineBounceProgress {
        progress: f32,
        operation: Option<String>,
    },
    PianoKey {
        track_name: String,
        note: u8,
        velocity: u8,
        on: bool,
    },
    ModifyMidiNotes {
        track_name: String,
        clip_index: usize,
        note_indices: Vec<usize>,
        new_notes: Vec<MidiNoteData>,
        old_notes: Vec<MidiNoteData>,
    },
    ModifyMidiControllers {
        track_name: String,
        clip_index: usize,
        controller_indices: Vec<usize>,
        new_controllers: Vec<MidiControllerData>,
        old_controllers: Vec<MidiControllerData>,
    },
    DeleteMidiControllers {
        track_name: String,
        clip_index: usize,
        controller_indices: Vec<usize>,
        deleted_controllers: Vec<(usize, MidiControllerData)>,
    },
    InsertMidiControllers {
        track_name: String,
        clip_index: usize,
        controllers: Vec<(usize, MidiControllerData)>,
    },
    DeleteMidiNotes {
        track_name: String,
        clip_index: usize,
        note_indices: Vec<usize>,
        deleted_notes: Vec<(usize, MidiNoteData)>,
    },
    InsertMidiNotes {
        track_name: String,
        clip_index: usize,
        notes: Vec<(usize, MidiNoteData)>,
    },
    SetStepRecording(bool),
    SetMidiSysExEvents {
        track_name: String,
        clip_index: usize,
        new_sysex_events: Vec<MidiRawEventData>,
        old_sysex_events: Vec<MidiRawEventData>,
    },
    TrackClearDefaultPassthrough {
        track_name: String,
    },
    #[cfg(feature = "plugins")]
    #[cfg(feature = "plugins")]
    TrackClearPlugins {
        track_name: String,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    TrackSetLv2PluginState {
        track_name: String,
        instance_id: usize,
        state: Vec<u8>,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    ClipSetLv2PluginState {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        state: Vec<u8>,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    TrackLv2SnapshotState {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    ClipLv2SnapshotState {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    TrackGetLv2PluginControls {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    ClipGetLv2PluginControls {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    TrackGetLv2Midnam {
        track_name: String,
    },
    #[cfg(feature = "plugins")]
    TrackGetClapNoteNames {
        track_name: String,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    TrackSetLv2ControlValue {
        track_name: String,
        instance_id: usize,
        index: u32,
        value: f32,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    ClipSetLv2ControlValue {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        index: u32,
        value: f32,
    },
    #[cfg(feature = "plugins")]
    TrackGetPluginGraph {
        track_name: String,
        include_state: bool,
    },
    #[cfg(feature = "plugins")]
    TrackConnectPluginAudio {
        track_name: String,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    },
    #[cfg(feature = "plugins")]
    TrackConnectPluginMidi {
        track_name: String,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    },
    #[cfg(feature = "plugins")]
    TrackDisconnectPluginAudio {
        track_name: String,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    },
    #[cfg(feature = "plugins")]
    TrackDisconnectPluginMidi {
        track_name: String,
        from_node: PluginGraphNode,
        from_port: usize,
        to_node: PluginGraphNode,
        to_port: usize,
    },
    TrackConnectAudio {
        track_name: String,
        from: ConnectableRef,
        from_port: usize,
        to: ConnectableRef,
        to_port: usize,
    },
    TrackDisconnectAudio {
        track_name: String,
        from: ConnectableRef,
        from_port: usize,
        to: ConnectableRef,
        to_port: usize,
    },
    TrackConnectMidi {
        track_name: String,
        from: ConnectableRef,
        from_port: usize,
        to: ConnectableRef,
        to_port: usize,
    },
    TrackDisconnectMidi {
        track_name: String,
        from: ConnectableRef,
        from_port: usize,
        to: ConnectableRef,
        to_port: usize,
    },
    #[cfg(all(unix, feature = "plugins"))]
    ListLv2Plugins,
    #[cfg(feature = "plugins")]
    ListVst3Plugins,
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    ListAuPlugins,
    #[cfg(feature = "plugins")]
    ListClapPlugins,
    #[cfg(feature = "plugins")]
    ListClapPluginsWithCapabilities,
    #[cfg(feature = "plugins")]
    TrackSetClapParameter {
        track_name: String,
        instance_id: usize,
        param_id: u32,
        value: f64,
    },
    #[cfg(feature = "plugins")]
    ClipSetClapParameter {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        param_id: u32,
        value: f64,
    },
    #[cfg(feature = "plugins")]
    ClipGetClapParameters {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackSetClapParameterAt {
        track_name: String,
        instance_id: usize,
        param_id: u32,
        value: f64,
        frame: u32,
    },
    #[cfg(feature = "plugins")]
    TrackBeginClapParameterEdit {
        track_name: String,
        instance_id: usize,
        param_id: u32,
        frame: u32,
    },
    #[cfg(feature = "plugins")]
    TrackEndClapParameterEdit {
        track_name: String,
        instance_id: usize,
        param_id: u32,
        frame: u32,
    },
    #[cfg(feature = "plugins")]
    TrackGetClapParameters {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackClapSnapshotState {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    ClipClapSnapshotState {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackClapRestoreState {
        track_name: String,
        instance_id: usize,
        state: crate::clap::ClapPluginState,
    },
    #[cfg(feature = "plugins")]
    ClipClapRestoreState {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        state: crate::clap::ClapPluginState,
    },
    #[cfg(feature = "plugins")]
    TrackSnapshotAllClapStates {
        track_name: String,
    },
    #[cfg(feature = "plugins")]
    TrackLoadClapPlugin {
        track_name: String,
        plugin_id: String,
        instance_id: Option<usize>,
    },
    #[cfg(feature = "plugins")]
    TrackUnloadClapPlugin {
        track_name: String,
        plugin_id: String,
    },
    #[cfg(feature = "plugins")]
    TrackUnloadClapPluginInstance {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackShowClapGui {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    ClipShowClapGui {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackLoadVst3Plugin {
        track_name: String,
        plugin_id: String,
        instance_id: Option<usize>,
    },
    #[cfg(feature = "plugins")]
    TrackUnloadVst3Plugin {
        track_name: String,
        plugin_id: String,
    },
    #[cfg(feature = "plugins")]
    TrackUnloadVst3PluginInstance {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackShowVst3Gui {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    ClipShowVst3Gui {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackLoadAuPlugin {
        track_name: String,
        plugin_id: String,
        instance_id: Option<usize>,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackUnloadAuPlugin {
        track_name: String,
        plugin_id: String,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackUnloadAuPluginInstance {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackShowAuGui {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    ClipShowAuGui {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    TrackLoadLv2Plugin {
        track_name: String,
        plugin_uri: String,
        instance_id: Option<usize>,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    TrackUnloadLv2Plugin {
        track_name: String,
        plugin_uri: String,
    },
    #[cfg(unix)]
    #[cfg(all(unix, feature = "plugins"))]
    TrackUnloadLv2PluginInstance {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackShowLv2Gui {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    ClipShowLv2Gui {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackSetPluginResourceDir {
        track_name: String,
        instance_id: usize,
        format: String,
        directory: String,
        shared: bool,
    },
    #[cfg(feature = "plugins")]
    TrackClapCollectResources {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    ClipSetPluginResourceDir {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        format: String,
        directory: String,
        shared: bool,
    },
    #[cfg(feature = "plugins")]
    ClipClapCollectResources {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackGetVst3Graph {
        track_name: String,
    },
    #[cfg(feature = "plugins")]
    TrackSetVst3Parameter {
        track_name: String,
        instance_id: usize,
        param_id: u32,
        value: f32,
    },
    #[cfg(feature = "plugins")]
    ClipSetVst3Parameter {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        param_id: u32,
        value: f32,
    },
    #[cfg(feature = "plugins")]
    TrackSetPluginBypassed {
        track_name: String,
        instance_id: usize,
        format: String,
        bypassed: bool,
    },
    #[cfg(feature = "plugins")]
    TrackGetVst3Parameters {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    ClipGetVst3Parameters {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackVst3SnapshotState {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    ClipVst3SnapshotState {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(feature = "plugins")]
    TrackVst3RestoreState {
        track_name: String,
        instance_id: usize,
        state: crate::vst3::state::Vst3PluginState,
    },
    #[cfg(feature = "plugins")]
    ClipVst3RestoreState {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        state: crate::vst3::state::Vst3PluginState,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackSetAuParameter {
        track_name: String,
        instance_id: usize,
        param_index: u32,
        value: f32,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    ClipSetAuParameter {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        param_index: u32,
        value: f32,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackGetAuParameters {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    ClipGetAuParameters {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackAuSnapshotState {
        track_name: String,
        instance_id: usize,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    ClipAuSnapshotState {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackAuRestoreState {
        track_name: String,
        instance_id: usize,
        state: crate::au::AuPluginState,
    },
    #[cfg(target_os = "macos")]
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    ClipAuRestoreState {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        state: crate::au::AuPluginState,
    },
    #[cfg(feature = "plugins")]
    TrackConnectVst3Audio {
        track_name: String,
        from_node: Vst3GraphNode,
        from_port: usize,
        to_node: Vst3GraphNode,
        to_port: usize,
    },
    #[cfg(feature = "plugins")]
    TrackDisconnectVst3Audio {
        track_name: String,
        from_node: Vst3GraphNode,
        from_port: usize,
        to_node: Vst3GraphNode,
        to_port: usize,
    },
    ClipMove {
        kind: Kind,
        from: ClipMoveFrom,
        to: ClipMoveTo,
        copy: bool,
    },
    Connect {
        from_track: String,
        from_port: usize,
        to_track: String,
        to_port: usize,
        kind: Kind,
    },
    Disconnect {
        from_track: String,
        from_port: usize,
        to_track: String,
        to_port: usize,
        kind: Kind,
    },
    OpenAudioDevice {
        device: String,
        input_device: Option<String>,
        sample_rate_hz: i32,
        bits: i32,
        exclusive: bool,
        period_frames: usize,
        nperiods: usize,
        sync_mode: bool,
        /// Optional measured (input, output) totals, replacing backend latency estimates.
        io_latency_calibration: Option<(usize, usize)>,
        actual_period_frames: usize,
        input_channels: usize,
        output_channels: usize,
        bytes_per_frame: usize,
        /// Ring capacity multiplier for streaming clip playback, in periods
        /// per channel ring. 0 means the default (8); clamped to 2..=32.
        ring_buffer_multiplier: usize,
        /// Whether opening the audio device should also auto-open every
        /// discovered MIDI hardware device. Applications that never use
        /// MIDI (e.g. the audio player) should pass false so they don't
        /// grab MIDI nodes other programs may need.
        auto_open_midi_devices: bool,
    },
    JackAddAudioInputPort,
    JackRemoveAudioInputPort(usize),
    JackAddAudioOutputPort,
    JackRemoveAudioOutputPort(usize),
    JackGetGraph,
    JackConnect {
        source: String,
        destination: String,
    },
    JackDisconnect {
        source: String,
        destination: String,
    },
    OpenMidiInputDevice(String),
    OpenMidiOutputDevice(String),
    RequestSessionDiagnostics,
    RequestMidiLearnMappingsReport,
    ClearAllMidiLearnBindings,
    MarkHistorySavePoint,
    Undo,
    Redo,
    Session(SessionAction),
    Panic,
}
