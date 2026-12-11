//! Core Audio Format files: linear PCM written by the tests themselves, ALAC from `ffmpeg` or
//! `afconvert`, AAC wrapped into a CAF file by the tests, and the codecs that are refused.
//!
//! The reference for every file is the signal it was made from, or, for AAC, the decode of the
//! same stream by `ffmpeg`. Tests that need a tool print `SKIPPED` and pass without it.

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::harness::{finished, render, started, tracks};
use common::{decode_all, have_tool, max_abs_diff, pcm_to_f32, run, test_dir, write_wav_pcm};
use honeyamp_audio::decode::{Codec, TrackDecoder};
use honeyamp_audio::{DecodeError, Event, Track, WavFormat};

use crate::native_formats::{exact, signal};

const RATE: u32 = 44_100;
/// Not a multiple of any packet size: 1152 frames for PCM, 4096 for ALAC, 1024 for AAC.
const FRAMES: usize = 87_019;
/// Where the two-track tests cut the signal.
const CUT: usize = 32_813;

// ---------------------------------------------------------------------------------------------
// Writing CAF files
// ---------------------------------------------------------------------------------------------

fn chunk(file: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    file.extend_from_slice(kind);
    file.extend_from_slice(&(body.len() as i64).to_be_bytes());
    file.extend_from_slice(body);
}

/// The `desc` chunk.
fn description(
    rate: u32,
    format: &[u8; 4],
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    channels: u32,
    bits: u32,
) -> Vec<u8> {
    let mut body = f64::from(rate).to_be_bytes().to_vec();
    body.extend_from_slice(format);
    for field in [flags, bytes_per_packet, frames_per_packet, channels, bits] {
        body.extend_from_slice(&field.to_be_bytes());
    }
    body
}

/// The `pakt` chunk of a file without a packet table of its own: constant packet size.
fn packet_table(valid_frames: i64, priming: i32, remainder: i32) -> Vec<u8> {
    let mut body = 0i64.to_be_bytes().to_vec();
    body.extend_from_slice(&valid_frames.to_be_bytes());
    body.extend_from_slice(&priming.to_be_bytes());
    body.extend_from_slice(&remainder.to_be_bytes());
    body
}

fn caf_file(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut file = b"caff\0\x01\0\0".to_vec();
    for (kind, body) in chunks {
        chunk(&mut file, kind, body);
    }
    file
}

/// The `data` chunk: the edit count and the audio.
fn data(audio: &[u8]) -> Vec<u8> {
    let mut body = vec![0; 4];
    body.extend_from_slice(audio);
    body
}

/// The samples of one linear PCM format, as stored in the file.
struct Pcm {
    bits: u32,
    float: bool,
    big_endian: bool,
}

impl Pcm {
    fn bytes(&self, samples: &[i32]) -> Vec<u8> {
        let width = (self.bits / 8) as usize;
        samples
            .iter()
            .flat_map(|&sample| {
                let word: Vec<u8> = if self.float {
                    // `samples` hold 32-bit integers here, taken as full-scale fractions.
                    let value = f64::from(sample) / 2_147_483_648.0;
                    if self.bits == 64 { value.to_le_bytes().to_vec() } else { (value as f32).to_le_bytes().to_vec() }
                } else {
                    // Right-justified `bits`-bit integers.
                    sample.to_le_bytes()[..width].to_vec()
                };
                if self.big_endian { word.into_iter().rev().collect::<Vec<_>>() } else { word }
            })
            .collect()
    }

    /// What a decoder is expected to produce for `samples`.
    fn expected(&self, samples: &[i32]) -> Vec<f32> {
        if self.float {
            samples.iter().map(|&sample| (f64::from(sample) / 2_147_483_648.0) as f32).collect()
        } else {
            pcm_to_f32(samples, self.bits as u16)
        }
    }

    fn write(&self, path: &Path, channels: u32, samples: &[i32], priming: i32, remainder: i32) {
        let width = self.bits / 8;
        let flags = u32::from(self.float) | if self.big_endian { 0 } else { 2 };
        let frames = (samples.len() / channels as usize) as i64;
        let mut chunks = vec![(b"desc", description(RATE, b"lpcm", flags, channels * width, 1, channels, self.bits))];
        if priming != 0 || remainder != 0 {
            chunks
                .push((b"pakt", packet_table(frames - i64::from(priming) - i64::from(remainder), priming, remainder)));
        }
        chunks.push((b"data", data(&self.bytes(samples))));
        fs::write(path, caf_file(&chunks)).unwrap();
    }
}

