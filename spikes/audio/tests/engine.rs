//! End-to-end tests of the engine on generated signals.
//!
//! One continuous stereo sweep is cut into three tracks at arbitrary sample positions, each
//! track is encoded separately with the real encoders (`flac`, `opusenc`, `lame`), and the queue
//! is played through the engine into a WAV file. A gapless engine must give back the uncut
//! signal. A test whose encoder is not installed prints `SKIPPED` and passes.
//!
//! Run with `--nocapture` to see the measured error figures.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use audio_spike::decode::TrackDecoder;
use audio_spike::engine::{self, PlayReport, QueueItem};
use audio_spike::file_sink::FileSink;
use audio_spike::gain::{self, GainMode, GainSource};
use audio_spike::verify;
use audio_spike::wav::{self, WavData, WavFormat};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

/// Length of the test signal.
const SECONDS: usize = 24;

macro_rules! require_tools {
    ($($tool:literal),+) => {
        $(
            if !verify::have_tool($tool) {
                eprintln!("SKIPPED: `{}` is not installed", $tool);
                return;
            }
        )+
    };
}

/// A fresh scratch directory inside the package's own `target/`.
fn test_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The test signal at time `t`: a different exponential sine sweep on each channel, so that a
/// swapped or duplicated channel cannot go unnoticed.
fn signal(t: f64) -> (f64, f64) {
    fn sweep(t: f64, f0: f64, f1: f64, amplitude: f64) -> f64 {
        let total = SECONDS as f64;
        let k = (f1 / f0).ln();
        let phase = 2.0 * PI * f0 * total / k * ((k * t / total).exp() - 1.0);
        amplitude * phase.sin()
    }
    (sweep(t, 80.0, 5000.0, 0.6), sweep(t, 130.0, 3000.0, 0.5))
}

