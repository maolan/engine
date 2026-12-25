use super::Audio;
use nix::libc;
use std::{
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone, Copy)]
pub(super) struct MmapPeriod {
    pub(super) offset: usize,
    pub(super) length: usize,
    pub(super) end_frames: i64,
}

#[derive(Debug)]
pub(super) struct OssEvents {
    queue: OwnedFd,
    map_pointer: usize,
    read_progress: u64,
    write_progress: u64,
    xruns: u64,
    reset: bool,
    enabled: bool,
}

impl OssEvents {
    pub(super) fn new(capture: &Audio) -> std::io::Result<Self> {
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `kqueue` returned a new descriptor owned by this value.
        let queue = unsafe { OwnedFd::from_raw_fd(fd) };
        let change = event(capture.fd());
        let result = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if result < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self {
            queue,
            map_pointer: 0,
            read_progress: 0,
            write_progress: 0,
            xruns: 0,
            reset: false,
            enabled: true,
        })
    }

    pub(super) fn reset(&mut self) {
        self.reset = true;
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn disable(&mut self) {
        self.enabled = false;
    }

    pub(super) fn next_period(
        &mut self,
        capture: &mut Audio,
        stop_requested: &AtomicBool,
    ) -> std::io::Result<MmapPeriod> {
        let buffer_bytes = capture.buffer_info.bytes.max(0) as usize;
        let frame_size = capture.frame_size();
        let period_bytes = capture.chsamples * frame_size;
        if buffer_bytes == 0 || period_bytes == 0 || period_bytes > buffer_bytes {
            return Err(std::io::Error::other("Invalid OSS mmap period geometry"));
        }

        loop {
            let Some(event) = self.wait(stop_requested)? else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "OSS capture kqueue event timed out",
                ));
            };
            let pointer = usize::try_from(event.ext[0])
                .ok()
                .filter(|pointer| *pointer < buffer_bytes)
                .ok_or_else(|| std::io::Error::other("OSS kqueue pointer out of bounds"))?;
            if pointer % frame_size != 0 {
                return Err(std::io::Error::other(format!(
                    "OSS kqueue pointer {pointer} is not aligned to frame size {frame_size}"
                )));
            }
            self.update_xruns(capture, event.ext[1]);

            if self.reset {
                self.map_pointer = pointer;
                self.read_progress = pointer as u64;
                self.write_progress = pointer as u64;
                self.reset = false;
                continue;
            }

            let delta = ring_delta(pointer, self.map_pointer, buffer_bytes);
            self.map_pointer = pointer;
            self.read_progress = self
                .read_progress
                .checked_add(delta as u64)
                .ok_or_else(|| std::io::Error::other("OSS mmap read progress overflow"))?;

            if self.read_progress - self.write_progress < period_bytes as u64 {
                continue;
            }
            let offset = (self.write_progress % buffer_bytes as u64) as usize;
            self.write_progress += period_bytes as u64;
            return Ok(MmapPeriod {
                offset,
                length: period_bytes,
                end_frames: (self.write_progress / frame_size as u64) as i64,
            });
        }
    }

    fn wait(&self, stop_requested: &AtomicBool) -> std::io::Result<Option<libc::kevent>> {
        let timeout = libc::timespec {
            tv_sec: 0,
            tv_nsec: 100_000_000,
        };
        loop {
            if stop_requested.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "OSS kqueue wait stopped",
                ));
            }
            let mut event = event(0);
            let count = unsafe {
                libc::kevent(
                    self.queue.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    &mut event,
                    1,
                    &timeout,
                )
            };
            if count < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if count == 0 {
                return Ok(None);
            }
            if event.flags & libc::EV_ERROR != 0 {
                return Err(std::io::Error::from_raw_os_error(event.data as i32));
            }
            if event.flags & libc::EV_EOF != 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "OSS device closed",
                ));
            }
            return Ok(Some(event));
        }
    }

    fn update_xruns(&mut self, capture: &mut Audio, reported: u64) {
        if reported > self.xruns {
            let delta = reported - self.xruns;
            capture.xrun_count = capture.xrun_count.saturating_add(delta);
            tracing::warn!("OSS capture reported {delta} xruns ({reported} total)");
            self.xruns = reported;
        }
    }
}

fn ring_delta(pointer: usize, previous: usize, buffer_bytes: usize) -> usize {
    (pointer + buffer_bytes - previous) % buffer_bytes
}

fn event(fd: i32) -> libc::kevent {
    // SAFETY: all-zero is a valid base value for a kevent before EV_SET fields.
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    event.ident = fd as usize;
    event.filter = libc::EVFILT_READ;
    if fd != 0 {
        event.flags = libc::EV_ADD;
    }
    event
}

#[cfg(test)]
mod tests {
    use super::ring_delta;

    #[test]
    fn ring_delta_handles_forward_motion_and_wraparound() {
        assert_eq!(ring_delta(96, 0, 128), 96);
        assert_eq!(ring_delta(32, 96, 128), 64);
        assert_eq!(ring_delta(32, 32, 128), 0);
        assert_eq!(ring_delta(0, 32, 128), 96);
    }
}
