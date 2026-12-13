use super::*;

impl Audio {
    pub(super) fn fill_input_ports(&mut self) {
        let num_channels = self.channels.len();
        let norm_factor = convert_policy::F32_FROM_I32_MAX;
        let total_samples = self.chsamples * num_channels;
        self.f32_buffer.resize(total_samples, 0.0);
        crate::simd::convert_i32_to_f32(
            &self.buffer[..total_samples],
            &mut self.f32_buffer,
            norm_factor,
        );
        if let Some(slot) = &self.plan_slot {
            let plan = self
                .inline_render
                .as_ref()
                .map_or_else(|| slot.load_full(), |inline| inline.cycle_plan());
            crate::hw::ports::fill_arena_from_interleaved(
                &plan,
                self.chsamples,
                &self.f32_buffer,
                num_channels,
            );
            crate::cycle_trace::mark(crate::cycle_trace::TracePoint::CaptureReadDone);
        } else {
            let all_connected = self
                .channels
                .iter()
                .all(crate::hw::ports::has_audio_connections);
            crate::hw::ports::fill_ports_from_interleaved_buffer(
                &self.channels,
                self.chsamples,
                !all_connected,
                &self.f32_buffer,
                num_channels,
            );
        }
    }

    pub(super) fn fill_output_buffer(&mut self) {
        if self.stale_silence_once {
            // Phase 4 back-pressure: the inline render for this cycle was
            // stale (the device moved a full period past the tagged
            // transport). Emit silence; the transport resyncs in the
            // dispatcher and the ring resyncs via the xrun jump machinery.
            self.stale_silence_once = false;
            self.buffer.fill(0);
            return;
        }
        let num_channels = self.channels.len();
        let playing = self.playing.load(Ordering::Relaxed);
        if self.was_playing_last_cycle && !playing {
            let fade_frames = self.chsamples.max(128);
            self.stop_fade_remaining_frames = fade_frames;
            self.stop_fade_total_frames = fade_frames;
        }
        self.was_playing_last_cycle = playing;
        let data_i32 = self.buffer.as_mut_slice();
        if !playing && self.stop_fade_remaining_frames == 0 {
            data_i32.fill(0);
        } else {
            let scale_factor = convert_policy::F32_TO_I32_MAX;
            let output_gain = self.output_gain_linear;
            let all_connected = self
                .channels
                .iter()
                .all(crate::hw::ports::has_audio_connections);
            if !all_connected {
                data_i32.fill(0);
            }
            let fade_remaining = self.stop_fade_remaining_frames;
            let fade_total = self.stop_fade_total_frames.max(1);
            let mut write_sample = |ch_idx: usize, frame: usize, sample: f32| {
                let target_idx = frame * num_channels + ch_idx;
                let fade_gain = if !playing && fade_remaining > 0 {
                    let progressed = self.chsamples.saturating_sub(fade_remaining) + frame;
                    (1.0 - (progressed as f32 / fade_total as f32)).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                data_i32[target_idx] = (sample.clamp(-1.0, 1.0) * fade_gain * scale_factor) as i32;
            };
            if let Some(slot) = &self.plan_slot {
                let plan = self
                    .inline_render
                    .as_ref()
                    .map_or_else(|| slot.load_full(), |inline| inline.cycle_plan());
                crate::hw::ports::write_interleaved_from_arena(
                    &plan,
                    self.chsamples,
                    output_gain,
                    self.output_balance,
                    &mut write_sample,
                );
                crate::cycle_trace::mark(crate::cycle_trace::TracePoint::PlaybackWriteDone);
            } else {
                crate::hw::ports::write_interleaved_from_ports(
                    &self.channels,
                    self.chsamples,
                    output_gain,
                    self.output_balance,
                    !all_connected,
                    write_sample,
                );
            }
            if !playing && self.stop_fade_remaining_frames > 0 {
                self.stop_fade_remaining_frames = self
                    .stop_fade_remaining_frames
                    .saturating_sub(self.chsamples);
            }
        }
    }

    /// Port/arena fill used by the mmap duplex path, where raw device I/O is
    /// performed by the double-buffered channel machinery instead of
    /// `read_full_period`/`write_full_period`.
    pub fn process_ports(&mut self) {
        if self.input {
            self.fill_input_ports();
        } else {
            self.fill_output_buffer();
        }
    }

    pub fn process(&mut self, stop_requested: &AtomicBool) -> std::io::Result<()> {
        let period_bytes = self.chsamples * self.frame_size();
        let mut raw = std::mem::take(&mut self.raw_buffer);
        raw.clear();
        raw.resize(period_bytes, 0);
        let result = if self.input {
            self.read_full_period(&mut raw, stop_requested)?;
            convert_in_to_i32_connected(
                self.format,
                self.chsamples,
                &raw,
                self.buffer.as_mut_slice(),
                &self.channels,
            );
            self.fill_input_ports();
            Ok(())
        } else {
            self.fill_output_buffer();
            convert_out_from_i32_interleaved(
                self.format,
                self.channels.len(),
                self.chsamples,
                self.buffer.as_mut_slice(),
                raw.as_mut_slice(),
            );
            self.write_full_period(&raw, stop_requested)
        };
        self.raw_buffer = raw;
        result
    }

    /// Write the persistent zero buffer (sized to the mapped ring, filled
    /// once at first use and never written again) into the whole ring, and
    /// zero the userspace interleaved buffer. On stop the zeros drain as
    /// silence; with no cycles running while stopped, nothing overwrites
    /// them. No trigger ioctls are involved — playback DMA keeps running.
    pub fn zero_fill_hw_buffers(&mut self) {
        if self.input {
            return;
        }
        self.buffer.fill(0);
        let total = self.buffer_info.bytes.max(0) as usize;
        if self.mapped && !self.map.is_null() && total > 0 {
            if self.zero_block.len() != total {
                self.zero_block = vec![0_u8; total];
            }
            let mut block = std::mem::take(&mut self.zero_block);
            let mut written = 0;
            while written < total {
                let len = (64 * 1024).min(total - written);
                let chunk = &mut block[written..written + len];
                let n = self.write_map(Some(chunk), written, len);
                if n == 0 {
                    break;
                }
                written += n;
            }
            self.zero_block = block;
        }
        self.channel.silence_buffers();
    }

    pub fn force_silence_now(&mut self) {
        if self.input {
            return;
        }
        self.buffer.fill(0);
        if let Some(slot) = &self.plan_slot {
            let plan = slot.load();
            crate::hw::ports::clear_hw_arena_buffers(&plan);
        }
        self.stop_fade_remaining_frames = 0;
        self.stop_fade_total_frames = 0;
        self.was_playing_last_cycle = false;
        self.channel.silence_buffers();
    }
}
