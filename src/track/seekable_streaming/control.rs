use super::*;

/// Every queued sample retains its file position and seek generation. A
/// producer underrun may produce silence, but must never delay later samples.
#[derive(Debug, Clone, Copy)]
pub(super) struct QueuedSample {
    pub(super) frame: usize,
    pub(super) generation: u64,
    pub(super) value: f32,
}

#[derive(Clone)]
pub(super) struct SeekControl {
    pub(super) stop: Arc<AtomicBool>,
    pub(super) seek_request: Arc<AtomicUsize>,
    pub(super) generation: Arc<AtomicU64>,
    pub(super) eof: Arc<AtomicBool>,
    pub(super) producer_thread: Arc<OnceLock<std::thread::Thread>>,
}

impl SeekControl {
    pub(super) fn wake(&self) {
        if let Some(thread) = self.producer_thread.get() {
            thread.unpark();
        }
    }
}

pub(super) fn deinterleave(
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

pub(super) fn read_queued_frames(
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
