#[cfg(feature = "plugins")]
use crate::kind::Kind;
use crate::state::TrackHandle;
use std::sync::Arc;
#[cfg(feature = "plugins")]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PluginGraphNode {
    TrackInput,
    TrackOutput,
    ClapPluginInstance(usize),
    Vst3PluginInstance(usize),
    #[cfg(unix)]
    Lv2PluginInstance(usize),
    #[cfg(target_os = "macos")]
    AuPluginInstance(usize),
}

#[cfg(feature = "plugins")]
#[derive(Clone, Debug, PartialEq)]
pub struct PluginGraphPlugin {
    pub node: PluginGraphNode,
    pub instance_id: usize,
    pub format: String,
    pub uri: String,
    pub plugin_id: String,
    pub name: String,
    pub main_audio_inputs: usize,
    pub main_audio_outputs: usize,
    pub audio_inputs: usize,
    pub audio_outputs: usize,
    pub midi_inputs: usize,
    pub midi_outputs: usize,
    pub state: Option<serde_json::Value>,
    pub bypassed: bool,
}

#[cfg(all(unix, feature = "plugins"))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Lv2StatePortValue {
    pub index: u32,
    pub value: f32,
}

#[cfg(all(unix, feature = "plugins"))]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Lv2StateProperty {
    pub key_uri: String,
    pub type_uri: String,
    pub flags: u32,
    pub value: Vec<u8>,
}

#[cfg(all(unix, feature = "plugins"))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Lv2PluginState {
    pub port_values: Vec<Lv2StatePortValue>,
    pub properties: Vec<Lv2StateProperty>,
}

#[cfg(all(unix, feature = "plugins"))]
#[derive(Clone, Debug, PartialEq)]
pub struct Lv2ControlPortInfo {
    pub index: u32,
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub value: f32,
}

#[cfg(feature = "plugins")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginGraphConnection {
    pub from_node: PluginGraphNode,
    pub from_port: usize,
    pub to_node: PluginGraphNode,
    pub to_port: usize,
    pub kind: Kind,
}

#[cfg(feature = "plugins")]
pub type PluginGraphSnapshot = (Vec<PluginGraphPlugin>, Vec<PluginGraphConnection>);

#[cfg(feature = "plugins")]
#[derive(Clone, Debug, Copy, PartialEq, Eq, Hash)]
pub enum PluginKind {
    Clap,
    Vst3,
    #[cfg(unix)]
    Lv2,
    #[cfg(target_os = "macos")]
    Au,
}

#[derive(Clone, Debug)]
pub enum ProcessTask {
    Track(TrackHandle),
    FolderInput(TrackHandle),
    FolderOutput(TrackHandle),
    #[cfg(feature = "plugins")]
    Plugin {
        track: TrackHandle,
        kind: PluginKind,
        index: usize,
    },
}

impl PartialEq for ProcessTask {
    fn eq(&self, other: &Self) -> bool {
        use ProcessTask::*;
        match (self, other) {
            (Track(a), Track(b))
            | (FolderInput(a), FolderInput(b))
            | (FolderOutput(a), FolderOutput(b)) => Arc::ptr_eq(a, b),
            #[cfg(feature = "plugins")]
            (
                Plugin {
                    track: a,
                    kind: ka,
                    index: ia,
                },
                Plugin {
                    track: b,
                    kind: kb,
                    index: ib,
                },
            ) => Arc::ptr_eq(a, b) && ka == kb && ia == ib,
            _ => false,
        }
    }
}

impl Eq for ProcessTask {}

impl std::hash::Hash for ProcessTask {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        use ProcessTask::*;
        match self {
            Track(t) | FolderInput(t) | FolderOutput(t) => {
                Arc::as_ptr(t).hash(state);
            }
            #[cfg(feature = "plugins")]
            Plugin { track, kind, index } => {
                Arc::as_ptr(track).hash(state);
                kind.hash(state);
                index.hash(state);
            }
        }
    }
}

#[cfg(feature = "plugins")]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Vst3GraphNode {
    TrackInput,
    TrackOutput,
    PluginInstance(usize),
}

#[cfg(feature = "plugins")]
#[derive(Clone, Debug)]
pub struct Vst3GraphPlugin {
    pub instance_id: usize,
    pub name: String,
    pub path: String,
    pub audio_inputs: usize,
    pub audio_outputs: usize,
    pub parameters: Vec<crate::vst3::port::ParameterInfo>,
}

#[cfg(feature = "plugins")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vst3GraphConnection {
    pub from_node: Vst3GraphNode,
    pub from_port: usize,
    pub to_node: Vst3GraphNode,
    pub to_port: usize,
    pub kind: Kind,
}
