//! Tests of the decoding layer on generated signals: exact lengths, equality with the reference
//! decoders, Opus header fields patched to unusual values, and sample-accurate seeking.
//!
//! Run with `--nocapture` to see the measured figures.

use crate::common;
#[path = "../../../../tests/fixtures/corrupt_audio.rs"]
mod corrupt_audio;

#[test]
fn corrupted_audio_decodes_or_returns_an_error_within_the_deadline() {
    use std::{fs, sync::mpsc, thread, time::Duration};

    let (done, finished) = mpsc::channel();
    let worker = thread::spawn(move || {
        let dir = common::test_dir("corrupted-audio");
        for (extension, tool) in corrupt_audio::FORMATS {
            let Some(valid) = corrupt_audio::encoded(&dir, extension, tool) else { continue };
            let sample = dir.join(format!("sample.{extension}"));
            fs::write(&sample, &valid).unwrap();
            let (_, decoded) = common::decode_all(&sample);
            assert!(!decoded.is_empty(), "the {extension} control decodes");
            corrupt_audio::each_mutation(&valid, |case, bytes| {
                fs::write(&sample, bytes).unwrap();
                let opened = honeyamp_audio::decode::TrackDecoder::open(&sample);
                if bytes.is_empty() {
                    assert!(opened.is_err(), "{extension}: {case}");
                }
                let Ok(mut decoder) = opened else { return };
                let mut samples = Vec::new();
                let mut budget = decoded.len() * 4;
                for _ in 0..256 {
                    // A change in padding, tags or a recoverable frame can still leave
                    // playable audio. Open/decode errors and normal EOF both terminate.
                    if !matches!(decoder.next_block(&mut samples), Ok(true)) {
                        return;
                    }
                    budget = budget.checked_sub(samples.len()).unwrap_or_else(|| {
                        panic!("{extension}: {case} produced too many samples");
                    });
                    assert!(!samples.is_empty(), "{extension}: {case} gave an empty block");
                }
                panic!("{extension}: {case} did not reach EOF or return an error");
            });
        }
        done.send(()).unwrap();
    });
    if finished.recv_timeout(Duration::from_secs(10)) == Err(mpsc::RecvTimeoutError::Timeout) {
        panic!("decoder did not finish in 10 seconds");
    }
    worker.join().unwrap();
}

use std::path::Path;

use common::{Encoder, OPUS_TOLERANCE};
use honeyamp_audio::DecodeError;
use honeyamp_audio::decode::{Codec, TrackDecoder};

/// Frames of the three-second clips most tests here use.
const CLIP_SECONDS: usize = 3;

fn clip(rate: u32) -> Vec<i32> {
    let mut pcm = common::signal_pcm(rate, 16);
    pcm.truncate(rate as usize * CLIP_SECONDS * 2);
    pcm
}

// ---------------------------------------------------------------------------------------------
// Whole-file decoding
// ---------------------------------------------------------------------------------------------

#[test]
fn flac_decodes_to_the_exact_integers() {
    require_tools!("flac");
    let dir = common::test_dir("decode_flac");
    for (rate, bits) in [(44_100u32, 16u16), (96_000, 24)] {
        let mut source = common::signal_pcm(rate, bits);
        source.truncate(rate as usize * CLIP_SECONDS * 2 + 2 * 777);
        let file = common::encode(&dir, &format!("clip{bits}"), rate, bits, &source, Encoder::Flac);

        let mut decoder = TrackDecoder::open(&file).unwrap();
        let info = decoder.info().clone();
        assert_eq!(info.codec, Codec::Flac);
        assert_eq!((info.sample_rate, info.channels, info.bits_per_sample), (rate, 2, Some(u32::from(bits))));
        assert_eq!(info.frames, Some(source.len() as u64 / 2));
        assert!(info.md5.is_some(), "the encoder writes an MD5 of the audio");

        let mut ints = Vec::new();
        let mut block = Vec::new();
        while decoder.next_block_i32(&mut block).unwrap() {
            ints.extend_from_slice(&block);
        }
        assert!(ints == source, "{bits}-bit integers differ from the source");
        assert_eq!(decoder.position(), source.len() as u64 / 2);
        assert_eq!(decoder.decode_errors(), 0);

        // The same bytes as the reference decoder writes.
        let bytes: Vec<u8> = ints.iter().flat_map(|s| s.to_le_bytes()[..usize::from(bits / 8)].to_vec()).collect();
        assert!(bytes == common::flac_tool_pcm(&file), "differs from `flac -d`");

        // As floats every sample is an exact image of its integer.
        let (_, floats) = common::decode_all(&file);
        let scale = f64::from(1u32 << (bits - 1));
        assert_eq!(floats.len(), source.len());
        assert!(floats.iter().zip(&source).all(|(&f, &i)| f64::from(f) * scale == f64::from(i)));
    }
}

