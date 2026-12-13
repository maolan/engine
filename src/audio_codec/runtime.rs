use super::*;
use oxideav_core::{
    AudioFrame, CodecParameters, Decoder, Demuxer, Frame, MediaType, RuntimeContext, SampleFormat,
    StreamInfo,
};
use std::io;
use std::path::Path;

pub(super) fn oxideav_runtime() -> RuntimeContext {
    let mut ctx = RuntimeContext::new();
    oxideav_basic::register(&mut ctx);
    oxideav_flac::register(&mut ctx);
    oxideav_mp3::register(&mut ctx);
    oxideav_ogg::register(&mut ctx);
    oxideav_vorbis::register(&mut ctx);
    oxideav_aac::register(&mut ctx);
    oxideav_mp4::register(&mut ctx);
    ctx
}

pub(super) fn open_oxideav_demuxer(path: &Path) -> io::Result<OpenedDemuxer> {
    let ctx = oxideav_runtime();
    let mut input: Box<dyn oxideav_core::ReadSeek> = Box::new(
        std::fs::File::open(path)
            .map_err(|e| io::Error::other(format!("Failed to open '{}': {e}", path.display())))?,
    );
    let ext_hint = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if ext_hint.as_deref() == Some("aac") {
        return Ok((Box::new(AdtsDemuxer::open(input)?), None));
    }
    let container = ctx
        .containers
        .probe_input(&mut *input, ext_hint.as_deref())
        .map_err(oxideav_err_to_io)?;
    if container == "mp3" {
        let demuxer = oxideav_mp3::demuxer::Mp3Demuxer::open(input).map_err(oxideav_err_to_io)?;
        let gapless = demuxer.encoder_delay_samples().and_then(|delay| {
            demuxer
                .trimmed_duration_samples()
                .map(|frames| (delay, frames))
        });
        return Ok((Box::new(demuxer), gapless));
    }
    let demuxer = ctx
        .containers
        .open_demuxer(&container, input, &ctx.codecs)
        .map_err(oxideav_err_to_io)?;
    Ok((demuxer, None))
}

pub(super) fn first_audio_stream(
    demuxer: &dyn Demuxer,
    path: &Path,
) -> io::Result<(u32, StreamInfo)> {
    demuxer
        .streams()
        .iter()
        .find(|stream| stream.params.media_type == MediaType::Audio)
        .map(|stream| (stream.index, stream.clone()))
        .ok_or_else(|| io::Error::other(format!("No usable audio track in '{}'", path.display())))
}

pub(super) fn open_oxideav_decoder(path: &Path) -> io::Result<OxideavStreamParts> {
    let ctx = oxideav_runtime();
    let (mut demuxer, mp3_gapless) = open_oxideav_demuxer(path)?;
    let (stream_index, stream) = first_audio_stream(&*demuxer, path)?;
    let decoder = ctx
        .codecs
        .first_decoder(&stream.params)
        .map_err(oxideav_err_to_io)?;
    let decoder = if stream.params.codec_id.as_str() == "aac" && !stream.params.extradata.is_empty()
    {
        let (config, _) = oxideav_aac::asc::AudioSpecificConfig::parse(&stream.params.extradata)
            .map_err(|e| io::Error::other(format!("Invalid AAC configuration: {e}")))?;
        Box::new(RawAacDecoder::new(decoder, config)) as Box<dyn Decoder>
    } else {
        decoder
    };
    let channels = u64::from(stream.params.channels.unwrap_or(1).max(1));
    let trim = mp3_gapless.map(|(encoder_delay, trimmed_frames)| GaplessTrim {
        skip_samples: (u64::from(encoder_delay) + MP3_DECODER_DELAY_SAMPLES) * channels,
        remaining_samples: Some(trimmed_frames.max(0) as u64 * channels),
    });
    demuxer.set_active_streams(std::slice::from_ref(&stream_index));
    Ok((demuxer, decoder, stream_index, stream.params, trim))
}

pub(super) fn decode_with_oxideav(path: &Path) -> io::Result<(Vec<f32>, usize, u32)> {
    let (mut demuxer, mut decoder, stream_index, params, trim) = open_oxideav_decoder(path)?;
    let channels = params.channels.unwrap_or(1).max(1) as usize;
    let sample_rate = params.sample_rate.unwrap_or(48_000);
    let mut trim = trim.unwrap_or_default();
    let mut samples = Vec::new();
    loop {
        match demuxer.next_packet() {
            Ok(packet) => {
                if packet.stream_index != stream_index {
                    continue;
                }
                decoder.send_packet(&packet).map_err(oxideav_err_to_io)?;
                drain_decoder_frames(&mut *decoder, &params, &mut trim, &mut samples)?;
            }
            Err(oxideav_core::Error::Eof) => break,
            Err(e) => return Err(oxideav_err_to_io(e)),
        }
    }
    decoder.flush().map_err(oxideav_err_to_io)?;
    drain_decoder_frames(&mut *decoder, &params, &mut trim, &mut samples)?;

    if samples.is_empty() {
        return Err(io::Error::other(format!(
            "No samples decoded from '{}'",
            path.display()
        )));
    }

    Ok((samples, channels, sample_rate))
}

