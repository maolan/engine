//! Windows ASIO backend on top of the pure-Rust `maolan-asio` host crate.
//!
//! Callback-driven like CoreAudio: the engine's cycle is paced by the ASIO
//! buffer-switch callback consuming interleaved f32 periods from bounded
//! rtrb SPSC rings (backpressure mirrors `wasapi::HwDriver`). The producer
//! half of the output ring lives in this driver; the consumer half lives in
//! the ASIO callback. For input the halves are swapped. Tiny mutex+condvar
//! gates cover wake/backpressure signalling only; sample data itself is
//! moved through the lock-free rings.
//!
//! # Threading model (imposed by COM)
//!
//! ASIO drivers are in-process COM servers initialized in a
//! single-threaded apartment, and the `maolan_asio::Driver`/`Stream` are
//! bound to the thread that created them (most drivers additionally require
//! every vtable call on that thread). The engine's HwWorkerDriver, by
//! contrast, shuttles the driver across worker threads for every cycle. To
//! reconcile the two, a dedicated `maolan-asio` thread owns the COM guard,
//! the opened driver, and the stream for the driver's whole lifetime:
//!
//! 1. The constructor spawns that thread and blocks on an open report.
//! 2. The thread initializes COM, opens the driver selected by the device
//!    string (`asio:<driver name>`), creates the SPSC rings, installs the
//!    buffer-switch callback (which only ever touches the rings), starts
//!    the stream, and ships the ring halves back in the report.
//!    Device opening waits for the first callback before reporting readiness.
//! 3. `run_cycle` (on whatever worker thread the engine assigns) drains the
//!    input ring and fills the output ring — no COM, no driver pointers,
//!    so the struct is naturally `Send`.
//! 4. The thread then polls `Stream::take_events()` (OVERLOAD -> xrun
//!    counter; reset/resync/size/rate changes are logged) until `close_fds`
//!    orders a shutdown, at which point the stream is stopped and disposed
//!    and COM is uninitialized, all on the owning thread.
//!
//! # One stream per process
//!
//! The ASIO callback table has no user-data pointer, so `maolan-asio`
//! allows only one stream per process. The engine opens exactly one audio
//! device, which keeps the backend within that limit; opening a second
//! ASIO device fails with `StreamError::Busy` while the first is alive.
//!
//! # Real-time rules (the buffer-switch callback must never block)
//!
//! The callback runs on the driver's own real-time thread; blocking it for
//! roughly a buffer period or more stalls drivers like ASIO4ALL, which then
//! manifests as the producer-side "Timed out waiting for ASIO buffer
//! switch" watchdog. Guarantees:
//!
//! - Output: pops under the gate mutex (held only across ring pops and the
//!   copy into the driver's buffers) and, when starved while playing, waits
//!   on the condvar for at most [`STARVED_GRACE`] — never a full period.
//! - Input: pushes lock-free; when the ring cannot hold a whole switch,
//!   the oldest complete frames are dropped in ONE bounded mutex
//!   acquisition (newest data wins, frame alignment preserved). There is
//!   no per-sample locking and no retry loop.
//! - No allocation in steady state (the scratch Vecs are pre-reserved).
//! - `run_cycle` never holds the input consumer mutex across an allocation
//!   (it drains into a reusable scratch) and never blocks while holding
//!   either mutex; `queue_output_period`'s condvar wait releases the gate,
//!   so the callback's and the producer's waits stay mutually exclusive
//!   (empty ring vs. full ring) with no lost wakeup.
//!
//! # Requested vs. negotiated sizing
//!
//! The rings and scratch buffers are created before `Driver::stream` and
//! are therefore sized from the *requested* period, while the callback
//! paces by the *negotiated* `ctx.frames()`. Every `frames`-dependent
//! consumer (`run_cycle`, `output_period`, the port surface) uses
//! `period_frames` from the open report, i.e. the negotiated size, so a
//! negotiation that comes out smaller than requested (e.g. ASIO4ALL
//! clamping 4096 to its 2048 maximum) is fully consistent — the rings are
//! merely over-capacious. A negotiation that comes out *larger* than
//! requested (only possible with a stepped buffer-size granularity) can
//! need more than one switch per engine cycle when `nperiods == 1`; it
//! still cannot deadlock (the callback drains the ring every switch), but
//! `nperiods >= 2` (the engine default) should be preferred.
//!
//! # Limitations
//!
//! - Control panel: `Driver::control_panel()` is not wired to a UI action
//!   yet (most drivers also require a valid HWND at `init`, which
//!   `maolan-asio` does not pass).
//! - Reset requests (`kAsioResetRequest`) are logged but not acted on; the
//!   engine keeps streaming with the negotiated parameters.
//! - ASIO is inherently exclusive: the `exclusive` HwOptions flag has no
//!   meaning here and is ignored.
//! - Latency reporting uses the driver's `getLatencies()` values plus the
//!   user-supplied `hw_opts` offsets; run `maolan-calibrate` to correct
//!   the residual per-driver difference.

use super::*;

pub(crate) const ASIO_PREFIX: &str = "asio:";

/// Poll interval for `Stream::take_events()` on the ASIO owner thread.
pub(super) const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Driver startup can take substantially longer than a running buffer switch:
/// ASIO4ALL on USB hardware takes over a second at large periods. Do not start
/// the steady-state watchdog or calibration until callbacks actually arrive.
pub(super) const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the buffer-switch callback may block waiting for engine data
/// while the transport is playing, before falling back to silence.
///
/// Keep this independent of period size so a starved engine does not hold
/// the driver's callback thread for an entire audio period.
pub(super) const STARVED_GRACE: Duration = Duration::from_millis(4);

