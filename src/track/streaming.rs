//! Streaming audio clip playback.
//!
//! A [`StreamingClipBuffer`] decodes an audio file incrementally on a
//! producer thread, resamples to the engine sample rate when needed, and
//! pushes per-channel planes into one SPSC `rtrb` ring per channel. The
//! audio-thread consumer ([`StreamingClipBuffer::read_frames`]) reads frames
//! sequentially out of the rings and silence-fills on underrun.
//!
//! Seek semantics (v1): the rings act as a pure delay line. The consumer
//! tracks the next expected source frame; when a read arrives whose start
//! frame is not the sequential continuation (a transport seek, loop wrap, or
//! clip re-launch), it posts the requested absolute source frame to the
//! producer. The producer restarts its incremental decoder from the
//! beginning of the file and decodes-and-discards until the requested frame
//! (container seeking is not used), then resumes pushing at the next free
//! slot in the rings without clearing them. The audio already buffered in
//! the rings is therefore played once more before the new position lands —
//! that latency is accepted for v1. Sequential playback (the common player
//! case) never posts a seek and pays no seek cost.
//!
//! Lockstep invariant: the producer always writes the exact same frame count
//! to every channel ring, so `min(slots)` across rings is the readable frame
//! count for all channels at once.

#[cfg(feature = "audio")]
use std::io;
#[cfg(feature = "audio")]
use std::path::Path;
#[cfg(feature = "audio")]
use std::path::PathBuf;
#[cfg(feature = "audio")]
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(feature = "audio")]
use std::sync::{Arc, Mutex};
#[cfg(feature = "audio")]
use std::thread::JoinHandle;
#[cfg(feature = "audio")]
use std::time::Duration;

#[cfg(feature = "audio")]
use audioadapter_buffers::direct::InterleavedSlice;
#[cfg(feature = "audio")]
use rtrb::Consumer;
#[cfg(feature = "audio")]
use rtrb::{Producer, RingBuffer};
#[cfg(feature = "audio")]
use rubato::{Async, FixedAsync, Indexing, PolynomialDegree, Resampler};

#[cfg(feature = "audio")]
use crate::audio_codec::{StreamingDecoder, probe_audio_file};

/// Default ring capacity multiplier (× period frames per channel ring).
pub const DEFAULT_RING_BUFFER_MULTIPLIER: usize = 8;
/// Minimum/maximum accepted ring capacity multiplier.
const MIN_RING_BUFFER_MULTIPLIER: usize = 2;
const MAX_RING_BUFFER_MULTIPLIER: usize = 32;

/// Engine-wide ring capacity multiplier, set from
/// `Action::OpenAudioDevice::ring_buffer_multiplier` when the audio device
/// is opened. The streaming clip loader reads it when sizing new rings.
static RING_BUFFER_MULTIPLIER: AtomicUsize = AtomicUsize::new(DEFAULT_RING_BUFFER_MULTIPLIER);

/// Clamp a user-provided multiplier: 0 means "use the default" (8),
/// otherwise clamp into 2..=32.
pub fn clamp_ring_buffer_multiplier(multiplier: usize) -> usize {
    match multiplier {
        0 => DEFAULT_RING_BUFFER_MULTIPLIER,
        m => m.clamp(MIN_RING_BUFFER_MULTIPLIER, MAX_RING_BUFFER_MULTIPLIER),
    }
}

/// Store the engine-wide ring capacity multiplier (already clamped).
pub fn set_ring_buffer_multiplier(multiplier: usize) {
    RING_BUFFER_MULTIPLIER.store(clamp_ring_buffer_multiplier(multiplier), Ordering::Relaxed);
}

/// Current engine-wide ring capacity multiplier.
pub fn ring_buffer_multiplier() -> usize {
    RING_BUFFER_MULTIPLIER.load(Ordering::Relaxed)
}

/// Frames decoded per producer iteration.
pub(crate) const DECODE_CHUNK_FRAMES: usize = 4096;

/// Hard cap on live streaming producer threads across the engine. Sessions
/// with very many clips would otherwise spawn one thread (and one set of
/// rings) per clip at preload time; beyond this cap new streaming-class
/// clips fall back to a whole-file buffered decode instead.
pub(crate) const MAX_STREAMING_PRODUCERS: usize = 128;