#[test]
fn opus_has_the_length_of_its_source_and_equals_the_reference_decoder() {
    require_tools!("opusenc", "opusdec");
    let dir = common::test_dir("decode_opus");
    // 48 kHz input, and 44.1 kHz input that the encoder resamples: decoding is always 48 kHz.
    for rate in [48_000u32, 44_100] {
        let mut source = common::signal_pcm(rate, 16);
        source.truncate(rate as usize * CLIP_SECONDS * 2 + 2 * 333);
        let file = common::encode(&dir, &format!("clip{rate}"), rate, 16, &source, Encoder::Opus);

        let (decoder, ours) = common::decode_all(&file);
        let info = decoder.info();
        assert_eq!(info.codec, Codec::Opus);
        assert_eq!(info.sample_rate, 48_000);
        let head = info.opus_head.unwrap();
        assert_eq!(head.input_sample_rate, rate);
        assert_eq!(head.output_gain_q8, 0);

        let reference = common::opusdec_f32(&file);
        assert_eq!(ours.len(), reference.len(), "frame count differs from opusdec at {rate} Hz");
        assert_eq!(info.frames, Some(ours.len() as u64 / 2), "the length was not known up front");
        if rate == 48_000 {
            assert_eq!(ours.len(), source.len(), "length differs from the source");
        }
        let diff = common::max_abs_diff(&ours, &reference);
        eprintln!("Opus from {rate} Hz vs opusdec: max difference {diff:.3e}");
        assert!(diff <= OPUS_TOLERANCE);
        assert_eq!(decoder.decode_errors(), 0);
    }
}

#[test]
fn mp3_has_the_length_of_its_source() {
    require_tools!("lame");
    let dir = common::test_dir("decode_mp3");
    let rate = 44_100;
    let mut source = clip(rate);
    source.truncate(source.len() - 2 * 431);
    let file = common::encode(&dir, "clip", rate, 16, &source, Encoder::Mp3);

    let (decoder, ours) = common::decode_all(&file);
    assert_eq!(decoder.info().codec, Codec::Mp3);
    assert_eq!(decoder.info().frames, Some(source.len() as u64 / 2));
    assert_eq!(ours.len(), source.len(), "encoder delay and padding were not removed exactly");

    // Aligned with the source: a shift by one frame would raise the error by tens of dB.
    let source_f32 = common::pcm_to_f32(&source, 16);
    let rms = |a: &[f32], b: &[f32]| {
        let sum: f64 = a.iter().zip(b).map(|(x, y)| f64::from(x - y).powi(2)).sum();
        common::db((sum / a.len() as f64).sqrt())
    };
    let aligned = rms(&ours, &source_f32);
    let shifted = rms(&ours[2..], &source_f32[..source_f32.len() - 2]);
    eprintln!("MP3 vs source: {aligned:.1} dB aligned, {shifted:.1} dB shifted by one frame");
    assert!(aligned < -40.0);
    assert!(shifted > aligned + 6.0);
}

#[test]
fn mp3_without_a_lame_header_plays_every_frame_like_lame_does() {
    require_tools!("lame");
    let dir = common::test_dir("decode_mp3_headerless");
    let rate = 44_100;
    let source = clip(rate);
    let wav = dir.join("clip.wav");
    common::write_wav_pcm(&wav, rate, 2, 16, &source).unwrap();
    // `-t` leaves out the Xing and LAME headers; with a variable bitrate the length the demuxer
    // estimates from the first frame is wrong as well.
    let file = dir.join("clip.mp3");
    common::run(std::process::Command::new("lame").args(["--quiet", "-V", "2", "-t"]).arg(&wav).arg(&file));

    let (decoder, ours) = common::decode_all(&file);
    assert_eq!(decoder.info().frames, None, "an estimated length must not be reported as known");
    let decoded = common::lame_decode(&file, &dir);
    assert_eq!(ours.len(), decoded.floats.len(), "not the frames LAME's decoder gives");
    assert!(ours.len() >= source.len(), "audio was cut off");
    let diff = common::max_abs_diff(&ours, &decoded.floats);
    eprintln!("MP3 without a LAME header: {} frames, max difference to lame --decode {diff:.3e}", ours.len() / 2);
    assert!(diff < 1.0e-3);

    // Seeking still lands on the frame a decode from the start delivers there.
    let mut decoder = TrackDecoder::open(&file).unwrap();
    let total = (ours.len() / 2) as u64;
    for frame in [0, 1, 528, 529, 1153, total / 2, total - 3000, 7] {
        assert_eq!(check_seek(&mut decoder, &ours, frame, 2000), 0.0, "seek to {frame}");
    }
}

