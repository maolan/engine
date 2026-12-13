use super::*;
use oxideav_core::{CodecParameters, Decoder, Demuxer};
use std::io;
use std::path::{Path, PathBuf};

pub(super) const MP3_DECODER_DELAY_SAMPLES: u64 = 529;

#[derive(Debug, Default)]
pub(super) struct GaplessTrim {
    pub(super) skip_samples: u64,
    pub(super) remaining_samples: Option<u64>,
}

impl GaplessTrim {
    pub(super) fn append(&mut self, samples: Vec<f32>, out: &mut Vec<f32>) {
        let skip = self.skip_samples.min(samples.len() as u64) as usize;
        self.skip_samples -= skip as u64;
        let samples = &samples[skip..];
        let count = self.remaining_samples.map_or(samples.len(), |remaining| {
            remaining.min(samples.len() as u64) as usize
        });
        out.extend_from_slice(&samples[..count]);
        if let Some(remaining) = &mut self.remaining_samples {
            *remaining -= count as u64;
        }
    }
}

pub(super) type Mp3GaplessInfo = (u32, i64);
pub(super) type OpenedDemuxer = (Box<dyn Demuxer>, Option<Mp3GaplessInfo>);
pub(super) type OxideavStreamParts = (
    Box<dyn Demuxer>,
    Box<dyn Decoder>,
    u32,
    CodecParameters,
    Option<GaplessTrim>,
);

/// Incremental audio decoder: probes once, then yields decoded interleaved
/// `f32` chunks on demand. Used by the streaming clip producer thread so the
/// audio thread never decodes whole files.
pub struct StreamingDecoder {
    path: PathBuf,
    demuxer: Box<dyn Demuxer>,
    decoder: Box<dyn Decoder>,
    stream_index: u32,
    params: CodecParameters,
    channels: usize,
    sample_rate: u32,
    pending: Vec<f32>,
    trim: GaplessTrim,
    flushed: bool,
}

impl StreamingDecoder {
    pub fn new(path: &Path) -> io::Result<Self> {
        let (demuxer, decoder, stream_index, params, trim) = open_oxideav_decoder(path)?;
        let channels = params.channels.unwrap_or(1).max(1) as usize;
        let sample_rate = params.sample_rate.unwrap_or(48_000);
        Ok(Self {
            path: path.to_path_buf(),
            demuxer,
            decoder,
            stream_index,
            params,
            channels,
            sample_rate,
            pending: Vec::new(),
            trim: trim.unwrap_or_default(),
            flushed: false,
        })
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Restart decoding from the beginning of the file. Used for seeks: the
    /// caller decodes and discards frames until the target position.
    pub fn reset(&mut self) -> io::Result<()> {
        let (demuxer, decoder, stream_index, params, trim) = open_oxideav_decoder(&self.path)?;
        self.demuxer = demuxer;
        self.decoder = decoder;
        self.stream_index = stream_index;
        self.params = params;
        self.pending.clear();
        self.trim = trim.unwrap_or_default();
        self.flushed = false;
        Ok(())
    }

    /// Decode and return up to `max_frames` interleaved frames.
    /// Returns `Ok(None)` at end of stream.
    pub fn next_chunk(&mut self, max_frames: usize) -> io::Result<Option<Vec<f32>>> {
        let target = max_frames.saturating_mul(self.channels);
        let mut out = std::mem::take(&mut self.pending);
        while out.len() < target && !self.flushed {
            match self.demuxer.next_packet() {
                Ok(packet) => {
                    if packet.stream_index != self.stream_index {
                        continue;
                    }
                    self.decoder
                        .send_packet(&packet)
                        .map_err(oxideav_err_to_io)?;
                    drain_decoder_frames(
                        &mut *self.decoder,
                        &self.params,
                        &mut self.trim,
                        &mut out,
                    )?;
                }
                Err(oxideav_core::Error::Eof) => {
                    self.decoder.flush().map_err(oxideav_err_to_io)?;
                    drain_decoder_frames(
                        &mut *self.decoder,
                        &self.params,
                        &mut self.trim,
                        &mut out,
                    )?;
                    self.flushed = true;
                }
                Err(e) => return Err(oxideav_err_to_io(e)),
            }
        }
        if out.len() > target {
            self.pending = out.split_off(target);
        }
        if out.is_empty() {
            Ok(None)
        } else {
            Ok(Some(out))
        }
    }
}

// ---------------------------------------------------------------------------
// OxideAV decode
// ---------------------------------------------------------------------------
