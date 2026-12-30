//! End-to-end tests of gapless playback on generated signals.
//!
//! A continuous stereo sweep is cut at arbitrary sample positions. Each track is encoded
//! separately and the queue is played through the engine into a WAV file. The result is checked
//! against the original signal or independently decoded reference samples.
//!
//! Run with `--nocapture` to see the measured error figures.

use crate::common;

use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::harness::{self, events_until, finished, render, started, tracks};
use common::{Encoder, OPUS_TOLERANCE, SECONDS, cuts, encode, encode_tracks, max_abs_diff, pcm_to_f32, signal_pcm};
use honeyamp_audio::loudness::{self, LoudnessConfig, LoudnessMode, LoudnessSource, LoudnessTags};
use honeyamp_audio::output::NullSink;
use honeyamp_audio::{DecodeError, Engine, EngineConfig, Event, Track, WavFormat};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

#[test]
fn aac_alac_pcm_and_vorbis_keep_two_tracks_gapless() {
    use honeyamp_audio::decode::{Codec, TrackDecoder};

    require_tools!("ffmpeg");
    let encoders = Command::new("ffmpeg").args(["-hide_banner", "-encoders"]).output().expect("list encoders");
    let encoders = String::from_utf8_lossy(&encoders.stdout);
    let vorbis = if encoders.lines().any(|line| line.split_whitespace().nth(1) == Some("libvorbis")) {
        "libvorbis"
    } else {
        "vorbis"
    };
    let dir = common::test_dir("additional_gapless");
    let rate = 44_100;
    let source = signal_pcm(rate, 16);
    let sizes = [31_337, 43_259];
    for (codec, encoder, ext, format, tolerance) in [
        (Codec::Aac, "aac", "mp4", "mp4", 0.001),
        (Codec::Alac, "alac", "m4a", "ipod", 0.0),
        (Codec::Wav, "pcm_s16le", "wav", "wav", 0.0),
        (Codec::Aiff, "pcm_s16be", "aiff", "aiff", 0.0),
        (Codec::Aiff, "pcm_s16le", "aifc", "aiff", 0.0),
        (Codec::Vorbis, vorbis, "ogg", "ogg", 0.001),
    ] {
        if !encoders.lines().any(|line| line.split_whitespace().nth(1) == Some(encoder)) {
            eprintln!("SKIPPED: ffmpeg encoder {encoder} is unavailable");
            continue;
        }
        let mut files = Vec::new();
        let mut reference = Vec::new();
        let mut start = 0;
        for (index, frames) in sizes.into_iter().enumerate() {
            let input = dir.join("input.wav");
            let samples = &source[start * 2..(start + frames) * 2];
            common::write_wav_pcm(&input, rate, 2, 16, samples).expect("write source");
            let path = dir.join(format!("{ext}-{index}.{ext}"));
            let mut command = Command::new("ffmpeg");
            command.args(["-v", "error", "-y", "-i"]).arg(input).args([
                "-strict",
                "experimental",
                "-c:a",
                encoder,
                "-f",
                format,
            ]);
            let output = command.arg(&path).output().expect("encode");
            assert!(output.status.success(), "{ext}: {}", String::from_utf8_lossy(&output.stderr));

            let mut decoder = TrackDecoder::open(&path).unwrap_or_else(|error| panic!("{ext}: {error}"));
            assert_eq!(decoder.info().codec, codec, "{ext}");
            assert_eq!(decoder.info().frames, Some(frames as u64), "{ext}");
            let mut block = Vec::new();
            let mut decoded = Vec::new();
            while decoder.next_block(&mut block).expect("decode") {
                decoded.extend_from_slice(&block);
            }
            assert_eq!(decoded.len(), frames * 2, "{ext}");
            if tolerance == 0.0 {
                assert_eq!(decoded, pcm_to_f32(samples, 16), "{ext}");
            } else {
                // AAC reference decoders can return a whole padded last frame.
                let output = Command::new("ffmpeg")
                    .args(["-v", "error", "-i"])
                    .arg(&path)
                    .args(["-af", &format!("atrim=end_sample={frames}"), "-f", "f32le", "-"])
                    .output()
                    .expect("reference decode");
                assert!(output.status.success(), "{ext}: {}", String::from_utf8_lossy(&output.stderr));
                let expected: Vec<f32> =
                    output.stdout.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect();
                assert_eq!(expected.len(), decoded.len(), "{ext}");
                assert!(max_abs_diff(&expected, &decoded) < tolerance, "{ext}");
            }
            let seek = frames / 2;
            assert_eq!(decoder.seek(seek as u64).expect("seek"), seek as u64);
            assert!(decoder.next_block(&mut block).expect("decode after seek"), "{ext}");
            assert!(max_abs_diff(&block, &decoded[seek * 2..seek * 2 + block.len()]) <= tolerance, "{ext}");
            reference.extend(decoded);
            files.push(path);
            start += frames;
        }
        let (events, wav) = render(tracks(&files, None), rate, WavFormat::F32, &dir.join("render.wav"));
        assert_eq!(started(&events), [1, 2], "{ext}");
        assert_eq!(finished(&events), [1, 2], "{ext}");
        assert_eq!(wav.frames(), sizes.iter().sum::<usize>(), "{ext}");
        assert_eq!(wav.floats, reference, "{ext}");
    }
}

