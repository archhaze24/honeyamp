//! Reference comparisons and gapless joins on generated PCM.

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::harness::{finished, render, tracks};
use common::{decode_all, pcm_to_f32, run, test_dir, write_wav_pcm};
use honeyamp_audio::WavFormat;
use honeyamp_audio::decode::{Codec, TrackDecoder};

const RATE: u32 = 48_000;
const FRAMES: usize = 87_019;

// Use non-repeating samples, including low bits a float comparison would miss.
pub(crate) fn signal(frames: usize, channels: u16, bits: u16) -> Vec<i32> {
    let mut random = 0x9b21_20adu32;
    (0..frames * usize::from(channels))
        .map(|_| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            (random as i32) >> (33 - bits)
        })
        .collect()
}

pub(crate) fn exact<T: PartialEq + std::fmt::Debug>(actual: &[T], expected: &[T]) {
    assert_eq!(actual.len(), expected.len());
    if let Some(pos) = actual.iter().zip(expected).position(|(a, b)| a != b) {
        assert_eq!(actual[pos], expected[pos], "sample {pos}");
    }
}

fn check_pcm(path: &Path, codec: Codec, channels: usize, bits: u16, reference: &[i32]) {
    let mut decoder = TrackDecoder::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let frames = reference.len() / channels;
    assert_eq!(decoder.info().codec, codec);
    assert_eq!(decoder.info().channels, channels);
    assert_eq!(decoder.info().sample_rate, RATE);
    assert_eq!(decoder.info().bits_per_sample, Some(u32::from(bits)));
    assert_eq!(decoder.info().frames, Some(frames as u64));

    let mut block = Vec::new();
    let mut all = Vec::new();
    while decoder.next_block_i32(&mut block).unwrap_or_else(|e| panic!("{}: {e}", path.display())) {
        all.extend_from_slice(&block);
    }
    exact(&all, reference);
    let (_, floats) = decode_all(path);
    exact(&floats, &pcm_to_f32(reference, bits));

    for frame in [frames - 1, 1, frames / 2 + 19, frames / 3, 0] {
        assert_eq!(decoder.seek(frame as u64).unwrap(), frame as u64);
        assert!(decoder.next_block_i32(&mut block).unwrap());
        exact(&block, &reference[frame * channels..][..block.len()]);
    }
    assert_eq!(decoder.seek(u64::MAX).unwrap(), frames as u64);
    assert!(!decoder.next_block_i32(&mut block).unwrap());
}

fn encode_ape(dir: &Path, name: &str, channels: u16, bits: u16, pcm: &[i32]) -> PathBuf {
    let wav = dir.join(format!("{name}.wav"));
    let ape = dir.join(format!("{name}.ape"));
    write_wav_pcm(&wav, RATE, channels, bits, pcm).unwrap();
    run(Command::new("mac").arg(wav).arg(&ape).arg("-c2000"));
    ape
}

fn encode_wv(dir: &Path, name: &str, channels: u16, format: &str, bytes: &[u8], mode: &[&str]) -> PathBuf {
    let raw = dir.join(format!("{name}.raw"));
    let wv = dir.join(format!("{name}.WV"));
    fs::write(&raw, bytes).unwrap();
    run(Command::new("wavpack")
        .args(["-q", "-y", "--blocksize=4096", &format!("--raw-pcm={RATE},{format},{channels},le")])
        .args(mode)
        .arg(&raw)
        .arg("-o")
        .arg(&wv));
    wv
}

fn little_endian(samples: &[i32], width: usize) -> Vec<u8> {
    samples.iter().flat_map(|&sample| sample.to_le_bytes().into_iter().take(width)).collect()
}

fn wvunpack(path: &Path) -> Vec<u8> {
    let output = Command::new("wvunpack").args(["-q", "--raw"]).arg(path).args(["-o", "-"]).output().unwrap();
    assert!(output.status.success(), "wvunpack failed: {}", String::from_utf8_lossy(&output.stderr));
    output.stdout
}

#[test]
fn wavpack_lossless_and_hybrid_match_the_reference() {
    require_tools!("wavpack", "wvunpack");
    let dir = test_dir("wavpack_pcm");
    for (channels, bits, mode) in
        [(1, 8, &[][..]), (2, 16, &[]), (2, 20, &[]), (6, 24, &["-hh"][..]), (2, 32, &[]), (2, 24, &["-b4"])]
    {
        let pcm = signal(FRAMES, channels, bits);
        let width = usize::from(bits.div_ceil(8));
        let shift = width * 8 - usize::from(bits);
        let left_aligned: Vec<_> = pcm.iter().map(|&sample| sample << shift).collect();
        let bytes = little_endian(&left_aligned, width);
        let path = encode_wv(&dir, &format!("{channels}-{bits}"), channels, &format!("{bits}s"), &bytes, mode);
        let mut reference = wvunpack(&path);
        // The reference decoder writes unsigned 8-bit PCM, even from a signed raw source.
        if bits == 8 {
            reference.iter_mut().for_each(|byte| *byte ^= 0x80);
        }
        if mode.contains(&"-b4") {
            assert_ne!(reference, bytes);
        } else {
            exact(&reference, &bytes);
        }
        let reference: Vec<i32> = reference
            .chunks_exact(width)
            .map(|chunk| {
                let mut word = [0; 4];
                word[4 - chunk.len()..].copy_from_slice(chunk);
                i32::from_le_bytes(word) >> (32 - bits)
            })
            .collect();
        check_pcm(&path, Codec::WavPack, usize::from(channels), bits, &reference);
    }
}

