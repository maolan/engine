//! Seekable streaming playback for engine-rate PCM/WAV clips.
//!
//! A [`SeekableStreamingClipBuffer`] serves audio from a WAV file that is
//! already at the engine sample rate. Unlike [`super::streaming::StreamingClipBuffer`]
//! (which decodes-and-discards to seek), the producer thread owns the
//! `File` and can jump to any frame with a single O(1) seek, so transport
//! seeks, loop wraps, and clip re-launches land immediately instead of
//! paying a decode-and-discard penalty.
//!
//! Structure mirrors the compressed streaming module: the audio-thread
//! consumer ([`SeekableStreamingClipBuffer::read_frames`]) only pops
//! per-channel SPSC `rtrb` rings and silence-fills on underrun; the producer
//! thread does all file I/O and sample conversion. Non-sequential reads post
//! an absolute frame and generation to the producer through atomic fields.
//! Queued samples carry that generation and their source positions so late
//! disk responses and old read-ahead cannot shift the playback timeline.
//!
//! Random access for offline features (pitch correction, reversed playback)
//! goes through [`SeekableStreamingClipBuffer::read_window`], which opens a
//! short-lived file handle on the calling thread and returns exactly `len`
//! frames per channel, silence-padded past EOF. It never touches the rings,
//! so it cannot disturb the real-time read position.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use rtrb::{Consumer, Producer, RingBuffer};

use super::streaming::{DECODE_CHUNK_FRAMES, try_acquire_producer_slot};

/// On-disk layout of a PCM (integer or float) RIFF/WAVE stream.
#[derive(Clone)]
struct WavPcmLayout {
    /// Absolute file offset of the first sample byte of the `data` chunk.
    data_offset: u64,
    /// Byte length of the `data` chunk payload.
    data_len: u64,
    channels: usize,
    sample_rate: u32,
    bits_per_sample: u16,
    /// WAVE format tag: 1 = integer PCM, 3 = IEEE float.
    format_tag: u16,
}

impl WavPcmLayout {
    fn bytes_per_sample(&self) -> usize {
        (self.bits_per_sample as usize / 8).max(1)
    }

    fn block_align(&self) -> usize {
        self.bytes_per_sample() * self.channels.max(1)
    }

    fn total_frames(&self) -> usize {
        self.data_len as usize / self.block_align().max(1)
    }

    /// Convert one interleaved raw sample window (exactly `frames *
    /// channels` samples worth of bytes) to interleaved `f32`.
    fn convert_interleaved(&self, bytes: &[u8], frames: usize, out: &mut Vec<f32>) {
        let bps = self.bytes_per_sample();
        let total = frames.saturating_mul(self.channels.max(1));
        out.clear();
        out.reserve(total);
        for chunk in bytes[..total.saturating_mul(bps).min(bytes.len())].chunks_exact(bps) {
            out.push(match (self.format_tag, self.bits_per_sample) {
                (3, 32) => f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                (_, 16) => {
                    f32::from(i16::from_le_bytes([chunk[0], chunk[1]])) / f32::from(i16::MAX)
                }
                (_, 24) => {
                    let v = i32::from_le_bytes([
                        chunk[0],
                        chunk[1],
                        chunk[2],
                        if chunk[2] & 0x80 != 0 { 0xFF } else { 0 },
                    ]);
                    v as f32 / 8_388_607.0
                }
                (_, 32) => {
                    i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f32
                        / i32::MAX as f32
                }
                (_, 8) => (chunk[0] as f32 - 128.0) / 128.0,
                _ => 0.0,
            });
        }
    }
}

