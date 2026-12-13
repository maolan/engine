use super::*;
#[cfg(feature = "audio")]
use std::path::Path;
#[cfg(feature = "audio")]
use std::path::PathBuf;
#[cfg(feature = "audio")]
use std::sync::Arc;
use std::sync::atomic::Ordering;
#[cfg(feature = "audio")]
use std::time::Duration;

use super::config::clamp_ring_buffer_multiplier;
#[cfg(feature = "audio")]
use crate::audio_codec::probe_audio_file;

use crate::audio_codec::{AudioDither, AudioEncodeFormat, encode_audio_to_file, write_wav_f32};

fn tone_flac(name: &str, sample_rate: u32, seconds: f64, freq: f32) -> PathBuf {
    let frames = (sample_rate as f64 * seconds) as usize;
    let mono: Vec<f32> = (0..frames)
        .map(|i| 0.5 * (2.0 * std::f32::consts::PI * freq * i as f32 / sample_rate as f32).sin())
        .collect();
    let wav_path = std::env::temp_dir().join(format!("{name}_{}.wav", std::process::id()));
    write_wav_f32(&wav_path, &mono, 1, sample_rate).expect("write tone wav");
    let (decoded, channels, _) =
        crate::audio_codec::decode_audio_to_f32_interleaved_sync(&wav_path)
            .expect("decode tone wav");
    assert_eq!(channels, 1);
    std::fs::remove_file(&wav_path).expect("remove temporary test file");
    let flac_path = std::env::temp_dir().join(format!("{name}_{}.flac", std::process::id()));
    encode_audio_to_file(
        &flac_path,
        &decoded,
        1,
        sample_rate,
        AudioEncodeFormat::Flac(16),
        AudioDither::None,
    )
    .expect("encode tone flac");
    flac_path
}