/// Number of currently live streaming producer threads.
static LIVE_PRODUCERS: AtomicUsize = AtomicUsize::new(0);

/// Try to reserve one streaming producer slot. Returns `false` when the cap
/// is reached; callers must then fall back to a buffered decode.
pub(crate) fn try_acquire_producer_slot() -> bool {
    let mut live = LIVE_PRODUCERS.load(Ordering::Relaxed);
    loop {
        if live >= MAX_STREAMING_PRODUCERS {
            return false;
        }
        match LIVE_PRODUCERS.compare_exchange_weak(
            live,
            live + 1,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return true,
            Err(current) => live = current,
        }
    }
}

/// Return a streaming producer slot claimed with [`try_acquire_producer_slot`].
pub(crate) fn release_producer_slot() {
    LIVE_PRODUCERS.fetch_sub(1, Ordering::Relaxed);
}

/// Shared producer control state.
#[cfg(feature = "audio")]
pub(crate) struct ProducerControl {
    pub(crate) stop: Arc<AtomicBool>,
    /// 0 = no seek pending, otherwise `requested_source_frame + 1`.
    pub(crate) seek_request: Arc<AtomicUsize>,
    pub(crate) eof: Arc<AtomicBool>,
}

#[cfg(feature = "audio")]
struct OfflineReader {
    path: PathBuf,
    engine_rate: usize,
    source_rate: usize,
    channels: usize,
    decoder: Option<StreamingDecoder>,
    resampler: Option<Async<f32>>,
    resampler_input: Vec<f32>,
    out_buffer: Vec<f32>,
    pending: Vec<f32>,
    pending_from: usize,
    position: usize,
    eof: bool,
}

#[cfg(feature = "audio")]
impl OfflineReader {
    fn new(path: &Path, engine_rate: usize, source_rate: usize, channels: usize) -> Self {
        Self {
            path: path.to_path_buf(),
            engine_rate,
            source_rate,
            channels: channels.max(1),
            decoder: None,
            resampler: None,
            resampler_input: Vec::new(),
            out_buffer: Vec::new(),
            pending: Vec::new(),
            pending_from: 0,
            position: 0,
            eof: false,
        }
    }

    fn restart(&mut self) -> io::Result<()> {
        if let Some(decoder) = &mut self.decoder {
            decoder.reset()?;
        } else {
            self.decoder = Some(StreamingDecoder::new(&self.path)?);
        }
        self.resampler = if self.source_rate != self.engine_rate && self.source_rate > 0 {
            Some(make_resampler(
                self.engine_rate,
                self.source_rate,
                self.channels,
            )?)
        } else {
            None
        };
        self.resampler_input = vec![0.0; DECODE_CHUNK_FRAMES.saturating_mul(self.channels)];
        self.out_buffer = vec![
            0.0;
            self.resampler
                .as_ref()
                .map(|resampler| resampler.output_frames_max())
                .unwrap_or(0)
                .saturating_mul(self.channels)
        ];
        self.pending.clear();
        self.pending_from = 0;
        self.position = 0;
        self.eof = false;
        Ok(())
    }

    fn pending_frames(&self) -> usize {
        self.pending.len().saturating_sub(self.pending_from) / self.channels
    }

    fn decode_pending(&mut self) -> io::Result<bool> {
        while self.pending_frames() == 0 && !self.eof {
            self.pending.clear();
            self.pending_from = 0;
            let decoder = self
                .decoder
                .as_mut()
                .expect("offline reader decoder initialized");
            if let Some(chunk) = decoder.next_chunk(DECODE_CHUNK_FRAMES)? {
                let frames = chunk.len() / self.channels;
                if let Some(resampler) = &mut self.resampler {
                    let written = process_resampler_chunk(
                        &chunk,
                        frames,
                        self.channels,
                        resampler,
                        &mut self.resampler_input,
                        &mut self.out_buffer,
                    )?;
                    self.pending.extend_from_slice(
                        &self.out_buffer[..written.saturating_mul(self.channels)],
                    );
                } else {
                    self.pending = chunk;
                }
            } else {
                self.eof = true;
                if let Some(resampler) = &mut self.resampler {
                    let silence = vec![0.0; DECODE_CHUNK_FRAMES.saturating_mul(self.channels)];
                    let written = process_resampler_chunk(
                        &silence,
                        DECODE_CHUNK_FRAMES,
                        self.channels,
                        resampler,
                        &mut self.resampler_input,
                        &mut self.out_buffer,
                    )?;
                    self.pending.extend_from_slice(
                        &self.out_buffer[..written.saturating_mul(self.channels)],
                    );
                }
            }
        }
        Ok(self.pending_frames() > 0)
    }