#[test]
fn wavpack_float_is_bit_exact() {
    require_tools!("wavpack", "wvunpack");
    let dir = test_dir("wavpack_float");
    let pcm = pcm_to_f32(&signal(FRAMES, 2, 32), 32);
    let bytes: Vec<_> = pcm.iter().flat_map(|value| value.to_le_bytes()).collect();
    let path = encode_wv(&dir, "float", 2, "32f", &bytes, &[]);
    exact(&wvunpack(&path), &bytes);
    let (mut decoder, decoded) = decode_all(&path);
    assert_eq!(decoder.info().frames, Some(FRAMES as u64));
    assert_eq!(decoder.info().bits_per_sample, None);
    exact(&decoded, &pcm);
    let mut block = Vec::new();
    decoder.seek(45_301).unwrap();
    assert!(decoder.next_block(&mut block).unwrap());
    exact(&block, &pcm[45_301 * 2..][..block.len()]);
}

#[test]
fn monkeys_audio_matches_the_reference() {
    require_tools!("mac");
    let dir = test_dir("ape_pcm");
    for (channels, bits) in [(1, 8), (1, 16), (2, 24), (6, 24)] {
        let name = format!("{channels}-{bits}");
        // The reference encoder counts the RIFF pad byte as an 8-bit mono sample.
        let pcm = signal(if bits == 8 { FRAMES + 1 } else { FRAMES }, channels, bits);
        let path = encode_ape(&dir, &name, channels, bits, &pcm);
        let wav = dir.join(format!("{name}-decoded.wav"));
        run(Command::new("mac").arg(&path).arg(&wav).arg("-d"));
        let reference = common::read_wav(&wav);
        exact(&reference.ints, &pcm);
        check_pcm(&path, Codec::Ape, usize::from(channels), bits, &reference.ints);
    }

    let path = encode_ape(&dir, "wide", 2, 32, &signal(FRAMES, 2, 32));
    assert!(matches!(TrackDecoder::open(&path), Err(honeyamp_audio::DecodeError::Unsupported(_))));
}

#[test]
fn native_formats_are_gapless_in_the_engine() {
    let pcm = signal(FRAMES, 2, 16);
    let expected = pcm_to_f32(&pcm, 16);
    let cut = 32_813 * 2;
    for (tool, codec) in [("wavpack", Codec::WavPack), ("mac", Codec::Ape)] {
        if !common::have_tool(tool) {
            eprintln!("SKIPPED: {tool} is not installed");
            continue;
        }
        let dir = test_dir(&format!("gapless-{tool}"));
        let paths = [("first", &pcm[..cut]), ("second", &pcm[cut..])].map(|(name, samples)| match codec {
            Codec::WavPack => encode_wv(&dir, name, 2, "16s", &little_endian(samples, 2), &[]),
            Codec::Ape => encode_ape(&dir, name, 2, 16, samples),
            _ => unreachable!(),
        });
        let (events, output) = render(tracks(&paths, None), RATE, WavFormat::F32, &dir.join("output.wav"));
        assert_eq!(finished(&events), [1, 2]);
        exact(&output.floats, &expected);
    }
}

#[test]
fn musepack_matches_reference_and_seeks_to_uninterrupted_samples() {
    require_tools!("mpcenc", "mpcdec");
    let dir = test_dir("musepack");
    for frames in [1152, 1152 * 64, 1152 * 64 + 13, 291_017] {
        let wav = dir.join(format!("{frames}.wav"));
        let mpc = dir.join(format!("{frames}.MPC"));
        let decoded = dir.join(format!("decoded-{frames}.wav"));
        let samples: Vec<_> = (0..frames)
            .flat_map(|i| {
                let (l, r) = common::signal(i as f64 / f64::from(RATE));
                [(l * 24000.0) as i32, (r * 24000.0) as i32]
            })
            .collect();
        write_wav_pcm(&wav, RATE, 2, 16, &samples).unwrap();
        run(Command::new("mpcenc").arg("--silent").arg(&wav).arg(&mpc));
        run(Command::new("mpcdec").arg(&mpc).arg(&decoded));
        let reference = common::read_wav(&decoded);
        let (mut decoder, pcm) = decode_all(&mpc);
        assert_eq!(decoder.info().codec, Codec::Musepack);
        assert_eq!(decoder.info().sample_rate, RATE);
        assert_eq!(decoder.info().frames, Some(frames as u64));
        assert_eq!(pcm.len(), frames * 2);
        assert_eq!(reference.floats.len(), pcm.len());
        let rms = (pcm.iter().zip(&reference.floats).map(|(&a, &b)| f64::from(a - b).powi(2)).sum::<f64>()
            / pcm.len() as f64)
            .sqrt();
        assert!(rms < 0.0001, "{frames} frames: RMS error {rms}");
        let mut block = Vec::new();
        for frame in [frames - 1, 0, frames / 2 + 19, frames / 3, frames - 25] {
            assert_eq!(decoder.seek(frame as u64).unwrap(), frame as u64);
            assert!(decoder.next_block(&mut block).unwrap());
            exact(&block, &pcm[frame * 2..][..block.len()]);
        }
        let tagged = dir.join("tagged.mpc");
        let mut data = b"ID3\x03\0\0\0\0\0\x04\0\0\0\0".to_vec();
        data.extend(fs::read(&mpc).unwrap());
        fs::write(&tagged, &data).unwrap();
        exact(&decode_all(&tagged).1, &pcm);
        fs::write(&tagged, &data[..data.len() / 2]).unwrap();
        if let Ok(mut short) = TrackDecoder::open(&tagged) {
            while let Ok(more) = short.next_block(&mut block) {
                assert!(more, "truncated audio succeeded");
            }
        }
    }
}
