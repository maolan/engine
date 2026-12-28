use super::*;

pub(super) fn parse_tempo_map(json: &str) -> Result<Action, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("Invalid tempo map JSON: {e}"))?;
    let tempo_points = value
        .get("tempo_points")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    Some(TempoPoint {
                        sample: p.get("sample")?.as_u64()? as usize,
                        bpm: p.get("bpm")?.as_f64()?,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let time_signature_points = value
        .get("time_signature_points")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    Some(TimeSignaturePoint {
                        sample: p.get("sample")?.as_u64()? as usize,
                        numerator: p.get("numerator")?.as_u64()? as u16,
                        denominator: p.get("denominator")?.as_u64()? as u16,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(Action::SetTempoMap {
        tempo_points,
        time_signature_points,
    })
}

pub(super) fn parse_add_clip(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let name = args.next_string()?;
    let start = args.next_int()? as usize;
    let length = args.next_int()? as usize;
    let offset = args.next_int()? as usize;
    let input_channel = args.next_int()? as usize;
    let muted = args.next_bool()?;
    let fade_enabled = args.next_bool()?;
    let fade_in_samples = args.next_int()? as usize;
    let fade_out_samples = args.next_int()? as usize;
    let kind = parse_kind(&args.next_string()?)?;
    let source_name = args.next_string().ok().filter(|s| !s.is_empty());
    let preview_name = args.next_string().ok().filter(|s| !s.is_empty());
    Ok(Action::AddClip {
        clip_id: String::new(),
        name,
        track_name,
        start,
        length,
        offset,
        input_channel,
        muted,
        reversed: false,
        groove: None,
        gain_db: 0.0,
        peaks_file: None,
        kind,
        fade_enabled,
        fade_in_samples,
        fade_out_samples,
        source_name,
        source_offset: None,
        source_length: None,
        preview_name,
        pitch_correction_points: Vec::new(),
        pitch_correction_frame_likeness: None,
        pitch_correction_inertia_ms: None,
        pitch_correction_formant_compensation: None,
        pitch_correction_detector: Default::default(),
        pitch_correction_mode: Default::default(),
        #[cfg(feature = "plugins")]
        plugin_graph_json: None,
    })
}

pub(super) fn parse_int_list(value: &str) -> Result<Vec<usize>, String> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|s| {
            s.trim()
                .parse()
                .map_err(|_| format!("Invalid integer: {s}"))
        })
        .collect()
}

pub(super) fn parse_json(json: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(json).map_err(|e| format!("Invalid JSON: {e}"))
}

pub(super) fn parse_audio_clip_data(json: &str) -> Result<AudioClipData, String> {
    serde_json::from_str(json).map_err(|e| format!("Invalid audio clip JSON: {e}"))
}

pub(super) fn parse_midi_clip_data(json: &str) -> Result<MidiClipData, String> {
    serde_json::from_str(json).map_err(|e| format!("Invalid MIDI clip JSON: {e}"))
}

pub(super) fn parse_clip_pitch_correction(mut args: OscArgs<'_>) -> Result<Action, String> {
    let track_name = args.next_string()?;
    let clip_index = args.next_int()? as usize;
    let json = args.next_string()?;
    if json.is_empty() {
        return Ok(Action::SetClipPitchCorrection {
            layer_id: None,
            track_name,
            clip_index,
            preview_name: None,
            source_name: None,
            source_offset: None,
            source_length: None,
            pitch_correction_points: Vec::new(),
            pitch_correction_frame_likeness: None,
            pitch_correction_inertia_ms: None,
            pitch_correction_formant_compensation: None,
        });
    }
    let value: serde_json::Value = parse_json(&json)?;
    let preview_name = value
        .get("preview_name")
        .and_then(|v| v.as_str())
        .map(String::from);
    let source_name = value
        .get("source_name")
        .and_then(|v| v.as_str())
        .map(String::from);
    let source_offset = value
        .get("source_offset")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize);
    let source_length = value
        .get("source_length")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize);
    let pitch_correction_frame_likeness = value
        .get("frame_likeness")
        .and_then(|v| v.as_f64())
        .map(|v| v as f32);
    let pitch_correction_inertia_ms = value
        .get("inertia_ms")
        .and_then(|v| v.as_u64())
        .map(|v| v as u16);
    let pitch_correction_formant_compensation =
        value.get("formant_compensation").and_then(|v| v.as_bool());
    let pitch_correction_points = value
        .get("points")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    Some(PitchCorrectionPointData {
                        note_id: p.get("note_id").and_then(|value| value.as_u64()),
                        start_sample: p.get("start_sample")?.as_u64()? as usize,
                        length_samples: p.get("length_samples")?.as_u64()? as usize,
                        detected_midi_pitch: p.get("detected_midi_pitch")?.as_f64()? as f32,
                        target_midi_pitch: p.get("target_midi_pitch")?.as_f64()? as f32,
                        clarity: p.get("clarity")?.as_f64()? as f32,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(Action::SetClipPitchCorrection {
        layer_id: None,
        track_name,
        clip_index,
        preview_name,
        source_name,
        source_offset,
        source_length,
        pitch_correction_points,
        pitch_correction_frame_likeness,
        pitch_correction_inertia_ms,
        pitch_correction_formant_compensation,
    })
}
