//! Shared helpers of the integration tests: a generated test signal, the external encoders and
//! reference decoders, WAV reading and error measurements.
//!
//! No test uses recorded music. One continuous stereo sweep is generated, cut where a test
//! needs it and encoded on the fly with `flac`, `opusenc` and `lame`. A test whose tool is not
//! installed prints `SKIPPED` and passes.

#![allow(dead_code)]

pub mod harness;

use std::f64::consts::PI;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use honeyamp_audio::decode::TrackDecoder;

/// Length of the test signal.
pub const SECONDS: usize = 24;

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

/// Leave the test, passing, when one of the tools is not installed.
#[macro_export]
macro_rules! require_tools {
    ($($tool:literal),+) => {
        $(
            if !$crate::common::have_tool($tool) {
                eprintln!("SKIPPED: `{}` is not installed", $tool);
                return;
            }
        )+
    };
}

/// A fresh scratch directory inside the build directory.
pub fn test_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("honeyamp-audio").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The test signal at time `t`: a different exponential sine sweep on each channel, so that a
/// swapped or duplicated channel cannot go unnoticed.
pub fn signal(t: f64) -> (f64, f64) {
    fn sweep(t: f64, f0: f64, f1: f64, amplitude: f64) -> f64 {
        let total = SECONDS as f64;
        let k = (f1 / f0).ln();
        let phase = 2.0 * PI * f0 * total / k * ((k * t / total).exp() - 1.0);
        amplitude * phase.sin()
    }
    (sweep(t, 80.0, 5000.0, 0.6), sweep(t, 130.0, 3000.0, 0.5))
}

/// The signal sampled at `rate`, as interleaved floats.
pub fn signal_f64(rate: u32) -> Vec<f64> {
    let frames = rate as usize * SECONDS;
    let mut out = Vec::with_capacity(frames * 2);
    for n in 0..frames {
        let (l, r) = signal(n as f64 / f64::from(rate));
        out.push(l);
        out.push(r);
    }
    out
}

/// The signal quantized to `bits`, interleaved and right-justified.
pub fn signal_pcm(rate: u32, bits: u16) -> Vec<i32> {
    let scale = f64::from(1u32 << (bits - 1));
    signal_f64(rate).iter().map(|&x| (x * scale).round() as i32).collect()
}

/// Integer samples as the floats a decoder produces for them.
pub fn pcm_to_f32(pcm: &[i32], bits: u16) -> Vec<f32> {
    let scale = f64::from(1u32 << (bits - 1));
    pcm.iter().map(|&s| (f64::from(s) / scale) as f32).collect()
}

/// Two cut positions (in frames) that line up with nothing: not with FLAC blocks (4096), Opus
/// frames (960), MP3 frames (1152) or the resampler's chunks (1024).
pub fn cuts(frames: usize) -> [usize; 2] {
    [(frames * 3051 / 10_000) | 1, (frames * 6571 / 10_000) | 1]
}

/// Run an external tool and require it to succeed.
pub fn run(command: &mut Command) {
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap_or_else(|e| panic!("cannot start {command:?}: {e}"));
    assert!(status.success(), "{command:?} failed");
}

/// The encoders the tests use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    Flac,
    Opus,
    Mp3,
}

impl Encoder {
    /// The tools a test of this encoder needs.
    pub fn available(self) -> bool {
        match self {
            Encoder::Flac => have_tool("flac"),
            Encoder::Opus => have_tool("opusenc"),
            Encoder::Mp3 => have_tool("lame"),
        }
    }
}

/// Write stereo `pcm` as a WAV file and encode it. Returns the encoded file.
pub fn encode(dir: &Path, name: &str, rate: u32, bits: u16, pcm: &[i32], encoder: Encoder) -> PathBuf {
    encode_channels(dir, name, rate, 2, bits, pcm, encoder)
}

