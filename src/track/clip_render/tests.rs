use super::*;

use crate::audio_codec::{AudioDither, AudioEncodeFormat, encode_audio_to_file, write_wav_f32};

fn probe(path: &Path) -> Option<crate::audio_codec::AudioFileInfo> {
    crate::audio_codec::probe_audio_file(path).ok()
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn clip_strategy_engine_rate_wav_uses_seekable_streaming() {
    let path = std::env::temp_dir().join(format!(
        "maolan_strategy_engine_wav_{}.wav",
        std::process::id()
    ));
    let samples: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.01).sin()).collect();
    write_wav_f32(&path, &samples, 1, 48_000).expect("write wav");
    let probed = probe(&path);
    assert_eq!(
        TrackData::choose_clip_strategy(true, probed.as_ref(), 48_000),
        ClipStrategy::SeekableWav
    );
    // A foreign engine rate must not take the seekable path.
    assert_eq!(
        TrackData::choose_clip_strategy(true, probed.as_ref(), 44_100),
        ClipStrategy::Streaming
    );
    std::fs::remove_file(&path).expect("remove temporary test file");
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn clip_strategy_flac_uses_compressed_streaming() {
    let path =
        std::env::temp_dir().join(format!("maolan_strategy_flac_{}.flac", std::process::id()));
    let samples: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.01).sin()).collect();
    encode_audio_to_file(
        &path,
        &samples,
        1,
        48_000,
        AudioEncodeFormat::Flac(16),
        AudioDither::None,
    )
    .expect("write flac");
    let probed = probe(&path);
    assert_eq!(
        TrackData::choose_clip_strategy(false, probed.as_ref(), 48_000),
        ClipStrategy::Streaming
    );
    std::fs::remove_file(&path).expect("remove temporary test file");
}

#[test]
fn clip_strategy_probe_failure_uses_streaming() {
    let path = Path::new("/nonexistent/definitely-missing-file.wav");
    assert_eq!(
        TrackData::choose_clip_strategy(true, None, 48_000),
        ClipStrategy::Streaming
    );
    let _ = path;
}
