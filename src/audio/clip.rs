use crate::message::{DEFAULT_FADE_SAMPLES, PitchCorrectionPointData};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct AudioClipLayer {
    pub id: String,
    pub name: String,
    pub role: Option<String>,
    pub color: Option<u32>,
    pub kind: crate::message::AudioClipLayerKind,
    pub muted: bool,
    pub solo: bool,
    pub donor_point_indices: Vec<usize>,
    pub clip: AudioClip,
}

#[derive(Default, Clone, Debug)]
pub struct AudioClip {
    pub id: String,
    pub name: String,
    pub start: usize,
    pub end: usize,
    pub offset: usize,
    pub input_channel: usize,
    pub muted: bool,
    pub reversed: bool,
    pub groove: Option<crate::groove::GrooveSettings>,
    pub gain_db: f32,
    pub peaks_file: Option<String>,
    pub fade_enabled: bool,
    pub fade_in_samples: usize,
    pub fade_out_samples: usize,
    pub pitch_correction_preview_name: Option<String>,
    pub pitch_correction_source_name: Option<String>,
    pub pitch_correction_source_offset: Option<usize>,
    pub pitch_correction_source_length: Option<usize>,
    pub pitch_correction_points: Vec<PitchCorrectionPointData>,
    pub pitch_correction_frame_likeness: Option<f32>,
    pub pitch_correction_inertia_ms: Option<u16>,
    pub pitch_correction_formant_compensation: Option<bool>,
    pub plugin_graph_json: Option<Value>,
    pub grouped_clips: Vec<AudioClip>,
    pub layers: Vec<AudioClipLayer>,
    pub content_kind: crate::message::PitchContentKind,
    pub layer_manifest: Option<crate::message::LayeredClipManifest>,
}

impl AudioClip {
    pub fn new(name: String, start: usize, end: usize) -> Self {
        Self {
            id: String::new(),
            name,
            start,
            end,
            offset: 0,
            input_channel: 0,
            muted: false,
            reversed: false,
            groove: None,
            gain_db: 0.0,
            peaks_file: None,
            fade_enabled: true,
            fade_in_samples: DEFAULT_FADE_SAMPLES,
            fade_out_samples: DEFAULT_FADE_SAMPLES,
            pitch_correction_preview_name: None,
            pitch_correction_source_name: None,
            pitch_correction_source_offset: None,
            pitch_correction_source_length: None,
            pitch_correction_points: Vec::new(),
            pitch_correction_frame_likeness: None,
            pitch_correction_inertia_ms: None,
            pitch_correction_formant_compensation: None,
            plugin_graph_json: None,
            grouped_clips: Vec::new(),
            layers: Vec::new(),
            content_kind: crate::message::PitchContentKind::Instrument,
            layer_manifest: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AudioClip;

    #[test]
    fn new_audio_clip_uses_expected_defaults() {
        let clip = AudioClip::new("clip.wav".to_string(), 12, 96);

        assert_eq!(clip.name, "clip.wav");
        assert_eq!(clip.start, 12);
        assert_eq!(clip.end, 96);
        assert_eq!(clip.offset, 0);
        assert_eq!(clip.input_channel, 0);
        assert!(!clip.muted);
        assert!(!clip.reversed);
        assert_eq!(clip.peaks_file, None);
        assert!(clip.fade_enabled);
        assert_eq!(clip.fade_in_samples, crate::message::DEFAULT_FADE_SAMPLES);
        assert_eq!(clip.fade_out_samples, crate::message::DEFAULT_FADE_SAMPLES);
        assert!(clip.pitch_correction_preview_name.is_none());
        assert!(clip.pitch_correction_source_name.is_none());
        assert!(clip.pitch_correction_points.is_empty());
        assert!(clip.plugin_graph_json.is_none());
        assert!(clip.grouped_clips.is_empty());
        assert!(clip.layers.is_empty());
        assert_eq!(
            clip.content_kind,
            crate::message::PitchContentKind::Instrument
        );
        assert!(clip.layer_manifest.is_none());
    }
}
