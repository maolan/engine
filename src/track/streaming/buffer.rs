#[cfg(feature = "audio")]
use super::*;
#[cfg(feature = "audio")]
use std::io;
#[cfg(feature = "audio")]
use std::path::Path;
#[cfg(feature = "audio")]
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
#[cfg(feature = "audio")]
use std::sync::{Arc, Mutex};
#[cfg(feature = "audio")]
use std::thread::JoinHandle;
#[cfg(feature = "audio")]
use std::time::Duration;

#[cfg(feature = "audio")]
use rtrb::Consumer;
#[cfg(feature = "audio")]
use rtrb::RingBuffer;

#[cfg(feature = "audio")]
use crate::audio_codec::probe_audio_file;
#[cfg(feature = "audio")]
pub struct StreamingClipBuffer {
    pub channels: usize,
    pub engine_sample_rate: usize,
    /// Container-reported duration converted to engine-rate frames, if known.
    pub(super) total_frames: Option<u64>,
    #[cfg(feature = "audio")]
    pub(super) offline_reader: Mutex<OfflineReader>,
    pub(super) rings: Vec<Mutex<Consumer<f32>>>,
    pub(super) underruns: AtomicUsize,
    pub(super) control: ProducerControl,
    /// Next source frame the consumer expects to read; `u64::MAX` until the
    /// first read. Used to detect non-sequential (seek) reads.
    pub(super) expected_next: AtomicU64,
    pub(super) producer: Mutex<Option<ProducerThread>>,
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
pub(super) struct ProducerThread {
    pub(super) handle: JoinHandle<()>,
    pub(super) done: std::sync::mpsc::Receiver<()>,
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