// ---------------------------------------------------------------------------------------------
// FLAC
// ---------------------------------------------------------------------------------------------

#[test]
fn flac_tracks_at_native_rate_are_bit_identical_to_the_uncut_source() {
    require_tools!("flac");
    let dir = common::test_dir("flac_native");
    let rate = 44_100;
    let source = signal_pcm(rate, 16);
    let files = encode_tracks(&dir, rate, 16, &source, Encoder::Flac);

    // Through a 16-bit file: the integers must be the source's integers.
    let (events, s16) = render(tracks(&files, None), rate, WavFormat::S16, &dir.join("s16.wav"));
    assert_eq!(s16.ints.len(), source.len(), "length differs from the source");
    assert!(s16.ints == source, "16-bit output differs from the source");

    // Through a float file: the engine's stream itself must be exact, not just close enough
    // to round back to the right integers.
    let (_, f32_out) = render(tracks(&files, None), rate, WavFormat::F32, &dir.join("f32.wav"));
    assert_eq!(f32_out.floats.len(), source.len());
    let exact = f32_out.floats.iter().zip(&source).all(|(&f, &i)| f64::from(f) * 32768.0 == f64::from(i));
    assert!(exact, "float stream is not an exact image of the source");

    // Every track started and finished, in order, and the queue ended once.
    assert_eq!(started(&events), [1, 2, 3]);
    assert_eq!(finished(&events), [1, 2, 3]);
    assert_eq!(events.iter().filter(|event| matches!(event, Event::QueueEnded)).count(), 1);
    assert!(!events.iter().any(|event| matches!(event, Event::TrackError { .. } | Event::Underrun { .. })));
    // The lengths the files state add up to the source.
    let stated: u64 = events
        .iter()
        .filter_map(|event| match event {
            Event::TrackStarted { info, .. } => info.frames,
            _ => None,
        })
        .sum();
    assert_eq!(stated as usize, source.len() / 2);
}

#[test]
fn flac_24_bit_is_bit_identical() {
    require_tools!("flac");
    let dir = common::test_dir("flac_24");
    let rate = 96_000;
    let source = signal_pcm(rate, 24);
    let files = encode_tracks(&dir, rate, 24, &source, Encoder::Flac);
    let (_, out) = render(tracks(&files, None), rate, WavFormat::S24, &dir.join("s24.wav"));
    assert_eq!(out.ints.len(), source.len());
    assert!(out.ints == source, "24-bit output differs from the source");
}

#[test]
fn flac_resampled_matches_a_one_pass_resample_of_the_uncut_source() {
    require_tools!("flac");
    let dir = common::test_dir("flac_resampled");
    let (in_rate, out_rate) = (44_100u32, 48_000u32);
    let source = signal_pcm(in_rate, 16);
    let frames_in = source.len() / 2;
    let files = encode_tracks(&dir, in_rate, 16, &source, Encoder::Flac);
    let whole = encode(&dir, "whole", in_rate, 16, &source, Encoder::Flac);

    let (_, split) = render(tracks(&files, None), out_rate, WavFormat::F32, &dir.join("split.wav"));
    let (_, uncut) = render(tracks(&[whole], None), out_rate, WavFormat::F32, &dir.join("whole.wav"));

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
    let analytic: Vec<f32> = common::signal_f64(out_rate).iter().map(|&x| x as f32).collect();
    let boundaries: Vec<usize> = cuts(frames_in).iter().map(|&c| c * 160 / 147).collect();
    let profile = common::error_profile(&split.floats, &analytic, out_rate, &boundaries);
    common::print_profile("FLAC 44.1 -> 48 kHz vs analytic signal", &profile);
    assert!(profile.body_worst_db < -80.0, "resampler error is too high");
    for (i, &at_boundary) in profile.boundary_worst_db.iter().enumerate() {
        assert!(
            at_boundary <= profile.body_worst_db + 1.0,
            "boundary {i} is worse than the rest of the stream: {at_boundary:.1} dB vs {:.1} dB",
            profile.body_worst_db
        );
        assert!(profile.boundary_peak[i] <= profile.body_peak * 1.5);
    }
}

