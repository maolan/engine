use super::{binding, controller, note, sysex};
use crate::kind::Kind;
use crate::message::{
    Action, ClipMoveFrom, ClipMoveTo, GlobalMidiLearnTarget, OfflineAutomationTarget,
    SessionMidiLearnTarget, TrackMidiLearnTarget,
};

pub(super) fn undoable_command_instances() -> Vec<Action> {
    let v = vec![
        Action::SetTempo(128.0),
        Action::SetLoopEnabled(true),
        Action::SetLoopRange(Some((0, 48000))),
        Action::SetPunchEnabled(true),
        Action::SetPunchRange(Some((0, 24000))),
        Action::SetMetronomeEnabled(true),
        Action::SetTimeSignature {
            numerator: 3,
            denominator: 4,
        },
        Action::SetTempoMap {
            tempo_points: vec![],
            time_signature_points: vec![],
        },
        Action::SetClipPlaybackEnabled(false),
        Action::SetRecordEnabled(true),
        Action::SetModulators(vec![]),
        Action::SetTrackAutomationLanes {
            track_name: "t1".to_string(),
            lanes: serde_json::Value::Array(vec![]),
            mode: crate::message::TrackAutomationMode::Read,
        },
        Action::TrackAutomationToggleLane {
            track_name: "t1".to_string(),
            target: OfflineAutomationTarget::Volume,
        },
        Action::TrackAutomationInsertPoint {
            track_name: "t1".to_string(),
            target: OfflineAutomationTarget::Volume,
            sample: 8,
            value: 0.5,
        },
        Action::TrackAutomationDeletePoint {
            track_name: "t1".to_string(),
            target: OfflineAutomationTarget::Volume,
            sample: 8,
        },
        Action::TrackAutomationSetMode {
            track_name: "t1".to_string(),
            mode: crate::message::TrackAutomationMode::Write,
        },
        Action::AddTrack {
            name: "t1".to_string(),
            audio_ins: 1,
            midi_ins: 1,
            audio_outs: 1,
            midi_outs: 1,
            folder: false,
            mixosc_addr: None,
        },
        Action::RemoveTrack("t1".to_string()),
        Action::RenameTrack {
            old_name: "t1".to_string(),
            new_name: "t1".to_string(),
        },
        Action::TrackLevel("t1".to_string(), -3.0),
        Action::TrackBalance("t1".to_string(), 0.25),
        Action::TrackToggleArm("t1".to_string()),
        Action::TrackToggleMute("t1".to_string()),
        Action::TrackTogglePhase("t1".to_string()),
        Action::TrackToggleSolo("t1".to_string()),
        Action::TrackToggleMaster("t1".to_string()),
        Action::TrackToggleInputMonitor {
            track_name: "t1".to_string(),
            lane: 0,
        },
        Action::TrackToggleDiskMonitor {
            track_name: "t1".to_string(),
            lane: 0,
        },
        Action::TrackToggleMidiInputMonitor {
            track_name: "t1".to_string(),
            lane: 0,
        },
        Action::TrackToggleMidiDiskMonitor {
            track_name: "t1".to_string(),
            lane: 0,
        },
        Action::TrackSetColor {
            track_name: "t1".to_string(),
            color: None,
        },
        Action::TrackSetExtraLatency {
            track_name: "t1".to_string(),
            input_samples: 32,
            output_samples: 64,
        },
        Action::TrackSetMidiLearnBinding {
            track_name: "t1".to_string(),
            target: TrackMidiLearnTarget::Volume,
            binding: Some(binding(20)),
        },
        Action::SetGlobalMidiLearnBinding {
            target: GlobalMidiLearnTarget::PlayPause,
            binding: Some(binding(21)),
        },
        Action::SetSessionMidiLearnBinding {
            target: SessionMidiLearnTarget::Scene(0),
            binding: Some(binding(22)),
        },
        Action::ClearAllMidiLearnBindings,
        Action::TrackSetFrozen {
            track_name: "t1".to_string(),
            frozen: true,
        },
        Action::TrackSetSessionSlot {
            track_name: "t1".to_string(),
            scene_index: 0,
            clip_id: Some("clip".to_string()),
        },
        Action::TrackSetSessionSlotGroove {
            track_name: "t1".to_string(),
            scene_index: 0,
            groove: Some(crate::groove::GrooveSettings::default()),
        },
        Action::TrackSetSessionSlotPlayEnabled {
            track_name: "t1".to_string(),
            scene_index: 0,
            enabled: true,
        },
        Action::TrackSetSessionSlotStopEnabled {
            track_name: "t1".to_string(),
            scene_index: 0,
            enabled: true,
        },
        Action::TrackSetFolder {
            track_name: "t1".to_string(),
            is_folder: false,
        },
        Action::TrackSetParent {
            track_name: "t1".to_string(),
            parent_name: None,
        },
        Action::TrackToggleFolder {
            track_name: "t1".to_string(),
        },
        Action::TrackAddAudioInput("t1".to_string()),
        Action::TrackAddAudioOutput("t1".to_string()),
        Action::TrackRemoveAudioInput("t1".to_string()),
        Action::TrackRemoveAudioOutput("t1".to_string()),
        Action::AddClip {
            clip_id: "c".to_string(),
            name: "c".to_string(),
            track_name: "t1".to_string(),
            start: 0,
            length: 16,
            offset: 0,
            input_channel: 0,
            muted: false,
            reversed: false,
            groove: None,
            gain_db: 0.0,
            peaks_file: None,
            kind: Kind::Audio,
            fade_enabled: false,
            fade_in_samples: 0,
            fade_out_samples: 0,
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
        },
        Action::AddGroupedClip {
            track_name: "t1".to_string(),
            kind: Kind::Audio,
            audio_clip: None,
            midi_clip: None,
        },
        Action::RemoveClip {
            track_name: "t1".to_string(),
            kind: Kind::Audio,
            clip_indices: vec![0],
        },
        Action::MoveClipToUnused {
            track_name: "t1".to_string(),
            kind: Kind::Audio,
            clip_indices: vec![0],
        },
        Action::RenameClip {
            track_name: "t1".to_string(),
            kind: Kind::Audio,
            clip_index: 0,
            new_name: "n".to_string(),
        },
        Action::SetClipIdentity {
            track_name: "t1".to_string(),
            kind: Kind::Audio,
            clip_index: 0,
            new_id: "id".to_string(),
            new_name: "n".to_string(),
        },
        Action::ClipMove {
            from: ClipMoveFrom {
                track_name: "t1".to_string(),
                clip_index: 0,
            },
            to: ClipMoveTo {
                track_name: "t1".to_string(),
                sample_offset: 32,
                input_channel: 0,
            },
            kind: Kind::Audio,
            copy: false,
        },
        Action::SetClipFade {
            track_name: "t1".to_string(),
            clip_index: 0,
            kind: Kind::Audio,
            fade_enabled: true,
            fade_in_samples: 4,
            fade_out_samples: 4,
        },
        Action::SetClipBounds {
            track_name: "t1".to_string(),
            clip_index: 0,
            kind: Kind::Audio,
            start: 4,
            length: 8,
            offset: 2,
        },
        Action::SetClipMuted {
            track_name: "t1".to_string(),
            kind: Kind::Audio,
            clip_index: 0,
            muted: true,
        },
        Action::SetClipReversed {
            track_name: "t1".to_string(),
            kind: Kind::Audio,
            clip_index: 0,
            reversed: true,
        },
        Action::SetClipSourceName {
            track_name: "t1".to_string(),
            kind: Kind::Audio,
            clip_index: 0,
            name: "s".to_string(),
        },
        #[cfg(feature = "plugins")]
        Action::SetClipPluginGraphJson {
            track_name: "t1".to_string(),
            clip_index: 0,
            plugin_graph_json: None,
        },
        Action::SetClipPitchCorrection {
            track_name: "t1".to_string(),
            clip_index: 0,
            layer_id: None,
            preview_name: None,
            source_name: None,
            source_offset: None,
            source_length: None,
            pitch_correction_points: vec![],
            pitch_correction_frame_likeness: None,
            pitch_correction_inertia_ms: None,
            pitch_correction_formant_compensation: None,
        },
        Action::Connect {
            from_track: "t1".to_string(),
            from_port: 0,
            to_track: "t1".to_string(),
            to_port: 0,
            kind: Kind::Audio,
        },
        Action::Disconnect {
            from_track: "t1".to_string(),
            from_port: 0,
            to_track: "t1".to_string(),
            to_port: 0,
            kind: Kind::Audio,
        },
        #[cfg(feature = "plugins")]
        Action::TrackConnectVst3Audio {
            track_name: "t1".to_string(),
            from_node: crate::message::Vst3GraphNode::TrackInput,
            from_port: 0,
            to_node: crate::message::Vst3GraphNode::TrackOutput,
            to_port: 0,
        },
        #[cfg(feature = "plugins")]
        Action::TrackDisconnectVst3Audio {
            track_name: "t1".to_string(),
            from_node: crate::message::Vst3GraphNode::TrackInput,
            from_port: 0,
            to_node: crate::message::Vst3GraphNode::TrackOutput,
            to_port: 0,
        },
        #[cfg(feature = "plugins")]
        Action::TrackConnectPluginAudio {
            track_name: "t1".to_string(),
            from_node: crate::message::PluginGraphNode::TrackInput,
            from_port: 0,
            to_node: crate::message::PluginGraphNode::TrackOutput,
            to_port: 0,
        },
        #[cfg(feature = "plugins")]
        Action::TrackDisconnectPluginAudio {
            track_name: "t1".to_string(),
            from_node: crate::message::PluginGraphNode::TrackInput,
            from_port: 0,
            to_node: crate::message::PluginGraphNode::TrackOutput,
            to_port: 0,
        },
        #[cfg(feature = "plugins")]
        Action::TrackConnectPluginMidi {
            track_name: "t1".to_string(),
            from_node: crate::message::PluginGraphNode::TrackInput,
            from_port: 0,
            to_node: crate::message::PluginGraphNode::TrackOutput,
            to_port: 0,
        },
        #[cfg(feature = "plugins")]
        Action::TrackDisconnectPluginMidi {
            track_name: "t1".to_string(),
            from_node: crate::message::PluginGraphNode::TrackInput,
            from_port: 0,
            to_node: crate::message::PluginGraphNode::TrackOutput,
            to_port: 0,
        },
        Action::TrackConnectAudio {
            track_name: "t1".to_string(),
            from: crate::message::ConnectableRef::TrackInput,
            from_port: 0,
            to: crate::message::ConnectableRef::TrackOutput,
            to_port: 0,
        },
        Action::TrackDisconnectAudio {
            track_name: "t1".to_string(),
            from: crate::message::ConnectableRef::TrackInput,
            from_port: 0,
            to: crate::message::ConnectableRef::TrackOutput,
            to_port: 0,
        },
        Action::TrackConnectMidi {
            track_name: "t1".to_string(),
            from: crate::message::ConnectableRef::TrackInput,
            from_port: 0,
            to: crate::message::ConnectableRef::TrackOutput,
            to_port: 0,
        },
        Action::TrackDisconnectMidi {
            track_name: "t1".to_string(),
            from: crate::message::ConnectableRef::TrackInput,
            from_port: 0,
            to: crate::message::ConnectableRef::TrackOutput,
            to_port: 0,
        },
        #[cfg(feature = "plugins")]
        Action::TrackLoadClapPlugin {
            track_name: "t1".to_string(),
            plugin_id: "p".to_string(),
            instance_id: None,
        },
        #[cfg(feature = "plugins")]
        Action::TrackUnloadClapPlugin {
            track_name: "t1".to_string(),
            plugin_id: "p".to_string(),
        },
        #[cfg(feature = "plugins")]
        Action::TrackUnloadClapPluginInstance {
            track_name: "t1".to_string(),
            instance_id: 0,
        },
        #[cfg(feature = "plugins")]
        Action::TrackLoadVst3Plugin {
            track_name: "t1".to_string(),
            plugin_id: "p".to_string(),
            instance_id: None,
        },
        #[cfg(feature = "plugins")]
        Action::TrackUnloadVst3PluginInstance {
            track_name: "t1".to_string(),
            instance_id: 0,
        },
        #[cfg(feature = "plugins")]
        Action::TrackSetClapParameter {
            track_name: "t1".to_string(),
            instance_id: 0,
            param_id: 0,
            value: 0.5,
        },
        #[cfg(feature = "plugins")]
        Action::ClipSetClapParameter {
            track_name: "t1".to_string(),
            clip_idx: 0,
            instance_id: 0,
            param_id: 0,
            value: 0.5,
        },
        #[cfg(feature = "plugins")]
        Action::TrackSetVst3Parameter {
            track_name: "t1".to_string(),
            instance_id: 0,
            param_id: 0,
            value: 0.5,
        },
        #[cfg(feature = "plugins")]
        Action::TrackSetPluginBypassed {
            track_name: "t1".to_string(),
            instance_id: 0,
            format: "clap".to_string(),
            bypassed: true,
        },
        Action::ModifyMidiNotes {
            track_name: "t1".to_string(),
            clip_index: 0,
            note_indices: vec![0],
            new_notes: vec![note()],
            old_notes: vec![note()],
        },
        Action::ModifyMidiControllers {
            track_name: "t1".to_string(),
            clip_index: 0,
            controller_indices: vec![0],
            new_controllers: vec![controller()],
            old_controllers: vec![controller()],
        },
        Action::DeleteMidiControllers {
            track_name: "t1".to_string(),
            clip_index: 0,
            controller_indices: vec![0],
            deleted_controllers: vec![(0, controller())],
        },
        Action::InsertMidiControllers {
            track_name: "t1".to_string(),
            clip_index: 0,
            controllers: vec![(0, controller())],
        },
        Action::DeleteMidiNotes {
            track_name: "t1".to_string(),
            clip_index: 0,
            note_indices: vec![0],
            deleted_notes: vec![(0, note())],
        },
        Action::InsertMidiNotes {
            track_name: "t1".to_string(),
            clip_index: 0,
            notes: vec![(0, note())],
        },
        Action::SetMidiSysExEvents {
            track_name: "t1".to_string(),
            clip_index: 0,
            new_sysex_events: vec![sysex()],
            old_sysex_events: vec![sysex()],
        },
    ];
    #[cfg(all(unix, feature = "plugins"))]
    let mut v = v;
    #[cfg(all(unix, feature = "plugins"))]
    v.extend([
        Action::TrackLoadLv2Plugin {
            track_name: "t1".to_string(),
            plugin_uri: "u".to_string(),
            instance_id: None,
        },
        Action::TrackUnloadLv2PluginInstance {
            track_name: "t1".to_string(),
            instance_id: 0,
        },
        Action::TrackSetLv2ControlValue {
            track_name: "t1".to_string(),
            instance_id: 0,
            index: 0,
            value: 0.5,
        },
    ]);
    v
}
