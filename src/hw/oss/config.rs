use super::*;

pub struct Audio {
    pub(super) dsp: File,
    pub channels: Vec<Arc<AudioIO>>,
    pub input: bool,
    pub output_gain_linear: f32,
    pub output_balance: f32,
    pub rate: i32,
    pub format: u32,
    pub chsamples: usize,
    pub(super) buffer: Vec<i32>,
    pub(super) raw_buffer: Vec<u8>,
    pub(super) f32_buffer: Vec<f32>,
    pub buffer_info: BufferInfo,
    pub(super) frame_size_bytes: usize,
    pub(super) fragment_bytes: usize,
    pub(super) buffer_frames_cached: i64,
    pub(super) caps: i32,
    pub(super) mapped: bool,
    pub(super) map: *mut libc::c_void,
    pub(super) zero_block: Vec<u8>,
    pub(super) map_progress: MmapProgress,
    pub(super) last_published_balance: i64,
    pub(super) frame_clock: FrameClock,
    pub(super) frame_stamp: i64,
    pub(super) duplex_sync: Arc<std::sync::Mutex<DuplexSync>>,
    pub(super) channel: DoubleBufferedChannel,
    pub(super) consumed_capture_end: Option<i64>,
    pub(super) xrun_count: u64,
    pub(super) playing: Arc<AtomicBool>,
    pub(super) was_playing_last_cycle: bool,
    pub(super) stop_fade_remaining_frames: usize,
    pub(super) stop_fade_total_frames: usize,
    /// Current render plan; when set, the RT cycle reads/writes plan arena
    /// buffers instead of the legacy port buffers.
    pub(super) plan_slot: Option<Arc<crate::render_plan::PlanSlot>>,
    /// RT-inline render context; when set, the duplex cycle executes the
    /// render plan on the cycle thread between the capture fill and the
    /// playback drain.
    pub(super) inline_render: Option<Arc<crate::inline_render::InlineRender>>,
    /// Phase 4 back-pressure: the cycle thread's inline render was stale and
    /// this playback drain must emit silence instead of the arena. Set and
    /// consumed on the cycle thread only.
    pub(super) stale_silence_once: bool,
}

// Manual impl: `basedrop::Owned` (inside `PlanSlot`) has no `Debug` impl.
impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audio")
            .field("channels", &self.channels)
            .field("input", &self.input)
            .field("rate", &self.rate)
            .field("format", &self.format)
            .field("chsamples", &self.chsamples)
            .field("frame_stamp", &self.frame_stamp)
            .finish_non_exhaustive()
    }
}

impl Audio {
    pub(super) fn sample_format_candidates(bits: i32) -> Vec<u32> {
        fn add_pair(candidates: &mut Vec<u32>, native: u32, foreign: u32) {
            candidates.push(native);
            candidates.push(foreign);
        }

        let mut candidates = Vec::with_capacity(7);
        match bits {
            32 => {
                add_pair(&mut candidates, AFMT_S32_NE, AFMT_S32_FOREIGN);
                add_pair(&mut candidates, AFMT_S24_NE, AFMT_S24_FOREIGN);
                add_pair(&mut candidates, AFMT_S16_NE, AFMT_S16_FOREIGN);
                candidates.push(AFMT_S8);
            }
            24 => {
                add_pair(&mut candidates, AFMT_S24_NE, AFMT_S24_FOREIGN);
                add_pair(&mut candidates, AFMT_S16_NE, AFMT_S16_FOREIGN);
                candidates.push(AFMT_S8);
            }
            16 => {
                add_pair(&mut candidates, AFMT_S16_NE, AFMT_S16_FOREIGN);
                candidates.push(AFMT_S8);
            }
            8 => candidates.push(AFMT_S8),
            _ => {
                add_pair(&mut candidates, AFMT_S16_NE, AFMT_S16_FOREIGN);
                candidates.push(AFMT_S8);
            }
        }
        candidates
    }

    pub(super) fn negotiate_sample_format(fd: i32, bits: i32) -> Result<u32, std::io::Error> {
        let candidates = Self::sample_format_candidates(bits);
        let mut last_errno = None;
        let mut last_unsupported = None;
        for candidate in candidates {
            match set_format(fd, candidate) {
                Ok(negotiated) => {
                    if supported_sample_format(negotiated) {
                        return Ok(negotiated);
                    }
                    last_unsupported = Some(negotiated);
                }
                Err(e) => {
                    last_errno = Some(e);
                }
            }
        }
        if let Some(format) = last_unsupported {
            return Err(std::io::Error::other(format!(
                "Unsupported OSS sample format after setfmt fallback chain: {format:#x}"
            )));
        }
        Err(last_errno
            .unwrap_or_else(|| std::io::Error::other("OSS setfmt failed for all fallback formats")))
    }

