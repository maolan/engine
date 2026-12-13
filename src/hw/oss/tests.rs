use super::driver::HwDriver;
use super::ioctl::{OssCount, oss_current_iptr, oss_current_optr};
use super::position::stream_frame;
use crate::hw::traits::HwWorkerDriver;

fn ptr_counts(driver: &HwDriver) -> (i64, i64) {
    let mut iptr = OssCount::default();
    let mut optr = OssCount::default();
    unsafe {
        oss_current_iptr(driver.input_fd(), &mut iptr).expect("capture position");
        oss_current_optr(driver.output_fd(), &mut optr).expect("playback position");
    }
    (
        stream_frame(&iptr, true).unwrap(),
        stream_frame(&optr, false).unwrap(),
    )
}

/// Full transport sequence on a real device (default /dev/dsp5, override
/// with OSS_TEST_DEVICE; skips when unavailable): play (cycles flow,
/// capture and playback DMA run) -> stop (NEW INVARIANT: playback DMA
/// keeps running — no trigger ioctls on stop — and the zero-fill writes
/// silence into the ring; zeros drain as silence and, with no cycles
/// requested while stopped, nothing overwrites them) -> play again
/// (cycles return to block rate immediately — no halt/resync stall) ->
/// stop again. Readable proxies (the hardware refuses a ring read-back
/// mapping): DMA advancing during stop, and post-resume cycles at block
/// rate with no underrun accumulation.
#[cfg_attr(
    all(miri, target_os = "freebsd"),
    ignore = "Syscall open is not supported by Miri"
)]
#[test]
fn play_stop_play_stop_keeps_dma_healthy() {
    let device = std::env::var("OSS_TEST_DEVICE").unwrap_or_else(|_| "/dev/dsp5".to_string());
    let Ok(mut driver) = HwDriver::new(&device, 48_000, 32) else {
        eprintln!("OSS test device {device} unavailable; skipping");
        return;
    };
    eprintln!("start_duplex_sync={}", driver.start_duplex_sync());
    let nap = std::time::Duration::from_millis(250);

    let run_cycles = |driver: &mut HwDriver, n: usize, what: &str| {
        for i in 0..n {
            driver
                .run_cycle_for_worker()
                .unwrap_or_else(|e| panic!("{what} cycle {i}: {e}"));
        }
    };

    // Play.
    driver.set_playing(true);
    run_cycles(&mut driver, 10, "play");
    let (i0, o0) = ptr_counts(&driver);
    std::thread::sleep(nap);
    let (i1, o1) = ptr_counts(&driver);
    assert!(i1 > i0, "play: capture DMA not advancing");
    assert!(o1 > o0, "play: playback DMA not advancing");

    // Stop: no trigger ioctls — both DMA directions keep running, the
    // ring is kept silent by the zero-fill (zeros drain as silence; no
    // cycles run while stopped, so nothing overwrites them).
    driver.set_playing(false);
    driver.zero_fill_hw_buffers();
    let (i2, o2) = ptr_counts(&driver);
    std::thread::sleep(nap);
    let (i3, o3) = ptr_counts(&driver);
    assert!(
        o3 > o2,
        "stop: playback DMA halted (trigger ioctl leaked back in)"
    );
    assert!(
        i3 > i2,
        "stop: capture DMA halted (trigger ioctl leaked back in)"
    );

    // Resume: cycles must return to block rate immediately (no halt ->
    // no resync stall).
    driver.set_playing(true);
    let block_ms = (driver.cycle_samples() as u64 * 1000) / driver.sample_rate() as u64;
    for i in 0..10 {
        let t0 = std::time::Instant::now();
        driver
            .run_cycle_for_worker()
            .unwrap_or_else(|e| panic!("resume cycle {i}: {e}"));
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(block_ms * 3),
            "resume cycle {i} stalled ({}ms, block {block_ms}ms)",
            t0.elapsed().as_millis()
        );
    }
    let (i4, o4) = ptr_counts(&driver);
    std::thread::sleep(nap);
    let (i5, o5) = ptr_counts(&driver);
    assert!(o5 > o4, "resume: playback DMA not advancing");
    assert!(i5 > i4, "resume: capture DMA stalled");

    // Stop again.
    driver.set_playing(false);
    driver.zero_fill_hw_buffers();
    let (_i6, o6) = ptr_counts(&driver);
    std::thread::sleep(nap);
    let (_i7, o7) = ptr_counts(&driver);
    assert!(o7 > o6, "stop-again: playback DMA halted");
}