/// The signal sampled at `rate`, as interleaved floats.
fn signal_f64(rate: u32) -> Vec<f64> {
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
fn signal_pcm(rate: u32, bits: u16) -> Vec<i32> {
    let scale = f64::from(1u32 << (bits - 1));
    signal_f64(rate).iter().map(|&x| (x * scale).round() as i32).collect()
}

fn pcm_to_f32(pcm: &[i32], bits: u16) -> Vec<f32> {
    let scale = f64::from(1u32 << (bits - 1));
    pcm.iter().map(|&s| (f64::from(s) / scale) as f32).collect()
}

/// Two cut positions (in frames) that line up with nothing: not with FLAC blocks (4096), Opus
/// frames (960), MP3 frames (1152) or the resampler's chunks (1024).
fn cuts(frames: usize) -> [usize; 2] {
    [frames * 3051 / 10_000 | 1, frames * 6571 / 10_000 | 1]
}

fn run(command: &mut Command) {
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap_or_else(|e| panic!("cannot start {command:?}: {e}"));
    assert!(status.success(), "{command:?} failed");
}

#[derive(Clone, Copy)]
enum Encoder {
    Flac,
    Opus,
    Mp3,
}

/// Write `pcm[from..to]` as a WAV file and encode it. Returns the encoded file.
fn encode(dir: &Path, name: &str, rate: u32, bits: u16, pcm: &[i32], encoder: Encoder) -> PathBuf {
    let wav_path = dir.join(format!("{name}.wav"));
    wav::write_wav_pcm(&wav_path, rate, 2, bits, pcm).unwrap();
    let out = match encoder {
        Encoder::Flac => {
            let out = dir.join(format!("{name}.flac"));
            run(Command::new("flac").args(["--silent", "--force", "-o"]).arg(&out).arg(&wav_path));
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
fn encode_tracks(dir: &Path, rate: u32, bits: u16, pcm: &[i32], encoder: Encoder) -> Vec<PathBuf> {
    let frames = pcm.len() / 2;
    let [a, b] = cuts(frames);
    [(0, a), (a, b), (b, frames)]
        .iter()
        .enumerate()
        .map(|(i, &(from, to))| encode(dir, &format!("track{}", i + 1), rate, bits, &pcm[from * 2..to * 2], encoder))
        .collect()
}

/// Play `files` through the engine into `out` and read the result back.
fn render(files: &[PathBuf], gains: Option<&[f32]>, rate: u32, format: WavFormat, out: &Path) -> (PlayReport, WavData) {
    let queue: Vec<QueueItem> = files
        .iter()
        .enumerate()
        .map(|(i, path)| QueueItem { path: path.clone(), gain: gains.map_or(1.0, |g| g[i]) })
        .collect();
    let mut sink = FileSink::create(out, rate, format).unwrap();
    // A small ring buffer on purpose: the stream wraps around it hundreds of times.
    let report = engine::play(queue, &mut sink, 3000).unwrap();
    assert!(report.skipped.is_empty(), "engine skipped files: {:?}", report.skipped);
    assert_eq!(report.frames_pushed, sink.frames(), "sink lost or invented frames");
    let data = wav::read_wav(out).unwrap();
    assert_eq!(data.rate, rate);
    assert_eq!(data.channels, 2);
    (report, data)
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

fn db(x: f64) -> f64 {
    if x > 0.0 { 20.0 * x.log10() } else { f64::NEG_INFINITY }
}

/// Error of `out` against `reference`, measured in short windows.
struct ErrorProfile {
    /// RMS over the whole stream, dB relative to full scale.
    overall_db: f64,
    /// The worst window away from the track boundaries and the stream edges.
    body_worst_db: f64,
    /// The worst window within 10 ms of each boundary.
    boundary_worst_db: Vec<f64>,
    /// The largest single-sample error within 10 ms of each boundary.
    boundary_peak: Vec<f32>,
    /// The largest single-sample error away from the boundaries and the stream edges.
    body_peak: f32,
    /// The worst window in the 500 ms before and after each boundary (the 10 ms excluded).
    local_worst_db: Vec<f64>,
    /// The largest single-sample error in that neighbourhood.
    local_peak: Vec<f32>,
}

/// `out` and `reference` are interleaved stereo at `rate`; `boundaries` are frame positions.
fn error_profile(out: &[f32], reference: &[f32], rate: u32, boundaries: &[usize]) -> ErrorProfile {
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

fn print_profile(label: &str, p: &ErrorProfile) {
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

// ---------------------------------------------------------------------------------------------
// FLAC
// ---------------------------------------------------------------------------------------------

#[test]
fn flac_tracks_at_native_rate_are_bit_identical_to_the_uncut_source() {
    require_tools!("flac");
    let dir = test_dir("flac_native");
    let rate = 44_100;
    let source = signal_pcm(rate, 16);
    let files = encode_tracks(&dir, rate, 16, &source, Encoder::Flac);
    let [a, b] = cuts(source.len() / 2);

    // Through a 16-bit file: the integers must be the source's integers.
    let (report, s16) = render(&files, None, rate, WavFormat::S16, &dir.join("s16.wav"));
    assert_eq!(s16.ints.len(), source.len(), "length differs from the source");
    assert!(s16.ints == source, "16-bit output differs from the source");

    // Through a float file: the engine's stream itself must be exact, not just close enough
    // to round back to the right integers.
    let (_, f32_out) = render(&files, None, rate, WavFormat::F32, &dir.join("f32.wav"));
    assert_eq!(f32_out.floats.len(), source.len());
    let exact = f32_out.floats.iter().zip(&source).all(|(&f, &i)| f64::from(f) * 32768.0 == f64::from(i));
    assert!(exact, "float stream is not an exact image of the source");

    let starts: Vec<u64> = report.marks.iter().map(|m| m.start_frame).collect();
    assert_eq!(starts, vec![0, a as u64, b as u64], "track boundaries are misplaced");
    for mark in &report.marks {
        assert_eq!(Some(mark.source_frames), mark.expected_frames);
    }
}

#[test]
fn flac_24_bit_is_bit_identical() {
    require_tools!("flac");
    let dir = test_dir("flac_24");
    let rate = 96_000;
    let source = signal_pcm(rate, 24);
    let files = encode_tracks(&dir, rate, 24, &source, Encoder::Flac);
    let (_, out) = render(&files, None, rate, WavFormat::S24, &dir.join("s24.wav"));
    assert_eq!(out.ints.len(), source.len());
    assert!(out.ints == source, "24-bit output differs from the source");

    for file in &files {
        let check = verify::check_flac(file, true).unwrap();
        assert!(check.passed(), "{check:?}");
        assert_eq!(check.bits, 24);
    }
}

#[test]
fn flac_resampled_matches_a_one_pass_resample_of_the_uncut_source() {
    require_tools!("flac");
    let dir = test_dir("flac_resampled");
    let (in_rate, out_rate) = (44_100u32, 48_000u32);
    let source = signal_pcm(in_rate, 16);
    let frames_in = source.len() / 2;
    let files = encode_tracks(&dir, in_rate, 16, &source, Encoder::Flac);
    let whole = encode(&dir, "whole", in_rate, 16, &source, Encoder::Flac);

    let (report, split) = render(&files, None, out_rate, WavFormat::F32, &dir.join("split.wav"));
    let (_, uncut) = render(&[whole], None, out_rate, WavFormat::F32, &dir.join("whole.wav"));

    // 24 s at 44.1 kHz is exactly 24 s at 48 kHz.
    let frames_out = frames_in * 160 / 147;
    assert_eq!(split.frames(), frames_out, "resampled length is wrong");
    assert_eq!(uncut.frames(), frames_out);

    // Reference 1: the same engine fed the uncut file. The resampler state carries across
    // tracks, so the split queue must produce the very same samples.
    let diff_engine = max_abs_diff(&split.floats, &uncut.floats);
    eprintln!("split vs uncut through the engine: max difference {diff_engine:.3e}");
    assert_eq!(diff_engine, 0.0, "track boundaries changed the resampled output");

    // Reference 2: rubato's own whole-clip method on the source samples, bypassing the
    // engine and its streaming wrapper.
    let source_f32 = pcm_to_f32(&source, 16);
    let mut resampler = Fft::<f32>::new(in_rate as usize, out_rate as usize, 1024, 2, FixedSync::Input).unwrap();
    let input = InterleavedSlice::new(&source_f32, 2, frames_in).unwrap();
    let reference = resampler.process_all(&input, frames_in, None).unwrap().take_data();
    assert_eq!(reference.len(), split.floats.len());
    let diff_rubato = max_abs_diff(&split.floats, &reference);
    eprintln!("split vs rubato process_all: max difference {diff_rubato:.3e}");
    assert!(diff_rubato <= 1e-6, "differs from a one-pass resample by {diff_rubato:e}");

    // Reference 3: the signal computed directly at 48 kHz. This bounds the resampler's own
    // error and shows that the boundaries are no worse than any other place.
    let analytic: Vec<f32> = signal_f64(out_rate).iter().map(|&x| x as f32).collect();
    let boundaries: Vec<usize> = cuts(frames_in).iter().map(|&c| c * 160 / 147).collect();
    let profile = error_profile(&split.floats, &analytic, out_rate, &boundaries);
    print_profile("FLAC 44.1 -> 48 kHz vs analytic signal", &profile);
    assert!(profile.body_worst_db < -80.0, "resampler error is too high");
    for (i, &at_boundary) in profile.boundary_worst_db.iter().enumerate() {
        assert!(
            at_boundary <= profile.body_worst_db + 1.0,
            "boundary {i} is worse than the rest of the stream: {at_boundary:.1} dB vs {:.1} dB",
            profile.body_worst_db
        );
        assert!(profile.boundary_peak[i] <= profile.body_peak * 1.5);
    }

    // The reported boundaries are where the tracks really start.
    let starts: Vec<u64> = report.marks.iter().map(|m| m.start_frame).collect();
    let expected: Vec<u64> =
        [0usize, cuts(frames_in)[0], cuts(frames_in)[1]].iter().map(|&c| (c as u64 * 160).div_ceil(147)).collect();
    assert_eq!(starts, expected);
}

#[test]
fn a_rate_change_in_the_queue_ends_the_resampler_session_cleanly() {
    require_tools!("flac");
    let dir = test_dir("rate_change");
    let low = signal_pcm(44_100, 16);
    let high = signal_pcm(48_000, 16);
    let low_frames = 100_001usize;
    let high_frames = 77_777usize;
    let first = encode(&dir, "low", 44_100, 16, &low[..low_frames * 2], Encoder::Flac);
    let second = encode(&dir, "high", 48_000, 16, &high[..high_frames * 2], Encoder::Flac);
    let third = encode(&dir, "low2", 44_100, 16, &low[..low_frames * 2], Encoder::Flac);

    let (report, out) = render(&[first, second, third], None, 48_000, WavFormat::F32, &dir.join("out.wav"));
    let resampled = (low_frames * 160).div_ceil(147);
    assert_eq!(out.frames(), resampled + high_frames + resampled);
    let starts: Vec<u64> = report.marks.iter().map(|m| m.start_frame).collect();
    assert_eq!(starts, vec![0, resampled as u64, (resampled + high_frames) as u64]);

    // The 48 kHz track in the middle is not resampled: it must come through bit-exact.
    let middle = &out.floats[resampled * 2..(resampled + high_frames) * 2];
    let exact = middle.iter().zip(&high).all(|(&f, &i)| f64::from(f) * 32768.0 == f64::from(i));
    assert!(exact, "the native-rate track was altered");
}

#[test]
fn mono_is_played_on_both_channels() {
    require_tools!("flac");
    let dir = test_dir("mono");
    let rate = 44_100;
    let frames = 50_000;
    let mono: Vec<i32> = signal_pcm(rate, 16).iter().step_by(2).take(frames).copied().collect();
    let wav_path = dir.join("mono.wav");
    wav::write_wav_pcm(&wav_path, rate, 1, 16, &mono).unwrap();
    let flac = dir.join("mono.flac");
    run(Command::new("flac").args(["--silent", "--force", "-o"]).arg(&flac).arg(&wav_path));

    let (_, out) = render(&[flac], None, rate, WavFormat::S16, &dir.join("out.wav"));
    assert_eq!(out.frames(), frames);
    assert!(out.ints.chunks_exact(2).zip(&mono).all(|(lr, &m)| lr[0] == m && lr[1] == m));
}

// ---------------------------------------------------------------------------------------------
// Opus
// ---------------------------------------------------------------------------------------------

/// Decode each file with `opusdec` and lay the results end to end.
fn opusdec_concat(files: &[PathBuf]) -> (Vec<f32>, Vec<usize>) {
    let mut all = Vec::new();
    let mut lengths = Vec::new();
    for file in files {
        let pcm = verify::opusdec_f32(file).unwrap();
        lengths.push(pcm.len() / 2);
        all.extend_from_slice(&pcm);
    }
    (all, lengths)
}

#[test]
fn opus_tracks_are_gapless_and_sample_exact_in_length() {
    require_tools!("opusenc", "opusdec");
    let dir = test_dir("opus_48k");
    let rate = 48_000;
    let source = signal_pcm(rate, 16);
    let frames = source.len() / 2;
    let files = encode_tracks(&dir, rate, 16, &source, Encoder::Opus);
    let [a, b] = cuts(frames);

    let (report, out) = render(&files, None, rate, WavFormat::F32, &dir.join("out.wav"));

    // Length: every track gives back exactly the frames it was encoded from.
    assert_eq!(out.frames(), frames, "total length differs from the source");
    let lengths: Vec<u64> = report.marks.iter().map(|m| m.source_frames).collect();
    assert_eq!(lengths, vec![a as u64, (b - a) as u64, (frames - b) as u64]);
    let starts: Vec<u64> = report.marks.iter().map(|m| m.start_frame).collect();
    assert_eq!(starts, vec![0, a as u64, b as u64]);
    for mark in &report.marks {
        assert_eq!(Some(mark.source_frames), mark.expected_frames, "length was not known up front");
        assert_eq!(mark.decode_errors, 0);
    }

    // Against the reference decoder: the stream is what `opusdec` produces for the same files.
    let (reference, reference_lengths) = opusdec_concat(&files);
    assert_eq!(reference_lengths, vec![a, b - a, frames - b]);
    let diff = max_abs_diff(&out.floats, &reference);
    eprintln!("Opus engine vs opusdec: max difference {diff:.3e}");
    assert!(diff <= verify::OPUS_TOLERANCE);

    // Against the source: no click at the boundaries.
    let source_f32 = pcm_to_f32(&source, 16);
    let profile = error_profile(&out.floats, &source_f32, rate, &[a, b]);
    print_profile("Opus 160 kbit/s vs source", &profile);
    assert!(profile.overall_db < -40.0, "the decoded stream does not resemble the source");
    for (i, &at_boundary) in profile.boundary_worst_db.iter().enumerate() {
        // The error energy at a boundary is no higher than the worst place inside a track,
        // and not much higher than in the boundary's own neighbourhood. The slack is for the
        // window that straddles two independently encoded tracks: how well they join is a
        // property of the encoder build (2 dB was seen with one), while a click from a
        // dropped or repeated block of samples would stand out by tens of dB.
        assert!(
            at_boundary <= profile.body_worst_db,
            "boundary {i} is worse than the worst place inside a track: {at_boundary:.1} dB vs {:.1} dB",
            profile.body_worst_db
        );
        assert!(
            at_boundary <= profile.local_worst_db[i] + 6.0,
            "boundary {i} is worse than its neighbourhood: {at_boundary:.1} dB vs {:.1} dB",
            profile.local_worst_db[i]
        );
    }

    // The same comparison for what the engine could get wrong. Against `opusdec`, the engine's
    // stream is identical at the boundaries too, so whatever error the boundaries carry
    // against the source is in the encoded files, not added by the player.
    let against_reference = error_profile(&out.floats, &reference, rate, &[a, b]);
    for (i, &peak) in against_reference.boundary_peak.iter().enumerate() {
        assert!(peak <= verify::OPUS_TOLERANCE, "engine differs from opusdec at boundary {i}");
    }

    // For scale, the two mistakes a player can make. A one-frame slip after the first boundary
    // is what an off-by-one in the trimming would cause; playing the pre-skip instead of
    // dropping it is what no trimming at all would cause.
    let mut slipped = out.floats.clone();
    slipped.copy_within(a * 2..(frames - 1) * 2, (a + 1) * 2);
    let slip = error_profile(&slipped, &source_f32, rate, &[a, b]);
    eprintln!(
        "Opus with a one-frame slip after the first boundary: whole stream rms {:.1} dB (was {:.1} dB)",
        slip.overall_db, profile.overall_db
    );
    assert!(slip.overall_db > profile.overall_db + 6.0, "the test cannot see a one-frame slip");
}

#[test]
fn opus_from_44k1_sources_matches_opusdec_frame_for_frame() {
    // The owner's files are made from 44.1 kHz FLAC: opusenc resamples to 48 kHz and records
    // the original rate in the header. Decoding stays at 48 kHz.
    require_tools!("opusenc", "opusdec");
    let dir = test_dir("opus_44k1");
    let source = signal_pcm(44_100, 16);
    let files = encode_tracks(&dir, 44_100, 16, &source, Encoder::Opus);

    for file in &files {
        let decoder = TrackDecoder::open(file).unwrap();
        assert_eq!(decoder.info().sample_rate, 48_000);
        assert_eq!(decoder.info().opus_head.unwrap().input_sample_rate, 44_100);
        let check = verify::check_opus(file).unwrap();
        assert!(check.passed(), "{check:?}");
    }

    let (report, out) = render(&files, None, 48_000, WavFormat::F32, &dir.join("out.wav"));
    let (reference, lengths) = opusdec_concat(&files);
    assert_eq!(out.frames() * 2, reference.len());
    assert_eq!(report.marks.iter().map(|m| m.source_frames as usize).collect::<Vec<_>>(), lengths);
    assert!(max_abs_diff(&out.floats, &reference) <= verify::OPUS_TOLERANCE);

    // Each track is the resampled length of its source, give or take one frame of rounding
    // inside opusenc, so the sum can be off from 24 s by at most a few frames.
    let drift = out.frames() as i64 - (48_000 * SECONDS) as i64;
    eprintln!("Opus from 44.1 kHz: total length is {drift:+} frames from the ideal 24 s at 48 kHz");
    assert!(drift.abs() <= 3);

    let analytic: Vec<f32> = signal_f64(48_000).iter().map(|&x| x as f32).collect();
    if out.floats.len() == analytic.len() {
        let boundaries: Vec<usize> = report.marks[1..].iter().map(|m| m.start_frame as usize).collect();
        let profile = error_profile(&out.floats, &analytic, 48_000, &boundaries);
        print_profile("Opus from 44.1 kHz vs analytic signal", &profile);
    }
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
fn patch_opus_head(src: &Path, dst: &Path, pre_skip: Option<u16>, gain_q8: Option<i16>) {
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

#[test]
fn opus_header_gain_is_applied_by_opusdec_and_must_be_applied_by_us() {
    require_tools!("opusenc", "opusdec");
    let dir = test_dir("opus_header_gain");
    let source = signal_pcm(48_000, 16);
    let plain = encode(&dir, "plain", 48_000, 16, &source[..48_000 * 2 * 3], Encoder::Opus);
    let patched = dir.join("gain.opus");
    // -6.5 dB in Q7.8.
    patch_opus_head(&plain, &patched, None, Some(-1664));

    let check = verify::check_opus(&patched).unwrap();
    eprintln!(
        "header gain {:+.2} dB: difference to opusdec {:.3e} with the gain applied by us, {:.3e} without",
        check.header_gain_db, check.max_diff_with_header_gain, check.max_diff_raw
    );
    assert_eq!(check.header_gain_db, -6.5);
    // opusdec applies the header gain; Symphonia and the adapter do not.
    assert!(check.max_diff_with_header_gain <= verify::OPUS_TOLERANCE);
    assert!(check.max_diff_raw > 0.1);
    assert!(check.passed());

    // The gain module adds it in every mode, also when loudness normalisation is off.
    let mut tags = gain::read_tags(&patched).unwrap();
    tags.opus_header_gain = TrackDecoder::open(&patched).unwrap().info().opus_head.map(|h| h.output_gain_q8);
    let off = gain::resolve(&tags, GainMode::Off);
    assert!((off.total_db + 6.5).abs() < 1e-9);

    // And the engine with that gain reproduces opusdec.
    let (_, out) = render(&[patched.clone()], Some(&[off.linear]), 48_000, WavFormat::F32, &dir.join("out.wav"));
    let reference = verify::opusdec_f32(&patched).unwrap();
    assert_eq!(out.floats.len(), reference.len());
    assert!(max_abs_diff(&out.floats, &reference) <= verify::OPUS_TOLERANCE);
}

#[test]
fn opus_pre_skip_longer_than_the_first_packet_is_still_removed() {
    // opusenc always writes a pre-skip of 312, which fits inside the first 20 ms packet. Other
    // encoders use more (3840 is common). The adapter trims only within the first packet, so
    // the decoder wrapper has to finish the job.
    require_tools!("opusenc", "opusdec");
    let dir = test_dir("opus_pre_skip");
    let source = signal_pcm(48_000, 16);
    let plain = encode(&dir, "plain", 48_000, 16, &source[..48_000 * 2 * 3], Encoder::Opus);
    let plain_frames = verify::check_opus(&plain).unwrap().frames;

    for pre_skip in [960u16, 961, 2500, 3840] {
        let patched = dir.join(format!("pre_skip_{pre_skip}.opus"));
        patch_opus_head(&plain, &patched, Some(pre_skip), None);
        let check = verify::check_opus(&patched).unwrap();
        eprintln!(
            "pre-skip {pre_skip}: {} frames, opusdec {} frames, max difference {:.3e}",
            check.frames, check.reference_frames, check.max_diff_with_header_gain
        );
        assert_eq!(check.pre_skip, pre_skip);
        assert_eq!(check.frames, check.reference_frames, "pre-skip {pre_skip}");
        assert_eq!(check.frames, plain_frames - u64::from(pre_skip - 312));
        assert!(check.passed(), "{check:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// MP3
// ---------------------------------------------------------------------------------------------

#[test]
fn mp3_tracks_have_exact_length_from_the_lame_header() {
    require_tools!("lame");
    let dir = test_dir("mp3");
    let rate = 44_100;
    let source = signal_pcm(rate, 16);
    let frames = source.len() / 2;
    let files = encode_tracks(&dir, rate, 16, &source, Encoder::Mp3);
    let [a, b] = cuts(frames);

    let (report, out) = render(&files, None, rate, WavFormat::F32, &dir.join("out.wav"));
    let lengths: Vec<u64> = report.marks.iter().map(|m| m.source_frames).collect();
    eprintln!("MP3 track lengths {lengths:?}, source {:?}", [a, b - a, frames - b]);
    assert_eq!(lengths, vec![a as u64, (b - a) as u64, (frames - b) as u64]);
    assert_eq!(out.frames(), frames, "total length differs from the source");
    for mark in &report.marks {
        assert_eq!(Some(mark.source_frames), mark.expected_frames);
    }

    let source_f32 = pcm_to_f32(&source, 16);
    let profile = error_profile(&out.floats, &source_f32, rate, &[a, b]);
    print_profile("MP3 (lame -V 2) vs source", &profile);
    assert!(profile.overall_db < -40.0, "the decoded stream does not resemble the source");

    // The reference decoder, track by track, laid end to end.
    let mut reference: Vec<f32> = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let decoded = dir.join(format!("lame{i}.wav"));
        run(Command::new("lame").args(["--decode", "--quiet"]).arg(file).arg(&decoded));
        reference.extend_from_slice(&wav::read_wav(&decoded).unwrap().floats);
    }
    assert_eq!(reference.len(), out.floats.len(), "`lame --decode` disagrees about the length");
    let against_lame = error_profile(&out.floats, &reference, rate, &[a, b]);
    print_profile("MP3 engine vs `lame --decode` (16-bit)", &against_lame);
    // Two different decoders and a 16-bit reference: close, not identical.
    assert!(against_lame.overall_db < -80.0);

    // MP3 frames overlap, and separately encoded tracks cannot share that overlap, so a bump
    // at the joins is in the files themselves: the reference decoder shows the same one. It
    // must stay a bump, not a gap, and the engine must not add to it.
    for (i, &at_boundary) in profile.boundary_worst_db.iter().enumerate() {
        assert!(at_boundary < -30.0, "boundary error {at_boundary:.1} dB looks like a gap");
        assert!(
            against_lame.boundary_worst_db[i] < -80.0,
            "the engine differs from the reference decoder at boundary {i}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Gain through the whole chain
// ---------------------------------------------------------------------------------------------

#[test]
fn replaygain_tags_are_read_from_flac_and_applied() {
    require_tools!("flac", "metaflac");
    let dir = test_dir("gain_flac");
    let rate = 44_100;
    let source = signal_pcm(rate, 16);
    let frames = 60_000;
    let flac = encode(&dir, "tagged", rate, 16, &source[..frames * 2], Encoder::Flac);
    run(Command::new("metaflac")
        .args([
            "--set-tag=REPLAYGAIN_TRACK_GAIN=-7.03 dB",
            "--set-tag=REPLAYGAIN_TRACK_PEAK=0.600000",
            "--set-tag=REPLAYGAIN_ALBUM_GAIN=+2.50 dB",
            "--set-tag=REPLAYGAIN_ALBUM_PEAK=0.988553",
        ])
        .arg(&flac));

    let tags = gain::read_tags(&flac).unwrap();
    assert_eq!(tags.rg_track_gain, Some(-7.03));
    assert_eq!(tags.rg_track_peak, Some(0.6));
    assert_eq!(tags.rg_album_gain, Some(2.5));
    assert_eq!(tags.rg_album_peak, Some(0.988553));
    assert_eq!(tags.r128_track_gain, None);

    let track = gain::resolve(&tags, GainMode::Track);
    assert_eq!(track.source, GainSource::ReplayGainTrack);
    assert!(!track.limited);
    // +2.5 dB on a 0.988553 peak would clip: the album gain is limited to 1 / peak.
    let album = gain::resolve(&tags, GainMode::Album);
    assert_eq!(album.source, GainSource::ReplayGainAlbum);
    assert!(album.limited);
    assert!((f64::from(album.linear) - 1.0 / 0.988553).abs() < 1e-6);

    let (_, out) = render(&[flac], Some(&[track.linear]), rate, WavFormat::F32, &dir.join("out.wav"));
    let expected: Vec<f32> = pcm_to_f32(&source[..frames * 2], 16).iter().map(|&s| s * track.linear).collect();
    assert_eq!(out.floats.len(), expected.len());
    assert_eq!(max_abs_diff(&out.floats, &expected), 0.0);
    let peak = out.floats.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!((f64::from(peak) - 0.6 * gain::db_to_linear(-7.03)).abs() < 1e-3);
}

#[test]
fn r128_tags_are_read_from_opus() {
    require_tools!("opusenc");
    let dir = test_dir("gain_opus");
    let source = signal_pcm(48_000, 16);
    let wav_path = dir.join("in.wav");
    wav::write_wav_pcm(&wav_path, 48_000, 2, 16, &source[..48_000 * 2]).unwrap();
    let opus = dir.join("tagged.opus");
    run(Command::new("opusenc")
        .args(["--quiet", "--bitrate", "160"])
        .args(["--comment", "R128_TRACK_GAIN=-1914", "--comment", "R128_ALBUM_GAIN=-1844"])
        .arg(&wav_path)
        .arg(&opus));

    let mut tags = gain::read_tags(&opus).unwrap();
    assert_eq!(tags.r128_track_gain, Some(-1914));
    assert_eq!(tags.r128_album_gain, Some(-1844));
    assert_eq!(tags.rg_track_gain, None);
    tags.opus_header_gain = TrackDecoder::open(&opus).unwrap().info().opus_head.map(|h| h.output_gain_q8);
    assert_eq!(tags.opus_header_gain, Some(0));

    let album = gain::resolve(&tags, GainMode::Album);
    assert_eq!(album.source, GainSource::R128Album);
    assert!((album.total_db - (-1844.0 / 256.0 + 5.0)).abs() < 1e-9);
    let track = gain::resolve(&tags, GainMode::Track);
    assert_eq!(track.source, GainSource::R128Track);
    assert!((track.total_db - (-1914.0 / 256.0 + 5.0)).abs() < 1e-9);
}
