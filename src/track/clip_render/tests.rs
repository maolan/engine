use super::*;
use crate::audio_codec::write_wav_f32;

fn tone_wav(name: &str, sample_rate: u32, frames: usize) -> (PathBuf, Vec<f32>) {
    let samples: Vec<f32> = (0..frames).map(|i| (i as f32 * 0.01).sin()).collect();
    let path = std::env::temp_dir().join(format!("{name}_{}.wav", std::process::id()));
    write_wav_f32(&path, &samples, 1, sample_rate).expect("write wav");
    (path, samples)
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn preload_decodes_and_resamples_into_immutable_buffer() {
    let (path, _) = tone_wav("maolan_preload_resample", 44_100, 4_410);
    let mut track = Track::new("t".into(), 1, 1, 0, 0, 256, 48_000.0);
    track.audio.push_clip(AudioClip::new(
        path.to_string_lossy().into_owned(),
        0,
        4_800,
    ));
    track.preload_audio_clip_cache();
    let buffer = track
        .rt
        .audio_clip_cache
        .get(&path.to_string_lossy())
        .expect("preloaded buffer");
    let AudioClipBuffer::Buffered { channels, samples } = buffer.as_ref() else {
        panic!("preload should produce an immutable decoded buffer");
    };
    assert_eq!(*channels, 1);
    assert!(
        samples.len() >= 4_800,
        "resampled length was {}",
        samples.len()
    );
    std::fs::remove_file(path).expect("remove temporary test file");
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn overlapping_references_to_one_file_do_not_share_a_playback_cursor() {
    let (path, source) = tone_wav("maolan_overlapping_source", 48_000, 1_024);
    let name = path.to_string_lossy().into_owned();
    let mut track = Track::new("t".into(), 1, 1, 0, 0, 256, 48_000.0);
    let mut first = AudioClip::new(name.clone(), 0, 256);
    first.fade_enabled = false;
    let mut second = AudioClip::new(name, 128, 384);
    second.offset = 100;
    second.fade_enabled = false;
    track.audio.set_clips(vec![first, second]);
    track.preload_audio_clip_cache();

    let mut output = [0.0_f32; 256];
    track.mix_clip_audio_into_input_buffers(&mut [&mut output]);
    for (frame, actual) in output.into_iter().enumerate() {
        let expected = if frame < 128 {
            source[frame]
        } else {
            source[frame] + source[100 + frame - 128]
        };
        assert!(
            (actual - expected).abs() < 1.0e-6,
            "frame {frame}: {actual} != {expected}"
        );
    }
    std::fs::remove_file(path).expect("remove temporary test file");
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn repeated_seek_reads_return_the_same_samples_without_underruns() {
    let (path, source) = tone_wav("maolan_buffered_seek", 48_000, 2_048);
    let name = path.to_string_lossy().into_owned();
    let mut track = Track::new("t".into(), 1, 1, 0, 0, 256, 48_000.0);
    let mut clip = AudioClip::new(name, 0, 2_048);
    clip.fade_enabled = false;
    track.audio.push_clip(clip);
    track.preload_audio_clip_cache();

    for position in [1_024, 0, 1_024] {
        track.rt.transport_sample = position;
        let mut output = [0.0_f32; 256];
        track.mix_clip_audio_into_input_buffers(&mut [&mut output]);
        assert_eq!(output.as_slice(), &source[position..position + 256]);
    }
    std::fs::remove_file(path).expect("remove temporary test file");
}
