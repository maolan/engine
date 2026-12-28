#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PitchCorrectionPointData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<u64>,
    pub start_sample: usize,
    pub length_samples: usize,
    pub detected_midi_pitch: f32,
    pub target_midi_pitch: f32,
    pub clarity: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TempoPoint {
    pub sample: usize,
    pub bpm: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimeSignaturePoint {
    pub sample: usize,
    pub numerator: u16,
    pub denominator: u16,
}

/// Which pitch detector produced the clip's correction points. Only carried
/// through clip data so the GUI's detector choice survives engine
/// round-trips; the engine itself does not run detection.
#[derive(
    Clone, Copy, Debug, Default, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum PitchCorrectionDetector {
    #[default]
    Classic,
    Neural,
    BasicPitch,
    Vespa,
}

/// How pitch-corrected audio is produced for a clip. `Shift` pitch-shifts
/// the original recording (live in the engine or offline preview via
/// timestretch); `Resynth` re-synthesizes the clip offline through a neural
/// vocoder and always renders a preview.
#[derive(
    Clone, Copy, Debug, Default, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum PitchCorrectionMode {
    #[default]
    Shift,
    Resynth,
}

/// Default fade-in/fade-out length, in samples, applied to a newly created
/// audio clip (matches Ardour).
pub const DEFAULT_FADE_SAMPLES: usize = 64;

/// Enforces the minimum fade length: when `fade_enabled` is true, the returned
/// length is at least [`DEFAULT_FADE_SAMPLES`]. Disabled fades keep their
/// stored length untouched.
pub fn clamp_fade_samples(fade_enabled: bool, samples: usize) -> usize {
    if fade_enabled {
        samples.max(DEFAULT_FADE_SAMPLES)
    } else {
        samples
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PitchContentKind {
    Vocal,
    #[default]
    Instrument,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct LayeredModelVersion {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct LayeredClipManifest {
    pub models: Vec<LayeredModelVersion>,
    pub weight_license: String,
    #[serde(default)]
    pub source_offset: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AudioClipLayerKind {
    #[default]
    Separated,
    Harmony {
        source_layer_id: String,
    },
    Residual,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct AudioClipLayerData {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub color: Option<u32>,
    #[serde(default)]
    pub kind: AudioClipLayerKind,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub donor_point_indices: Vec<usize>,
    pub clip: AudioClipData,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct AudioClipData {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub start: usize,
    pub length: usize,
    pub offset: usize,
    pub input_channel: usize,
    pub muted: bool,
    #[serde(default)]
    pub reversed: bool,
    #[serde(default)]
    pub groove: Option<crate::groove::GrooveSettings>,
    #[serde(default)]
    pub gain_db: f32,
    pub peaks_file: Option<String>,
    pub fade_enabled: bool,
    pub fade_in_samples: usize,
    pub fade_out_samples: usize,
    pub preview_name: Option<String>,
    pub source_name: Option<String>,
    pub source_offset: Option<usize>,
    pub source_length: Option<usize>,
    pub pitch_correction_points: Vec<PitchCorrectionPointData>,
    pub pitch_correction_frame_likeness: Option<f32>,
    pub pitch_correction_inertia_ms: Option<u16>,
    pub pitch_correction_formant_compensation: Option<bool>,
    #[serde(default)]
    pub pitch_correction_detector: PitchCorrectionDetector,
    #[serde(default)]
    pub pitch_correction_mode: PitchCorrectionMode,
    #[cfg(feature = "plugins")]
    pub plugin_graph_json: Option<serde_json::Value>,
    pub grouped_clips: Vec<AudioClipData>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<AudioClipLayerData>,
    #[serde(default)]
    pub content_kind: PitchContentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_manifest: Option<LayeredClipManifest>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct MidiClipData {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub start: usize,
    pub length: usize,
    pub offset: usize,
    pub input_channel: usize,
    pub muted: bool,
    #[serde(default)]
    pub reversed: bool,
    #[serde(default)]
    pub groove: Option<crate::groove::GrooveSettings>,
    pub grouped_clips: Vec<MidiClipData>,
}

/// Generates a new unique clip identifier.
pub fn generate_clip_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Clone, Debug)]
pub struct ClipMoveFrom {
    pub track_name: String,
    pub clip_index: usize,
}

#[derive(Clone, Debug)]
pub struct ClipMoveTo {
    pub track_name: String,
    pub sample_offset: usize,
    pub input_channel: usize,
}
#[cfg(test)]
mod tests {
    use super::{
        AudioClipData, DEFAULT_FADE_SAMPLES, MidiClipData, PitchCorrectionPointData,
        clamp_fade_samples,
    };
    use serde_json::json;

    #[test]
    fn audio_clip_data_serde_round_trips_nested_groups() {
        let clip = AudioClipData {
            id: String::new(),
            name: "group.wav".to_string(),
            start: 12,
            length: 96,
            offset: 3,
            input_channel: 1,
            muted: true,
            reversed: false,
            groove: None,
            gain_db: 0.0,
            peaks_file: Some("peaks/group.json".to_string()),
            fade_enabled: false,
            fade_in_samples: 10,
            fade_out_samples: 20,
            preview_name: Some("preview.wav".to_string()),
            source_name: Some("source.wav".to_string()),
            source_offset: Some(4),
            source_length: Some(88),
            pitch_correction_points: vec![PitchCorrectionPointData {
                note_id: None,
                start_sample: 7,
                length_samples: 11,
                detected_midi_pitch: 60.1,
                target_midi_pitch: 61.2,
                clarity: 0.8,
            }],
            pitch_correction_frame_likeness: Some(0.5),
            pitch_correction_inertia_ms: Some(123),
            pitch_correction_formant_compensation: Some(false),
            pitch_correction_detector: super::PitchCorrectionDetector::Neural,
            pitch_correction_mode: super::PitchCorrectionMode::Resynth,
            #[cfg(feature = "plugins")]
            plugin_graph_json: Some(json!({"plugins":[],"connections":[{"kind":"Audio"}]})),
            grouped_clips: vec![AudioClipData {
                name: "child.wav".to_string(),
                start: 0,
                length: 48,
                ..AudioClipData::default()
            }],
            content_kind: super::PitchContentKind::Vocal,
            layer_manifest: Some(super::LayeredClipManifest {
                models: vec![
                    super::LayeredModelVersion {
                        name: "vespa".to_string(),
                        version: "0.1".to_string(),
                    },
                    super::LayeredModelVersion {
                        name: "m0tet".to_string(),
                        version: "0.1".to_string(),
                    },
                ],
                weight_license: "CC BY-NC 4.0".to_string(),
                source_offset: 0,
            }),
            layers: vec![super::AudioClipLayerData {
                id: "alto-harmony-1".to_string(),
                name: "Alto Harmony 1".to_string(),
                role: Some("Alto".to_string()),
                color: Some(0x80_ff_00),
                kind: super::AudioClipLayerKind::Harmony {
                    source_layer_id: "alto".to_string(),
                },
                muted: false,
                solo: true,
                donor_point_indices: vec![0],
                clip: AudioClipData {
                    name: "alto-harmony.wav".to_string(),
                    start: 0,
                    length: 48,
                    ..AudioClipData::default()
                },
            }],
        };

        let value = serde_json::to_value(&clip).expect("serialize");
        let restored: AudioClipData = serde_json::from_value(value).expect("deserialize");

        assert_eq!(restored.name, clip.name);
        assert_eq!(restored.preview_name, clip.preview_name);
        assert_eq!(restored.source_name, clip.source_name);
        #[cfg(feature = "plugins")]
        assert_eq!(restored.plugin_graph_json, clip.plugin_graph_json);
        assert_eq!(restored.grouped_clips.len(), 1);
        assert_eq!(restored.grouped_clips[0].name, "child.wav");
        assert_eq!(restored.layers.len(), 1);
        assert_eq!(restored.layers[0].name, "Alto Harmony 1");
        assert_eq!(restored.layers[0].clip.name, "alto-harmony.wav");
        assert_eq!(
            restored.layers[0].kind,
            super::AudioClipLayerKind::Harmony {
                source_layer_id: "alto".to_string(),
            }
        );
        assert!(restored.layers[0].solo);
        assert_eq!(restored.content_kind, super::PitchContentKind::Vocal);
        assert_eq!(restored.layer_manifest.as_ref().unwrap().models.len(), 2);
        assert_eq!(restored.pitch_correction_points[0].target_midi_pitch, 61.2);
    }

    #[test]
    fn midi_clip_data_serde_round_trips_nested_groups() {
        let clip = MidiClipData {
            id: String::new(),
            name: "group.mid".to_string(),
            start: 5,
            length: 64,
            offset: 2,
            input_channel: 3,
            muted: true,
            reversed: false,
            groove: None,
            grouped_clips: vec![MidiClipData {
                name: "child.mid".to_string(),
                start: 0,
                length: 32,
                ..MidiClipData::default()
            }],
        };

        let value = serde_json::to_value(&clip).expect("serialize");
        let restored: MidiClipData = serde_json::from_value(value).expect("deserialize");

        assert_eq!(restored.name, clip.name);
        assert_eq!(restored.grouped_clips.len(), 1);
        assert_eq!(restored.grouped_clips[0].name, "child.mid");
    }

    #[test]
    fn pitch_correction_point_data_serde_round_trips() {
        let point = PitchCorrectionPointData {
            note_id: None,
            start_sample: 10,
            length_samples: 20,
            detected_midi_pitch: 57.5,
            target_midi_pitch: 58.0,
            clarity: 0.9,
        };

        let value = serde_json::to_value(&point).expect("serialize");
        let restored: PitchCorrectionPointData =
            serde_json::from_value(value).expect("deserialize");

        assert_eq!(restored.start_sample, 10);
        assert_eq!(restored.length_samples, 20);
        assert_eq!(restored.detected_midi_pitch, 57.5);
        assert_eq!(restored.target_midi_pitch, 58.0);
        assert_eq!(restored.clarity, 0.9);
    }

    #[test]
    fn audio_clip_data_deserializes_with_omitted_optional_fields() {
        let restored: AudioClipData = serde_json::from_value(json!({
            "name": "clip.wav",
            "start": 1,
            "length": 2,
            "offset": 3,
            "input_channel": 0,
            "muted": false,
            "fade_enabled": true,
            "fade_in_samples": 240,
            "fade_out_samples": 240,
            "pitch_correction_points": [],
            "grouped_clips": []
        }))
        .expect("deserialize");

        assert_eq!(restored.name, "clip.wav");
        assert!(restored.peaks_file.is_none());
        assert!(restored.preview_name.is_none());
        assert!(restored.source_name.is_none());
        assert!(restored.source_offset.is_none());
        assert!(restored.source_length.is_none());
        assert!(restored.pitch_correction_points.is_empty());
        assert!(restored.layers.is_empty());
        assert!(restored.layer_manifest.is_none());
        #[cfg(feature = "plugins")]
        assert!(restored.plugin_graph_json.is_none());
    }

    #[test]
    fn clamp_fade_samples_enforces_minimum_only_when_enabled() {
        assert_eq!(
            clamp_fade_samples(true, 10),
            DEFAULT_FADE_SAMPLES,
            "enabled fades shorter than the minimum are raised"
        );
        assert_eq!(
            clamp_fade_samples(true, DEFAULT_FADE_SAMPLES),
            DEFAULT_FADE_SAMPLES,
            "the minimum itself is preserved"
        );
        assert_eq!(
            clamp_fade_samples(true, 960),
            960,
            "longer enabled fades are untouched"
        );
        assert_eq!(
            clamp_fade_samples(false, 10),
            10,
            "disabled fades keep their stored length"
        );
        assert_eq!(clamp_fade_samples(false, 0), 0);
    }
}
