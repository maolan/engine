use super::*;
use crate::{
    message::{Action, Message, OfflineBounceWork, ProcessTask},
    render_plan::Op,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

impl Worker {
    pub(super) async fn render_offline_bounce(&self, job: OfflineBounceWork) {
        let track_handle = job.state.tracks.get(&job.track_name).cloned();
        let Some(target_track) = track_handle else {
            crate::report_error(
                self.tx
                    .send(Message::OfflineBounceFinished {
                        result: Err(format!("Track not found: {}", job.track_name)),
                    })
                    .await,
                "Failed to report missing offline bounce track",
            );
            return;
        };
        let (channels, block_size, sample_rate) = {
            let t = target_track.lock();
            let block_size = t
                .audio
                .outs
                .first()
                .map(|io| io.buffer_size())
                .or_else(|| t.audio.ins.first().map(|io| io.buffer_size()))
                .unwrap_or(0)
                .max(1);
            (
                t.audio.outs.len().max(1),
                block_size,
                t.sample_rate.round().max(1.0) as i32,
            )
        };
        let freeze_state = if job.apply_fader {
            None
        } else {
            let mut t = target_track.lock();
            Some(Self::prepare_track_for_freeze_render(&mut t))
        };

        let plan_collector = basedrop::Collector::new();
        let render_plan = crate::render_plan::RenderPlan::compile(&job.state, &[], &[], block_size);
        let render_nodes = render_plan.nodes_for_track_output(&target_track);
        let mut seen_tracks = std::collections::HashSet::new();
        let render_tracks: Vec<_> = render_nodes
            .iter()
            .filter_map(|&node| {
                let Op::Task { task, .. } = &render_plan.nodes[node as usize] else {
                    return None;
                };
                let track = match task {
                    ProcessTask::Track(track)
                    | ProcessTask::FolderInput(track)
                    | ProcessTask::FolderOutput(track) => track,
                    #[cfg(feature = "plugins")]
                    ProcessTask::Plugin { track, .. } => track,
                };
                seen_tracks
                    .insert(Arc::as_ptr(track) as usize)
                    .then(|| track.clone())
            })
            .collect();
        tracing::debug!(
            track = %job.track_name,
            selected_nodes = render_nodes.len(),
            total_nodes = render_plan.nodes.len(),
            selected_tracks = render_tracks.len(),
            "Selected offline render dependencies"
        );
        let _clip_reads = OfflineClipReads::new(&render_tracks);
        let offline_render = crate::offline_render::OfflineRender::new(&render_plan, &render_nodes);
        let render_plan = Arc::new(basedrop::Owned::new(&plan_collector.handle(), render_plan));

        let mut output_samples =
            Vec::<f32>::with_capacity(job.length_samples.saturating_mul(channels.max(1)));

        let mut cursor = 0usize;
        let mut last_reported_progress = 0.0_f32;
        let mut total_process_time = Duration::ZERO;
        let mut total_write_time = Duration::ZERO;
        while cursor < job.length_samples {
            if job.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                crate::report_error(
                    std::fs::remove_file(&job.output_path),
                    "Failed to remove canceled offline bounce",
                );
                if let Some((original_level, original_balance)) = freeze_state {
                    let mut t = target_track.lock();
                    Self::restore_track_after_freeze_render(
                        &mut t,
                        original_level,
                        original_balance,
                    );
                }
                crate::report_error(
                    self.tx
                        .send(Message::OfflineBounceFinished {
                            result: Ok(Action::TrackOfflineBounceCanceled {
                                track_name: job.track_name.clone(),
                            }),
                        })
                        .await,
                    "Failed to report canceled offline bounce",
                );
                return;
            }

            let step = (job.length_samples - cursor).min(block_size);
            for handle in &render_tracks {
                let mut t = handle.lock();
                t.audio.set_finished(false);
                t.audio.set_processing(false);
                t.set_transport_sample(job.start_sample.saturating_add(cursor));
                t.set_loop_config(false, None);
                t.set_transport_timing(job.tempo_bpm, job.tsig_num, job.tsig_denom);
                t.set_clip_playback_enabled(true);
                t.set_record_tap_enabled(false);
            }
            {
                let mut t = target_track.lock();
                Self::apply_freeze_automation_at_sample(
                    &mut t,
                    job.start_sample.saturating_add(cursor),
                    &job.automation_lanes,
                );
            }

            let p_start = Instant::now();
            offline_render.render(self.id, &render_plan);
            total_process_time += p_start.elapsed();

            let write_start = Instant::now();
            {
                let t = target_track.lock();
                let outs = t.last_audio_outputs();
                for i in 0..step {
                    for ch in 0..channels {
                        let sample = outs
                            .get(ch)
                            .and_then(|out| out.get(i))
                            .copied()
                            .unwrap_or(0.0);
                        output_samples.push(sample);
                    }
                }
            }
            total_write_time += write_start.elapsed();

            cursor = cursor.saturating_add(step);
            let progress = (cursor as f32 / job.length_samples as f32).clamp(0.0, 1.0);

            if progress - last_reported_progress >= 0.01 || cursor >= job.length_samples {
                last_reported_progress = progress;
                crate::report_error(
                    self.tx
                        .send(Message::OfflineBounceFinished {
                            result: Ok(Action::TrackOfflineBounceProgress {
                                track_name: job.track_name.clone(),
                                progress,
                                operation: Some("Rendering freeze".to_string()),
                            }),
                        })
                        .await,
                    "Failed to report offline bounce progress",
                );
            }
        }

        if let Err(e) = write_freeze_wav(
            std::path::Path::new(&job.output_path),
            &output_samples,
            channels,
            sample_rate as u32,
        ) {
            crate::report_error(
                std::fs::remove_file(&job.output_path),
                "Failed to remove failed offline bounce",
            );
            if let Some((original_level, original_balance)) = freeze_state {
                let mut t = target_track.lock();
                Self::restore_track_after_freeze_render(&mut t, original_level, original_balance);
            }
            crate::report_error(
                self.tx
                    .send(Message::OfflineBounceFinished {
                        result: Err(format!(
                            "Failed to write offline bounce '{}': {e}",
                            job.output_path
                        )),
                    })
                    .await,
                "Failed to report offline bounce write error",
            );
            return;
        }

        if let Some((original_level, original_balance)) = freeze_state {
            let mut t = target_track.lock();
            Self::restore_track_after_freeze_render(&mut t, original_level, original_balance);
        }

        crate::report_error(
            self.tx
                .send(Message::OfflineBounceFinished {
                    result: Ok(Action::TrackOfflineBounce {
                        track_name: job.track_name,
                        output_path: job.output_path,
                        start_sample: job.start_sample,
                        length_samples: job.length_samples,
                        automation_lanes: vec![],
                        apply_fader: job.apply_fader,
                    }),
                })
                .await,
            "Failed to report completed offline bounce",
        );
    }
}
