use super::*;

impl Engine {
    pub(crate) async fn handle_request(&mut self, a: Action) {
        let preload_changed_sources = matches!(
            &a,
            Action::RenameClip { .. }
                | Action::SetClipIdentity { .. }
                | Action::SetClipSourceName { .. }
                | Action::SetClipPitchCorrection { .. }
                | Action::SetUnusedClips { .. }
        );
        match a {
            Action::Log { source, message } => {
                self.notify_event(Event::Log { source, message }).await;
            }
            Action::Undo => {
                let actions = match self.history.undo() {
                    Some(actions) => actions,
                    None => {
                        self.notify_clients(Ok(Action::Undo)).await;
                        self.notify_event(Event::HistoryState {
                            dirty: self.history.is_dirty(),
                        })
                        .await;
                        return;
                    }
                };

                let was_suspended = self.history_suspended;
                self.history_suspended = true;
                for action in actions {
                    self.handle_request_inner(action, false).await;
                }
                self.history_suspended = was_suspended;
                self.notify_clients(Ok(Action::Undo)).await;
                self.notify_event(Event::HistoryState {
                    dirty: self.history.is_dirty(),
                })
                .await;
            }
            Action::Redo => {
                let actions = match self.history.redo() {
                    Some(actions) => actions,
                    None => {
                        self.notify_clients(Ok(Action::Redo)).await;
                        self.notify_event(Event::HistoryState {
                            dirty: self.history.is_dirty(),
                        })
                        .await;
                        return;
                    }
                };

                let was_suspended = self.history_suspended;
                self.history_suspended = true;
                for action in actions {
                    self.handle_request_inner(action, false).await;
                }
                self.history_suspended = was_suspended;
                self.notify_clients(Ok(Action::Redo)).await;
                self.notify_event(Event::HistoryState {
                    dirty: self.history.is_dirty(),
                })
                .await;
            }
            Action::ApplyGroupedActions(actions) => {
                self.handle_request_inner(Action::BeginHistoryGroup, true)
                    .await;
                for action in actions {
                    self.handle_request_inner(action, true).await;
                }
                self.handle_request_inner(Action::EndHistoryGroup, true)
                    .await;
            }
            Action::Session(_) => {
                self.handle_request_inner(a, false).await;
            }
            other => {
                self.handle_request_inner(other, true).await;
            }
        }
        if preload_changed_sources && self.transport.playing {
            for track in self.state_snapshot.load_full().tracks.values() {
                track.lock().spawn_clip_preloads();
            }
        }
        self.publish_state_snapshot();
    }