fn wait_for_frames(buffer: &StreamingClipBuffer, frames: usize, timeout: Duration) -> usize {
    let started = std::time::Instant::now();
    loop {
        let avail = buffer
            .rings
            .iter()
            .filter_map(|ring| ring.lock().ok().map(|consumer| consumer.slots()))
            .min()
            .unwrap_or(0);
        if avail >= frames || started.elapsed() > timeout {
            return avail;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Render a streaming clip through a real `Track` (the same code path
/// the engine runtime uses) and return the peak of the track outputs
/// over the first `cycles` render blocks, paced so the producer thread
/// can keep the rings fed.
fn render_track_peak(path: &Path, cycles: usize) -> f32 {
    use crate::audio::clip::AudioClip;
    use crate::track::Track;

    let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 256, 48_000.0);
    track.set_input_monitor(vec![false; 2]);
    track.set_disk_monitor(vec![true; 2]);
    let mut clip = AudioClip::new(path.to_string_lossy().into_owned(), 0, 48_000 * 240);
    clip.id = "clip-1".to_string();
    clip.fade_enabled = false;
    track.audio.push_clip(clip);
    let mut peak = 0.0f32;
    for cycle in 0..cycles {
        track.rt.transport_sample = cycle * 256;
        track.process();
        for out in track.last_audio_outputs() {
            for &s in out {
                peak = peak.max(s.abs());
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    peak
}

fn stereo_tone_flac(name: &str, sample_rate: u32, seconds: f64, freq: f32) -> PathBuf {
    let frames = (sample_rate as f64 * seconds) as usize;
    let stereo: Vec<f32> = (0..frames)
        .flat_map(|i| {
            let s = 0.5 * (2.0 * std::f32::consts::PI * freq * i as f32 / sample_rate as f32).sin();
            [s, s]
        })
        .collect();
    let flac_path = std::env::temp_dir().join(format!("{name}_{}.flac", std::process::id()));
    encode_audio_to_file(
        &flac_path,
        &stereo,
        2,
        sample_rate,
        AudioEncodeFormat::Flac(16),
        AudioDither::None,
    )
    .expect("encode stereo tone flac");
    flac_path
}

#[test]
#[cfg_attr(miri, ignore = "Miri execution exceeds one minute")]
fn streaming_clip_audible_through_track_render() {
    // Regression test: a 44.1 kHz stereo FLAC (foreign rate → Streaming
    // strategy) must produce audible-level track output. The original bug
    // report was complete silence for exactly this class of file.
    let path = stereo_tone_flac("maolan_stream_track_render", 44_100, 1.0, 440.0);
    let peak = render_track_peak(&path, 188); // ~1s of engine-rate frames
    std::fs::remove_file(&path).expect("remove temporary test file");
    assert!(
        peak > 0.01,
        "streaming clip rendered through Track must be audible (peak {peak})"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem access")]
fn streaming_real_flac_file_audible() {
    let path = PathBuf::from(
        "/home/meka/Files/Music/Guitar/Audioslave - Discography (2002-2006) [FLAC]/[2002] Audioslave/01. Cochise.flac",
    );
    if !path.exists() {
        eprintln!("SKIP: real flac not present");
        return;
    }
    let peak = render_track_peak(&path, 188);
    assert!(
        peak > 0.01,
        "real-world streaming flac must be audible (peak {peak})"
    );
}

#[test]
fn ring_buffer_multiplier_clamps() {
    assert_eq!(clamp_ring_buffer_multiplier(0), 8);
    assert_eq!(clamp_ring_buffer_multiplier(1), 2);
    assert_eq!(clamp_ring_buffer_multiplier(2), 2);
    assert_eq!(clamp_ring_buffer_multiplier(8), 8);
    assert_eq!(clamp_ring_buffer_multiplier(32), 32);
    assert_eq!(clamp_ring_buffer_multiplier(64), 32);
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn streaming_flac_resamples_and_preserves_tone() {
    if let Err(error) = tracing_subscriber::fmt().with_test_writer().try_init() {
        tracing::debug!("Test tracing subscriber was already initialized: {error}");
    }
    let source_rate = 44_100u32;
    let engine_rate = 48_000usize;
    let path = tone_flac("maolan_stream_tone", source_rate, 1.0, 440.0);
    let buffer =
        StreamingClipBuffer::start(&path, engine_rate, 128, 4).expect("start streaming buffer");
    assert_eq!(buffer.channels(), 1);

    let mut collected = Vec::new();
    let mut out = vec![vec![0.0_f32; 1024]; 1];
    let mut from = 0usize;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while collected.len() < engine_rate && std::time::Instant::now() < deadline {
        let avail = wait_for_frames(&buffer, 1, Duration::from_millis(200));
        if avail == 0 {
            if buffer.is_eof() {
                break;
            }
            continue;
        }
        let n = avail.min(out[0].len());
        buffer.read_frames(from, n, &mut out);
        collected.extend_from_slice(&out[0][..n]);
        from += n;
    }
    std::fs::remove_file(&path).expect("remove temporary test file");

    let expected = engine_rate;
    assert!(
        collected.len() >= expected - 50,
        "collected {} frames, expected ~{expected}",
        collected.len()
    );
    assert!(
        collected.iter().all(|s| s.is_finite()),
        "non-finite samples in stream"
    );
    let peak = collected.iter().fold(0.0_f32, |a, &b| a.max(b.abs()));
    assert!(peak > 0.2, "sine peak did not survive (peak {peak})");

    // Compare against a buffered + resampled reference: windowed RMS of
    // the collected stream must track the reference envelope (the tone is
    // constant-amplitude, so every window should carry similar energy).
    let window = 4_800usize;
    let rms: Vec<f32> = collected
        .chunks(window)
        .map(|chunk| (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32).sqrt())
        .collect();
    let mean_rms = rms.iter().sum::<f32>() / rms.len() as f32;
    assert!(mean_rms > 0.2, "mean window RMS too low: {mean_rms}");
    let min_rms = rms.iter().fold(f32::INFINITY, |a, &b| a.min(b));
    // Allow fade-in/out edges and resampler tails to dip, but the body of
    // the clip must stay close to the constant reference envelope.
    let body = &rms[rms.len().min(2)..rms.len().saturating_sub(2)];
    let body_min = body.iter().fold(f32::INFINITY, |a, &b| a.min(b));
    assert!(
        body_min > 0.6 * mean_rms,
        "window RMS envelope diverged: body_min={body_min} mean={mean_rms} min={min_rms}"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn streaming_underrun_silence_fills_and_counts() {
    let path = tone_flac("maolan_stream_underrun", 48_000, 0.2, 440.0);
    let buffer = StreamingClipBuffer::start(&path, 48_000, 8, 2).expect("start streaming buffer");
    buffer.control.stop.store(true, Ordering::Release);
    // Wait for the producer to wind down so the rings stop filling.
    std::thread::sleep(Duration::from_millis(100));

    let mut out = vec![vec![7.0_f32; 512]; 1];
    let avail = buffer
        .rings
        .iter()
        .filter_map(|ring| ring.lock().ok().map(|consumer| consumer.slots()))
        .min()
        .unwrap_or(0);
    let read = buffer.read_frames(0, 512, &mut out);
    std::fs::remove_file(&path).expect("remove temporary test file");

    assert!(read <= avail);
    assert_eq!(
        out[0][read..].iter().filter(|&&s| s == 0.0).count(),
        512 - read
    );
    assert!(
        buffer.underruns() > 0 || read < 512,
        "expected an underrun to be recorded"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn streaming_read_window_at_middle_and_eof() {
    let path = tone_flac("maolan_stream_window", 48_000, 0.2, 440.0);
    let info = probe_audio_file(&path).expect("probe");
    let total = info.frames.expect("flac probe frames") as usize;
    let (_decoded, channels, _) =
        crate::audio_codec::decode_audio_to_f32_interleaved_sync(&path).expect("decode");
    let buffer = StreamingClipBuffer::start(&path, 48_000, 64, 4).expect("start streaming buffer");

    let middle_at = total / 2;
    let middle = buffer.read_window(middle_at, 512).expect("middle window");
    assert_eq!(middle.len(), channels);
    assert!(
        middle.iter().flatten().all(|s| s.is_finite()),
        "non-finite samples in window"
    );
    let peak = middle.iter().flatten().fold(0.0f32, |a, &b| a.max(b.abs()));
    assert!(
        peak > 0.1,
        "middle window must contain signal (peak {peak})"
    );

    let eof_window = buffer
        .read_window(total.saturating_sub(128), 512)
        .expect("eof window");
    assert!(
        eof_window
            .iter()
            .flatten()
            .skip(128 * channels)
            .all(|&s| s == 0.0),
        "expected silence past EOF"
    );
    std::fs::remove_file(&path).expect("remove temporary test file");
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn streaming_offline_reader_resamples_sequential_reads_and_seeks() {
    let path = tone_flac("maolan_stream_offline_rate", 44_100, 1.0, 440.0);
    let buffer = StreamingClipBuffer::start(&path, 48_000, 64, 4).expect("start streaming buffer");
    assert_eq!(buffer.total_frames(), Some(48_000));

    let mut samples = Vec::with_capacity(48_000);
    for start in (0..48_000).step_by(257) {
        let len = (48_000 - start).min(257);
        let window = buffer.read_window(start, len).expect("sequential window");
        samples.extend_from_slice(&window[0]);
    }
    assert_eq!(samples.len(), 48_000);

    let body = &samples[4_800..43_200];
    let rms = (body.iter().map(|sample| sample * sample).sum::<f32>() / body.len() as f32).sqrt();
    assert!(rms > 0.2, "resampled tone is too quiet: RMS={rms}");
    let crossings = body
        .windows(2)
        .filter(|pair| pair[0].is_sign_negative() != pair[1].is_sign_negative())
        .count();
    let frequency = crossings as f32 * 48_000.0 / (2.0 * body.len() as f32);
    assert!(
        (frequency - 440.0).abs() < 2.0,
        "offline reader returned the wrong sample rate: {frequency} Hz"
    );

    let restarted = buffer.read_window(0, 1_024).expect("restart window");
    for (actual, expected) in restarted[0].iter().zip(&samples) {
        assert!((actual - expected).abs() < 1.0e-6);
    }
    std::fs::remove_file(&path).expect("remove temporary test file");
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn streaming_offline_track_render_does_not_use_realtime_rings() {
    use crate::audio::clip::AudioClip;
    use crate::track::{AudioClipBuffer, Track};

    let path = stereo_tone_flac("maolan_stream_offline_rings", 44_100, 0.2, 440.0);
    let stream = Arc::new(
        StreamingClipBuffer::start(&path, 48_000, 256, 2).expect("start streaming buffer"),
    );
    stream.control.stop.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_millis(100));
    for ring in &stream.rings {
        let mut consumer = ring.lock().expect("ring lock");
        while consumer.pop().is_ok() {}
    }

    let clip_name = path.to_string_lossy().into_owned();
    let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 256, 48_000.0);
    track.set_input_monitor(vec![false; 2]);
    track.set_disk_monitor(vec![true; 2]);
    let mut clip = AudioClip::new(clip_name.clone(), 0, 9_600);
    clip.id = "clip-1".to_string();
    clip.fade_enabled = false;
    track.audio.push_clip(clip);
    track.insert_audio_clip_buffer_for_test(
        &clip_name,
        Arc::new(AudioClipBuffer::Streaming(stream)),
    );
    track.offline_random_access.store(true, Ordering::Relaxed);
    track.rt.transport_sample = 0;
    track.process();

    let peak = track
        .last_audio_outputs()
        .iter()
        .flatten()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    std::fs::remove_file(&path).expect("remove temporary test file");
    assert!(
        peak > 0.01,
        "offline render depended on empty real-time rings (peak {peak})"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn streaming_seek_restarts_decode() {
    let path = tone_flac("maolan_stream_seek", 48_000, 0.5, 440.0);
    let buffer = StreamingClipBuffer::start(&path, 48_000, 64, 4).expect("start streaming buffer");

    let mut out = vec![vec![0.0_f32; 256]; 1];
    buffer.read_frames(0, 256, &mut out);
    assert!(wait_for_frames(&buffer, 1, Duration::from_secs(5)) > 0);

    // A non-sequential read posts a seek; the producer restarts decoding
    // from the file start and discards up to the target frame, after
    // which the rings fill again.
    let seek_target = 4_000usize;
    buffer.read_frames(seek_target, 256, &mut out);
    assert!(
        wait_for_frames(&buffer, 1, Duration::from_secs(10)) > 0,
        "producer did not resume after seek"
    );
    std::fs::remove_file(&path).expect("remove temporary test file");
}