/// Integers for a PCM file, wide enough for `bits` (or full-scale for float files).
fn pcm_signal(frames: usize, channels: u16, pcm: &Pcm) -> Vec<i32> {
    signal(frames, channels, if pcm.float { 32 } else { pcm.bits as u16 })
}

// ---------------------------------------------------------------------------------------------
// Checks
// ---------------------------------------------------------------------------------------------

/// Decode `path` and compare it with `expected` (interleaved, within `tolerance`), then seek
/// everywhere and compare with the decode from the start.
fn check_file(path: &Path, codec: Codec, channels: usize, expected: &[f32], tolerance: f32) {
    let frames = expected.len() / channels;
    let name = path.display();
    let mut decoder = TrackDecoder::open(path).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(decoder.info().codec, codec, "{name}");
    assert_eq!(decoder.info().channels, channels, "{name}");
    assert_eq!(decoder.info().sample_rate, RATE, "{name}");
    assert_eq!(decoder.info().frames, Some(frames as u64), "{name}");

    let (_, decoded) = decode_all(path);
    assert_eq!(decoded.len(), expected.len(), "{name}");
    if tolerance == 0.0 {
        exact(&decoded, expected);
    } else {
        assert!(max_abs_diff(&decoded, expected) <= tolerance, "{name}");
    }

    let mut block = Vec::new();
    let mut seeks = vec![0, 1, 1151, 1152, 1153, 1023, 1024, 1025, 2111, 2112, 2113, 4095, 4096, 4097];
    seeks.extend([frames / 3, frames / 2 + 19, frames - 1, frames - 1024, frames - 1025, 5 * frames / 7 + 3]);
    // Forwards, backwards, and again from the middle of the stream.
    for &frame in seeks.iter().chain(seeks.iter().rev()) {
        assert_eq!(decoder.seek(frame as u64).unwrap(), frame as u64, "{name}: seek to {frame}");
        assert!(decoder.next_block(&mut block).unwrap(), "{name}: nothing after a seek to {frame}");
        assert_eq!(decoder.position() as usize, frame + block.len() / channels, "{name}: position after {frame}");
        exact(&block, &decoded[frame * channels..][..block.len()]);
    }
    // To the end, and back from it.
    assert_eq!(decoder.seek(u64::MAX).unwrap(), frames as u64, "{name}");
    assert!(!decoder.next_block(&mut block).unwrap(), "{name}");
    assert_eq!(decoder.seek(frames as u64 / 3).unwrap(), frames as u64 / 3, "{name}");
    assert!(decoder.next_block(&mut block).unwrap(), "{name}");
    exact(&block, &decoded[frames / 3 * channels..][..block.len()]);
    // A decode to the end, then a seek back into the stream.
    while decoder.next_block(&mut block).unwrap() {}
    assert_eq!(decoder.seek(frames as u64 / 2).unwrap(), frames as u64 / 2, "{name}");
    assert!(decoder.next_block(&mut block).unwrap(), "{name}");
    exact(&block, &decoded[frames / 2 * channels..][..block.len()]);
}

/// Play two files, which are `first` and the rest of one signal, through the engine and compare
/// the output with the whole signal.
fn check_gapless(dir: &Path, files: &[PathBuf; 2], expected: &[f32], tolerance: f32) {
    let (events, output) = render(tracks(files, None), RATE, WavFormat::F32, &dir.join("output.wav"));
    assert_eq!(started(&events), [1, 2]);
    assert_eq!(finished(&events), [1, 2]);
    assert_eq!(output.floats.len(), expected.len());
    if tolerance == 0.0 {
        exact(&output.floats, expected);
    } else {
        assert!(max_abs_diff(&output.floats, expected) <= tolerance);
    }
}

// ---------------------------------------------------------------------------------------------
// Linear PCM
// ---------------------------------------------------------------------------------------------