#[test]
fn mp3_with_a_xing_header_but_no_lame_header_plays_like_lame_does() {
    require_tools!("lame");
    let dir = common::test_dir("decode_mp3_xing_only");
    let rate = 44_100;
    let source = clip(rate);
    let wav = dir.join("clip.wav");
    common::write_wav_pcm(&wav, rate, 2, 16, &source).unwrap();
    let with_lame = dir.join("lame.mp3");
    common::run(std::process::Command::new("lame").args(["--quiet", "-V", "2"]).arg(&wav).arg(&with_lame));
    // Blank out the LAME extension of the Xing header, as encoders other than LAME leave it.
    let mut bytes = std::fs::read(&with_lame).unwrap();
    let at = bytes.windows(4).position(|w| w == b"LAME").expect("a LAME header");
    bytes[at..at + 36].fill(0);
    let file = dir.join("xing.mp3");
    std::fs::write(&file, &bytes).unwrap();

    let (decoder, ours) = common::decode_all(&file);
    assert_eq!(decoder.info().frames, None, "nothing states the encoder delay and padding");
    let decoded = common::lame_decode(&file, &dir);
    assert_eq!(ours.len(), decoded.floats.len(), "not the frames LAME's decoder gives");
    assert!(common::max_abs_diff(&ours, &decoded.floats) < 1.0e-3);
    // The file with its LAME header still plays exactly the source.
    let (decoder, exact) = common::decode_all(&with_lame);
    assert_eq!(decoder.info().frames, Some((source.len() / 2) as u64));
    assert_eq!(exact.len(), source.len());
}

#[test]
fn flac_with_more_than_24_bits_is_refused() {
    require_tools!("flac");
    let dir = common::test_dir("decode_flac_32");
    let rate = 44_100;
    // Different channels, so that the encoder's stereo decorrelation has work to do.
    let pcm: Vec<i32> = common::signal_pcm(rate, 16)[..rate as usize * 2].iter().map(|s| s << 16).collect();
    let wav = dir.join("clip.wav");
    common::write_wav_pcm(&wav, rate, 2, 32, &pcm).unwrap();
    let file = dir.join("clip.flac");
    let encoded = std::process::Command::new("flac")
        .args(["--silent", "--force", "-o"])
        .arg(&file)
        .arg(&wav)
        .status()
        .is_ok_and(|status| status.success());
    if !encoded {
        eprintln!("this flac cannot encode 32-bit files: skipped");
        return;
    }
    let error = TrackDecoder::open(&file).err().expect("a 32-bit file must be refused");
    assert!(matches!(&error, DecodeError::Unsupported(message) if message.contains("32-bit")), "{error:?}");
    assert!(matches!(
        honeyamp_audio::waveform_peaks(&file, 10, &std::sync::atomic::AtomicBool::new(false)),
        Err(honeyamp_audio::AnalysisError::Decode(DecodeError::Unsupported(_)))
    ));
}

#[test]
fn a_chained_ogg_stream_is_reported_after_its_first_part() {
    require_tools!("opusenc");
    let dir = common::test_dir("decode_opus_chained");
    let rate = 48_000;
    let first = common::encode(&dir, "first", rate, 16, &clip(rate), Encoder::Opus);
    let second = common::encode(&dir, "second", rate, 16, &clip(rate)[..rate as usize], Encoder::Opus);
    let chained = dir.join("chained.opus");
    let mut bytes = std::fs::read(&first).unwrap();
    bytes.extend(std::fs::read(&second).unwrap());
    std::fs::write(&chained, bytes).unwrap();

    let mut decoder = TrackDecoder::open(&chained).unwrap();
    let mut block = Vec::new();
    let mut frames = 0;
    let error = loop {
        match decoder.next_block(&mut block) {
            Ok(true) => frames += block.len() / 2,
            Ok(false) => panic!("a chained stream must not end as if it were complete"),
            Err(error) => break error,
        }
    };
    assert_eq!(frames, rate as usize * CLIP_SECONDS, "the first part plays in full");
    assert!(matches!(error, DecodeError::Unsupported(_)), "{error:?}");
    assert_eq!(decoder.next_block(&mut block), Ok(false));
}

