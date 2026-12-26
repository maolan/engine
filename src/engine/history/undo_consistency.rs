//! Phase 4 consistency test: every `Action` variant must be classifiable
//! (an undoable command XOR intentionally ignored for undo), and every
//! command the history pipeline records must produce a non-`None`
//! inverse. Adding a new `Action` variant without updating the matches
//! below panics here instead of silently breaking undo.
use crate::audio::clip::AudioClip;
use crate::engine::Engine;
use crate::history::{create_inverse_actions, should_record};
use crate::message::{
    Action, MidiControllerData, MidiLearnBinding, MidiNoteData, MidiRawEventData,
};
use crate::midi::clip::MIDIClip;
use crate::state::State;
use crate::track::Track;

fn binding(cc: u8) -> MidiLearnBinding {
    MidiLearnBinding {
        device: Some("midi".to_string()),
        channel: 1,
        cc,
    }
}

fn fixture_state() -> State {
    let track = Track::new("t1".to_string(), 1, 1, 1, 1, 64, 48_000.0);
    track
        .audio
        .push_clip(AudioClip::new("a.wav".to_string(), 0, 16));
    track
        .midi
        .push_clip(MIDIClip::new("m.mid".to_string(), 0, 16));
    // An automation lane with a point at sample 8 so point-delete
    // inverses have an old value to restore.
    let mut track = track;
    track.automation_lanes = serde_json::to_value(vec![crate::message::OfflineAutomationLane {
        target: crate::message::OfflineAutomationTarget::Volume,
        visible: true,
        points: vec![crate::message::OfflineAutomationPoint {
            sample: 8,
            value: 0.5,
        }],
    }])
    .unwrap();
    let mut state = State::default();
    state
        .tracks
        .insert("t1".to_string(), std::sync::Arc::new(track));
    state
}

/// One instance of every undoable command (recordable by the history
/// pipeline). Patterns only classify; these instances feed the inverse
/// assertions, so payloads reference the fixture track "t1" / clip 0.
fn note() -> MidiNoteData {
    MidiNoteData {
        start_sample: 0,
        length_samples: 4,
        pitch: 60,
        velocity: 100,
        channel: 0,
        mpe: Default::default(),
    }
}

fn controller() -> MidiControllerData {
    MidiControllerData {
        sample: 0,
        controller: 1,
        value: 64,
        channel: 0,
    }
}

fn sysex() -> MidiRawEventData {
    MidiRawEventData {
        sample: 0,
        data: vec![0xF0, 0xF7],
    }
}

/// Recordable commands whose inverse legitimately requires an
/// out-of-process plugin instance (or loaded plugin state) that an
/// in-process fixture cannot hold. For these the pipeline correctly
/// declines to record when the target instance is absent, so only the
/// record/ignore classification is asserted.
fn fixture_limited(action: &Action) -> bool {
    #[cfg(not(feature = "plugins"))]
    let _ = action;
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    if matches!(
        action,
        Action::TrackUnloadAuPluginInstance { .. } | Action::TrackSetAuParameter { .. }
    ) {
        return true;
    }
    #[cfg(feature = "plugins")]
    {
        let limited = matches!(
            action,
            Action::TrackUnloadClapPlugin { .. }
                | Action::TrackUnloadClapPluginInstance { .. }
                | Action::TrackUnloadVst3PluginInstance { .. }
                | Action::TrackSetClapParameter { .. }
                | Action::ClipSetClapParameter { .. }
                | Action::TrackSetVst3Parameter { .. }
                | Action::TrackSetPluginBypassed { .. }
        );
        if limited {
            return true;
        }
    }
    #[cfg(all(unix, feature = "plugins"))]
    let limited = matches!(
        action,
        Action::TrackLoadLv2Plugin { .. }
            | Action::TrackUnloadLv2PluginInstance { .. }
            | Action::TrackSetLv2ControlValue { .. }
    );
    #[cfg(not(all(unix, feature = "plugins")))]
    let limited = false;
    limited
}

