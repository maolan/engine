use super::JackGraphInfo;
#[cfg(all(unix, feature = "plugins"))]
use super::Lv2ControlPortInfo;
#[cfg(feature = "plugins")]
use super::{
    ConnectableConnection, PluginGraphConnection, PluginGraphPlugin, Vst3GraphConnection,
    Vst3GraphPlugin,
};
#[cfg(all(target_os = "macos", feature = "plugins"))]
use crate::au::AuPluginInfo;
#[cfg(feature = "plugins")]
use crate::clap::{ClapParameterInfo, ClapPluginInfo};
#[cfg(all(unix, feature = "plugins"))]
use crate::lv2::Lv2PluginInfo;
#[cfg(feature = "plugins")]
use crate::vst3::Vst3PluginInfo;
use std::sync::Arc;
/// Waveform snapshot of an unfinished audio take, collected off the audio thread.
#[derive(Clone, Debug)]
pub struct RecordingPeakPreview {
    pub track_name: String,
    pub start_sample: usize,
    pub length_samples: usize,
    pub peaks: Arc<Vec<Vec<[f32; 2]>>>,
}

/// Answers to `Request*`/`Get*` queries. Formerly `Action` variants echoed
/// in `Ok(...)`; now delivered as `Message::QueryReply`. The queries
/// themselves remain `Action` variants.
#[derive(Clone, Debug)]
pub enum QueryReply {
    RecordingPeaks(Vec<RecordingPeakPreview>),
    TrackList(Vec<String>),
    TransportState {
        sample: usize,
        tempo_bpm: f64,
        playing: bool,
        paused: bool,
        tsig_num: u16,
        tsig_denom: u16,
    },
    MeterSnapshot {
        hw_out_db: Arc<Vec<f32>>,
        track_meters: Arc<Vec<(String, Vec<f32>)>>,
    },
    #[cfg(feature = "plugins")]
    ClapPlugins(Vec<ClapPluginInfo>),
    #[cfg(feature = "plugins")]
    ClapPluginsUnavailable {
        error: String,
    },
    #[cfg(feature = "plugins")]
    Vst3Plugins(Vec<Vst3PluginInfo>),
    #[cfg(feature = "plugins")]
    Vst3PluginsUnavailable {
        error: String,
    },
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    AuPlugins(Vec<AuPluginInfo>),
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    AuPluginsUnavailable {
        error: String,
    },
    #[cfg(all(unix, feature = "plugins"))]
    Lv2Plugins(Vec<Lv2PluginInfo>),
    #[cfg(all(unix, feature = "plugins"))]
    Lv2PluginsUnavailable {
        error: String,
    },
    #[cfg(feature = "plugins")]
    TrackPluginGraph {
        track_name: String,
        plugins: Vec<PluginGraphPlugin>,
        connections: Vec<PluginGraphConnection>,
        connectable_connections: Vec<ConnectableConnection>,
    },
    #[cfg(feature = "plugins")]
    TrackVst3Graph {
        track_name: String,
        plugins: Vec<Vst3GraphPlugin>,
        connections: Vec<Vst3GraphConnection>,
    },
    #[cfg(feature = "plugins")]
    TrackClapParameters {
        track_name: String,
        instance_id: usize,
        parameters: Vec<ClapParameterInfo>,
    },
    #[cfg(feature = "plugins")]
    ClipClapParameters {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        parameters: Vec<ClapParameterInfo>,
    },
    #[cfg(feature = "plugins")]
    TrackVst3Parameters {
        track_name: String,
        instance_id: usize,
        parameters: Vec<crate::vst3::port::ParameterInfo>,
    },
    #[cfg(feature = "plugins")]
    ClipVst3Parameters {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        parameters: Vec<crate::vst3::port::ParameterInfo>,
    },
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    TrackAuParameters {
        track_name: String,
        instance_id: usize,
        parameters: Vec<crate::au::AuParamInfo>,
    },
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    ClipAuParameters {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        parameters: Vec<crate::au::AuParamInfo>,
    },
    #[cfg(all(unix, feature = "plugins"))]
    TrackLv2PluginControls {
        track_name: String,
        instance_id: usize,
        controls: Vec<Lv2ControlPortInfo>,
        instance_access_handle: Option<usize>,
    },
    #[cfg(all(unix, feature = "plugins"))]
    ClipLv2PluginControls {
        track_name: String,
        clip_idx: usize,
        instance_id: usize,
        controls: Vec<Lv2ControlPortInfo>,
        instance_access_handle: Option<usize>,
    },
    #[cfg(feature = "plugins")]
    TrackClapNoteNames {
        track_name: String,
        note_names: std::collections::HashMap<u8, String>,
    },
    #[cfg(all(unix, feature = "plugins"))]
    TrackLv2Midnam {
        track_name: String,
        note_names: std::collections::HashMap<u8, String>,
    },
    JackGraph(JackGraphInfo),
    SessionDiagnosticsReport {
        track_count: usize,
        frozen_track_count: usize,
        audio_clip_count: usize,
        midi_clip_count: usize,
        #[cfg(all(unix, feature = "plugins"))]
        lv2_instance_count: usize,
        #[cfg(feature = "plugins")]
        vst3_instance_count: usize,
        #[cfg(feature = "plugins")]
        clap_instance_count: usize,
        pending_requests: usize,
        workers_total: usize,
        workers_ready: usize,
        pending_hw_midi_events: usize,
        playing: bool,
        transport_running: bool,
        transport_sample: usize,
        tempo_bpm: f64,
        sample_rate_hz: usize,
        cycle_samples: usize,
    },
    MidiLearnMappingsReport {
        lines: Vec<String>,
    },
}