/// Like [`encode`] for any channel count.
pub fn encode_channels(
    dir: &Path,
    name: &str,
    rate: u32,
    channels: u16,
    bits: u16,
    pcm: &[i32],
    encoder: Encoder,
) -> PathBuf {
    let wav_path = dir.join(format!("{name}.wav"));
    write_wav_pcm(&wav_path, rate, channels, bits, pcm).unwrap();
    let out = match encoder {
        Encoder::Flac => {
            let out = dir.join(format!("{name}.flac"));
            // A plain WAV header says nothing about which channel is which.
            let map: &[&str] = if channels > 2 { &["--channel-map=none"] } else { &[] };
            run(Command::new("flac").args(["--silent", "--force"]).args(map).arg("-o").arg(&out).arg(&wav_path));
            out
        }
        Encoder::Opus => {
            let out = dir.join(format!("{name}.opus"));
            run(Command::new("opusenc").args(["--quiet", "--bitrate", "160"]).arg(&wav_path).arg(&out));
            out
        }
        Encoder::Mp3 => {
            let out = dir.join(format!("{name}.mp3"));
            run(Command::new("lame").args(["--quiet", "-V", "2"]).arg(&wav_path).arg(&out));
            out
        }
    };
    std::fs::remove_file(&wav_path).unwrap();
    out
}

/// Cut the signal into three tracks and encode each on its own.
pub fn encode_tracks(dir: &Path, rate: u32, bits: u16, pcm: &[i32], encoder: Encoder) -> Vec<PathBuf> {
    let frames = pcm.len() / 2;
    let [a, b] = cuts(frames);
    [(0, a), (a, b), (b, frames)]
        .iter()
        .enumerate()
        .map(|(i, &(from, to))| encode(dir, &format!("track{}", i + 1), rate, bits, &pcm[from * 2..to * 2], encoder))
        .collect()
}

/// Decode a whole file with the crate's decoder, without any gain.
pub fn decode_all(path: &Path) -> (TrackDecoder, Vec<f32>) {
    let mut decoder = TrackDecoder::open(path).unwrap();
    let mut all = Vec::new();
    let mut block = Vec::new();
    while decoder.next_block(&mut block).unwrap() {
        all.extend_from_slice(&block);
    }
    (decoder, all)
}

/// Run `opusdec` and return its output as interleaved `f32` at 48 kHz.
pub fn opusdec_f32(path: &Path) -> Vec<f32> {
    let output = Command::new("opusdec")
        .args(["--quiet", "--rate", "48000", "--float"])
        .arg(path)
        .arg("-")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "opusdec failed on {}", path.display());
    output.stdout.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()
}

