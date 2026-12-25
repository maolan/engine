use super::*;

impl Audio {
    pub(super) fn frame_size(&self) -> usize {
        self.frame_size_bytes
    }

    pub(super) fn buffer_frames(&self) -> i64 {
        self.buffer_frames_cached
    }

    pub(super) fn io_chunk_bytes(&self) -> usize {
        let aligned = self.fragment_bytes - (self.fragment_bytes % self.frame_size());
        aligned.max(self.frame_size())
    }

    pub(super) fn stepping(&self) -> i64 {
        self.frame_clock.stepping()
    }

    pub(super) fn shared_cycle_end_add(&self, delta: i64) -> i64 {
        let mut sync = self.duplex_sync.lock().expect("duplex sync poisoned");
        sync.cycle_end += delta;
        sync.cycle_end
    }

    pub(super) fn shared_cycle_end_get(&self) -> i64 {
        self.duplex_sync
            .lock()
            .expect("duplex sync poisoned")
            .cycle_end
    }

    pub(super) fn publish_balance(&mut self, balance: i64) {
        if self.last_published_balance == balance {
            return;
        }
        self.last_published_balance = balance;
        let mut sync = self.duplex_sync.lock().expect("duplex sync poisoned");
        if self.input {
            sync.capture_balance = Some(balance);
        } else {
            sync.playback_balance = Some(balance);
        }
    }

    pub(super) fn playback_correction(&self) -> i64 {
        if self.input {
            return 0;
        }
        let mut sync = self.duplex_sync.lock().expect("duplex sync poisoned");
        match (sync.playback_balance, sync.capture_balance) {
            (Some(play), Some(capture)) => sync.correction.correct(play, capture),
            _ => 0,
        }
    }

    pub(super) fn stream_frame(&self) -> std::io::Result<i64> {
        let info = if self.input {
            ioctl::current_iptr(self.fd())?
        } else {
            ioctl::current_optr(self.fd())?
        };
        stream_frame(&info, self.input)
    }

    pub(super) fn update_map_progress(&mut self) -> std::io::Result<i64> {
        let frame = self.stream_frame()?;
        self.map_progress.update(frame)
    }

    pub(super) fn read_io(
        &self,
        dst: &mut [u8],
        len: usize,
        count: &mut usize,
    ) -> std::io::Result<()> {
        read_nonblock(self.dsp.as_raw_fd(), dst, len, self.io_chunk_bytes(), count)
    }

    pub(super) fn write_io(
        &self,
        src: &mut [u8],
        len: usize,
        count: &mut usize,
    ) -> std::io::Result<()> {
        write_nonblock(self.dsp.as_raw_fd(), src, len, self.io_chunk_bytes(), count)
    }

    pub(super) fn read_map(&self, dst: &mut [u8], offset: usize, length: usize) -> usize {
        let total = self.buffer_info.bytes.max(0) as usize;
        map_read(self.map, self.mapped, total, dst, offset, length)
    }

    pub(super) fn write_map(&self, src: Option<&mut [u8]>, offset: usize, length: usize) -> usize {
        let total = self.buffer_info.bytes.max(0) as usize;
        map_write(self.map, self.mapped, total, src, offset, length)
    }

    pub(super) fn read_map_raw(&mut self, offset: usize, length: usize) -> usize {
        let total = self.buffer_info.bytes.max(0) as usize;
        map_read(
            self.map,
            self.mapped,
            total,
            &mut self.raw_buffer,
            offset,
            length,
        )
    }

    pub(super) fn write_map_raw(&mut self, offset: usize, length: usize) -> usize {
        let total = self.buffer_info.bytes.max(0) as usize;
        map_write(
            self.map,
            self.mapped,
            total,
            Some(&mut self.raw_buffer),
            offset,
            length,
        )
    }

    pub(super) fn queued_samples(&self) -> i32 {
        let req = if self.input {
            ioctl::current_iptr(self.dsp.as_raw_fd())
        } else {
            ioctl::current_optr(self.dsp.as_raw_fd())
        };
        req.map(|ptr| ptr.fifo_samples).unwrap_or(0)
    }

