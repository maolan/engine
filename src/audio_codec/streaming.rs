use super::*;
use oxideav_core::{AudioFrame, Frame, Packet, RuntimeContext, SampleFormat};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::wav_stream::DitherRng;
/// Export format selector and WAV bit-depth / dither types live in
/// `wav_stream` (always compiled) so offline-bounce message types can use
/// them without the `audio` feature; re-exported here for compatibility.
pub use crate::wav_stream::{AudioDither, AudioEncodeFormat};

/// Per-file streaming encoder for offline stem export.
///
/// All conversion (sample format, bit depth, dither) happens per block
/// before anything is persisted: WAV writes incrementally, while FLAC,
/// Ogg-FLAC and MP3 buffer their compressed packets in memory and assemble
/// the file at [`finish`](Self::finish) — FLAC STREAMINFO (MD5, totals) and
/// MP3 frame emission only become final at encoder flush.
pub(crate) enum StreamingEncoder {
    Wav(crate::wav_stream::WavStreamWriter),
    Buffered {
        encoder: Box<dyn oxideav_core::Encoder>,
        packets: Vec<Packet>,
        format: AudioEncodeFormat,
        path: PathBuf,
        channels: usize,
        sample_rate: u32,
        sample_format: SampleFormat,
        dither: AudioDither,
        rng: DitherRng,
        frames_fed: u64,
    },
}

impl StreamingEncoder {
    pub fn create(
        path: &Path,
        format: AudioEncodeFormat,
        channels: usize,
        sample_rate: u32,
        dither: AudioDither,
    ) -> Result<Self, String> {
        match format {
            AudioEncodeFormat::Wav(depth) => crate::wav_stream::WavStreamWriter::create(
                path,
                channels,
                sample_rate,
                depth,
                dither,
            )
            .map(Self::Wav)
            .map_err(|e| e.to_string()),
            AudioEncodeFormat::Flac(bits) => {
                Self::create_codec(path, format, channels, sample_rate, dither, bits)
            }
            AudioEncodeFormat::OggFlac(bits) => {
                Self::create_codec(path, format, channels, sample_rate, dither, bits)
            }
            AudioEncodeFormat::Mp3 => {
                if channels > 2 {
                    return Err("MP3 encode: only mono and stereo are supported".to_string());
                }
                Self::create_codec(path, format, channels, sample_rate, dither, 16)
            }
        }
    }

    pub(super) fn create_codec(
        path: &Path,
        format: AudioEncodeFormat,
        channels: usize,
        sample_rate: u32,
        dither: AudioDither,
        bits: u16,
    ) -> Result<Self, String> {
        let (codec_id, sample_format, bit_rate) = match format {
            AudioEncodeFormat::Flac(_) => (
                "flac",
                flac_sample_format(bits).map_err(|e| e.to_string())?,
                None,
            ),
            AudioEncodeFormat::OggFlac(_) => (
                "flac",
                flac_sample_format(bits).map_err(|e| e.to_string())?,
                None,
            ),
            AudioEncodeFormat::Mp3 => (
                "mp3",
                SampleFormat::S16,
                Some(mp3_default_bitrate(sample_rate, channels) as u64),
            ),
            AudioEncodeFormat::Wav(_) => unreachable!("WAV handled by the streaming arm"),
        };
        let mut ctx = RuntimeContext::new();
        if codec_id == "flac" {
            oxideav_flac::register(&mut ctx);
        } else {
            oxideav_mp3::register(&mut ctx);
        }
        let params = audio_codec_params(codec_id, channels, sample_rate, sample_format, bit_rate);
        let encoder = ctx
            .codecs
            .first_encoder(&params)
            .map_err(|e| e.to_string())?;
        Ok(Self::Buffered {
            encoder,
            packets: Vec::new(),
            format,
            path: path.to_path_buf(),
            channels,
            sample_rate,
            sample_format,
            dither,
            rng: DitherRng::new(0x1234_5678_9abc_defe),
            frames_fed: 0,
        })
    }

    /// Feed one block of interleaved f32 samples.
    pub fn encode_block(&mut self, samples: &[f32]) -> io::Result<()> {
        match self {
            Self::Wav(writer) => writer.write_interleaved_f32(samples),
            Self::Buffered {
                encoder,
                packets,
                channels,
                sample_format,
                dither,
                rng,
                frames_fed,
                ..
            } => {
                if samples.is_empty() {
                    return Ok(());
                }
                if !samples.len().is_multiple_of(*channels) {
                    return Err(io::Error::other(
                        "encode: sample slice length is not a multiple of channels",
                    ));
                }
                let bytes =
                    pack_interleaved_samples_with_rng(samples, *sample_format, rng, *dither)?;
                let frame = AudioFrame {
                    samples: (samples.len() / *channels) as u32,
                    pts: Some(*frames_fed as i64),
                    data: vec![bytes],
                };
                encoder
                    .send_frame(&Frame::Audio(frame))
                    .map_err(oxideav_err_to_io)?;
                *frames_fed += (samples.len() / *channels) as u64;
                Self::drain_packets(encoder, packets)
            }
        }
    }

    pub(super) fn drain_packets(
        encoder: &mut Box<dyn oxideav_core::Encoder>,
        packets: &mut Vec<Packet>,
    ) -> io::Result<()> {
        loop {
            match encoder.receive_packet() {
                Ok(packet) => packets.push(packet),
                Err(oxideav_core::Error::NeedMore) | Err(oxideav_core::Error::Eof) => return Ok(()),
                Err(e) => return Err(oxideav_err_to_io(e)),
            }
        }
    }

    /// Flush the encoder and write the complete file.
    pub fn finish(mut self) -> io::Result<()> {
        match &mut self {
            Self::Wav(writer) => writer.finalize(),
            Self::Buffered {
                encoder,
                packets,
                format,
                path,
                sample_rate,
                ..
            } => {
                encoder.flush().map_err(oxideav_err_to_io)?;
                Self::drain_packets(encoder, packets)?;
                match format {
                    AudioEncodeFormat::Flac(_) => write_flac_packets_to_file(
                        path,
                        packets,
                        encoder.output_params(),
                        *sample_rate,
                    ),
                    AudioEncodeFormat::OggFlac(_) => {
                        write_ogg_flac_file(path, packets, encoder.output_params())
                    }
                    AudioEncodeFormat::Mp3 => {
                        let mut file = std::fs::File::create(path)?;
                        for packet in packets.iter() {
                            file.write_all(&packet.data)?;
                        }
                        Ok(())
                    }
                    AudioEncodeFormat::Wav(_) => unreachable!("WAV handled by the streaming arm"),
                }
            }
        }
    }
}
