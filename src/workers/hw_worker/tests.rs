use super::{Backend, CAPTURE_FRAME_UNKNOWN, HwWorker};
use crate::hw::traits::{HwMidiHub, HwWorkerDriver};
use crate::message::{Action, HwMidiEvent, Message};
use crate::midi::io::MidiEvent;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::channel;

/// Driver whose cycle blocks until the shared stop flag is set,
/// simulating a device stalled mid-cycle (e.g. capture that never
/// becomes readable).
#[derive(Debug)]
struct StallingDriver {
    stop: Arc<AtomicBool>,
}

impl HwWorkerDriver for StallingDriver {
    fn cycle_samples(&self) -> usize {
        1024
    }

    fn sample_rate(&self) -> i32 {
        48_000
    }

    fn run_cycle_for_worker(&mut self) -> Result<(), String> {
        while !self.stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn run_assist_step_for_worker(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    fn stop_signaller(&self) -> Option<Arc<AtomicBool>> {
        Some(self.stop.clone())
    }

    #[cfg(unix)]
    fn capture_fd(&self) -> Option<std::os::fd::RawFd> {
        use std::os::fd::AsRawFd;
        Some(std::fs::File::open("/dev/null").ok()?.as_raw_fd())
    }

    #[cfg(unix)]
    fn playback_fd(&self) -> Option<std::os::fd::RawFd> {
        use std::os::fd::AsRawFd;
        Some(std::fs::File::open("/dev/null").ok()?.as_raw_fd())
    }
}

#[derive(Debug, Default)]
struct NoopMidiHub;

impl HwMidiHub for NoopMidiHub {
    fn read_events_into(&mut self, _out: &mut Vec<HwMidiEvent>) {}

    fn write_events(&mut self, _events: &[HwMidiEvent]) {}
}

#[derive(Debug)]
struct StallingBackend;

impl Backend for StallingBackend {
    type Driver = StallingDriver;
    type MidiHub = NoopMidiHub;

    const LABEL: &'static str = "stalling";
    const WORKER_THREAD_NAME: &'static str = "stalling-worker";
    const ASSIST_THREAD_NAME: &'static str = "stalling-assist";
    const ASSIST_AUTONOMOUS_ENV: &'static str = "MAOLAN_STALLING_ASSIST";
}

#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[tokio::test]
async fn scheduled_midi_output_does_not_block_the_audio_worker() {
    let driver = StallingDriver {
        stop: Arc::new(AtomicBool::new(false)),
    };
    let (_msg_tx, msg_rx) = channel::<Message>(32);
    let (engine_tx, _engine_rx) = channel::<Message>(32);
    let mut worker = HwWorker::<StallingBackend>::new(
        driver,
        NoopMidiHub,
        msg_rx,
        engine_tx,
        Arc::new(AtomicI64::new(CAPTURE_FRAME_UNKNOWN)),
        None,
    );
    worker.playing = true;
    worker.pending_midi_out_events.push(HwMidiEvent {
        device: "out".to_string(),
        event: MidiEvent::new(48_000, vec![0xF8]),
    });

    let start = Instant::now();
    worker.flush_pending_midi_out().await;

    assert!(start.elapsed() < Duration::from_millis(100));
    worker.midi_out_generation.fetch_add(1, Ordering::AcqRel);
}

/// Regression test for the shutdown deadlock: a `Quit` received while a
/// hardware cycle is blocked on device I/O must interrupt the cycle via
/// the driver's stop flag and shut the worker down. Before the fix the
/// message loop could not process `Quit` until the cycle returned, so a
/// stalled cycle deadlocked process exit forever.
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(
        miri,
        not(any(target_os = "freebsd", target_os = "windows", target_os = "macos")),
        any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")
    ),
    ignore = "Miri does not support the inline assembly used to configure denormals"
)]
#[tokio::test]
async fn quit_interrupts_stalled_cycle() {
    let driver = StallingDriver {
        stop: Arc::new(AtomicBool::new(false)),
    };
    let (msg_tx, msg_rx) = channel::<Message>(32);
    let (engine_tx, _engine_rx) = channel::<Message>(32);
    let worker = HwWorker::<StallingBackend>::new(
        driver,
        NoopMidiHub,
        msg_rx,
        engine_tx,
        Arc::new(AtomicI64::new(CAPTURE_FRAME_UNKNOWN)),
        None,
    );
    let handle = tokio::spawn(worker.work());
    // Start a cycle, let it stall, then quit while it is in flight.
    msg_tx.send(Message::TracksFinished).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    msg_tx.send(Message::Request(Action::Quit)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("worker did not shut down after Quit during a stalled cycle")
        .expect("worker task panicked");
}
