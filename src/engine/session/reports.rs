use super::*;

impl Engine {
    pub(crate) async fn publish_session_runtime_reports(&mut self) {
        let mut current = HashMap::<(String, usize), (SessionSlotState, usize, usize)>::new();
        {
            let state = self.state_snapshot.load_full();
            if let Some((queued_scene, queued_launch_at)) = self.session.session_scene_queue {
                // Drop the queue marker once it has fired: no matching
                // pending launch or scheduled stop remains and the session
                // transport has passed the launch time. The transport check
                // matters when the queued scene scheduled nothing (all
                // tracks continue): the marker must still hold until the
                // launch time arrives. The fired scene becomes the current
                // one.
                let still_pending = state.tracks.values().any(|track| {
                    let track = track.lock();
                    track.rt.pending_session_launches.iter().any(|launch| {
                        launch.scene_index == queued_scene
                            && launch.launch_at_sample == queued_launch_at
                    }) || track
                        .rt
                        .playing_session_clips
                        .iter()
                        .any(|clip| clip.stop_at_sample == Some(queued_launch_at))
                });
                if !still_pending && self.transport.session_transport_sample >= queued_launch_at {
                    if let Some(current_scene) = self.session.session_current_scene {
                        let scene_start = self.session.session_current_scene_start_sample;
                        let elapsed = queued_launch_at.saturating_sub(scene_start);
                        self.record_completed_session_scene_span(
                            &state.tracks,
                            current_scene,
                            self.session.session_current_scene_previous_scene,
                            scene_start,
                            elapsed,
                        );
                    }
                    self.session.session_scene_queue = None;
                    self.session.session_current_scene_previous_scene =
                        self.session.session_current_scene;
                    self.session.session_current_scene = Some(queued_scene);
                    self.session.session_current_scene_start_sample = queued_launch_at;
                    self.session.session_current_scene_length_samples =
                        self.session.session_scene_queue_length_samples;
                    self.session.session_scene_queue_length_samples = 0;
                }
            }
            if let Some(current_scene) = self.session.session_current_scene
                && self.session.session_current_scene_length_samples > 0
            {
                self.record_completed_session_scene_span(
                    &state.tracks,
                    current_scene,
                    self.session.session_current_scene_previous_scene,
                    self.session.session_current_scene_start_sample,
                    self.transport
                        .session_transport_sample
                        .saturating_sub(self.session.session_current_scene_start_sample),
                );
            }
            for (track_name, track) in &state.tracks {
                let track = track.lock();
                for launch in &track.rt.pending_session_launches {
                    current.insert(
                        (track_name.clone(), launch.scene_index),
                        (SessionSlotState::Queued, 0, 0),
                    );
                }
                for clip in &track.rt.playing_session_clips {
                    if self.session.session_current_scene_length_samples == 0
                        && let Some(clip_length) =
                            track.session_clip_length(&clip.clip_id, clip.kind)
                    {
                        let scene_report = self
                            .session
                            .session_current_scene
                            .map(|_| self.session.session_current_scene_length_samples)
                            .filter(|length| *length > 0)
                            .map(|length| {
                                (
                                    self.session
                                        .session_current_scene
                                        .unwrap_or(clip.scene_index),
                                    self.session.session_current_scene_start_sample,
                                    self.transport.session_transport_sample.saturating_sub(
                                        self.session.session_current_scene_start_sample,
                                    ),
                                    length,
                                )
                            });
                        let launch_sample = self
                            .transport
                            .session_transport_sample
                            .saturating_sub(clip.elapsed_samples);
                        let (
                            report_scene_index,
                            report_start_sample,
                            report_elapsed,
                            report_length,
                        ) = scene_report.unwrap_or((
                            clip.scene_index,
                            launch_sample,
                            clip.elapsed_samples,
                            clip_length,
                        ));
                        if report_length == 0 {
                            continue;
                        }
                        let completed_passes = report_elapsed / report_length;
                        for pass_index in 0..completed_passes {
                            self.record_session_completed_clip_pass(
                                track_name.clone(),
                                report_scene_index,
                                clip.clip_id.clone(),
                                pass_index,
                                report_start_sample.saturating_add(pass_index * report_length),
                                report_length,
                            );
                        }
                    }
                    current.insert(
                        (track_name.clone(), clip.scene_index),
                        (
                            SessionSlotState::Playing,
                            clip.play_position_samples,
                            clip.elapsed_samples,
                        ),
                    );
                }
            }
        }

        if self
            .session
            .last_session_report_publish
            .is_some_and(|t| t.elapsed() < SessionFields::SESSION_RUNTIME_REPORT_INTERVAL)
        {
            return;
        }

        let snapshot = self
            .session
            .session_runtime_snapshot_producer
            .write_buffer();
        snapshot.session_sample = self.transport.session_transport_sample;
        snapshot.slots.clear();
        snapshot.slots.extend(current.iter().map(
            |((track_name, scene_index), (state, play_position_samples, elapsed_samples))| {
                crate::meter::SessionRuntimeSlotSnapshot {
                    track_name: track_name.clone(),
                    scene_index: *scene_index,
                    state: *state,
                    play_position_samples: *play_position_samples,
                    elapsed_samples: *elapsed_samples,
                }
            },
        ));
        snapshot.completed_clip_passes = self.session.session_completed_clip_passes.clone();
        snapshot.current_scene = self.session.session_current_scene;
        self.session.session_runtime_snapshot_producer.publish();
        self.session.last_session_report_publish = Some(Instant::now());
    }