    pub(super) fn min_fragment_bytes(frame_size: usize) -> Result<usize, std::io::Error> {
        const MAX_FRAGMENT_BYTES: usize = 1 << 16;
        if frame_size == 0 {
            return Err(std::io::Error::other("OSS frame size is invalid"));
        }
        if frame_size > MAX_FRAGMENT_BYTES {
            return Err(std::io::Error::other(format!(
                "OSS frame size {frame_size} exceeds maximum fragment size {MAX_FRAGMENT_BYTES}"
            )));
        }
        Ok(frame_size.next_power_of_two().min(MAX_FRAGMENT_BYTES))
    }

    pub(super) fn request_fragment_layout(
        fd: i32,
        frame_size: usize,
        period_frames: usize,
    ) -> std::io::Result<usize> {
        let fragment_bytes = Self::min_fragment_bytes(frame_size)?;
        let period_bytes =
            Self::period_bytes_for_fragment_grid(frame_size, period_frames, fragment_bytes)?;
        let fragments = period_bytes.div_ceil(fragment_bytes).max(1);
        let exponent = fragment_bytes.trailing_zeros();
        let arg_bits = ((fragments.min(0xffff) as u32) << 16) | exponent;
        let mut arg = arg_bits as i32;
        unsafe { oss_set_fragment(fd, &mut arg) }?;
        Ok(fragment_bytes)
    }

    pub(super) fn period_bytes_for_fragment_grid(
        frame_size: usize,
        period_frames: usize,
        min_bytes: usize,
    ) -> std::io::Result<usize> {
        let requested_bytes = period_frames
            .max(1)
            .checked_mul(frame_size)
            .ok_or_else(|| std::io::Error::other("OSS period byte size overflow"))?;
        let min_bytes = min_bytes.max(frame_size).max(1);
        requested_bytes
            .max(min_bytes)
            .checked_next_power_of_two()
            .ok_or_else(|| std::io::Error::other("OSS period byte size overflow"))
    }

    pub(super) fn period_frames_for_fragment_grid(
        frame_size: usize,
        period_frames: usize,
        min_bytes: usize,
    ) -> std::io::Result<usize> {
        let bytes = Self::period_bytes_for_fragment_grid(frame_size, period_frames, min_bytes)?;
        Ok(bytes.div_ceil(frame_size).max(1))
    }

    pub fn fd(&self) -> i32 {
        self.dsp.as_raw_fd()
    }

    pub fn start_trigger(&self) -> std::io::Result<()> {
        let trig: i32 = if self.input {
            PCM_ENABLE_INPUT
        } else {
            PCM_ENABLE_OUTPUT
        };
        self.set_trigger_mask(trig)
    }

    /// Set the full SNDCTL_DSP_TRIGGER mask for this fd. On a device whose
    /// capture/playback fds are joined in a sync group, clearing only
    /// `PCM_ENABLE_OUTPUT` on the playback fd halts playback DMA while
    /// capture keeps running (verified on FreeBSD OSS); a later mask with
    /// `PCM_ENABLE_OUTPUT` set restarts playback from where it stopped.
    pub fn set_trigger_mask(&self, mask: i32) -> std::io::Result<()> {
        if (self.caps & PCM_CAP_TRIGGER) == 0 {
            return Ok(());
        }
        let trig: i32 = mask;
        set_trigger(self.dsp.as_raw_fd(), trig)
    }

    /// Close the device fd; the kernel deinitializes the channel on close.
    /// The fd is replaced with `/dev/null` so any stray per-cycle ioctl
    /// fails with ENOTTY on `/dev/null` instead of hitting a recycled fd
    /// owned by an unrelated file.
    pub fn close_fd(&mut self) {
        if let Ok(devnull) = File::open("/dev/null") {
            drop(std::mem::replace(&mut self.dsp, devnull));
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        // No ioctl teardown: the kernel deinitializes the channel when the
        // dsp fd is closed. Just unmap the ring before the fd goes away.
        if self.mapped && !self.map.is_null() && self.buffer_info.bytes > 0 {
            unsafe {
                if libc::munmap(self.map, self.buffer_info.bytes as usize) != 0 {
                    tracing::warn!(
                        "Failed to unmap OSS audio buffer: {}",
                        std::io::Error::last_os_error()
                    );
                }
            }
            self.map = std::ptr::null_mut();
        }
    }
}
