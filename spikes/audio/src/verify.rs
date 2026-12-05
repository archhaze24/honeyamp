//! Decoder correctness checks against the reference tools.
//!
//! FLAC: the MD5 of the decoded PCM must equal the MD5 in STREAMINFO, and (when `flac` is
//! installed) the MD5 of what `flac -d` writes.
//!
//! Opus: the decoded stream must have exactly as many frames as `opusdec --rate 48000` produces,
//! and the same samples within a small tolerance.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use md5::{Digest, Md5};

use crate::Result;
use crate::decode::{Codec, TrackDecoder};
use crate::gain::db_to_linear;

/// Largest sample difference tolerated between our Opus output and `opusdec`'s. Both sides are
/// 32-bit float; the gap is float rounding between two libopus builds, far below audibility.
pub const OPUS_TOLERANCE: f32 = 1.0e-4;

/// True when `tool` can be started.
pub fn have_tool(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

#[derive(Clone, Debug)]
pub struct FlacCheck {
    pub frames: u64,
    pub expected_frames: Option<u64>,
    pub sample_rate: u32,
    pub channels: usize,
    pub bits: u32,
    pub decode_errors: u32,
    /// MD5 of our decoded PCM.
    pub md5: [u8; 16],
    /// `Some(true)` when it equals the STREAMINFO MD5; `None` when STREAMINFO has none.
    pub streaminfo_match: Option<bool>,
    /// `Some(true)` when it equals the MD5 of `flac -d` output; `None` when not checked.
    pub tool_match: Option<bool>,
}

impl FlacCheck {
    pub fn passed(&self) -> bool {
        let proven = self.streaminfo_match == Some(true) || self.tool_match == Some(true);
        proven
            && self.streaminfo_match != Some(false)
            && self.tool_match != Some(false)
            && self.decode_errors == 0
            && self.expected_frames.is_none_or(|n| n == self.frames)
    }
}

/// Decode a FLAC file and hash the PCM the way the FLAC format defines its MD5: interleaved,
/// little-endian, signed, each sample in the smallest whole number of bytes.
pub fn check_flac(path: &Path, use_tool: bool) -> Result<FlacCheck> {
    let mut decoder = TrackDecoder::open(path)?;
    let info = decoder.info().clone();
    if info.codec != Codec::Flac {
        return Err("not a FLAC stream".into());
    }
    let bits = info.bits_per_sample.ok_or("unknown bit depth")?;
    let bytes = bits.div_ceil(8) as usize;

    let mut hasher = Md5::new();
    let mut block: Vec<i32> = Vec::new();
    let mut raw: Vec<u8> = Vec::new();
    while decoder.next_i32(&mut block)? {
        raw.clear();
        for sample in &block {
            raw.extend_from_slice(&sample.to_le_bytes()[..bytes]);
        }
        hasher.update(&raw);
    }
    let md5: [u8; 16] = hasher.finalize().into();

    // An all-zero MD5 in STREAMINFO means "not computed".
    let streaminfo_match = info.md5.filter(|m| m.iter().any(|&b| b != 0)).map(|m| m == md5);
    let tool_match = if use_tool { Some(flac_tool_md5(path)? == md5) } else { None };

    Ok(FlacCheck {
        frames: decoder.frames_out(),
        expected_frames: info.playable_frames(),
        sample_rate: info.sample_rate,
        channels: info.channels,
        bits,
        decode_errors: decoder.decode_errors(),
        md5,
        streaminfo_match,
        tool_match,
    })
}

/// MD5 of the raw PCM that the reference decoder writes.
fn flac_tool_md5(path: &Path) -> Result<[u8; 16]> {
    let mut child = Command::new("flac")
        .args(["-d", "-c", "-s", "--force-raw-format", "--endian=little", "--sign=signed"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().ok_or("flac: no stdout")?;
    let mut hasher = Md5::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = stdout.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    if !child.wait()?.success() {
        return Err("flac -d failed".into());
    }
    Ok(hasher.finalize().into())
}

#[derive(Clone, Debug)]
pub struct OpusCheck {
    /// Frames our decoder delivered.
    pub frames: u64,
    /// Frames `opusdec --rate 48000` delivered.
    pub reference_frames: u64,
    /// What `TrackInfo::playable_frames` predicted before decoding.
    pub expected_frames: Option<u64>,
    /// `Track::num_frames` as reported by Symphonia.
    pub num_frames_raw: Option<u64>,
    pub channels: usize,
    pub pre_skip: u16,
    pub header_gain_db: f64,
    pub decode_errors: u32,
    /// Largest sample difference with the header gain applied on our side.
    pub max_diff_with_header_gain: f32,
    /// Largest sample difference without it. Equal to the above when the header gain is 0.
    pub max_diff_raw: f32,
    /// RMS of the difference (header gain applied) relative to full scale, in dB.
    pub rms_diff_db: f64,
}

impl OpusCheck {
    pub fn passed(&self) -> bool {
        self.frames == self.reference_frames
            && self.expected_frames.is_none_or(|n| n == self.frames)
            && self.decode_errors == 0
            && self.max_diff_with_header_gain <= OPUS_TOLERANCE
    }
}

/// Decode a whole track to interleaved `f32` without any gain.
pub fn decode_all_f32(path: &Path) -> Result<(TrackDecoder, Vec<f32>)> {
    let mut decoder = TrackDecoder::open(path)?;
    let mut all = Vec::new();
    let mut block = Vec::new();
    while decoder.next_f32(&mut block)? {
        all.extend_from_slice(&block);
    }
    Ok((decoder, all))
}

/// Run `opusdec` and return its output as interleaved `f32` at 48 kHz.
pub fn opusdec_f32(path: &Path) -> Result<Vec<f32>> {
    let output = Command::new("opusdec")
        .args(["--quiet", "--rate", "48000", "--float"])
        .arg(path)
        .arg("-")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err("opusdec failed".into());
    }
    Ok(output.stdout.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

pub fn check_opus(path: &Path) -> Result<OpusCheck> {
    let (decoder, ours) = decode_all_f32(path)?;
    let info = decoder.info().clone();
    let head = info.opus_head.ok_or("not an Opus stream")?;
    let reference = opusdec_f32(path)?;

    let gain = db_to_linear(head.output_gain_db()) as f32;
    let (mut max_gain, mut max_raw, mut sum_sq) = (0.0f32, 0.0f32, 0.0f64);
    for (&a, &b) in ours.iter().zip(&reference) {
        let d = (a * gain - b).abs();
        max_gain = max_gain.max(d);
        max_raw = max_raw.max((a - b).abs());
        sum_sq += f64::from(d) * f64::from(d);
    }
    let n = ours.len().min(reference.len()).max(1);
    let rms = (sum_sq / n as f64).sqrt();

    Ok(OpusCheck {
        frames: (ours.len() / info.channels) as u64,
        reference_frames: (reference.len() / info.channels) as u64,
        expected_frames: info.playable_frames(),
        num_frames_raw: info.num_frames_raw,
        channels: info.channels,
        pre_skip: head.pre_skip,
        header_gain_db: head.output_gain_db(),
        decode_errors: decoder.decode_errors(),
        max_diff_with_header_gain: max_gain,
        max_diff_raw: max_raw,
        rms_diff_db: if rms > 0.0 { 20.0 * rms.log10() } else { f64::NEG_INFINITY },
    })
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
