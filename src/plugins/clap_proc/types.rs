use crate::audio::io::AudioIO;
use crate::midi::io::MIDIIO;
use crate::plugins::types::ClapParameterInfo;
use arc_swap::{ArcSwap, ArcSwapOption};
use maolan_plugin_protocol::events::EventPair;
use maolan_plugin_protocol::protocol::*;
use maolan_plugin_protocol::shm::ShmMapping;
use std::collections::HashMap;
use std::process::{Child, ChildStderr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const SHM_LATENCY_SAMPLES_OFFSET: usize = 84;
pub(super) const REQUEST_CLAP_AUDIO_PORTS: u32 = 12;

pub(super) unsafe fn latency_samples_atomic(ptr: *mut u8) -> &'static AtomicU32 {
    unsafe { &*(ptr.add(SHM_LATENCY_SAMPLES_OFFSET) as *const AtomicU32) }
}

pub(super) unsafe fn response_counter(ptr: *mut u8) -> &'static AtomicU32 {
    unsafe { &header_ref(ptr).response_counter }
}

pub(super) fn wait_for_host_request_complete(
    header: &ShmHeader,
    events: &EventPair,
    timeout: Duration,
) -> Result<(), String> {
    let start = Instant::now();
    loop {
        // The host sets request_status before signalling and clears request_type
        // after signalling. Check either condition so we don't miss the response
        // if request_type is still non-zero when the wake-up arrives.
        if header.request_type.load(Ordering::Acquire) == 0
            || header.request_status.load(Ordering::Acquire) != 0
        {
            return Ok(());
        }
        let elapsed = start.elapsed();
        if elapsed >= timeout {
            return Err("Host did not respond to request".to_string());
        }
        if let Err(e) = events.wait_host(timeout - elapsed) {
            return Err(format!("Host did not respond to request: {e}"));
        }
    }
}

pub struct ClapProcessor {
    pub(super) path: String,
    pub(super) plugin_id: String,
    pub(super) name: String,
    pub(super) buffer_size: usize,
    pub(super) audio_inputs: ArcSwap<Vec<Arc<AudioIO>>>,
    pub(super) audio_outputs: ArcSwap<Vec<Arc<AudioIO>>>,
    pub(super) main_audio_inputs: AtomicUsize,
    pub(super) main_audio_outputs: AtomicUsize,
    pub(super) midi_input_count: usize,
    pub(super) midi_output_count: usize,
    pub(super) midi_input_ports: Vec<Arc<MIDIIO>>,
    pub(super) midi_output_ports: Vec<Arc<MIDIIO>>,
    pub(super) param_infos: Vec<ClapParameterInfo>,
    /// Current value of every known parameter, keyed by parameter id and
    /// stored as `f64` bits. Pre-populated from `param_infos` at construction
    /// and only ever touched through atomic loads/stores.
    pub(super) param_values: HashMap<u32, AtomicU64>,
    pub(super) bypassed: Arc<AtomicBool>,

    /// Host child process handle. Control-side only: the audio thread never
    /// touches it (crash detection is done by the single
    /// `watchdog::ProcessWatchdog` from the PID), and `Drop` is the only
    /// accessor, handing it to `ipc::drop_host`.
    pub(super) child: Option<Child>,
    /// Host stderr pipe; control-side only (`take_stderr`). RCU-published so
    /// no blocking primitive is involved.
    pub(super) stderr: ArcSwapOption<ChildStderr>,
    pub(super) mapping: Option<ShmMapping>,
    pub(super) events: Option<EventPair>,
    pub(super) shm_name: String,

    pub(super) last_latency_samples: AtomicUsize,
    pub(super) latency_changed: AtomicBool,
}

pub type SharedClapProcessor = Arc<ClapProcessor>;
