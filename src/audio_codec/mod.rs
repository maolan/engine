/// Export format selector and WAV bit-depth / dither types live in
/// `wav_stream` (always compiled) so offline-bounce message types can use
/// them without the `audio` feature; re-exported here for compatibility.
pub use crate::wav_stream::{AudioDither, AudioEncodeFormat, WavBitDepth};

mod adts;
mod decode;
mod decoder;
mod encode;
mod runtime;
mod streaming;

use adts::*;
pub use decode::*;
use decoder::*;
pub use decoder::*;
pub use encode::*;
use runtime::*;
pub use streaming::*;
#[cfg(test)]
mod tests;
