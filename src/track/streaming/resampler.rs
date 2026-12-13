#[cfg(feature = "audio")]
use super::*;
#[cfg(feature = "audio")]
use std::io;
#[cfg(feature = "audio")]
use std::path::PathBuf;
#[cfg(feature = "audio")]
use std::sync::atomic::Ordering;

#[cfg(feature = "audio")]
use rtrb::Producer;
#[cfg(feature = "audio")]
use rubato::{Async, FixedAsync, PolynomialDegree};

#[cfg(feature = "audio")]
pub(super) fn make_resampler(
    engine_rate: usize,
    source_rate: usize,
    channels: usize,
) -> io::Result<Async<f32>> {
    let ratio = engine_rate as f64 / source_rate.max(1) as f64;
    Async::<f32>::new_poly(
        ratio,
        1.5,
        PolynomialDegree::Cubic,
        DECODE_CHUNK_FRAMES,
        channels,
        FixedAsync::Input,
    )
    .map_err(|e| io::Error::other(format!("Failed to create resampler: {e}")))
}

#[cfg(feature = "audio")]
pub(super) fn producer_main(
    path: PathBuf,
    engine_rate: usize,
    source_rate: usize,
    channels: usize,
    mut rings: Vec<Producer<f32>>,
    control: ProducerControl,
    done: std::sync::mpsc::Sender<()>,
) {
    let result = run_producer(
        &path,
        engine_rate,
        source_rate,
        channels,
        &mut rings,
        &control,
    );
    if let Err(e) = result {
        tracing::warn!(
            "Streaming producer for '{}' stopped with error: {e}",
            path.display()
        );
    }
    control.eof.store(true, Ordering::Release);
    release_producer_slot();
    if done.send(()).is_err() {
        tracing::debug!("Streaming producer completion receiver was dropped");
    }
}
