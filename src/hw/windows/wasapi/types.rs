use super::*;

pub(super) const MIDI_IN_PREFIX: &str = "winmidi:in:";
pub(super) const MIDI_OUT_PREFIX: &str = "winmidi:out:";
pub(super) const WASAPI_PREFIX: &str = "wasapi:";
pub(super) const REFTIME_PER_SEC: i64 = 10_000_000;

impl Default for HwOptions {
    fn default() -> Self {
        Self {
            exclusive: false,
            period_frames: 1024,
            nperiods: 2,
            input_channels: 0,
            output_channels: 0,
            ignore_hwbuf: false,
            sync_mode: false,
            input_latency_frames: 0,
            output_latency_frames: 0,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum WasapiMode {
    SharedLowLatency,
    Exclusive,
}

impl WasapiMode {
    pub(super) fn from_options(options: &HwOptions) -> Self {
        if options.exclusive {
            Self::Exclusive
        } else {
            Self::SharedLowLatency
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::SharedLowLatency => "WASAPI shared low latency",
            Self::Exclusive => "WASAPI exclusive",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct StreamInfo {
    pub(super) sample_rate: usize,
    pub(super) channels: usize,
    pub(super) period_frames: usize,
    pub(super) actual_buffer_frames: usize,
    pub(super) latency_frames: usize,
}

pub(super) struct OutputStream {
    pub(super) shutdown_event: HANDLE,
    pub(super) thread: Option<JoinHandle<()>>,
}

impl OutputStream {
    pub(super) fn stop(&mut self) {
        unsafe {
            crate::report_error(
                SetEvent(self.shutdown_event),
                "Failed to signal WASAPI output shutdown",
            );
        }
        if let Some(thread) = self.thread.take()
            && let Err(error) = thread.join()
        {
            tracing::error!("WASAPI output thread panicked: {error:?}");
        }
    }
}

impl Drop for OutputStream {
    fn drop(&mut self) {
        self.stop();
        unsafe {
            crate::report_error(
                CloseHandle(self.shutdown_event),
                "Failed to close WASAPI output shutdown event",
            );
        }
    }
}

pub(super) struct InputStream {
    pub(super) shutdown_event: HANDLE,
    pub(super) thread: Option<JoinHandle<()>>,
}

impl InputStream {
    pub(super) fn stop(&mut self) {
        unsafe {
            crate::report_error(
                SetEvent(self.shutdown_event),
                "Failed to signal WASAPI input shutdown",
            );
        }
        if let Some(thread) = self.thread.take()
            && let Err(error) = thread.join()
        {
            tracing::error!("WASAPI input thread panicked: {error:?}");
        }
    }
}

impl Drop for InputStream {
    fn drop(&mut self) {
        self.stop();
        unsafe {
            crate::report_error(
                CloseHandle(self.shutdown_event),
                "Failed to close WASAPI input shutdown event",
            );
        }
    }
}

pub struct HwDriver {
    pub(super) input_stream: Option<InputStream>,
    pub(super) output_stream: OutputStream,
    pub(super) input_rx: Option<Receiver<Vec<f32>>>,
    pub(super) output_tx: SyncSender<Vec<f32>>,
    pub(super) output_recycle_rx: Receiver<Vec<f32>>,
    pub(super) output_period_pool: Vec<Vec<f32>>,
    pub(super) cycle_tick_rx: Receiver<()>,
    pub(super) input_queue: Vec<f32>,
    pub(super) audio_ins: Vec<Arc<AudioIO>>,
    pub(super) audio_outs: Vec<Arc<AudioIO>>,
    pub(super) output_gain_linear: f32,
    pub(super) output_balance: f32,
    pub(super) sample_rate: usize,
    pub(super) period_frames: usize,
    pub(super) input_channels: usize,
    pub(super) output_channels: usize,
    pub(super) input_latency_frames: usize,
    pub(super) output_latency_frames: usize,
    pub(super) playing: bool,
    pub(super) stop_requested: Arc<AtomicBool>,
    pub(super) plan_slot: Option<Arc<crate::render_plan::PlanSlot>>,
}

// WASAPI event handles may be signalled and closed from the engine worker
// thread while the stream threads wait on their own copies.
unsafe impl Send for HwDriver {}
