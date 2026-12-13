use super::*;

impl Engine {
    pub(crate) async fn handle_plugin_request(&mut self, a: Action) -> bool {
        match a {
            Action::TrackClearPlugins { .. } => {
                if Self::box_bool(self.handle_track_clear_plugins(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::TrackSetLv2PluginState { .. } => {
                if Self::box_bool(self.handle_track_set_lv2_plugin_state(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::ClipSetLv2PluginState { ref track_name, .. } => {
                self.notify_clients(Err(format!(
                    "Track '{}': clip LV2 plugin state changes are not supported",
                    track_name
                )))
                .await;
            }
            Action::TrackGetClapNoteNames { .. } => {
                if Self::box_bool(self.handle_track_get_clap_note_names(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::TrackGetLv2Midnam { .. } => {
                if Self::box_bool(self.handle_track_get_lv2_midnam(a.clone())).await {
                    return true;
                }
            }
            Action::TrackGetPluginGraph { .. } => {
                if Self::box_bool(self.handle_track_get_plugin_graph(a.clone())).await {
                    return true;
                }
            }
            Action::TrackConnectPluginAudio { .. } => {
                if Self::box_bool(self.handle_track_connect_plugin_audio(a.clone())).await {
                    return true;
                }
            }
            Action::TrackConnectPluginMidi { .. } => {
                if Self::box_bool(self.handle_track_connect_plugin_midi(a.clone())).await {
                    return true;
                }
            }
            Action::TrackDisconnectPluginAudio { .. } => {
                if Self::box_bool(self.handle_track_disconnect_plugin_audio(a.clone())).await {
                    return true;
                }
            }
            Action::TrackDisconnectPluginMidi { .. } => {
                if Self::box_bool(self.handle_track_disconnect_plugin_midi(a.clone())).await {
                    return true;
                }
            }
            Action::TrackConnectAudio { .. } => {
                if Self::box_bool(self.handle_track_connect_audio(a.clone())).await {
                    return true;
                }
            }
            Action::TrackDisconnectAudio { .. } => {
                if Self::box_bool(self.handle_track_disconnect_audio(a.clone())).await {
                    return true;
                }
            }
            Action::TrackConnectMidi { .. } => {
                if Self::box_bool(self.handle_track_connect_midi(a.clone())).await {
                    return true;
                }
            }
            Action::TrackDisconnectMidi { .. } => {
                if Self::box_bool(self.handle_track_disconnect_midi(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::ListLv2Plugins => {
                if Self::box_bool(self.handle_list_lv2_plugins(a.clone())).await {
                    return true;
                }
            }
            Action::ListVst3Plugins => {
                if Self::box_bool(self.handle_list_vst3_plugins(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::ListAuPlugins => {
                if Self::box_bool(self.handle_list_au_plugins(a.clone())).await {
                    return true;
                }
            }
            Action::ListClapPlugins => {
                if Self::box_bool(self.handle_list_clap_plugins(a.clone())).await {
                    return true;
                }
            }
            Action::ListClapPluginsWithCapabilities => {
                if self
                    .handle_list_clap_plugins_with_capabilities(a.clone())
                    .await
                {
                    return true;
                }
            }
            Action::TrackLoadClapPlugin {
                ref track_name,
                ref plugin_id,
                instance_id,
            } => {
                if self
                    .handle_track_load_clap_plugin(
                        track_name.as_str(),
                        plugin_id.as_str(),
                        instance_id,
                    )
                    .await
                {
                    return true;
                }
            }
            Action::TrackUnloadClapPlugin {
                ref track_name,
                ref plugin_id,
            } => {
                if self
                    .handle_track_unload_clap_plugin(track_name.as_str(), plugin_id.as_str())
                    .await
                {
                    return true;
                }
            }
            Action::TrackUnloadClapPluginInstance {
                ref track_name,
                instance_id,
            } => {
                if self
                    .handle_track_unload_clap_plugin_instance(track_name.as_str(), instance_id)
                    .await
                {
                    return true;
                }
            }
            Action::TrackShowClapGui { .. } => {
                if Self::box_bool(self.handle_track_show_clap_gui(a.clone())).await {
                    return true;
                }
            }
            Action::ClipShowClapGui { .. } => {
                if Self::box_bool(self.handle_clip_show_clap_gui(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::TrackLoadAuPlugin {
                ref track_name,
                ref plugin_id,
                instance_id,
            } => {
                if self
                    .handle_track_load_au_plugin(track_name, plugin_id, instance_id)
                    .await
                {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::TrackUnloadAuPlugin {
                ref track_name,
                ref plugin_id,
            } => {
                if self
                    .handle_track_unload_au_plugin(track_name, plugin_id)
                    .await
                {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::TrackUnloadAuPluginInstance {
                ref track_name,
                instance_id,
            } => {
                if self
                    .handle_track_unload_au_plugin_instance(track_name, instance_id)
                    .await
                {
                    return true;
                }
            }
            Action::TrackLoadVst3Plugin {
                ref track_name,
                ref plugin_id,
                instance_id,
            } => {
                if self
                    .handle_track_load_vst3_plugin(
                        track_name.as_str(),
                        plugin_id.as_str(),
                        instance_id,
                    )
                    .await
                {
                    return true;
                }
            }
            Action::TrackUnloadVst3Plugin {
                ref track_name,
                ref plugin_id,
            } => {
                if self
                    .handle_track_unload_vst3_plugin(track_name.as_str(), plugin_id.as_str())
                    .await
                {
                    return true;
                }
            }
            Action::TrackUnloadVst3PluginInstance {
                ref track_name,
                instance_id,
            } => {
                if self
                    .handle_track_unload_vst3_plugin_instance(track_name.as_str(), instance_id)
                    .await
                {
                    return true;
                }
            }
            Action::TrackShowVst3Gui { .. } => {
                if Self::box_bool(self.handle_track_show_vst3_gui(a.clone())).await {
                    return true;
                }
            }
            Action::ClipShowVst3Gui { .. } => {
                if Self::box_bool(self.handle_clip_show_vst3_gui(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::TrackShowAuGui { .. } => {
                if Self::box_bool(self.handle_track_show_au_gui(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::ClipShowAuGui { .. } => {
                if Self::box_bool(self.handle_clip_show_au_gui(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::TrackLoadLv2Plugin {
                ref track_name,
                ref plugin_uri,
                instance_id,
            } => {
                if self
                    .handle_track_load_lv2_plugin(
                        track_name.as_str(),
                        plugin_uri.as_str(),
                        instance_id,
                    )
                    .await
                {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::TrackUnloadLv2Plugin {
                ref track_name,
                ref plugin_uri,
            } => {
                if self
                    .handle_track_unload_lv2_plugin(track_name.as_str(), plugin_uri.as_str())
                    .await
                {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::TrackUnloadLv2PluginInstance {
                ref track_name,
                instance_id,
            } => {
                if self
                    .handle_track_unload_lv2_plugin_instance(track_name.as_str(), instance_id)
                    .await
                {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::TrackShowLv2Gui { .. } => {
                if Self::box_bool(self.handle_track_show_lv2_gui(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::ClipShowLv2Gui { .. } => {
                if Self::box_bool(self.handle_clip_show_lv2_gui(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetPluginResourceDir { .. } => {
                if Self::box_bool(self.handle_track_set_plugin_resource_dir(a.clone())).await {
                    return true;
                }
            }
            Action::TrackClapCollectResources { .. } => {
                if Self::box_bool(self.handle_track_clap_collect_resources(a.clone())).await {
                    return true;
                }
            }
            Action::ClipSetPluginResourceDir { .. } => {
                if Self::box_bool(self.handle_clip_set_plugin_resource_dir(a.clone())).await {
                    return true;
                }
            }
            Action::ClipClapCollectResources { .. } => {
                if Self::box_bool(self.handle_clip_clap_collect_resources(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetClapParameter { .. } => {
                if Self::box_bool(self.handle_track_set_clap_parameter(a.clone())).await {
                    return true;
                }
            }
            Action::ClipSetClapParameter { .. } => {
                if Self::box_bool(self.handle_clip_set_clap_parameter(a.clone())).await {
                    return true;
                }
            }
            Action::ClipGetClapParameters { .. } => {
                if Self::box_bool(self.handle_clip_get_clap_parameters(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetClapParameterAt { .. } => {
                if Self::box_bool(self.handle_track_set_clap_parameter_at(a.clone())).await {
                    return true;
                }
            }
            Action::TrackBeginClapParameterEdit { .. } => {
                if Self::box_bool(self.handle_track_begin_clap_parameter_edit(a.clone())).await {
                    return true;
                }
            }
            Action::TrackEndClapParameterEdit { .. } => {
                if Self::box_bool(self.handle_track_end_clap_parameter_edit(a.clone())).await {
                    return true;
                }
            }
            Action::TrackGetClapParameters { .. } => {
                if Self::box_bool(self.handle_track_get_clap_parameters(a.clone())).await {
                    return true;
                }
            }
            Action::TrackClapSnapshotState { .. } => {
                if Self::box_bool(self.handle_track_clap_snapshot_state(a.clone())).await {
                    return true;
                }
            }
            Action::ClipClapSnapshotState { .. } => {
                if Self::box_bool(self.handle_clip_clap_snapshot_state(a.clone())).await {
                    return true;
                }
            }
            Action::TrackClapRestoreState { .. } => {
                if Self::box_bool(self.handle_track_clap_restore_state(a.clone())).await {
                    return true;
                }
            }
            Action::ClipClapRestoreState { .. } => {
                if Self::box_bool(self.handle_clip_clap_restore_state(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSnapshotAllClapStates { .. } => {
                if Self::box_bool(self.handle_track_snapshot_all_clap_states(a.clone())).await {
                    return true;
                }
            }
            Action::TrackGetVst3Graph { .. } => {
                if Self::box_bool(self.handle_track_get_vst3_graph(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetVst3Parameter { .. } => {
                if Self::box_bool(self.handle_track_set_vst3_parameter(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::TrackSetAuParameter { .. } => {
                if Self::box_bool(self.handle_track_set_au_parameter(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::ClipSetAuParameter { .. } => {
                if Self::box_bool(self.handle_clip_set_au_parameter(a.clone())).await {
                    return true;
                }
            }
            Action::ClipSetVst3Parameter { .. } => {
                if Self::box_bool(self.handle_clip_set_vst3_parameter(a.clone())).await {
                    return true;
                }
            }
            Action::TrackSetPluginBypassed { .. } => {
                if Self::box_bool(self.handle_track_set_plugin_bypassed(a.clone())).await {
                    return true;
                }
            }
            Action::TrackGetVst3Parameters { .. } => {
                if Self::box_bool(self.handle_track_get_vst3_parameters(a.clone())).await {
                    return true;
                }
            }
            Action::ClipGetVst3Parameters { .. } => {
                if Self::box_bool(self.handle_clip_get_vst3_parameters(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::TrackGetAuParameters { .. } => {
                if Self::box_bool(self.handle_track_get_au_parameters(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::ClipGetAuParameters { .. } => {
                if Self::box_bool(self.handle_clip_get_au_parameters(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::TrackSetLv2ControlValue { .. } => {
                if Self::box_bool(self.handle_track_set_lv2_control_value(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::ClipSetLv2ControlValue { .. } => {
                if Self::box_bool(self.handle_clip_set_lv2_control_value(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::TrackGetLv2PluginControls { .. } => {
                if Self::box_bool(self.handle_track_get_lv2_plugin_controls(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::ClipGetLv2PluginControls { .. } => {
                if Self::box_bool(self.handle_clip_get_lv2_plugin_controls(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::TrackLv2SnapshotState { .. } => {
                if Self::box_bool(self.handle_track_lv2_snapshot_state(a.clone())).await {
                    return true;
                }
            }
            #[cfg(unix)]
            Action::ClipLv2SnapshotState { .. } => {
                if Self::box_bool(self.handle_clip_lv2_snapshot_state(a.clone())).await {
                    return true;
                }
            }
            Action::TrackVst3SnapshotState { .. } => {
                if Self::box_bool(self.handle_track_vst3_snapshot_state(a.clone())).await {
                    return true;
                }
            }
            Action::ClipVst3SnapshotState { .. } => {
                if Self::box_bool(self.handle_clip_vst3_snapshot_state(a.clone())).await {
                    return true;
                }
            }
            Action::TrackVst3RestoreState { .. } => {
                if Self::box_bool(self.handle_track_vst3_restore_state(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::TrackAuSnapshotState { .. } => {
                if Self::box_bool(self.handle_track_au_snapshot_state(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::ClipAuSnapshotState { .. } => {
                if Self::box_bool(self.handle_clip_au_snapshot_state(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::TrackAuRestoreState { .. } => {
                if Self::box_bool(self.handle_track_au_restore_state(a.clone())).await {
                    return true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::ClipAuRestoreState { .. } => {
                if Self::box_bool(self.handle_clip_au_restore_state(a.clone())).await {
                    return true;
                }
            }
            Action::TrackConnectVst3Audio { .. } => {
                if Self::box_bool(self.handle_track_connect_vst3_audio(a.clone())).await {
                    return true;
                }
            }
            Action::TrackDisconnectVst3Audio { .. }
                if Self::box_bool(self.handle_track_disconnect_vst3_audio(a.clone())).await =>
            {
                return true;
            }
            _ => {}
        }
        false
    }
}
