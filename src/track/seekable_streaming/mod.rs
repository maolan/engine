//! Seekable streaming playback for engine-rate PCM/WAV clips.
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
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use rtrb::{Consumer, Producer, RingBuffer};

use super::streaming::{DECODE_CHUNK_FRAMES, try_acquire_producer_slot};

/// On-disk layout of a PCM (integer or float) RIFF/WAVE stream.
mod buffer;
mod control;
mod layout;
mod producer;

pub use buffer::SeekableStreamingClipBuffer;
use control::*;
use layout::*;
use producer::*;
#[cfg(all(test, feature = "audio"))]
mod tests;
