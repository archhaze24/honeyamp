//! Minimal WAV reading and writing, just enough for the spike: PCM 16/24/32-bit integer and
//! 32-bit float, plain or WAVE_FORMAT_EXTENSIBLE headers.

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Sample encoding of a WAV file written by [`WavWriter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavFormat {
    S16,
    S24,
    F32,
}

impl WavFormat {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "16" | "s16" => Some(Self::S16),
            "24" | "s24" => Some(Self::S24),
            "32f" | "f32" | "float" => Some(Self::F32),
            _ => None,
        }
    }

    fn bytes_per_sample(self) -> usize {
        match self {
            Self::S16 => 2,
            Self::S24 => 3,
            Self::F32 => 4,
        }
    }
}

/// Streaming WAV writer taking interleaved `f32` samples.
///
/// Integer formats are produced by exact scaling (`x * 2^(bits-1)`), rounding to nearest and
/// saturating. A 16 or 24-bit source that went through the engine untouched therefore comes out
/// bit-identical.
pub struct WavWriter {
    out: BufWriter<File>,
    format: WavFormat,
    channels: u16,
    data_bytes: u64,
    clipped: u64,
    scratch: Vec<u8>,
}

impl WavWriter {
    pub fn create(path: &Path, rate: u32, channels: u16, format: WavFormat) -> io::Result<Self> {
        let mut out = BufWriter::with_capacity(1 << 20, File::create(path)?);
        let bytes = format.bytes_per_sample() as u32;
        let tag: u16 = if format == WavFormat::F32 { 3 } else { 1 };
        out.write_all(b"RIFF")?;
        out.write_all(&0u32.to_le_bytes())?; // patched in finish()
        out.write_all(b"WAVE")?;
        out.write_all(b"fmt ")?;
        out.write_all(&16u32.to_le_bytes())?;
        out.write_all(&tag.to_le_bytes())?;
        out.write_all(&channels.to_le_bytes())?;
        out.write_all(&rate.to_le_bytes())?;
        out.write_all(&(rate * u32::from(channels) * bytes).to_le_bytes())?;
        out.write_all(&((channels * bytes as u16).to_le_bytes()))?;
        out.write_all(&((bytes as u16 * 8).to_le_bytes()))?;
        out.write_all(b"data")?;
        out.write_all(&0u32.to_le_bytes())?; // patched in finish()
        Ok(Self { out, format, channels, data_bytes: 0, clipped: 0, scratch: Vec::new() })
    }

    /// Append interleaved samples.
    pub fn write(&mut self, samples: &[f32]) -> io::Result<()> {
        self.scratch.clear();
        match self.format {
            WavFormat::F32 => {
                for s in samples {
                    self.scratch.extend_from_slice(&s.to_le_bytes());
                }
            }
            WavFormat::S16 => {
                for &s in samples {
                    let v = (f64::from(s) * 32768.0).round();
                    if !(-32768.0..=32767.0).contains(&v) {
                        self.clipped += 1;
                    }
                    self.scratch.extend_from_slice(&(v.clamp(-32768.0, 32767.0) as i16).to_le_bytes());
                }
            }
            WavFormat::S24 => {
                for &s in samples {
                    let v = (f64::from(s) * 8_388_608.0).round();
                    if !(-8_388_608.0..=8_388_607.0).contains(&v) {
                        self.clipped += 1;
                    }
                    let i = v.clamp(-8_388_608.0, 8_388_607.0) as i32;
                    self.scratch.extend_from_slice(&i.to_le_bytes()[..3]);
                }
            }
        }
        self.data_bytes += self.scratch.len() as u64;
        self.out.write_all(&self.scratch)
    }

    /// Number of frames written so far.
    pub fn frames(&self) -> u64 {
        self.data_bytes / (self.format.bytes_per_sample() as u64 * u64::from(self.channels))
    }

    /// Number of samples that had to be saturated (integer formats only).
    pub fn clipped(&self) -> u64 {
        self.clipped
    }

    /// Patch the header sizes and flush. Files over 4 GiB get saturated size fields.
    pub fn finish(&mut self) -> io::Result<()> {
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

/// Decoded contents of a WAV file.
#[derive(Debug)]
pub struct WavData {
    pub rate: u32,
    pub channels: u16,
    /// Bits per sample as stored in the file.
    pub bits: u16,
    /// True when the file stores IEEE float samples.
    pub float: bool,
    /// Interleaved integer samples, right-justified (empty for float files).
    pub ints: Vec<i32>,
    /// Interleaved float samples (integer files are scaled by `2^(bits-1)`).
    pub floats: Vec<f32>,
}

impl WavData {
    pub fn frames(&self) -> usize {
        self.floats.len() / usize::from(self.channels.max(1))
    }
}

/// Read a whole WAV file into memory.
pub fn read_wav(path: &Path) -> io::Result<WavData> {
    let mut bytes = Vec::new();
    File::open(path)?.read_to_end(&mut bytes)?;
    parse_wav(&bytes)
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

pub fn parse_wav(bytes: &[u8]) -> io::Result<WavData> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad("not a RIFF/WAVE file"));
    }
    let mut pos = 12;
    let mut fmt: Option<(u16, u16, u32, u16)> = None; // tag, channels, rate, bits
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body = pos + 8;
        if id == b"fmt " {
            if size < 16 || body + 16 > bytes.len() {
                return Err(bad("short fmt chunk"));
            }
            let b = &bytes[body..];
            let mut tag = u16::from_le_bytes([b[0], b[1]]);
            let channels = u16::from_le_bytes([b[2], b[3]]);
            let rate = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            let bits = u16::from_le_bytes([b[14], b[15]]);
            if tag == 0xFFFE {
                // WAVE_FORMAT_EXTENSIBLE: the real tag is the first two bytes of the sub-format.
                if size < 40 || body + 26 > bytes.len() {
                    return Err(bad("short extensible fmt chunk"));
                }
                tag = u16::from_le_bytes([b[24], b[25]]);
            }
            fmt = Some((tag, channels, rate, bits));
        } else if id == b"data" {
            let (tag, channels, rate, bits) = fmt.ok_or_else(|| bad("data before fmt"))?;
            // Streamed writers leave the size as 0 or 0xFFFFFFFF: take what is there.
            let end = if size == 0 || body + size > bytes.len() { bytes.len() } else { body + size };
            let data = &bytes[body..end];
            let mut ints = Vec::new();
            let mut floats = Vec::new();
            match (tag, bits) {
                (3, 32) => {
                    floats.extend(data.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())));
                }
                (1, 16) => {
                    ints.extend(data.chunks_exact(2).map(|c| i32::from(i16::from_le_bytes([c[0], c[1]]))));
                    floats.extend(ints.iter().map(|&i| i as f32 / 32768.0));
                }
                (1, 24) => {
                    ints.extend(data.chunks_exact(3).map(|c| i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8));
                    floats.extend(ints.iter().map(|&i| i as f32 / 8_388_608.0));
                }
                (1, 32) => {
                    ints.extend(data.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap())));
                    floats.extend(ints.iter().map(|&i| (f64::from(i) / 2_147_483_648.0) as f32));
                }
                _ => return Err(bad("unsupported WAV sample format")),
            }
            return Ok(WavData { rate, channels, bits, float: tag == 3, ints, floats });
        }
        pos = body + size + (size & 1);
    }
    Err(bad("no data chunk"))
}

/// Write interleaved integer samples (right-justified, 16 or 24 bits) as a PCM WAV file. Used
/// to feed the external encoders in tests.
pub fn write_wav_pcm(path: &Path, rate: u32, channels: u16, bits: u16, samples: &[i32]) -> io::Result<()> {
    if bits != 16 && bits != 24 {
        return Err(bad("only 16 and 24-bit PCM can be written"));
    }
    let bytes = usize::from(bits / 8);
    let mut out = BufWriter::new(File::create(path)?);
    let data_len = (samples.len() * bytes) as u32;
    out.write_all(b"RIFF")?;
    out.write_all(&(36 + data_len).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&channels.to_le_bytes())?;
    out.write_all(&rate.to_le_bytes())?;
    out.write_all(&(rate * u32::from(channels) * bytes as u32).to_le_bytes())?;
    out.write_all(&(channels * bytes as u16).to_le_bytes())?;
    out.write_all(&bits.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&data_len.to_le_bytes())?;
    for s in samples {
        out.write_all(&s.to_le_bytes()[..bytes])?;
    }
    out.flush()
}
