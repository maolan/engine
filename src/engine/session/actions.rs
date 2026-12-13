use super::*;

impl Engine {
    pub(crate) async fn handle_session_action(&mut self, action: SessionAction) {
        let sample_rate = self.sample_rate();
        let bpm = self.transport.tempo_bpm;
        let tsig_num = self.transport.tsig_num;
        let tsig_denom = self.transport.tsig_denom;
        let scene_length_timing = |launch_quantization| SessionSceneLengthTiming {
            launch_quantization,
            bpm,
            tsig_num,
            tsig_denom,
            sample_rate,
        };
        let session_active = self.transport.session_clip_playback_enabled && self.transport.playing;
        let quantize_reference_sample = if session_active {
            self.transport.session_transport_sample
        } else {
            self.transport.transport_sample
        };
        let quantize = |sample: usize, quantization: LaunchQuantization| -> usize {
            if !self.transport.transport_running && !session_active {
                return sample;
            }
            Track::quantize_sample_to_boundary(
                sample,
                quantization,
                bpm,
                tsig_num,
                tsig_denom,
                sample_rate,
            )
        };

        match action {
            SessionAction::LaunchClip {
                track_name,
                scene_index,
                clip_id,
                launch_quantization,
                loop_enabled,
                loop_start_samples,
                loop_end_samples,
            } => {
                let Some(track) = self.track_handle_by_name(&track_name) else {
                    tracing::warn!("Session launch for unknown track '{}'", track_name);
                    return;
                };
                let mut track = track.lock();
                let clip_id = if clip_id.is_empty() {
                    track
                        .rt
                        .session_slots
                        .get(&scene_index)
                        .map(|slot| slot.clip_id.clone())
                        .unwrap_or_default()
                } else {
                    clip_id
                };
                let kind = if track.audio.clips().iter().any(|c| c.id == clip_id) {
                    Kind::Audio
                } else if track.midi.clips().iter().any(|c| c.id == clip_id) {
                    Kind::MIDI
                } else if track
                    .rt
                    .session_clip_pool_audio
                    .iter()
                    .any(|c| c.id == clip_id)
                {
                    Kind::Audio
                } else if track
                    .rt
                    .session_clip_pool_midi
                    .iter()
                    .any(|c| c.id == clip_id)
                {
                    Kind::MIDI
                } else {
                    tracing::warn!(
                        "Session launch for unknown clip '{}' on track '{}'",
                        clip_id,
                        track_name
                    );
                    return;
                };
                let launch_at_sample = quantize(quantize_reference_sample, launch_quantization);
                track.schedule_session_launch(crate::track::PendingSessionLaunch {
                    scene_index,
                    clip_id,
                    kind,
                    launch_at_sample,
                    loop_enabled,
                    loop_start_samples,
                    loop_end_samples,
                });
            }
            SessionAction::StopClip {
                track_name,
                scene_index,
                launch_quantization,
            } => {
                let Some(track) = self.track_handle_by_name(&track_name) else {
                    return;
                };
                let stop_at_sample = quantize(quantize_reference_sample, launch_quantization);
                track
                    .lock()
                    .schedule_session_stop(scene_index, stop_at_sample);
            }
            SessionAction::LaunchScene {
                scene_index,
                launch_quantization,
            } => {
                let launch_at_sample = quantize(quantize_reference_sample, launch_quantization);
                self.session.session_current_scene_previous_scene =
                    self.session.session_current_scene;
                self.session.session_current_scene = Some(scene_index);
                self.session.session_current_scene_start_sample = launch_at_sample;
                let tracks: Vec<_> = self
                    .state_snapshot
                    .load_full()
                    .tracks
                    .values()
                    .cloned()
                    .collect();
                self.session.session_current_scene_length_samples =
                    Self::session_scene_length_samples(
                        &tracks,
                        scene_index,
                        None,
                        scene_length_timing(launch_quantization),
                    );
                for track in tracks {
                    let mut track_lock = track.lock();
                    let Some(slot) = track_lock.rt.session_slots.get(&scene_index) else {
                        continue;
                    };
                    if !slot.play_enabled {
                        continue;
                    }
                    let clip_id = slot.clip_id.clone();
                    let kind = if track_lock.audio.clips().iter().any(|c| c.id == clip_id) {
                        Kind::Audio
                    } else if track_lock.midi.clips().iter().any(|c| c.id == clip_id) {
                        Kind::MIDI
                    } else if track_lock
                        .rt
                        .session_clip_pool_audio
                        .iter()
                        .any(|c| c.id == clip_id)
                    {
                        Kind::Audio
                    } else if track_lock
                        .rt
                        .session_clip_pool_midi
                        .iter()
                        .any(|c| c.id == clip_id)
                    {
                        Kind::MIDI
                    } else {
                        continue;
                    };
                    track_lock.schedule_session_launch(crate::track::PendingSessionLaunch {
                        scene_index,
                        clip_id,
                        kind,
                        launch_at_sample,
                        loop_enabled: true,
                        loop_start_samples: 0,
                        loop_end_samples: 0,
                    });
                }
            }
            SessionAction::StopScene {
                scene_index,
                launch_quantization,
            } => {
                let stop_at_sample = quantize(quantize_reference_sample, launch_quantization);
                let tracks: Vec<_> = self
                    .state_snapshot
                    .load_full()
                    .tracks
                    .values()
                    .cloned()
                    .collect();
                for track in tracks {
                    track
                        .lock()
                        .schedule_session_stop(scene_index, stop_at_sample);
                }
            }
            SessionAction::QueueScene {
                scene_index,
                launch_quantization,
            } => {
                let tracks: Vec<_> = self
                    .state_snapshot
                    .load_full()
                    .tracks
                    .values()
                    .cloned()
                    .collect();

                // A previously queued scene is replaced by the new one.
                Self::cancel_session_scene_queue(&mut self.session.session_scene_queue, &tracks);
                self.session.session_scene_queue_length_samples = 0;

                // Fire at the next current-scene boundary. Scene length is
                // independent per scene: at least the selected snap interval
                // and at least the longest clip populated in that scene.
                // Fall back to currently playing clip pass length when no
                // current scene marker exists.
                let mut max_remaining = 0usize;
                let base_sample = if session_active {
                    self.transport.session_transport_sample
                } else {
                    self.transport.transport_sample
                };

                if let Some(current_scene) = self.session.session_current_scene {
                    let scene_length = if self.session.session_current_scene_length_samples > 0 {
                        self.session.session_current_scene_length_samples
                    } else {
                        Self::session_scene_length_samples(
                            &tracks,
                            current_scene,
                            Some(current_scene),
                            scene_length_timing(launch_quantization),
                        )
                    };
                    let elapsed =
                        base_sample.saturating_sub(self.session.session_current_scene_start_sample);
                    let boundary_offset = if elapsed == 0 {
                        scene_length
                    } else {
                        let remainder = elapsed % scene_length;
                        if remainder == 0 {
                            elapsed
                        } else {
                            elapsed.saturating_add(scene_length - remainder)
                        }
                    };
                    let launch_at_sample = self
                        .session
                        .session_current_scene_start_sample
                        .saturating_add(boundary_offset);
                    max_remaining = launch_at_sample.saturating_sub(base_sample);
                } else {
                    for track in &tracks {
                        let track_lock = track.lock();
                        for clip in &track_lock.rt.playing_session_clips {
                            let Some(clip_length) =
                                track_lock.session_clip_length(&clip.clip_id, clip.kind)
                            else {
                                continue;
                            };
                            if clip_length == 0 {
                                continue;
                            }
                            let loop_end = if clip.loop_enabled && clip.loop_end_samples > 0 {
                                clip.loop_end_samples.min(clip_length)
                            } else {
                                clip_length
                            };
                            let position = clip.play_position_samples.min(loop_end);
                            max_remaining = max_remaining.max(loop_end.saturating_sub(position));
                        }
                    }
                }
                let launch_at_sample = base_sample.saturating_add(max_remaining);
                let queued_scene_length = Self::session_scene_length_samples(
                    &tracks,
                    scene_index,
                    self.session.session_current_scene,
                    scene_length_timing(launch_quantization),
                );

                /// How a track behaves when the queued scene launches.
                enum SceneSwitch {
                    Play,
                    Stop,
                    InheritPlay,
                    Continue,
                }

                // Resolve a clip's kind from the timeline clips or the
                // session clip pool; `None` when the clip is unknown.
                let clip_kind = |track: &crate::track::TrackData, clip_id: &str| {
                    if track.audio.clips().iter().any(|c| c.id == clip_id) {
                        Some(Kind::Audio)
                    } else if track.midi.clips().iter().any(|c| c.id == clip_id) {
                        Some(Kind::MIDI)
                    } else if track
                        .rt
                        .session_clip_pool_audio
                        .iter()
                        .any(|c| c.id == clip_id)
                    {
                        Some(Kind::Audio)
                    } else if track
                        .rt
                        .session_clip_pool_midi
                        .iter()
                        .any(|c| c.id == clip_id)
                    {
                        Some(Kind::MIDI)
                    } else {
                        None
                    }
                };

                let mut queue_changed_anything = false;
                for track in &tracks {
                    let mut track_lock = track.lock();
                    // A slot with neither play nor stop marked inherits from
                    // the same track's slot in the previously playing scene
                    // (the most recently launched playing clip, falling back
                    // to the last fired scene). Inheriting "play" plays the
                    // previous scene's clip: it keeps going when already
                    // playing and starts when the track is silent. If the
                    // previous slot is also unmarked, the track keeps doing
                    // whatever it was doing.
                    let prev_scene = track_lock
                        .rt
                        .playing_session_clips
                        .last()
                        .map(|clip| clip.scene_index)
                        .or(self.session.session_current_scene);
                    let (play_marked, stop_marked, slot_clip_id) = track_lock
                        .rt
                        .session_slots
                        .get(&scene_index)
                        .map(|slot| {
                            (
                                slot.play_enabled,
                                slot.stop_enabled,
                                Some(slot.clip_id.clone()),
                            )
                        })
                        .unwrap_or((false, false, None));
                    let (prev_play_marked, prev_stop_marked, prev_clip_id) = prev_scene
                        .and_then(|scene| track_lock.rt.session_slots.get(&scene))
                        .map(|slot| (slot.play_enabled, slot.stop_enabled, slot.clip_id.clone()))
                        .unwrap_or((false, false, String::new()));
                    let switch = if play_marked {
                        SceneSwitch::Play
                    } else if stop_marked {
                        SceneSwitch::Stop
                    } else if prev_play_marked {
                        SceneSwitch::InheritPlay
                    } else if prev_stop_marked {
                        SceneSwitch::Stop
                    } else {
                        SceneSwitch::Continue
                    };
                    match switch {
                        SceneSwitch::Continue => continue,
                        SceneSwitch::InheritPlay => {
                            // The previous scene's clip plays: nothing to do
                            // while it is playing; start it when the track
                            // is silent.
                            if !track_lock.rt.playing_session_clips.is_empty() {
                                continue;
                            }
                            let Some(prev_scene) = prev_scene else {
                                continue;
                            };
                            if prev_clip_id.is_empty() {
                                continue;
                            }
                            let Some(kind) = clip_kind(&track_lock, &prev_clip_id) else {
                                continue;
                            };
                            track_lock.schedule_session_launch(
                                crate::track::PendingSessionLaunch {
                                    scene_index: prev_scene,
                                    clip_id: prev_clip_id,
                                    kind,
                                    launch_at_sample,
                                    loop_enabled: true,
                                    loop_start_samples: 0,
                                    loop_end_samples: 0,
                                },
                            );
                            queue_changed_anything = true;
                            continue;
                        }
                        SceneSwitch::Play | SceneSwitch::Stop => {}
                    }
                    for clip in &mut track_lock.rt.playing_session_clips {
                        clip.stop_at_sample = Some(launch_at_sample);
                    }
                    queue_changed_anything = true;
                    if matches!(switch, SceneSwitch::Stop) {
                        continue;
                    }
                    let Some(clip_id) = slot_clip_id else {
                        // Marked to play but the slot has no clip: the track
                        // goes silent when the scene launches.
                        continue;
                    };
                    let Some(kind) = clip_kind(&track_lock, &clip_id) else {
                        continue;
                    };
                    track_lock.schedule_session_launch(crate::track::PendingSessionLaunch {
                        scene_index,
                        clip_id,
                        kind,
                        launch_at_sample,
                        loop_enabled: true,
                        loop_start_samples: 0,
                        loop_end_samples: 0,
                    });
                }
                if queue_changed_anything || max_remaining > 0 {
                    self.session.session_scene_queue = Some((scene_index, launch_at_sample));
                    self.session.session_scene_queue_length_samples = queued_scene_length;
                }
            }
            SessionAction::StopAllClips => {
                let stop_at_sample = quantize(quantize_reference_sample, LaunchQuantization::Bar);
                let tracks: Vec<_> = self
                    .state_snapshot
                    .load_full()
                    .tracks
                    .values()
                    .cloned()
                    .collect();
                for track in tracks {
                    let mut track = track.lock();
                    for clip in &mut track.rt.playing_session_clips {
                        if clip.stop_at_sample.is_none() {
                            clip.stop_at_sample = Some(stop_at_sample);
                        }
                    }
                }
            }
        }
    }
}