#[test]
fn a_continuous_tone_survives_source_rate_changes() {
    // Each fifth of a second ends after whole cycles. The left channel joins at a crest
    // and the right at a zero crossing. Its higher tone changes quickly even between
    // the last sample at 8 kHz and the start of the next track.
    fn tone(rate: u32) -> Vec<i32> {
        (0..rate / 5)
            .flat_map(|i| {
                let phase = std::f64::consts::TAU * f64::from(i) / f64::from(rate);
                let left = 28_672.0 * (50.0 * phase).cos();
                let right = 8192.0 * (250.0 * phase).sin() + 4096.0 * (3200.0 * phase).sin();
                [left.round() as i32, right.round() as i32]
            })
            .collect()
    }

    let dir = common::test_dir("continuous_rate_change");
    let rates = [48_000, 96_000, 32_000, 48_000, 44_100, 8000, 48_000];
    let files: Vec<_> = rates
        .iter()
        .enumerate()
        .map(|(i, &rate)| {
            let file = dir.join(format!("track{i}.wav"));
            common::write_wav_pcm(&file, rate, 2, 16, &tone(rate)).unwrap();
            file
        })
        .collect();
    let (engine, events, mut output) = harness::pull_engine(48_000);
    engine.play(tracks(&files, None));
    engine.sync();
    let mut heard = Vec::new();
    for (i, &rate) in rates.iter().enumerate().skip(1) {
        heard.extend(output.pull_exact(48_000 / 5 - 1));
        assert_eq!(engine.position().unwrap().id.0, i as u64);
        heard.extend(output.pull_exact(1));
        let next = engine.position().unwrap();
        assert_eq!((next.id.0, next.frame, next.sample_rate), (i as u64 + 1, 0, rate));
    }
    heard.extend(output.pull_to_end());
    engine.sync();
    assert_eq!(finished(&harness::drain(&events)), [1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(engine.underruns(), 0);
    let expected = pcm_to_f32(&tone(48_000), 16).repeat(rates.len());
    assert_eq!(heard.len(), expected.len());
    assert!(heard.iter().all(|sample| sample.is_finite()));
    let worst = max_abs_diff(&heard, &expected);
    eprintln!("mixed rates vs native 48 kHz: max difference {worst:.3e}");
    assert!(worst < 2e-4, "worst error against the native signal: {worst}");
}

#[test]
fn a_rate_change_in_the_queue_ends_the_resampler_session_cleanly() {
    require_tools!("flac");
    let dir = common::test_dir("rate_change");
    let low = signal_pcm(44_100, 16);
    let high = signal_pcm(48_000, 16);
    let low_frames = 100_001usize;
    let high_frames = 77_777usize;
    let first = encode(&dir, "low", 44_100, 16, &low[..low_frames * 2], Encoder::Flac);
    let second = encode(&dir, "high", 48_000, 16, &high[..high_frames * 2], Encoder::Flac);
    let third = encode(&dir, "low2", 44_100, 16, &low[..low_frames * 2], Encoder::Flac);

    let queue = tracks(&[first.clone(), second, third], None);
    let (events, out) = render(queue, 48_000, WavFormat::F32, &dir.join("out.wav"));
    // Each session gives exactly the rounded-up length, including the fractional last frame.
    let resampled = (low_frames * 160).div_ceil(147);
    assert_eq!(out.frames(), resampled + high_frames + resampled);
    assert_eq!(finished(&events), [1, 2, 3]);

    // The 48 kHz track in the middle is not resampled: it must come through bit-exact.
    let middle = &out.floats[resampled * 2..(resampled + high_frames) * 2];
    let exact = middle.iter().zip(&high).all(|(&f, &i)| f64::from(f) * 32768.0 == f64::from(i));
    assert!(exact, "the native-rate track was altered");

    // An isolated track borders on silence. At the two edges next to the native track,
    // check the sweep against its 48 kHz samples instead. Everywhere outside those 10 ms
    // the resampled tracks must still match isolated playback exactly.
    let (_, alone) = render(tracks(&[first], None), 48_000, WavFormat::F32, &dir.join("alone.wav"));
    assert_eq!(alone.frames(), resampled);
    let before = &out.floats[..resampled * 2];
    let after = &out.floats[(resampled + high_frames) * 2..];
    let sweep = pcm_to_f32(&high[..resampled * 2], 16);
    let edge = 480 * 2;
    let tail = before.len() - edge;
    assert!(before[..tail] == alone.floats[..tail]);
    assert!(after[edge..] == alone.floats[edge..]);
    assert!(max_abs_diff(&before[tail..], &sweep[tail..]) < 2e-4);
    assert!(max_abs_diff(&after[..edge], &sweep[..edge]) < 2e-4);
}

#[test]
fn mono_is_played_on_both_channels() {
    require_tools!("flac");
    let dir = common::test_dir("mono");
    let rate = 44_100;
    let frames = 50_000;
    let mono: Vec<i32> = signal_pcm(rate, 16).iter().step_by(2).take(frames).copied().collect();
    let flac = common::encode_channels(&dir, "mono", rate, 1, 16, &mono, Encoder::Flac);

    let (_, out) = render(tracks(&[flac], None), rate, WavFormat::S16, &dir.join("out.wav"));
    assert_eq!(out.frames(), frames);
    assert!(out.ints.as_chunks::<2>().0.iter().zip(&mono).all(|(lr, &m)| lr[0] == m && lr[1] == m));
}

#[test]
fn surround_is_mixed_down_to_stereo() {
    require_tools!("flac");
    let dir = common::test_dir("surround");
    let rate = 48_000;
    let frames = 30_000usize;
    // 5.1 with a different constant on every channel: FL FR FC LFE BL BR.
    let levels = [8000i32, -6000, 4000, 30_000, 2000, -1000];
    let pcm: Vec<i32> = (0..frames).flat_map(|_| levels).collect();
    let flac = common::encode_channels(&dir, "surround", rate, 6, 16, &pcm, Encoder::Flac);

    let (events, out) = render(tracks(&[flac], None), rate, WavFormat::F32, &dir.join("out.wav"));
    assert_eq!(out.frames(), frames);
    assert!(matches!(&events[0], Event::OutputOpened { .. }));
    assert!(events.iter().any(|event| matches!(event, Event::TrackStarted { info, .. } if info.channels == 6)));
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let scale = 1.0 + 2.0 * half;
    let level = |i: usize| f64::from(levels[i]) / 32768.0;
    let left = (level(0) + half * level(2) + half * level(4)) / scale;
    let right = (level(1) + half * level(2) + half * level(5)) / scale;
    for frame in out.floats.as_chunks::<2>().0 {
        assert!((f64::from(frame[0]) - left).abs() < 1e-6 && (f64::from(frame[1]) - right).abs() < 1e-6);
    }
}

// ---------------------------------------------------------------------------------------------
// Opus
// ---------------------------------------------------------------------------------------------

/// Decode each file with `opusdec` and lay the results end to end.
fn opusdec_concat(files: &[std::path::PathBuf]) -> (Vec<f32>, Vec<usize>) {
    let mut all = Vec::new();
    let mut lengths = Vec::new();
    for file in files {
        let pcm = common::opusdec_f32(file);
        lengths.push(pcm.len() / 2);
        all.extend_from_slice(&pcm);
    }
    (all, lengths)
}

#[test]
fn opus_tracks_are_gapless_and_sample_exact_in_length() {
    require_tools!("opusenc", "opusdec");
    let dir = common::test_dir("opus_48k");
    let rate = 48_000;
    let source = signal_pcm(rate, 16);
    let frames = source.len() / 2;
    let mut files = encode_tracks(&dir, rate, 16, &source, Encoder::Opus);
    let ogg = files[1].with_extension("ogg");
    std::fs::rename(&files[1], &ogg).expect("give the middle Opus track an Ogg extension");
    files[1] = ogg;
    let [a, b] = cuts(frames);

    let (events, out) = render(tracks(&files, None), rate, WavFormat::F32, &dir.join("out.wav"));

    // Length: every track gives back exactly the frames it was encoded from.
    assert_eq!(out.frames(), frames, "total length differs from the source");
    let stated: Vec<Option<u64>> = events
        .iter()
        .filter_map(|event| match event {
            Event::TrackStarted { info, .. } => Some(info.frames),
            _ => None,
        })
        .collect();
    assert_eq!(stated, [Some(a as u64), Some((b - a) as u64), Some((frames - b) as u64)], "lengths not known up front");

    // Against the reference decoder: the stream is what `opusdec` produces for the same files.
    let (reference, reference_lengths) = opusdec_concat(&files);
    assert_eq!(reference_lengths, vec![a, b - a, frames - b]);
    let diff = max_abs_diff(&out.floats, &reference);
    eprintln!("Opus engine vs opusdec: max difference {diff:.3e}");
    assert!(diff <= OPUS_TOLERANCE);

    // Against the source: no click at the boundaries.
    let source_f32 = pcm_to_f32(&source, 16);
    let profile = common::error_profile(&out.floats, &source_f32, rate, &[a, b]);
    common::print_profile("Opus 160 kbit/s vs source", &profile);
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
    let against_reference = common::error_profile(&out.floats, &reference, rate, &[a, b]);
    for (i, &peak) in against_reference.boundary_peak.iter().enumerate() {
        assert!(peak <= OPUS_TOLERANCE, "engine differs from opusdec at boundary {i}");
    }

    // For scale, the mistake a player can make: a one-frame slip after the first boundary is
    // what an off-by-one in the trimming would cause.
    let mut slipped = out.floats.clone();
    slipped.copy_within(a * 2..(frames - 1) * 2, (a + 1) * 2);
    let slip = common::error_profile(&slipped, &source_f32, rate, &[a, b]);
    eprintln!(
        "Opus with a one-frame slip after the first boundary: whole stream rms {:.1} dB (was {:.1} dB)",
        slip.overall_db, profile.overall_db
    );
    assert!(slip.overall_db > profile.overall_db + 6.0, "the test cannot see a one-frame slip");
}

#[test]
fn opus_from_44k1_sources_matches_opusdec_frame_for_frame() {
    // Files made from 44.1 kHz masters: opusenc resamples to 48 kHz and records the original
    // rate in the header. Decoding stays at 48 kHz.
    require_tools!("opusenc", "opusdec");
    let dir = common::test_dir("opus_44k1");
    let source = signal_pcm(44_100, 16);
    let files = encode_tracks(&dir, 44_100, 16, &source, Encoder::Opus);

    let (_, out) = render(tracks(&files, None), 48_000, WavFormat::F32, &dir.join("out.wav"));
    let (reference, _) = opusdec_concat(&files);
    assert_eq!(out.frames() * 2, reference.len());
    assert!(max_abs_diff(&out.floats, &reference) <= OPUS_TOLERANCE);

    // Each track is the resampled length of its source, give or take one frame of rounding
    // inside opusenc, so the sum can be off from 24 s by at most a few frames.
    let drift = out.frames() as i64 - (48_000 * SECONDS) as i64;
    eprintln!("Opus from 44.1 kHz: total length is {drift:+} frames from the ideal 24 s at 48 kHz");
    assert!(drift.abs() <= 3);
}

#[test]
fn ogg_opus_preserves_pre_skip_and_header_gain() {
    require_tools!("opusenc", "opusdec");
    let dir = common::test_dir("opus_header_gain");
    let source = signal_pcm(48_000, 16);
    let plain = encode(&dir, "plain", 48_000, 16, &source[..48_000 * 2 * 3], Encoder::Opus);
    let patched = dir.join("gain.ogg");
    // -6.5 dB in Q7.8, and a pre-skip that spans several packets.
    common::patch_opus_head(&plain, &patched, Some(3840), Some(-1664));

    // The engine is given no gain at all: the header gain is the stream's own.
    let (_, out) = render(tracks(std::slice::from_ref(&patched), None), 48_000, WavFormat::F32, &dir.join("out.wav"));
    let reference = common::opusdec_f32(&patched);
    assert_eq!(out.floats.len(), reference.len());
    assert!(max_abs_diff(&out.floats, &reference) <= OPUS_TOLERANCE);

    // The caller's gain comes on top.
    let (_, quieter) =
        render(tracks(std::slice::from_ref(&patched), Some(&[0.5])), 48_000, WavFormat::F32, &dir.join("quieter.wav"));
    assert!(quieter.floats.iter().zip(&out.floats).all(|(a, b)| *a == *b * 0.5));
}

// ---------------------------------------------------------------------------------------------
// MP3
// ---------------------------------------------------------------------------------------------

#[test]
fn mp3_tracks_have_exact_length_from_the_lame_header() {
    require_tools!("lame");
    let dir = common::test_dir("mp3");
    let rate = 44_100;
    let source = signal_pcm(rate, 16);
    let frames = source.len() / 2;
    let files = encode_tracks(&dir, rate, 16, &source, Encoder::Mp3);
    let [a, b] = cuts(frames);

    let (events, out) = render(tracks(&files, None), rate, WavFormat::F32, &dir.join("out.wav"));
    assert_eq!(out.frames(), frames, "total length differs from the source");
    assert_eq!(finished(&events), [1, 2, 3]);

    let source_f32 = pcm_to_f32(&source, 16);
    let profile = common::error_profile(&out.floats, &source_f32, rate, &[a, b]);
    common::print_profile("MP3 (lame -V 2) vs source", &profile);
    assert!(profile.overall_db < -40.0, "the decoded stream does not resemble the source");

    // The reference decoder, track by track, laid end to end.
    let mut reference: Vec<f32> = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let decoded = dir.join(format!("lame{i}.wav"));
        common::run(Command::new("lame").args(["--decode", "--quiet"]).arg(file).arg(&decoded));
        reference.extend_from_slice(&common::read_wav(&decoded).floats);
    }
    assert_eq!(reference.len(), out.floats.len(), "`lame --decode` disagrees about the length");
    let against_lame = common::error_profile(&out.floats, &reference, rate, &[a, b]);
    common::print_profile("MP3 engine vs `lame --decode` (16-bit)", &against_lame);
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
fn loudness_gain_is_applied_exactly_and_per_track() {
    require_tools!("flac");
    let dir = common::test_dir("gain_flac");
    let rate = 44_100;
    let source = signal_pcm(rate, 16);
    let files = encode_tracks(&dir, rate, 16, &source, Encoder::Flac);
    let [a, b] = cuts(source.len() / 2);

    // What a library would hand over for the first track: tag text, a mode, a gain.
    let tags =
        LoudnessTags::from_text(Some("-7.03 dB"), Some("+2.50 dB"), Some("0.600000"), Some("0.988553"), None, None);
    let track = loudness::resolve(&tags, &LoudnessConfig { mode: LoudnessMode::Track, ..Default::default() });
    assert_eq!(track.source, LoudnessSource::ReplayGainTrack);
    assert!(!track.limited);
    // +2.5 dB on a 0.988553 peak would clip: the album gain is limited to 1 / peak.
    let album = loudness::resolve(&tags, &LoudnessConfig::default());
    assert_eq!(album.source, LoudnessSource::ReplayGainAlbum);
    assert!(album.limited);

    let gains = [track.linear, 1.0, album.linear];
    let (_, out) = render(tracks(&files, Some(&gains)), rate, WavFormat::F32, &dir.join("out.wav"));
    let source_f32 = pcm_to_f32(&source, 16);
    assert_eq!(out.floats.len(), source_f32.len());
    // Each track has its own gain from its first frame to its last, and the track with a
    // gain of 1 is untouched.
    let bounds = [0, a, b, source.len() / 2];
    for (i, gain) in gains.iter().enumerate() {
        let range = bounds[i] * 2..bounds[i + 1] * 2;
        let exact = out.floats[range.clone()].iter().zip(&source_f32[range]).all(|(o, s)| *o == *s * gain);
        assert!(exact, "track {} does not carry its gain throughout", i + 1);
    }
    let peak = out.floats[bounds[2] * 2..].iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak <= 1.0, "clipping prevention let the peak through: {peak}");
}

// ---------------------------------------------------------------------------------------------
// Broken files
// ---------------------------------------------------------------------------------------------

#[test]
fn a_broken_file_in_the_queue_is_reported_and_skipped() {
    require_tools!("flac");
    let dir = common::test_dir("broken");
    let rate = 44_100;
    let source = signal_pcm(rate, 16);
    let files = encode_tracks(&dir, rate, 16, &source, Encoder::Flac);
    let [a, b] = cuts(source.len() / 2);

    let garbage = dir.join("garbage.flac");
    std::fs::write(&garbage, b"this is not a FLAC stream\n".repeat(400)).unwrap();
    let missing = dir.join("missing.flac");
    // A real file that breaks off in the middle.
    let cut_short = dir.join("cut.flac");
    let bytes = std::fs::read(&files[1]).unwrap();
    std::fs::write(&cut_short, &bytes[..bytes.len() / 2]).unwrap();

    let queue = vec![
        Track::new(1, &files[0]),
        Track::new(2, &garbage),
        Track::new(3, &missing),
        Track::new(4, &cut_short),
        Track::new(5, &files[2]),
        Track::new(6, &garbage),
    ];
    let (events, out) = render(queue, rate, WavFormat::S16, &dir.join("out.wav"));

    let errors: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::TrackError { id, path, error } => Some((id.0, path, error)),
            _ => None,
        })
        .collect();
    let failed: Vec<_> = errors.iter().map(|(id, path, _)| (*id, *path)).collect();
    assert_eq!(failed, [(2, &garbage), (3, &missing), (6, &garbage)], "{errors:?}");
    assert!(matches!(errors[1].2, DecodeError::Io { kind: std::io::ErrorKind::NotFound, .. }));
    // Only tracks that could be opened are announced, and the truncated one plays what it has.
    assert_eq!(started(&events), [1, 4, 5]);
    assert_eq!(finished(&events), [1, 4, 5]);
    assert!(matches!(events.last(), Some(Event::QueueEnded)));

    // The audio: the first track, the surviving part of the second, the third, back to back.
    let third = (source.len() / 2 - b) * 2;
    let total = out.ints.len();
    assert!(out.ints[..a * 2] == source[..a * 2]);
    assert!(out.ints[total - third..] == source[b * 2..]);
    let survived = (total - third - a * 2) / 2;
    assert!(survived > 0 && survived < b - a, "{survived} frames of the truncated file");
    assert!(out.ints[a * 2..total - third] == source[a * 2..(a + survived) * 2]);
}

