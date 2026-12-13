use super::*;
use crate::message::Message;
#[cfg(all(unix, not(miri)))]
use nix::libc;
use tokio::sync::mpsc::{Receiver, Sender};

impl Worker {
    #[cfg(all(unix, not(miri)))]
    pub(crate) fn try_enable_realtime(priority: i32) -> Result<(), String> {
        let thread = unsafe { libc::pthread_self() };
        let policy = libc::SCHED_FIFO;
        let param = unsafe {
            let mut p = std::mem::zeroed::<libc::sched_param>();
            p.sched_priority = priority;
            p
        };
        let rc = unsafe { libc::pthread_setschedparam(thread, policy, &param) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("pthread_setschedparam failed with errno {}", rc))
        }
    }

    #[cfg(all(unix, miri))]
    pub(crate) fn try_enable_realtime(_priority: i32) -> Result<(), String> {
        Ok(())
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn try_enable_realtime(_priority: i32) -> Result<(), String> {
        use std::{cell::Cell, ffi::OsStr, os::windows::ffi::OsStrExt};

        #[link(name = "avrt")]
        unsafe extern "system" {
            fn AvSetMmThreadCharacteristicsW(task_name: *const u16, task_index: *mut u32) -> isize;
        }

        thread_local! {
            static MMCSS_TASK_HANDLE: Cell<isize> = const { Cell::new(0) };
        }

        MMCSS_TASK_HANDLE.with(|handle| {
            if handle.get() != 0 {
                return Ok(());
            }

            let task_name: Vec<u16> = OsStr::new("Pro Audio")
                .encode_wide()
                .chain(Some(0))
                .collect();
            let mut task_index = 0_u32;
            let mmcss_handle =
                unsafe { AvSetMmThreadCharacteristicsW(task_name.as_ptr(), &mut task_index) };
            if mmcss_handle == 0 {
                Err(format!(
                    "AvSetMmThreadCharacteristicsW(Pro Audio) failed: {}",
                    std::io::Error::last_os_error()
                ))
            } else {
                handle.set(mmcss_handle);
                Ok(())
            }
        })
    }

    #[cfg(all(not(unix), not(target_os = "windows")))]
    pub(crate) fn try_enable_realtime(_priority: i32) -> Result<(), String> {
        Err("Realtime thread priority is not supported on this platform".to_string())
    }

    pub async fn new(
        id: usize,
        rx: Receiver<Message>,
        tx: Sender<Message>,
        realtime_priority: i32,
    ) -> Worker {
        let worker = Worker {
            id,
            rx,
            tx,
            realtime_priority,
        };
        worker.send(Message::Ready(id)).await;
        worker
    }

    pub async fn send(&self, message: Message) {
        self.tx
            .send(message)
            .await
            .expect("Failed to send message from worker");
    }

    /// Unbound a plan-arena slice: the arena outlives the node execution,
    /// and the caller must not access the returned slice after the node
    /// call that created it ends.
    pub(super) unsafe fn unbound_slice(slice: &[f32]) -> &'static [f32] {
        unsafe { std::slice::from_raw_parts(slice.as_ptr(), slice.len()) }
    }
}
