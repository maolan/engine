use serde::{Deserialize, Serialize};

mod agr;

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
    pub swing_percent: f32,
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
            swing_percent: 73.0,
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
            ..Self::default()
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
        let timing = self.template_note_at_grid(grid_index).map_or_else(
            || {
                if self.template.is_none() && grid_index.rem_euclid(2) == 1 {
                    ((self.swing_percent.clamp(50.0, 99.0) - 50.0) * 2.0) as f64 / 100.0
                } else {
                    0.0
                }
            },
            |note| {
                let ideal = (note.time_beats * self.base.divisions_per_beat()).round()
                    / self.base.divisions_per_beat();
                (note.time_beats - ideal) * self.base.divisions_per_beat()
            },
        );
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
        (sample - self.offset_at_sample(sample, grid_samples, seed)).max(0.0)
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

pub struct LiveGrooveShifter {
    sessions: Vec<timestretch::StreamSession>,
    settings: GrooveSettings,
    bpm: f64,
    seeds: Vec<String>,
    sample_rate: u32,
    epoch_origin: usize,
    next_output_frame: usize,
    next_grid_index: i64,
    next_command_id: u64,
    rendered: Vec<Vec<f32>>,
    source_samples: Vec<f32>,
    output_samples: Vec<f32>,
}

impl LiveGrooveShifter {
    pub fn new(config: LiveGrooveShifterConfig, output_frame: usize) -> Result<Self, String> {
        let LiveGrooveShifterConfig {
            sample_rate,
            channels,
            settings,
            bpm,
            seed,
            clip_start,
            source_offset,
        } = config;
        let channels = channels.clamp(1, 2);
        let sample_rate = sample_rate.clamp(32_000, 192_000) as u32;
        let grid_samples = settings.grid_samples(f64::from(sample_rate), bpm);
        let local_output = output_frame.saturating_sub(clip_start) as f64;
        let grid_index = (local_output / grid_samples).floor() as i64;
        let seeds = (0..channels)
            .map(|channel| format!("{seed}:groove-channel-{channel}"))
            .collect::<Vec<_>>();
        let mut sessions = Vec::with_capacity(channels);
        for seed in &seeds {
            let tempo = settings.tempo_at_grid(grid_index, grid_samples, seed);
            let config = timestretch::SessionConfig {
                source_sample_rate: sample_rate,
                output_sample_rate: sample_rate,
                channels: 1,
                source_access: timestretch::SourceAccess::Seekable,
                parameters: timestretch::Parameters::keylock(
                    timestretch::TempoRate::new(tempo).map_err(|error| error.to_string())?,
                ),
                max_commands: 4096,
                ..timestretch::SessionConfig::default()
            };
            let mut session = timestretch::StreamSession::prepare(config)
                .map_err(|error| error.to_string())?
                .activate();
            let source_frame = source_offset.saturating_add(
                settings
                    .source_sample(local_output, grid_samples, seed)
                    .round() as usize,
            );
            session
                .seek(source_frame as u64)
                .map_err(|error| error.to_string())?;
            sessions.push(session);
        }
        Ok(Self {
            sessions,
            settings,
            bpm,
            seeds,
            sample_rate,
            epoch_origin: output_frame,
            next_output_frame: output_frame,
            next_grid_index: grid_index + 1,
            next_command_id: 1,
            rendered: vec![Vec::new(); channels],
            source_samples: Vec::new(),
            output_samples: Vec::new(),
        })
    }

    fn schedule_until(&mut self, output_end: usize) -> Result<(), String> {
        let grid_samples = self
            .settings
            .grid_samples(f64::from(self.sample_rate), self.bpm);
        while (self.next_grid_index as f64 * grid_samples) < output_end as f64 {
            let boundary = (self.next_grid_index as f64 * grid_samples).round() as usize;
            let at_output_frame = boundary.saturating_sub(self.epoch_origin) as u64;
            for (session, seed) in self.sessions.iter_mut().zip(&self.seeds) {
                let tempo = self
                    .settings
                    .tempo_at_grid(self.next_grid_index, grid_samples, seed);
                session
                    .schedule(
                        self.next_command_id,
                        at_output_frame,
                        timestretch::Parameters::keylock(
                            timestretch::TempoRate::new(tempo)
                                .map_err(|error| error.to_string())?,
                        ),
                    )
                    .map_err(|error| error.to_string())?;
            }
            self.next_command_id += 1;
            self.next_grid_index += 1;
        }
        Ok(())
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
        if request_start_frame != self.next_output_frame {
            return Err("Groove renderer requires a transport reset".to_string());
        }
        for channel in &mut self.rendered {
            channel.clear();
            channel.resize(frames, 0.0);
        }
        self.schedule_until(
            self.epoch_origin
                .saturating_add(frames)
                .saturating_add(65_536),
        )?;
        for (channel, session) in self.sessions.iter_mut().enumerate() {
            let mut written = 0;
            let mut idle_cycles = 0;
            while written < frames {
                if let Some(request) = session.source_request() {
                    self.source_samples.resize(request.frames, 0.0);
                    fill_input(
                        request.start_frame as usize,
                        channel,
                        &mut self.source_samples,
                    );
                    session
                        .supply(request, &self.source_samples)
                        .map_err(|error| error.to_string())?;
                }
                session.advance(16_384);
                self.output_samples.resize(frames - written, 0.0);
                let stamp = session
                    .read_output(&mut self.output_samples)
                    .map_err(|error| error.to_string())?;
                if stamp.frames == 0 {
                    idle_cycles += 1;
                    if idle_cycles > 128 {
                        return Err("Groove renderer made no progress".to_string());
                    }
                    continue;
                }
                idle_cycles = 0;
                self.rendered[channel][written..written + stamp.frames]
                    .copy_from_slice(&self.output_samples[..stamp.frames]);
                written += stamp.frames;
                session
                    .acknowledge(
                        stamp
                            .consumed(stamp.frames)
                            .map_err(|error| error.to_string())?,
                    )
                    .map_err(|error| error.to_string())?;
            }
        }
        self.next_output_frame = request_start_frame.saturating_add(frames);
        Ok(&self.rendered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swing_16ths_73_delays_alternate_grid_positions() {
        let groove = GrooveSettings::default();
        assert_eq!(groove.offset_at_grid(0, 6_000.0, "clip"), 0.0);
        assert_eq!(groove.offset_at_grid(1, 6_000.0, "clip"), 2_760.0);
        assert_eq!(groove.offset_at_grid(2, 6_000.0, "clip"), 0.0);
        assert_eq!(groove.tempo_at_grid(0, 6_000.0, "clip"), 6_000.0 / 8_760.0);
        assert_eq!(groove.tempo_at_grid(1, 6_000.0, "clip"), 6_000.0 / 3_240.0);
    }

    #[test]
    fn zero_random_is_repeatable_and_quantize_zero_preserves_straight_notes() {
        let groove = GrooveSettings::default();
        assert_eq!(groove.map_midi_sample(12_000, 6_000.0, "clip", 0), 12_000);
        assert_eq!(groove.map_midi_sample(6_000, 6_000.0, "clip", 0), 8_760);
    }

    #[test]
    fn quantize_is_applied_before_swing() {
        let groove = GrooveSettings {
            quantize: 100.0,
            ..GrooveSettings::default()
        };
        assert_eq!(groove.map_midi_sample(5_900, 6_000.0, "clip", 0), 8_760);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Timestretch DSP interpretation exceeds one minute")]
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
    #[cfg_attr(miri, ignore = "Timestretch DSP interpretation exceeds one minute")]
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
