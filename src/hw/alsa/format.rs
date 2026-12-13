use super::*;

#[derive(Debug, Clone, Copy)]
pub(super) enum SampleFormat {
    S8,
    S16LE,
    S16BE,
    S24LE,
    S24BE,
    S32LE,
    S32BE,
}

impl SampleFormat {
    pub(super) fn bits(self) -> i32 {
        match self {
            SampleFormat::S8 => 8,
            SampleFormat::S16LE | SampleFormat::S16BE => 16,
            SampleFormat::S24LE | SampleFormat::S24BE => 24,
            SampleFormat::S32LE | SampleFormat::S32BE => 32,
        }
    }

    pub(super) fn alsa_format(self) -> Format {
        match self {
            SampleFormat::S8 => Format::S8,
            SampleFormat::S16LE => Format::S16LE,
            SampleFormat::S16BE => Format::S16BE,
            SampleFormat::S24LE => Format::S24LE,
            SampleFormat::S24BE => Format::S24BE,
            SampleFormat::S32LE => Format::S32LE,
            SampleFormat::S32BE => Format::S32BE,
        }
    }

    pub(super) fn needs_swap(self) -> bool {
        match self {
            SampleFormat::S8 => false,
            SampleFormat::S16LE | SampleFormat::S24LE | SampleFormat::S32LE => {
                cfg!(target_endian = "big")
            }
            SampleFormat::S16BE | SampleFormat::S24BE | SampleFormat::S32BE => {
                cfg!(target_endian = "little")
            }
        }
    }
}

pub(super) fn choose_best_format(hwp: &HwParams<'_>, bits: i32) -> Result<SampleFormat, String> {
    let candidates = sample_format_candidates(bits);
    let mut last_err: Option<alsa::Error> = None;
    for candidate in candidates {
        match hwp.set_format(candidate.alsa_format()) {
            Ok(()) => return Ok(candidate),
            Err(e) => last_err = Some(e),
        }
    }
    Err(format!(
        "No supported integer PCM format after fallback chain; last set_format error: {}.",
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown".to_string())
    ))
}

pub(super) fn sample_format_candidates(bits: i32) -> Vec<SampleFormat> {
    pub(super) fn add_pair(
        candidates: &mut Vec<SampleFormat>,
        native: SampleFormat,
        foreign: SampleFormat,
    ) {
        candidates.push(native);
        candidates.push(foreign);
    }

    let mut candidates = Vec::with_capacity(7);
    match bits {
        32 => {
            add_pair(&mut candidates, native_s32(), foreign_s32());
            add_pair(&mut candidates, native_s24(), foreign_s24());
            add_pair(&mut candidates, native_s16(), foreign_s16());
            candidates.push(SampleFormat::S8);
        }
        24 => {
            add_pair(&mut candidates, native_s24(), foreign_s24());
            add_pair(&mut candidates, native_s16(), foreign_s16());
            candidates.push(SampleFormat::S8);
        }
        16 => {
            add_pair(&mut candidates, native_s16(), foreign_s16());
            candidates.push(SampleFormat::S8);
        }
        8 => candidates.push(SampleFormat::S8),
        _ => {
            add_pair(&mut candidates, native_s16(), foreign_s16());
            candidates.push(SampleFormat::S8);
        }
    }
    candidates
}

#[cfg(target_endian = "little")]
pub(super) fn native_s16() -> SampleFormat {
    SampleFormat::S16LE
}
#[cfg(target_endian = "big")]
pub(super) fn native_s16() -> SampleFormat {
    SampleFormat::S16BE
}
#[cfg(target_endian = "little")]
pub(super) fn foreign_s16() -> SampleFormat {
    SampleFormat::S16BE
}
#[cfg(target_endian = "big")]
pub(super) fn foreign_s16() -> SampleFormat {
    SampleFormat::S16LE
}

#[cfg(target_endian = "little")]
pub(super) fn native_s24() -> SampleFormat {
    SampleFormat::S24LE
}
#[cfg(target_endian = "big")]
pub(super) fn native_s24() -> SampleFormat {
    SampleFormat::S24BE
}
#[cfg(target_endian = "little")]
pub(super) fn foreign_s24() -> SampleFormat {
    SampleFormat::S24BE
}
#[cfg(target_endian = "big")]
pub(super) fn foreign_s24() -> SampleFormat {
    SampleFormat::S24LE
}

#[cfg(target_endian = "little")]
pub(super) fn native_s32() -> SampleFormat {
    SampleFormat::S32LE
}
#[cfg(target_endian = "big")]
pub(super) fn native_s32() -> SampleFormat {
    SampleFormat::S32BE
}
#[cfg(target_endian = "little")]
pub(super) fn foreign_s32() -> SampleFormat {
    SampleFormat::S32BE
}
#[cfg(target_endian = "big")]
pub(super) fn foreign_s32() -> SampleFormat {
    SampleFormat::S32LE
}

pub(super) const SAMPLE_RATE_CANDIDATES: [u32; 12] = [
    8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000,
    384_000,
];