    fn read_into(&mut self, start: usize, len: usize, window: &mut [Vec<f32>]) -> io::Result<()> {
        if self.decoder.is_none() || start != self.position {
            self.restart()?;
        }
        while self.position < start && self.decode_pending()? {
            let skip = (start - self.position).min(self.pending_frames());
            self.pending_from = self
                .pending_from
                .saturating_add(skip.saturating_mul(self.channels));
            self.position = self.position.saturating_add(skip);
        }

        let mut filled = 0usize;
        while filled < len && self.decode_pending()? {
            let take = (len - filled).min(self.pending_frames());
            for (channel, plane) in window.iter_mut().enumerate() {
                for (i, sample) in plane.iter_mut().skip(filled).take(take).enumerate() {
                    *sample = self.pending[self.pending_from + i * self.channels + channel];
                }
            }
            self.pending_from = self
                .pending_from
                .saturating_add(take.saturating_mul(self.channels));
            self.position = self.position.saturating_add(take);
            filled = filled.saturating_add(take);
        }
        self.position = start.saturating_add(len);
        Ok(())
    }
}

#[cfg(feature = "audio")]
pub struct StreamingClipBuffer {
    pub channels: usize,
    pub engine_sample_rate: usize,
    /// Container-reported duration converted to engine-rate frames, if known.
    total_frames: Option<u64>,
    #[cfg(feature = "audio")]
    offline_reader: Mutex<OfflineReader>,
    rings: Vec<Mutex<Consumer<f32>>>,
    underruns: AtomicUsize,
    control: ProducerControl,
    /// Next source frame the consumer expects to read; `u64::MAX` until the
    /// first read. Used to detect non-sequential (seek) reads.
    expected_next: AtomicU64,
    producer: Mutex<Option<ProducerThread>>,
}

#[cfg(feature = "audio")]
impl std::fmt::Debug for StreamingClipBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamingClipBuffer")
            .field("channels", &self.channels)
            .field("engine_sample_rate", &self.engine_sample_rate)
            .field("eof", &self.is_eof())
            .field("underruns", &self.underruns())
            .finish()
    }
}

#[cfg(feature = "audio")]
struct ProducerThread {
    handle: JoinHandle<()>,
    done: std::sync::mpsc::Receiver<()>,
}