pub(super) struct OutputGate {
    pub(super) stopped: bool,
    pub(super) started: bool,
}

pub(super) struct OutputShared {
    pub(super) gate: Mutex<OutputGate>,
    pub(super) condvar: Condvar,
    pub(super) playing: AtomicBool,
    pub(super) xruns: AtomicUsize,
    pub(super) idle_timeout: Duration,
}

pub(super) struct InputShared {
    pub(super) consumer: Mutex<Consumer<f32>>,
    pub(super) channels: usize,
    /// Full-period drops caused by input overflow (oldest frames dropped).
    pub(super) overflow_drops: AtomicUsize,
    pub(super) xruns: AtomicUsize,
}

pub(super) enum ControlMsg {
    Shutdown,
}

/// Opened-stream facts and the engine-side ring halves, reported back from
/// the ASIO owner thread once the stream is running.
pub(super) struct OpenReport {
    pub(super) output_producer: Producer<f32>,
    pub(super) output_shared: Arc<OutputShared>,
    pub(super) input_shared: Option<Arc<InputShared>>,
    pub(super) sample_rate: usize,
    pub(super) period_frames: usize,
    pub(super) input_channels: usize,
    pub(super) output_channels: usize,
    pub(super) input_latency_frames: usize,
    pub(super) output_latency_frames: usize,
}

/// Stream parameters handed to the ASIO owner thread.
pub(super) struct StreamParams {
    pub(super) requested_rate: f64,
    pub(super) requested_period: usize,
    pub(super) nperiods: usize,
    pub(super) min_inputs: usize,
    pub(super) min_outputs: usize,
}

/// Number of channels to open on one stream direction, mirroring the ALSA
/// convention for `HwOptions`: an explicit request wins (capped by what the
/// device exposes); zero opens the stereo default, capped by the device.
pub(super) fn choose_channels(device_channels: usize, requested: usize) -> usize {
    if requested > 0 {
        return requested.min(device_channels);
    }
    device_channels.min(2)
}

pub(super) fn strip_asio_prefix(device: &str) -> &str {
    device.strip_prefix(ASIO_PREFIX).unwrap_or(device).trim()
}

/// Resolve a user-supplied driver name (already prefix-stripped) to an
/// installed ASIO driver: exact name match first, then substring.
pub(super) fn resolve_driver_info(requested: &str) -> Result<maolan_asio::DriverInfo, String> {
    let drivers =
        maolan_asio::drivers().map_err(|e| format!("Failed to enumerate ASIO drivers: {e}"))?;
    if requested.is_empty() || requested.eq_ignore_ascii_case("default") {
        return drivers
            .into_iter()
            .next()
            .ok_or_else(|| "No ASIO drivers installed".to_string());
    }
    let requested_lc = requested.to_lowercase();
    let mut fuzzy = None;
    for info in drivers {
        if info.name.eq_ignore_ascii_case(requested) {
            return Ok(info);
        }
        if fuzzy.is_none() && info.name.to_lowercase().contains(&requested_lc) {
            fuzzy = Some(info);
        }
    }
    fuzzy.ok_or_else(|| format!("No matching ASIO driver for '{requested}'"))
}

/// Public ASIO driver descriptor for device listings.
pub struct AsioDeviceDescriptor {
    /// Engine device id: `asio:<driver name>`.
    pub id: String,
    /// Human-readable label (`DriverInfo` display: name plus description).
    pub label: String,
}

/// Enumerate installed ASIO drivers as engine device ids. Empty on any
/// failure (including non-Windows hosts, where the registry list is empty).
pub fn discover_asio_audio_devices() -> Vec<AsioDeviceDescriptor> {
    maolan_asio::drivers()
        .map(|drivers| {
            drivers
                .into_iter()
                .map(|info| AsioDeviceDescriptor {
                    id: format!("{ASIO_PREFIX}{}", info.name),
                    label: info.to_string(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether a device string selects the ASIO backend.
pub(crate) fn is_asio_device_id(device: &str) -> bool {
    device.starts_with(ASIO_PREFIX)
}

/// How long `queue_output_period` waits for the buffer-switch callback to
/// drain the ring before declaring the device stalled: at least two
/// negotiated periods (a healthy driver consumes one period per switch),
/// with a 500 ms floor. This wait is a dead-driver detector, not a pacing
/// mechanism — a live driver under load (debug build, engine hiccup) can
/// pause for tens of milliseconds per cycle, so the floor must comfortably
/// outlast worst-case scheduling stalls.
pub(super) fn queue_wait_timeout(period_frames: usize, sample_rate: usize) -> Duration {
    let period_ms = (period_frames as u64).saturating_mul(1_000) / sample_rate.max(1) as u64;
    Duration::from_millis((period_ms.max(1) * 2).max(500))
}

/// Wait on a predicate protected by the callback's gate so a first switch
/// arriving before this wait cannot be missed. This runs only on the owner
/// thread; the callback never waits for startup acknowledgement.
pub(super) fn wait_for_stream_start(
    shared: &OutputShared,
    timeout: Duration,
) -> Result<(), String> {
    let gate = shared
        .gate
        .lock()
        .map_err(|_| "ASIO output gate poisoned".to_string())?;
    let (gate, _) = shared
        .condvar
        .wait_timeout_while(gate, timeout, |gate| !gate.started)
        .map_err(|_| "ASIO output gate poisoned".to_string())?;
    if !gate.started {
        return Err("Timed out waiting for ASIO stream startup (no buffer switch)".to_string());
    }
    Ok(())
}
