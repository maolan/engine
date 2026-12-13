#[cfg(feature = "audio")]
use super::*;
#[cfg(feature = "audio")]
use std::io;
#[cfg(feature = "audio")]
use std::path::Path;
#[cfg(feature = "audio")]
use std::sync::atomic::Ordering;
#[cfg(feature = "audio")]
use std::time::Duration;

#[cfg(feature = "audio")]
use audioadapter_buffers::direct::InterleavedSlice;
#[cfg(feature = "audio")]
use rtrb::Producer;
#[cfg(feature = "audio")]
use rubato::{Async, Indexing, Resampler};

#[cfg(feature = "audio")]
use crate::audio_codec::StreamingDecoder;
#[cfg(feature = "audio")]
pub(super) fn run_producer(
    path: &Path,
    engine_rate: usize,
    source_rate: usize,
    channels: usize,
    rings: &mut [Producer<f32>],
    control: &ProducerControl,
) -> io::Result<()> {
    let mut decoder = StreamingDecoder::new(path)?;
    let needs_resample = source_rate != engine_rate && source_rate > 0;
    let mut resampler = if needs_resample {
        Some(make_resampler(engine_rate, source_rate, channels)?)
    } else {
        None
    };
    let mut out_capacity = resampler
        .as_ref()
        .map(|r| r.output_frames_max())
        .unwrap_or(0);
    let mut out_buffer = vec![0.0_f32; out_capacity.saturating_mul(channels)];
    let mut resampler_input = vec![0.0_f32; DECODE_CHUNK_FRAMES.saturating_mul(channels)];
    // Interleaved chunk waiting for enough free ring space.
    let mut pending: Option<(Vec<f32>, usize)> = None;
    // Frames already discarded while satisfying the current seek request.
    let mut discard_remaining = 0usize;
    let mut at_eof = false;

    loop {
        if control.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let seek = control.seek_request.load(Ordering::Acquire);
        if seek != 0 {
            control.seek_request.store(0, Ordering::Release);
            let target_engine_frame = seek - 1;
            // Convert the engine-rate target to a source-rate frame count;
            // the resampler startup delay is accepted latency (see module docs).
            discard_remaining = if needs_resample {
                target_engine_frame.saturating_mul(source_rate) / engine_rate.max(1)
            } else {
                target_engine_frame
            };
            pending = None;
            decoder.reset()?;
            if needs_resample {
                resampler = Some(make_resampler(engine_rate, source_rate, channels)?);
                out_capacity = resampler
                    .as_ref()
                    .map(|r| r.output_frames_max())
                    .unwrap_or(0);
                out_buffer = vec![0.0_f32; out_capacity.saturating_mul(channels)];
            }
            at_eof = false;
            control.eof.store(false, Ordering::Release);
        }
        if at_eof {
            // Keep the producer alive so a loop can seek this clip again.
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }

        if pending.is_none() {
            let Some(chunk) = decoder.next_chunk(DECODE_CHUNK_FRAMES)? else {
                // Flush the resampler delay tail as a final partial chunk.
                if resampler.is_some() {
                    let silence = vec![0.0_f32; DECODE_CHUNK_FRAMES.saturating_mul(channels)];
                    push_chunk(
                        silence,
                        DECODE_CHUNK_FRAMES,
                        channels,
                        &mut resampler,
                        &mut resampler_input,
                        &mut out_buffer,
                        &mut pending,
                    );
                    if pending.is_some() {
                        continue;
                    }
                }
                at_eof = true;
                control.eof.store(true, Ordering::Release);
                continue;
            };
            let frames = chunk.len() / channels;
            if discard_remaining > 0 {
                let skip = frames.min(discard_remaining);
                discard_remaining -= skip;
                if skip == frames {
                    continue;
                }
                let kept = frames - skip;
                let mut kept_chunk = Vec::with_capacity(kept * channels);
                for frame in skip..frames {
                    kept_chunk.extend_from_slice(&chunk[frame * channels..(frame + 1) * channels]);
                }
                push_chunk(
                    kept_chunk,
                    kept,
                    channels,
                    &mut resampler,
                    &mut resampler_input,
                    &mut out_buffer,
                    &mut pending,
                );
            } else {
                push_chunk(
                    chunk,
                    frames,
                    channels,
                    &mut resampler,
                    &mut resampler_input,
                    &mut out_buffer,
                    &mut pending,
                );
            }
        }

        let Some((data, frames)) = pending.take() else {
            continue;
        };
        let min_free = rings.iter().map(Producer::slots).min().unwrap_or(0);
        let push_frames = frames.min(min_free);
        if push_frames > 0 {
            for (channel, ring) in rings.iter_mut().enumerate() {
                for frame in 0..push_frames {
                    // Lockstep: the same frame count is pushed to every ring.
                    if let Err(error) = ring.push(data[frame * channels + channel]) {
                        tracing::error!(
                            "Streaming audio ring unexpectedly filled during push: {error:?}"
                        );
                    }
                }
            }
        }
        if push_frames == frames {
            // Chunk fully pushed; decode the next one on the next iteration.
        } else {
            // Keep the unpushed tail; the consumer drains the rings while we
            // wait, so sleep briefly before retrying. Decoded data is held in
            // `pending` so it is never re-decoded or lost.
            let rest: Vec<f32> = data[push_frames * channels..].to_vec();
            pending = Some((rest, frames - push_frames));
            if control.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(feature = "audio")]
pub(super) fn process_resampler_chunk(
    chunk: &[f32],
    frames: usize,
    channels: usize,
    resampler: &mut Async<f32>,
    resampler_input: &mut [f32],
    out_buffer: &mut [f32],
) -> io::Result<usize> {
    let full_input = frames >= resampler.input_frames_next();
    resampler_input[..chunk.len()].copy_from_slice(chunk);
    let input = InterleavedSlice::new(resampler_input, channels, frames)
        .map_err(|e| io::Error::other(format!("Streaming resampler input adapter failed: {e}")))?;
    let capacity = out_buffer.len() / channels.max(1);
    let mut output = InterleavedSlice::new_mut(out_buffer, channels, capacity)
        .map_err(|e| io::Error::other(format!("Streaming resampler output adapter failed: {e}")))?;
    // A short final chunk (or the silent EOF flush) is signalled via
    // `partial_len`; the resampler treats the rest of the input as
    // silence and still produces a full output chunk.
    let indexing = if full_input {
        None
    } else {
        Some(Indexing::new().partial_len(frames))
    };
    resampler
        .process_into_buffer(&input, &mut output, indexing.as_ref())
        .map(|(_, written)| written)
        .map_err(|e| io::Error::other(format!("Streaming resample failed: {e}")))
}

#[allow(clippy::too_many_arguments)]
#[cfg(feature = "audio")]
pub(super) fn push_chunk(
    chunk: Vec<f32>,
    frames: usize,
    channels: usize,
    resampler: &mut Option<Async<f32>>,
    resampler_input: &mut [f32],
    out_buffer: &mut [f32],
    pending: &mut Option<(Vec<f32>, usize)>,
) {
    if let Some(resampler) = resampler {
        match process_resampler_chunk(
            &chunk,
            frames,
            channels,
            resampler,
            resampler_input,
            out_buffer,
        ) {
            Ok(written) => {
                *pending = Some((out_buffer[..written * channels].to_vec(), written));
            }
            Err(e) => tracing::warn!("{e}"),
        }
    } else {
        *pending = Some((chunk, frames));
    }
}