#[cfg(feature = "audio")]
impl StreamingClipBuffer {
    /// Start a streaming producer for `path`, resampled to `engine_rate`.
    /// Each channel ring holds `multiplier * period_frames` floats.
    #[cfg(feature = "audio")]
    pub fn start(
        path: &Path,
        engine_rate: usize,
        period_frames: usize,
        multiplier: usize,
    ) -> io::Result<Self> {
        #[cfg(not(feature = "audio"))]
        {
            let _ = (path, engine_rate, period_frames, multiplier);
            return Err(io::Error::other(
                "audio codec support is disabled (enable the `audio` cargo feature)",
            ));
        }
        #[cfg(feature = "audio")]
        {
            let info = probe_audio_file(path)?;
            let channels = info.channels.max(1);
            // Guard against unbounded producer threads in sessions with very
            // many clips (see `preload_audio_clip_cache`); beyond the cap the
            // caller falls back to a whole-file buffered decode.
            if !try_acquire_producer_slot() {
                return Err(io::Error::other(format!(
                    "Streaming producer cap reached; not starting stream for '{}'",
                    path.display()
                )));
            }
            let capacity = multiplier.max(1).saturating_mul(period_frames.max(1));
            let mut rings = Vec::with_capacity(channels);
            let mut producers = Vec::with_capacity(channels);
            for _ in 0..channels {
                let (producer, consumer) = RingBuffer::new(capacity.max(1));
                producers.push(producer);
                rings.push(Mutex::new(consumer));
            }
            let control = ProducerControl {
                stop: Arc::new(AtomicBool::new(false)),
                seek_request: Arc::new(AtomicUsize::new(0)),
                eof: Arc::new(AtomicBool::new(false)),
            };
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let thread_control = ProducerControl {
                stop: control.stop.clone(),
                seek_request: control.seek_request.clone(),
                eof: control.eof.clone(),
            };
            let path_buf = path.to_path_buf();
            let source_rate = info.sample_rate as usize;
            let handle = std::thread::Builder::new()
                .name(format!("maolan-stream-{}", path.display()))
                .spawn(move || {
                    producer_main(
                        path_buf,
                        engine_rate,
                        source_rate,
                        channels,
                        producers,
                        thread_control,
                        done_tx,
                    );
                })
                .map_err(|e| {
                    release_producer_slot();
                    io::Error::other(format!("Failed to spawn streaming producer: {e}"))
                })?;
            let total_frames = info.frames.map(|frames| {
                (frames as f64 * engine_rate as f64 / source_rate.max(1) as f64).round() as u64
            });
            Ok(Self {
                channels,
                engine_sample_rate: engine_rate,
                total_frames,
                offline_reader: Mutex::new(OfflineReader::new(
                    path,
                    engine_rate,
                    source_rate,
                    channels,
                )),
                rings,
                underruns: AtomicUsize::new(0),
                control,
                expected_next: AtomicU64::new(u64::MAX),
                producer: Mutex::new(Some(ProducerThread {
                    handle,
                    done: done_rx,
                })),
            })
        }
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn is_eof(&self) -> bool {
        self.control.eof.load(Ordering::Acquire)
    }

    pub fn underruns(&self) -> usize {
        self.underruns.load(Ordering::Relaxed)
    }

    /// Total decoded frames at the engine sample rate, if the container probe
    /// reported a duration.
    pub fn total_frames(&self) -> Option<u64> {
        self.total_frames
    }

    /// Random access read for offline features (pitch correction, reversed
    /// playback): returns exactly `len` engine-rate frames per channel starting
    /// at engine frame `start`, silence-padded past EOF.
    ///
    /// This runs on the calling thread with an independent persistent decoder
    /// and resampler, and never touches the SPSC rings. Sequential reads resume
    /// at the last decoded position; only a position jump resets the decoder.
    #[cfg(all(test, feature = "audio"))]
    pub fn read_window(&self, start: usize, len: usize) -> io::Result<Vec<Vec<f32>>> {
        let mut window = Vec::new();
        self.read_window_into(start, len, &mut window)?;
        Ok(window)
    }

    pub fn read_window_into(
        &self,
        start: usize,
        len: usize,
        window: &mut Vec<Vec<f32>>,
    ) -> io::Result<()> {
        #[cfg(not(feature = "audio"))]
        {
            let _ = (start, len, window);
            return Err(io::Error::other(
                "audio codec support is disabled (enable the `audio` cargo feature)",
            ));
        }
        #[cfg(feature = "audio")]
        {
            let channels = self.channels.max(1);
            window.resize_with(channels, Vec::new);
            for plane in &mut *window {
                plane.clear();
                plane.resize(len, 0.0);
            }
            if len == 0 {
                return Ok(());
            }
            let mut reader = self
                .offline_reader
                .lock()
                .map_err(|_| io::Error::other("Offline audio reader lock poisoned"))?;
            reader.read_into(start, len, window)
        }
    }

    /// Read up to `len` frames starting at source frame `from_frame` into
    /// `out` (one `Vec<f32>` per channel, each at least `len` long).
    ///
    /// The range is compared against the sequential continuation; a mismatch
    /// posts a seek request to the producer (see module docs). Frames that
    /// are not available (producer behind, or end of file) are silence-filled
    /// and counted as underruns.
    ///
    /// Returns the number of frames actually read from the rings (the rest
    /// of `out[..len]` is silence).
    pub fn read_frames(&self, from_frame: usize, len: usize, out: &mut [Vec<f32>]) -> usize {
        let expected = self.expected_next.load(Ordering::Relaxed);
        if expected != u64::MAX && expected != from_frame as u64 {
            self.control
                .seek_request
                .store(from_frame.saturating_add(1), Ordering::Release);
        }
        self.expected_next
            .store(from_frame as u64 + len as u64, Ordering::Relaxed);

        if len == 0 {
            return 0;
        }
        let avail = self
            .rings
            .iter()
            .filter_map(|ring| ring.lock().ok().map(|consumer| consumer.slots()))
            .min()
            .unwrap_or(0);
        let frames = avail.min(len);
        for (channel, ring) in self.rings.iter().enumerate() {
            let Some(dst) = out.get_mut(channel) else {
                break;
            };
            let Ok(mut consumer) = ring.lock() else { break };
            let mut read = 0;
            while read < frames {
                match consumer.pop() {
                    Ok(sample) => {
                        dst[read] = sample;
                        read += 1;
                    }
                    Err(_) => break,
                }
            }
            for sample in dst.iter_mut().take(len).skip(read) {
                *sample = 0.0;
            }
        }
        if frames < len {
            let underruns = self.underruns.fetch_add(1, Ordering::Relaxed) + 1;
            if underruns % 100 == 1 {
                tracing::warn!(
                    "Streaming clip underrun #{underruns} (read {frames}/{len} frames, eof={})",
                    self.is_eof()
                );
            }
        }
        frames
    }
}

#[cfg(feature = "audio")]
impl Drop for StreamingClipBuffer {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Release);
        // Wait briefly for the producer to observe the stop flag and exit,
        // but never hang shutdown if it is blocked inside a decode call.
        if let Ok(mut guard) = self.producer.lock()
            && let Some(producer) = guard.take()
            && !producer.handle.is_finished()
            && let Err(e) = producer.done.recv_timeout(Duration::from_millis(200))
            && e != std::sync::mpsc::RecvTimeoutError::Timeout
        {
            tracing::debug!("Streaming producer completion channel closed: {e}");
        }
        // If the producer is still alive here, `handle` is dropped and
        // the thread is detached; it observes the stop flag as soon as
        // the current decode call returns and exits on its own.
    }
}

