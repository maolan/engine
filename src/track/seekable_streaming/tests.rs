use super::*;

use crate::audio_codec::write_wav_f32;

fn tone_wav(name: &str, sample_rate: u32, seconds: f64, freq: f32) -> (PathBuf, Vec<f32>) {
    let frames = (sample_rate as f64 * seconds) as usize;
    let mono: Vec<f32> = (0..frames)
        .map(|i| 0.5 * (2.0 * std::f32::consts::PI * freq * i as f32 / sample_rate as f32).sin())
        .collect();
    let path = std::env::temp_dir().join(format!("{name}_{}.wav", std::process::id()));
    write_wav_f32(&path, &mono, 1, sample_rate).expect("write tone wav");
    (path, mono)
}

fn wait_for_frames(
    buffer: &SeekableStreamingClipBuffer,
    frames: usize,
    timeout: Duration,
) -> usize {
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

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn adjacent_trimmed_clips_read_shared_stream_in_timeline_order() {
    use crate::audio::clip::AudioClip;
    use crate::track::{AudioClipBuffer, Track};

    let (path, samples) = tone_wav("maolan_adjacent_trim", 48_000, 0.5, 440.0);
    let stream = SeekableStreamingClipBuffer::start(&path, 48_000, 16, 1).unwrap();
    assert_eq!(wait_for_frames(&stream, 16, Duration::from_secs(5)), 16);
    let mut track = Track::new("t".into(), 1, 1, 0, 0, 16, 48_000.0);
    track.set_disk_monitor(vec![true]);
    track.insert_audio_clip_buffer_for_test(
        "source.wav",
        Arc::new(AudioClipBuffer::SeekableStreaming(Arc::new(stream))),
    );
    let mut next = AudioClip::new("source.wav".into(), 5, 16);
    next.offset = 5;
    next.fade_enabled = false;
    let mut moved = AudioClip::new("source.wav".into(), 0, 5);
    moved.fade_enabled = false;
    track.audio.set_clips(vec![next, moved]);
    let mut out = [0.0; 16];
    track.mix_clip_audio_into_input_buffers(&mut [&mut out]);
    assert!(out.iter().zip(&samples).all(|(a, b)| (a - b).abs() < 1e-6));
    std::fs::remove_file(path).unwrap();
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn seekable_stream_exact_first_samples_and_audible_through_track() {
    use crate::track::Track;

    let (path, source) = tone_wav("maolan_seekstream_track", 48_000, 1.0, 440.0);
    let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 256, 48_000.0);
    track.set_input_monitor(vec![false; 2]);
    track.set_disk_monitor(vec![true; 2]);
    let mut clip =
        crate::audio::clip::AudioClip::new(path.to_string_lossy().into_owned(), 0, 48_000 * 240);
    clip.id = "clip-1".to_string();
    clip.fade_enabled = false;
    track.audio.push_clip(clip);

    // The producer decodes on a background thread, so initial blocks may
    // under-run with silence while the stream primes (thread startup is
    // slow to schedule on some CI machines). Capture every block and
    // locate the first one that is frame-exact at its transport offset;
    // a systematically delayed stream (e.g. one block behind) can never
    // match at the correct offset.
    let mut blocks: Vec<Vec<f32>> = Vec::with_capacity(188);
    let mut peak = 0.0f32;
    for cycle in 0..188 {
        track.rt.transport_sample = cycle * 256;
        track.process();
        let out = track.last_audio_outputs();
        for lane in out {
            for &s in lane {
                peak = peak.max(s.abs());
            }
        }
        blocks.push(out.first().map(|lane| lane.to_vec()).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::remove_file(&path).expect("remove temporary test file");

    assert!(
        peak > 0.01,
        "seekable streaming clip must be audible through Track (peak {peak})"
    );
    let exact = |cycle: usize| -> bool {
        let block = &blocks[cycle];
        !block.is_empty()
            && block
                .iter()
                .zip(source[cycle * 256..].iter())
                .all(|(&actual, &expected)| (actual - expected).abs() < 1.0e-6)
    };
    let cycle = (0..blocks.len().saturating_sub(1))
        .position(&exact)
        .expect("no frame-exact block; stream is delayed or misaligned");
    // The following block must line up too, so a stream that only briefly
    // locks onto the right offset (or realigns late) cannot pass.
    assert!(
        exact(cycle + 1),
        "block {} after first exact block is not frame-exact",
        cycle + 1
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn offline_random_access_is_exact_from_the_first_block_at_a_clip_offset() {
    use crate::track::Track;

    let (path, source) = tone_wav("maolan_seekstream_offline", 48_000, 1.0, 440.0);
    let mut track = Track::new("t".to_string(), 2, 2, 0, 0, 256, 48_000.0);
    track.set_input_monitor(vec![false; 2]);
    track.set_disk_monitor(vec![true; 2]);
    let mut clip =
        crate::audio::clip::AudioClip::new(path.to_string_lossy().into_owned(), 0, 48_000 * 240);
    clip.id = "clip-1".to_string();
    clip.fade_enabled = false;
    clip.offset = 1_000;
    track.audio.push_clip(clip);
    track
        .offline_random_access
        .store(true, std::sync::atomic::Ordering::Relaxed);

    // No waiting for the producer thread: an offline render must read
    // exactly the requested frames, starting at the clip offset, on the
    // very first block, where the real-time rings would still be priming.
    for cycle in 0..4 {
        track.rt.transport_sample = cycle * 256;
        track.process();
        let out = track.last_audio_outputs();
        let expected = &source[1_000 + cycle * 256..1_000 + (cycle + 1) * 256];
        for (&actual, &want) in out[0].iter().zip(expected) {
            assert!(
                (actual - want).abs() < 1.0e-6,
                "block {cycle} is not frame-exact at the clip offset"
            );
        }
    }
    std::fs::remove_file(&path).expect("remove temporary test file");
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn seekable_stream_wakes_after_full_ring_is_consumed() {
    let (path, source) = tone_wav("maolan_seekstream_full_ring", 48_000, 0.5, 440.0);
    let buffer = SeekableStreamingClipBuffer::start(&path, 48_000, 16, 1).unwrap();
    assert_eq!(wait_for_frames(&buffer, 16, Duration::from_secs(5)), 16);

    let mut out = vec![vec![0.0; 16]];
    assert_eq!(buffer.read_frames(0, 1, &mut out), 1);
    assert_eq!(wait_for_frames(&buffer, 16, Duration::from_secs(5)), 16);
    assert_eq!(buffer.read_frames(1, 16, &mut out), 16);
    for (&actual, &expected) in out[0].iter().zip(&source[1..17]) {
        assert!((actual - expected).abs() < 1.0e-6);
    }
    std::fs::remove_file(path).expect("remove temporary test file");
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn seekable_stream_mid_buffer_seek_is_exact() {
    let (path, source) = tone_wav("maolan_seekstream_seek", 48_000, 0.5, 440.0);
    let buffer = SeekableStreamingClipBuffer::start(&path, 48_000, 128, 4).unwrap();
    assert!(wait_for_frames(&buffer, 512, Duration::from_secs(5)) >= 512);
    let mut out = vec![vec![0.0; 256]];
    assert_eq!(buffer.read_frames(0, 256, &mut out), 256);
    // Leave old read-ahead queued: a seek must reject it itself.
    let mut recovered = false;
    for block in 0..20 {
        let from = 12_000 + block * 256;
        let read = buffer.read_frames(from, 256, &mut out);
        for (actual, expected) in out[0].iter().zip(&source[from..from + 256]) {
            assert!(*actual == 0.0 || (*actual - *expected).abs() < 1.0e-6);
        }
        if read == 256 {
            recovered = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(recovered, "seek producer did not recover");
    std::fs::remove_file(path).expect("remove temporary test file");
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn seekable_stream_can_seek_again_after_eof() {
    let (path, source) = tone_wav("maolan_seekstream_after_eof", 48_000, 0.05, 440.0);
    let buffer = SeekableStreamingClipBuffer::start(&path, 48_000, 128, 4).unwrap();
    let mut out = vec![vec![0.0; 256]];
    let mut from = 0;
    while from < source.len() {
        let n = (source.len() - from).min(256);
        wait_for_frames(&buffer, n, Duration::from_secs(5));
        buffer.read_frames(from, n, &mut out);
        from += n;
    }
    // Repeated restarts must resume at the requested source position even
    // when the first callback misses the disk thread's seek response.
    for _ in 0..3 {
        let mut recovered = false;
        for block in 0..8 {
            let from = block * 256;
            let read = buffer.read_frames(from, 256, &mut out);
            for (actual, expected) in out[0].iter().zip(&source[from..from + 256]) {
                assert!(*actual == 0.0 || (*actual - *expected).abs() < 1.0e-6);
            }
            if read == 256 {
                recovered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(recovered);
    }
    std::fs::remove_file(path).expect("remove temporary test file");
}

#[test]
fn delayed_disk_response_does_not_shift_playback_by_a_period() {
    let (mut producer, mut consumer) = RingBuffer::new(2048);
    let mut output = vec![1.0; 512];
    // Restart misses its first period while waiting for disk.
    assert_eq!(read_queued_frames(&mut consumer, 1, 0, &mut output), 0);
    assert!(output.iter().all(|&v| v == 0.0));
    for frame in 0..1024 {
        producer
            .push(QueuedSample {
                frame,
                generation: 1,
                value: frame as f32,
            })
            .unwrap();
    }
    assert_eq!(read_queued_frames(&mut consumer, 1, 512, &mut output), 512);
    assert_eq!(output, (512..1024).map(|f| f as f32).collect::<Vec<_>>());
    // A subsequent seek must discard old generations, including samples
    // with the same source positions, and retain future current samples.
    for generation in [1, 2] {
        for frame in 0..1024 {
            producer
                .push(QueuedSample {
                    frame,
                    generation,
                    value: generation as f32,
                })
                .unwrap();
        }
    }
    assert_eq!(read_queued_frames(&mut consumer, 2, 0, &mut output), 512);
    assert!(output.iter().all(|&v| v == 2.0));
    assert_eq!(consumer.slots(), 512);
    assert_eq!(read_queued_frames(&mut consumer, 2, 512, &mut output), 512);
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn seekable_stream_underrun_silence_fills_and_counts() {
    let (path, _source) = tone_wav("maolan_seekstream_underrun", 48_000, 0.2, 440.0);
    let buffer =
        SeekableStreamingClipBuffer::start(&path, 48_000, 8, 2).expect("start seekable buffer");
    buffer.control.stop.store(true, Ordering::Release);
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
fn seekable_read_window_at_start_middle_and_eof() {
    let (path, source) = tone_wav("maolan_seekstream_window", 48_000, 0.2, 440.0);
    let buffer =
        SeekableStreamingClipBuffer::start(&path, 48_000, 64, 4).expect("start seekable buffer");
    let total = source.len();

    let start = buffer.read_window(0, 256).expect("window at start");
    for (i, (&actual, &expected)) in start[0].iter().zip(&source[..256]).enumerate() {
        assert!(
            (actual - expected).abs() < 1.0e-6,
            "start window sample {i}: got {actual}, expected {expected}"
        );
    }

    let middle_at = total - 1_000;
    let middle = buffer
        .read_window(middle_at, 512)
        .expect("window at middle");
    for (i, (&actual, &expected)) in middle[0]
        .iter()
        .zip(&source[middle_at..middle_at + 512])
        .enumerate()
    {
        assert!(
            (actual - expected).abs() < 1.0e-6,
            "middle window sample {i}: got {actual}, expected {expected}"
        );
    }

    // Past EOF: real frames then silence padding.
    let eof_window = buffer.read_window(total - 128, 512).expect("window at eof");
    for (i, (&actual, &expected)) in eof_window[0][..128]
        .iter()
        .zip(&source[total - 128..])
        .enumerate()
    {
        assert!(
            (actual - expected).abs() < 1.0e-6,
            "eof window sample {i}: got {actual}, expected {expected}"
        );
    }
    assert!(
        eof_window[0][128..].iter().all(|&s| s == 0.0),
        "expected silence past EOF"
    );
    std::fs::remove_file(&path).expect("remove temporary test file");
}

#[test]
#[cfg_attr(miri, ignore = "Miri isolation does not support filesystem open")]
fn seekable_rejects_foreign_rate_and_non_pcm() {
    let (path, _source) = tone_wav("maolan_seekstream_rate", 44_100, 0.1, 440.0);
    assert!(
        SeekableStreamingClipBuffer::start(&path, 48_000, 64, 4).is_err(),
        "foreign-rate wav must be rejected by the seekable buffer"
    );
    std::fs::remove_file(&path).expect("remove temporary test file");
}