/// Decode a FLAC file with the reference decoder into raw little-endian signed PCM.
pub fn flac_tool_pcm(path: &Path) -> Vec<u8> {
    let output = Command::new("flac")
        .args(["-d", "-c", "-s", "--force-raw-format", "--endian=little", "--sign=signed"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "flac -d failed on {}", path.display());
    output.stdout
}

/// Decode an MP3 file with LAME's decoder, through a WAV file in `dir`.
pub fn lame_decode(path: &Path, dir: &Path) -> WavData {
    let wav = dir.join("lame-decoded.wav");
    run(Command::new("lame").args(["--decode", "--quiet"]).arg(path).arg(&wav));
    let data = read_wav(&wav);
    std::fs::remove_file(&wav).unwrap();
    data
}

pub fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

pub fn db(x: f64) -> f64 {
    if x > 0.0 { 20.0 * x.log10() } else { f64::NEG_INFINITY }
}

/// Error of a stream against a reference, measured in short windows.
pub struct ErrorProfile {
    /// RMS over the whole stream, dB relative to full scale.
    pub overall_db: f64,
    /// The worst window away from the track boundaries and the stream edges.
    pub body_worst_db: f64,
    /// The worst window within 10 ms of each boundary.
    pub boundary_worst_db: Vec<f64>,
    /// The largest single-sample error within 10 ms of each boundary.
    pub boundary_peak: Vec<f32>,
    /// The largest single-sample error away from the boundaries and the stream edges.
    pub body_peak: f32,
    /// The worst window in the 500 ms before and after each boundary (the 10 ms excluded).
    pub local_worst_db: Vec<f64>,
    /// The largest single-sample error in that neighbourhood.
    pub local_peak: Vec<f32>,
}

/// `out` and `reference` are interleaved stereo at `rate`; `boundaries` are frame positions.
pub fn error_profile(out: &[f32], reference: &[f32], rate: u32, boundaries: &[usize]) -> ErrorProfile {
    assert_eq!(out.len(), reference.len());
    let frames = out.len() / 2;
    let window = rate as usize / 200; // 5 ms
    let near = rate as usize / 100; // 10 ms
    let edge = rate as usize / 10; // 100 ms at each end of the stream
    let neighbourhood = rate as usize / 2; // 500 ms

    let frame_err = |n: usize| {
        let l = out[2 * n] - reference[2 * n];
        let r = out[2 * n + 1] - reference[2 * n + 1];
        (l, r)
    };
    let window_rms = |from: usize, to: usize| {
        let mut sum = 0.0f64;
        for n in from..to {
            let (l, r) = frame_err(n);
            sum += f64::from(l) * f64::from(l) + f64::from(r) * f64::from(r);
        }
        (sum / ((to - from) * 2) as f64).sqrt()
    };
    let is_near_boundary = |from: usize, to: usize| boundaries.iter().any(|&b| to + near > b && from < b + near);

    let mut body_worst = 0.0f64;
    let mut body_peak = 0.0f32;
    let mut from = edge;
    while from + window <= frames - edge {
        let to = from + window;
        if !is_near_boundary(from, to) {
            body_worst = body_worst.max(window_rms(from, to));
            for n in from..to {
                let (l, r) = frame_err(n);
                body_peak = body_peak.max(l.abs()).max(r.abs());
            }
        }
        from = to;
    }

    let mut boundary_worst_db = Vec::new();
    let mut boundary_peak = Vec::new();
    let mut local_worst_db = Vec::new();
    let mut local_peak = Vec::new();
    for &b in boundaries {
        // Slide the window one frame at a time: a click must not hide between two windows.
        let scan = |from: usize, to: usize| {
            let mut worst = 0.0f64;
            let mut peak = 0.0f32;
            for start in from..to - window {
                worst = worst.max(window_rms(start, start + window));
            }
            for n in from..to {
                let (l, r) = frame_err(n);
                peak = peak.max(l.abs()).max(r.abs());
            }
            (worst, peak)
        };
        let (worst, peak) = scan(b - near, b + near);
        boundary_worst_db.push(db(worst));
        boundary_peak.push(peak);

        // The same measurement on the half second before and after the boundary. The signal is
        // a sweep, so the codec's error depends on the position: the fair comparison for a
        // boundary is its own neighbourhood.
        let (before_worst, before_peak) = scan(b - neighbourhood, b - near);
        let (after_worst, after_peak) = scan(b + near, b + neighbourhood);
        local_worst_db.push(db(before_worst.max(after_worst)));
        local_peak.push(before_peak.max(after_peak));
    }

    ErrorProfile {
        overall_db: db(window_rms(0, frames)),
        body_worst_db: db(body_worst),
        body_peak,
        boundary_worst_db,
        boundary_peak,
        local_worst_db,
        local_peak,
    }
}

pub fn print_profile(label: &str, p: &ErrorProfile) {
    let round = |v: &[f64]| v.iter().map(|d| (d * 10.0).round() / 10.0).collect::<Vec<_>>();
    eprintln!("{label}:");
    eprintln!("  whole stream: rms {:.1} dB", p.overall_db);
    eprintln!(
        "  away from boundaries: worst 5 ms window {:.1} dB, largest sample error {:.2e}",
        p.body_worst_db, p.body_peak
    );
    eprintln!(
        "  within 10 ms of each boundary: worst 5 ms window {:?} dB, largest sample error {:?}",
        round(&p.boundary_worst_db),
        p.boundary_peak
    );
    eprintln!(
        "  the 500 ms around each boundary: worst 5 ms window {:?} dB, largest sample error {:?}",
        round(&p.local_worst_db),
        p.local_peak
    );
}

/// The Ogg page checksum (CRC-32, polynomial 0x04c11db7, no reflection, zero initial value).
fn ogg_crc(page: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &byte in page {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04c1_1db7 } else { crc << 1 };
        }
    }
    crc
}