#[test]
fn opus_header_gain_is_applied_like_the_reference_decoder_does() {
    require_tools!("opusenc", "opusdec");
    let dir = common::test_dir("decode_opus_gain");
    let plain = common::encode(&dir, "plain", 48_000, 16, &clip(48_000), Encoder::Opus);
    let (_, unity) = common::decode_all(&plain);

    for gain_q8 in [-1664i16, 768, -32768] {
        let patched = dir.join(format!("gain_{gain_q8}.opus"));
        common::patch_opus_head(&plain, &patched, None, Some(gain_q8));
        let (decoder, ours) = common::decode_all(&patched);
        let head = decoder.info().opus_head.unwrap();
        assert_eq!(head.output_gain_q8, gain_q8);
        assert_eq!(head.output_gain_db(), f64::from(gain_q8) / 256.0);

        // Exactly the unity decode times the header's factor.
        let factor = head.output_gain_linear();
        assert_eq!(ours.len(), unity.len());
        assert!(ours.iter().zip(&unity).all(|(a, b)| *a == *b * factor));

        let peaks = honeyamp_audio::waveform_peaks(&patched, 8, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let waveform_peak = peaks.min.iter().chain(&peaks.max).map(|sample| sample.abs()).fold(0.0, f32::max);
        let decoded_peak = ours.iter().map(|sample| sample.abs()).fold(0.0, f32::max);
        assert_eq!(waveform_peak, decoded_peak, "the peak used for normalisation includes the header gain");

        // opusdec applies the header gain too; a decoder that ignores it is far off. With the
        // largest gains opusdec clips, so only moderate ones are compared.
        if gain_q8 == -1664 {
            let reference = common::opusdec_f32(&patched);
            assert_eq!(ours.len(), reference.len());
            let with = common::max_abs_diff(&ours, &reference);
            let without = common::max_abs_diff(&unity, &reference);
            eprintln!("header gain -6.5 dB: difference to opusdec {with:.3e} applied, {without:.3e} ignored");
            assert!(with <= OPUS_TOLERANCE);
            assert!(without > 0.1);
        }
    }
}

#[test]
fn opus_pre_skip_of_any_size_is_removed() {
    // opusenc always writes a pre-skip of 312, which fits inside the first 20 ms packet. Other
    // encoders use more (3840 is common), and nothing forbids less.
    require_tools!("opusenc", "opusdec");
    let dir = common::test_dir("decode_opus_pre_skip");
    let plain = common::encode(&dir, "plain", 48_000, 16, &clip(48_000), Encoder::Opus);
    let (plain_decoder, plain_pcm) = common::decode_all(&plain);
    assert_eq!(plain_decoder.info().opus_head.unwrap().pre_skip, 312);
    let plain_frames = plain_pcm.len() / 2;

    for pre_skip in [0u16, 1, 311, 959, 960, 961, 2500, 3840, 7000] {
        let patched = dir.join(format!("pre_skip_{pre_skip}.opus"));
        common::patch_opus_head(&plain, &patched, Some(pre_skip), None);
        let (decoder, ours) = common::decode_all(&patched);
        let frames = ours.len() / 2;
        assert_eq!(decoder.info().opus_head.unwrap().pre_skip, pre_skip);
        assert_eq!(decoder.info().frames, Some(frames as u64), "pre-skip {pre_skip}: length not known up front");
        assert_eq!(frames as i64, plain_frames as i64 + 312 - i64::from(pre_skip), "pre-skip {pre_skip}");

        let reference = common::opusdec_f32(&patched);
        assert_eq!(ours.len(), reference.len(), "pre-skip {pre_skip}: frame count differs from opusdec");
        let diff = common::max_abs_diff(&ours, &reference);
        eprintln!("pre-skip {pre_skip}: {frames} frames, max difference to opusdec {diff:.3e}");
        assert!(diff <= OPUS_TOLERANCE, "pre-skip {pre_skip}");

        // The stream is the plain one with more or less cut off its start.
        if pre_skip >= 312 {
            let offset = (usize::from(pre_skip) - 312) * 2;
            assert!(ours == plain_pcm[offset..], "pre-skip {pre_skip}: not a suffix of the plain stream");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Seeking
// ---------------------------------------------------------------------------------------------

/// Seek to `frame` and compare what follows with the same stretch of a decode from the start.
/// Returns the largest sample difference.
fn check_seek(decoder: &mut TrackDecoder, reference: &[f32], frame: u64, compare_frames: usize) -> f32 {
    let channels = decoder.info().channels;
    let total = reference.len() / channels;
    let reached = decoder.seek(frame).unwrap();
    let expected_position = (frame as usize).min(total);
    assert_eq!(reached as usize, expected_position, "seek to {frame} reported a different position");
    assert_eq!(decoder.position() as usize, expected_position);

    let mut got = Vec::new();
    let mut block = Vec::new();
    while got.len() < compare_frames * channels && decoder.next_block(&mut block).unwrap() {
        got.extend_from_slice(&block);
    }
    let want = &reference[expected_position * channels..];
    let n = got.len().min(want.len()).min(compare_frames * channels);
    assert!(
        n == compare_frames * channels || got.len() >= want.len(),
        "seek to {frame}: the stream ended {} frames early",
        (want.len() - got.len()) / channels
    );
    assert!(got.len() <= want.len().max(compare_frames * channels + 8192 * channels));
    if got.len() > want.len() {
        panic!("seek to {frame}: {} frames more than a decode from the start", (got.len() - want.len()) / channels);
    }
    common::max_abs_diff(&got[..n], &want[..n])
}

/// Positions that exercise every special case: the very start, inside the first packet, around
/// packet and page boundaries, the last page, the last frame and past the end.
fn seek_targets(total: u64) -> Vec<u64> {
    let mut targets = vec![0, 1, 100, 311, 312, 313, 959, 960, 961, 1151, 1152, 1153, 4095, 4096, 4097, 11_520, 48_000];
    for fraction in [3, 5, 7, 11, 13] {
        targets.push((total * fraction / 17) | 1);
    }
    for back in [96_000, 48_001, 48_000, 20_000, 1153, 961, 960, 2, 1, 0] {
        targets.push(total.saturating_sub(back));
    }
    targets.push(total + 5);
    targets.push(u64::MAX);
    targets
}

fn seek_everywhere(file: &Path, tolerance: f32) {
    let (_, reference) = common::decode_all(file);
    let mut decoder = TrackDecoder::open(file).unwrap();
    let channels = decoder.info().channels;
    let total = (reference.len() / channels) as u64;
    assert_eq!(decoder.info().frames, Some(total));

    let mut worst = 0.0f32;
    let targets = seek_targets(total);
    // Forwards, backwards and in a shuffled order, on one decoder.
    let mut order: Vec<u64> = targets.clone();
    order.extend(targets.iter().rev());
    order.extend(targets.iter().enumerate().map(|(i, _)| targets[(i * 7) % targets.len()]));
    for &frame in &order {
        let diff = check_seek(&mut decoder, &reference, frame, 30_000);
        assert!(diff <= tolerance, "{}: seek to {frame} of {total} differs by {diff:e}", file.display());
        worst = worst.max(diff);
    }

    // A seek as the first thing done with a fresh decoder, and a seek to the end.
    for &frame in &[0, 1, total / 2, total - 1] {
        let mut fresh = TrackDecoder::open(file).unwrap();
        let diff = check_seek(&mut fresh, &reference, frame, usize::MAX / 8);
        assert!(diff <= tolerance, "{}: first seek to {frame} differs by {diff:e}", file.display());
        worst = worst.max(diff);
    }
    let mut at_end = TrackDecoder::open(file).unwrap();
    assert_eq!(at_end.seek(total).unwrap(), total);
    let mut block = Vec::new();
    assert!(!at_end.next_block(&mut block).unwrap(), "a seek to the end must leave nothing to play");
    // And back from the end.
    assert!(check_seek(&mut at_end, &reference, total / 3, 10_000) <= tolerance);

    eprintln!("{}: {} seeks, largest difference to a decode from the start {worst:.3e}", file.display(), order.len());
}

#[test]
fn flac_seeks_are_bit_exact() {
    require_tools!("flac");
    let dir = common::test_dir("seek_flac");
    let source = common::signal_pcm(44_100, 16);
    let file = common::encode(&dir, "long", 44_100, 16, &source[..44_100 * 2 * 12 + 2 * 345], Encoder::Flac);
    seek_everywhere(&file, 0.0);
    // A file shorter than one block.
    let short = common::encode(&dir, "short", 44_100, 16, &source[..2 * 3000], Encoder::Flac);
    let (_, reference) = common::decode_all(&short);
    let mut decoder = TrackDecoder::open(&short).unwrap();
    for frame in [0, 1, 1500, 2999, 3000, 3001] {
        assert_eq!(check_seek(&mut decoder, &reference, frame, 3000), 0.0);
    }
}

#[test]
fn mp3_seeks_are_bit_exact() {
    require_tools!("lame");
    let dir = common::test_dir("seek_mp3");
    let source = common::signal_pcm(44_100, 16);
    let file = common::encode(&dir, "long", 44_100, 16, &source[..44_100 * 2 * 12 + 2 * 345], Encoder::Mp3);
    seek_everywhere(&file, 0.0);
}

#[test]
fn opus_seeks_match_a_decode_from_the_start() {
    require_tools!("opusenc");
    let dir = common::test_dir("seek_opus");
    let source = common::signal_pcm(48_000, 16);
    // Long enough for the seeks in the middle to go through the demuxer's bisection, with a
    // last page that holds trimmed padding.
    let long: Vec<i32> = source.iter().chain(&source).chain(&source[..48_000 * 2 * 2 + 2 * 345]).copied().collect();
    let file = common::encode(&dir, "long", 48_000, 16, &long, Encoder::Opus);
    seek_everywhere(&file, 1.0e-6);

    // A pre-skip longer than a packet, and a short file.
    let patched = dir.join("pre_skip.opus");
    common::patch_opus_head(&file, &patched, Some(3840), None);
    seek_everywhere(&patched, 1.0e-6);
    let short = common::encode(&dir, "short", 48_000, 16, &source[..48_000 * 2 * 3 + 2 * 345], Encoder::Opus);
    seek_everywhere(&short, 1.0e-6);
}

// ---------------------------------------------------------------------------------------------
// Files that cannot be played
// ---------------------------------------------------------------------------------------------

#[test]
fn files_that_are_not_audio_are_refused_without_a_panic() {
    let dir = common::test_dir("decode_broken");
    let cases: [(&str, Vec<u8>); 5] = [
        ("empty.flac", Vec::new()),
        ("text.opus", b"this is not an Ogg stream at all, just some text\n".repeat(200)),
        ("zeros.mp3", vec![0u8; 100_000]),
        ("noise.flac", (0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect()),
        ("magic.flac", b"fLaC".to_vec()),
    ];
    for (name, bytes) in cases {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        match TrackDecoder::open(&path) {
            Ok(mut decoder) => {
                // Opening may succeed on garbage that looks like a stream: decoding must still
                // end without a panic.
                let mut block = Vec::new();
                let mut frames = 0;
                while let Ok(true) = decoder.next_block(&mut block) {
                    frames += block.len();
                    assert!(frames < 100_000_000, "{name}: decoding does not end");
                }
            }
            Err(error) => eprintln!("{name}: {error}"),
        }
    }
    assert!(matches!(TrackDecoder::open(&dir), Err(DecodeError::Io { .. } | DecodeError::Unsupported(_))));
}

#[test]
fn a_truncated_file_plays_up_to_the_cut() {
    require_tools!("flac", "opusenc", "lame");
    let dir = common::test_dir("decode_truncated");
    for encoder in [Encoder::Flac, Encoder::Opus, Encoder::Mp3] {
        let rate = if encoder == Encoder::Opus { 48_000 } else { 44_100 };
        let whole = common::encode(&dir, "whole", rate, 16, &clip(rate), encoder);
        let bytes = std::fs::read(&whole).unwrap();
        let cut = dir.join(format!("cut.{}", whole.extension().unwrap().to_str().unwrap()));
        // Ogg pages of these files hold a second of audio each, and a cut page is lost whole.
        std::fs::write(&cut, &bytes[..bytes.len() * 5 / 6]).unwrap();

        let mut decoder = TrackDecoder::open(&cut).unwrap();
        let mut block = Vec::new();
        let mut frames = 0usize;
        loop {
            match decoder.next_block(&mut block) {
                Ok(true) => frames += block.len() / 2,
                Ok(false) => break,
                Err(error) => {
                    eprintln!("{encoder:?}: stopped with {error}");
                    break;
                }
            }
        }
        let full = rate as usize * CLIP_SECONDS;
        eprintln!("{encoder:?} cut at five sixths of its bytes: {frames} of {full} frames");
        assert!(frames > full / 3 && frames < full, "{encoder:?}: {frames} frames");
        // A seek past the cut ends the track instead of failing the engine.
        let _ = decoder.seek(full as u64 - 10);
        while let Ok(true) = decoder.next_block(&mut block) {}
    }
}
