use super::{Action, Event, HwMidiEvent, OfflineBounceWork, OfflineStemsBounceWork, QueryReply};
use std::{net::SocketAddr, sync::Arc};
use tokio::sync::mpsc::Sender;
#[derive(Clone, Debug)]
pub enum Message {
    Ready(usize),
    TracksFinished,

    /// Dispatch a render-plan node to a worker (Phase 2, see `LOCKLESS.md`).
    NodeJob(crate::executor::NodeJob),
    /// A worker completed a plan node. Stale `epoch`s are dropped.
    NodeDone {
        worker_id: usize,
        epoch: u64,
        node: u32,
        parameter_updates: Vec<Action>,
        latency_changed: bool,
    },
    ProcessOfflineBounce(OfflineBounceWork),
    ProcessOfflineStemsBounce(OfflineStemsBounceWork),
    Channel(Sender<Self>),
    /// Unsolicited state report / event broadcast to clients.
    Event(Event),
    /// Answer to a `Request*`/`Get*` query, delivered to clients.
    QueryReply(QueryReply),

    Request(Action),
    OscRequest {
        action: Action,
        reply_to: SocketAddr,
    },
    Response(Result<Action, String>),
    HWMidiEvents(Vec<HwMidiEvent>),
    TimedMidiInput(std::time::Instant, Vec<HwMidiEvent>),
    HWMidiOutEvents(Vec<HwMidiEvent>),
    ClearHWMidiOutEvents,
    StartAudioPreview {
        samples: Arc<Vec<f32>>,
        channels: usize,
        start_sample: usize,
    },
    StopAudioPreview,
    HWSetPlaying(bool),
    /// Zero-fill every device-side output buffer (mapped DMA ring +
    /// userspace buffers) so a stopped transport outputs silence by
    /// construction. Playback DMA keeps running; the ring holds/writes
    /// zeros.
    HWZeroFillBuffers,
    HWSetOutputGainBalance {
        gain: f32,
        balance: f32,
    },
    HWOpenMidiInputDevice(String),
    HWOpenMidiOutputDevice(String),
    HWCloseMidiDevices,
    HWFinished,
    OfflineBounceFinished {
        result: Result<Action, String>,
    },
}