#[test]
fn undo_consistency_commands_are_recordable_with_inverses() {
    let state = fixture_state();
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let engine = Engine::new(rx, tx);
    for action in undoable_command_instances() {
        assert!(
            is_undoable_command(&action),
            "{action:?} must be classified as an undoable command"
        );
        if fixture_limited(&action) {
            // Correctly declines to record when the out-of-process
            // plugin instance the inverse would restore is absent.
            continue;
        }
        let engine_state_inverse = engine
            .undo_engine_state_inverse_transport(&action)
            .or_else(|| engine.undo_engine_state_inverse_recording(&action))
            .or_else(|| engine.undo_engine_state_inverse_midi(&action))
            .or_else(|| engine.undo_engine_state_inverse_automation(&action));
        let recorded = (should_record(&action)
            && create_inverse_actions(&action, &state).is_some())
            || engine_state_inverse.is_some();
        assert!(
            recorded,
            "{action:?} is an undoable command but the history pipeline produced no inverse"
        );
        let inverse = create_inverse_actions(&action, &state).or(engine_state_inverse);
        assert!(
            inverse.is_some(),
            "{action:?} should_record = {} but its inverse is None",
            should_record(&action),
        );
    }
}

/// Classification registry: every `Action` variant must appear exactly
/// once, as either an undoable command (`true`) or an action that is
/// intentionally never recorded (`false`). The catch-all panics when a
/// variant is added without a decision, so future additions fail tests
/// instead of silently breaking undo.
fn is_undoable_command(action: &Action) -> bool {
    match action {
        Action::SetTempo(_)
        | Action::SetLoopEnabled(_)
        | Action::SetLoopRange(_)
        | Action::SetPunchEnabled(_)
        | Action::SetPunchRange(_)
        | Action::SetMetronomeEnabled(_)
        | Action::SetTimeSignature { .. }
        | Action::SetTempoMap { .. }
        | Action::SetModulators(_)
        | Action::SetTrackAutomationLanes { .. }
        | Action::TrackAutomationToggleLane { .. }
        | Action::TrackAutomationInsertPoint { .. }
        | Action::TrackAutomationDeletePoint { .. }
        | Action::TrackAutomationSetMode { .. }
        | Action::AddTrack { .. }
        | Action::RemoveTrack(_)
        | Action::RenameTrack { .. }
        | Action::TrackLevel(_, _)
        | Action::TrackBalance(_, _)
        | Action::TrackToggleArm(_)
        | Action::TrackToggleMute(_)
        | Action::TrackTogglePhase(_)
        | Action::TrackToggleSolo(_)
        | Action::TrackToggleInputMonitor { .. }
        | Action::TrackToggleDiskMonitor { .. }
        | Action::TrackToggleMidiInputMonitor { .. }
        | Action::TrackToggleMidiDiskMonitor { .. }
        | Action::TrackSetColor { .. }
        | Action::TrackSetExtraLatency { .. }
        | Action::TrackSetMidiLearnBinding { .. }
        | Action::SetGlobalMidiLearnBinding { .. }
        | Action::SetSessionMidiLearnBinding { .. }
        | Action::TrackSetFrozen { .. }
        | Action::TrackSetSessionSlot { .. }
        | Action::TrackSetSessionSlotGroove { .. }
        | Action::TrackSetSessionSlotPlayEnabled { .. }
        | Action::TrackSetSessionSlotStopEnabled { .. }
        | Action::TrackSetContentKind { .. }
        | Action::TrackSetFolder { .. }
        | Action::TrackSetParent { .. }
        | Action::TrackToggleFolder { .. }
        | Action::TrackToggleMaster(_)
        | Action::TrackAddAudioInput(_)
        | Action::TrackAddAudioOutput(_)
        | Action::TrackRemoveAudioInput(_)
        | Action::TrackRemoveAudioOutput(_)
        | Action::AddClip { .. }
        | Action::AddGroupedClip { .. }
        | Action::RemoveClip { .. }
        | Action::MoveClipToUnused { .. }
        | Action::RenameClip { .. }
        | Action::SetClipIdentity { .. }
        | Action::ClipMove { .. }
        | Action::SetClipFade { .. }
        | Action::SetClipBounds { .. }
        | Action::SetClipMuted { .. }
        | Action::SetClipReversed { .. }
        | Action::SetClipGroove { .. }
        | Action::SetClipSourceName { .. }
        | Action::SetClipPitchCorrection { .. }
        | Action::ClearAllMidiLearnBindings
        | Action::Connect { .. }
        | Action::Disconnect { .. }
        | Action::ModifyMidiNotes { .. }
        | Action::ModifyMidiControllers { .. }
        | Action::DeleteMidiControllers { .. }
        | Action::InsertMidiControllers { .. }
        | Action::DeleteMidiNotes { .. }
        | Action::InsertMidiNotes { .. }
        | Action::SetMidiSysExEvents { .. }
        | Action::TrackConnectAudio { .. }
        | Action::TrackDisconnectAudio { .. }
        | Action::TrackConnectMidi { .. }
        | Action::TrackDisconnectMidi { .. }
        | Action::SetClipPlaybackEnabled(_)
        | Action::SetRecordEnabled(_) => true,
        #[cfg(feature = "plugins")]
        Action::SetClipPluginGraphJson { .. }
        | Action::TrackConnectVst3Audio { .. }
        | Action::TrackDisconnectVst3Audio { .. }
        | Action::TrackLoadClapPlugin { .. }
        | Action::TrackUnloadClapPlugin { .. }
        | Action::TrackUnloadClapPluginInstance { .. }
        | Action::TrackLoadVst3Plugin { .. }
        | Action::TrackUnloadVst3PluginInstance { .. }
        | Action::TrackSetClapParameter { .. }
        | Action::ClipSetClapParameter { .. }
        | Action::TrackSetVst3Parameter { .. }
        | Action::TrackSetPluginBypassed { .. }
        | Action::TrackUnloadVst3Plugin { .. }
        | Action::ClipSetVst3Parameter { .. }
        | Action::TrackConnectPluginAudio { .. }
        | Action::TrackDisconnectPluginAudio { .. }
        | Action::TrackConnectPluginMidi { .. }
        | Action::TrackDisconnectPluginMidi { .. } => true,
        #[cfg(all(unix, feature = "plugins"))]
        Action::TrackLoadLv2Plugin { .. }
        | Action::TrackUnloadLv2PluginInstance { .. }
        | Action::TrackSetLv2ControlValue { .. } => true,
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        Action::TrackLoadAuPlugin { .. }
        | Action::TrackUnloadAuPlugin { .. }
        | Action::TrackUnloadAuPluginInstance { .. }
        | Action::TrackSetAuParameter { .. }
        | Action::ClipSetAuParameter { .. } => true,

        // Intentionally never recorded: transport commands, queries and
        // their echo responses, realtime echoes, history control, session
        // runtime actions, device/JACK control, and GUI/plugin responses.
        Action::Quit
        | Action::Play
        | Action::Pause
        | Action::Stop
        | Action::SessionPlay
        | Action::TransportPosition(_)
        | Action::JumpToEnd
        | Action::SetOscEnabled(_)
        | Action::SetMidiTimecodeEnabled(_)
        | Action::SetMidiTimecodeOffset(_)
        | Action::SetMidiTimecodeOutput { .. }
        | Action::SetMidiClockEnabled(_)
        | Action::SetMidiClockOutput(_)
        | Action::SetSessionClipPlaybackEnabled(_)
        | Action::SetStepRecording(_)
        | Action::Panic
        | Action::Session(_)
        | Action::SetSessionPath(_)
        | Action::BeginHistoryGroup
        | Action::EndHistoryGroup
        | Action::ApplyGroupedActions(_)
        | Action::ClearHistory
        | Action::BeginSessionRestore
        | Action::EndSessionRestore
        | Action::MarkHistorySavePoint
        | Action::Undo
        | Action::Redo
        | Action::TrackAutomationLevel(_, _)
        | Action::TrackAutomationBalance(_, _)
        | Action::TrackMidiCc { .. }
        | Action::RequestMeterSnapshot
        | Action::RequestRecordingPeaks
        | Action::RequestTrackList
        | Action::RequestTransportState
        | Action::TrackArmMidiLearn { .. }
        | Action::GlobalArmMidiLearn { .. }
        | Action::SessionArmMidiLearn { .. }
        | Action::TrackSetMidiLaneChannel { .. }
        | Action::TrackSetMpeZone { .. }
        | Action::TrackSetMpePitchBendSensitivity { .. }
        | Action::DeleteUnusedClips { .. }
        | Action::SetUnusedClips { .. }
        | Action::SetClipGainDb { .. }
        | Action::SyncClipBounds { .. }
        | Action::TrackOfflineBounce { .. }
        | Action::TrackOfflineBounceCancel { .. }
        | Action::TrackOfflineBounceCancelAll
        | Action::TrackOfflineBounceCanceled { .. }
        | Action::TrackOfflineBounceProgress { .. }
        | Action::StemsOfflineBounce { .. }
        | Action::StemsOfflineBounced { .. }
        | Action::StemsOfflineBounceCanceled
        | Action::StemsOfflineBounceProgress { .. }
        | Action::PianoKey { .. }
        | Action::TrackClearDefaultPassthrough { .. }
        | Action::OpenAudioDevice { .. }
        | Action::JackAddAudioInputPort
        | Action::JackRemoveAudioInputPort(_)
        | Action::JackAddAudioOutputPort
        | Action::JackRemoveAudioOutputPort(_)
        | Action::JackGetGraph
        | Action::JackConnect { .. }
        | Action::JackDisconnect { .. }
        | Action::OpenMidiInputDevice(_)
        | Action::OpenMidiOutputDevice(_)
        | Action::RequestSessionDiagnostics
        | Action::RequestMidiLearnMappingsReport
        | Action::TransportPositionAt { .. }
        | Action::StepRecordMidiNote { .. }
        | Action::Log { .. }
        | Action::IoDelayCalibrate { .. }
        | Action::IoDelayConfigure { .. }
        | Action::IoDelayAddMeasurement { .. } => false,

        // Plugin query/GUI/state actions are never recorded (they are
        // queries or echoes, not document mutations).
        #[cfg(feature = "plugins")]
        Action::TrackClearPlugins { .. }
        | Action::ListVst3Plugins
        | Action::ListClapPlugins
        | Action::ListClapPluginsWithCapabilities
        | Action::TrackGetPluginGraph { .. }
        | Action::TrackGetClapNoteNames { .. }
        | Action::TrackShowClapGui { .. }
        | Action::ClipShowClapGui { .. }
        | Action::TrackShowVst3Gui { .. }
        | Action::ClipShowVst3Gui { .. }
        | Action::TrackShowLv2Gui { .. }
        | Action::ClipShowLv2Gui { .. }
        | Action::TrackSetPluginResourceDir { .. }
        | Action::TrackClapCollectResources { .. }
        | Action::ClipSetPluginResourceDir { .. }
        | Action::ClipClapCollectResources { .. }
        | Action::ClipGetClapParameters { .. }
        | Action::TrackSetClapParameterAt { .. }
        | Action::TrackBeginClapParameterEdit { .. }
        | Action::TrackEndClapParameterEdit { .. }
        | Action::TrackGetClapParameters { .. }
        | Action::TrackClapSnapshotState { .. }
        | Action::ClipClapSnapshotState { .. }
        | Action::TrackClapRestoreState { .. }
        | Action::ClipClapRestoreState { .. }
        | Action::TrackSnapshotAllClapStates { .. }
        | Action::TrackGetVst3Graph { .. }
        | Action::TrackGetVst3Parameters { .. }
        | Action::ClipGetVst3Parameters { .. }
        | Action::TrackVst3SnapshotState { .. }
        | Action::ClipVst3SnapshotState { .. }
        | Action::TrackVst3RestoreState { .. }
        | Action::ClipVst3RestoreState { .. } => false,

        // LV2 actions exist only on Unix (LV2 support is not built on
        // Windows).
        #[cfg(all(unix, feature = "plugins"))]
        Action::ListLv2Plugins
        | Action::TrackGetLv2Midnam { .. }
        | Action::TrackUnloadLv2Plugin { .. }
        | Action::TrackSetLv2PluginState { .. }
        | Action::ClipSetLv2PluginState { .. }
        | Action::ClipSetLv2ControlValue { .. }
        | Action::TrackLv2SnapshotState { .. }
        | Action::ClipLv2SnapshotState { .. }
        | Action::TrackGetLv2PluginControls { .. }
        | Action::ClipGetLv2PluginControls { .. } => false,

        // AU actions exist only on macOS (AUv2 support is not built on
        // other platforms).
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        Action::ListAuPlugins
        | Action::TrackShowAuGui { .. }
        | Action::ClipShowAuGui { .. }
        | Action::TrackGetAuParameters { .. }
        | Action::ClipGetAuParameters { .. }
        | Action::TrackAuSnapshotState { .. }
        | Action::ClipAuSnapshotState { .. }
        | Action::TrackAuRestoreState { .. }
        | Action::ClipAuRestoreState { .. } => false,
    }
}

#[test]
fn undo_consistency_classification_registry_is_exhaustive() {
    for action in undoable_command_instances() {
        assert!(
            is_undoable_command(&action),
            "{action:?} must be classified as an undoable command"
        );
    }
}

use registry::undoable_command_instances;
mod registry;