#[cfg(feature = "audio")]
fn make_resampler(
    engine_rate: usize,
    source_rate: usize,
    channels: usize,
) -> io::Result<Async<f32>> {
    let ratio = engine_rate as f64 / source_rate.max(1) as f64;
    Async::<f32>::new_poly(
        ratio,
        1.5,
        PolynomialDegree::Cubic,
        DECODE_CHUNK_FRAMES,
        channels,
        FixedAsync::Input,
    )
    .map_err(|e| io::Error::other(format!("Failed to create resampler: {e}")))
}

#[cfg(feature = "audio")]
fn producer_main(
    path: PathBuf,
    engine_rate: usize,
    source_rate: usize,
    channels: usize,
    mut rings: Vec<Producer<f32>>,
    control: ProducerControl,
    done: std::sync::mpsc::Sender<()>,
) {
    let result = run_producer(
        &path,
        engine_rate,
        source_rate,
        channels,
        &mut rings,
        &control,
    );
    if let Err(e) = result {
        tracing::warn!(
            "Streaming producer for '{}' stopped with error: {e}",
            path.display()
        );
    }
    control.eof.store(true, Ordering::Release);
    release_producer_slot();
    if done.send(()).is_err() {
        tracing::debug!("Streaming producer completion receiver was dropped");
    }
}