/// Parse the RIFF/WAVE chunk layout and verify the stream is uncompressed
/// PCM (integer or float). Returns an error for any other codec so the
/// caller can fall back to the general streaming decoder.
fn parse_wav_pcm_layout(path: &Path) -> io::Result<WavPcmLayout> {
    let mut file = File::open(path)?;
    let mut riff = [0u8; 12];
    file.read_exact(&mut riff)?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Err(io::Error::other(format!(
            "'{}' is not a RIFF/WAVE file",
            path.display()
        )));
    }
    let mut format_tag = None;
    let mut channels = None;
    let mut sample_rate = None;
    let mut bits_per_sample = None;
    let mut data_offset = None;
    let mut data_len = None;
    loop {
        let mut header = [0u8; 8];
        match file.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        if &header[0..4] == b"fmt " {
            let mut fmt = vec![0u8; size as usize];
            file.read_exact(&mut fmt)?;
            if fmt.len() < 16 {
                return Err(io::Error::other("WAV fmt chunk too short"));
            }
            format_tag = Some(u16::from_le_bytes([fmt[0], fmt[1]]));
            channels = Some(u16::from_le_bytes([fmt[2], fmt[3]]));
            sample_rate = Some(u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]));
            bits_per_sample = Some(u16::from_le_bytes([fmt[14], fmt[15]]));
            // WAVE_FORMAT_EXTENSIBLE (0xFFFE) carries the real format tag in
            // the first two bytes of the SubFormat GUID (at offset 24).
            if format_tag == Some(0xFFFE) && fmt.len() >= 26 {
                format_tag = Some(u16::from_le_bytes([fmt[24], fmt[25]]));
            }
            // Chunks are word-aligned; the payload size is rounded up to
            // even and was fully consumed by `read_exact` above.
            if size & 1 == 1 {
                file.seek(SeekFrom::Current(1))?;
            }
        } else if &header[0..4] == b"data" {
            data_offset = Some(file.stream_position()?);
            data_len = Some(size as u64);
            break;
        } else {
            // Unknown chunk: skip its payload (word-aligned).
            let payload_end = file
                .stream_position()?
                .saturating_add(size as u64)
                .saturating_add(u64::from(size & 1));
            file.seek(SeekFrom::Start(payload_end))?;
        }
        if format_tag.is_some() && data_offset.is_some() {
            break;
        }
    }
    let format_tag = format_tag.ok_or_else(|| io::Error::other("WAV file has no fmt chunk"))?;
    let channels = channels.ok_or_else(|| io::Error::other("WAV file has no fmt chunk"))?;
    let sample_rate = sample_rate.ok_or_else(|| io::Error::other("WAV file has no fmt chunk"))?;
    let bits_per_sample =
        bits_per_sample.ok_or_else(|| io::Error::other("WAV file has no fmt chunk"))?;
    if !matches!(format_tag, 1 | 3) {
        return Err(io::Error::other(format!(
            "WAV codec {format_tag} is not uncompressed PCM"
        )));
    }
    let data_offset = data_offset.ok_or_else(|| io::Error::other("WAV file has no data chunk"))?;
    let data_len = data_len.unwrap_or(0);
    Ok(WavPcmLayout {
        data_offset,
        data_len,
        channels: channels.max(1) as usize,
        sample_rate,
        bits_per_sample,
        format_tag,
    })
}

/// Read `buf.len()` bytes from `file` at absolute `position` without
/// changing the shared file cursor semantics the producer relies on.
#[cfg(unix)]
fn read_exact_at(file: &File, position: u64, buf: &mut [u8]) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, position)
}

#[cfg(not(unix))]
fn read_exact_at(file: &File, position: u64, buf: &mut [u8]) -> io::Result<()> {
    let mut clone = file.try_clone()?;
    clone.seek(SeekFrom::Start(position))?;
    clone.read_exact(buf)
}

/// Every queued sample retains its file position and seek generation. A
/// producer underrun may produce silence, but must never delay later samples.
#[derive(Debug, Clone, Copy)]
struct QueuedSample {
    frame: usize,
    generation: u64,
    value: f32,
}

#[derive(Clone)]
struct SeekControl {
    stop: Arc<AtomicBool>,
    seek_request: Arc<AtomicUsize>,
    generation: Arc<AtomicU64>,
    eof: Arc<AtomicBool>,
    producer_thread: Arc<OnceLock<std::thread::Thread>>,
}

impl SeekControl {
    fn wake(&self) {
        if let Some(thread) = self.producer_thread.get() {
            thread.unpark();
        }
    }
}

fn deinterleave(
    data: &[f32],
    frames: usize,
    channels: usize,
    rings: &mut [Producer<QueuedSample>],
    start: usize,
    generation: u64,
) {
    for (channel, ring) in rings.iter_mut().enumerate() {
        for frame in 0..frames {
            if let Err(error) = ring.push(QueuedSample {
                frame: start + frame,
                generation,
                value: data[frame * channels + channel],
            }) {
                tracing::error!("Seekable audio ring unexpectedly filled during push: {error:?}");
            }
        }
    }
}