#[test]
fn unsupported_files_are_reported_and_skipped() {
    require_tools!("flac", "opusenc");
    let dir = common::test_dir("unsupported");
    let source = signal_pcm(48_000, 16);
    let second = 48_000 * 2;
    let flac = encode(&dir, "plain", 48_000, 16, &source[..second], Encoder::Flac);
    // Two Ogg streams one after the other: the first part plays, and the track is reported as
    // cut short instead of finished.
    let first_part = encode(&dir, "first", 48_000, 16, &source[..second], Encoder::Opus);
    let second_part = encode(&dir, "second", 48_000, 16, &source[second..2 * second], Encoder::Opus);
    let chained = dir.join("chained.opus");
    let mut bytes = std::fs::read(&first_part).unwrap();
    bytes.extend(std::fs::read(&second_part).unwrap());
    std::fs::write(&chained, bytes).unwrap();
    // A 32-bit FLAC file is refused when it is opened, when this flac can make one.
    let wide_pcm: Vec<i32> = source[..second].iter().map(|s| s << 16).collect();
    let wav = dir.join("wide.wav");
    common::write_wav_pcm(&wav, 48_000, 2, 32, &wide_pcm).unwrap();
    let wide = dir.join("wide.flac");
    let wide_made = Command::new("flac")
        .args(["--silent", "--force", "-o"])
        .arg(&wide)
        .arg(&wav)
        .status()
        .is_ok_and(|status| status.success());

    let mut queue = vec![Track::new(1, &flac), Track::new(2, &chained)];
    if wide_made {
        queue.push(Track::new(3, &wide));
    }
    queue.push(Track::new(4, &flac));
    let (events, out) = render(queue, 48_000, WavFormat::F32, &dir.join("out.wav"));
    let errors: Vec<u64> = events
        .iter()
        .filter_map(|event| match event {
            Event::TrackError { id, error: DecodeError::Unsupported(_), .. } => Some(id.0),
            _ => None,
        })
        .collect();
    assert_eq!(errors, if wide_made { vec![2, 3] } else { vec![2] }, "{events:?}");
    assert_eq!(started(&events), [1, 2, 4]);
    assert_eq!(finished(&events), [1, 4]);
    assert!(events.iter().any(|event| matches!(event, Event::TrackSkipped { id, .. } if id.0 == 2)), "{events:?}");
    assert_eq!(out.frames(), 3 * 48_000, "the first part of the chained file plays");
}

