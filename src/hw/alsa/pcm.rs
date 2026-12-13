use super::*;

pub(super) fn desired_channels(
    pcm: &PCM,
    rate: usize,
    period_frames: usize,
    buffer_frames: usize,
    requested: usize,
) -> usize {
    let _ = (rate, period_frames, buffer_frames);
    if requested > 0 {
        return requested;
    }
    let Ok(hwp) = HwParams::any(pcm) else {
        return 2;
    };
    if hwp.set_access(Access::RWInterleaved).is_err() {
        return 2;
    }
    // Always open stereo. Opening the maximum channel count on multi-channel
    // hardware (e.g. a 32-channel USB mixer exposed through PipeWire) places
    // the stereo mix on channels 0/1, which often do not map to the device's
    // main monitor/output pair and results in audible silence.
    2
}

pub(super) fn configure_pcm(
    pcm: &PCM,
    rate: usize,
    channels: usize,
    period_frames: usize,
    buffer_frames: usize,
    bits: i32,
) -> Result<(usize, SampleFormat, usize), String> {
    match configure_pcm_access(
        pcm,
        rate,
        channels,
        period_frames,
        buffer_frames,
        bits,
        Access::MMapInterleaved,
    ) {
        Ok(config) => Ok(config),
        Err(error) => {
            tracing::debug!(%error, "ALSA mmap unavailable; falling back to read/write access");
            pcm.hw_free().map_err(|e| e.to_string())?;
            configure_pcm_access(
                pcm,
                rate,
                channels,
                period_frames,
                buffer_frames,
                bits,
                Access::RWInterleaved,
            )
        }
    }
}

// Keep conversion in the existing preallocated buffers. The safe ALSA wrapper
// limits each mapping to the contiguous region before the ring wraps.
pub(super) fn transfer_mmap_period(
    frames: usize,
    stop: &AtomicBool,
    mut available: impl FnMut() -> alsa::Result<i64>,
    mut wait: impl FnMut() -> alsa::Result<bool>,
    mut transfer: impl FnMut(usize, usize) -> alsa::Result<usize>,
) -> alsa::Result<usize> {
    let mut done = 0;
    while done < frames {
        if stop.load(Ordering::Acquire) {
            return Err(alsa::Error::new("mmap transfer stopped", libc::EINTR));
        }
        // avail_min is one period. Consuming a partial period before waiting
        // would require another whole period to arrive (or drain), even when
        // only a few frames remain. Like JACK2, wait for a complete block
        // first, then commit its contiguous regions across the ring wrap.
        if available()? < (frames - done) as i64 {
            wait()?;
            continue;
        }
        let committed = transfer(done, frames - done)?;
        done += committed;
        if committed == 0 {
            wait()?;
        }
    }
    Ok(done)
}

pub(super) fn read_interleaved<T: Copy>(
    pcm: &PCM,
    io: &IO<'_, T>,
    buffer: &mut [T],
    channels: usize,
    mmap: bool,
    stop: &AtomicBool,
) -> alsa::Result<usize> {
    if !mmap {
        return io.readi(buffer);
    }
    if pcm.state() == State::Prepared {
        pcm.start()?;
    }
    transfer_mmap_period(
        buffer.len() / channels,
        stop,
        || pcm.avail_update(),
        || pcm.wait(Some(100)),
        |done, remaining| {
            let mut copied = 0;
            let committed = io.mmap(remaining, |area| {
                copied = area.len() / channels;
                buffer[done * channels..(done + copied) * channels].copy_from_slice(area);
                copied
            })?;
            if committed != copied {
                return Err(alsa::Error::new("short mmap capture commit", libc::EPIPE));
            }
            Ok(committed)
        },
    )
}

pub(super) fn write_interleaved<T: Copy>(
    pcm: &PCM,
    io: &IO<'_, T>,
    buffer: &[T],
    channels: usize,
    mmap: bool,
    stop: &AtomicBool,
) -> alsa::Result<usize> {
    if !mmap {
        return io.writei(buffer);
    }
    transfer_mmap_period(
        buffer.len() / channels,
        stop,
        || pcm.avail_update(),
        || pcm.wait(Some(100)),
        |done, remaining| {
            let mut copied = 0;
            let committed = io.mmap(remaining, |area| {
                copied = area.len() / channels;
                area.copy_from_slice(&buffer[done * channels..(done + copied) * channels]);
                copied
            })?;
            if committed != copied {
                return Err(alsa::Error::new("short mmap playback commit", libc::EPIPE));
            }
            // mmap_commit does not perform writei's automatic stream start.
            if pcm.state() == State::Prepared {
                let buffer_frames = pcm.hw_params_current()?.get_buffer_size()?;
                let queued = buffer_frames - pcm.avail_update()?;
                if queued >= pcm.sw_params_current()?.get_start_threshold()? {
                    pcm.start()?;
                }
            }
            Ok(committed)
        },
    )
}

pub(super) fn configure_pcm_access(
    pcm: &PCM,
    rate: usize,
    channels: usize,
    period_frames: usize,
    buffer_frames: usize,
    bits: i32,
    access: Access,
) -> Result<(usize, SampleFormat, usize), String> {
    let hwp = HwParams::any(pcm).map_err(|e| e.to_string())?;
    hwp.set_access(access).map_err(|e| e.to_string())?;
    let format = choose_best_format(&hwp, bits)?;
    let target = (channels.max(1)) as u32;
    let _chosen_channels = match hwp.set_channels_near(target) {
        Ok(v) if v > 0 => v,
        _ => {
            hwp.set_channels(2).map_err(|e| e.to_string())?;
            2
        }
    };
    hwp.set_rate(rate as u32, ValueOr::Nearest)
        .map_err(|e| e.to_string())?;
    let _actual_period = hwp
        .set_period_size_near(period_frames as i64, ValueOr::Nearest)
        .map_err(|e| e.to_string())?;
    let _actual_buffer = hwp
        .set_buffer_size_near(buffer_frames as i64)
        .map_err(|e| e.to_string())?;
    pcm.hw_params(&hwp).map_err(|e| e.to_string())?;

    let swp = pcm.sw_params_current().map_err(|e| e.to_string())?;
    let cur = pcm.hw_params_current().map_err(|e| e.to_string())?;
    let actual_buffer = cur.get_buffer_size().map_err(|e| e.to_string())?;
    let actual_period = cur.get_period_size().map_err(|e| e.to_string())?;
    let start_threshold = if access == Access::MMapInterleaved {
        0
    } else {
        actual_buffer.saturating_sub(actual_period) as u32
    };
    swp.set_stop_threshold(actual_buffer)
        .map_err(|e| e.to_string())?;
    swp.set_start_threshold(start_threshold as i64)
        .map_err(|e| e.to_string())?;
    swp.set_avail_min(actual_period)
        .map_err(|e| e.to_string())?;
    pcm.sw_params(&swp).map_err(|e| e.to_string())?;
    pcm.prepare().map_err(|e| e.to_string())?;

    let actual_channels = pcm
        .hw_params_current()
        .map_err(|e| e.to_string())?
        .get_channels()
        .map_err(|e| e.to_string())? as usize;
    let actual_period = actual_period.max(1) as usize;

    Ok((actual_channels.max(1), format, actual_period))
}
