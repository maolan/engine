use super::super::*;
use super::*;

/// State-based inverse constructor for this feature's commands
/// (colocated from `crate::history::create_inverse_action` in Phase 4).
pub(crate) fn undo_inverse(action: &Action, state: &State) -> Option<Action> {
    match action {
        Action::AddTrack { name, .. } => Some(Action::RemoveTrack(name.clone())),

        Action::RemoveTrack(name) => {
            let track = state.tracks.get(name)?;
            let track_lock = track.lock();
            Some(Action::AddTrack {
                name: track_lock.name.clone(),
                audio_ins: track_lock.primary_audio_ins(),
                midi_ins: track_lock.midi.ins.len(),
                audio_outs: track_lock.primary_audio_outs(),
                midi_outs: track_lock.midi.outs.len(),
                folder: track_lock.is_folder,
                mixosc_addr: track_lock.mixosc_addr.clone(),
            })
        }

        Action::RenameTrack { old_name, new_name } => Some(Action::RenameTrack {
            old_name: new_name.clone(),
            new_name: old_name.clone(),
        }),

        Action::TrackLevel(name, _new_level) => {
            let track = state.tracks.get(name)?;
            let track_lock = track.lock();
            Some(Action::TrackLevel(name.clone(), track_lock.level()))
        }

        Action::TrackBalance(name, _new_balance) => {
            let track = state.tracks.get(name)?;
            let track_lock = track.lock();
            Some(Action::TrackBalance(name.clone(), track_lock.balance()))
        }

        Action::TrackToggleArm(name) => Some(Action::TrackToggleArm(name.clone())),

        Action::TrackToggleMute(name) => Some(Action::TrackToggleMute(name.clone())),

        Action::TrackTogglePhase(name) => Some(Action::TrackTogglePhase(name.clone())),

        Action::TrackToggleSolo(name) => Some(Action::TrackToggleSolo(name.clone())),

        Action::TrackToggleInputMonitor { track_name, lane } => {
            Some(Action::TrackToggleInputMonitor {
                track_name: track_name.clone(),
                lane: *lane,
            })
        }

        Action::TrackToggleDiskMonitor { track_name, lane } => {
            Some(Action::TrackToggleDiskMonitor {
                track_name: track_name.clone(),
                lane: *lane,
            })
        }

        Action::TrackToggleMidiInputMonitor { track_name, lane } => {
            Some(Action::TrackToggleMidiInputMonitor {
                track_name: track_name.clone(),
                lane: *lane,
            })
        }

        Action::TrackToggleMidiDiskMonitor { track_name, lane } => {
            Some(Action::TrackToggleMidiDiskMonitor {
                track_name: track_name.clone(),
                lane: *lane,
            })
        }

        Action::TrackSetColor {
            track_name,
            color: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            Some(Action::TrackSetColor {
                track_name: track_name.clone(),
                color: track_lock.color,
            })
        }

        Action::TrackSetExtraLatency { track_name, .. } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            Some(Action::TrackSetExtraLatency {
                track_name: track_name.clone(),
                input_samples: track_lock.extra_input_latency(),
                output_samples: track_lock.extra_output_latency(),
            })
        }

        Action::TrackSetFrozen { track_name, .. } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            Some(Action::TrackSetFrozen {
                track_name: track_name.clone(),
                frozen: track_lock.frozen(),
            })
        }

        Action::TrackSetContentKind {
            track_name,
            content_kind: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            Some(Action::TrackSetContentKind {
                track_name: track_name.clone(),
                content_kind: track_lock.content_kind,
            })
        }

        Action::TrackSetFolder {
            track_name,
            is_folder: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            Some(Action::TrackSetFolder {
                track_name: track_name.clone(),
                is_folder: track_lock.is_folder,
            })
        }

        Action::TrackSetParent {
            track_name,
            parent_name: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            Some(Action::TrackSetParent {
                track_name: track_name.clone(),
                parent_name: track_lock.parent_track.clone(),
            })
        }

        Action::TrackToggleFolder { track_name } => Some(Action::TrackToggleFolder {
            track_name: track_name.clone(),
        }),

        Action::TrackToggleMaster(track_name) => {
            Some(Action::TrackToggleMaster(track_name.clone()))
        }

        Action::TrackAddAudioInput(name) => Some(Action::TrackRemoveAudioInput(name.clone())),

        Action::TrackAddAudioOutput(name) => Some(Action::TrackRemoveAudioOutput(name.clone())),

        Action::TrackRemoveAudioInput(name) => Some(Action::TrackAddAudioInput(name.clone())),

        Action::TrackRemoveAudioOutput(name) => Some(Action::TrackAddAudioOutput(name.clone())),

        Action::AddClip {
            track_name, kind, ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let clip_index = match kind {
                Kind::Audio => track_lock.audio.clips().len(),
                Kind::MIDI => track_lock.midi.clips().len(),
            };
            Some(Action::RemoveClip {
                track_name: track_name.clone(),
                kind: *kind,
                clip_indices: vec![clip_index],
            })
        }

        Action::AddGroupedClip {
            track_name, kind, ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let clip_index = match kind {
                Kind::Audio => track_lock.audio.clips().len(),
                Kind::MIDI => track_lock.midi.clips().len(),
            };
            Some(Action::RemoveClip {
                track_name: track_name.clone(),
                kind: *kind,
                clip_indices: vec![clip_index],
            })
        }

        Action::RemoveClip {
            track_name,
            kind,
            clip_indices,
        }
        | Action::MoveClipToUnused {
            track_name,
            kind,
            clip_indices,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();

            if clip_indices.len() != 1 {
                return None;
            }

            let clip_idx = clip_indices[0];
            match kind {
                Kind::Audio => {
                    let clip = track_lock.audio.clips().get(clip_idx).cloned()?;
                    if clip.grouped_clips.is_empty() {
                        let length = clip.end.saturating_sub(clip.start);
                        Some(Action::AddClip {
                            clip_id: clip.id.clone(),
                            name: clip.name.clone(),
                            track_name: track_name.clone(),
                            start: clip.start,
                            length,
                            offset: clip.offset,
                            input_channel: clip.input_channel,
                            muted: clip.muted,
                            reversed: clip.reversed,
                            groove: clip.groove.clone(),
                            gain_db: clip.gain_db,
                            peaks_file: clip.peaks_file.clone(),
                            kind: Kind::Audio,
                            fade_enabled: clip.fade_enabled,
                            fade_in_samples: clip.fade_in_samples,
                            fade_out_samples: clip.fade_out_samples,
                            source_name: clip.pitch_correction_source_name.clone(),
                            source_offset: clip.pitch_correction_source_offset,
                            source_length: clip.pitch_correction_source_length,
                            preview_name: clip.pitch_correction_preview_name.clone(),
                            pitch_correction_points: clip.pitch_correction_points.clone(),
                            pitch_correction_frame_likeness: clip.pitch_correction_frame_likeness,
                            pitch_correction_inertia_ms: clip.pitch_correction_inertia_ms,
                            pitch_correction_formant_compensation: clip
                                .pitch_correction_formant_compensation,
                            pitch_correction_detector: Default::default(),
                            pitch_correction_mode: Default::default(),
                            #[cfg(feature = "plugins")]
                            plugin_graph_json: clip.plugin_graph_json.clone(),
                        })
                    } else {
                        Some(Action::AddGroupedClip {
                            track_name: track_name.clone(),
                            kind: Kind::Audio,
                            audio_clip: Some(Box::new(audio_clip_to_data(&clip))),
                            midi_clip: None,
                        })
                    }
                }
                Kind::MIDI => {
                    let clip = track_lock.midi.clips().get(clip_idx).cloned()?;
                    if clip.grouped_clips.is_empty() {
                        let length = clip.end.saturating_sub(clip.start);
                        Some(Action::AddClip {
                            clip_id: clip.id.clone(),
                            name: clip.name.clone(),
                            track_name: track_name.clone(),
                            start: clip.start,
                            length,
                            offset: clip.offset,
                            input_channel: clip.input_channel,
                            muted: clip.muted,
                            reversed: clip.reversed,
                            groove: clip.groove.clone(),
                            gain_db: 0.0,
                            peaks_file: None,
                            kind: Kind::MIDI,
                            fade_enabled: true,
                            fade_in_samples: DEFAULT_FADE_SAMPLES,
                            fade_out_samples: DEFAULT_FADE_SAMPLES,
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
                    } else {
                        Some(Action::AddGroupedClip {
                            track_name: track_name.clone(),
                            kind: Kind::MIDI,
                            audio_clip: None,
                            midi_clip: Some(midi_clip_to_data(&clip)),
                        })
                    }
                }
            }
        }

        Action::RenameClip {
            track_name,
            kind,
            clip_index,
            new_name: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let old_name = match kind {
                Kind::Audio => track_lock
                    .audio
                    .clips()
                    .get(*clip_index)
                    .cloned()?
                    .name
                    .clone(),
                Kind::MIDI => track_lock
                    .midi
                    .clips()
                    .get(*clip_index)
                    .cloned()?
                    .name
                    .clone(),
            };
            Some(Action::RenameClip {
                track_name: track_name.clone(),
                kind: *kind,
                clip_index: *clip_index,
                new_name: old_name,
            })
        }

        Action::SetClipIdentity {
            track_name,
            kind,
            clip_index,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let (old_id, old_name) = match kind {
                Kind::Audio => {
                    let clip = track_lock.audio.clips().get(*clip_index).cloned()?;
                    (clip.id.clone(), clip.name.clone())
                }
                Kind::MIDI => {
                    let clip = track_lock.midi.clips().get(*clip_index).cloned()?;
                    (clip.id.clone(), clip.name.clone())
                }
            };
            Some(Action::SetClipIdentity {
                track_name: track_name.clone(),
                kind: *kind,
                clip_index: *clip_index,
                new_id: old_id,
                new_name: old_name,
            })
        }

        Action::ClipMove {
            kind,
            from,
            to,
            copy,
        } => {
            let (original_start, original_input_channel) = {
                let source_track = state.tracks.get(&from.track_name)?;
                let source_lock = source_track.lock();
                match kind {
                    Kind::Audio => {
                        let clip = source_lock.audio.clips().get(from.clip_index).cloned()?;
                        (clip.start, clip.input_channel)
                    }
                    Kind::MIDI => {
                        let clip = source_lock.midi.clips().get(from.clip_index).cloned()?;
                        (clip.start, clip.input_channel)
                    }
                }
            };

            if *copy {
                let dest_track = state.tracks.get(&to.track_name)?;
                let dest_lock = dest_track.lock();
                let clip_idx = match kind {
                    Kind::Audio => dest_lock.audio.clips().len(),
                    Kind::MIDI => dest_lock.midi.clips().len(),
                };
                Some(Action::RemoveClip {
                    track_name: to.track_name.clone(),
                    kind: *kind,
                    clip_indices: vec![clip_idx],
                })
            } else {
                let dest_track = state.tracks.get(&to.track_name)?;
                let dest_lock = dest_track.lock();
                let dest_len = match kind {
                    Kind::Audio => dest_lock.audio.clips().len(),
                    Kind::MIDI => dest_lock.midi.clips().len(),
                };
                let moved_clip_index = if from.track_name == to.track_name {
                    dest_len.saturating_sub(1)
                } else {
                    dest_len
                };
                Some(Action::ClipMove {
                    kind: *kind,
                    from: ClipMoveFrom {
                        track_name: to.track_name.clone(),
                        clip_index: moved_clip_index,
                    },
                    to: ClipMoveTo {
                        track_name: from.track_name.clone(),
                        sample_offset: original_start,
                        input_channel: original_input_channel,
                    },
                    copy: false,
                })
            }
        }

        Action::SetClipFade {
            track_name,
            clip_index,
            kind,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            match kind {
                Kind::Audio => {
                    let clip = track_lock.audio.clips().get(*clip_index).cloned()?;
                    Some(Action::SetClipFade {
                        track_name: track_name.clone(),
                        clip_index: *clip_index,
                        kind: *kind,
                        fade_enabled: clip.fade_enabled,
                        fade_in_samples: clip.fade_in_samples,
                        fade_out_samples: clip.fade_out_samples,
                    })
                }
                Kind::MIDI => Some(Action::SetClipFade {
                    track_name: track_name.clone(),
                    clip_index: *clip_index,
                    kind: *kind,
                    fade_enabled: true,
                    fade_in_samples: DEFAULT_FADE_SAMPLES,
                    fade_out_samples: DEFAULT_FADE_SAMPLES,
                }),
            }
        }

        Action::SetClipBounds {
            track_name,
            clip_index,
            kind,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            match kind {
                Kind::Audio => {
                    let clip = track_lock.audio.clips().get(*clip_index).cloned()?;
                    Some(Action::SetClipBounds {
                        track_name: track_name.clone(),
                        clip_index: *clip_index,
                        kind: *kind,
                        start: clip.start,
                        length: clip.end.saturating_sub(clip.start).max(1),
                        offset: clip.offset,
                    })
                }
                Kind::MIDI => {
                    let clip = track_lock.midi.clips().get(*clip_index).cloned()?;
                    Some(Action::SetClipBounds {
                        track_name: track_name.clone(),
                        clip_index: *clip_index,
                        kind: *kind,
                        start: clip.start,
                        length: clip.end.saturating_sub(clip.start).max(1),
                        offset: clip.offset,
                    })
                }
            }
        }

        Action::SetClipMuted {
            track_name,
            clip_index,
            kind,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let muted = match kind {
                Kind::Audio => track_lock.audio.clips().get(*clip_index).cloned()?.muted,
                Kind::MIDI => track_lock.midi.clips().get(*clip_index).cloned()?.muted,
            };
            Some(Action::SetClipMuted {
                track_name: track_name.clone(),
                clip_index: *clip_index,
                kind: *kind,
                muted,
            })
        }

        Action::SetClipReversed {
            track_name,
            clip_index,
            kind,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let reversed = match kind {
                Kind::Audio => track_lock.audio.clips().get(*clip_index).cloned()?.reversed,
                Kind::MIDI => track_lock.midi.clips().get(*clip_index).cloned()?.reversed,
            };
            Some(Action::SetClipReversed {
                track_name: track_name.clone(),
                clip_index: *clip_index,
                kind: *kind,
                reversed,
            })
        }

        Action::SetClipGroove {
            track_name,
            clip_index,
            kind,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let groove = match kind {
                Kind::Audio => track_lock
                    .audio
                    .clips()
                    .get(*clip_index)
                    .cloned()?
                    .groove
                    .clone(),
                Kind::MIDI => track_lock
                    .midi
                    .clips()
                    .get(*clip_index)
                    .cloned()?
                    .groove
                    .clone(),
            };
            Some(Action::SetClipGroove {
                track_name: track_name.clone(),
                clip_index: *clip_index,
                kind: *kind,
                groove,
            })
        }

        Action::SetClipSourceName {
            track_name,
            clip_index,
            kind,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let name = match kind {
                Kind::Audio => track_lock
                    .audio
                    .clips()
                    .get(*clip_index)
                    .cloned()?
                    .name
                    .clone(),
                Kind::MIDI => track_lock
                    .midi
                    .clips()
                    .get(*clip_index)
                    .cloned()?
                    .name
                    .clone(),
            };
            Some(Action::SetClipSourceName {
                track_name: track_name.clone(),
                kind: *kind,
                clip_index: *clip_index,
                name,
            })
        }

        Action::SetClipPitchCorrection {
            track_name,
            clip_index,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let clip = track_lock.audio.clips().get(*clip_index).cloned()?;
            Some(Action::SetClipPitchCorrection {
                track_name: track_name.clone(),
                clip_index: *clip_index,
                layer_id: None,
                preview_name: clip.pitch_correction_preview_name.clone(),
                source_name: clip.pitch_correction_source_name.clone(),
                source_offset: clip.pitch_correction_source_offset,
                source_length: clip.pitch_correction_source_length,
                pitch_correction_points: clip.pitch_correction_points.clone(),
                pitch_correction_frame_likeness: clip.pitch_correction_frame_likeness,
                pitch_correction_inertia_ms: clip.pitch_correction_inertia_ms,
                pitch_correction_formant_compensation: clip.pitch_correction_formant_compensation,
            })
        }

        #[cfg(feature = "plugins")]
        Action::SetClipPluginGraphJson {
            track_name,
            clip_index,
            plugin_graph_json: _,
        } => {
            let track = state.tracks.get(track_name)?;
            let track_lock = track.lock();
            let plugin_graph_json = track_lock
                .audio
                .clips()
                .get(*clip_index)
                .map(|clip| clip.plugin_graph_json.clone())
                .unwrap_or_default();
            Some(Action::SetClipPluginGraphJson {
                track_name: track_name.clone(),
                clip_index: *clip_index,
                plugin_graph_json,
            })
        }

        Action::Connect {
            from_track,
            from_port,
            to_track,
            to_port,
            kind,
        } => Some(Action::Disconnect {
            from_track: from_track.clone(),
            from_port: *from_port,
            to_track: to_track.clone(),
            to_port: *to_port,
            kind: *kind,
        }),

        Action::Disconnect {
            from_track,
            from_port,
            to_track,
            to_port,
            kind,
        } => Some(Action::Connect {
            from_track: from_track.clone(),
            from_port: *from_port,
            to_track: to_track.clone(),
            to_port: *to_port,
            kind: *kind,
        }),

        #[cfg(feature = "plugins")]
        Action::TrackConnectVst3Audio {
            track_name,
            from_node,
            from_port,
            to_node,
            to_port,
        } => Some(Action::TrackDisconnectVst3Audio {
            track_name: track_name.clone(),
            from_node: from_node.clone(),
            from_port: *from_port,
            to_node: to_node.clone(),
            to_port: *to_port,
        }),

        #[cfg(feature = "plugins")]
        Action::TrackDisconnectVst3Audio {
            track_name,
            from_node,
            from_port,
            to_node,
            to_port,
        } => Some(Action::TrackConnectVst3Audio {
            track_name: track_name.clone(),
            from_node: from_node.clone(),
            from_port: *from_port,
            to_node: to_node.clone(),
            to_port: *to_port,
        }),

        #[cfg(feature = "plugins")]
        Action::TrackConnectPluginAudio {
            track_name,
            from_node,
            from_port,
            to_node,
            to_port,
        } => Some(Action::TrackDisconnectPluginAudio {
            track_name: track_name.clone(),
            from_node: from_node.clone(),
            from_port: *from_port,
            to_node: to_node.clone(),
            to_port: *to_port,
        }),

        #[cfg(feature = "plugins")]
        Action::TrackDisconnectPluginAudio {
            track_name,
            from_node,
            from_port,
            to_node,
            to_port,
        } => Some(Action::TrackConnectPluginAudio {
            track_name: track_name.clone(),
            from_node: from_node.clone(),
            from_port: *from_port,
            to_node: to_node.clone(),
            to_port: *to_port,
        }),

        #[cfg(feature = "plugins")]
        Action::TrackConnectPluginMidi {
            track_name,
            from_node,
            from_port,
            to_node,
            to_port,
        } => Some(Action::TrackDisconnectPluginMidi {
            track_name: track_name.clone(),
            from_node: from_node.clone(),
            from_port: *from_port,
            to_node: to_node.clone(),
            to_port: *to_port,
        }),

        #[cfg(feature = "plugins")]
        Action::TrackDisconnectPluginMidi {
            track_name,
            from_node,
            from_port,
            to_node,
            to_port,
        } => Some(Action::TrackConnectPluginMidi {
            track_name: track_name.clone(),
            from_node: from_node.clone(),
            from_port: *from_port,
            to_node: to_node.clone(),
            to_port: *to_port,
        }),

        Action::TrackConnectAudio {
            track_name,
            from,
            from_port,
            to,
            to_port,
        } => Some(Action::TrackDisconnectAudio {
            track_name: track_name.clone(),
            from: from.clone(),
            from_port: *from_port,
            to: to.clone(),
            to_port: *to_port,
        }),

        Action::TrackDisconnectAudio {
            track_name,
            from,
            from_port,
            to,
            to_port,
        } => Some(Action::TrackConnectAudio {
            track_name: track_name.clone(),
            from: from.clone(),
            from_port: *from_port,
            to: to.clone(),
            to_port: *to_port,
        }),

        Action::TrackConnectMidi {
            track_name,
            from,
            from_port,
            to,
            to_port,
        } => Some(Action::TrackDisconnectMidi {
            track_name: track_name.clone(),
            from: from.clone(),
            from_port: *from_port,
            to: to.clone(),
            to_port: *to_port,
        }),

        Action::TrackDisconnectMidi {
            track_name,
            from,
            from_port,
            to,
            to_port,
        } => Some(Action::TrackConnectMidi {
            track_name: track_name.clone(),
            from: from.clone(),
            from_port: *from_port,
            to: to.clone(),
            to_port: *to_port,
        }),

        #[cfg(feature = "plugins")]
        Action::TrackLoadClapPlugin { track_name, .. } => {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            Some(Action::TrackUnloadClapPluginInstance {
                track_name: track_name.clone(),
                instance_id: track.next_clap_instance_id.load(Ordering::Relaxed),
            })
        }

        #[cfg(feature = "plugins")]
        Action::TrackUnloadClapPlugin {
            track_name,
            plugin_id,
        } => Some(Action::TrackLoadClapPlugin {
            track_name: track_name.clone(),
            plugin_id: plugin_id.clone(),
            instance_id: None,
        }),

        #[cfg(feature = "plugins")]
        Action::TrackLoadVst3Plugin { track_name, .. } => {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            Some(Action::TrackUnloadVst3PluginInstance {
                track_name: track_name.clone(),
                instance_id: track.next_vst3_instance_id.load(Ordering::Relaxed),
            })
        }

        #[cfg(all(target_os = "macos", feature = "plugins"))]
        Action::TrackLoadAuPlugin { track_name, .. } => {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            Some(Action::TrackUnloadAuPluginInstance {
                track_name: track_name.clone(),
                instance_id: track.next_au_instance_id.load(Ordering::Relaxed),
            })
        }

        #[cfg(all(unix, feature = "plugins"))]
        Action::TrackLoadLv2Plugin { track_name, .. } => {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            Some(Action::TrackUnloadLv2PluginInstance {
                track_name: track_name.clone(),
                instance_id: track.next_lv2_instance_id.load(Ordering::Relaxed),
            })
        }

        #[cfg(feature = "plugins")]
        Action::TrackSetClapParameter {
            track_name,
            instance_id,
            param_id,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            let value = track.clap_parameter_value(*instance_id, *param_id)?;
            Some(Action::TrackSetClapParameter {
                track_name: track_name.clone(),
                instance_id: *instance_id,
                param_id: *param_id,
                value,
            })
        }

        #[cfg(feature = "plugins")]
        Action::ClipSetClapParameter {
            track_name,
            clip_idx,
            instance_id,
            param_id,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let mut track = track.lock();
            let value = track.clip_clap_parameter_value(*clip_idx, *instance_id, *param_id)?;
            Some(Action::ClipSetClapParameter {
                track_name: track_name.clone(),
                clip_idx: *clip_idx,
                instance_id: *instance_id,
                param_id: *param_id,
                value,
            })
        }

        #[cfg(feature = "plugins")]
        Action::TrackSetVst3Parameter {
            track_name,
            instance_id,
            ..
        } => {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            let snapshot = track.vst3_snapshot_state(*instance_id).ok()?;
            Some(Action::TrackVst3RestoreState {
                track_name: track_name.clone(),
                instance_id: *instance_id,
                state: snapshot,
            })
        }

        #[cfg(feature = "plugins")]
        Action::TrackSetPluginBypassed {
            track_name,
            instance_id,
            format,
            bypassed,
        } => {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            let current_bypassed = match format.as_str() {
                "CLAP" => track
                    .clap_plugins
                    .iter()
                    .find(|i| i.id == *instance_id)
                    .map(|i| i.processor.is_bypassed()),
                "VST3" => track
                    .vst3_plugins
                    .iter()
                    .find(|i| i.id == *instance_id)
                    .map(|i| i.processor.is_bypassed()),
                #[cfg(all(target_os = "macos", feature = "plugins"))]
                "AU" => track
                    .au_plugins
                    .iter()
                    .find(|i| i.id == *instance_id)
                    .map(|i| i.processor.is_bypassed()),
                #[cfg(all(unix, feature = "plugins"))]
                "LV2" => track
                    .lv2_plugins
                    .iter()
                    .find(|i| i.id == *instance_id)
                    .map(|i| i.processor.is_bypassed()),
                _ => None,
            };
            Some(Action::TrackSetPluginBypassed {
                track_name: track_name.clone(),
                instance_id: *instance_id,
                format: format.clone(),
                bypassed: current_bypassed.unwrap_or(!*bypassed),
            })
        }

        #[cfg(all(unix, feature = "plugins"))]
        Action::TrackSetLv2ControlValue { .. } => None,
        _ => None,
    }
}
