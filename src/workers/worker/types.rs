use crate::{
    message::{Action, Message},
    state::TrackHandle,
};
use rubato::Resampler as _;
use tokio::sync::mpsc::{Receiver, Sender};

/// Switches the tracks an offline render reads to independent clip readers
/// for as long as it lives, and back to the real-time streaming rings when
/// dropped, whichever way the render ends (finished, canceled or failed).
pub(super) struct OfflineClipReads<'a>(&'a [TrackHandle]);

impl<'a> OfflineClipReads<'a> {
    pub(super) fn new(tracks: &'a [TrackHandle]) -> Self {
        for track in tracks {
            track
                .offline_random_access
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Self(tracks)
    }
}

impl Drop for OfflineClipReads<'_> {
    fn drop(&mut self) {
        for track in self.0 {
            track
                .offline_random_access
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

pub(crate) struct NodeJobResult {
    pub(crate) worker_id: usize,
    pub(crate) epoch: u64,
    pub(crate) node: u32,
    pub(crate) parameter_updates: Vec<Action>,
    pub(crate) latency_changed: bool,
}

/// Reusable per-node scratch buffers. A node rebuilds each buffer with
/// `clear` + `extend` before use, so the steady state performs no
/// allocations on the RT path. The reference-carrying buffers hold slices
/// derived from the render-plan arena via unsafe pointer dereferences; they
/// are only valid for the duration of the node call that filled them and
/// must never be read afterwards.
#[derive(Default)]
pub(super) struct NodeScratch {
    pub(super) input_ptrs: Vec<*mut Vec<f32>>,
    pub(super) output_ptrs: Vec<*mut Vec<f32>>,
    pub(super) inputs_mut: Vec<&'static mut [f32]>,
    pub(super) inputs_shared: Vec<&'static [f32]>,
    pub(super) outputs_mut: Vec<&'static mut [f32]>,
    pub(super) source_buffers: Vec<(usize, &'static [f32], usize)>,
}

#[derive(Debug)]
pub struct Worker {
    pub(super) id: usize,
    pub(super) rx: Receiver<Message>,
    pub(super) tx: Sender<Message>,
    pub(super) realtime_priority: i32,
}

/// Write a freeze/offline-bounce WAV file, or fail when codec support is
/// compiled out.
#[cfg(feature = "audio")]
pub(super) fn write_freeze_wav(
    path: &std::path::Path,
    samples: &[f32],
    channels: usize,
    sample_rate: u32,
) -> Result<(), String> {
    crate::audio_codec::write_wav_f32(path, samples, channels, sample_rate)
        .map_err(|e| e.to_string())
}

#[cfg(not(feature = "audio"))]
pub(super) fn write_freeze_wav(
    path: &std::path::Path,
    samples: &[f32],
    channels: usize,
    sample_rate: u32,
) -> Result<(), String> {
    let _ = (path, samples, channels, sample_rate);
    Err("audio codec support is disabled (enable the `audio` cargo feature)".to_string())
}

/// Per-stem output encoder. The full `StreamingEncoder` (WAV + FLAC +
/// Ogg-FLAC + MP3) with the `audio` feature; WAV-only without it, matching
/// `write_freeze_wav`'s gating.
#[cfg(feature = "audio")]
pub(super) type StemEncoder = crate::audio_codec::StreamingEncoder;

#[cfg(not(feature = "audio"))]
pub(super) type StemEncoder = DisabledStemEncoder;

#[cfg(not(feature = "audio"))]
pub(super) struct DisabledStemEncoder(crate::wav_stream::WavStreamWriter);

#[cfg(not(feature = "audio"))]
impl DisabledStemEncoder {
    pub(super) fn create(
        path: &std::path::Path,
        format: crate::wav_stream::AudioEncodeFormat,
        channels: usize,
        sample_rate: u32,
        dither: crate::wav_stream::AudioDither,
    ) -> Result<Self, String> {
        match format {
            crate::wav_stream::AudioEncodeFormat::Wav(depth) => {
                crate::wav_stream::WavStreamWriter::create(
                    path,
                    channels,
                    sample_rate,
                    depth,
                    dither,
                )
                .map(Self)
                .map_err(|e| e.to_string())
            }
            _ => Err(
                "audio codec support is disabled (enable the `audio` cargo feature)".to_string(),
            ),
        }
    }

    pub(super) fn encode_block(&mut self, samples: &[f32]) -> std::io::Result<()> {
        self.0.write_interleaved_f32(samples)
    }

    pub(super) fn finish(mut self) -> std::io::Result<()> {
        self.0.finalize()
    }
}

/// Per-stem sample-rate converter (session rate → export rate), the
/// `rubato` polyphase idiom shared with `track::streaming`.
pub(super) struct StemResampler {
    pub(super) inner: rubato::Async<f32>,
    pub(super) input: Vec<f32>,
    pub(super) output: Vec<f32>,
    pub(super) channels: usize,
    pub(super) block_size: usize,
}

impl StemResampler {
    pub(super) fn new(
        engine_rate: u32,
        export_rate: u32,
        channels: usize,
        block_size: usize,
    ) -> Option<Self> {
        if engine_rate == 0 || engine_rate == export_rate {
            return None;
        }
        let ratio = export_rate as f64 / engine_rate as f64;
        let inner = rubato::Async::<f32>::new_poly(
            ratio,
            1.5,
            rubato::PolynomialDegree::Cubic,
            block_size,
            channels,
            rubato::FixedAsync::Input,
        )
        .ok()?;
        let output_frames = inner.output_frames_max();
        Some(Self {
            inner,
            input: vec![0.0_f32; block_size.saturating_mul(channels)],
            output: vec![0.0_f32; output_frames.saturating_mul(channels)],
            channels,
            block_size,
        })
    }

    /// Feed `frames` interleaved samples and return the resampled piece.
    pub(super) fn process(&mut self, block: &[f32], frames: usize) -> std::io::Result<&[f32]> {
        self.input[..block.len()].copy_from_slice(block);
        let input =
            audioadapter_buffers::direct::InterleavedSlice::new(&self.input, self.channels, frames)
                .map_err(|e| std::io::Error::other(format!("resampler input adapter: {e}")))?;
        let capacity = self.output.len() / self.channels.max(1);
        let mut output = audioadapter_buffers::direct::InterleavedSlice::new_mut(
            &mut self.output,
            self.channels,
            capacity,
        )
        .map_err(|e| std::io::Error::other(format!("resampler output adapter: {e}")))?;
        let full_input = frames >= self.block_size;
        let indexing = if full_input {
            None
        } else {
            Some(rubato::Indexing::new().partial_len(frames))
        };
        let (_, written) = self
            .inner
            .process_into_buffer(&input, &mut output, indexing.as_ref())
            .map_err(|e| std::io::Error::other(format!("stem resample failed: {e}")))?;
        Ok(&self.output[..written.saturating_mul(self.channels)])
    }
}
