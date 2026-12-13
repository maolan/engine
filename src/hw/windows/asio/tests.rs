use super::*;

fn startup_shared(started: bool) -> Arc<OutputShared> {
    Arc::new(OutputShared {
        gate: Mutex::new(OutputGate {
            stopped: false,
            started,
        }),
        condvar: Condvar::new(),
        playing: AtomicBool::new(false),
        xruns: AtomicUsize::new(0),
        idle_timeout: Duration::ZERO,
    })
}

#[test]
fn startup_accepts_callback_before_wait() {
    let shared = startup_shared(true);
    assert!(wait_for_stream_start(&shared, Duration::ZERO).is_ok());
}

#[test]
fn startup_reports_missing_callback() {
    let shared = startup_shared(false);
    assert_eq!(
        wait_for_stream_start(&shared, Duration::ZERO).unwrap_err(),
        "Timed out waiting for ASIO stream startup (no buffer switch)"
    );
}

#[test]
fn startup_allows_callback_after_running_watchdog_interval() {
    let shared = startup_shared(false);
    let callback_shared = shared.clone();
    let callback = std::thread::spawn(move || {
        std::thread::sleep(queue_wait_timeout(1024, 48_000) + Duration::from_millis(100));
        callback_shared.gate.lock().unwrap().started = true;
        callback_shared.condvar.notify_all();
    });
    let result = wait_for_stream_start(&shared, STARTUP_TIMEOUT);
    callback.join().unwrap();
    assert!(result.is_ok());
}

#[test]
fn strip_prefix_only_when_present() {
    assert_eq!(strip_asio_prefix("asio:ASIO4ALL v2"), "ASIO4ALL v2");
    assert_eq!(strip_asio_prefix("ASIO4ALL v2"), "ASIO4ALL v2");
    assert_eq!(strip_asio_prefix("asio:"), "");
}

#[test]
fn asio_device_id_detection() {
    assert!(is_asio_device_id("asio:Foo"));
    assert!(!is_asio_device_id("wasapi:Foo"));
    assert!(!is_asio_device_id("default"));
}

#[test]
fn choose_channels_mirrors_alsa_convention() {
    // Explicit request wins, capped by the device.
    assert_eq!(choose_channels(8, 4), 4);
    assert_eq!(choose_channels(2, 4), 2);
    // Zero requests the stereo default, capped by the device.
    assert_eq!(choose_channels(8, 0), 2);
    assert_eq!(choose_channels(1, 0), 1);
    assert_eq!(choose_channels(0, 0), 0);
}

#[test]
fn queue_wait_timeout_scales_with_period() {
    // Below the floor: everyday periods get the fixed 500 ms floor.
    assert_eq!(queue_wait_timeout(512, 48_000), Duration::from_millis(500));
    assert_eq!(queue_wait_timeout(8192, 48_000), Duration::from_millis(500));
    // Rate is part of the computation: 2 * 42.6 ms stays floored.
    assert_eq!(queue_wait_timeout(2048, 96_000), Duration::from_millis(500));
    // Huge periods: 2 * 341 ms exceeds the floor and wins.
    assert_eq!(
        queue_wait_timeout(16_384, 48_000),
        Duration::from_millis(682)
    );
}