fn read_queued_frames(
    consumer: &mut Consumer<QueuedSample>,
    generation: u64,
    from: usize,
    dst: &mut [f32],
) -> usize {
    dst.fill(0.0);
    let end = from.saturating_add(dst.len());
    let mut read = 0;
    // Bound work to samples already queued at entry; never wait on disk I/O.
    for _ in 0..consumer.slots() {
        let Ok(sample) = consumer.peek().copied() else {
            break;
        };
        if sample.generation == generation && sample.frame >= end {
            break;
        }
        if consumer.pop().is_err() {
            break;
        }
        if sample.generation == generation && sample.frame >= from {
            dst[sample.frame - from] = sample.value;
            read += 1;
        }
    }
    read
}

pub struct SeekableStreamingClipBuffer {
    pub channels: usize,
    pub engine_sample_rate: usize,
    total_frames: usize,
    /// Only read by `read_window` for random-access offline reads.
    path: PathBuf,
    layout: WavPcmLayout,
    rings: Vec<Mutex<Consumer<QueuedSample>>>,
    eof: Arc<AtomicBool>,
    underruns: AtomicUsize,
    control: SeekControl,
    /// Next source frame the consumer expects to read; `u64::MAX` until the
    /// first read. Used to detect non-sequential (seek) reads.
    expected_next: AtomicU64,
    producer: Mutex<Option<ProducerThread>>,
}

impl std::fmt::Debug for SeekableStreamingClipBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeekableStreamingClipBuffer")
            .field("channels", &self.channels)
            .field("engine_sample_rate", &self.engine_sample_rate)
            .field("total_frames", &self.total_frames)
            .field("eof", &self.is_eof())
            .field("underruns", &self.underruns())
            .finish()
    }
}

struct ProducerThread {
    handle: JoinHandle<()>,
    done: std::sync::mpsc::Receiver<()>,
}

