use super::*;

#[derive(Clone)]
pub(super) struct WavPcmLayout {
    /// Absolute file offset of the first sample byte of the `data` chunk.
    pub(super) data_offset: u64,
    /// Byte length of the `data` chunk payload.
    pub(super) data_len: u64,
    pub(super) channels: usize,
    pub(super) sample_rate: u32,
    pub(super) bits_per_sample: u16,
    /// WAVE format tag: 1 = integer PCM, 3 = IEEE float.
    pub(super) format_tag: u16,
}

impl WavPcmLayout {
    pub(super) fn bytes_per_sample(&self) -> usize {
        (self.bits_per_sample as usize / 8).max(1)
    }

    pub(super) fn block_align(&self) -> usize {
        self.bytes_per_sample() * self.channels.max(1)
    }

    pub(super) fn total_frames(&self) -> usize {
        self.data_len as usize / self.block_align().max(1)
    }

    /// Convert one interleaved raw sample window (exactly `frames *
    /// channels` samples worth of bytes) to interleaved `f32`.
    pub(super) fn convert_interleaved(&self, bytes: &[u8], frames: usize, out: &mut Vec<f32>) {
        let bps = self.bytes_per_sample();
        let total = frames.saturating_mul(self.channels.max(1));
        out.clear();
        out.reserve(total);
        for chunk in bytes[..total.saturating_mul(bps).min(bytes.len())].chunks_exact(bps) {
            out.push(match (self.format_tag, self.bits_per_sample) {
                (3, 32) => f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                (_, 16) => {
                    f32::from(i16::from_le_bytes([chunk[0], chunk[1]])) / f32::from(i16::MAX)
                }
                (_, 24) => {
                    let v = i32::from_le_bytes([
                        chunk[0],
                        chunk[1],
                        chunk[2],
                        if chunk[2] & 0x80 != 0 { 0xFF } else { 0 },
                    ]);
                    v as f32 / 8_388_607.0
                }
                (_, 32) => {
                    i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f32
                        / i32::MAX as f32
                }
                (_, 8) => (chunk[0] as f32 - 128.0) / 128.0,
                _ => 0.0,
            });
        }
    }
}

/// Parse the RIFF/WAVE chunk layout and verify the stream is uncompressed
/// PCM (integer or float). Returns an error for any other codec so the
/// caller can fall back to the general streaming decoder.
pub(super) fn parse_wav_pcm_layout(path: &Path) -> io::Result<WavPcmLayout> {
    let mut file = File::open(path)?;
    let mut riff = [0u8; 12];
    file.read_exact(&mut riff)?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Err(io::Error::other(format!(
            "'{}' is not a RIFF/WAVE file",
            path.display()
        )));
    }
    let mut format_tag = None;
    let mut channels = None;
    let mut sample_rate = None;
    let mut bits_per_sample = None;
    let mut data_offset = None;
    let mut data_len = None;
    loop {
        let mut header = [0u8; 8];
        match file.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        if &header[0..4] == b"fmt " {
            let mut fmt = vec![0u8; size as usize];
            file.read_exact(&mut fmt)?;
            if fmt.len() < 16 {
                return Err(io::Error::other("WAV fmt chunk too short"));
            }
            format_tag = Some(u16::from_le_bytes([fmt[0], fmt[1]]));
            channels = Some(u16::from_le_bytes([fmt[2], fmt[3]]));
            sample_rate = Some(u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]));
            bits_per_sample = Some(u16::from_le_bytes([fmt[14], fmt[15]]));
            // WAVE_FORMAT_EXTENSIBLE (0xFFFE) carries the real format tag in
            // the first two bytes of the SubFormat GUID (at offset 24).
            if format_tag == Some(0xFFFE) && fmt.len() >= 26 {
                format_tag = Some(u16::from_le_bytes([fmt[24], fmt[25]]));
            }
            // Chunks are word-aligned; the payload size is rounded up to
            // even and was fully consumed by `read_exact` above.
            if size & 1 == 1 {
                file.seek(SeekFrom::Current(1))?;
            }
        } else if &header[0..4] == b"data" {
            data_offset = Some(file.stream_position()?);
            data_len = Some(size as u64);
            break;
        } else {
            // Unknown chunk: skip its payload (word-aligned).
            let payload_end = file
                .stream_position()?
                .saturating_add(size as u64)
                .saturating_add(u64::from(size & 1));
            file.seek(SeekFrom::Start(payload_end))?;
        }
        if format_tag.is_some() && data_offset.is_some() {
            break;
        }
    }
    let format_tag = format_tag.ok_or_else(|| io::Error::other("WAV file has no fmt chunk"))?;
    let channels = channels.ok_or_else(|| io::Error::other("WAV file has no fmt chunk"))?;
    let sample_rate = sample_rate.ok_or_else(|| io::Error::other("WAV file has no fmt chunk"))?;
    let bits_per_sample =
        bits_per_sample.ok_or_else(|| io::Error::other("WAV file has no fmt chunk"))?;
    if !matches!(format_tag, 1 | 3) {
        return Err(io::Error::other(format!(
            "WAV codec {format_tag} is not uncompressed PCM"
        )));
    }
    let data_offset = data_offset.ok_or_else(|| io::Error::other("WAV file has no data chunk"))?;
    let data_len = data_len.unwrap_or(0);
    Ok(WavPcmLayout {
        data_offset,
        data_len,
        channels: channels.max(1) as usize,
        sample_rate,
        bits_per_sample,
        format_tag,
    })
}

/// Read `buf.len()` bytes from `file` at absolute `position` without
/// changing the shared file cursor semantics the producer relies on.
#[cfg(unix)]
pub(super) fn read_exact_at(file: &File, position: u64, buf: &mut [u8]) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, position)
}

#[cfg(not(unix))]
pub(super) fn read_exact_at(file: &File, position: u64, buf: &mut [u8]) -> io::Result<()> {
    let mut clone = file.try_clone()?;
    clone.seek(SeekFrom::Start(position))?;
    clone.read_exact(buf)
}
