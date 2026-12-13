#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MidiLearnBinding {
    pub device: Option<String>,
    pub channel: u8,
    pub cc: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrackMidiLearnTarget {
    Volume,
    Balance,
    Mute,
    Solo,
    Arm,
    InputMonitor,
    DiskMonitor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GlobalMidiLearnTarget {
    PlayPause,
    Stop,
    RecordToggle,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SessionMidiLearnTarget {
    Slot {
        track_name: String,
        scene_index: usize,
    },
    Scene(usize),
    StopTrack(String),
    StopAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionSlotState {
    Stopped,
    Queued,
    Playing,
    Stopping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchQuantization {
    None,
    Beat,
    Bar,
    TwoBars,
    FourBars,
    EightBars,
    Eighth,
    Sixteenth,
    ThirtySecond,
    SixtyFourth,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrackAutomationMode {
    #[default]
    Read,
    Touch,
    Latch,
    Write,
}

impl TrackAutomationMode {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Read => 0,
            Self::Touch => 1,
            Self::Latch => 2,
            Self::Write => 3,
        }
    }

    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Touch,
            2 => Self::Latch,
            3 => Self::Write,
            _ => Self::Read,
        }
    }
}

#[derive(Clone, Debug)]
pub enum SessionAction {
    LaunchClip {
        track_name: String,
        scene_index: usize,
        clip_id: String,
        launch_quantization: LaunchQuantization,
        loop_enabled: bool,
        loop_start_samples: usize,
        loop_end_samples: usize,
    },
    StopClip {
        track_name: String,
        scene_index: usize,
        launch_quantization: LaunchQuantization,
    },
    LaunchScene {
        scene_index: usize,
        launch_quantization: LaunchQuantization,
    },
    StopScene {
        scene_index: usize,
        launch_quantization: LaunchQuantization,
    },
    /// Queue a scene to launch when the longest currently playing clip
    /// finishes its current pass. When the current scene has no clips, it
    /// behaves as a clip whose length is `launch_quantization`.
    /// Queueing a different scene replaces the queue. Playing clips stop
    /// when the queued scene launches.
    QueueScene {
        scene_index: usize,
        launch_quantization: LaunchQuantization,
    },
    StopAllClips,
}
