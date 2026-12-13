use super::*;

pub(crate) const CAPTURE_FRAME_UNKNOWN: i64 = -1;

pub trait Backend: Send + Sync + 'static {
    type Driver: HwWorkerDriver + Send + 'static;
    type MidiHub: HwMidiHub + Send + 'static;

    const SEPARATE_MIDI: bool = false;
    const LABEL: &'static str;
    const WORKER_THREAD_NAME: &'static str;
    const ASSIST_THREAD_NAME: &'static str;
    const ASSIST_AUTONOMOUS_ENV: &'static str;
    const ASSIST_AUTONOMOUS_DEFAULT: bool = false;
    const CYCLE_ON_WORKER_WHEN_ASSIST_AUTONOMOUS: bool = false;
    const ASSIST_STEP_REQUIRES_REQUEST_CYCLE: bool = false;
}

#[derive(Debug)]
pub struct HwWorker<B: Backend> {
    /// Owned by the worker between cycles; shuttled to the spawn_blocking
    /// thread for the duration of each audio cycle (`None` only while a
    /// cycle is in flight, during which the message channel is not polled).
    pub(super) driver: Option<B::Driver>,
    /// Shared with the RT cycle thread while inline render is armed: the
    /// cycle drains MIDI input mid-cycle (after the capture read), the
    /// worker keeps using it between cycles. Both sides only lock across
    /// cycle boundaries, so the mutex is uncontended in practice.
    pub(super) midi_hub: Arc<Mutex<B::MidiHub>>,
    pub(super) rx: Receiver<Message>,
    pub(super) tx: Sender<Message>,
    pub(super) cycle_frames: u32,
    pub(super) pending_midi_out_events: Vec<HwMidiEvent>,
    pub(super) pending_midi_out_sorted: bool,
    pub(super) midi_out_generation: Arc<AtomicU64>,
    pub(crate) midi_service: Option<crate::workers::midi_service::MidiService>,
    pub(super) midi_stop: Arc<AtomicBool>,
    /// Mirrors the last `HWSetPlaying`; while stopped, MIDI-out events are
    /// flushed on receipt (panic All-Sound-Off must not wait for a cycle)
    /// and MIDI input is drained by a periodic timer instead of per cycle.
    pub(super) playing: bool,
    /// Shared with the engine dispatcher; refreshed from the driver's
    /// `current_capture_frame` after every audio cycle. `CAPTURE_FRAME_UNKNOWN`
    /// when the backend reports nothing.
    pub(super) last_xrun_count: Option<u64>,
    pub(super) last_xrun_report: Option<std::time::Instant>,
    pub(super) capture_frame: Arc<AtomicI64>,
    /// RT-inline render context. When armed, `TracksFinished` is the Go
    /// signal for a cycle that executes the render plan on the cycle thread;
    /// the pre-cycle MIDI-in drain moves into that cycle, so the worker
    /// skips it here.
    pub(super) inline_render: Option<Arc<crate::inline_render::InlineRender>>,
}

/// How often hardware MIDI input is polled when no audio cycles are running
/// (transport stopped). While playing, input is drained every cycle and this
/// timer is only a harmless extra non-blocking read.
pub(super) const MIDI_INPUT_POLL_INTERVAL: Duration = Duration::from_millis(10);

impl<B: Backend> Drop for HwWorker<B> {
    fn drop(&mut self) {
        if let Some(driver) = self.driver.as_mut() {
            driver.request_stop();
        }
        if let Some(service) = self.midi_service.take() {
            service.shutdown();
        }
        self.midi_stop.store(true, Ordering::Release);
        self.midi_out_generation.fetch_add(1, Ordering::AcqRel);
        let mut hub = self.lock_midi_hub();
        hub.wake_input_waiter();
        hub.close_all();
        drop(hub);
        if let Some(driver) = self.driver.as_mut() {
            driver.close_fds();
        }
    }
}

#[cfg(unix)]
const RT_POLICY: i32 = libc::SCHED_FIFO;
pub(super) const RT_PRIORITY_WORKER: i32 = 18;

impl<B: Backend> HwWorker<B> {
    pub(super) fn configure_rt_thread(name: &'static str, priority: i32) -> Result<(), String> {
        #[cfg(unix)]
        {
            let thread = unsafe { libc::pthread_self() };
            std::thread_local! {
                static NAMED_RT_THREAD: std::cell::Cell<Option<&'static str>> =
                    const { std::cell::Cell::new(None) };
            }
            NAMED_RT_THREAD.with(|configured| {
                if configured.get() != Some(name) {
                    let c_name = std::ffi::CString::new(name).map_err(|e| e.to_string())?;
                    #[cfg(target_os = "linux")]
                    unsafe {
                        let rc = libc::pthread_setname_np(thread, c_name.as_ptr());
                        crate::report_status(rc, "Failed to name hardware worker thread");
                    }
                    #[cfg(target_os = "macos")]
                    unsafe {
                        // macOS names the current thread and takes no thread handle.
                        let rc = libc::pthread_setname_np(c_name.as_ptr());
                        crate::report_status(rc, "Failed to name hardware worker thread");
                    }
                    #[cfg(any(target_os = "freebsd", target_os = "openbsd"))]
                    unsafe {
                        libc::pthread_set_name_np(thread, c_name.as_ptr());
                    }
                    configured.set(Some(name));
                }
                Ok::<(), String>(())
            })?;

            let param = unsafe {
                let mut p = std::mem::zeroed::<libc::sched_param>();
                p.sched_priority = priority;
                p
            };
            let rc = unsafe { libc::pthread_setschedparam(thread, RT_POLICY, &param) };
            if rc != 0 {
                return Err(format!(
                    "pthread_setschedparam({}, prio {}) failed with errno {}",
                    name, priority, rc
                ));
            }

            let mut actual_policy = 0_i32;
            let mut actual_param = unsafe { std::mem::zeroed::<libc::sched_param>() };
            let rc = unsafe {
                libc::pthread_getschedparam(thread, &mut actual_policy, &mut actual_param)
            };
            if rc != 0 {
                return Err(format!(
                    "pthread_getschedparam({}) failed with errno {}",
                    name, rc
                ));
            }
            if actual_policy != RT_POLICY || actual_param.sched_priority != priority {
                return Err(format!(
                    "realtime verification failed for {}: policy {}, prio {}",
                    name, actual_policy, actual_param.sched_priority
                ));
            }
            Ok(())
        }
        #[cfg(target_os = "windows")]
        {
            use std::{cell::Cell, ffi::OsStr, os::windows::ffi::OsStrExt};

            #[link(name = "avrt")]
            unsafe extern "system" {
                fn AvSetMmThreadCharacteristicsW(
                    task_name: *const u16,
                    task_index: *mut u32,
                ) -> isize;
            }

            let _ = priority;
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
                        "AvSetMmThreadCharacteristicsW({name}, Pro Audio) failed: {}",
                        std::io::Error::last_os_error()
                    ))
                } else {
                    handle.set(mmcss_handle);
                    Ok(())
                }
            })
        }
        #[cfg(all(not(unix), not(target_os = "windows")))]
        {
            let _ = name;
            let _ = priority;
            Err("Realtime thread priority is not supported on this platform".to_string())
        }
    }

    #[cfg(unix)]
    pub(super) fn lock_memory_pages() -> Result<(), String> {
        let rc = unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!(
                "mlockall(MCL_CURRENT|MCL_FUTURE) failed: {}",
                std::io::Error::last_os_error()
            ))
        }
    }
}
