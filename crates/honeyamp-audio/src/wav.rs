//! A streaming WAV writer for the file sink.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

/// Sample encoding of a WAV file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavFormat {
    /// 16-bit signed integer PCM.
    S16,
    /// 24-bit signed integer PCM.
    S24,
    /// 32-bit IEEE float.
    F32,
}

impl WavFormat {
    fn bytes_per_sample(self) -> u16 {
        match self {
            Self::S16 => 2,
            Self::S24 => 3,
            Self::F32 => 4,
        }
    }
}

/// Writes interleaved `f32` samples to a WAV file.
///
/// Integer formats are produced by exact scaling (`x * 2^(bits-1)`), rounding to nearest and
/// saturating. A 16 or 24-bit source that went through the engine untouched therefore comes out
/// bit-identical.
pub(crate) struct WavWriter {
    out: BufWriter<File>,
    format: WavFormat,
    data_bytes: u64,
    scratch: Vec<u8>,
}

impl WavWriter {
    pub(crate) fn create(path: &Path, rate: u32, channels: u16, format: WavFormat) -> io::Result<Self> {
        let mut out = BufWriter::with_capacity(1 << 20, File::create(path)?);
        let bytes = format.bytes_per_sample();
        let tag: u16 = if format == WavFormat::F32 { 3 } else { 1 };
        out.write_all(b"RIFF")?;
        out.write_all(&0u32.to_le_bytes())?; // patched in finish()
        out.write_all(b"WAVE")?;
        out.write_all(b"fmt ")?;
        out.write_all(&16u32.to_le_bytes())?;
        out.write_all(&tag.to_le_bytes())?;
        out.write_all(&channels.to_le_bytes())?;
        out.write_all(&rate.to_le_bytes())?;
        out.write_all(&(rate.saturating_mul(u32::from(channels) * u32::from(bytes))).to_le_bytes())?;
        out.write_all(&(channels * bytes).to_le_bytes())?;
        out.write_all(&(bytes * 8).to_le_bytes())?;
        out.write_all(b"data")?;
        out.write_all(&0u32.to_le_bytes())?; // patched in finish()
        Ok(Self { out, format, data_bytes: 0, scratch: Vec::new() })
    }

    /// Append interleaved samples.
    pub(crate) fn write(&mut self, samples: &[f32]) -> io::Result<()> {
        self.scratch.clear();
        match self.format {
            WavFormat::F32 => {
                for s in samples {
                    self.scratch.extend_from_slice(&s.to_le_bytes());
                }
            }
            WavFormat::S16 => {
                for &s in samples {
                    let v = (f64::from(s) * 32768.0).round().clamp(-32768.0, 32767.0);
                    self.scratch.extend_from_slice(&(v as i16).to_le_bytes());
                }
            }
            WavFormat::S24 => {
                for &s in samples {
                    let v = (f64::from(s) * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0);
                    self.scratch.extend_from_slice(&(v as i32).to_le_bytes()[..3]);
                }
            }
        }
        self.data_bytes += self.scratch.len() as u64;
        self.out.write_all(&self.scratch)
    }

    /// Patch the header sizes and flush. Files over 4 GiB get saturated size fields.
    pub(crate) fn finish(&mut self) -> io::Result<()> {
        self.out.flush()?;
        let file = self.out.get_mut();
        let data = u32::try_from(self.data_bytes).unwrap_or(u32::MAX);
        let riff = u32::try_from(self.data_bytes + 36).unwrap_or(u32::MAX);
        file.seek(SeekFrom::Start(4))?;
        file.write_all(&riff.to_le_bytes())?;
        file.seek(SeekFrom::Start(40))?;
        file.write_all(&data.to_le_bytes())?;
        file.seek(SeekFrom::End(0))?;
        file.flush()
    }
}
