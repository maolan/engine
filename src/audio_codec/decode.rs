use super::*;
use std::io::{self};
use std::path::Path;

pub(super) fn oxideav_err_to_io(e: oxideav_core::Error) -> io::Error {
    io::Error::other(format!("OxideAV error: {e}"))
}

/// Decode an audio file to interleaved `f32` samples.
///
/// The format is auto-detected by OxideAV. Supported inputs include WAV/PCM,
/// FLAC, MP3, Ogg FLAC, Ogg Vorbis, and AAC-LC in ADTS or MP4/M4A containers.
/// Returns `(samples, channels, sample_rate)` with samples in `[-1.0, 1.0]`.
pub fn decode_audio_to_f32_interleaved_sync(path: &Path) -> io::Result<(Vec<f32>, usize, u32)> {
    decode_with_oxideav(path)
}

/// Decode a WAV file preferentially, falling back to the general decoder.
///
/// This used to short-circuit `.wav` inputs to a dedicated path. The
/// unified OxideAV decoder handles WAV natively, so this now simply
/// delegates to it.
pub fn decode_audio_to_f32_interleaved_preferring_wav(
    path: &Path,
) -> io::Result<(Vec<f32>, usize, u32)> {
    decode_audio_to_f32_interleaved_sync(path)
}

// ---------------------------------------------------------------------------
// Metadata probe + incremental streaming decode
// ---------------------------------------------------------------------------

/// Fast metadata probe result for an audio file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFileInfo {
    pub sample_rate: u32,
    pub channels: usize,
    /// Approximate total frame count, when the container reports a duration.
    pub frames: Option<u64>,
}

/// Probe sample rate, channel count and approximate frame count without
/// decoding audio.
pub fn probe_audio_file(path: &Path) -> io::Result<AudioFileInfo> {
    let (demuxer, _) = open_oxideav_demuxer(path)?;
    let (_, stream) = first_audio_stream(&*demuxer, path)?;
    let sample_rate = stream
        .params
        .sample_rate
        .ok_or_else(|| io::Error::other(format!("No sample rate in '{}'", path.display())))?;
    let channels = stream.params.channels.unwrap_or(0) as usize;
    if channels == 0 {
        return Err(io::Error::other(format!(
            "No channel count in '{}'",
            path.display()
        )));
    }
    let frames = stream.duration.and_then(|duration| {
        let seconds =
            duration as f64 * stream.time_base.num() as f64 / stream.time_base.den() as f64;
        (seconds.is_finite() && seconds >= 0.0)
            .then(|| (seconds * f64::from(sample_rate)).round() as u64)
    });
    Ok(AudioFileInfo {
        sample_rate,
        channels,
        frames,
    })
}

/// Metadata (tags) read from an audio file, all fields optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioMetadata {
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<String>,
    pub date: Option<String>,
    pub genre: Option<String>,
}

/// Read container metadata tags without decoding audio.
pub fn read_audio_metadata(path: &Path) -> io::Result<AudioMetadata> {
    let (demuxer, _) = open_oxideav_demuxer(path)?;
    let mut meta = AudioMetadata::default();
    for (key, value) in demuxer.metadata() {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let slot = match key.to_ascii_lowercase().as_str() {
            "artist" | "performer" => &mut meta.artist,
            "title" | "tracktitle" => &mut meta.title,
            "album" => &mut meta.album,
            "tracknumber" | "track" => &mut meta.track_number,
            "date" | "year" => &mut meta.date,
            "genre" => &mut meta.genre,
            _ => continue,
        };
        if slot.is_none() {
            *slot = Some(value.to_string());
        }
    }
    Ok(meta)
}
