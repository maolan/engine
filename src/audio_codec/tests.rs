use super::*;
use oxideav_core::{Packet, SampleFormat, StreamInfo, TimeBase};
use std::io::{self, Write};
use std::path::Path;

/// Export format selector and WAV bit-depth / dither types live in
/// `wav_stream` (always compiled) so offline-bounce message types can use
/// them without the `audio` feature; re-exported here for compatibility.
pub use crate::wav_stream::{AudioDither, AudioEncodeFormat};

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn decode_stereo_wav_returns_interleaved_samples() {
    let path =
        std::env::temp_dir().join(format!("maolan_stereo_decode_{}.wav", std::process::id()));
    write_test_wav_f32(
        &path,
        &[
            0.10, 0.60, //
            0.20, 0.70, //
            0.30, 0.80, //
            0.40, 0.90,
        ],
        2,
        48_000,
    )
    .expect("write test wav");

    let (samples, channels, sample_rate) =
        decode_audio_to_f32_interleaved_sync(&path).expect("decode test wav");
    std::fs::remove_file(&path).expect("remove temporary test file");

    assert_eq!(channels, 2);
    assert_eq!(sample_rate, 48_000);
    assert_eq!(samples.len(), 8);
    for (actual, expected) in samples
        .iter()
        .zip([0.10, 0.60, 0.20, 0.70, 0.30, 0.80, 0.40, 0.90])
    {
        assert!((actual - expected).abs() < 1.0e-6);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn oxideav_decodes_flac_and_mp3() {
    let sample_rate = 44_100u32;
    let channels = 2usize;
    let frames = sample_rate as usize / 10; // 100 ms
    let source: Vec<f32> = (0..frames)
        .flat_map(|i| {
            let s =
                0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin();
            [s, s]
        })
        .collect();

    for (ext, format) in [
        ("flac", AudioEncodeFormat::Flac(16)),
        ("mp3", AudioEncodeFormat::Mp3),
    ] {
        let path = std::env::temp_dir().join(format!(
            "maolan_oxideav_fallback_{}_{}.{}",
            ext,
            std::process::id(),
            ext
        ));
        encode_audio_to_file(
            &path,
            &source,
            channels,
            sample_rate,
            format,
            AudioDither::None,
        )
        .expect("encode test file");

        // Exercise the OxideAV decoder directly.
        let (decoded, out_channels, out_rate) = decode_with_oxideav(&path).expect("oxideav decode");
        std::fs::remove_file(&path).expect("remove temporary test file");

        assert_eq!(out_channels, channels);
        assert_eq!(out_rate, sample_rate);
        assert!(!decoded.is_empty());
        assert!(decoded.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        // Untagged MP3 adds codec delay/padding; just require audible signal.
        let peak = decoded.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
        assert!(peak > 0.2, "{ext}: decoded signal too quiet (peak {peak})");
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn oxideav_decodes_vorbis() {
    let sample_rate = 44_100;
    let pcm: Vec<f32> = (0..4_096)
        .map(|i| 0.4 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin())
        .collect();
    let config = oxideav_vorbis::oggfile::StreamEncoderConfig::new(sample_rate, 1);
    let bytes = oxideav_vorbis::oggfile::encode_pcm_to_ogg(std::slice::from_ref(&pcm), &config)
        .expect("encode Vorbis");
    let path =
        std::env::temp_dir().join(format!("maolan_oxideav_vorbis_{}.ogg", std::process::id()));
    std::fs::write(&path, bytes).expect("write Vorbis");
    let (decoded, channels, rate) =
        decode_audio_to_f32_interleaved_sync(&path).expect("decode Vorbis");
    std::fs::remove_file(&path).expect("remove Vorbis");
    assert_eq!(channels, 1);
    assert_eq!(rate, sample_rate);
    assert!(decoded.iter().all(|sample| sample.is_finite()));
    assert!(decoded.iter().any(|sample| sample.abs() > 0.1));
    let count = pcm.len().min(decoded.len());
    let (dot, expected_energy, decoded_energy) = pcm[..count].iter().zip(&decoded[..count]).fold(
        (0.0_f64, 0.0_f64, 0.0_f64),
        |(dot, expected, actual), (&a, &b)| {
            (
                dot + f64::from(a) * f64::from(b),
                expected + f64::from(a) * f64::from(a),
                actual + f64::from(b) * f64::from(b),
            )
        },
    );
    let correlation = dot / (expected_energy * decoded_energy).sqrt();
    assert!(
        correlation > 0.99,
        "Vorbis decode does not match its source (correlation {correlation})"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn oxideav_decodes_aac_adts() {
    let sample_rate = 44_100;
    let pcm: Vec<i16> = (0..4_096)
        .map(|i| {
            (12_000.0 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin())
                as i16
        })
        .collect();
    let mut encoder =
        oxideav_aac::encoder::StreamEncoder::new(oxideav_aac::encoder::EncoderConfig {
            sample_rate,
            channels: 1,
            bitrate: 128_000,
        })
        .expect("create AAC encoder");
    let bytes = encoder.encode_all(&pcm).expect("encode AAC");
    let path = std::env::temp_dir().join(format!("maolan_oxideav_aac_{}.aac", std::process::id()));
    std::fs::write(&path, bytes).expect("write AAC");
    let (decoded, channels, rate) =
        decode_audio_to_f32_interleaved_sync(&path).expect("decode AAC");
    std::fs::remove_file(&path).expect("remove AAC");
    assert_eq!(channels, 1);
    assert_eq!(rate, sample_rate);
    assert!(decoded.iter().all(|sample| sample.is_finite()));
    assert!(decoded.iter().any(|sample| sample.abs() > 0.1));
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn oxideav_decodes_aac_mp4() {
    let sample_rate = 44_100;
    let pcm = vec![0_i16; 4_096];
    let mut encoder =
        oxideav_aac::encoder::StreamEncoder::new(oxideav_aac::encoder::EncoderConfig {
            sample_rate,
            channels: 1,
            bitrate: 128_000,
        })
        .expect("create AAC encoder");
    let adts = encoder.encode_all(&pcm).expect("encode AAC");
    let mut params = audio_codec_params("aac", 1, sample_rate, SampleFormat::S16, None);
    params.extradata = vec![0x12, 0x08];
    let stream = StreamInfo {
        index: 0,
        time_base: TimeBase::new(1, sample_rate as i64),
        duration: None,
        start_time: Some(0),
        params,
    };
    let path = std::env::temp_dir().join(format!("maolan_oxideav_aac_{}.m4a", std::process::id()));
    let mut mux = oxideav_runtime()
        .containers
        .open_muxer(
            "mp4",
            Box::new(std::fs::File::create(&path).expect("create M4A")),
            std::slice::from_ref(&stream),
        )
        .expect("create MP4 muxer");
    mux.write_header().expect("write MP4 header");
    let mut offset = 0;
    let mut pts = 0;
    while offset < adts.len() {
        let (header, _) =
            oxideav_aac::adts::AdtsHeader::parse(&adts[offset..]).expect("parse ADTS");
        let frame_len = header.aac_frame_length as usize;
        let mut packet = Packet::new(
            0,
            stream.time_base,
            adts[offset + 7..offset + frame_len].to_vec(),
        );
        packet.pts = Some(pts);
        packet.duration = Some(1_024);
        mux.write_packet(&packet).expect("write AAC packet");
        offset += frame_len;
        pts += 1_024;
    }
    mux.write_trailer().expect("write MP4 trailer");
    let (decoded, channels, rate) =
        decode_audio_to_f32_interleaved_sync(&path).expect("decode M4A");
    std::fs::remove_file(&path).expect("remove M4A");
    assert_eq!(channels, 1);
    assert_eq!(rate, sample_rate);
    assert!(decoded.len() >= 4_096);
    assert!(decoded.iter().all(|sample| sample.is_finite()));
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn probe_audio_file_reports_wav_metadata() {
    let sample_rate = 48_000u32;
    let channels = 2usize;
    let frames = 1_000usize;
    let source: Vec<f32> = (0..frames)
        .flat_map(|i| {
            let s =
                0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin();
            [s, s]
        })
        .collect();
    let path = std::env::temp_dir().join(format!("maolan_probe_wav_{}.wav", std::process::id()));
    write_wav_f32(&path, &source, channels, sample_rate).expect("write test wav");

    let info = probe_audio_file(&path).expect("probe wav");
    std::fs::remove_file(&path).expect("remove temporary test file");

    assert_eq!(info.sample_rate, sample_rate);
    assert_eq!(info.channels, channels);
    let probed_frames = info.frames.expect("wav probe should report frames");
    assert!(
        (probed_frames as i64 - frames as i64).abs() <= 1,
        "probed frames {probed_frames} != {frames}"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn probe_audio_file_reports_flac_metadata() {
    let sample_rate = 44_100u32;
    let channels = 1usize;
    let frames = 44_100usize;
    let source: Vec<f32> = (0..frames)
        .map(|i| 0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin())
        .collect();
    let path = std::env::temp_dir().join(format!("maolan_probe_flac_{}.flac", std::process::id()));
    encode_audio_to_file(
        &path,
        &source,
        channels,
        sample_rate,
        AudioEncodeFormat::Flac(16),
        AudioDither::None,
    )
    .expect("encode test flac");

    let info = probe_audio_file(&path).expect("probe flac");
    std::fs::remove_file(&path).expect("remove temporary test file");

    assert_eq!(info.sample_rate, sample_rate);
    assert_eq!(info.channels, channels);
    let probed_frames = info.frames.expect("flac probe should report frames");
    assert!(
        (probed_frames as i64 - frames as i64).abs() <= 1,
        "probed frames {probed_frames} != {frames}"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn streaming_decoder_yields_incremental_flac_chunks() {
    let sample_rate = 44_100u32;
    let channels = 2usize;
    let frames = 20_000usize;
    let source: Vec<f32> = (0..frames)
        .flat_map(|i| {
            let s =
                0.4 * (2.0 * std::f32::consts::PI * 330.0 * i as f32 / sample_rate as f32).sin();
            [s, -s]
        })
        .collect();
    let path = std::env::temp_dir().join(format!(
        "maolan_streaming_decoder_{}.flac",
        std::process::id()
    ));
    encode_audio_to_file(
        &path,
        &source,
        channels,
        sample_rate,
        AudioEncodeFormat::Flac(16),
        AudioDither::None,
    )
    .expect("encode test flac");

    let mut decoder = StreamingDecoder::new(&path).expect("open streaming decoder");
    assert_eq!(decoder.channels(), channels);
    assert_eq!(decoder.sample_rate(), sample_rate);

    let mut total_frames = 0usize;
    let mut chunks = 0usize;
    loop {
        match decoder.next_chunk(4096) {
            Ok(Some(chunk)) => {
                chunks += 1;
                assert!(chunk.len() % channels == 0);
                total_frames += chunk.len() / channels;
                assert!(chunk.iter().all(|s| s.is_finite()));
            }
            Ok(None) => break,
            Err(e) => panic!("streaming decode failed: {e}"),
        }
    }
    std::fs::remove_file(&path).expect("remove temporary test file");

    assert!(chunks > 1, "expected multiple chunks, got {chunks}");
    assert!(
        (total_frames as i64 - frames as i64).abs() <= 8_192,
        "decoded frames {total_frames} far from {frames}"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn streaming_decoder_applies_mp3_gapless_trim() {
    let sample_rate = 48_000u32;
    let frames = sample_rate as usize / 2;
    let burst_period = sample_rate as usize / 4;
    let burst_len = sample_rate as usize / 10;
    let source: Vec<f32> = (0..frames)
        .map(|i| {
            let amplitude = if i % burst_period < burst_len {
                0.6
            } else {
                0.1
            };
            amplitude * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin()
        })
        .collect();
    let path = std::env::temp_dir().join(format!(
        "maolan_streaming_mp3_gapless_{}.mp3",
        std::process::id()
    ));
    let pcm: Vec<i16> = source
        .iter()
        .map(|sample| (sample * f32::from(i16::MAX)) as i16)
        .collect();
    let mut encoder = oxideav_mp3::stream_encoder::Mp3Encoder::new(
        192,
        sample_rate,
        oxideav_mp3::frame::ChannelMode::SingleChannel,
    )
    .expect("create MP3 encoder");
    encoder.enable_info_frame();
    encoder.push_samples(&pcm).expect("encode MP3 samples");
    let mut bytes = Vec::new();
    encoder.finish(&mut bytes).expect("finish MP3");
    std::fs::write(&path, bytes).expect("write test MP3");

    let (sync_decoded, channels, rate) =
        decode_audio_to_f32_interleaved_sync(&path).expect("synchronous MP3 decode");
    assert_eq!((channels, rate), (1, sample_rate));
    assert_eq!(sync_decoded.len(), source.len());

    fn decode_all(decoder: &mut StreamingDecoder) -> Vec<f32> {
        let mut samples = Vec::new();
        while let Some(chunk) = decoder.next_chunk(997).expect("streaming MP3 decode") {
            samples.extend(chunk);
        }
        samples
    }

    let mut decoder = StreamingDecoder::new(&path).expect("open streaming MP3");
    let decoded = decode_all(&mut decoder);
    assert_eq!(decoded.len(), source.len());
    let rms = |samples: &[f32]| {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    };
    assert!(
        rms(&decoded[..480]) > 0.25,
        "MP3 encoder/decoder delay was not removed"
    );
    let onsets: Vec<usize> = decoded
        .chunks(480)
        .map(rms)
        .enumerate()
        .filter(|(i, level)| {
            *level > 0.25
                && (*i == 0 || {
                    let previous = i * 480;
                    rms(&decoded[previous - 480..previous]) <= 0.25
                })
        })
        .map(|(i, _)| i * 480)
        .collect();
    assert_eq!(onsets.len(), 2, "MP3 burst onsets: {onsets:?}");
    assert!((onsets[1] as i64 - burst_period as i64).abs() <= 480);

    decoder.reset().expect("reset streaming MP3");
    assert_eq!(decode_all(&mut decoder), decoded);
    std::fs::remove_file(&path).expect("remove temporary MP3");
}

fn write_test_wav_f32(
    path: &Path,
    samples: &[f32],
    channels: usize,
    sample_rate: u32,
) -> io::Result<()> {
    let bytes_per_sample = 4usize;
    let block_align = (channels * bytes_per_sample) as u16;
    let byte_rate = sample_rate * u32::from(block_align);
    let data_size = samples.len() * bytes_per_sample;
    let riff_size = 36 + data_size as u32;

    let mut file = std::fs::File::create(path)?;
    file.write_all(b"RIFF")?;
    file.write_all(&riff_size.to_le_bytes())?;
    file.write_all(b"WAVE")?;
    file.write_all(b"fmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&3u16.to_le_bytes())?;
    file.write_all(&(channels as u16).to_le_bytes())?;
    file.write_all(&sample_rate.to_le_bytes())?;
    file.write_all(&byte_rate.to_le_bytes())?;
    file.write_all(&block_align.to_le_bytes())?;
    file.write_all(&32u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&(data_size as u32).to_le_bytes())?;
    for sample in samples {
        file.write_all(&sample.to_le_bytes())?;
    }
    Ok(())
}
