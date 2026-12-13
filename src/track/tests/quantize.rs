use super::*;

#[test]
fn quantize_sample_to_boundary_beat() {
    let sample_rate = 48_000.0;
    let bpm = 120.0;
    // One quarter note at 120 BPM, 48 kHz = 24000 samples.
    assert_eq!(
        Track::quantize_sample_to_boundary(
            100,
            crate::message::LaunchQuantization::Beat,
            bpm,
            4,
            4,
            sample_rate
        ),
        24_000
    );
}

#[test]
fn quantize_sample_to_boundary_bar() {
    let sample_rate = 48_000.0;
    let bpm = 120.0;
    // One bar (4 beats) = 96000 samples.
    assert_eq!(
        Track::quantize_sample_to_boundary(
            100,
            crate::message::LaunchQuantization::Bar,
            bpm,
            4,
            4,
            sample_rate
        ),
        96_000
    );
}

#[test]
fn quantize_sample_to_boundary_two_bars() {
    let sample_rate = 48_000.0;
    let bpm = 120.0;
    // Two bars = 192000 samples.
    assert_eq!(
        Track::quantize_sample_to_boundary(
            100,
            crate::message::LaunchQuantization::TwoBars,
            bpm,
            4,
            4,
            sample_rate
        ),
        192_000
    );
}

#[test]
fn quantize_sample_to_boundary_none_returns_input() {
    let sample_rate = 48_000.0;
    let bpm = 120.0;
    assert_eq!(
        Track::quantize_sample_to_boundary(
            12345,
            crate::message::LaunchQuantization::None,
            bpm,
            4,
            4,
            sample_rate
        ),
        12345
    );
}

#[test]
fn quantize_sample_to_boundary_uses_min_bpm_when_zero() {
    // Zero BPM is clamped to 1.0 inside the function, so one beat at 48 kHz
    // becomes 2_880_000 samples and sample 100 rounds up to that boundary.
    assert_eq!(
        Track::quantize_sample_to_boundary(
            100,
            crate::message::LaunchQuantization::Beat,
            0.0,
            4,
            4,
            48_000.0
        ),
        2_880_000
    );
}
