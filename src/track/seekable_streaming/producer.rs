use super::*;

pub(super) fn producer_main(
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
    crate::track::streaming::release_producer_slot();
    if done.send(()).is_err() {
        tracing::debug!("Seekable streaming producer completion receiver was dropped");
    }
}

pub(super) fn run_producer(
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
