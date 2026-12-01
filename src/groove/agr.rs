use super::{GrooveNote, GrooveTemplate};
use flate2::read::GzDecoder;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename = "Ableton")]
struct Ableton {
    #[serde(rename = "Groove")]
    groove: AgrGroove,
}

#[derive(Deserialize)]
struct AgrGroove {
    #[serde(rename = "Name")]
    name: Value<String>,
    #[serde(rename = "Clip")]
    clip: Clip,
    #[serde(rename = "QuantizationAmount", default)]
    quantization: Option<Value<f32>>,
    #[serde(rename = "TimingAmount", default)]
    timing: Option<Value<f32>>,
    #[serde(rename = "RandomAmount", default)]
    random: Option<Value<f32>>,
    #[serde(rename = "VelocityAmount", default)]
    velocity: Option<Value<f32>>,
}

#[derive(Deserialize)]
struct Clip {
    #[serde(rename = "Value")]
    value: ClipValue,
}

#[derive(Deserialize)]
struct ClipValue {
    #[serde(rename = "MidiClip")]
    midi_clip: MidiClip,
}

#[derive(Deserialize)]
struct MidiClip {
    #[serde(rename = "Loop")]
    loop_settings: Loop,
    #[serde(rename = "Grid")]
    grid: Grid,
    #[serde(rename = "Notes")]
    notes: Notes,
}

#[derive(Deserialize)]
struct Loop {
    #[serde(rename = "LoopEnd")]
    end: Value<f64>,
}

#[derive(Deserialize)]
struct Grid {
    #[serde(rename = "FixedDenominator")]
    fixed_denominator: Value<u32>,
}

#[derive(Deserialize)]
struct Notes {
    #[serde(rename = "KeyTracks")]
    key_tracks: KeyTracks,
}

#[derive(Deserialize)]
struct KeyTracks {
    #[serde(rename = "KeyTrack", default)]
    tracks: Vec<KeyTrack>,
}

#[derive(Deserialize)]
struct KeyTrack {
    #[serde(rename = "Notes")]
    notes: NoteList,
}

#[derive(Deserialize)]
struct NoteList {
    #[serde(rename = "MidiNoteEvent", default)]
    events: Vec<NoteEvent>,
}

#[derive(Deserialize)]
struct NoteEvent {
    #[serde(rename = "@Time")]
    time: f64,
    #[serde(rename = "@Velocity")]
    velocity: f32,
}

#[derive(Deserialize)]
struct Value<T> {
    #[serde(rename = "@Value")]
    value: T,
}

pub(super) struct ParsedAgr {
    pub template: GrooveTemplate,
    pub denominator: u32,
    pub quantize: f32,
    pub timing: f32,
    pub random: f32,
    pub velocity: f32,
}

pub(super) fn parse_with_settings(bytes: &[u8]) -> Result<ParsedAgr, String> {
    let file: Ableton = quick_xml::de::from_reader(std::io::BufReader::new(GzDecoder::new(bytes)))
        .map_err(|error| format!("Invalid Ableton groove file: {error}"))?;
    let groove = file.groove;
    let clip = groove.clip.value.midi_clip;
    let mut notes = clip
        .notes
        .key_tracks
        .tracks
        .into_iter()
        .flat_map(|track| track.notes.events)
        .map(|event| GrooveNote {
            time_beats: event.time,
            velocity: event.velocity,
        })
        .collect::<Vec<_>>();
    if notes.is_empty() {
        return Err("Ableton groove contains no MIDI notes".to_string());
    }
    if !clip.loop_settings.end.value.is_finite() || clip.loop_settings.end.value <= 0.0 {
        return Err("Ableton groove has an invalid clip length".to_string());
    }
    if notes.iter().any(|note| {
        !note.time_beats.is_finite() || !note.velocity.is_finite() || note.velocity < 0.0
    }) {
        return Err("Ableton groove contains an invalid note".to_string());
    }
    notes.sort_by(|left, right| left.time_beats.total_cmp(&right.time_beats));
    Ok(ParsedAgr {
        template: GrooveTemplate {
            name: groove.name.value,
            length_beats: clip.loop_settings.end.value,
            notes,
        },
        denominator: clip.grid.fixed_denominator.value,
        quantize: groove.quantization.map_or(0.0, |value| value.value),
        timing: groove.timing.map_or(100.0, |value| value.value),
        random: groove.random.map_or(0.0, |value| value.value),
        velocity: groove.velocity.map_or(0.0, |value| value.value),
    })
}

pub(super) fn parse(bytes: &[u8]) -> Result<GrooveTemplate, String> {
    parse_with_settings(bytes).map(|parsed| parsed.template)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn compressed(xml: &str) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(xml.as_bytes()).expect("compress AGR");
        encoder.finish().expect("finish AGR")
    }

    #[test]
    fn parses_groove_notes_and_saved_parameters() {
        let bytes = compressed(
            r#"<Ableton><Groove><Name Value="Pocket" /><Clip><Value><MidiClip>
            <Loop><LoopEnd Value="4" /></Loop><Grid><FixedDenominator Value="16" /></Grid>
            <Notes><KeyTracks><KeyTrack><Notes>
            <MidiNoteEvent Time="0.25" Velocity="90" />
            <MidiNoteEvent Time="0" Velocity="120" />
            </Notes></KeyTrack></KeyTracks></Notes></MidiClip></Value></Clip>
            <QuantizationAmount Value="10" /><TimingAmount Value="80" />
            <RandomAmount Value="5" /><VelocityAmount Value="-20" /></Groove></Ableton>"#,
        );
        let parsed = parse_with_settings(&bytes).expect("parse AGR");
        assert_eq!(parsed.template.name, "Pocket");
        assert_eq!(parsed.template.length_beats, 4.0);
        assert_eq!(parsed.denominator, 16);
        assert_eq!(parsed.quantize, 10.0);
        assert_eq!(parsed.timing, 80.0);
        assert_eq!(parsed.random, 5.0);
        assert_eq!(parsed.velocity, -20.0);
        assert_eq!(parsed.template.notes[0].time_beats, 0.0);
        assert_eq!(parsed.template.notes[0].velocity, 120.0);
        assert_eq!(parsed.template.notes[1].time_beats, 0.25);
    }

    #[test]
    fn rejects_groove_without_notes() {
        let bytes = compressed(
            r#"<Ableton><Groove><Name Value="Empty" /><Clip><Value><MidiClip>
            <Loop><LoopEnd Value="4" /></Loop><Grid><FixedDenominator Value="16" /></Grid>
            <Notes><KeyTracks /></Notes></MidiClip></Value></Clip></Groove></Ableton>"#,
        );
        assert!(parse(&bytes).is_err());
    }
}
