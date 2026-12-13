use super::channel::AlsaChannel;
use super::*;

impl HwDriver {
    pub(super) fn run_active_cycle(&mut self) -> Result<(), String> {
        let frames = self.period_frames;

        match self.capture_format {
            SampleFormat::S8 => {
                let in_io = self
                    .capture
                    .io_i8()
                    .map_err(|e| error_fmt::backend_io_error("ALSA", "capture", e))?;
                if let Err(e) = read_interleaved(
                    &self.capture,
                    &in_io,
                    &mut self.capture_buffer_i8,
                    self.channels_in,
                    self.capture_mmap,
                    &self.stop_requested,
                ) {
                    return Err(error_fmt::backend_rw_error("ALSA", "capture", "read", e));
                }
            }
            SampleFormat::S16LE | SampleFormat::S16BE => {
                let in_io = self
                    .capture
                    .io_i16()
                    .map_err(|e| error_fmt::backend_io_error("ALSA", "capture", e))?;
                if let Err(e) = read_interleaved(
                    &self.capture,
                    &in_io,
                    &mut self.capture_buffer_i16,
                    self.channels_in,
                    self.capture_mmap,
                    &self.stop_requested,
                ) {
                    return Err(error_fmt::backend_rw_error("ALSA", "capture", "read", e));
                }
            }
            SampleFormat::S24LE
            | SampleFormat::S24BE
            | SampleFormat::S32LE
            | SampleFormat::S32BE => {
                let in_io = self
                    .capture
                    .io_i32()
                    .map_err(|e| error_fmt::backend_io_error("ALSA", "capture", e))?;
                if let Err(e) = read_interleaved(
                    &self.capture,
                    &in_io,
                    &mut self.capture_buffer_i32,
                    self.channels_in,
                    self.capture_mmap,
                    &self.stop_requested,
                ) {
                    return Err(error_fmt::backend_rw_error("ALSA", "capture", "read", e));
                }
            }
        }

        let all_in_connected = self.audio_ins.iter().all(ports::has_audio_connections);
        match self.capture_format {
            SampleFormat::S8 => {
                let total = frames * self.channels_in;
                crate::simd::convert_i8_to_f32(
                    &self.capture_buffer_i8[..total],
                    &mut self.capture_f32_buffer[..total],
                    convert_policy::F32_FROM_I8,
                );
                if let Some(slot) = &self.plan_slot {
                    let plan = slot.load();
                    ports::fill_arena_from_interleaved(
                        &plan,
                        frames,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                } else {
                    ports::fill_ports_from_interleaved_buffer(
                        &self.audio_ins,
                        frames,
                        !all_in_connected,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                }
            }
            SampleFormat::S16LE => {
                let total = frames * self.channels_in;
                crate::simd::convert_i16_to_f32(
                    &self.capture_buffer_i16[..total],
                    &mut self.capture_f32_buffer[..total],
                    convert_policy::F32_FROM_I16,
                );
                if let Some(slot) = &self.plan_slot {
                    let plan = slot.load();
                    ports::fill_arena_from_interleaved(
                        &plan,
                        frames,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                } else {
                    ports::fill_ports_from_interleaved_buffer(
                        &self.audio_ins,
                        frames,
                        !all_in_connected,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                }
            }
            SampleFormat::S16BE => {
                let total = frames * self.channels_in;
                for s in &mut self.capture_buffer_i16[..total] {
                    *s = s.swap_bytes();
                }
                crate::simd::convert_i16_to_f32(
                    &self.capture_buffer_i16[..total],
                    &mut self.capture_f32_buffer[..total],
                    convert_policy::F32_FROM_I16,
                );
                for s in &mut self.capture_buffer_i16[..total] {
                    *s = s.swap_bytes();
                }
                if let Some(slot) = &self.plan_slot {
                    let plan = slot.load();
                    ports::fill_arena_from_interleaved(
                        &plan,
                        frames,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                } else {
                    ports::fill_ports_from_interleaved_buffer(
                        &self.audio_ins,
                        frames,
                        !all_in_connected,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                }
            }
            SampleFormat::S24LE => {
                let total = frames * self.channels_in;
                crate::simd::convert_i24_to_f32(
                    &self.capture_buffer_i32[..total],
                    &mut self.capture_f32_buffer[..total],
                    convert_policy::F32_FROM_I24,
                );
                if let Some(slot) = &self.plan_slot {
                    let plan = slot.load();
                    ports::fill_arena_from_interleaved(
                        &plan,
                        frames,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                } else {
                    ports::fill_ports_from_interleaved_buffer(
                        &self.audio_ins,
                        frames,
                        !all_in_connected,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                }
            }
            SampleFormat::S24BE => {
                let total = frames * self.channels_in;
                let needs_swap = self.capture_format.needs_swap();
                self.capture_temp_i32[..total].copy_from_slice(&self.capture_buffer_i32[..total]);
                if needs_swap {
                    for s in &mut self.capture_temp_i32[..total] {
                        *s = s.swap_bytes();
                    }
                }
                for s in &mut self.capture_temp_i32[..total] {
                    *s >>= 8;
                }
                crate::simd::convert_i32_to_f32(
                    &self.capture_temp_i32[..total],
                    &mut self.capture_f32_buffer[..total],
                    convert_policy::F32_FROM_I24,
                );
                if let Some(slot) = &self.plan_slot {
                    let plan = slot.load();
                    ports::fill_arena_from_interleaved(
                        &plan,
                        frames,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                } else {
                    ports::fill_ports_from_interleaved_buffer(
                        &self.audio_ins,
                        frames,
                        !all_in_connected,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                }
            }
            SampleFormat::S32LE => {
                let total = frames * self.channels_in;
                crate::simd::convert_i32_to_f32(
                    &self.capture_buffer_i32[..total],
                    &mut self.capture_f32_buffer[..total],
                    convert_policy::F32_FROM_I32,
                );
                if let Some(slot) = &self.plan_slot {
                    let plan = slot.load();
                    ports::fill_arena_from_interleaved(
                        &plan,
                        frames,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                } else {
                    ports::fill_ports_from_interleaved_buffer(
                        &self.audio_ins,
                        frames,
                        !all_in_connected,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                }
            }
            SampleFormat::S32BE => {
                let total = frames * self.channels_in;
                for s in &mut self.capture_buffer_i32[..total] {
                    *s = s.swap_bytes();
                }
                crate::simd::convert_i32_to_f32(
                    &self.capture_buffer_i32[..total],
                    &mut self.capture_f32_buffer[..total],
                    convert_policy::F32_FROM_I32,
                );
                for s in &mut self.capture_buffer_i32[..total] {
                    *s = s.swap_bytes();
                }
                if let Some(slot) = &self.plan_slot {
                    let plan = slot.load();
                    ports::fill_arena_from_interleaved(
                        &plan,
                        frames,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                } else {
                    ports::fill_ports_from_interleaved_buffer(
                        &self.audio_ins,
                        frames,
                        !all_in_connected,
                        &self.capture_f32_buffer[..total],
                        self.channels_in,
                    );
                }
            }
        }

        let is_playing = self.playing.load(Ordering::Relaxed);
        let gain = self.output_gain_linear;
        let balance = self.output_balance;
        let all_out_connected = self.audio_outs.iter().all(ports::has_audio_connections);

        match self.playback_format {
            SampleFormat::S8 => {
                if is_playing {
                    if !all_out_connected {
                        self.playback_buffer_i8.fill(0);
                    }
                    let mut write_sample = |ch: usize, frame: usize, sample: f32| {
                        let idx = frame * self.channels_out + ch;
                        let v = (sample.clamp(-1.0, 1.0) * convert_policy::F32_TO_I8) as i8;
                        if let Some(dst) = self.playback_buffer_i8.get_mut(idx) {
                            *dst = v;
                        }
                    };
                    if let Some(slot) = &self.plan_slot {
                        let plan = slot.load();
                        ports::write_interleaved_from_arena(
                            &plan,
                            frames,
                            gain,
                            balance,
                            &mut write_sample,
                        );
                    } else {
                        ports::write_interleaved_from_ports(
                            &self.audio_outs,
                            frames,
                            gain,
                            balance,
                            !all_out_connected,
                            write_sample,
                        );
                    }
                } else {
                    self.playback_buffer_i8.fill(0);
                }
                let out_io = self
                    .playback
                    .io_i8()
                    .map_err(|e| error_fmt::backend_io_error("ALSA", "playback", e))?;
                if let Err(e) = write_interleaved(
                    &self.playback,
                    &out_io,
                    &self.playback_buffer_i8,
                    self.channels_out,
                    self.playback_mmap,
                    &self.stop_requested,
                ) {
                    return Err(error_fmt::backend_rw_error("ALSA", "playback", "write", e));
                }
            }
            SampleFormat::S16LE | SampleFormat::S16BE => {
                let needs_swap = self.playback_format.needs_swap();
                if is_playing {
                    if !all_out_connected {
                        self.playback_buffer_i16.fill(0);
                    }
                    let mut write_sample = |ch: usize, frame: usize, sample: f32| {
                        let idx = frame * self.channels_out + ch;
                        let mut v = (sample.clamp(-1.0, 1.0) * convert_policy::F32_TO_I16) as i16;
                        if needs_swap {
                            v = v.swap_bytes();
                        }
                        if let Some(dst) = self.playback_buffer_i16.get_mut(idx) {
                            *dst = v;
                        }
                    };
                    if let Some(slot) = &self.plan_slot {
                        let plan = slot.load();
                        ports::write_interleaved_from_arena(
                            &plan,
                            frames,
                            gain,
                            balance,
                            &mut write_sample,
                        );
                    } else {
                        ports::write_interleaved_from_ports(
                            &self.audio_outs,
                            frames,
                            gain,
                            balance,
                            !all_out_connected,
                            write_sample,
                        );
                    }
                } else {
                    self.playback_buffer_i16.fill(0);
                }
                let out_io = self
                    .playback
                    .io_i16()
                    .map_err(|e| error_fmt::backend_io_error("ALSA", "playback", e))?;
                if let Err(e) = write_interleaved(
                    &self.playback,
                    &out_io,
                    &self.playback_buffer_i16,
                    self.channels_out,
                    self.playback_mmap,
                    &self.stop_requested,
                ) {
                    return Err(error_fmt::backend_rw_error("ALSA", "playback", "write", e));
                }
            }
            SampleFormat::S24LE | SampleFormat::S24BE => {
                let needs_swap = self.playback_format.needs_swap();
                let is_be = matches!(self.playback_format, SampleFormat::S24BE);
                let total = frames * self.channels_out;
                if is_playing {
                    if !all_out_connected {
                        self.playback_buffer_i32.fill(0);
                    }
                    self.playback_f32_buffer[..total].fill(0.0);
                    let mut write_sample = |ch: usize, frame: usize, sample: f32| {
                        let idx = frame * self.channels_out + ch;
                        if let Some(dst) = self.playback_f32_buffer.get_mut(idx) {
                            *dst = sample;
                        }
                    };
                    if let Some(slot) = &self.plan_slot {
                        let plan = slot.load();
                        ports::write_interleaved_from_arena(
                            &plan,
                            frames,
                            gain,
                            balance,
                            &mut write_sample,
                        );
                    } else {
                        ports::write_interleaved_from_ports(
                            &self.audio_outs,
                            frames,
                            gain,
                            balance,
                            !all_out_connected,
                            write_sample,
                        );
                    }
                    crate::simd::convert_f32_to_i24(
                        &self.playback_f32_buffer[..total],
                        &mut self.playback_buffer_i32[..total],
                        convert_policy::F32_TO_I24,
                    );
                    if is_be {
                        for s in &mut self.playback_buffer_i32[..total] {
                            *s <<= 8;
                        }
                    }
                    if needs_swap {
                        for s in &mut self.playback_buffer_i32[..total] {
                            *s = s.swap_bytes();
                        }
                    }
                } else {
                    self.playback_buffer_i32.fill(0);
                }
                let out_io = self
                    .playback
                    .io_i32()
                    .map_err(|e| error_fmt::backend_io_error("ALSA", "playback", e))?;
                if let Err(e) = write_interleaved(
                    &self.playback,
                    &out_io,
                    &self.playback_buffer_i32,
                    self.channels_out,
                    self.playback_mmap,
                    &self.stop_requested,
                ) {
                    return Err(error_fmt::backend_rw_error("ALSA", "playback", "write", e));
                }
            }
            SampleFormat::S32LE | SampleFormat::S32BE => {
                let needs_swap = self.playback_format.needs_swap();
                if is_playing {
                    if !all_out_connected {
                        self.playback_buffer_i32.fill(0);
                    }
                    let mut write_sample = |ch: usize, frame: usize, sample: f32| {
                        let idx = frame * self.channels_out + ch;
                        let mut v = (sample.clamp(-1.0, 1.0) * convert_policy::F32_TO_I32) as i32;
                        if needs_swap {
                            v = v.swap_bytes();
                        }
                        if let Some(dst) = self.playback_buffer_i32.get_mut(idx) {
                            *dst = v;
                        }
                    };
                    if let Some(slot) = &self.plan_slot {
                        let plan = slot.load();
                        ports::write_interleaved_from_arena(
                            &plan,
                            frames,
                            gain,
                            balance,
                            &mut write_sample,
                        );
                    } else {
                        ports::write_interleaved_from_ports(
                            &self.audio_outs,
                            frames,
                            gain,
                            balance,
                            !all_out_connected,
                            write_sample,
                        );
                    }
                } else {
                    self.playback_buffer_i32.fill(0);
                }
                let out_io = self
                    .playback
                    .io_i32()
                    .map_err(|e| error_fmt::backend_io_error("ALSA", "playback", e))?;
                if let Err(e) = write_interleaved(
                    &self.playback,
                    &out_io,
                    &self.playback_buffer_i32,
                    self.channels_out,
                    self.playback_mmap,
                    &self.stop_requested,
                ) {
                    return Err(error_fmt::backend_rw_error("ALSA", "playback", "write", e));
                }
            }
        }

        Ok(())
    }

    pub fn latency_ranges(&self) -> ((usize, usize), (usize, usize)) {
        latency::latency_ranges(
            self.cycle_samples(),
            self.nperiods,
            self.sync_mode,
            self.input_latency_frames,
            self.output_latency_frames,
        )
    }

    pub fn channel(&mut self) -> AlsaChannel<'_> {
        AlsaChannel { driver: self }
    }
}
