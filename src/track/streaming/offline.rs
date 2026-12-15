#[cfg(feature = "audio")]
use super::*;
#[cfg(feature = "audio")]
use std::io;
#[cfg(feature = "audio")]
use std::path::Path;
#[cfg(feature = "audio")]
use std::path::PathBuf;
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicUsize};

#[cfg(feature = "audio")]
use rubato::{Async, Resampler};

#[cfg(feature = "audio")]
use crate::audio_codec::StreamingDecoder;
/// Shared producer control state.
#[cfg(all(test, feature = "audio"))]
pub(crate) struct ProducerControl {
    pub(crate) stop: Arc<AtomicBool>,
    /// 0 = no seek pending, otherwise `requested_source_frame + 1`.
    pub(crate) seek_request: Arc<AtomicUsize>,
    pub(crate) eof: Arc<AtomicBool>,
}

#[cfg(feature = "audio")]
pub(crate) struct OfflineReader {
    pub(super) path: PathBuf,
    pub(super) engine_rate: usize,
    pub(super) source_rate: usize,
    pub(super) channels: usize,
    pub(super) decoder: Option<StreamingDecoder>,
    pub(super) resampler: Option<Async<f32>>,
    pub(super) resampler_input: Vec<f32>,
    pub(super) out_buffer: Vec<f32>,
    pub(super) pending: Vec<f32>,
    pub(super) pending_from: usize,
    pub(super) position: usize,
    pub(super) eof: bool,
}

#[cfg(feature = "audio")]
impl OfflineReader {
    pub(crate) fn new(
        path: &Path,
        engine_rate: usize,
        source_rate: usize,
        channels: usize,
    ) -> Self {
        Self {
            path: path.to_path_buf(),
            engine_rate,
            source_rate,
            channels: channels.max(1),
            decoder: None,
            resampler: None,
            resampler_input: Vec::new(),
            out_buffer: Vec::new(),
            pending: Vec::new(),
            pending_from: 0,
            position: 0,
            eof: false,
        }
    }

    pub(super) fn restart(&mut self) -> io::Result<()> {
        if let Some(decoder) = &mut self.decoder {
            decoder.reset()?;
        } else {
            self.decoder = Some(StreamingDecoder::new(&self.path)?);
        }
        self.resampler = if self.source_rate != self.engine_rate && self.source_rate > 0 {
            Some(make_resampler(
                self.engine_rate,
                self.source_rate,
                self.channels,
            )?)
        } else {
            None
        };
        self.resampler_input = vec![0.0; DECODE_CHUNK_FRAMES.saturating_mul(self.channels)];
        self.out_buffer = vec![
            0.0;
            self.resampler
                .as_ref()
                .map(|resampler| resampler.output_frames_max())
                .unwrap_or(0)
                .saturating_mul(self.channels)
        ];
        self.pending.clear();
        self.pending_from = 0;
        self.position = 0;
        self.eof = false;
        Ok(())
    }

    pub(super) fn pending_frames(&self) -> usize {
        self.pending.len().saturating_sub(self.pending_from) / self.channels
    }

    pub(super) fn decode_pending(&mut self) -> io::Result<bool> {
        while self.pending_frames() == 0 && !self.eof {
            self.pending.clear();
            self.pending_from = 0;
            let decoder = self
                .decoder
                .as_mut()
                .expect("offline reader decoder initialized");
            if let Some(chunk) = decoder.next_chunk(DECODE_CHUNK_FRAMES)? {
                let frames = chunk.len() / self.channels;
                if let Some(resampler) = &mut self.resampler {
                    let written = process_resampler_chunk(
                        &chunk,
                        frames,
                        self.channels,
                        resampler,
                        &mut self.resampler_input,
                        &mut self.out_buffer,
                    )?;
                    self.pending.extend_from_slice(
                        &self.out_buffer[..written.saturating_mul(self.channels)],
                    );
                } else {
                    self.pending = chunk;
                }
            } else {
                self.eof = true;
                if let Some(resampler) = &mut self.resampler {
                    let silence = vec![0.0; DECODE_CHUNK_FRAMES.saturating_mul(self.channels)];
                    let written = process_resampler_chunk(
                        &silence,
                        DECODE_CHUNK_FRAMES,
                        self.channels,
                        resampler,
                        &mut self.resampler_input,
                        &mut self.out_buffer,
                    )?;
                    self.pending.extend_from_slice(
                        &self.out_buffer[..written.saturating_mul(self.channels)],
                    );
                }
            }
        }
        Ok(self.pending_frames() > 0)
    }

    pub(crate) fn read_all(&mut self) -> io::Result<Vec<f32>> {
        self.restart()?;
        let mut samples = Vec::new();
        while self.decode_pending()? {
            samples.extend_from_slice(&self.pending[self.pending_from..]);
            let frames = self.pending_frames();
            self.position = self.position.saturating_add(frames);
            self.pending.clear();
            self.pending_from = 0;
        }
        Ok(samples)
    }

    #[cfg(test)]
    pub(super) fn read_into(
        &mut self,
        start: usize,
        len: usize,
        window: &mut [Vec<f32>],
    ) -> io::Result<()> {
        if self.decoder.is_none() || start != self.position {
            self.restart()?;
        }
        while self.position < start && self.decode_pending()? {
            let skip = (start - self.position).min(self.pending_frames());
            self.pending_from = self
                .pending_from
                .saturating_add(skip.saturating_mul(self.channels));
            self.position = self.position.saturating_add(skip);
        }

        let mut filled = 0usize;
        while filled < len && self.decode_pending()? {
            let take = (len - filled).min(self.pending_frames());
            for (channel, plane) in window.iter_mut().enumerate() {
                for (i, sample) in plane.iter_mut().skip(filled).take(take).enumerate() {
                    *sample = self.pending[self.pending_from + i * self.channels + channel];
                }
            }
            self.pending_from = self
                .pending_from
                .saturating_add(take.saturating_mul(self.channels));
            self.position = self.position.saturating_add(take);
            filled = filled.saturating_add(take);
        }
        self.position = start.saturating_add(len);
        Ok(())
    }
}