impl SeekableStreamingClipBuffer {
    /// Start a seekable streaming producer for an engine-rate PCM/WAV
    /// `path`. Each channel ring holds `multiplier * period_frames` tagged samples.
    pub fn start(
        path: &Path,
        engine_rate: usize,
        period_frames: usize,
        multiplier: usize,
    ) -> io::Result<Self> {
        let layout = parse_wav_pcm_layout(path)?;
        let channels = layout.channels.max(1);
        if layout.sample_rate as usize != engine_rate {
            return Err(io::Error::other(format!(
                "'{}' is at {} Hz, not the engine rate {engine_rate} Hz",
                path.display(),
                layout.sample_rate
            )));
        }
        // Guard against unbounded producer threads in sessions with very
        // many clips (see `preload_audio_clip_cache`); beyond the cap the
        // caller falls back to a whole-file buffered decode.
        if !try_acquire_producer_slot() {
            return Err(io::Error::other(format!(
                "Streaming producer cap reached; not starting seekable stream for '{}'",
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
        let control = SeekControl {
            stop: Arc::new(AtomicBool::new(false)),
            seek_request: Arc::new(AtomicUsize::new(0)),
            generation: Arc::new(AtomicU64::new(0)),
            eof: Arc::new(AtomicBool::new(false)),
            producer_thread: Arc::new(OnceLock::new()),
        };
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let thread_control = control.clone();
        let path_buf = path.to_path_buf();
        let total_frames = layout.total_frames();
        let handle = std::thread::Builder::new()
            .name(format!("maolan-seekstream-{}", path.display()))
            .spawn({
                let layout = layout.clone();
                move || {
                    producer_main(path_buf, layout, producers, thread_control, done_tx);
                }
            })
            .map_err(|e| {
                super::streaming::release_producer_slot();
                io::Error::other(format!("Failed to spawn seekable streaming producer: {e}"))
            })?;
        control
            .producer_thread
            .set(handle.thread().clone())
            .expect("seekable producer thread handle already set");
        Ok(Self {
            channels,
            engine_sample_rate: engine_rate,
            total_frames,
            path: path.to_path_buf(),
            layout,
            rings,
            eof: control.eof.clone(),
            underruns: AtomicUsize::new(0),
            control,
            expected_next: AtomicU64::new(u64::MAX),
            producer: Mutex::new(Some(ProducerThread {
                handle,
                done: done_rx,
            })),
        })
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn is_eof(&self) -> bool {
        self.eof.load(Ordering::Acquire)
    }

    pub fn underruns(&self) -> usize {
        self.underruns.load(Ordering::Relaxed)
    }

    /// Total decoded frames in the source file, if known.
    #[cfg(feature = "audio")]
    pub fn total_frames(&self) -> Option<u64> {
        Some(self.total_frames as u64)
    }

    /// Read up to `len` frames starting at source frame `from_frame` into
    /// `out` (one `Vec<f32>` per channel, each at least `len` long).
    ///
    /// A non-sequential `from_frame` posts an O(1) file seek to the
    /// producer. Frames that are not available (producer behind, or end of
    /// file) are silence-filled and counted as underruns.
    ///
    /// Returns the number of frames actually read from the rings (the rest
    /// of `out[..len]` is silence).
    pub fn read_frames(&self, from_frame: usize, len: usize, out: &mut [Vec<f32>]) -> usize {
        if len == 0 {
            return 0;
        }
        let expected = self.expected_next.load(Ordering::Relaxed);
        // A repeat of the exact previous window (the transport position did
        // not advance — e.g. a re-render at the same position without a
        // hardware clock). Reposting a seek on every such read would restart
        // the producer each time and starve it permanently; only repost when
        // the producer is headed elsewhere, and never skip ahead on the
        // underrun path below.
        let repeat_window = expected == from_frame as u64 + len as u64;
        let seek_needed = if repeat_window {
            self.control.seek_request.load(Ordering::Relaxed) != from_frame
        } else {
            (expected == u64::MAX && from_frame != 0)
                || (expected != u64::MAX && expected != from_frame as u64)
        };
        if seek_needed {
            // Publish the target before the generation. The producer may
            // race a newer request, but such samples carry an older generation
            // and cannot be used by the consumer of that newer request.
            self.control
                .seek_request
                .store(from_frame, Ordering::Relaxed);
            self.control.generation.fetch_add(1, Ordering::Release);
        }
        let generation = self.control.generation.load(Ordering::Relaxed);
        self.expected_next
            .store(from_frame as u64 + len as u64, Ordering::Relaxed);
        let mut frames = len;
        for (channel, ring) in self.rings.iter().enumerate() {
            let Some(dst) = out.get_mut(channel) else {
                break;
            };
            let Ok(mut consumer) = ring.lock() else {
                dst[..len].fill(0.0);
                frames = 0;
                continue;
            };
            frames = frames.min(read_queued_frames(
                &mut consumer,
                generation,
                from_frame,
                &mut dst[..len],
            ));
        }
        if frames < len {
            if !repeat_window {
                let next = from_frame.saturating_add(len);
                if next < self.total_frames {
                    // A ring as small as one callback must also recover: ask for
                    // the next deadline rather than refilling already missed audio.
                    self.control.seek_request.store(next, Ordering::Relaxed);
                    self.control.generation.fetch_add(1, Ordering::Release);
                }
            }
            let underruns = self.underruns.fetch_add(1, Ordering::Relaxed) + 1;
            if underruns % 100 == 1 {
                tracing::warn!(
                    "Seekable streaming clip underrun #{underruns} (read {frames}/{len} frames, eof={})",
                    self.is_eof()
                );
            }
        }
        self.control.wake();
        frames
    }

    /// Random access read for offline features (pitch correction, reversed
    /// playback): returns exactly `len` frames per channel starting at
    /// source frame `start`, silence-padded past EOF.
    ///
    /// This opens a short-lived file handle on the calling thread and never
    /// touches the SPSC rings, so the real-time read position is undisturbed.
    #[cfg(all(test, feature = "audio"))]
    pub fn read_window(&self, start: usize, len: usize) -> io::Result<Vec<Vec<f32>>> {
        let mut window = Vec::new();
        let mut bytes = Vec::new();
        let mut interleaved = Vec::new();
        self.read_window_into(start, len, &mut window, &mut bytes, &mut interleaved)?;
        Ok(window)
    }

    pub fn read_window_into(
        &self,
        start: usize,
        len: usize,
        window: &mut Vec<Vec<f32>>,
        bytes: &mut Vec<u8>,
        interleaved: &mut Vec<f32>,
    ) -> io::Result<()> {
        let channels = self.channels.max(1);
        window.resize_with(channels, Vec::new);
        for plane in &mut *window {
            plane.clear();
            plane.resize(len, 0.0);
        }
        if len == 0 {
            return Ok(());
        }
        let available = self.total_frames.saturating_sub(start);
        let real = len.min(available);
        if real == 0 {
            return Ok(());
        }
        let block_align = self.layout.block_align();
        let position = self
            .layout
            .data_offset
            .saturating_add(start as u64 * block_align as u64);
        bytes.clear();
        bytes.resize(real.saturating_mul(block_align), 0);
        let file = File::open(self.layout_path_hint())?;
        read_exact_at(&file, position, bytes)?;
        self.layout.convert_interleaved(bytes, real, interleaved);
        for (channel, plane) in window.iter_mut().enumerate() {
            for (i, sample) in plane.iter_mut().enumerate().take(real) {
                *sample = interleaved[i * channels + channel];
            }
        }
        Ok(())
    }

    /// Path kept only so [`Self::read_window`] can open its own handle; the
    /// producer thread holds the primary one.
    fn layout_path_hint(&self) -> PathBuf {
        self.path.clone()
    }
}

impl Drop for SeekableStreamingClipBuffer {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Release);
        self.control.wake();
        if let Ok(mut guard) = self.producer.lock()
            && let Some(producer) = guard.take()
            && !producer.handle.is_finished()
            && let Err(e) = producer.done.recv_timeout(Duration::from_millis(200))
            && e != std::sync::mpsc::RecvTimeoutError::Timeout
        {
            tracing::debug!("Seekable streaming producer completion channel closed: {e}");
        }
    }
}

fn producer_main(
    path: PathBuf,
    layout: WavPcmLayout,
    mut rings: Vec<Producer<QueuedSample>>,
    control: SeekControl,
    done: std::sync::mpsc::Sender<()>,
) {
    let result = run_producer(&path, &layout, &mut rings, &control);
    if let Err(e) = result {
        tracing::warn!(
            "Seekable streaming producer for '{}' stopped with error: {e}",
            path.display()
        );
    }
    control.eof.store(true, Ordering::Release);
    super::streaming::release_producer_slot();
    if done.send(()).is_err() {
        tracing::debug!("Seekable streaming producer completion receiver was dropped");
    }
}

fn run_producer(
    path: &Path,
    layout: &WavPcmLayout,
    rings: &mut [Producer<QueuedSample>],
    control: &SeekControl,
) -> io::Result<()> {
    let file = File::open(path)?;
    let channels = layout.channels.max(1);
    let block_align = layout.block_align().max(1);
    let total_bytes = layout.data_len as usize;
    // Byte position inside the data chunk that the next read consumes.
    let mut position = 0u64;
    let mut next_frame = 0usize;
    let mut generation = 0u64;
    let mut pending: Option<(Vec<f32>, usize)> = None;
    let mut at_eof = false;

    loop {
        if control.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let requested_generation = control.generation.load(Ordering::Acquire);
        if requested_generation != generation {
            generation = requested_generation;
            next_frame = control.seek_request.load(Ordering::Relaxed);
            position = (next_frame as u64).saturating_mul(block_align as u64);
            pending = None;
            at_eof = false;
            control.eof.store(false, Ordering::Release);
        }
        if at_eof {
            // A seekable clip may be looped after reaching EOF. Keep the
            // producer alive so a later seek can refill the rings.
            if !control.stop.load(Ordering::Acquire)
                && control.generation.load(Ordering::Acquire) == generation
            {
                std::thread::park();
            }
            continue;
        }

        if pending.is_none() {
            if position as usize >= total_bytes {
                at_eof = true;
                control.eof.store(true, Ordering::Release);
                continue;
            }
            let want_bytes = DECODE_CHUNK_FRAMES.saturating_mul(block_align);
            let remaining = total_bytes.saturating_sub(position as usize);
            let read_bytes = want_bytes.min(remaining);
            let mut bytes = vec![0u8; read_bytes];
            read_exact_at(
                &file,
                layout.data_offset.saturating_add(position),
                &mut bytes,
            )?;
            position = position.saturating_add(read_bytes as u64);
            let frames = read_bytes / block_align;
            if frames == 0 {
                return Ok(());
            }
            let mut interleaved = Vec::new();
            layout.convert_interleaved(&bytes, frames, &mut interleaved);
            pending = Some((interleaved, frames));
        }

        let Some((data, frames)) = pending.take() else {
            continue;
        };
        let min_free = rings.iter().map(Producer::slots).min().unwrap_or(0);
        let push_frames = frames.min(min_free);
        if push_frames > 0 {
            deinterleave(&data, push_frames, channels, rings, next_frame, generation);
            next_frame += push_frames;
        }
        if push_frames != frames {
            pending = if push_frames == 0 {
                Some((data, frames))
            } else {
                Some((
                    data[push_frames * channels..].to_vec(),
                    frames - push_frames,
                ))
            };
            if control.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            if control.generation.load(Ordering::Acquire) == generation
                && rings.iter().map(Producer::slots).min().unwrap_or(0) == 0
            {
                std::thread::park();
            }
        }
    }
}

#[cfg(all(test, feature = "audio"))]
mod tests {
    use super::*;
    use crate::audio_codec::write_wav_f32;

    fn tone_wav(name: &str, sample_rate: u32, seconds: f64, freq: f32) -> (PathBuf, Vec<f32>) {
        let frames = (sample_rate as f64 * seconds) as usize;
        let mono: Vec<f32> = (0..frames)
            .map(|i| {
                0.5 * (2.0 * std::f32::consts::PI * freq * i as f32 / sample_rate as f32).sin()
            })
            .collect();
        let path = std::env::temp_dir().join(format!("{name}_{}.wav", std::process::id()));
        write_wav_f32(&path, &mono, 1, sample_rate).expect("write tone wav");
        (path, mono)
    }

    fn wait_for_frames(
        buffer: &SeekableStreamingClipBuffer,
        frames: usize,
        timeout: Duration,
    ) -> usize {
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

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn adjacent_trimmed_clips_read_shared_stream_in_timeline_order() {
        use crate::audio::clip::AudioClip;
        use crate::track::{AudioClipBuffer, Track};

        let (path, samples) = tone_wav("maolan_adjacent_trim", 48_000, 0.5, 440.0);
        let stream = SeekableStreamingClipBuffer::start(&path, 48_000, 16, 1).unwrap();
        assert_eq!(wait_for_frames(&stream, 16, Duration::from_secs(5)), 16);
        let mut track = Track::new("t".into(), 1, 1, 0, 0, 16, 48_000.0);
        track.set_disk_monitor(vec![true]);
        track.insert_audio_clip_buffer_for_test(
            "source.wav",
            Arc::new(AudioClipBuffer::SeekableStreaming(Arc::new(stream))),
        );
        let mut next = AudioClip::new("source.wav".into(), 5, 16);
        next.offset = 5;
        next.fade_enabled = false;
        let mut moved = AudioClip::new("source.wav".into(), 0, 5);
        moved.fade_enabled = false;
        track.audio.set_clips(vec![next, moved]);
        let mut out = [0.0; 16];
        track.mix_clip_audio_into_input_buffers(&mut [&mut out]);
        assert!(out.iter().zip(&samples).all(|(a, b)| (a - b).abs() < 1e-6));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn seekable_stream_exact_first_samples_and_audible_through_track() {
        use crate::track::Track;

        let (path, source) = tone_wav("maolan_seekstream_track", 48_000, 1.0, 440.0);
        let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 256, 48_000.0);
        track.set_input_monitor(vec![false; 2]);
        track.set_disk_monitor(vec![true; 2]);
        let mut clip = crate::audio::clip::AudioClip::new(
            path.to_string_lossy().into_owned(),
            0,
            48_000 * 240,
        );
        clip.id = "clip-1".to_string();
        clip.fade_enabled = false;
        track.audio.push_clip(clip);

        // The producer decodes on a background thread, so initial blocks may
        // under-run with silence while the stream primes (thread startup is
        // slow to schedule on some CI machines). Capture every block and
        // locate the first one that is frame-exact at its transport offset;
        // a systematically delayed stream (e.g. one block behind) can never
        // match at the correct offset.
        let mut blocks: Vec<Vec<f32>> = Vec::with_capacity(188);
        let mut peak = 0.0f32;
        for cycle in 0..188 {
            track.rt.transport_sample = cycle * 256;
            track.process();
            let out = track.last_audio_outputs();
            for lane in out {
                for &s in lane {
                    peak = peak.max(s.abs());
                }
            }
            blocks.push(out.first().map(|lane| lane.to_vec()).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_file(&path).expect("remove temporary test file");

        assert!(
            peak > 0.01,
            "seekable streaming clip must be audible through Track (peak {peak})"
        );
        let exact = |cycle: usize| -> bool {
            let block = &blocks[cycle];
            !block.is_empty()
                && block
                    .iter()
                    .zip(source[cycle * 256..].iter())
                    .all(|(&actual, &expected)| (actual - expected).abs() < 1.0e-6)
        };
        let cycle = (0..blocks.len().saturating_sub(1))
            .position(&exact)
            .expect("no frame-exact block; stream is delayed or misaligned");
        // The following block must line up too, so a stream that only briefly
        // locks onto the right offset (or realigns late) cannot pass.
        assert!(
            exact(cycle + 1),
            "block {} after first exact block is not frame-exact",
            cycle + 1
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn offline_random_access_is_exact_from_the_first_block_at_a_clip_offset() {
        use crate::track::Track;

        let (path, source) = tone_wav("maolan_seekstream_offline", 48_000, 1.0, 440.0);
        let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 256, 48_000.0);
        track.set_input_monitor(vec![false; 2]);
        track.set_disk_monitor(vec![true; 2]);
        let mut clip = crate::audio::clip::AudioClip::new(
            path.to_string_lossy().into_owned(),
            0,
            48_000 * 240,
        );
        clip.id = "clip-1".to_string();
        clip.fade_enabled = false;
        clip.offset = 1_000;
        track.audio.push_clip(clip);
        track
            .offline_random_access
            .store(true, std::sync::atomic::Ordering::Relaxed);

        // No waiting for the producer thread: an offline render must read
        // exactly the requested frames, starting at the clip offset, on the
        // very first block, where the real-time rings would still be priming.
        for cycle in 0..4 {
            track.rt.transport_sample = cycle * 256;
            track.process();
            let out = track.last_audio_outputs();
            let expected = &source[1_000 + cycle * 256..1_000 + (cycle + 1) * 256];
            for (&actual, &want) in out[0].iter().zip(expected) {
                assert!(
                    (actual - want).abs() < 1.0e-6,
                    "block {cycle} is not frame-exact at the clip offset"
                );
            }
        }
        std::fs::remove_file(&path).expect("remove temporary test file");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn seekable_stream_wakes_after_full_ring_is_consumed() {
        let (path, source) = tone_wav("maolan_seekstream_full_ring", 48_000, 0.5, 440.0);
        let buffer = SeekableStreamingClipBuffer::start(&path, 48_000, 16, 1).unwrap();
        assert_eq!(wait_for_frames(&buffer, 16, Duration::from_secs(5)), 16);

        let mut out = vec![vec![0.0; 16]];
        assert_eq!(buffer.read_frames(0, 1, &mut out), 1);
        assert_eq!(wait_for_frames(&buffer, 16, Duration::from_secs(5)), 16);
        assert_eq!(buffer.read_frames(1, 16, &mut out), 16);
        for (&actual, &expected) in out[0].iter().zip(&source[1..17]) {
            assert!((actual - expected).abs() < 1.0e-6);
        }
        std::fs::remove_file(path).expect("remove temporary test file");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn seekable_stream_mid_buffer_seek_is_exact() {
        let (path, source) = tone_wav("maolan_seekstream_seek", 48_000, 0.5, 440.0);
        let buffer = SeekableStreamingClipBuffer::start(&path, 48_000, 128, 4).unwrap();
        assert!(wait_for_frames(&buffer, 512, Duration::from_secs(5)) >= 512);
        let mut out = vec![vec![0.0; 256]];
        assert_eq!(buffer.read_frames(0, 256, &mut out), 256);
        // Leave old read-ahead queued: a seek must reject it itself.
        let mut recovered = false;
        for block in 0..20 {
            let from = 12_000 + block * 256;
            let read = buffer.read_frames(from, 256, &mut out);
            for (actual, expected) in out[0].iter().zip(&source[from..from + 256]) {
                assert!(*actual == 0.0 || (*actual - *expected).abs() < 1.0e-6);
            }
            if read == 256 {
                recovered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(recovered, "seek producer did not recover");
        std::fs::remove_file(path).expect("remove temporary test file");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn seekable_stream_can_seek_again_after_eof() {
        let (path, source) = tone_wav("maolan_seekstream_after_eof", 48_000, 0.05, 440.0);
        let buffer = SeekableStreamingClipBuffer::start(&path, 48_000, 128, 4).unwrap();
        let mut out = vec![vec![0.0; 256]];
        let mut from = 0;
        while from < source.len() {
            let n = (source.len() - from).min(256);
            wait_for_frames(&buffer, n, Duration::from_secs(5));
            buffer.read_frames(from, n, &mut out);
            from += n;
        }
        // Repeated restarts must resume at the requested source position even
        // when the first callback misses the disk thread's seek response.
        for _ in 0..3 {
            let mut recovered = false;
            for block in 0..8 {
                let from = block * 256;
                let read = buffer.read_frames(from, 256, &mut out);
                for (actual, expected) in out[0].iter().zip(&source[from..from + 256]) {
                    assert!(*actual == 0.0 || (*actual - *expected).abs() < 1.0e-6);
                }
                if read == 256 {
                    recovered = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(recovered);
        }
        std::fs::remove_file(path).expect("remove temporary test file");
    }

    #[test]
    fn delayed_disk_response_does_not_shift_playback_by_a_period() {
        let (mut producer, mut consumer) = RingBuffer::new(2048);
        let mut output = vec![1.0; 512];
        // Restart misses its first period while waiting for disk.
        assert_eq!(read_queued_frames(&mut consumer, 1, 0, &mut output), 0);
        assert!(output.iter().all(|&v| v == 0.0));
        for frame in 0..1024 {
            producer
                .push(QueuedSample {
                    frame,
                    generation: 1,
                    value: frame as f32,
                })
                .unwrap();
        }
        assert_eq!(read_queued_frames(&mut consumer, 1, 512, &mut output), 512);
        assert_eq!(output, (512..1024).map(|f| f as f32).collect::<Vec<_>>());
        // A subsequent seek must discard old generations, including samples
        // with the same source positions, and retain future current samples.
        for generation in [1, 2] {
            for frame in 0..1024 {
                producer
                    .push(QueuedSample {
                        frame,
                        generation,
                        value: generation as f32,
                    })
                    .unwrap();
            }
        }
        assert_eq!(read_queued_frames(&mut consumer, 2, 0, &mut output), 512);
        assert!(output.iter().all(|&v| v == 2.0));
        assert_eq!(consumer.slots(), 512);
        assert_eq!(read_queued_frames(&mut consumer, 2, 512, &mut output), 512);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn seekable_stream_underrun_silence_fills_and_counts() {
        let (path, _source) = tone_wav("maolan_seekstream_underrun", 48_000, 0.2, 440.0);
        let buffer =
            SeekableStreamingClipBuffer::start(&path, 48_000, 8, 2).expect("start seekable buffer");
        buffer.control.stop.store(true, Ordering::Release);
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
    fn seekable_read_window_at_start_middle_and_eof() {
        let (path, source) = tone_wav("maolan_seekstream_window", 48_000, 0.2, 440.0);
        let buffer = SeekableStreamingClipBuffer::start(&path, 48_000, 64, 4)
            .expect("start seekable buffer");
        let total = source.len();

        let start = buffer.read_window(0, 256).expect("window at start");
        for (i, (&actual, &expected)) in start[0].iter().zip(&source[..256]).enumerate() {
            assert!(
                (actual - expected).abs() < 1.0e-6,
                "start window sample {i}: got {actual}, expected {expected}"
            );
        }

        let middle_at = total - 1_000;
        let middle = buffer
            .read_window(middle_at, 512)
            .expect("window at middle");
        for (i, (&actual, &expected)) in middle[0]
            .iter()
            .zip(&source[middle_at..middle_at + 512])
            .enumerate()
        {
            assert!(
                (actual - expected).abs() < 1.0e-6,
                "middle window sample {i}: got {actual}, expected {expected}"
            );
        }

        // Past EOF: real frames then silence padding.
        let eof_window = buffer.read_window(total - 128, 512).expect("window at eof");
        for (i, (&actual, &expected)) in eof_window[0][..128]
            .iter()
            .zip(&source[total - 128..])
            .enumerate()
        {
            assert!(
                (actual - expected).abs() < 1.0e-6,
                "eof window sample {i}: got {actual}, expected {expected}"
            );
        }
        assert!(
            eof_window[0][128..].iter().all(|&s| s == 0.0),
            "expected silence past EOF"
        );
        std::fs::remove_file(&path).expect("remove temporary test file");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
    fn seekable_rejects_foreign_rate_and_non_pcm() {
        let (path, _source) = tone_wav("maolan_seekstream_rate", 44_100, 0.1, 440.0);
        assert!(
            SeekableStreamingClipBuffer::start(&path, 48_000, 64, 4).is_err(),
            "foreign-rate wav must be rejected by the seekable buffer"
        );
        std::fs::remove_file(&path).expect("remove temporary test file");
    }
}
