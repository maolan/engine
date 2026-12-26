use super::super::*;

pub(crate) fn undo_should_record(action: &Action) -> bool {
    matches!(
        action,
        Action::AddTrack { .. }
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
            | Action::TrackSetFrozen { .. }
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
            | Action::Connect { .. }
            | Action::Disconnect { .. }
            | Action::TrackConnectAudio { .. }
            | Action::TrackDisconnectAudio { .. }
            | Action::TrackConnectMidi { .. }
            | Action::TrackDisconnectMidi { .. }
    ) || {
        #[cfg(feature = "plugins")]
        {
            matches!(
                action,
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
                    | Action::TrackConnectPluginAudio { .. }
                    | Action::TrackDisconnectPluginAudio { .. }
                    | Action::TrackConnectPluginMidi { .. }
                    | Action::TrackDisconnectPluginMidi { .. }
            )
        }
        #[cfg(not(feature = "plugins"))]
        {
            false
        }
    } || {
        #[cfg(all(unix, feature = "plugins"))]
        {
            matches!(
                action,
                Action::TrackUnloadLv2PluginInstance { .. }
                    | Action::TrackSetLv2ControlValue { .. }
                    | Action::TrackLoadLv2Plugin { .. }
            )
        }
        #[cfg(not(all(unix, feature = "plugins")))]
        {
            false
        }
    } || {
        #[cfg(all(target_os = "macos", feature = "plugins"))]
        {
            matches!(
                action,
                Action::TrackLoadAuPlugin { .. }
                    | Action::TrackUnloadAuPlugin { .. }
                    | Action::TrackUnloadAuPluginInstance { .. }
                    | Action::TrackSetAuParameter { .. }
                    | Action::ClipSetAuParameter { .. }
            )
        }
        #[cfg(not(all(target_os = "macos", feature = "plugins")))]
        {
            false
        }
    }
}
