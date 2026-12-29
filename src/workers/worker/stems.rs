use super::*;
use crate::{
    message::{Action, Message, OfflineBounceStem, OfflineStemsBounceWork, ProcessTask},
    render_plan::Op,
    state::TrackHandle,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

impl Worker {
    /// Render several tracks' outputs in a single offline pass, capturing
    /// every stem per block the way realtime playback renders all tracks at
    /// once. Each stem streams 32-bit float WAV to its own file, so memory
    /// stays bounded by one block per stem regardless of session length.
    pub(super) async fn render_offline_stems_bounce(&self, job: OfflineStemsBounceWork) {
        // Resolve every target before creating files so a bad name fails
        // the whole job without leaving partial output behind.
        let mut targets: Vec<(&OfflineBounceStem, Option<TrackHandle>, usize, u32)> =
            Vec::with_capacity(job.stems.len());
        for stem in &job.stems {
            if job.mixdown_hw_out_ports.is_some()
                && stem.track_name == crate::message::MIXDOWN_BOUNCE_TRACK_KEY
            {
                let channels = job.mixdown_hw_out_ports.as_ref().map_or(1, Vec::len);
                let engine_rate = job.state.tracks.values().next().map_or(48_000, |handle| {
                    handle.lock().sample_rate.round().max(1.0) as u32
                });
                targets.push((stem, None, channels.max(1), engine_rate));
                continue;
            }
            let Some(handle) = job.state.tracks.get(&stem.track_name).cloned() else {
                crate::report_error(
                    self.tx
                        .send(Message::OfflineBounceFinished {
                            result: Err(format!("Track not found: {}", stem.track_name)),
                        })
                        .await,
                    "Failed to report missing offline stems bounce track",
                );
                return;
            };
            let (channels, engine_rate) = {
                let t = handle.lock();
                (
                    t.audio.outs.len().max(1),
                    t.sample_rate.round().max(1.0) as u32,
                )
            };
            targets.push((stem, Some(handle), channels, engine_rate));
        }
        if targets.is_empty() {
            crate::report_error(
                self.tx
                    .send(Message::OfflineBounceFinished {
                        result: Ok(Action::StemsOfflineBounced { stems: vec![] }),
                    })
                    .await,
                "Failed to report empty offline stems bounce",
            );
            return;
        }
        let block_size = targets
            .iter()
            .map(|(_, handle, _, _)| {
                handle
                    .as_ref()
                    .and_then(|handle| handle.lock().audio.outs.first().map(|io| io.buffer_size()))
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0)
            .max(1);
        // Neutralize the fader of pre-fader stems for the whole pass, like
        // the single-track freeze bounce does. Note a nested pre-fader
        // folder therefore renders without its fader in every stem captured
        // this pass, including ancestor folders; post-fader stems are exact.
        let mut restore_faders: Vec<(TrackHandle, f32, f32)> = Vec::new();
        for (stem, handle, _, _) in &targets {
            if !stem.apply_fader
                && let Some(handle) = handle
            {
                let mut t = handle.lock();
                let originals = Self::prepare_track_for_freeze_render(&mut t);
                restore_faders.push((handle.clone(), originals.0, originals.1));
            }
        }
        let restore = |restore_faders: &[(TrackHandle, f32, f32)]| {
            for (handle, original_level, original_balance) in restore_faders {
                let mut t = handle.lock();
                Self::restore_track_after_freeze_render(&mut t, *original_level, *original_balance);
            }
        };
        let cleanup_files = |stems: &[&OfflineBounceStem]| {
            for stem in stems {
                for output in &stem.outputs {
                    if let Err(e) = std::fs::remove_file(&output.path)
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        crate::report_error(
                            Err::<(), _>(e),
                            "Failed to remove offline stems bounce output",
                        );
                    }
                }
            }
        };

        // One encoder per (stem, output). FLAC/Ogg/MP3 only materialize their
        // file at `finish`, so cancel cleanup must tolerate missing paths.
        let mut encoders: Vec<(usize, StemEncoder)> = Vec::new();
        for (stem_idx, (stem, _, channels, _)) in targets.iter().enumerate() {
            for output in &stem.outputs {
                match StemEncoder::create(
                    std::path::Path::new(&output.path),
                    output.format,
                    *channels,
                    stem.sample_rate,
                    output.dither,
                ) {
                    Ok(encoder) => encoders.push((stem_idx, encoder)),
                    Err(e) => {
                        restore(&restore_faders);
                        cleanup_files(&job.stems.iter().collect::<Vec<_>>());
                        crate::report_error(
                            self.tx
                                .send(Message::OfflineBounceFinished {
                                    result: Err(format!(
                                        "Failed to create offline stems bounce '{}': {e}",
                                        output.path
                                    )),
                                })
                                .await,
                            "Failed to report offline stems bounce create error",
                        );
                        return;
                    }
                }
            }
        }

        let plan_collector = basedrop::Collector::new();
        let render_plan = if job.mixdown_hw_out_ports.is_some() {
            crate::render_plan::RenderPlan::compile(&job.state, &[], &job.hw_outputs, block_size)
        } else {
            crate::render_plan::RenderPlan::compile(&job.state, &[], &[], block_size)
        };
        // Union of every target's dependency nodes, in plan order, so one
        // pass renders exactly the graph the stems need.
        let mut required = vec![job.mixdown_hw_out_ports.is_some(); render_plan.nodes.len()];
        for (_, handle, _, _) in &targets {
            let Some(handle) = handle else {
                continue;
            };
            for node in render_plan.nodes_for_track_output(handle) {
                required[node as usize] = true;
            }
        }
        let render_nodes: Vec<u32> = required
            .iter()
            .enumerate()
            .filter_map(|(id, &needed)| needed.then_some(id as u32))
            .collect();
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
            stems = targets.len(),
            selected_nodes = render_nodes.len(),
            total_nodes = render_plan.nodes.len(),
            selected_tracks = render_tracks.len(),
            "Selected offline stems render dependencies"
        );
        let _clip_reads = OfflineClipReads::new(&render_tracks);
        let offline_render = crate::offline_render::OfflineRender::new(&render_plan, &render_nodes);
        let render_plan = Arc::new(basedrop::Owned::new(&plan_collector.handle(), render_plan));

        let pass_length = job
            .stems
            .iter()
            .map(|stem| stem.length_samples)
            .max()
            .unwrap_or(0)
            .max(1);
        let mut frames_written = vec![0_usize; targets.len()];
        let mut scratch: Vec<Vec<f32>> = vec![Vec::new(); targets.len()];
        // Sample-rate conversion state and exact output bookkeeping per stem.
        let mut resamplers: Vec<Option<StemResampler>> = targets
            .iter()
            .map(|(stem, _, channels, engine_rate)| {
                StemResampler::new(*engine_rate, stem.sample_rate, *channels, block_size)
            })
            .collect();
        let expected_frames: Vec<usize> = targets
            .iter()
            .map(|(stem, _, _, engine_rate)| {
                if *engine_rate == 0 || *engine_rate == stem.sample_rate {
                    stem.length_samples
                } else {
                    (stem.length_samples as f64 * stem.sample_rate as f64 / *engine_rate as f64)
                        .round() as usize
                }
            })
            .collect();
        let mut emitted_frames = vec![0_usize; targets.len()];
        // Feed `piece` to every encoder of `stem_idx`, trimming to the exact
        // expected export-rate length.
        let feed_encoders = |encoders: &mut Vec<(usize, StemEncoder)>,
                             stem_idx: usize,
                             piece: &[f32],
                             channels: usize,
                             expected: &[usize],
                             emitted: &mut [usize]| {
            let take = piece
                .len()
                .saturating_div(channels)
                .min(expected[stem_idx].saturating_sub(emitted[stem_idx]));
            if take == 0 {
                return Ok(());
            }
            let slice = &piece[..take.saturating_mul(channels)];
            for (idx, encoder) in encoders.iter_mut() {
                if *idx == stem_idx {
                    encoder.encode_block(slice)?;
                }
            }
            emitted[stem_idx] += take;
            Ok::<(), std::io::Error>(())
        };

        let mut cursor = 0_usize;
        let mut last_progress_report = Instant::now();
        let mut write_error: Option<(String, String)> = None;
        while cursor < pass_length {
            if job.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                drop(encoders);
                cleanup_files(&job.stems.iter().collect::<Vec<_>>());
                restore(&restore_faders);
                crate::report_error(
                    self.tx
                        .send(Message::OfflineBounceFinished {
                            result: Ok(Action::StemsOfflineBounceCanceled),
                        })
                        .await,
                    "Failed to report canceled offline stems bounce",
                );
                return;
            }

            let step = (pass_length - cursor).min(block_size);
            let transport_sample = job
                .stems
                .first()
                .map(|stem| stem.start_sample.saturating_add(cursor))
                .unwrap_or(cursor);
            for handle in &render_tracks {
                let mut t = handle.lock();
                t.audio.set_finished(false);
                t.audio.set_processing(false);
                t.set_transport_sample(transport_sample);
                t.set_loop_config(false, None);
                t.set_transport_timing(job.tempo_bpm, job.tsig_num, job.tsig_denom);
                t.set_clip_playback_enabled(true);
                t.set_record_tap_enabled(false);
            }
            for (stem, handle, _, _) in &targets {
                if stem.automation_lanes.is_empty() {
                    continue;
                }
                let Some(handle) = handle else {
                    continue;
                };
                let mut t = handle.lock();
                Self::apply_freeze_automation_at_sample(
                    &mut t,
                    transport_sample,
                    &stem.automation_lanes,
                );
            }

            offline_render.render(self.id, &render_plan);

            for (idx, (stem, handle, channels, _)) in targets.iter().enumerate() {
                let remaining = stem.length_samples.saturating_sub(frames_written[idx]);
                if remaining == 0 {
                    continue;
                }
                let frames = step.min(remaining);
                let block = &mut scratch[idx];
                block.clear();
                block.reserve(frames * channels);
                if let Some(handle) = handle {
                    let t = handle.lock();
                    let outs = t.last_audio_outputs();
                    for i in 0..frames {
                        for ch in 0..*channels {
                            block.push(
                                outs.get(ch)
                                    .and_then(|out| out.get(i))
                                    .copied()
                                    .unwrap_or(0.0),
                            );
                        }
                    }
                } else if let Some(selected_ports) = &job.mixdown_hw_out_ports {
                    for i in 0..frames {
                        for port in selected_ports {
                            let sample = render_plan
                                .hw_out_map
                                .get(*port)
                                .map(|(buffer, _)| {
                                    // Safety: the parallel offline render has
                                    // joined every writer for this block.
                                    let arena = unsafe { render_plan.buffer(*buffer) };
                                    arena.get(i).copied().unwrap_or(0.0)
                                })
                                .unwrap_or(0.0);
                            block.push(sample);
                        }
                    }
                }
                // Master limiter (stateless clamp) before any conversion.
                if let Some(ceiling_dbtp) = stem.limiter_ceiling {
                    let amp = 10.0_f32.powf(ceiling_dbtp / 20.0).clamp(0.0, 1.0);
                    for sample in block.iter_mut() {
                        *sample = sample.clamp(-amp, amp);
                    }
                }
                let result = if let Some(resampler) = resamplers[idx].as_mut() {
                    resampler.process(block, frames).and_then(|piece| {
                        feed_encoders(
                            &mut encoders,
                            idx,
                            piece,
                            *channels,
                            &expected_frames,
                            &mut emitted_frames,
                        )
                    })
                } else {
                    feed_encoders(
                        &mut encoders,
                        idx,
                        block,
                        *channels,
                        &expected_frames,
                        &mut emitted_frames,
                    )
                };
                if let Err(e) = result {
                    write_error = Some((stem.track_name.clone(), e.to_string()));
                    break;
                }
                frames_written[idx] += frames;
            }
            if let Some((track_name, error)) = write_error.take() {
                drop(encoders);
                cleanup_files(&job.stems.iter().collect::<Vec<_>>());
                restore(&restore_faders);
                crate::report_error(
                    self.tx
                        .send(Message::OfflineBounceFinished {
                            result: Err(format!(
                                "Failed to write offline stems bounce '{track_name}': {error}"
                            )),
                        })
                        .await,
                    "Failed to report offline stems bounce write error",
                );
                return;
            }

            cursor = cursor.saturating_add(step);
            let progress = (cursor as f32 / pass_length as f32).clamp(0.0, 1.0);
            if last_progress_report.elapsed() >= Duration::from_millis(50) || cursor >= pass_length
            {
                last_progress_report = Instant::now();
                crate::report_error(
                    self.tx
                        .send(Message::OfflineBounceFinished {
                            result: Ok(Action::StemsOfflineBounceProgress {
                                progress,
                                operation: Some("Rendering stems".to_string()),
                            }),
                        })
                        .await,
                    "Failed to report offline stems bounce progress",
                );
                // Sending to a channel with spare capacity does not suspend
                // this CPU-bound task. Let the dispatcher and GUI subscription
                // run now instead of leaving progress queued until rendering ends.
                tokio::task::yield_now().await;
            }
        }

        // Flush resampler delay tails with silence so every stem reaches its
        // exact export-rate length, then finalize all encoder files.
        for (idx, (stem, _, channels, _)) in targets.iter().enumerate() {
            if resamplers[idx].is_some() {
                let silence = vec![0.0_f32; block_size.saturating_mul(*channels)];
                while emitted_frames[idx] < expected_frames[idx] {
                    let before = emitted_frames[idx];
                    let result = resamplers[idx]
                        .as_mut()
                        .expect("resampler")
                        .process(&silence, block_size);
                    let result = result.and_then(|piece| {
                        feed_encoders(
                            &mut encoders,
                            idx,
                            piece,
                            *channels,
                            &expected_frames,
                            &mut emitted_frames,
                        )
                    });
                    if let Err(e) = result {
                        write_error = Some((stem.track_name.clone(), e.to_string()));
                        break;
                    }
                    if emitted_frames[idx] == before {
                        break;
                    }
                }
            }
            // Guard: pad with silence if the resampler still came up short.
            while emitted_frames[idx] < expected_frames[idx] {
                let take = (expected_frames[idx] - emitted_frames[idx]).min(block_size);
                let silence = vec![0.0_f32; take.saturating_mul(*channels)];
                if let Err(e) = feed_encoders(
                    &mut encoders,
                    idx,
                    &silence,
                    *channels,
                    &expected_frames,
                    &mut emitted_frames,
                ) {
                    write_error = Some((stem.track_name.clone(), e.to_string()));
                    break;
                }
            }
            if write_error.is_some() {
                break;
            }
        }
        let mut finalize_error: Option<(String, String)> = None;
        for (stem_idx, encoder) in encoders {
            if let Err(e) = encoder.finish() {
                finalize_error = Some((job.stems[stem_idx].track_name.clone(), e.to_string()));
                break;
            }
        }
        if let Some((output_path, error)) = write_error.take().or(finalize_error) {
            cleanup_files(&job.stems.iter().collect::<Vec<_>>());
            restore(&restore_faders);
            crate::report_error(
                self.tx
                    .send(Message::OfflineBounceFinished {
                        result: Err(format!(
                            "Failed to finalize offline stems bounce '{output_path}': {error}"
                        )),
                    })
                    .await,
                "Failed to report offline stems bounce finalize error",
            );
            return;
        }
        restore(&restore_faders);

        crate::report_error(
            self.tx
                .send(Message::OfflineBounceFinished {
                    result: Ok(Action::StemsOfflineBounced { stems: job.stems }),
                })
                .await,
            "Failed to report completed offline stems bounce",
        );
    }
}