#[test]
fn a_queue_of_nothing_but_broken_files_ends() {
    let dir = common::test_dir("all_broken");
    let garbage = dir.join("garbage.opus");
    std::fs::write(&garbage, vec![0x55u8; 50_000]).unwrap();
    let (engine, events) = Engine::with_channel(EngineConfig::default(), NullSink::new(48_000)).unwrap();
    engine.play(vec![Track::new(1, &garbage), Track::new(2, dir.join("nothing.mp3"))]);
    let seen = events_until(&events, |event| matches!(event, Event::QueueEnded));
    assert_eq!(seen.iter().filter(|event| matches!(event, Event::TrackError { .. })).count(), 2);
    assert!(started(&seen).is_empty());
    // And the engine is ready for the next queue.
    engine.play(vec![Track::new(3, &garbage)]);
    let seen = events_until(&events, |event| matches!(event, Event::QueueEnded));
    assert!(matches!(seen[0], Event::TrackError { .. }));
}

// ---------------------------------------------------------------------------------------------
// The null sink
// ---------------------------------------------------------------------------------------------

#[test]
fn the_null_sink_runs_a_long_queue_without_underruns() {
    require_tools!("flac");
    let dir = common::test_dir("null_sink");
    let rate = 44_100;
    let source = signal_pcm(rate, 16);
    // Forty tracks of uneven lengths, about two minutes together.
    let mut files = Vec::new();
    let mut total_frames = 0u64;
    for i in 0..8usize {
        let frames = 100_000 + i * 7919;
        files.push(encode(&dir, &format!("t{i}"), rate, 16, &source[i * 2000..i * 2000 + frames * 2], Encoder::Flac));
        total_frames += frames as u64;
    }
    let queue: Vec<Track> =
        (0..40usize).map(|n| Track::new(n as u64, &files[n % files.len()]).with_gain(0.5 + n as f32 / 80.0)).collect();
    let queue_frames = total_frames * 5;

    // As fast as the decoder goes, resampling to 48 kHz on the way: every frame of the one
    // resampler session arrives.
    let sink = NullSink::new(48_000);
    let counter = sink.frames();
    let (engine, events) = Engine::with_channel(EngineConfig::default(), sink).unwrap();
    let begun = std::time::Instant::now();
    engine.play(queue.clone());
    let seen = events_until(&events, |event| matches!(event, Event::QueueEnded));
    let took = begun.elapsed();
    assert_eq!(finished(&seen).len(), 40);
    assert_eq!(engine.underruns(), 0);
    assert!(!seen.iter().any(|event| matches!(event, Event::Underrun { .. })));
    drop(engine);
    assert_eq!(counter.load(Ordering::Relaxed), (queue_frames * 160).div_ceil(147));
    let audio = queue_frames as f64 / f64::from(rate);
    eprintln!("{audio:.0} s of audio in {took:.2?}: {:.0} times real time", audio / took.as_secs_f64());

    // With a device's clock running at eight times real time: the engine wakes up in time,
    // every time, and never leaves the sink without audio.
    let sink = NullSink::paced(rate, 8.0);
    let counter = sink.frames();
    let config = EngineConfig { buffer: Duration::from_secs(2), ..EngineConfig::default() };
    let (engine, events) = Engine::with_channel(config, sink).unwrap();
    engine.play(queue[..12].to_vec());
    let seen = events_until(&events, |event| matches!(event, Event::QueueEnded));
    assert_eq!(finished(&seen).len(), 12);
    assert_eq!(engine.underruns(), 0, "the paced sink ran dry");
    drop(engine);
    let expected: u64 = (0..12usize).map(|n| 100_000 + (n % 8) as u64 * 7919).sum();
    assert_eq!(counter.load(Ordering::Relaxed), expected);
}

#[test]
fn harness_reports_missing_events() {
    // The helpers themselves: an engine that is never asked to play reports nothing.
    let (engine, events) = Engine::with_channel(EngineConfig::default(), NullSink::new(48_000)).unwrap();
    engine.sync();
    assert!(harness::drain(&events).is_empty());
    assert_eq!(engine.position(), None);
    assert_eq!(engine.state(), honeyamp_audio::PlaybackState::Stopped);
}