/// Rewrite the pre-skip and output gain fields of the `OpusHead` packet, which sits alone on
/// the first Ogg page, and fix that page's checksum.
pub fn patch_opus_head(src: &Path, dst: &Path, pre_skip: Option<u16>, gain_q8: Option<i16>) {
    let mut bytes = std::fs::read(src).unwrap();
    assert_eq!(&bytes[..4], b"OggS");
    let segments = usize::from(bytes[26]);
    let payload = 27 + segments;
    let payload_len: usize = bytes[27..payload].iter().map(|&b| usize::from(b)).sum();
    let page_len = payload + payload_len;
    assert_eq!(&bytes[payload..payload + 8], b"OpusHead");
    if let Some(pre_skip) = pre_skip {
        bytes[payload + 10..payload + 12].copy_from_slice(&pre_skip.to_le_bytes());
    }
    if let Some(gain) = gain_q8 {
        bytes[payload + 16..payload + 18].copy_from_slice(&gain.to_le_bytes());
    }
    bytes[22..26].fill(0);
    let crc = ogg_crc(&bytes[..page_len]);
    bytes[22..26].copy_from_slice(&crc.to_le_bytes());
    std::fs::write(dst, bytes).unwrap();
}

/// Decoded contents of a WAV file.
#[derive(Debug)]
pub struct WavData {
    pub rate: u32,
    pub channels: u16,
    /// Bits per sample as stored in the file.
    pub bits: u16,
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
pub fn read_wav(path: &Path) -> WavData {
    let mut bytes = Vec::new();
    File::open(path).unwrap().read_to_end(&mut bytes).unwrap();
    parse_wav(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn parse_wav(bytes: &[u8]) -> io::Result<WavData> {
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
                    floats.extend(data.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)));
                }
                (1, 8) => {
                    ints.extend(data.iter().map(|&s| i32::from(s) - 128));
                    floats.extend(ints.iter().map(|&i| i as f32 / 128.0));
                }
                (1, 16) => {
                    ints.extend(data.as_chunks::<2>().0.iter().map(|c| i32::from(i16::from_le_bytes(*c))));
                    floats.extend(ints.iter().map(|&i| i as f32 / 32768.0));
                }
                (1, 24) => {
                    ints.extend(data.as_chunks::<3>().0.iter().map(|c| i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8));
                    floats.extend(ints.iter().map(|&i| i as f32 / 8_388_608.0));
                }
                _ => return Err(bad("unsupported WAV sample format")),
            }
            return Ok(WavData { rate, channels, bits, ints, floats });
        }
        pos = body + size + (size & 1);
    }
    Err(bad("no data chunk"))
}

/// Write interleaved integer samples (right-justified, 8, 16, 24 or 32 bits) as a PCM WAV file,
/// to feed the external encoders.
pub fn write_wav_pcm(path: &Path, rate: u32, channels: u16, bits: u16, samples: &[i32]) -> io::Result<()> {
    if !matches!(bits, 8 | 16 | 24 | 32) {
        return Err(bad("only 8, 16, 24 and 32-bit PCM can be written"));
    }
    let bytes = usize::from(bits / 8);
    let mut out = BufWriter::new(File::create(path)?);
    let data_len = (samples.len() * bytes) as u32;
    out.write_all(b"RIFF")?;
    let padding = data_len % 2;
    out.write_all(&(36 + data_len + padding).to_le_bytes())?;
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
        let s = if bits == 8 { s + 128 } else { *s };
        out.write_all(&s.to_le_bytes()[..bytes])?;
    }
    if padding != 0 {
        out.write_all(&[0])?;
    }
    out.flush()
}
