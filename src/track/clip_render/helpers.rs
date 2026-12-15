use super::*;

pub(super) fn reset_channel_buffers(buffers: &mut Vec<Vec<f32>>, channels: usize, frames: usize) {
    buffers.resize_with(channels, Vec::new);
    for buffer in buffers {
        buffer.clear();
        buffer.resize(frames, 0.0);
    }
}

/// Channel count of any `AudioClipBuffer` variant.
pub(super) fn buffer_channel_count(buffer: &AudioClipBuffer) -> usize {
    match buffer {
        AudioClipBuffer::Buffered { channels, .. } => (*channels).max(1),
        #[cfg(all(test, feature = "audio"))]
        AudioClipBuffer::Streaming(stream) => stream.channels().max(1),
        #[cfg(all(test, feature = "audio"))]
        AudioClipBuffer::SeekableStreaming(stream) => stream.channels().max(1),
    }
}

/// Effective channel count for clip processing: mono stays mono, otherwise
/// the track input count wins over the buffer channel count.
pub(super) fn effective_channels_for(buffer_channels: usize, input_count: usize) -> usize {
    if buffer_channels == 1 {
        1
    } else {
        input_count.min(buffer_channels).max(1)
    }
}

/// Read exactly `len` engine-rate frames per channel starting at frame `start`
/// from any clip buffer, silence-padded past EOF. Streaming variants use an
/// independent reader that never disturbs the real-time rings; `Buffered`
/// slices the in-memory samples.
pub(super) fn clip_sample_window(
    buffer: &AudioClipBuffer,
    start: usize,
    len: usize,
    window: &mut Vec<Vec<f32>>,
    bytes: &mut Vec<u8>,
    interleaved: &mut Vec<f32>,
) -> Option<usize> {
    let _ = (&bytes, &interleaved);
    match buffer {
        AudioClipBuffer::Buffered { channels, samples } => {
            let channels = (*channels).max(1);
            let total_frames = samples.len() / channels;
            reset_channel_buffers(window, channels, len);
            for (channel, plane) in window.iter_mut().enumerate() {
                for (i, sample) in plane.iter_mut().enumerate() {
                    let frame = start.saturating_add(i);
                    if frame < total_frames {
                        *sample = samples[frame * channels + channel];
                    }
                }
            }
            Some(channels)
        }
        #[cfg(all(test, feature = "audio"))]
        AudioClipBuffer::Streaming(stream) => stream
            .read_window_into(start, len, window)
            .ok()
            .map(|()| stream.channels()),
        #[cfg(all(test, feature = "audio"))]
        AudioClipBuffer::SeekableStreaming(stream) => stream
            .read_window_into(start, len, window, bytes, interleaved)
            .ok()
            .map(|()| stream.channels()),
    }
}