#[test]
fn linear_pcm_is_exact_and_seekable() {
    let dir = test_dir("caf_pcm");
    let formats = [
        (1, Pcm { bits: 16, float: false, big_endian: false }),
        (2, Pcm { bits: 16, float: false, big_endian: false }),
        (2, Pcm { bits: 16, float: false, big_endian: true }),
        (2, Pcm { bits: 24, float: false, big_endian: false }),
        (1, Pcm { bits: 24, float: false, big_endian: true }),
        (2, Pcm { bits: 32, float: true, big_endian: false }),
        (2, Pcm { bits: 32, float: true, big_endian: true }),
        (2, Pcm { bits: 64, float: true, big_endian: false }),
    ];
    for (channels, pcm) in formats {
        let samples = pcm_signal(FRAMES, channels, &pcm);
        let path = dir.join(format!("{channels}-{}{}.caf", pcm.bits, if pcm.float { "f" } else { "" }));
        pcm.write(&path, u32::from(channels), &samples, 0, 0);
        check_file(&path, Codec::Caf, usize::from(channels), &pcm.expected(&samples), 0.0);
    }
}

#[test]
fn pcm_data_with_no_stated_size_is_exact_and_seekable() {
    let dir = test_dir("caf_pcm_unknown_size");
    let path = dir.join("recording.CAF");
    let pcm = Pcm { bits: 16, float: false, big_endian: false };
    let samples = pcm_signal(FRAMES, 1, &pcm);
    let mut bytes = caf_file(&[(b"desc", description(RATE, b"lpcm", 2, 2, 1, 1, 16))]);
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(-1i64).to_be_bytes());
    bytes.extend_from_slice(&data(&pcm.bytes(&samples)));
    fs::write(&path, &bytes).unwrap();
    check_file(&path, Codec::Caf, 1, &pcm.expected(&samples), 0.0);
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn pcm_priming_and_remainder_frames_are_not_played() {
    let dir = test_dir("caf_pcm_priming");
    let pcm = Pcm { bits: 16, float: false, big_endian: false };
    let samples = pcm_signal(FRAMES, 2, &pcm);
    let (priming, remainder) = (1_105, 2_001);
    let path = dir.join("trimmed.caf");
    pcm.write(&path, 2, &samples, priming, remainder);
    let played = &samples[priming as usize * 2..(FRAMES - remainder as usize) * 2];
    check_file(&path, Codec::Caf, 2, &pcm.expected(played), 0.0);
}

#[test]
fn pcm_in_caf_is_gapless_in_the_engine() {
    let dir = test_dir("caf_pcm_gapless");
    let pcm = Pcm { bits: 16, float: false, big_endian: true };
    let samples = pcm_signal(FRAMES, 2, &pcm);
    let files = [("first", &samples[..CUT * 2]), ("second", &samples[CUT * 2..])].map(|(name, part)| {
        let path = dir.join(format!("{name}.caf"));
        pcm.write(&path, 2, part, 0, 0);
        path
    });
    check_gapless(&dir, &files, &pcm.expected(&samples), 0.0);
}

#[test]
fn caf_with_more_than_two_channels_is_refused() {
    let dir = test_dir("caf_surround");
    let pcm = Pcm { bits: 16, float: false, big_endian: false };
    let path = dir.join("six.caf");
    pcm.write(&path, 6, &pcm_signal(4_000, 6, &pcm), 0, 0);
    assert!(matches!(TrackDecoder::open(&path), Err(DecodeError::UnsupportedChannels(6))));
}

// ---------------------------------------------------------------------------------------------
// Apple Lossless
// ---------------------------------------------------------------------------------------------

/// Make a CAF file with ALAC from 16-bit `samples` with `ffmpeg` or, on a Mac, `afconvert`.
/// `None` when neither is installed.
fn encode_alac(dir: &Path, name: &str, channels: u16, samples: &[i32]) -> Option<PathBuf> {
    let wav = dir.join(format!("{name}.wav"));
    let caf = dir.join(format!("{name}.caf"));
    write_wav_pcm(&wav, RATE, channels, 16, samples).unwrap();
    if have_tool("ffmpeg") {
        run(Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&wav)
            .args(["-c:a", "alac", "-f", "caf"])
            .arg(&caf));
    } else if have_tool("afconvert") {
        run(Command::new("afconvert").args(["-f", "caff", "-d", "alac"]).arg(&wav).arg(&caf));
    } else {
        eprintln!("SKIPPED: neither ffmpeg nor afconvert is installed");
        return None;
    }
    fs::remove_file(wav).unwrap();
    Some(caf)
}

