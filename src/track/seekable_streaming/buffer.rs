use super::*;

pub struct SeekableStreamingClipBuffer {
    pub channels: usize,
    pub engine_sample_rate: usize,
    pub(super) total_frames: usize,
    /// Only read by `read_window` for random-access offline reads.
    pub(super) path: PathBuf,
    pub(super) layout: WavPcmLayout,
    pub(super) rings: Vec<Mutex<Consumer<QueuedSample>>>,
    pub(super) eof: Arc<AtomicBool>,
    pub(super) underruns: AtomicUsize,
    pub(super) control: SeekControl,
    /// Next source frame the consumer expects to read; `u64::MAX` until the
    /// first read. Used to detect non-sequential (seek) reads.
    pub(super) expected_next: AtomicU64,
    pub(super) producer: Mutex<Option<ProducerThread>>,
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

pub(super) struct ProducerThread {
    pub(super) handle: JoinHandle<()>,
    pub(super) done: std::sync::mpsc::Receiver<()>,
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
                crate::track::streaming::release_producer_slot();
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
    pub(super) fn layout_path_hint(&self) -> PathBuf {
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