#[cfg(feature = "audio")]
fn run_producer(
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
fn process_resampler_chunk(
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
fn push_chunk(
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

#[cfg(all(test, feature = "audio"))]
mod tests {
    use super::*;
    use crate::audio_codec::{AudioDither, AudioEncodeFormat, encode_audio_to_file, write_wav_f32};

    fn tone_flac(name: &str, sample_rate: u32, seconds: f64, freq: f32) -> PathBuf {
        let frames = (sample_rate as f64 * seconds) as usize;
        let mono: Vec<f32> = (0..frames)
            .map(|i| {
                0.5 * (2.0 * std::f32::consts::PI * freq * i as f32 / sample_rate as f32).sin()
            })
            .collect();
        let wav_path = std::env::temp_dir().join(format!("{name}_{}.wav", std::process::id()));
        write_wav_f32(&wav_path, &mono, 1, sample_rate).expect("write tone wav");
        let (decoded, channels, _) =
            crate::audio_codec::decode_audio_to_f32_interleaved_sync(&wav_path)
                .expect("decode tone wav");
        assert_eq!(channels, 1);
        std::fs::remove_file(&wav_path).expect("remove temporary test file");
        let flac_path = std::env::temp_dir().join(format!("{name}_{}.flac", std::process::id()));
        encode_audio_to_file(
            &flac_path,
            &decoded,
            1,
            sample_rate,
            AudioEncodeFormat::Flac(16),
            AudioDither::None,
        )
        .expect("encode tone flac");
        flac_path
    }

    fn wait_for_frames(buffer: &StreamingClipBuffer, frames: usize, timeout: Duration) -> usize {
        let started = std::time::Instant::now();
        loop {
            let avail = buffer
                .rings
                .iter()
                .filter_map(|ring| ring.lock().ok().map(|consumer| consumer.slots()))
                .min()
                .unwrap_or(0);
            if avail >= frames || started.elapsed() > timeout {
                return avail;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Render a streaming clip through a real `Track` (the same code path
    /// the engine runtime uses) and return the peak of the track outputs
    /// over the first `cycles` render blocks, paced so the producer thread
    /// can keep the rings fed.
    fn render_track_peak(path: &Path, cycles: usize) -> f32 {
        use crate::audio::clip::AudioClip;
        use crate::track::Track;

        let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 256, 48_000.0);
        track.set_input_monitor(vec![false; 2]);
        track.set_disk_monitor(vec![true; 2]);
        let mut clip = AudioClip::new(path.to_string_lossy().into_owned(), 0, 48_000 * 240);
        clip.id = "clip-1".to_string();
        clip.fade_enabled = false;
        track.audio.push_clip(clip);
        let mut peak = 0.0f32;
        for cycle in 0..cycles {
            track.rt.transport_sample = cycle * 256;
            track.process();
            for out in track.last_audio_outputs() {
                for &s in out {
                    peak = peak.max(s.abs());
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        peak
    }

    fn stereo_tone_flac(name: &str, sample_rate: u32, seconds: f64, freq: f32) -> PathBuf {
        let frames = (sample_rate as f64 * seconds) as usize;
        let stereo: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let s =
                    0.5 * (2.0 * std::f32::consts::PI * freq * i as f32 / sample_rate as f32).sin();
                [s, s]
            })
            .collect();
        let flac_path = std::env::temp_dir().join(format!("{name}_{}.flac", std::process::id()));
        encode_audio_to_file(
            &flac_path,
            &stereo,
            2,
            sample_rate,
            AudioEncodeFormat::Flac(16),
            AudioDither::None,
        )
        .expect("encode stereo tone flac");
        flac_path
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri execution exceeds one minute")]
    fn streaming_clip_audible_through_track_render() {
        // Regression test: a 44.1 kHz stereo FLAC (foreign rate → Streaming
        // strategy) must produce audible-level track output. The original bug
        // report was complete silence for exactly this class of file.
        let path = stereo_tone_flac("maolan_stream_track_render", 44_100, 1.0, 440.0);
        let peak = render_track_peak(&path, 188); // ~1s of engine-rate frames
        std::fs::remove_file(&path).expect("remove temporary test file");
        assert!(
            peak > 0.01,
            "streaming clip rendered through Track must be audible (peak {peak})"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem access")]
    fn streaming_real_flac_file_audible() {
        let path = PathBuf::from(
            "/home/meka/Files/Music/Guitar/Audioslave - Discography (2002-2006) [FLAC]/[2002] Audioslave/01. Cochise.flac",
        );
        if !path.exists() {
            eprintln!("SKIP: real flac not present");
            return;
        }
        let peak = render_track_peak(&path, 188);
        assert!(
            peak > 0.01,
            "real-world streaming flac must be audible (peak {peak})"
        );
    }

    #[test]
    fn ring_buffer_multiplier_clamps() {
        assert_eq!(clamp_ring_buffer_multiplier(0), 8);
        assert_eq!(clamp_ring_buffer_multiplier(1), 2);
        assert_eq!(clamp_ring_buffer_multiplier(2), 2);
        assert_eq!(clamp_ring_buffer_multiplier(8), 8);
        assert_eq!(clamp_ring_buffer_multiplier(32), 32);
        assert_eq!(clamp_ring_buffer_multiplier(64), 32);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn streaming_flac_resamples_and_preserves_tone() {
        if let Err(error) = tracing_subscriber::fmt().with_test_writer().try_init() {
            tracing::debug!("Test tracing subscriber was already initialized: {error}");
        }
        let source_rate = 44_100u32;
        let engine_rate = 48_000usize;
        let path = tone_flac("maolan_stream_tone", source_rate, 1.0, 440.0);
        let buffer =
            StreamingClipBuffer::start(&path, engine_rate, 128, 4).expect("start streaming buffer");
        assert_eq!(buffer.channels(), 1);

        let mut collected = Vec::new();
        let mut out = vec![vec![0.0_f32; 1024]; 1];
        let mut from = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while collected.len() < engine_rate && std::time::Instant::now() < deadline {
            let avail = wait_for_frames(&buffer, 1, Duration::from_millis(200));
            if avail == 0 {
                if buffer.is_eof() {
                    break;
                }
                continue;
            }
            let n = avail.min(out[0].len());
            buffer.read_frames(from, n, &mut out);
            collected.extend_from_slice(&out[0][..n]);
            from += n;
        }
        std::fs::remove_file(&path).expect("remove temporary test file");

        let expected = engine_rate;
        assert!(
            collected.len() >= expected - 50,
            "collected {} frames, expected ~{expected}",
            collected.len()
        );
        assert!(
            collected.iter().all(|s| s.is_finite()),
            "non-finite samples in stream"
        );
        let peak = collected.iter().fold(0.0_f32, |a, &b| a.max(b.abs()));
        assert!(peak > 0.2, "sine peak did not survive (peak {peak})");

        // Compare against a buffered + resampled reference: windowed RMS of
        // the collected stream must track the reference envelope (the tone is
        // constant-amplitude, so every window should carry similar energy).
        let window = 4_800usize;
        let rms: Vec<f32> = collected
            .chunks(window)
            .map(|chunk| (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32).sqrt())
            .collect();
        let mean_rms = rms.iter().sum::<f32>() / rms.len() as f32;
        assert!(mean_rms > 0.2, "mean window RMS too low: {mean_rms}");
        let min_rms = rms.iter().fold(f32::INFINITY, |a, &b| a.min(b));
        // Allow fade-in/out edges and resampler tails to dip, but the body of
        // the clip must stay close to the constant reference envelope.
        let body = &rms[rms.len().min(2)..rms.len().saturating_sub(2)];
        let body_min = body.iter().fold(f32::INFINITY, |a, &b| a.min(b));
        assert!(
            body_min > 0.6 * mean_rms,
            "window RMS envelope diverged: body_min={body_min} mean={mean_rms} min={min_rms}"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn streaming_underrun_silence_fills_and_counts() {
        let path = tone_flac("maolan_stream_underrun", 48_000, 0.2, 440.0);
        let buffer =
            StreamingClipBuffer::start(&path, 48_000, 8, 2).expect("start streaming buffer");
        buffer.control.stop.store(true, Ordering::Release);
        // Wait for the producer to wind down so the rings stop filling.
        std::thread::sleep(Duration::from_millis(100));

        let mut out = vec![vec![7.0_f32; 512]; 1];
        let avail = buffer
            .rings
            .iter()
            .filter_map(|ring| ring.lock().ok().map(|consumer| consumer.slots()))
            .min()
            .unwrap_or(0);
        let read = buffer.read_frames(0, 512, &mut out);
        std::fs::remove_file(&path).expect("remove temporary test file");

        assert!(read <= avail);
        assert_eq!(
            out[0][read..].iter().filter(|&&s| s == 0.0).count(),
            512 - read
        );
        assert!(
            buffer.underruns() > 0 || read < 512,
            "expected an underrun to be recorded"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn streaming_read_window_at_middle_and_eof() {
        let path = tone_flac("maolan_stream_window", 48_000, 0.2, 440.0);
        let info = probe_audio_file(&path).expect("probe");
        let total = info.frames.expect("flac probe frames") as usize;
        let (_decoded, channels, _) =
            crate::audio_codec::decode_audio_to_f32_interleaved_sync(&path).expect("decode");
        let buffer =
            StreamingClipBuffer::start(&path, 48_000, 64, 4).expect("start streaming buffer");

        let middle_at = total / 2;
        let middle = buffer.read_window(middle_at, 512).expect("middle window");
        assert_eq!(middle.len(), channels);
        assert!(
            middle.iter().flatten().all(|s| s.is_finite()),
            "non-finite samples in window"
        );
        let peak = middle.iter().flatten().fold(0.0f32, |a, &b| a.max(b.abs()));
        assert!(
            peak > 0.1,
            "middle window must contain signal (peak {peak})"
        );

        let eof_window = buffer
            .read_window(total.saturating_sub(128), 512)
            .expect("eof window");
        assert!(
            eof_window
                .iter()
                .flatten()
                .skip(128 * channels)
                .all(|&s| s == 0.0),
            "expected silence past EOF"
        );
        std::fs::remove_file(&path).expect("remove temporary test file");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn streaming_offline_reader_resamples_sequential_reads_and_seeks() {
        let path = tone_flac("maolan_stream_offline_rate", 44_100, 1.0, 440.0);
        let buffer =
            StreamingClipBuffer::start(&path, 48_000, 64, 4).expect("start streaming buffer");
        assert_eq!(buffer.total_frames(), Some(48_000));

        let mut samples = Vec::with_capacity(48_000);
        for start in (0..48_000).step_by(257) {
            let len = (48_000 - start).min(257);
            let window = buffer.read_window(start, len).expect("sequential window");
            samples.extend_from_slice(&window[0]);
        }
        assert_eq!(samples.len(), 48_000);

        let body = &samples[4_800..43_200];
        let rms =
            (body.iter().map(|sample| sample * sample).sum::<f32>() / body.len() as f32).sqrt();
        assert!(rms > 0.2, "resampled tone is too quiet: RMS={rms}");
        let crossings = body
            .windows(2)
            .filter(|pair| pair[0].is_sign_negative() != pair[1].is_sign_negative())
            .count();
        let frequency = crossings as f32 * 48_000.0 / (2.0 * body.len() as f32);
        assert!(
            (frequency - 440.0).abs() < 2.0,
            "offline reader returned the wrong sample rate: {frequency} Hz"
        );

        let restarted = buffer.read_window(0, 1_024).expect("restart window");
        for (actual, expected) in restarted[0].iter().zip(&samples) {
            assert!((actual - expected).abs() < 1.0e-6);
        }
        std::fs::remove_file(&path).expect("remove temporary test file");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn streaming_offline_track_render_does_not_use_realtime_rings() {
        use crate::audio::clip::AudioClip;
        use crate::track::{AudioClipBuffer, Track};

        let path = stereo_tone_flac("maolan_stream_offline_rings", 44_100, 0.2, 440.0);
        let stream = Arc::new(
            StreamingClipBuffer::start(&path, 48_000, 256, 2).expect("start streaming buffer"),
        );
        stream.control.stop.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(100));
        for ring in &stream.rings {
            let mut consumer = ring.lock().expect("ring lock");
            while consumer.pop().is_ok() {}
        }

        let clip_name = path.to_string_lossy().into_owned();
        let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 256, 48_000.0);
        track.set_input_monitor(vec![false; 2]);
        track.set_disk_monitor(vec![true; 2]);
        let mut clip = AudioClip::new(clip_name.clone(), 0, 9_600);
        clip.id = "clip-1".to_string();
        clip.fade_enabled = false;
        track.audio.push_clip(clip);
        track.insert_audio_clip_buffer_for_test(
            &clip_name,
            Arc::new(AudioClipBuffer::Streaming(stream)),
        );
        track.offline_random_access.store(true, Ordering::Relaxed);
        track.rt.transport_sample = 0;
        track.process();

        let peak = track
            .last_audio_outputs()
            .iter()
            .flatten()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        std::fs::remove_file(&path).expect("remove temporary test file");
        assert!(
            peak > 0.01,
            "offline render depended on empty real-time rings (peak {peak})"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn streaming_seek_restarts_decode() {
        let path = tone_flac("maolan_stream_seek", 48_000, 0.5, 440.0);
        let buffer =
            StreamingClipBuffer::start(&path, 48_000, 64, 4).expect("start streaming buffer");

        let mut out = vec![vec![0.0_f32; 256]; 1];
        buffer.read_frames(0, 256, &mut out);
        assert!(wait_for_frames(&buffer, 1, Duration::from_secs(5)) > 0);

        // A non-sequential read posts a seek; the producer restarts decoding
        // from the file start and discards up to the target frame, after
        // which the rings fill again.
        let seek_target = 4_000usize;
        buffer.read_frames(seek_target, 256, &mut out);
        assert!(
            wait_for_frames(&buffer, 1, Duration::from_secs(10)) > 0,
            "producer did not resume after seek"
        );
        std::fs::remove_file(&path).expect("remove temporary test file");
    }
}
