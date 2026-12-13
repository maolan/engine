use super::Engine;

#[test]
fn calibration_splits_rounded_total_equally_with_odd_frame_for_playback() {
    use crate::mtdm::{IoDelayReport, IoDelayStatus};
    let mut report = IoDelayReport {
        status: IoDelayStatus::Resolved,
        delay_frames: 1217.574,
        error: 0.004,
        inverted: false,
        final_report: false,
    };
    assert_eq!(Engine::calibrated_io_latencies(report), Some((609, 609)));
    report.delay_frames = 100.2;
    assert_eq!(Engine::calibrated_io_latencies(report), Some((50, 50)));
    report.delay_frames = 799.0;
    assert_eq!(Engine::calibrated_io_latencies(report), Some((399, 400)));
    report.delay_frames = 1.0;
    assert_eq!(Engine::calibrated_io_latencies(report), Some((0, 1)));
    report.delay_frames = 0.0;
    assert_eq!(Engine::calibrated_io_latencies(report), Some((0, 0)));
    for invalid in [f64::NAN, f64::INFINITY, -1.0, usize::MAX as f64] {
        report.delay_frames = invalid;
        assert_eq!(Engine::calibrated_io_latencies(report), None);
    }
    report.delay_frames = 1217.574;
    for status in [IoDelayStatus::Collecting, IoDelayStatus::BelowThreshold] {
        report.status = status;
        assert_eq!(Engine::calibrated_io_latencies(report), None);
    }
}

#[test]
fn discard_seed_uses_first_valid_capture_frame_when_reported() {
    // 480 frames captured ahead of the transport position: the first 480
    // captured frames of the take are not yet valid and must be dropped.
    assert_eq!(Engine::record_discard_seed(Some(480), 0, 256, 128), 480);
    // The discard never extends before the transport position.
    assert_eq!(Engine::record_discard_seed(Some(100), 480, 256, 128), 0);
}

#[test]
fn discard_seed_falls_back_to_buffer_plus_input_latency() {
    // No validity signal (e.g. JACK2): buffer size + input latency.
    assert_eq!(Engine::record_discard_seed(None, 10_000, 256, 128), 384);
    assert_eq!(Engine::record_discard_seed(None, 0, 0, 0), 0);
}

#[test]
fn discard_seed_is_clamped_to_capture_buffer_capacity() {
    // OSS GETIPTR counts since device open and keeps advancing while the
    // transport is stopped: after a stop/rewind the raw seed is in the
    // millions and would swallow the whole take. At most one capture
    // buffer can still be pending, so the seed is bounded by it.
    let raw = Engine::record_discard_seed(Some(28_800_000), 0, 256, 128);
    assert_eq!(Engine::clamp_record_discard_seed(raw, 8192), 8192);
    // A small legitimate seed passes through untouched.
    assert_eq!(Engine::clamp_record_discard_seed(480, 8192), 480);
    // Unknown capacity (cap 0) disables the clamp.
    assert_eq!(Engine::clamp_record_discard_seed(raw, 0), raw);
}

#[test]
fn segment_discard_split_shifts_start_and_offset_like_the_flush_trim() {
    // 100 frames to drop from a 256-frame segment starting at transport
    // sample 1000 with capture offset 0: the take starts 100 samples
    // later, matching the retained samples in the capture buffer.
    let (skip, start, offset, keep) = Engine::segment_discard_split(100, 1000, 0, 256);
    assert_eq!(skip, 100);
    assert_eq!(start, 1100);
    assert_eq!(offset, 100);
    assert_eq!(keep, 156);
}

#[test]
fn segment_discard_split_caps_at_segment_len() {
    let (skip, start, offset, keep) = Engine::segment_discard_split(500, 1000, 0, 256);
    assert_eq!(skip, 256);
    assert_eq!(start, 1256);
    assert_eq!(offset, 256);
    assert_eq!(keep, 0);
}

#[test]
fn discard_counter_survives_across_segments_within_a_take() {
    // A 384-frame discard across two 256-frame segments (e.g. a loop wrap
    // mid-cycle): the first segment is fully consumed, the second keeps
    // its tail after the counter runs dry.
    let mut discard = 384_usize;
    let (skip, _start, _offset, keep) = Engine::segment_discard_split(discard, 0, 0, 256);
    discard -= skip;
    assert_eq!((skip, keep), (256, 0));
    assert_eq!(discard, 128);
    let (skip, start, _offset, keep) = Engine::segment_discard_split(discard, 256, 256, 256);
    discard -= skip;
    assert_eq!((skip, start, keep), (128, 384, 128));
    assert_eq!(discard, 0);
}
