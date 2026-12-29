use serde::{Deserialize, Serialize};

mod agr;
mod anchored;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GrooveNote {
    pub time_beats: f64,
    pub velocity: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GrooveTemplate {
    pub name: String,
    pub length_beats: f64,
    pub notes: Vec<GrooveNote>,
}

impl GrooveTemplate {
    pub fn from_agr_bytes(bytes: &[u8]) -> Result<Self, String> {
        agr::parse(bytes)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GrooveBase {
    Eighth,
    #[default]
    Sixteenth,
    ThirtySecond,
}

impl std::fmt::Display for GrooveBase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Eighth => "1/8",
            Self::Sixteenth => "1/16",
            Self::ThirtySecond => "1/32",
        })
    }
}

impl GrooveBase {
    pub const ALL: [Self; 3] = [Self::Eighth, Self::Sixteenth, Self::ThirtySecond];

    pub fn divisions_per_beat(self) -> f64 {
        match self {
            Self::Eighth => 2.0,
            Self::Sixteenth => 4.0,
            Self::ThirtySecond => 8.0,
        }
    }

    pub fn grid_samples(self, sample_rate: f64, bpm: f64) -> f64 {
        sample_rate * 60.0 / bpm.max(1.0) / self.divisions_per_beat()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GrooveSettings {
    pub base: GrooveBase,
    pub template: Option<Box<GrooveTemplate>>,
    pub quantize: f32,
    pub timing: f32,
    pub random: f32,
    pub velocity: f32,
}

impl Default for GrooveSettings {
    fn default() -> Self {
        Self {
            base: GrooveBase::Sixteenth,
            template: None,
            quantize: 0.0,
            timing: 100.0,
            random: 0.0,
            velocity: 0.0,
        }
    }
}

impl GrooveSettings {
    pub fn from_agr_bytes(bytes: &[u8]) -> Result<Self, String> {
        let parsed = agr::parse_with_settings(bytes)?;
        let base = match parsed.denominator {
            8 => GrooveBase::Eighth,
            16 => GrooveBase::Sixteenth,
            32 => GrooveBase::ThirtySecond,
            denominator => {
                return Err(format!(
                    "Unsupported Ableton groove grid denominator: {denominator}"
                ));
            }
        };
        Ok(Self {
            base,
            template: Some(Box::new(parsed.template)),
            quantize: parsed.quantize,
            timing: parsed.timing,
            random: parsed.random,
            velocity: parsed.velocity,
        })
    }

    pub fn grid_samples(&self, sample_rate: f64, bpm: f64) -> f64 {
        self.base.grid_samples(sample_rate, bpm)
    }

    fn unit(value: f32) -> f64 {
        (value.clamp(0.0, 100.0) / 100.0) as f64
    }

    fn random_at_grid(grid_index: i64, seed: &str) -> f64 {
        let mut hash = 0xcbf29ce484222325_u64;
        for byte in seed.bytes().chain(grid_index.to_le_bytes()) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        let unit = (hash >> 11) as f64 / ((1_u64 << 53) - 1) as f64;
        unit * 2.0 - 1.0
    }

    fn template_note_at_grid(&self, grid_index: i64) -> Option<&GrooveNote> {
        let template = self.template.as_ref()?;
        let slots = (template.length_beats * self.base.divisions_per_beat())
            .round()
            .max(1.0) as usize;
        let slot = grid_index.rem_euclid(slots as i64) as usize;
        if template.notes.len() == slots {
            template.notes.get(slot)
        } else {
            template.notes.iter().find(|note| {
                (note.time_beats * self.base.divisions_per_beat()).round() as i64 == slot as i64
            })
        }
    }

    pub fn offset_at_grid(&self, grid_index: i64, grid_samples: f64, seed: &str) -> f64 {
        let timing = self.template_note_at_grid(grid_index).map_or(0.0, |note| {
            let ideal = (note.time_beats * self.base.divisions_per_beat()).round()
                / self.base.divisions_per_beat();
            (note.time_beats - ideal) * self.base.divisions_per_beat()
        });
        let random = Self::random_at_grid(grid_index, seed) * 0.05 * Self::unit(self.random);
        grid_samples * (timing * Self::unit(self.timing) + random)
    }

    pub fn offset_at_sample(&self, sample: f64, grid_samples: f64, seed: &str) -> f64 {
        if grid_samples <= 0.0 || !grid_samples.is_finite() {
            return 0.0;
        }
        let grid_position = sample.max(0.0) / grid_samples;
        let grid_index = grid_position.floor() as i64;
        let fraction = grid_position - grid_index as f64;
        let from = self.offset_at_grid(grid_index, grid_samples, seed);
        let to = self.offset_at_grid(grid_index + 1, grid_samples, seed);
        from + (to - from) * fraction
    }

    pub fn source_sample(&self, sample: f64, grid_samples: f64, seed: &str) -> f64 {
        if grid_samples <= 0.0 || !grid_samples.is_finite() {
            return sample.max(0.0);
        }
        let sample = sample.max(0.0);
        let mut grid_index = (sample / grid_samples).floor() as i64;
        loop {
            let from = grid_index as f64 * grid_samples
                + self.offset_at_grid(grid_index, grid_samples, seed);
            let to = (grid_index + 1) as f64 * grid_samples
                + self.offset_at_grid(grid_index + 1, grid_samples, seed);
            if sample < from {
                grid_index -= 1;
            } else if sample >= to {
                grid_index += 1;
            } else {
                let fraction = (sample - from) / (to - from).max(grid_samples * 0.25);
                return (grid_index as f64 * grid_samples + fraction * grid_samples).max(0.0);
            }
        }
    }

    pub fn tempo_at_grid(&self, grid_index: i64, grid_samples: f64, seed: &str) -> f64 {
        let from = self.offset_at_grid(grid_index, grid_samples, seed);
        let to = self.offset_at_grid(grid_index + 1, grid_samples, seed);
        (grid_samples / (grid_samples + to - from).max(grid_samples * 0.25)).clamp(0.25, 4.0)
    }

    pub fn map_midi_sample(
        &self,
        sample: usize,
        grid_samples: f64,
        seed: &str,
        voice: u8,
    ) -> usize {
        if grid_samples <= 0.0 || !grid_samples.is_finite() {
            return sample;
        }
        let sample = sample as f64;
        let nearest_grid = (sample / grid_samples).round() * grid_samples;
        let quantized = sample + (nearest_grid - sample) * Self::unit(self.quantize);
        let voice_seed = format!("{seed}:voice-{voice}");
        (quantized + self.offset_at_sample(quantized, grid_samples, &voice_seed))
            .round()
            .max(0.0) as usize
    }

    pub fn midi_velocity_scale(&self, source_sample: usize, grid_samples: f64) -> f32 {
        if grid_samples <= 0.0 {
            return 1.0;
        }
        let grid_index = (source_sample as f64 / grid_samples).round() as i64;
        if let Some(note) = self.template_note_at_grid(grid_index) {
            let amount = self.velocity.clamp(-100.0, 100.0) / 100.0;
            return 1.0 + (note.velocity / 100.0 - 1.0) * amount;
        }
        if self.velocity > 0.0 && grid_index.rem_euclid(2) == 1 {
            1.0 - 0.2 * self.velocity.clamp(0.0, 100.0) / 100.0
        } else {
            1.0
        }
    }
}

pub struct LiveGrooveShifterConfig {
    pub sample_rate: usize,
    pub channels: usize,
    pub settings: GrooveSettings,
    pub bpm: f64,
    pub seed: String,
    pub clip_start: usize,
    pub source_offset: usize,
}

struct GrooveChannel {
    seed: String,
    interval: Vec<f32>,
    interval_start: i64,
}

pub struct LiveGrooveShifter {
    config: LiveGrooveShifterConfig,
    grid: f64,
    channels: Vec<GrooveChannel>,
    rendered: Vec<Vec<f32>>,
    source: Vec<f32>,
}

impl LiveGrooveShifter {
    pub fn new(config: LiveGrooveShifterConfig, _output_frame: usize) -> Result<Self, String> {
        let grid = config
            .settings
            .grid_samples(config.sample_rate as f64, config.bpm);
        if !grid.is_finite() || grid < 1.0 {
            return Err("Invalid audio groove grid".into());
        }
        let count = config.channels.clamp(1, 2);
        let channels = (0..count)
            .map(|channel| GrooveChannel {
                seed: format!("{}:groove-channel-{channel}", config.seed),
                interval: Vec::new(),
                interval_start: 0,
            })
            .collect();
        Ok(Self {
            config,
            grid,
            channels,
            rendered: vec![Vec::new(); count],
            source: Vec::new(),
        })
    }

    pub fn render<F>(
        &mut self,
        request_start_frame: usize,
        frames: usize,
        mut fill_input: F,
    ) -> Result<&[Vec<f32>], String>
    where
        F: FnMut(usize, usize, &mut [f32]),
    {
        let local = request_start_frame.saturating_sub(self.config.clip_start) as i64;
        for (index, channel) in self.channels.iter_mut().enumerate() {
            let output = &mut self.rendered[index];
            output.resize(frames, 0.0);
            let anchor = |slot: usize| {
                let source = slot as f64 * self.grid;
                (source
                    + self
                        .config
                        .settings
                        .offset_at_grid(slot as i64, self.grid, &channel.seed))
                .round() as i64
            };
            let mut written = 0;
            while written < frames {
                let position = local + written as i64;
                let offset = position - channel.interval_start;
                if offset < 0 || offset as usize >= channel.interval.len() {
                    let mut slot = (position as f64 / self.grid) as usize;
                    while slot > 0 && anchor(slot) > position {
                        slot -= 1;
                    }
                    let start = anchor(slot);
                    if position < start {
                        let count = (frames - written).min((start - position) as usize);
                        output[written..written + count].fill(0.0);
                        written += count;
                        continue;
                    }
                    while anchor(slot + 1) <= position {
                        slot += 1;
                    }
                    channel.interval_start = anchor(slot);
                    let end = anchor(slot + 1);
                    let source_start = (slot as f64 * self.grid).round() as usize;
                    let source_end = ((slot + 1) as f64 * self.grid).round() as usize;
                    self.source.resize(source_end - source_start, 0.0);
                    fill_input(
                        self.config.source_offset.saturating_add(source_start),
                        index,
                        &mut self.source,
                    );
                    channel
                        .interval
                        .resize((end - channel.interval_start) as usize, 0.0);
                    anchored::stretch_anchored(
                        &self.source,
                        &mut channel.interval,
                        self.config.sample_rate,
                    );
                }
                let offset = (position - channel.interval_start) as usize;
                let count = (frames - written).min(channel.interval.len() - offset);
                output[written..written + count]
                    .copy_from_slice(&channel.interval[offset..offset + count]);
                written += count;
            }
        }
        Ok(&self.rendered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_template_produces_straight_timing() {
        let groove = GrooveSettings::default();
        assert_eq!(groove.offset_at_grid(0, 6_000.0, "clip"), 0.0);
        assert_eq!(groove.offset_at_grid(1, 6_000.0, "clip"), 0.0);
        assert_eq!(groove.offset_at_grid(2, 6_000.0, "clip"), 0.0);
        assert_eq!(groove.tempo_at_grid(0, 6_000.0, "clip"), 1.0);
        assert_eq!(groove.tempo_at_grid(1, 6_000.0, "clip"), 1.0);
    }

    #[test]
    fn zero_random_is_repeatable_and_quantize_zero_preserves_straight_notes() {
        let groove = GrooveSettings::default();
        assert_eq!(groove.map_midi_sample(12_000, 6_000.0, "clip", 0), 12_000);
        assert_eq!(groove.map_midi_sample(6_000, 6_000.0, "clip", 0), 6_000);
    }

    #[test]
    fn quantize_snaps_notes_to_the_grid_before_groove_mapping() {
        let groove = GrooveSettings {
            quantize: 100.0,
            ..GrooveSettings::default()
        };
        assert_eq!(groove.map_midi_sample(5_900, 6_000.0, "clip", 0), 6_000);
    }

    #[test]
    fn random_latency_differs_between_stereo_channels() {
        let mut shifter = LiveGrooveShifter::new(
            LiveGrooveShifterConfig {
                sample_rate: 48_000,
                channels: 2,
                settings: GrooveSettings {
                    random: 100.0,
                    ..GrooveSettings::default()
                },
                bpm: 120.0,
                seed: "clip".to_string(),
                clip_start: 0,
                source_offset: 0,
            },
            0,
        )
        .expect("groove shifter");
        let rendered = shifter
            .render(0, 16_384, |start, _channel, samples| {
                for (index, sample) in samples.iter_mut().enumerate() {
                    *sample = ((start + index) as f32 * 0.01).sin();
                }
            })
            .expect("stereo groove");
        assert!(
            rendered[0]
                .iter()
                .zip(&rendered[1])
                .any(|(left, right)| (left - right).abs() > 1.0e-5)
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Anchored groove rendering hangs under Miri")]
    fn repeated_four_beat_groove_preserves_exact_grid_mapping() {
        let offsets = [
            0.007559367715617715,
            0.02226575507825507,
            -0.005608454045954046,
            0.0102938727938728,
            0.0055249438061937,
            0.0186082147019646,
            0.0181958666333666,
            0.0331155823343323,
            0.0016114094239095,
            0.0153781114718616,
            0.0121040417915417,
            0.028219696969697,
            0.006239593739594,
            0.020006295787546,
            0.0189958479020977,
            0.036819690725941,
        ];
        let template = GrooveTemplate {
            name: "test".to_string(),
            length_beats: 4.0,
            notes: offsets
                .iter()
                .enumerate()
                .map(|(index, offset)| GrooveNote {
                    time_beats: index as f64 / 4.0 + offset,
                    velocity: 100.0,
                })
                .collect(),
        };
        let settings = GrooveSettings {
            template: Some(Box::new(template)),
            ..GrooveSettings::default()
        };
        let grid = settings.grid_samples(48_000.0, 198.0);
        let mut shifter = LiveGrooveShifter::new(
            LiveGrooveShifterConfig {
                sample_rate: 48_000,
                channels: 1,
                settings,
                bpm: 198.0,
                seed: "clip".to_string(),
                clip_start: 0,
                source_offset: 0,
            },
            0,
        )
        .expect("shifter");
        let mut output = Vec::new();
        for block in 0..455 {
            let rendered = shifter
                .render(block * 1024, 1024, |start, _, samples| {
                    samples.fill(0.0);
                    for grid_index in 0..128 {
                        let impulse = (grid_index as f64 * grid).round() as usize;
                        if impulse >= start && impulse < start + samples.len() {
                            samples[impulse - start] = 1.0;
                        }
                    }
                })
                .expect("render");
            output.extend_from_slice(&rendered[0]);
        }
        let starts: Vec<_> = output
            .iter()
            .enumerate()
            .filter(|(_, sample)| **sample != 0.0)
            .map(|(frame, _)| frame)
            .collect();
        let expected: Vec<_> = (0..128)
            .map(|i| ((i as f64 + offsets[i % 16] * 4.0) * grid).round() as usize)
            .collect();
        assert_eq!(starts, expected);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Anchored groove rendering hangs under Miri")]
    fn seeking_into_a_trimmed_clip_matches_continuous_playback() {
        let start = 40_321;
        let config = || LiveGrooveShifterConfig {
            sample_rate: 44_100,
            channels: 1,
            settings: GrooveSettings {
                random: 75.0,
                ..GrooveSettings::default()
            },
            bpm: 137.0,
            seed: "take".into(),
            clip_start: start,
            source_offset: 9_123,
        };
        let fill = |from: usize, _: usize, samples: &mut [f32]| {
            assert!(from >= 9_123);
            for (i, sample) in samples.iter_mut().enumerate() {
                *sample = ((from + i) as f32 * 0.05).sin();
            }
        };
        let mut full = LiveGrooveShifter::new(config(), start).unwrap();
        let reference = full.render(start, 25_000, fill).unwrap();
        let seek = start + 12_345;
        let mut resumed = LiveGrooveShifter::new(config(), seek).unwrap();
        let block = resumed.render(seek, 8_192, fill).unwrap();
        assert_eq!(block[0], reference[0][12_345..12_345 + 8_192]);
    }

    #[test]
    fn live_groove_renders_finite_sequential_blocks() {
        let mut shifter = LiveGrooveShifter::new(
            LiveGrooveShifterConfig {
                sample_rate: 48_000,
                channels: 1,
                settings: GrooveSettings::default(),
                bpm: 120.0,
                seed: "clip".to_string(),
                clip_start: 0,
                source_offset: 0,
            },
            0,
        )
        .expect("groove shifter");
        let mut fill = |start: usize, _channel: usize, samples: &mut [f32]| {
            for (index, sample) in samples.iter_mut().enumerate() {
                *sample = ((start + index) as f32 * 0.01).sin();
            }
        };
        let first = shifter.render(0, 256, &mut fill).expect("first block");
        assert_eq!(first[0].len(), 256);
        assert!(first[0].iter().all(|sample| sample.is_finite()));
        let second = shifter.render(256, 256, fill).expect("second block");
        assert_eq!(second[0].len(), 256);
        assert!(second[0].iter().all(|sample| sample.is_finite()));
    }
}