    pub(super) fn cancel_session_scene_queue(
        queue: &mut Option<(usize, usize)>,
        tracks: &[crate::state::TrackHandle],
    ) {
        let Some((prev_scene, prev_launch_at)) = queue.take() else {
            return;
        };
        for track in tracks {
            let mut track_lock = track.lock();
            track_lock.rt.pending_session_launches.retain(|launch| {
                !(launch.scene_index == prev_scene && launch.launch_at_sample == prev_launch_at)
            });
            for clip in &mut track_lock.rt.playing_session_clips {
                if clip.stop_at_sample == Some(prev_launch_at) {
                    clip.stop_at_sample = None;
                }
            }
        }
    }

    pub(super) fn session_scene_length_samples(
        tracks: &[crate::state::TrackHandle],
        scene_index: usize,
        previous_scene: Option<usize>,
        timing: SessionSceneLengthTiming,
    ) -> usize {
        let snap_interval = TrackData::launch_quantization_interval_samples(
            timing.launch_quantization,
            timing.bpm,
            timing.tsig_num,
            timing.tsig_denom,
            timing.sample_rate,
        );
        let mut longest_scene_clip = 0usize;
        for track in tracks {
            let track = track.lock();
            let slot = track.rt.session_slots.get(&scene_index);
            let prev_scene = track
                .rt
                .playing_session_clips
                .last()
                .map(|clip| clip.scene_index)
                .or(previous_scene);
            let prev_slot = prev_scene.and_then(|scene| track.rt.session_slots.get(&scene));
            let playing_clip_id = track
                .rt
                .playing_session_clips
                .last()
                .map(|clip| clip.clip_id.as_str());

            let clip_id = match (slot, prev_slot) {
                (Some(slot), _) if slot.play_enabled => Some(slot.clip_id.as_str()),
                (Some(slot), _) if slot.stop_enabled => None,
                (_, Some(prev_slot)) if prev_slot.play_enabled => Some(prev_slot.clip_id.as_str()),
                (_, Some(prev_slot)) if prev_slot.stop_enabled => None,
                _ => playing_clip_id,
            }
            .filter(|clip_id| !clip_id.is_empty());
            let Some(clip_id) = clip_id else { continue };
            let clip_length = track
                .session_clip_length(clip_id, Kind::Audio)
                .or_else(|| track.session_clip_length(clip_id, Kind::MIDI))
                .unwrap_or(0);
            longest_scene_clip = longest_scene_clip.max(clip_length);
        }
        snap_interval.max(longest_scene_clip).max(1)
    }
}
