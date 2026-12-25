use super::*;

impl Audio {
    pub fn new(
        path: &str,
        sync_key: &str,
        rate: i32,
        bits: i32,
        input: bool,
        options: HwOptions,
        playing: Arc<AtomicBool>,
    ) -> Result<Audio, std::io::Error> {
        let mut binding = File::options();

        let mut flags = libc::O_NONBLOCK;
        if input {
            flags |= libc::O_RDONLY;
            if options.exclusive {
                flags |= libc::O_EXCL;
            }
            binding.read(true).write(false).custom_flags(flags);
        } else {
            flags |= libc::O_WRONLY;
            if options.exclusive {
                flags |= libc::O_EXCL;
            }
            binding.read(false).write(true).custom_flags(flags);
        }

        let dsp = binding.open(path)?;

        let cooked = 0_i32;
        unsafe {
            crate::report_error(
                oss_set_cooked(dsp.as_raw_fd(), &cooked),
                "Failed to configure OSS cooked mode",
            );
        }

        let audio_info = engine_info(dsp.as_raw_fd())?;
        let mut channels = if audio_info.max_channels > 0 {
            audio_info.max_channels
        } else {
            2_i32
        };
        let mut effective_rate = rate;
        let format = Self::negotiate_sample_format(dsp.as_raw_fd(), bits)?;
        channels = set_channels(dsp.as_raw_fd(), channels)?;
        effective_rate = set_speed(dsp.as_raw_fd(), effective_rate)?;
        if effective_rate != rate {
            return Err(std::io::Error::other(format!(
                "OSS device forced sample rate {effective_rate} (requested {rate})"
            )));
        }

        let bytes_per_sample = bytes_per_sample(format)
            .ok_or_else(|| std::io::Error::other(format!("Unsupported format: {format:#x}")))?;
        let frame_size = (channels as usize) * bytes_per_sample;

        // Leave room for the queued period and the block being rendered.
        // Timestamped channel buffers determine latency; ring capacity only
        // limits how much of those buffers can be transferred at once.
        let ring_frames = options
            .period_frames
            .checked_mul(if crate::hw::config::env_opt_out("MAOLAN_RT_INLINE") {
                1
            } else {
                2
            })
            .ok_or_else(|| std::io::Error::other("OSS ring size overflow"))?;
        let _requested_fragment_bytes =
            Self::request_fragment_layout(dsp.as_raw_fd(), frame_size, ring_frames)?;

        let mut buffer_info = if input {
            input_buffer_info(dsp.as_raw_fd())?
        } else {
            output_buffer_info(dsp.as_raw_fd())?
        };

        if buffer_info.fragments < 1 {
            buffer_info.fragments = buffer_info.fragstotal;
        }
        if buffer_info.bytes < 1 {
            buffer_info.bytes = buffer_info.fragstotal * buffer_info.fragsize;
        }
        if buffer_info.bytes < 1 {
            return Err(std::io::Error::other("OSS buffer size is invalid"));
        }

        let mut caps = get_caps(dsp.as_raw_fd())?;
        let sys = sys_info(dsp.as_raw_fd())?;
        if (caps & PCM_CAP_MMAP) != 0 {
            let ver = cstr_fixed_prefix(&sys.version);
            if ver.len() >= 7 && ver.as_bytes()[..7].cmp(b"1302000") == std::cmp::Ordering::Less {
                caps &= !PCM_CAP_MMAP;
            }
        }

        let chsamples = Self::period_frames_for_fragment_grid(
            frame_size,
            options.period_frames,
            buffer_info.fragsize.max(1) as usize,
        )?;

        let buffer_bytes = chsamples * frame_size;
        let channel = if input {
            DoubleBufferedChannel::new_read(buffer_bytes, chsamples as i64)
        } else {
            DoubleBufferedChannel::new_write(buffer_bytes, chsamples as i64)
        };

        let mut map = std::ptr::null_mut();
        let mut mapped = false;
        if (caps & PCM_CAP_MMAP) != 0 {
            let prot = if input {
                libc::PROT_READ
            } else {
                libc::PROT_WRITE
            };
            let addr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    buffer_info.bytes as usize,
                    prot,
                    libc::MAP_SHARED,
                    dsp.as_raw_fd(),
                    0,
                )
            };
            if addr != libc::MAP_FAILED {
                if !input {
                    // SAFETY: `addr` is a new shared mapping of `buffer_info.bytes`
                    // writable bytes, owned by this Audio value.
                    unsafe {
                        std::ptr::write_bytes(addr.cast::<u8>(), 0, buffer_info.bytes as usize)
                    };
                }
                map = addr;
                mapped = true;
            }
        }

        let mut io_channels = Vec::with_capacity(channels as usize);
        for _ in 0..channels {
            io_channels.push(Arc::new(AudioIO::new(chsamples)));
        }

        let duplex_sync = get_or_create_duplex_sync(sync_key, effective_rate, chsamples);
        let mut frame_clock = FrameClock::default();
        frame_clock.set_sample_rate(effective_rate as u32);
        {
            let mut sync = duplex_sync.lock().expect("duplex sync poisoned");
            if let Some(zero) = sync.clock_zero {
                frame_clock.zero = zero;
            } else {
                if !frame_clock.init_clock(effective_rate as u32) {
                    tracing::warn!("Failed to initialize OSS frame clock");
                }
                sync.clock_zero = Some(frame_clock.zero);
            }
        }

        let buffer_frames_cached = (buffer_info.bytes as usize / frame_size) as i64;
        let fragment_bytes = buffer_info.fragsize.max(1) as usize;

        let initial_audio = Audio {
            dsp,
            channels: io_channels,
            input,
            output_gain_linear: 1.0,
            output_balance: 0.0,
            rate: effective_rate,
            format,
            chsamples,
            buffer: vec![0_i32; chsamples * (channels as usize)],
            raw_buffer: vec![0_u8; buffer_bytes],
            f32_buffer: Vec::new(),
            buffer_info,
            frame_size_bytes: frame_size,
            fragment_bytes,
            buffer_frames_cached,
            caps,
            mapped,
            map,
            zero_block: Vec::new(),
            map_progress: MmapProgress::default(),
            last_published_balance: i64::MIN,
            frame_clock,
            frame_stamp: 0,
            duplex_sync,
            channel,
            consumed_capture_end: None,
            xrun_count: 0,
            playing,
            was_playing_last_cycle: false,
            stop_fade_remaining_frames: 0,
            stop_fade_total_frames: 0,
            plan_slot: None,
            inline_render: None,
            stale_silence_once: false,
        };

        Ok(initial_audio)
    }

    pub fn is_mapped(&self) -> bool {
        self.mapped
    }

    pub fn set_plan_slot(&mut self, slot: Arc<crate::render_plan::PlanSlot>) {
        self.plan_slot = Some(slot);
    }

    pub fn set_inline_render(&mut self, ctx: Option<Arc<crate::inline_render::InlineRender>>) {
        self.inline_render = ctx;
    }

    /// Phase 4 back-pressure: the next `fill_output_buffer` writes silence
    /// instead of draining the arena (a stale inline render was silenced).
    pub fn write_silence_once(&mut self) {
        self.stale_silence_once = true;
    }
}