    pub(super) fn get_play_underruns(&self) -> i32 {
        ioctl::error_info(self.dsp.as_raw_fd())
            .map(|err| err.play_underruns)
            .unwrap_or(0)
    }

    pub(super) fn get_rec_overruns(&self) -> i32 {
        ioctl::error_info(self.dsp.as_raw_fd())
            .map(|err| err.rec_overruns)
            .unwrap_or(0)
    }

    /// Current capture frame position reported by the OSS driver via
    /// `SNDCTL_DSP_CURRENT_IPTR`, expressed in frames since the input stream
    /// started. Returns `None` on ioctl failure or for playback devices.
    pub fn current_capture_frame(&self) -> Option<i64> {
        if !self.input {
            return None;
        }
        self.stream_frame().ok()
    }

    /// End of the consumed primary period in the channel scheduling timeline.
    /// Prefetching the secondary buffer must not move the transport anchor.
    pub fn current_read_frame(&self) -> Option<i64> {
        self.consumed_capture_end
    }

    pub fn frame_size_bytes(&self) -> usize {
        self.frame_size_bytes
    }

    pub fn sample_bits(&self) -> i32 {
        bytes_per_sample(self.format)
            .map(|bytes| (bytes * 8) as i32)
            .unwrap_or(0)
    }

    /// Wait until the OSS fd is readable (`writable == false`) or writable
    /// (`writable == true`), bailing out early if a stop is requested. A short
    /// poll timeout is used so `request_stop()` is honored even when the device
    /// never becomes ready.
    pub(super) fn wait_for_fd(
        &self,
        writable: bool,
        stop_requested: &AtomicBool,
    ) -> std::io::Result<()> {
        let flags = if writable {
            PollFlags::POLLOUT
        } else {
            PollFlags::POLLIN
        };
        let fd = unsafe { BorrowedFd::borrow_raw(self.fd()) };
        let mut pollfd = [PollFd::new(fd, flags)];
        loop {
            if stop_requested.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "OSS wait stopped",
                ));
            }
            match poll(&mut pollfd, PollTimeout::from(100u16)) {
                Ok(0) => continue,
                Ok(_) => {
                    let revents = pollfd[0].revents().unwrap_or(PollFlags::empty());
                    if revents.contains(flags)
                        || revents.contains(PollFlags::POLLERR)
                        || revents.contains(PollFlags::POLLHUP)
                    {
                        return Ok(());
                    }
                    continue;
                }
                Err(nix::errno::Errno::EINTR) => continue,
                Err(nix::errno::Errno::EAGAIN) => continue,
                Err(e) => return Err(std::io::Error::other(format!("poll failed: {e}"))),
            }
        }
    }

    pub(super) fn read_full_period(
        &self,
        buf: &mut [u8],
        stop_requested: &AtomicBool,
    ) -> std::io::Result<()> {
        let mut offset = 0;
        while offset < buf.len() {
            self.wait_for_fd(false, stop_requested)?;
            let n = unsafe {
                libc::read(
                    self.fd(),
                    buf[offset..].as_ptr() as *mut libc::c_void,
                    buf.len() - offset,
                )
            };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::Interrupted
                {
                    continue;
                }
                return Err(e);
            }
            let n = n as usize;
            if n == 0 {
                continue;
            }
            offset += n;
        }
        Ok(())
    }

    pub(super) fn write_full_period(
        &self,
        buf: &[u8],
        stop_requested: &AtomicBool,
    ) -> std::io::Result<()> {
        let mut offset = 0;
        while offset < buf.len() {
            self.wait_for_fd(true, stop_requested)?;
            let n = unsafe {
                libc::write(
                    self.fd(),
                    buf[offset..].as_ptr() as *const libc::c_void,
                    buf.len() - offset,
                )
            };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::Interrupted
                {
                    continue;
                }
                return Err(e);
            }
            let n = n as usize;
            if n == 0 {
                continue;
            }
            offset += n;
        }
        Ok(())
    }
}