    #[inline]
    pub(crate) fn box_bool<'a>(
        fut: impl std::future::Future<Output = bool> + Send + 'a,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        Box::pin(fut)
    }

    pub(crate) async fn handle_request_inner(
        &mut self,
        mut action_to_process: Action,
        record_history: bool,
    ) {
        let a = action_to_process.clone();
        let suppress_timing_history = self.transport.playing
            && matches!(
                &action_to_process,
                Action::SetTempo(_) | Action::SetTimeSignature { .. } | Action::SetTempoMap { .. }
            );
        let mut inverse_actions = self.prepare_inverse_actions(
            &action_to_process,
            record_history,
            suppress_timing_history,
        );

        match action_to_process {
            // Transport: play/pause/stop, position, loop, punch, metronome,
            // tempo/tempo map, OSC enable.
            Action::Play
            | Action::Pause
            | Action::Stop
            | Action::SessionPlay
            | Action::JumpToEnd
            | Action::TransportPosition(..)
            | Action::SetLoopEnabled(_)
            | Action::SetLoopRange(..)
            | Action::SetPunchEnabled(_)
            | Action::SetPunchRange(_)
            | Action::SetMetronomeEnabled(_)
            | Action::SetTempo(_)
            | Action::SetTimeSignature { .. }
            | Action::SetTempoMap { .. }
            | Action::SetOscEnabled(_)
            | Action::SetMidiTimecodeEnabled(_)
            | Action::SetMidiTimecodeOffset(_)
            | Action::SetMidiTimecodeOutput { .. }
            | Action::SetMidiClockEnabled(_)
            | Action::SetMidiClockOutput(_) => {
                if self.handle_transport_request(a.clone()).await {
                    return;
                }
            }
            // Recording: record enable, step recording, input arming.
            Action::SetRecordEnabled(..)
            | Action::SetStepRecording(_)
            | Action::TrackToggleArm(..) => {
                if self.handle_recording_request(a.clone()).await {
                    return;
                }
            }
            // Session view: clip/scene runtime, session path, session slots.
            Action::Session(_)
            | Action::SetClipPlaybackEnabled(_)
            | Action::SetSessionClipPlaybackEnabled(_)
            | Action::SetSessionPath(_)
            | Action::SessionArmMidiLearn { .. }
            | Action::TrackSetSessionSlot { .. }
            | Action::TrackSetSessionSlotGroove { .. }
            | Action::TrackSetSessionSlotPlayEnabled { .. }
            | Action::TrackSetSessionSlotStopEnabled { .. } => {
                if self.handle_session_request(a.clone()).await {
                    return;
                }
            }
            // Offline bounce.
            Action::TrackOfflineBounce { .. }
            | Action::TrackOfflineBounceCancel { .. }
            | Action::TrackOfflineBounceCancelAll
            | Action::TrackOfflineBounceCanceled { .. }
            | Action::TrackOfflineBounceProgress { .. }
            | Action::StemsOfflineBounce { .. }
            | Action::StemsOfflineBounced { .. }
            | Action::StemsOfflineBounceCanceled
            | Action::StemsOfflineBounceProgress { .. } => {
                if self.handle_bounce_request(a.clone()).await {
                    return;
                }
            }
            // Meters.
            Action::RequestMeterSnapshot => {
                if self.handle_meter_request(a.clone()).await {
                    return;
                }
            }
            // Modulators and track automation.
            Action::SetModulators(_)
            | Action::SetTrackAutomationLanes { .. }
            | Action::TrackAutomationToggleLane { .. }
            | Action::TrackAutomationInsertPoint { .. }
            | Action::TrackAutomationDeletePoint { .. }
            | Action::TrackAutomationSetMode { .. }
            | Action::TrackAutomationLevel(..)
            | Action::TrackAutomationBalance(..) => {
                if self.handle_automation_request(a.clone()).await {
                    return;
                }
            }
            // Read-only queries.
            Action::RequestRecordingPeaks
            | Action::RequestTrackList
            | Action::RequestTransportState
            | Action::RequestSessionDiagnostics
            | Action::RequestMidiLearnMappingsReport => {
                if self.handle_query_request(a.clone()).await {
                    return;
                }
            }
            // History and session restore.
            Action::BeginHistoryGroup
            | Action::EndHistoryGroup
            | Action::MarkHistorySavePoint
            | Action::ClearHistory
            | Action::BeginSessionRestore
            | Action::EndSessionRestore
            | Action::Undo
            | Action::Redo
            | Action::ApplyGroupedActions(_) => {
                if self.handle_history_request(a.clone()).await {
                    return;
                }
            }
            // In-engine MTDM latency measurement component.
            Action::IoDelayCalibrate { measurement_id } => {
                self.handle_iodelay_calibrate(measurement_id).await;
            }
            Action::IoDelayConfigure { enabled, gain } => {
                self.handle_iodelay_configure(enabled, gain).await;
            }
            Action::IoDelayAddMeasurement {
                measurement_id,
                gain,
            } => {
                self.handle_iodelay_add_measurement(measurement_id, gain)
                    .await;
            }
            // MIDI: piano key input, MIDI clip edits, MIDI learn, hardware
            // MIDI device open, panic.
            Action::Panic
            | Action::TrackMidiCc { .. }
            | Action::TrackArmMidiLearn { .. }
            | Action::GlobalArmMidiLearn { .. }
            | Action::TrackSetMidiLearnBinding { .. }
            | Action::SetGlobalMidiLearnBinding { .. }
            | Action::SetSessionMidiLearnBinding { .. }
            | Action::PianoKey { .. }
            | Action::ModifyMidiNotes { .. }
            | Action::ModifyMidiControllers { .. }
            | Action::DeleteMidiControllers { .. }
            | Action::InsertMidiControllers { .. }
            | Action::DeleteMidiNotes { .. }
            | Action::InsertMidiNotes { .. }
            | Action::SetMidiSysExEvents { .. }
            | Action::OpenMidiInputDevice(_)
            | Action::OpenMidiOutputDevice(_)
            | Action::ClearAllMidiLearnBindings => {
                if self.handle_midi_request(a.clone()).await {
                    return;
                }
            }
            // Topology: tracks, routing, connections, clips.
            Action::AddTrack { .. }
            | Action::TrackAddAudioInput(..)
            | Action::TrackAddAudioOutput(..)
            | Action::TrackRemoveAudioInput(..)
            | Action::TrackRemoveAudioOutput(..)
            | Action::RenameTrack { .. }
            | Action::TrackLevel(..)
            | Action::TrackBalance(..)
            | Action::TrackToggleMute(..)
            | Action::TrackTogglePhase(..)
            | Action::TrackToggleSolo(..)
            | Action::TrackToggleMaster(..)
            | Action::TrackToggleInputMonitor { .. }
            | Action::TrackToggleDiskMonitor { .. }
            | Action::TrackToggleMidiInputMonitor { .. }
            | Action::TrackToggleMidiDiskMonitor { .. }
            | Action::TrackSetColor { .. }
            | Action::TrackSetExtraLatency { .. }
            | Action::TrackSetContentKind { .. }
            | Action::TrackSetFolder { .. }
            | Action::TrackSetParent { .. }
            | Action::TrackToggleFolder { .. }
            | Action::TrackSetMidiLaneChannel { .. }
            | Action::TrackSetMpeZone { .. }
            | Action::TrackSetMpePitchBendSensitivity { .. }
            | Action::TrackSetFrozen { .. }
            | Action::TrackClearDefaultPassthrough { .. }
            | Action::ClipMove { .. }
            | Action::AddClip { .. }
            | Action::AddGroupedClip { .. }
            | Action::RemoveClip { .. }
            | Action::MoveClipToUnused { .. }
            | Action::DeleteUnusedClips { .. }
            | Action::SetUnusedClips { .. }
            | Action::RenameClip { .. }
            | Action::SetClipIdentity { .. }
            | Action::SetClipSourceName { .. }
            | Action::SetClipFade { .. }
            | Action::SetClipBounds { .. }
            | Action::SyncClipBounds { .. }
            | Action::SetClipMuted { .. }
            | Action::SetClipReversed { .. }
            | Action::SetClipGroove { .. }
            | Action::SetClipGainDb { .. }
            | Action::SetClipPitchCorrection { .. }
            | Action::Connect { .. }
            | Action::Disconnect { .. } => {
                if self.handle_topology_request(a.clone()).await {
                    return;
                }
            }
            // Plugins (non-LV2).
            #[cfg(feature = "plugins")]
            Action::TrackClearPlugins { .. }
            | Action::TrackGetClapNoteNames { .. }
            | Action::TrackGetPluginGraph { .. }
            | Action::TrackConnectPluginAudio { .. }
            | Action::TrackConnectPluginMidi { .. }
            | Action::TrackDisconnectPluginAudio { .. }
            | Action::TrackDisconnectPluginMidi { .. }
            | Action::TrackConnectAudio { .. }
            | Action::TrackDisconnectAudio { .. }
            | Action::TrackConnectMidi { .. }
            | Action::TrackDisconnectMidi { .. }
            | Action::ListVst3Plugins
            | Action::ListClapPlugins
            | Action::ListClapPluginsWithCapabilities
            | Action::TrackLoadClapPlugin { .. }
            | Action::TrackUnloadClapPlugin { .. }
            | Action::TrackUnloadClapPluginInstance { .. }
            | Action::TrackShowClapGui { .. }
            | Action::ClipShowClapGui { .. }
            | Action::TrackLoadVst3Plugin { .. }
            | Action::TrackUnloadVst3Plugin { .. }
            | Action::TrackUnloadVst3PluginInstance { .. }
            | Action::TrackShowVst3Gui { .. }
            | Action::ClipShowVst3Gui { .. }
            | Action::TrackSetPluginResourceDir { .. }
            | Action::TrackClapCollectResources { .. }
            | Action::ClipSetPluginResourceDir { .. }
            | Action::ClipClapCollectResources { .. }
            | Action::TrackSetClapParameter { .. }
            | Action::ClipSetClapParameter { .. }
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
            | Action::TrackSetVst3Parameter { .. }
            | Action::ClipSetVst3Parameter { .. }
            | Action::TrackSetPluginBypassed { .. }
            | Action::TrackGetVst3Parameters { .. }
            | Action::ClipGetVst3Parameters { .. }
            | Action::TrackVst3SnapshotState { .. }
            | Action::ClipVst3SnapshotState { .. }
            | Action::TrackVst3RestoreState { .. }
            | Action::TrackConnectVst3Audio { .. }
            | Action::TrackDisconnectVst3Audio { .. } => {
                if self.handle_plugin_request(a.clone()).await {
                    return;
                }
            }
            // Plugins (AU, macOS only).
            #[cfg(all(target_os = "macos", feature = "plugins"))]
            Action::ListAuPlugins
            | Action::TrackLoadAuPlugin { .. }
            | Action::TrackUnloadAuPlugin { .. }
            | Action::TrackUnloadAuPluginInstance { .. }
            | Action::TrackShowAuGui { .. }
            | Action::ClipShowAuGui { .. }
            | Action::TrackSetAuParameter { .. }
            | Action::ClipSetAuParameter { .. }
            | Action::TrackGetAuParameters { .. }
            | Action::ClipGetAuParameters { .. }
            | Action::TrackAuSnapshotState { .. }
            | Action::ClipAuSnapshotState { .. }
            | Action::TrackAuRestoreState { .. }
            | Action::ClipAuRestoreState { .. } => {
                if self.handle_plugin_request(a.clone()).await {
                    return;
                }
            }
            // Plugins (LV2, Unix only).
            #[cfg(all(unix, feature = "plugins"))]
            Action::TrackSetLv2PluginState { .. }
            | Action::ClipSetLv2PluginState { .. }
            | Action::TrackGetLv2Midnam { .. }
            | Action::ListLv2Plugins
            | Action::TrackLoadLv2Plugin { .. }
            | Action::TrackUnloadLv2Plugin { .. }
            | Action::TrackUnloadLv2PluginInstance { .. }
            | Action::TrackShowLv2Gui { .. }
            | Action::ClipShowLv2Gui { .. }
            | Action::TrackSetLv2ControlValue { .. }
            | Action::ClipSetLv2ControlValue { .. }
            | Action::TrackGetLv2PluginControls { .. }
            | Action::ClipGetLv2PluginControls { .. }
            | Action::TrackLv2SnapshotState { .. }
            | Action::ClipLv2SnapshotState { .. } => {
                if self.handle_plugin_request(a.clone()).await {
                    return;
                }
            }
            // Hardware: JACK graph operations.
            Action::JackAddAudioInputPort
            | Action::JackRemoveAudioInputPort(..)
            | Action::JackAddAudioOutputPort
            | Action::JackRemoveAudioOutputPort(..)
            | Action::JackGetGraph
            | Action::JackConnect { .. }
            | Action::JackDisconnect { .. } => {
                if self.handle_hardware_request(a.clone()).await {
                    return;
                }
            }
            Action::Quit => {
                self.handle_quit(a.clone()).await;
                return;
            }
            Action::RemoveTrack(ref name) => {
                self.handle_remove_track(name.clone(), record_history).await;
                inverse_actions = None;
            }
            Action::OpenAudioDevice { .. } => {
                let (done, updated) = self.handle_open_audio_device(a.clone()).await;
                if done {
                    return;
                }
                if let Some(action) = updated {
                    action_to_process = action;
                }
            }
            _ => {}
        }

        if let Some(inverse) = inverse_actions {
            self.record_action_with_inverse(action_to_process.clone(), inverse);
        }

        self.notify_clients(Ok(action_to_process)).await;
    }

    pub(crate) fn record_action_with_inverse(&mut self, action: Action, inverse: Vec<Action>) {
        if let Some(group) = self.history_group.as_mut() {
            group.forward_actions.push(action);
            group.inverse_actions.splice(0..0, inverse);
        } else {
            self.history.record(UndoEntry {
                forward_actions: vec![action],
                inverse_actions: inverse,
            });
        }
    }
}
