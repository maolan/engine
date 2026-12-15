//! Legacy seekable streaming retained for focused tests. Codec-free production
//! builds use `decode_wav_pcm` to create immutable preload buffers.
//!
//! A [`SeekableStreamingClipBuffer`] serves audio from a WAV file that is
//! already at the engine sample rate. Unlike [`super::streaming::StreamingClipBuffer`]
//! (which decodes-and-discards to seek), the producer thread owns the
//! `File` and can jump to any frame with a single O(1) seek, so transport
//! seeks, loop wraps, and clip re-launches land immediately instead of
//! paying a decode-and-discard penalty.
//!
//! Structure mirrors the compressed streaming module: the audio-thread
//! consumer ([`SeekableStreamingClipBuffer::read_frames`]) only pops
//! per-channel SPSC `rtrb` rings and silence-fills on underrun; the producer
//! thread does all file I/O and sample conversion. Non-sequential reads post
//! an absolute frame and generation to the producer through atomic fields.
//! Queued samples carry that generation and their source positions so late
//! disk responses and old read-ahead cannot shift the playback timeline.
//!
//! Random access for offline features (pitch correction, reversed playback)
//! goes through [`SeekableStreamingClipBuffer::read_window`], which opens a
//! short-lived file handle on the calling thread and returns exactly `len`
//! frames per channel, silence-padded past EOF. It never touches the rings,
//! so it cannot disturb the real-time read position.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
#[cfg(all(test, feature = "audio"))]
use std::path::PathBuf;
#[cfg(all(test, feature = "audio"))]
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
#[cfg(all(test, feature = "audio"))]
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(all(test, feature = "audio"))]
use std::thread::JoinHandle;
#[cfg(all(test, feature = "audio"))]
use std::time::Duration;

#[cfg(all(test, feature = "audio"))]
use rtrb::{Consumer, Producer, RingBuffer};

#[cfg(all(test, feature = "audio"))]
use super::streaming::{DECODE_CHUNK_FRAMES, try_acquire_producer_slot};

/// On-disk layout of a PCM (integer or float) RIFF/WAVE stream.
#[cfg(all(test, feature = "audio"))]
mod buffer;
#[cfg(all(test, feature = "audio"))]
mod control;
mod layout;
#[cfg(all(test, feature = "audio"))]
mod producer;

#[cfg(all(test, feature = "audio"))]
pub use buffer::SeekableStreamingClipBuffer;

#[cfg(not(feature = "audio"))]
pub(crate) fn decode_wav_pcm(path: &Path, engine_rate: u32) -> io::Result<(Vec<f32>, usize)> {
    let layout = parse_wav_pcm_layout(path)?;
    if layout.sample_rate != engine_rate {
        return Err(io::Error::other(format!(
            "WAV sample rate {} does not match engine rate {engine_rate}",
            layout.sample_rate
        )));
    }
    let channels = layout.channels.max(1);
    let file = File::open(path)?;
    let mut bytes = vec![0_u8; layout.data_len as usize];
    read_exact_at(&file, layout.data_offset, &mut bytes)?;
    let frames = layout.total_frames();
    let mut samples = Vec::new();
    layout.convert_interleaved(&bytes, frames, &mut samples);
    Ok((samples, channels))
}

#[cfg(all(test, feature = "audio"))]
use control::*;
use layout::*;
#[cfg(all(test, feature = "audio"))]
use producer::*;
#[cfg(all(test, feature = "audio"))]
mod tests;