/// Pull every decoded frame currently pending on `decoder` and append it
/// to `out` as interleaved `f32`.
pub(super) fn drain_decoder_frames(
    decoder: &mut dyn Decoder,
    stream_params: &CodecParameters,
    trim: &mut GaplessTrim,
    out: &mut Vec<f32>,
) -> io::Result<()> {
    loop {
        let output = decoder.output_params();
        let params = output.as_ref().unwrap_or(stream_params);
        let format = params
            .sample_format
            .unwrap_or(match decoder.codec_id().as_str() {
                "vorbis" => oxideav_vorbis::decoder::OUTPUT_SAMPLE_FORMAT,
                _ => SampleFormat::S16,
            });
        let channels = params.channels.unwrap_or(1).max(1) as usize;
        match decoder.receive_frame() {
            Ok(Frame::Audio(frame)) => {
                trim.append(unpack_audio_frame(&frame, format, channels)?, out);
            }
            Ok(_) => {}
            Err(oxideav_core::Error::NeedMore) | Err(oxideav_core::Error::Eof) => return Ok(()),
            Err(e) => return Err(oxideav_err_to_io(e)),
        }
    }
}

/// Convert one `AudioFrame` to interleaved `f32` samples in `[-1.0, 1.0]`.
/// Packed formats carry a single interleaved plane; planar formats carry
/// one plane per channel.
pub(super) fn unpack_audio_frame(
    frame: &AudioFrame,
    format: SampleFormat,
    channels: usize,
) -> io::Result<Vec<f32>> {
    let bytes_per_sample = format.bytes_per_sample();
    if channels == 0 || frame.samples == 0 {
        return Ok(Vec::new());
    }
    let total = frame
        .samples
        .checked_mul(channels as u32)
        .ok_or_else(|| io::Error::other("OxideAV frame sample count overflow"))?
        as usize;
    let mut out = Vec::with_capacity(total);

    // Layout is inferred from the actual planes: one plane holding
    // `total` samples means packed/interleaved; one plane per channel
    // (as the MP3 decoder emits, despite its packed S16 tag) means
    // planar.
    let planar = frame.data.len() >= channels && frame.data.len() > 1;
    if planar {
        if frame.data.len() < channels {
            return Err(io::Error::other(
                "OxideAV planar frame has fewer planes than channels",
            ));
        }
        for i in 0..frame.samples as usize {
            for plane in frame.data.iter().take(channels) {
                let start = i * bytes_per_sample;
                let end = start + bytes_per_sample;
                if end > plane.len() {
                    return Err(io::Error::other("OxideAV frame plane is truncated"));
                }
                out.push(sample_bytes_to_f32(&plane[start..end], format)?);
            }
        }
    } else {
        let plane = frame
            .data
            .first()
            .ok_or_else(|| io::Error::other("OxideAV packed frame has no plane"))?;
        if plane.len() < total * bytes_per_sample {
            return Err(io::Error::other(format!(
                "OxideAV frame plane is truncated: {} bytes for {total} samples \
                 at {bytes_per_sample} B/sample ({} declared per channel)",
                plane.len(),
                frame.samples
            )));
        }
        for chunk in plane[..total * bytes_per_sample].chunks_exact(bytes_per_sample) {
            out.push(sample_bytes_to_f32(chunk, format)?);
        }
    }

    Ok(out)
}

pub(super) fn sample_bytes_to_f32(bytes: &[u8], format: SampleFormat) -> io::Result<f32> {
    let sample = match format {
        SampleFormat::U8 | SampleFormat::U8P => (bytes[0] as f32 - 128.0) / 128.0,
        SampleFormat::S8 => bytes[0] as i8 as f32 / i8::MAX as f32,
        SampleFormat::S16 | SampleFormat::S16P => {
            f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / f32::from(i16::MAX)
        }
        SampleFormat::S24 => {
            let v = i32::from_le_bytes([
                bytes[0],
                bytes[1],
                bytes[2],
                if bytes[2] & 0x80 != 0 { 0xFF } else { 0 },
            ]);
            v as f32 / 8_388_607.0
        }
        SampleFormat::S32 | SampleFormat::S32P => {
            i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / i32::MAX as f32
        }
        SampleFormat::F32 | SampleFormat::F32P => {
            f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        }
        SampleFormat::F64 | SampleFormat::F64P => f64::from_le_bytes(
            bytes[..8]
                .try_into()
                .map_err(|_| io::Error::other("OxideAV frame contains a truncated F64 sample"))?,
        ) as f32,
        _ => {
            return Err(io::Error::other(format!(
                "Unsupported OxideAV sample format {format:?}"
            )));
        }
    };
    Ok(sample)
}

// ---------------------------------------------------------------------------
// Encode entry point
// ---------------------------------------------------------------------------
