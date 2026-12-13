#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OfflineAutomationPoint {
    pub sample: usize,
    pub value: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum OfflineAutomationTarget {
    Volume,
    Balance,
    MidiCc {
        channel: u8,
        cc: u8,
    },
    #[cfg(all(unix, feature = "plugins"))]
    Lv2Parameter {
        instance_id: usize,
        index: u32,
        min: f32,
        max: f32,
    },
    #[cfg(feature = "plugins")]
    Vst3Parameter {
        instance_id: usize,
        param_id: u32,
    },
    #[cfg(all(target_os = "macos", feature = "plugins"))]
    AuParameter {
        instance_id: usize,
        param_index: u32,
    },
    #[cfg(feature = "plugins")]
    ClapParameter {
        instance_id: usize,
        param_id: u32,
        min: f64,
        max: f64,
    },
    MixOsc {
        addr: String,
        path: String,
    },
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct OfflineAutomationLane {
    pub target: OfflineAutomationTarget,
    #[serde(default)]
    pub visible: bool,
    pub points: Vec<OfflineAutomationPoint>,
}

impl OfflineAutomationLane {
    /// Linearly interpolates the lane value at `sample`, clamped to [0, 1].
    /// Returns `None` when the lane has no points.
    pub fn value_at(&self, sample: usize) -> Option<f32> {
        let points = &self.points;
        if points.is_empty() {
            return None;
        }
        if sample <= points[0].sample {
            return Some(points[0].value.clamp(0.0, 1.0));
        }
        let last = points.len().saturating_sub(1);
        if sample >= points[last].sample {
            return Some(points[last].value.clamp(0.0, 1.0));
        }
        for segment in points.windows(2) {
            let left = &segment[0];
            let right = &segment[1];
            if sample < left.sample || sample > right.sample {
                continue;
            }
            let span = right.sample.saturating_sub(left.sample).max(1) as f32;
            let t = (sample.saturating_sub(left.sample) as f32 / span).clamp(0.0, 1.0);
            return Some((left.value + (right.value - left.value) * t).clamp(0.0, 1.0));
        }
        None
    }
}
