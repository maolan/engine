use super::{Message, OfflineAutomationLane};
use std::sync::{Arc, atomic::AtomicBool};
#[derive(Clone, Debug)]
pub struct OfflineBounceWork {
    pub state: Arc<crate::state::StateSnapshot>,
    pub track_name: String,
    pub output_path: String,
    pub start_sample: usize,
    pub length_samples: usize,
    pub tempo_bpm: f64,
    pub tsig_num: u16,
    pub tsig_denom: u16,
    pub automation_lanes: Vec<OfflineAutomationLane>,
    pub cancel: Arc<AtomicBool>,
    pub apply_fader: bool,
}

/// One track's slice of a multi-stem offline bounce. The engine renders the
/// graph once and captures every stem's output per block, the way realtime
/// playback renders all tracks in a single pass. All conversion (sample-rate
/// conversion, bit depth, dither, limiter) is applied before samples are
/// persisted; each output is written directly in the requested format.
#[derive(Clone, Debug)]
pub struct OfflineBounceStem {
    pub track_name: String,
    /// First session-rate sample of the export window.
    pub start_sample: usize,
    /// Render window length in session-rate samples.
    pub length_samples: usize,
    /// Requested export sample rate (the engine resamples to it).
    pub sample_rate: u32,
    /// Master-limiter ceiling in dBTP applied per block before encoding.
    /// `None` when the caller applies limiting in a later sweep.
    pub limiter_ceiling: Option<f32>,
    pub automation_lanes: Vec<OfflineAutomationLane>,
    pub apply_fader: bool,
    pub outputs: Vec<OfflineStemOutput>,
}

/// One encoded output file of a stem.
#[derive(Clone, Debug)]
pub struct OfflineStemOutput {
    pub path: String,
    pub format: crate::wav_stream::AudioEncodeFormat,
    pub dither: crate::wav_stream::AudioDither,
}

/// Reserved `offline_bounce_jobs` key for the multi-stem bounce job. Not a
/// valid track name, so it can never collide with a per-track bounce.
pub const STEMS_BOUNCE_JOB_KEY: &str = "\0stems";
pub const MIXDOWN_BOUNCE_TRACK_KEY: &str = "\0mixdown";

#[derive(Clone, Debug)]
pub struct OfflineStemsBounceWork {
    pub state: Arc<crate::state::StateSnapshot>,
    pub stems: Vec<OfflineBounceStem>,
    pub mixdown_hw_out_ports: Option<Vec<usize>>,
    pub hw_outputs: Vec<Arc<crate::audio::io::AudioIO>>,
    pub tempo_bpm: f64,
    pub tsig_num: u16,
    pub tsig_denom: u16,
    pub cancel: Arc<AtomicBool>,
}

/// A bounce job deferred until no plan cycle is in flight; handed to its
/// reserved worker at a cycle boundary.
#[derive(Debug)]
pub enum PendingBounceWork {
    Track(OfflineBounceWork),
    Stems(OfflineStemsBounceWork),
}

impl PendingBounceWork {
    /// Key under which the job is registered in `offline_bounce_jobs`.
    pub fn job_key(&self) -> &str {
        match self {
            Self::Track(job) => &job.track_name,
            Self::Stems(_) => STEMS_BOUNCE_JOB_KEY,
        }
    }

    pub fn into_message(self) -> Message {
        match self {
            Self::Track(job) => Message::ProcessOfflineBounce(job),
            Self::Stems(job) => Message::ProcessOfflineStemsBounce(job),
        }
    }
}
