use super::super::*;
use super::*;

/// Multi-action inverse constructor for this feature's commands
/// (colocated from `crate::history::create_inverse_actions` in Phase 4).
pub(crate) fn undo_inverse_actions(action: &Action, state: &State) -> Option<Vec<Action>> {
    if let Action::ClearAllMidiLearnBindings = action {
        let mut actions = Vec::<Action>::new();
        for (track_name, track) in &state.tracks {
            let t = track.lock();
            let mut push_if_some =
                |target: crate::message::TrackMidiLearnTarget,
                 binding: Option<crate::message::MidiLearnBinding>| {
                    if binding.is_some() {
                        actions.push(Action::TrackSetMidiLearnBinding {
                            track_name: track_name.clone(),
                            target,
                            binding,
                        });
                    }
                };
            push_if_some(
                crate::message::TrackMidiLearnTarget::Volume,
                t.midi_learn.volume.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Balance,
                t.midi_learn.balance.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Mute,
                t.midi_learn.mute.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Solo,
                t.midi_learn.solo.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::Arm,
                t.midi_learn.arm.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::InputMonitor,
                t.midi_learn.input_monitor.clone(),
            );
            push_if_some(
                crate::message::TrackMidiLearnTarget::DiskMonitor,
                t.midi_learn.disk_monitor.clone(),
            );
        }
        return Some(actions);
    }

    #[cfg(feature = "plugins")]
    if let Action::TrackUnloadClapPlugin {
        track_name,
        plugin_id,
    } = action
    {
        let track = state.tracks.get(track_name)?;
        let track = track.lock();
        let instance = track
            .clap_plugins
            .iter()
            .find(|p| p.processor.plugin_id() == plugin_id)?;
        let id = instance.id;
        let state_snapshot = instance.processor.snapshot_state().ok()?;
        return Some(vec![
            Action::TrackLoadClapPlugin {
                track_name: track_name.clone(),
                plugin_id: plugin_id.clone(),
                instance_id: Some(id),
            },
            Action::TrackClapRestoreState {
                track_name: track_name.clone(),
                instance_id: id,
                state: state_snapshot,
            },
        ]);
    }

    #[cfg(feature = "plugins")]
    if let Action::TrackUnloadClapPluginInstance {
        track_name,
        instance_id,
    } = action
    {
        let track = state.tracks.get(track_name)?;
        let track = track.lock();
        let instance = track.clap_plugins.iter().find(|p| p.id == *instance_id)?;
        let plugin_id = instance.processor.plugin_id().to_string();
        let state_snapshot = instance.processor.snapshot_state().ok()?;
        return Some(vec![
            Action::TrackLoadClapPlugin {
                track_name: track_name.clone(),
                plugin_id,
                instance_id: Some(*instance_id),
            },
            Action::TrackClapRestoreState {
                track_name: track_name.clone(),
                instance_id: *instance_id,
                state: state_snapshot,
            },
        ]);
    }

    #[cfg(feature = "plugins")]
    if let Action::TrackUnloadVst3PluginInstance {
        track_name,
        instance_id,
    } = action
    {
        let track = state.tracks.get(track_name)?;
        let track = track.lock();
        let instance = track.vst3_plugins.iter().find(|p| p.id == *instance_id)?;
        let plugin_id = instance.processor.plugin_id().to_string();
        let state_snapshot = instance.processor.snapshot_state().ok()?;
        return Some(vec![
            Action::TrackLoadVst3Plugin {
                track_name: track_name.clone(),
                plugin_id,
                instance_id: Some(*instance_id),
            },
            Action::TrackVst3RestoreState {
                track_name: track_name.clone(),
                instance_id: *instance_id,
                state: state_snapshot,
            },
        ]);
    }

    #[cfg(all(unix, feature = "plugins"))]
    {
        if let Action::TrackUnloadLv2PluginInstance {
            track_name,
            instance_id,
        } = action
        {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            let instance = track.lv2_plugins.iter().find(|p| p.id == *instance_id)?;
            let uri = instance.processor.uri().to_string();
            let state_snapshot = instance.processor.snapshot_state().ok()?;
            return Some(vec![
                Action::TrackLoadLv2Plugin {
                    track_name: track_name.clone(),
                    plugin_uri: uri,
                    instance_id: Some(*instance_id),
                },
                Action::TrackSetLv2PluginState {
                    track_name: track_name.clone(),
                    instance_id: *instance_id,
                    state: state_snapshot,
                },
            ]);
        }
    }

    if let Action::RemoveTrack(track_name) = action {
        let mut actions = Vec::new();
        {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            actions.push(Action::AddTrack {
                name: track.name.clone(),
                audio_ins: track.primary_audio_ins(),
                midi_ins: track.midi.ins.len(),
                audio_outs: track.primary_audio_outs(),
                midi_outs: track.midi.outs.len(),
                folder: track.is_folder,
                mixosc_addr: track.mixosc_addr.clone(),
            });
            if let Some(parent_name) = track.parent_track.as_ref() {
                actions.push(Action::TrackSetParent {
                    track_name: track.name.clone(),
                    parent_name: Some(parent_name.clone()),
                });
            }
            for _ in track.primary_audio_ins()..track.audio.ins.len() {
                actions.push(Action::TrackAddAudioInput(track.name.clone()));
            }
            for _ in track.primary_audio_outs()..track.audio.outs.len() {
                actions.push(Action::TrackAddAudioOutput(track.name.clone()));
            }

            let input_samples = track.extra_input_latency();
            let output_samples = track.extra_output_latency();
            if input_samples != 0 || output_samples != 0 {
                actions.push(Action::TrackSetExtraLatency {
                    track_name: track.name.clone(),
                    input_samples,
                    output_samples,
                });
            }

            let level = track.level();
            if level != 0.0 {
                actions.push(Action::TrackLevel(track.name.clone(), level));
            }
            let balance = track.balance();
            if balance != 0.0 {
                actions.push(Action::TrackBalance(track.name.clone(), balance));
            }
            if track.armed() {
                actions.push(Action::TrackToggleArm(track.name.clone()));
            }
            if track.muted() {
                actions.push(Action::TrackToggleMute(track.name.clone()));
            }
            if track.soloed() {
                actions.push(Action::TrackToggleSolo(track.name.clone()));
            }
            for (lane, &monitor) in track.input_monitor().iter().enumerate() {
                if monitor {
                    actions.push(Action::TrackToggleInputMonitor {
                        track_name: track.name.clone(),
                        lane,
                    });
                }
            }
            for (lane, &monitor) in track.disk_monitor().iter().enumerate() {
                if !monitor {
                    actions.push(Action::TrackToggleDiskMonitor {
                        track_name: track.name.clone(),
                        lane,
                    });
                }
            }
            for (lane, &monitor) in track.midi_input_monitor().iter().enumerate() {
                if monitor {
                    actions.push(Action::TrackToggleMidiInputMonitor {
                        track_name: track.name.clone(),
                        lane,
                    });
                }
            }
            for (lane, &monitor) in track.midi_disk_monitor().iter().enumerate() {
                if !monitor {
                    actions.push(Action::TrackToggleMidiDiskMonitor {
                        track_name: track.name.clone(),
                        lane,
                    });
                }
            }
            if let Some(color) = track.color {
                actions.push(Action::TrackSetColor {
                    track_name: track.name.clone(),
                    color: Some(color),
                });
            }
            if track.midi_learn.volume.is_some() {
                actions.push(Action::TrackSetMidiLearnBinding {
                    track_name: track.name.clone(),
                    target: crate::message::TrackMidiLearnTarget::Volume,
                    binding: track.midi_learn.volume.clone(),
                });
            }
            if track.midi_learn.balance.is_some() {
                actions.push(Action::TrackSetMidiLearnBinding {
                    track_name: track.name.clone(),
                    target: crate::message::TrackMidiLearnTarget::Balance,
                    binding: track.midi_learn.balance.clone(),
                });
            }
            if track.midi_learn.mute.is_some() {
                actions.push(Action::TrackSetMidiLearnBinding {
                    track_name: track.name.clone(),
                    target: crate::message::TrackMidiLearnTarget::Mute,
                    binding: track.midi_learn.mute.clone(),
                });
            }
            if track.midi_learn.solo.is_some() {
                actions.push(Action::TrackSetMidiLearnBinding {
                    track_name: track.name.clone(),
                    target: crate::message::TrackMidiLearnTarget::Solo,
                    binding: track.midi_learn.solo.clone(),
                });
            }
            if track.midi_learn.arm.is_some() {
                actions.push(Action::TrackSetMidiLearnBinding {
                    track_name: track.name.clone(),
                    target: crate::message::TrackMidiLearnTarget::Arm,
                    binding: track.midi_learn.arm.clone(),
                });
            }
            if track.midi_learn.input_monitor.is_some() {
                actions.push(Action::TrackSetMidiLearnBinding {
                    track_name: track.name.clone(),
                    target: crate::message::TrackMidiLearnTarget::InputMonitor,
                    binding: track.midi_learn.input_monitor.clone(),
                });
            }
            if track.midi_learn.disk_monitor.is_some() {
                actions.push(Action::TrackSetMidiLearnBinding {
                    track_name: track.name.clone(),
                    target: crate::message::TrackMidiLearnTarget::DiskMonitor,
                    binding: track.midi_learn.disk_monitor.clone(),
                });
            }
            for clip in track.audio.clips().iter() {
                let length = clip.end.saturating_sub(clip.start).max(1);
                actions.push(Action::AddClip {
                    clip_id: clip.id.clone(),
                    name: clip.name.clone(),
                    track_name: track.name.clone(),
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
                });
            }
            for clip in track.midi.clips().iter() {
                let length = clip.end.saturating_sub(clip.start).max(1);
                actions.push(Action::AddClip {
                    clip_id: clip.id.clone(),
                    name: clip.name.clone(),
                    track_name: track.name.clone(),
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
                });
            }

            #[cfg(feature = "plugins")]
            for instance in &track.vst3_plugins {
                let id = instance.id;
                let plugin_id = instance.processor.plugin_id().to_string();
                if let Ok(state) = instance.processor.snapshot_state() {
                    actions.push(Action::TrackLoadVst3Plugin {
                        track_name: track.name.clone(),
                        plugin_id,
                        instance_id: Some(id),
                    });
                    actions.push(Action::TrackVst3RestoreState {
                        track_name: track.name.clone(),
                        instance_id: id,
                        state,
                    });
                }
            }

            #[cfg(feature = "plugins")]
            for (id, plugin_id, state) in track.clap_snapshot_all_states() {
                actions.push(Action::TrackLoadClapPlugin {
                    track_name: track.name.clone(),
                    plugin_id,
                    instance_id: Some(id),
                });
                actions.push(Action::TrackClapRestoreState {
                    track_name: track.name.clone(),
                    instance_id: id,
                    state,
                });
            }

            #[cfg(all(unix, feature = "plugins"))]
            for instance in &track.lv2_plugins {
                let id = instance.id;
                let uri = instance.processor.uri().to_string();
                if let Ok(state) = instance.processor.snapshot_state() {
                    actions.push(Action::TrackLoadLv2Plugin {
                        track_name: track.name.clone(),
                        plugin_uri: uri,
                        instance_id: Some(id),
                    });
                    actions.push(Action::TrackSetLv2PluginState {
                        track_name: track.name.clone(),
                        instance_id: id,
                        state,
                    });
                }
            }

            #[cfg(feature = "plugins")]
            for conn in &track.plugin_midi_connections {
                actions.push(Action::TrackConnectPluginMidi {
                    track_name: track.name.clone(),
                    from_node: conn.from_node.clone(),
                    from_port: conn.from_port,
                    to_node: conn.to_node.clone(),
                    to_port: conn.to_port,
                });
            }
        }

        let mut seen_audio = std::collections::HashSet::<(String, usize, String, usize)>::new();
        let mut seen_midi = std::collections::HashSet::<(String, usize, String, usize)>::new();

        // Parent/child wiring is restored by TrackSetParent, so don't also capture it as a
        // generic Connect action (that would create duplicate connections on undo).
        let (parent_name, child_names) = {
            let track = state.tracks.get(track_name)?;
            let track = track.lock();
            let parent = track.parent_track.clone();
            let children: HashSet<String> = track
                .child_tracks
                .iter()
                .map(|c| c.lock().name.clone())
                .collect();
            (parent, children)
        };
        let is_family =
            |other: &str| parent_name.as_deref() == Some(other) || child_names.contains(other);

        for (from_name, from_track_handle) in &state.tracks {
            let from_track = from_track_handle.lock();
            for (from_port, out) in from_track.audio.outs.iter().enumerate() {
                let conns: Vec<Arc<AudioIO>> = out.connections().to_vec();
                for conn in conns {
                    for (to_name, to_track_handle) in &state.tracks {
                        let to_track = to_track_handle.lock();
                        for (to_port, to_in) in to_track.audio.ins.iter().enumerate() {
                            let other_name = if from_name == track_name {
                                to_name
                            } else {
                                from_name
                            };
                            if from_name != to_name
                                && Arc::ptr_eq(&conn, to_in)
                                && (from_name == track_name || to_name == track_name)
                                && !is_family(other_name)
                                && seen_audio.insert((
                                    from_name.to_string(),
                                    from_port,
                                    to_name.to_string(),
                                    to_port,
                                ))
                            {
                                actions.push(Action::Connect {
                                    from_track: from_name.to_string(),
                                    from_port,
                                    to_track: to_name.to_string(),
                                    to_port,
                                    kind: Kind::Audio,
                                });
                            }
                        }
                    }
                }
            }

            for (from_port, out) in from_track.midi.outs.iter().enumerate() {
                let conns: Vec<Arc<MIDIIO>> = out.connections();
                for conn in conns {
                    for (to_name, to_track_handle) in &state.tracks {
                        let to_track = to_track_handle.lock();
                        for (to_port, to_in) in to_track.midi.ins.iter().enumerate() {
                            let other_name = if from_name == track_name {
                                to_name
                            } else {
                                from_name
                            };
                            if from_name != to_name
                                && Arc::ptr_eq(&conn, to_in)
                                && (from_name == track_name || to_name == track_name)
                                && !is_family(other_name)
                                && seen_midi.insert((
                                    from_name.to_string(),
                                    from_port,
                                    to_name.to_string(),
                                    to_port,
                                ))
                            {
                                actions.push(Action::Connect {
                                    from_track: from_name.to_string(),
                                    from_port,
                                    to_track: to_name.to_string(),
                                    to_port,
                                    kind: Kind::MIDI,
                                });
                            }
                        }
                    }
                }
            }
        }

        for (to_name, to_track_handle) in &state.tracks {
            if to_name != track_name {
                continue;
            }
            let to_track = to_track_handle.lock();
            for (to_port, to_in) in to_track.audio.ins.iter().enumerate() {
                for (from_name, from_track_handle) in &state.tracks {
                    let from_track = from_track_handle.lock();
                    for (from_port, out) in from_track.audio.outs.iter().enumerate() {
                        let conns: Vec<Arc<AudioIO>> = out.connections().to_vec();
                        if from_name != to_name
                            && conns.iter().any(|conn| Arc::ptr_eq(conn, to_in))
                            && !is_family(from_name)
                            && seen_audio.insert((
                                from_name.to_string(),
                                from_port,
                                to_name.to_string(),
                                to_port,
                            ))
                        {
                            actions.push(Action::Connect {
                                from_track: from_name.to_string(),
                                from_port,
                                to_track: to_name.to_string(),
                                to_port,
                                kind: Kind::Audio,
                            });
                        }
                    }
                }
            }
            for (to_port, to_in) in to_track.midi.ins.iter().enumerate() {
                for (from_name, from_track_handle) in &state.tracks {
                    let from_track = from_track_handle.lock();
                    for (from_port, out) in from_track.midi.outs.iter().enumerate() {
                        let conns: Vec<Arc<MIDIIO>> = out.connections();
                        if from_name != to_name
                            && conns.iter().any(|conn| Arc::ptr_eq(conn, to_in))
                            && !is_family(from_name)
                            && seen_midi.insert((
                                from_name.to_string(),
                                from_port,
                                to_name.to_string(),
                                to_port,
                            ))
                        {
                            actions.push(Action::Connect {
                                from_track: from_name.to_string(),
                                from_port,
                                to_track: to_name.to_string(),
                                to_port,
                                kind: Kind::MIDI,
                            });
                        }
                    }
                }
            }
        }

        return Some(actions);
    }

    if let Action::ClipMove {
        kind: Kind::Audio,
        from,
        to,
        copy,
    } = action
    {
        let mut actions = vec![create_inverse_action(action, state)?];
        if *copy {
            let dest_track = state.tracks.get(&to.track_name)?;
            let dest_track = dest_track.lock();
            append_audio_clip_fade_restores(
                &mut actions,
                &to.track_name,
                &dest_track.audio.clips(),
            );
        } else if from.track_name == to.track_name {
            let track = state.tracks.get(&from.track_name)?;
            let track = track.lock();
            let mut clips = track.audio.clips().iter().cloned().collect::<Vec<_>>();
            if from.clip_index < clips.len() {
                let moved = clips.remove(from.clip_index);
                clips.push(moved);
            }
            append_audio_clip_fade_restores(&mut actions, &from.track_name, &clips);
        } else {
            let source_track = state.tracks.get(&from.track_name)?;
            let source_track = source_track.lock();
            let mut source_clips = source_track
                .audio
                .clips()
                .iter()
                .cloned()
                .collect::<Vec<_>>();
            if from.clip_index < source_clips.len() {
                let moved = source_clips.remove(from.clip_index);
                source_clips.push(moved);
            }
            append_audio_clip_fade_restores(&mut actions, &from.track_name, &source_clips);

            let dest_track = state.tracks.get(&to.track_name)?;
            let dest_track = dest_track.lock();
            append_audio_clip_fade_restores(
                &mut actions,
                &to.track_name,
                &dest_track.audio.clips(),
            );
        }
        return Some(actions);
    }

    undo_inverse(action, state).map(|a| vec![a])
}
