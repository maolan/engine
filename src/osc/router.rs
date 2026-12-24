use super::*;

pub(super) fn dispatch_address(address: &str, mut args: OscArgs<'_>) -> Result<Action, String> {
    match address {
        // Transport
        "/transport/play" => no_args(args, Action::Play),
        "/transport/stop" => no_args(args, Action::Stop),
        "/transport/pause" => no_args(args, Action::Pause),
        "/transport/start" | "/transport/jump_to_start" | "/transport/start_of_session" => {
            no_args(args, Action::TransportPosition(0))
        }
        "/transport/end" | "/transport/jump_to_end" | "/transport/end_of_session" => {
            no_args(args, Action::JumpToEnd)
        }
        "/transport/position" => {
            let sample = args.next_int()? as usize;
            Ok(Action::TransportPosition(sample))
        }
        "/transport/record" => {
            let enabled = args.next_bool()?;
            Ok(Action::SetRecordEnabled(enabled))
        }
        "/transport/loop_enable" => {
            let enabled = args.next_bool()?;
            Ok(Action::SetLoopEnabled(enabled))
        }
        "/transport/loop_range" => {
            let start = args.next_int()? as usize;
            let end = args.next_int()? as usize;
            Ok(Action::SetLoopRange(Some((start, end))))
        }
        "/transport/loop_range/clear" => no_args(args, Action::SetLoopRange(None)),
        "/transport/punch_enable" => {
            let enabled = args.next_bool()?;
            Ok(Action::SetPunchEnabled(enabled))
        }
        "/transport/punch_range" => {
            let start = args.next_int()? as usize;
            let end = args.next_int()? as usize;
            Ok(Action::SetPunchRange(Some((start, end))))
        }
        "/transport/punch_range/clear" => no_args(args, Action::SetPunchRange(None)),
        "/transport/tempo" => {
            let bpm = args.next_double_or_float()?;
            Ok(Action::SetTempo(bpm))
        }
        "/transport/time_signature" => {
            let numerator = args.next_int()? as u16;
            let denominator = args.next_int()? as u16;
            Ok(Action::SetTimeSignature {
                numerator,
                denominator,
            })
        }

        // Session
        "/session/launch" => {
            let track_name = args.next_string()?;
            let scene_index = args.next_int()? as usize;
            Ok(Action::Session(crate::message::SessionAction::LaunchClip {
                track_name,
                scene_index,
                clip_id: String::new(),
                launch_quantization: LaunchQuantization::Bar,
                loop_enabled: true,
                loop_start_samples: 0,
                loop_end_samples: 0,
            }))
        }
        "/session/stop" => {
            let track_name = args.next_string()?;
            let scene_index = args.next_int()? as usize;
            Ok(Action::Session(crate::message::SessionAction::StopClip {
                track_name,
                scene_index,
                launch_quantization: LaunchQuantization::Bar,
            }))
        }
        "/session/scene" => {
            let scene_index = args.next_int()? as usize;
            Ok(Action::Session(
                crate::message::SessionAction::LaunchScene {
                    scene_index,
                    launch_quantization: LaunchQuantization::Bar,
                },
            ))
        }
        "/session/stopall" => no_args(
            args,
            Action::Session(crate::message::SessionAction::StopAllClips),
        ),
        "/session/stop_scene" => {
            let scene_index = args.next_int()? as usize;
            Ok(Action::Session(crate::message::SessionAction::StopScene {
                scene_index,
                launch_quantization: LaunchQuantization::Bar,
            }))
        }

        // Track management
        "/track/add" => {
            let name = args.next_string()?;
            let audio_ins = args.next_int()? as usize;
            let midi_ins = args.next_int()? as usize;
            let audio_outs = args.next_int()? as usize;
            let midi_outs = args.next_int()? as usize;
            let folder = args.next_bool()?;
            let mixosc_addr = args.next_string().ok().filter(|s| !s.is_empty());
            Ok(Action::AddTrack {
                name,
                audio_ins,
                midi_ins,
                audio_outs,
                midi_outs,
                folder,
                mixosc_addr,
            })
        }
        "/track/remove" => {
            let name = args.next_string()?;
            Ok(Action::RemoveTrack(name))
        }
        "/track/rename" => {
            let old_name = args.next_string()?;
            let new_name = args.next_string()?;
            Ok(Action::RenameTrack { old_name, new_name })
        }
        "/track/set_folder" => {
            let track_name = args.next_string()?;
            let is_folder = args.next_bool()?;
            Ok(Action::TrackSetFolder {
                track_name,
                is_folder,
            })
        }
        "/track/toggle_folder" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackToggleFolder { track_name })
        }
        "/track/set_parent" => {
            let track_name = args.next_string()?;
            let parent_name = args.next_string()?;
            let parent_name = if parent_name.is_empty() {
                None
            } else {
                Some(parent_name)
            };
            Ok(Action::TrackSetParent {
                track_name,
                parent_name,
            })
        }

        // Track mixing
        "/track/level" => {
            let track_name = args.next_string()?;
            let level = args.next_float()?;
            Ok(Action::TrackLevel(track_name, level))
        }
        "/track/balance" => {
            let track_name = args.next_string()?;
            let balance = args.next_float()?;
            Ok(Action::TrackBalance(track_name, balance))
        }
        "/track/mute" => {
            let track_name = args.next_string()?;
            let _enabled = args.next_bool()?;
            Ok(Action::TrackToggleMute(track_name))
        }
        "/track/solo" => {
            let track_name = args.next_string()?;
            let _enabled = args.next_bool()?;
            Ok(Action::TrackToggleSolo(track_name))
        }
        "/track/arm" => {
            let track_name = args.next_string()?;
            let _enabled = args.next_bool()?;
            Ok(Action::TrackToggleArm(track_name))
        }
        "/track/phase" => {
            let track_name = args.next_string()?;
            let _enabled = args.next_bool()?;
            Ok(Action::TrackTogglePhase(track_name))
        }
        "/track/master" => {
            let track_name = args.next_string()?;
            let _enabled = args.next_bool()?;
            Ok(Action::TrackToggleMaster(track_name))
        }
        "/track/automation_level" => {
            let track_name = args.next_string()?;
            let level = args.next_float()?;
            Ok(Action::TrackAutomationLevel(track_name, level))
        }
        "/track/automation_balance" => {
            let track_name = args.next_string()?;
            let balance = args.next_float()?;
            Ok(Action::TrackAutomationBalance(track_name, balance))
        }
        "/track/midi_cc" => {
            let track_name = args.next_string()?;
            let channel = args.next_int()? as u8;
            let cc = args.next_int()? as u8;
            let value = args.next_int()? as u8;
            Ok(Action::TrackMidiCc {
                track_name,
                channel,
                cc,
                value,
            })
        }

        // Routing
        "/connect" => parse_connect(args, true),
        "/disconnect" => parse_connect(args, false),

        // Plugins
        #[cfg(feature = "plugins")]
        "/plugin/load" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let path = args.next_string()?;
            parse_plugin_load(track_name, &format, path)
        }
        #[cfg(feature = "plugins")]
        "/plugin/unload" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let path = args.next_string()?;
            parse_plugin_unload(track_name, &format, path)
        }
        #[cfg(feature = "plugins")]
        "/plugin/unload_instance" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let instance_id = args.next_int()? as usize;
            parse_plugin_unload_instance(track_name, &format, instance_id)
        }
        #[cfg(feature = "plugins")]
        "/plugin/bypass" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let instance_id = args.next_int()? as usize;
            let bypassed = args.next_bool()?;
            Ok(Action::TrackSetPluginBypassed {
                track_name,
                instance_id,
                format,
                bypassed,
            })
        }
        #[cfg(feature = "plugins")]
        "/plugin/show_gui" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let instance_id = args.next_int()? as usize;
            parse_plugin_show_gui(track_name, &format, instance_id)
        }
        #[cfg(feature = "plugins")]
        "/plugin/snapshot_state" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let instance_id = args.next_int()? as usize;
            parse_plugin_snapshot_state(track_name, &format, instance_id)
        }
        #[cfg(feature = "plugins")]
        "/plugin/restore_state" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let instance_id = args.next_int()? as usize;
            let state_json = args.next_string()?;
            parse_plugin_restore_state(track_name, &format, instance_id, &state_json)
        }
        #[cfg(feature = "plugins")]
        "/plugin/set_resource_dir" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let instance_id = args.next_int()? as usize;
            let directory = args.next_string()?;
            let shared = if args.is_empty() {
                true
            } else {
                args.next_int()? != 0
            };
            Ok(Action::TrackSetPluginResourceDir {
                track_name,
                instance_id,
                format,
                directory,
                shared,
            })
        }
        #[cfg(feature = "plugins")]
        "/plugin/collect_resources" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let instance_id = args.next_int()? as usize;
            match format.as_str() {
                "clap" => Ok(Action::TrackClapCollectResources {
                    track_name,
                    instance_id,
                }),
                _ => Err(format!(
                    "Unsupported plugin format for collect_resources: {format}"
                )),
            }
        }
        #[cfg(feature = "plugins")]
        "/plugin/snapshot_all_states" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackSnapshotAllClapStates { track_name })
        }
        #[cfg(feature = "plugins")]
        "/plugin/set_param_at" => parse_plugin_set_param_at(args),
        #[cfg(feature = "plugins")]
        "/plugin/begin_param_edit" => parse_clap_param_edit(args, true),
        #[cfg(feature = "plugins")]
        "/plugin/end_param_edit" => parse_clap_param_edit(args, false),

        // Automation
        "/automation/mode" => {
            let track_name = args.next_string()?;
            let mode = parse_automation_mode(&args.next_string()?)?;
            Ok(Action::TrackAutomationSetMode { track_name, mode })
        }
        "/automation/toggle_lane" => {
            let track_name = args.next_string()?;
            let target = parse_automation_target(&args.next_string()?)?;
            Ok(Action::TrackAutomationToggleLane { track_name, target })
        }
        "/automation/insert_point" => {
            let track_name = args.next_string()?;
            let target = parse_automation_target(&args.next_string()?)?;
            let sample = args.next_int()? as usize;
            let value = args.next_float()?;
            Ok(Action::TrackAutomationInsertPoint {
                track_name,
                target,
                sample,
                value,
            })
        }
        "/automation/delete_point" => {
            let track_name = args.next_string()?;
            let target = parse_automation_target(&args.next_string()?)?;
            let sample = args.next_int()? as usize;
            Ok(Action::TrackAutomationDeletePoint {
                track_name,
                target,
                sample,
            })
        }
        "/automation/set_lanes" => {
            let track_name = args.next_string()?;
            let mode = parse_automation_mode(&args.next_string()?)?;
            let lanes = parse_json(&args.next_string()?)?;
            Ok(Action::SetTrackAutomationLanes {
                track_name,
                lanes,
                mode,
            })
        }

        // Queries
        "/query/tracks" => no_args(args, Action::RequestTrackList),
        "/query/transport" => no_args(args, Action::RequestTransportState),
        #[cfg(feature = "plugins")]
        "/query/plugins" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackGetPluginGraph {
                track_name,
                include_state: false,
            })
        }
        "/query/meters" => no_args(args, Action::RequestMeterSnapshot),
        #[cfg(feature = "plugins")]
        "/query/plugin_parameters" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let instance_id = args.next_int()? as usize;
            parse_plugin_parameters_query(track_name, &format, instance_id)
        }
        #[cfg(feature = "plugins")]
        "/query/clip_plugin_parameters" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let clip_idx = args.next_int()? as usize;
            let instance_id = args.next_int()? as usize;
            parse_clip_plugin_parameters_query(track_name, &format, clip_idx, instance_id)
        }
        #[cfg(feature = "plugins")]
        "/query/clap_plugins" => no_args(args, Action::ListClapPlugins),
        #[cfg(feature = "plugins")]
        "/query/clap_plugins_with_capabilities" => {
            no_args(args, Action::ListClapPluginsWithCapabilities)
        }
        #[cfg(feature = "plugins")]
        "/query/vst3_plugins" => no_args(args, Action::ListVst3Plugins),
        #[cfg(unix)]
        #[cfg(all(unix, feature = "plugins"))]
        "/query/lv2_plugins" => no_args(args, Action::ListLv2Plugins),
        #[cfg(feature = "plugins")]
        "/query/clap_note_names" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackGetClapNoteNames { track_name })
        }
        #[cfg(unix)]
        #[cfg(all(unix, feature = "plugins"))]
        "/query/lv2_midnam" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackGetLv2Midnam { track_name })
        }
        #[cfg(feature = "plugins")]
        "/query/vst3_graph" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackGetVst3Graph { track_name })
        }
        "/query/diagnostics" => no_args(args, Action::RequestSessionDiagnostics),
        "/query/midi_learn_report" => no_args(args, Action::RequestMidiLearnMappingsReport),

        // Transport extras
        "/transport/session_play" => no_args(args, Action::SessionPlay),
        "/transport/metronome" => {
            let enabled = args.next_bool()?;
            Ok(Action::SetMetronomeEnabled(enabled))
        }
        "/transport/clip_playback" => {
            let enabled = args.next_bool()?;
            Ok(Action::SetClipPlaybackEnabled(enabled))
        }
        "/transport/session_clip_playback" => {
            let enabled = args.next_bool()?;
            Ok(Action::SetSessionClipPlaybackEnabled(enabled))
        }
        "/transport/position_at" => {
            let sample = args.next_int()? as usize;
            let after_frames = args.next_int()? as usize;
            Ok(Action::TransportPositionAt {
                sample,
                after_frames,
            })
        }
        "/transport/panic" => no_args(args, Action::Panic),
        "/transport/tempo_map" => {
            let json = args.next_string()?;
            parse_tempo_map(&json)
        }
        "/step_recording" => {
            let enabled = args.next_bool()?;
            Ok(Action::SetStepRecording(enabled))
        }

        // Session
        "/session/path" => {
            let path = args.next_string()?;
            Ok(Action::SetSessionPath(path))
        }

        // Clip operations
        "/clip/add" => parse_add_clip(args),
        "/clip/remove" => {
            let track_name = args.next_string()?;
            let kind = parse_kind(&args.next_string()?)?;
            let indices = parse_int_list(&args.next_string()?)?;
            Ok(Action::RemoveClip {
                track_name,
                kind,
                clip_indices: indices,
            })
        }
        "/clip/move" => {
            let kind = parse_kind(&args.next_string()?)?;
            let from_track = args.next_string()?;
            let from_index = args.next_int()? as usize;
            let to_track = args.next_string()?;
            let to_offset = args.next_int()? as usize;
            let to_channel = args.next_int()? as usize;
            let copy = args.next_bool()?;
            Ok(Action::ClipMove {
                kind,
                from: ClipMoveFrom {
                    track_name: from_track,
                    clip_index: from_index,
                },
                to: ClipMoveTo {
                    track_name: to_track,
                    sample_offset: to_offset,
                    input_channel: to_channel,
                },
                copy,
            })
        }
        "/clip/fade" => {
            let track_name = args.next_string()?;
            let clip_index = args.next_int()? as usize;
            let kind = parse_kind(&args.next_string()?)?;
            let fade_enabled = args.next_bool()?;
            let fade_in_samples = args.next_int()? as usize;
            let fade_out_samples = args.next_int()? as usize;
            Ok(Action::SetClipFade {
                track_name,
                clip_index,
                kind,
                fade_enabled,
                fade_in_samples,
                fade_out_samples,
            })
        }
        "/clip/bounds" => {
            let track_name = args.next_string()?;
            let clip_index = args.next_int()? as usize;
            let kind = parse_kind(&args.next_string()?)?;
            let start = args.next_int()? as usize;
            let length = args.next_int()? as usize;
            let offset = args.next_int()? as usize;
            Ok(Action::SetClipBounds {
                track_name,
                clip_index,
                kind,
                start,
                length,
                offset,
            })
        }
        "/clip/mute" => {
            let track_name = args.next_string()?;
            let clip_index = args.next_int()? as usize;
            let kind = parse_kind(&args.next_string()?)?;
            let muted = args.next_bool()?;
            Ok(Action::SetClipMuted {
                track_name,
                clip_index,
                kind,
                muted,
            })
        }
        "/clip/rename" => {
            let track_name = args.next_string()?;
            let clip_index = args.next_int()? as usize;
            let kind = parse_kind(&args.next_string()?)?;
            let new_name = args.next_string()?;
            Ok(Action::RenameClip {
                track_name,
                kind,
                clip_index,
                new_name,
            })
        }
        "/clip/source_name" => {
            let track_name = args.next_string()?;
            let clip_index = args.next_int()? as usize;
            let kind = parse_kind(&args.next_string()?)?;
            let name = args.next_string()?;
            Ok(Action::SetClipSourceName {
                track_name,
                kind,
                clip_index,
                name,
            })
        }
        #[cfg(feature = "plugins")]
        "/clip/plugin_graph_json" => {
            let track_name = args.next_string()?;
            let clip_index = args.next_int()? as usize;
            let json = args.next_string()?;
            let plugin_graph_json = if json.is_empty() {
                None
            } else {
                Some(parse_json(&json)?)
            };
            Ok(Action::SetClipPluginGraphJson {
                track_name,
                clip_index,
                plugin_graph_json,
            })
        }
        "/clip/pitch_correction" => parse_clip_pitch_correction(args),
        "/clip_group/add" => {
            let track_name = args.next_string()?;
            let kind = parse_kind(&args.next_string()?)?;
            let audio_json = args.next_string()?;
            let midi_json = args.next_string()?;
            let audio_clip = if audio_json.is_empty() {
                None
            } else {
                Some(Box::new(parse_audio_clip_data(&audio_json)?))
            };
            let midi_clip = if midi_json.is_empty() {
                None
            } else {
                Some(parse_midi_clip_data(&midi_json)?)
            };
            Ok(Action::AddGroupedClip {
                track_name,
                kind,
                audio_clip,
                midi_clip,
            })
        }

        // MIDI editing
        "/midi/insert_notes" => parse_insert_notes(args),
        "/midi/delete_notes" => parse_delete_notes(args),
        "/midi/modify_notes" => parse_modify_notes(args),
        "/midi/insert_controllers" => parse_insert_controllers(args),
        "/midi/delete_controllers" => parse_delete_controllers(args),
        "/midi/modify_controllers" => parse_modify_controllers(args),
        "/midi/sysex" => parse_sysex_events(args),
        "/midi/step_record" => {
            let device = args.next_string()?;
            let channel = args.next_int()? as u8;
            let pitch = args.next_int()? as u8;
            let velocity = args.next_int()? as u8;
            Ok(Action::StepRecordMidiNote {
                device,
                channel,
                pitch,
                velocity,
            })
        }

        // Plugin graph connections
        #[cfg(feature = "plugins")]
        "/plugin/connect_audio" => parse_plugin_graph_connection(args, true, Kind::Audio),
        #[cfg(feature = "plugins")]
        "/plugin/disconnect_audio" => parse_plugin_graph_connection(args, false, Kind::Audio),
        #[cfg(feature = "plugins")]
        "/plugin/connect_midi" => parse_plugin_graph_connection(args, true, Kind::MIDI),
        #[cfg(feature = "plugins")]
        "/plugin/disconnect_midi" => parse_plugin_graph_connection(args, false, Kind::MIDI),

        // VST3 internal graph connections
        #[cfg(feature = "plugins")]
        "/vst3/connect_audio" => parse_vst3_graph_connection(args, true),
        #[cfg(feature = "plugins")]
        "/vst3/disconnect_audio" => parse_vst3_graph_connection(args, false),

        // Plugin parameters
        #[cfg(feature = "plugins")]
        "/plugin/set_param" => parse_plugin_set_param(args),
        #[cfg(feature = "plugins")]
        "/clip_plugin/set_param" => parse_clip_plugin_set_param(args),
        #[cfg(feature = "plugins")]
        "/clip_plugin/snapshot_state" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let clip_idx = args.next_int()? as usize;
            let instance_id = args.next_int()? as usize;
            parse_clip_plugin_snapshot_state(track_name, &format, clip_idx, instance_id)
        }
        #[cfg(feature = "plugins")]
        "/clip_plugin/restore_state" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let clip_idx = args.next_int()? as usize;
            let instance_id = args.next_int()? as usize;
            let state_json = args.next_string()?;
            parse_clip_plugin_restore_state(track_name, &format, clip_idx, instance_id, &state_json)
        }
        #[cfg(feature = "plugins")]
        "/clip_plugin/set_resource_dir" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let clip_idx = args.next_int()? as usize;
            let instance_id = args.next_int()? as usize;
            let directory = args.next_string()?;
            let shared = if args.is_empty() {
                true
            } else {
                args.next_int()? != 0
            };
            Ok(Action::ClipSetPluginResourceDir {
                track_name,
                clip_idx,
                instance_id,
                format,
                directory,
                shared,
            })
        }
        #[cfg(feature = "plugins")]
        "/clip_plugin/collect_resources" => {
            let track_name = args.next_string()?;
            let format = args.next_string()?;
            let clip_idx = args.next_int()? as usize;
            let instance_id = args.next_int()? as usize;
            match format.as_str() {
                "clap" => Ok(Action::ClipClapCollectResources {
                    track_name,
                    clip_idx,
                    instance_id,
                }),
                _ => Err(format!(
                    "Unsupported plugin format for collect_resources: {format}"
                )),
            }
        }

        // MIDI learn
        "/midi_learn/arm_track" => {
            let track_name = args.next_string()?;
            let target = parse_track_midi_learn_target(&args.next_string()?)?;
            Ok(Action::TrackArmMidiLearn { track_name, target })
        }
        "/midi_learn/arm_global" => {
            let target = parse_global_midi_learn_target(&args.next_string()?)?;
            Ok(Action::GlobalArmMidiLearn { target })
        }
        "/midi_learn/arm_session" => {
            let target = parse_session_midi_learn_target(&args.next_string()?)?;
            Ok(Action::SessionArmMidiLearn { target })
        }
        "/midi_learn/bind_track" => {
            let track_name = args.next_string()?;
            let target = parse_track_midi_learn_target(&args.next_string()?)?;
            let binding_json = args.next_string()?;
            let binding = parse_midi_learn_binding(&binding_json)?;
            Ok(Action::TrackSetMidiLearnBinding {
                track_name,
                target,
                binding,
            })
        }
        "/midi_learn/bind_global" => {
            let target = parse_global_midi_learn_target(&args.next_string()?)?;
            let binding_json = args.next_string()?;
            let binding = parse_midi_learn_binding(&binding_json)?;
            Ok(Action::SetGlobalMidiLearnBinding { target, binding })
        }
        "/midi_learn/bind_session" => {
            let target = parse_session_midi_learn_target(&args.next_string()?)?;
            let binding_json = args.next_string()?;
            let binding = parse_midi_learn_binding(&binding_json)?;
            Ok(Action::SetSessionMidiLearnBinding { target, binding })
        }
        "/midi_learn/clear" => no_args(args, Action::ClearAllMidiLearnBindings),

        // Modulators
        "/modulators" => {
            let json = args.next_string()?;
            let modulators: Vec<Modulator> =
                serde_json::from_str(&json).map_err(|e| format!("Invalid modulators JSON: {e}"))?;
            Ok(Action::SetModulators(modulators))
        }

        // Audio/MIDI devices
        "/device/audio_open" => parse_open_audio_device(args),
        "/device/midi_in_open" => {
            let device = args.next_string()?;
            Ok(Action::OpenMidiInputDevice(device))
        }
        "/device/midi_out_open" => {
            let device = args.next_string()?;
            Ok(Action::OpenMidiOutputDevice(device))
        }
        "/device/jack/add_audio_in" => no_args(args, Action::JackAddAudioInputPort),
        "/device/jack/remove_audio_in" => {
            let port = args.next_int()? as usize;
            Ok(Action::JackRemoveAudioInputPort(port))
        }
        "/device/jack/add_audio_out" => no_args(args, Action::JackAddAudioOutputPort),
        "/device/jack/remove_audio_out" => {
            let port = args.next_int()? as usize;
            Ok(Action::JackRemoveAudioOutputPort(port))
        }

        // Offline bounce
        "/bounce/start" => parse_offline_bounce(args),
        "/bounce/cancel" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackOfflineBounceCancel { track_name })
        }
        "/bounce/cancel_all" => no_args(args, Action::TrackOfflineBounceCancelAll),

        // Misc track actions
        "/track/add_audio_input" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackAddAudioInput(track_name))
        }
        "/track/remove_audio_input" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackRemoveAudioInput(track_name))
        }
        "/track/add_audio_output" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackAddAudioOutput(track_name))
        }
        "/track/remove_audio_output" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackRemoveAudioOutput(track_name))
        }
        "/track/toggle_input_monitor" => {
            let track_name = args.next_string()?;
            let lane = args.next_int()? as usize;
            Ok(Action::TrackToggleInputMonitor { track_name, lane })
        }
        "/track/toggle_disk_monitor" => {
            let track_name = args.next_string()?;
            let lane = args.next_int()? as usize;
            Ok(Action::TrackToggleDiskMonitor { track_name, lane })
        }
        "/track/toggle_midi_input_monitor" => {
            let track_name = args.next_string()?;
            let lane = args.next_int()? as usize;
            Ok(Action::TrackToggleMidiInputMonitor { track_name, lane })
        }
        "/track/toggle_midi_disk_monitor" => {
            let track_name = args.next_string()?;
            let lane = args.next_int()? as usize;
            Ok(Action::TrackToggleMidiDiskMonitor { track_name, lane })
        }
        "/track/midi_lane_channel" => {
            let track_name = args.next_string()?;
            let lane = args.next_int()? as usize;
            let channel = args.next_int()?;
            let channel = if !(0..=15).contains(&channel) {
                None
            } else {
                Some(channel as u8)
            };
            Ok(Action::TrackSetMidiLaneChannel {
                track_name,
                lane,
                channel,
            })
        }
        "/track/frozen" => {
            let track_name = args.next_string()?;
            let frozen = args.next_bool()?;
            Ok(Action::TrackSetFrozen { track_name, frozen })
        }
        "/track/color" => {
            let track_name = args.next_string()?;
            let r = args.next_float()?;
            let g = args.next_float()?;
            let b = args.next_float()?;
            let a = args.next_float().unwrap_or(1.0);
            Ok(Action::TrackSetColor {
                track_name,
                color: Some(TrackColor { r, g, b, a }),
            })
        }
        "/track/color/clear" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackSetColor {
                track_name,
                color: None,
            })
        }
        "/track/session_slot" => {
            let track_name = args.next_string()?;
            let scene_index = args.next_int()? as usize;
            let clip_id = args.next_string()?;
            let clip_id = if clip_id.is_empty() {
                None
            } else {
                Some(clip_id)
            };
            Ok(Action::TrackSetSessionSlot {
                track_name,
                scene_index,
                clip_id,
            })
        }
        "/track/session_slot_play_enabled" => {
            let track_name = args.next_string()?;
            let scene_index = args.next_int()? as usize;
            let enabled = args.next_bool()?;
            Ok(Action::TrackSetSessionSlotPlayEnabled {
                track_name,
                scene_index,
                enabled,
            })
        }
        "/track/clear_default_passthrough" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackClearDefaultPassthrough { track_name })
        }
        #[cfg(feature = "plugins")]
        "/track/clear_plugins" => {
            let track_name = args.next_string()?;
            Ok(Action::TrackClearPlugins { track_name })
        }
        "/track/connect_audio" => parse_track_connectable(args, true, Kind::Audio),
        "/track/disconnect_audio" => parse_track_connectable(args, false, Kind::Audio),
        "/track/connect_midi" => parse_track_connectable(args, true, Kind::MIDI),
        "/track/disconnect_midi" => parse_track_connectable(args, false, Kind::MIDI),

        // Piano key
        "/piano_key" => {
            let track_name = args.next_string()?;
            let note = args.next_int()? as u8;
            let velocity = args.next_int()? as u8;
            let on = args.next_bool()?;
            Ok(Action::PianoKey {
                track_name,
                note,
                velocity,
                on,
            })
        }

        _ => Err(format!("Unsupported OSC address: {address}")),
    }
}