#[test]
fn alac_in_caf_is_exact_and_seekable() {
    let dir = test_dir("caf_alac");
    for channels in [2, 1] {
        let samples = signal(FRAMES, channels, 16);
        let Some(path) = encode_alac(&dir, &format!("alac-{channels}"), channels, &samples) else { return };
        check_file(&path, Codec::Alac, usize::from(channels), &pcm_to_f32(&samples, 16), 0.0);
    }
}

#[test]
fn alac_with_reserved_packet_table_space_is_exact_and_seekable() {
    let dir = test_dir("caf_alac_reserved_table");
    let samples = signal(FRAMES, 2, 16);
    let Some(path) = encode_alac(&dir, "original", 2, &samples) else { return };
    let original = fs::read(&path).unwrap();
    let mut position = 8;
    let mut other = Vec::new();
    let mut table = None;
    while position < original.len() {
        let kind: &[u8; 4] = original[position..position + 4].try_into().unwrap();
        let size = i64::from_be_bytes(original[position + 4..position + 12].try_into().unwrap()) as usize;
        let end = position + 12 + size;
        let body = original[position + 12..end].to_vec();
        if kind == b"pakt" {
            table = Some(body);
        } else {
            other.push((kind, body));
        }
        position = end;
    }
    let table = table.expect("the encoder wrote a packet table");
    let audio_index = other.iter().position(|(kind, _)| *kind == b"data").unwrap();
    // Cover a short reserve before the audio and a larger one at the end of the file.
    for (index, reserve) in [(audio_index, 5), (other.len(), 32)] {
        let mut table = table.clone();
        table.extend(std::iter::repeat_n(0, reserve));
        let mut chunks = other.clone();
        chunks.insert(index, (b"pakt", table));
        let bytes = caf_file(&chunks);
        let path = dir.join(format!("reserved-{reserve}.caf"));
        fs::write(&path, &bytes).unwrap();
        check_file(&path, Codec::Alac, 2, &pcm_to_f32(&samples, 16), 0.0);
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn alac_in_caf_is_gapless_in_the_engine() {
    let dir = test_dir("caf_alac_gapless");
    let samples = signal(FRAMES, 2, 16);
    let mut files = Vec::new();
    for (name, part) in [("first", &samples[..CUT * 2]), ("second", &samples[CUT * 2..])] {
        let Some(path) = encode_alac(&dir, name, 2, part) else { return };
        files.push(path);
    }
    check_gapless(&dir, &files.try_into().unwrap(), &pcm_to_f32(&samples, 16), 0.0);
}

// ---------------------------------------------------------------------------------------------
// AAC
// ---------------------------------------------------------------------------------------------

/// The frames of an ADTS stream: whole frames with their 7-byte headers removed, the stream's
/// object type, rate index and channel configuration.
fn adts_frames(stream: &[u8]) -> (Vec<&[u8]>, [u8; 2]) {
    let mut frames = Vec::new();
    let mut config = [0; 2];
    let mut at = 0;
    while at + 7 <= stream.len() {
        let header = &stream[at..at + 7];
        assert!(header[0] == 0xff && header[1] & 0xf6 == 0xf0, "an ADTS header at {at}");
        // No CRC, which would add two bytes.
        assert_eq!(header[1] & 1, 1);
        let length = (usize::from(header[3] & 3) << 11) | (usize::from(header[4]) << 3) | usize::from(header[5] >> 5);
        let object_type = (header[2] >> 6) + 1;
        let rate_index = (header[2] >> 2) & 15;
        let channel_config = ((header[2] & 1) << 2) | (header[3] >> 6);
        let asc = (u16::from(object_type) << 11) | (u16::from(rate_index) << 7) | (u16::from(channel_config) << 3);
        config = asc.to_be_bytes();
        frames.push(&stream[at + 7..at + length]);
        at += length;
    }
    (frames, config)
}

/// A variable-length number as the packet table writes it: seven bits at a time, the last
/// group without the high bit.
fn varint(out: &mut Vec<u8>, value: usize) {
    let mut groups = vec![(value & 0x7f) as u8];
    let mut rest = value >> 7;
    while rest > 0 {
        groups.push((rest & 0x7f) as u8 | 0x80);
        rest >>= 7;
    }
    out.extend(groups.iter().rev());
}

/// An AAC stream as CAF holds it, written the way Apple's tools write it: the magic cookie is
/// the ES descriptor, and the packet table states the priming and remainder frames.
fn write_aac_caf(path: &Path, adts: &[u8], channels: u32, priming: i32, remainder: i32) -> i64 {
    let (frames, config) = adts_frames(adts);
    let valid = frames.len() as i64 * 1024 - i64::from(priming) - i64::from(remainder);
    let mut table = (frames.len() as i64).to_be_bytes().to_vec();
    table.extend_from_slice(&valid.to_be_bytes());
    table.extend_from_slice(&priming.to_be_bytes());
    table.extend_from_slice(&remainder.to_be_bytes());
    for frame in &frames {
        varint(&mut table, frame.len());
    }
    // ES_Descriptor { DecoderConfigDescriptor { DecoderSpecificInfo }, SLConfigDescriptor }.
    let mut specific = vec![0x05, 2];
    specific.extend_from_slice(&config);
    let mut decoder_config = vec![0x04, (13 + specific.len()) as u8, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    decoder_config.extend_from_slice(&specific);
    let mut cookie = vec![0x03, (3 + decoder_config.len() + 3) as u8, 0, 0, 0];
    cookie.extend_from_slice(&decoder_config);
    cookie.extend_from_slice(&[0x06, 1, 2]);
    let audio: Vec<u8> = frames.concat();
    let file = caf_file(&[
        (b"desc", description(RATE, b"aac ", 0, 0, 1024, channels, 0)),
        (b"kuki", cookie),
        (b"pakt", table),
        (b"data", data(&audio)),
    ]);
    fs::write(path, file).unwrap();
    valid
}

#[test]
fn aac_in_caf_has_its_priming_and_remainder_removed() {
    require_tools!("ffmpeg");
    let dir = test_dir("caf_aac");
    let samples = signal(FRAMES, 2, 16);
    let wav = dir.join("source.wav");
    write_wav_pcm(&wav, RATE, 2, 16, &samples).unwrap();
    let adts = dir.join("source.aac");
    run(Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(&wav)
        .args(["-c:a", "aac", "-b:a", "192k", "-f", "adts"])
        .arg(&adts));
    // The reference decode of the whole stream, with the encoder's own delay included.
    let reference = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&adts)
        .args(["-f", "f32le", "-"])
        .output()
        .expect("reference decode");
    assert!(reference.status.success());
    let reference: Vec<f32> = reference.stdout.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect();

    let stream = fs::read(&adts).unwrap();
    for (priming, remainder) in [(2112, 1000), (1105, 0), (0, 700)] {
        let path = dir.join(format!("aac-{priming}-{remainder}.caf"));
        let valid = write_aac_caf(&path, &stream, 2, priming, remainder) as usize;
        let from = priming as usize * 2;
        check_file(&path, Codec::Aac, 2, &reference[from..from + valid * 2], 0.001);
    }
}

// ---------------------------------------------------------------------------------------------
// Afconvert, which only a Mac has
// ---------------------------------------------------------------------------------------------

#[test]
fn afconvert_aac_and_alac_play_with_the_length_of_their_source() {
    require_tools!("afconvert");
    let dir = test_dir("caf_afconvert");
    let samples = signal(FRAMES, 2, 16);
    let wav = dir.join("source.wav");
    write_wav_pcm(&wav, RATE, 2, 16, &samples).unwrap();
    for (name, codec, args, tolerance) in [
        ("alac", Codec::Alac, &["-d", "alac"][..], 0.0),
        ("aac", Codec::Aac, &["-d", "aac", "-b", "192000"][..], 0.001),
    ] {
        let caf = dir.join(format!("{name}.caf"));
        run(Command::new("afconvert").args(["-f", "caff"]).args(args).arg(&wav).arg(&caf));
        // The system decoder is the reference. Decoding with it gives the playable frames only.
        let decoded = dir.join(format!("{name}-decoded.wav"));
        run(Command::new("afconvert").args(["-f", "WAVE", "-d", "LEI16"]).arg(&caf).arg(&decoded));
        let reference = common::read_wav(&decoded);
        assert_eq!(reference.frames(), FRAMES, "{name}: afconvert keeps the length");
        check_file(&caf, codec, 2, &reference.floats, tolerance);
    }
}

// ---------------------------------------------------------------------------------------------
// What is refused
// ---------------------------------------------------------------------------------------------

/// A CAF file of `format` with some audio, which is not decodable and needs no cookie to say so.
fn undecodable(dir: &Path, name: &str, format: &[u8; 4], frames_per_packet: u32) -> PathBuf {
    let path = dir.join(name);
    let file = caf_file(&[
        (b"desc", description(RATE, format, 0, 34, frames_per_packet, 2, 4)),
        (b"data", data(&[0x55; 34 * 100])),
    ]);
    fs::write(&path, file).unwrap();
    path
}

#[test]
fn caf_with_an_undecodable_codec_is_refused_and_skipped() {
    let dir = test_dir("caf_unsupported");
    let pcm = Pcm { bits: 16, float: false, big_endian: false };
    let good = dir.join("good.caf");
    let samples = pcm_signal(FRAMES / 2, 2, &pcm);
    pcm.write(&good, 2, &samples, 0, 0);

    // IMA ADPCM, u-law, an unknown codec and codecs that are read from a file of their own
    // format only, without the header those need.
    let mut refused: Vec<PathBuf> =
        [(b"ima4", 64), (b"ulaw", 1), (b"ac-3", 1536), (b".mp3", 1152), (b"flac", 4096), (b"opus", 960)]
            .into_iter()
            .map(|(format, frames)| {
                undecodable(&dir, &format!("{}.caf", String::from_utf8_lossy(format).replace('.', "_")), format, frames)
            })
            .collect();

    // The same codecs as real files, when ffmpeg can write them.
    if have_tool("ffmpeg") {
        let wav = dir.join("source.wav");
        write_wav_pcm(&wav, RATE, 2, 16, &signal(RATE as usize, 2, 16)).unwrap();
        for (codec, name) in [("adpcm_ima_qt", "real-ima4"), ("pcm_mulaw", "real-ulaw"), ("flac", "real-flac")] {
            let path = dir.join(format!("{name}.caf"));
            run(Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-i"])
                .arg(&wav)
                .args(["-c:a", codec, "-f", "caf"])
                .arg(&path));
            refused.push(path);
        }
        let mp3 = dir.join("real-mp3.caf");
        let encoded = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&wav)
            .args(["-c:a", "libmp3lame", "-f", "caf"])
            .arg(&mp3)
            .status()
            .is_ok_and(|status| status.success());
        if encoded {
            refused.push(mp3);
        }
    }

    for path in &refused {
        let result = TrackDecoder::open(path);
        assert!(matches!(result, Err(DecodeError::Unsupported(_))), "{}: {:?}", path.display(), result.err());
    }

    // In a queue, each is reported once and skipped, and the files around it play.
    let mut queue = vec![Track::new(1, &good)];
    for (index, path) in refused.iter().enumerate() {
        queue.push(Track::new(index as u64 + 2, path));
    }
    let last = refused.len() as u64 + 2;
    queue.push(Track::new(last, &good));
    let (events, output) = render(queue, RATE, WavFormat::F32, &dir.join("output.wav"));
    let errors: Vec<u64> = events
        .iter()
        .filter_map(|event| match event {
            Event::TrackError { id, error: DecodeError::Unsupported(_), .. } => Some(id.0),
            _ => None,
        })
        .collect();
    assert_eq!(errors, (2..last).collect::<Vec<_>>(), "{events:?}");
    assert_eq!(started(&events), [1, last], "{events:?}");
    assert_eq!(finished(&events), [1, last]);
    assert_eq!(output.frames(), samples.len() / 2 * 2);
}
