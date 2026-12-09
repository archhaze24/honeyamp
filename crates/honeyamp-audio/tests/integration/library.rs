//! Checks on a real music library. They run only when the environment variable
//! `HONEYAMP_TEST_LIBRARY` names a folder that holds FLAC, Opus or MP3 files, and they need the
//! reference decoders `flac`, `opusdec` and `lame`:
//!
//! ```sh
//! HONEYAMP_TEST_LIBRARY=~/Music cargo nextest run -p honeyamp-audio --release --test integration library:: --no-capture
//! ```
//!
//! The library is only read. Every folder with audio files in it counts as an album, played in
//! file name order. The checks of single files take a sample spread evenly over the library:
//! `HONEYAMP_TEST_LIBRARY_SAMPLE` files of each format, 120 by default.

use crate::common;

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use common::harness::{self, finished, pull_engine, started};
use common::{OPUS_TOLERANCE, max_abs_diff};
use honeyamp_audio::decode::{Codec, StereoMapper, TrackDecoder};
use honeyamp_audio::output::{FileSink, NullSink};
use honeyamp_audio::{Engine, EngineConfig, Event, Track, WavFormat};

/// Tracks longer than this are left out of the single-file checks, which hold whole tracks in
/// memory.
const LONGEST_TRACK: Duration = Duration::from_secs(30 * 60);

/// Largest sample difference between a seek and a decode from the start, for Opus. Seeking
/// starts the decoder a second before the target, which converges to the same state but not
/// always to the same last bit.
const OPUS_SEEK_TOLERANCE: f32 = 1.0e-5;

/// Largest sample difference to `lame --decode`, which is a different MP3 decoder with 16-bit
/// output.
const MP3_TOLERANCE: f32 = 1.0e-4;

/// Frames of an MP3 file that may exceed [`MP3_TOLERANCE`]: four MPEG frames, which the two
/// decoders conceal differently when they are damaged.
const MP3_DAMAGED_FRAMES: usize = 4 * 1152;

/// Audio queued for the long run, and how much faster than real time it plays.
const LONG_RUN: Duration = Duration::from_secs(60 * 60);
const LONG_RUN_SPEED: f64 = 20.0;

fn library() -> Option<PathBuf> {
    let root = std::env::var_os("HONEYAMP_TEST_LIBRARY").map(PathBuf::from);
    if root.is_none() {
        eprintln!("SKIPPED: set HONEYAMP_TEST_LIBRARY to a music folder to run the checks on real files");
    }
    root
}

fn sample_size() -> usize {
    std::env::var("HONEYAMP_TEST_LIBRARY_SAMPLE").ok().and_then(|n| n.parse().ok()).unwrap_or(120)
}

fn codec_of(path: &Path) -> Option<Codec> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "flac" => Some(Codec::Flac),
        "opus" => Some(Codec::Opus),
        "mp3" => Some(Codec::Mp3),
        _ => None,
    }
}

/// The albums under `folder`: the audio files of each folder, in name order.
fn albums(folder: &Path, out: &mut Vec<Vec<PathBuf>>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.retain(|path| !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.')));
    paths.sort();
    let files: Vec<PathBuf> = paths.iter().filter(|p| p.is_file() && codec_of(p).is_some()).cloned().collect();
    if !files.is_empty() {
        out.push(files);
    }
    for path in paths.iter().filter(|p| p.is_dir()) {
        albums(path, out);
    }
}

fn library_albums(root: &Path) -> Vec<Vec<PathBuf>> {
    let mut found = Vec::new();
    albums(root, &mut found);
    found
}

/// `n` items spread evenly over `items`, or all of them.
fn spread<T: Clone>(items: &[T], n: usize) -> Vec<T> {
    if items.len() <= n {
        return items.to_vec();
    }
    (0..n).map(|i| items[i * items.len() / n].clone()).collect()
}

/// Fill `buffer` from `reader` as far as it goes. Returns the bytes read.
fn read_full(reader: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut done = 0;
    while done < buffer.len() {
        match reader.read(&mut buffer[done..])? {
            0 => break,
            n => done += n,
        }
    }
    Ok(done)
}

/// Compare the next bytes of `rendered` with what `flac -d` makes of `file`. Returns the bytes
/// compared.
fn compare_with_flac_d(rendered: &mut impl Read, file: &Path) -> Result<u64, String> {
    let mut child = Command::new("flac")
        .args(["-d", "-c", "-s", "--force-raw-format", "--endian=little", "--sign=signed"])
        .arg(file)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start flac: {e}"))?;
    let mut reference = child.stdout.take().ok_or("no output from flac")?;
    let mut want = vec![0u8; 1 << 20];
    let mut got = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = read_full(&mut reference, &mut want).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let m = read_full(rendered, &mut got[..n]).map_err(|e| e.to_string())?;
        if m < n {
            return Err(format!("the rendering ends {} bytes into {}", total + m as u64, file.display()));
        }
        if let Some(i) = (0..n).find(|&i| want[i] != got[i]) {
            return Err(format!("byte {} of {} differs", total + i as u64, file.display()));
        }
        total += n as u64;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("flac -d failed on {}", file.display()));
    }
    Ok(total)
}

// ---------------------------------------------------------------------------------------------
// Whole FLAC albums
// ---------------------------------------------------------------------------------------------

#[test]
fn flac_albums_play_exactly_like_the_reference_decoder() {
    let Some(root) = library() else { return };
    require_tools!("flac");
    let dir = common::test_dir("library_flac_albums");
    let mut checked = 0;
    let mut failures = Vec::new();
    for files in library_albums(&root) {
        if !files.iter().all(|f| codec_of(f) == Some(Codec::Flac)) {
            continue;
        }
        let formats: Vec<(u32, Option<u32>)> = files
            .iter()
            .map(|f| TrackDecoder::open(f).map(|d| (d.info().sample_rate, d.info().bits_per_sample)))
            .collect::<Result<_, _>>()
            .unwrap_or_default();
        let (rate, format) = match formats.first() {
            Some(&(rate, Some(16))) => (rate, WavFormat::S16),
            Some(&(rate, Some(24))) => (rate, WavFormat::S24),
            _ => {
                eprintln!("left out: an album with an unreadable file or an unusual bit depth");
                continue;
            }
        };
        if formats.iter().any(|f| *f != formats[0]) {
            eprintln!("left out: an album of mixed sample rates or bit depths");
            continue;
        }

        let out = dir.join("album.wav");
        let config = EngineConfig { buffer: Duration::from_millis(100), ..EngineConfig::default() };
        let (engine, events) = Engine::with_channel(config, FileSink::new(&out, rate, format)).unwrap();
        let begun = Instant::now();
        engine.play(harness::tracks(&files, None));
        let seen = harness::events_until(&events, |event| matches!(event, Event::QueueEnded));
        let took = begun.elapsed();
        let underruns = engine.underruns();
        drop(engine);

        let ids: Vec<u64> = (1..=files.len() as u64).collect();
        let errors: Vec<&Event> = seen.iter().filter(|e| matches!(e, Event::TrackError { .. })).collect();
        if started(&seen) != ids || finished(&seen) != ids || !errors.is_empty() || underruns != 0 {
            failures.push(format!("{}: events {seen:?}, underruns {underruns}", files[0].display()));
            continue;
        }

        let mut rendered = BufReader::new(File::open(&out).unwrap());
        let mut header = [0u8; 44];
        rendered.read_exact(&mut header).unwrap();
        assert!(&header[..4] == b"RIFF" && &header[36..40] == b"data");
        let mut bytes = 0;
        let mut identical = true;
        for file in &files {
            match compare_with_flac_d(&mut rendered, file) {
                Ok(n) => bytes += n,
                Err(message) => {
                    failures.push(message);
                    identical = false;
                    break;
                }
            }
        }
        if identical && read_full(&mut rendered, &mut [0u8; 16]).unwrap() != 0 {
            failures.push(format!("{}: the rendering is longer than the album", files[0].display()));
            identical = false;
        }
        std::fs::remove_file(&out).unwrap();
        let bytes_per_frame = if format == WavFormat::S16 { 4 } else { 6 };
        let seconds = bytes as f64 / f64::from(bytes_per_frame * rate);
        eprintln!(
            "album of {} tracks, {rate} Hz, {format:?}: {:.1} min, {bytes} bytes rendered in {took:.2?}, identical to flac -d: {identical}",
            files.len(),
            seconds / 60.0,
        );
        checked += 1;
    }
    let _ = std::fs::remove_dir_all(&dir);
    eprintln!("{checked} FLAC albums checked");
    assert!(failures.is_empty(), "{failures:#?}");
}

// ---------------------------------------------------------------------------------------------
// Single files
// ---------------------------------------------------------------------------------------------

/// Interleaved integer PCM from a raw little-endian byte stream.
fn raw_to_f32(bytes: &[u8], bits: u32) -> Option<Vec<f32>> {
    let scale = f64::from(1u32 << (bits - 1));
    match bits {
        16 => {
            Some(bytes.as_chunks::<2>().0.iter().map(|c| (f64::from(i16::from_le_bytes(*c)) / scale) as f32).collect())
        }
        24 => Some(
            bytes
                .as_chunks::<3>()
                .0
                .iter()
                .map(|c| (f64::from(i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8) / scale) as f32)
                .collect(),
        ),
        _ => None,
    }
}

fn to_stereo(mapper: &StereoMapper, samples: &[f32]) -> Vec<f32> {
    let mut out = Vec::new();
    mapper.map(samples, &mut out);
    out
}

/// What the reference decoder of the codec makes of `file`, as stereo. `None` when there is no
/// comparable reference (a FLAC bit depth `flac` writes differently).
fn reference_decode(
    file: &Path,
    codec: Codec,
    mapper: &StereoMapper,
    bits: Option<u32>,
    dir: &Path,
) -> Option<Vec<f32>> {
    match codec {
        Codec::Flac => raw_to_f32(&common::flac_tool_pcm(file), bits?).map(|pcm| to_stereo(mapper, &pcm)),
        Codec::Opus => Some(to_stereo(mapper, &common::opusdec_f32(file))),
        Codec::Mp3 => Some(to_stereo(mapper, &common::lame_decode(file, dir).floats)),
        _ => None,
    }
}

/// Seek with a decoder of its own and compare with `ours` (stereo). Returns the largest
/// difference.
fn decoder_seek(file: &Path, mapper: &StereoMapper, ours: &[f32], target: usize) -> Result<f32, String> {
    let total = ours.len() / 2;
    let mut decoder = TrackDecoder::open(file).map_err(|e| e.to_string())?;
    let reached = decoder.seek(target as u64).map_err(|e| e.to_string())?;
    if reached != target as u64 {
        return Err(format!("a seek to {target} reached {reached}"));
    }
    let want = 20_000.min(total - target);
    let mut got = Vec::new();
    let mut block = Vec::new();
    let mut stereo = Vec::new();
    while got.len() < want * 2 && decoder.next_block(&mut block).map_err(|e| e.to_string())? {
        mapper.map(&block, &mut stereo);
        got.extend_from_slice(&stereo);
    }
    if got.len() < want * 2 {
        return Err(format!("after a seek to {target} the track ended {} frames early", want - got.len() / 2));
    }
    Ok(max_abs_diff(&got[..want * 2], &ours[target * 2..(target + want) * 2]))
}

/// Seek with the engine and compare what the output gets with `ours`. Returns the largest
/// difference.
fn engine_seek(file: &Path, rate: u32, ours: &[f32], targets: &[usize]) -> Result<f32, String> {
    let total = ours.len() / 2;
    let (engine, events, mut output) = pull_engine(rate);
    engine.play(vec![Track::new(1, file)]);
    engine.sync();
    output.pull_exact(2000.min(total / 2));
    let mut worst = 0.0f32;
    for &target in targets {
        engine.seek_to_frame(target as u64);
        engine.sync();
        let seen: Vec<Event> = events.try_iter().collect();
        if !seen.iter().any(|e| matches!(e, Event::Seeked { .. })) {
            return Err(format!("a seek to {target}: {seen:?}"));
        }
        let at = engine.position().map(|p| p.frame);
        if at != Some(target as u64) {
            return Err(format!("after a seek to {target} the position is {at:?}"));
        }
        let want = 20_000.min(total - target);
        let heard = output.pull_exact(want);
        worst = worst.max(max_abs_diff(&heard, &ours[target * 2..(target + want) * 2]));
    }
    Ok(worst)
}

#[derive(Default)]
struct Tally {
    files: usize,
    seconds: f64,
    worst_reference: f32,
    worst_decoder_seek: f32,
    worst_engine_seek: f32,
    left_out: usize,
    /// Files whose length is not stated (MP3 without a LAME header).
    unstated: usize,
    /// MP3 files with a few frames that LAME's decoder conceals differently.
    concealed: usize,
}

#[test]
fn sampled_files_decode_and_seek_like_the_reference_decoders() {
    let Some(root) = library() else { return };
    require_tools!("flac", "opusdec", "lame");
    let dir = common::test_dir("library_files");
    let all: Vec<PathBuf> = library_albums(&root).into_iter().flatten().collect();
    let mut failures = Vec::new();
    for codec in [Codec::Flac, Codec::Opus, Codec::Mp3] {
        let of_codec: Vec<PathBuf> = all.iter().filter(|f| codec_of(f) == Some(codec)).cloned().collect();
        let (tolerance, seek_tolerance) = match codec {
            Codec::Opus => (OPUS_TOLERANCE, OPUS_SEEK_TOLERANCE),
            Codec::Mp3 => (MP3_TOLERANCE, 0.0),
            _ => (0.0, 0.0),
        };
        let mut tally = Tally::default();
        let begun = Instant::now();
        for file in spread(&of_codec, sample_size()) {
            let mut fail = |message: String| failures.push(format!("{}: {message}", file.display()));
            let info = match TrackDecoder::open(&file) {
                Ok(decoder) => decoder.info().clone(),
                Err(error) => {
                    fail(error.to_string());
                    continue;
                }
            };
            if info.duration().is_some_and(|d| d > LONGEST_TRACK) {
                tally.left_out += 1;
                continue;
            }
            let Ok(mapper) = StereoMapper::new(info.channels) else {
                fail(format!("{} channels", info.channels));
                continue;
            };

            // Through the engine, into a file at the track's own rate.
            let out = dir.join("track.wav");
            let (seen, data) = harness::render(vec![Track::new(1, &file)], info.sample_rate, WavFormat::F32, &out);
            std::fs::remove_file(&out).unwrap();
            let ours = data.floats;
            let frames = ours.len() / 2;
            if finished(&seen) != [1] {
                fail(format!("events {seen:?}"));
                continue;
            }
            // Only an MP3 file without a LAME header may leave its length unstated.
            let unstated_allowed = codec == Codec::Mp3 && info.frames.is_none();
            if info.frames != Some(frames as u64) && !unstated_allowed {
                fail(format!("the header says {:?} frames, {frames} were played", info.frames));
            }
            if info.frames.is_none() {
                tally.unstated += 1;
            }

            match reference_decode(&file, codec, &mapper, info.bits_per_sample, &dir) {
                Some(reference) if reference.len() != ours.len() => {
                    fail(format!("{frames} frames, the reference decoder gives {}", reference.len() / 2));
                }
                Some(reference) => {
                    let diff = if codec == Codec::Mp3 {
                        // LAME's decoder writes 16-bit samples and clips what lies beyond full
                        // scale, which a loud master exceeds. It also mutes MPEG frames it takes
                        // for damaged, which Symphonia decodes: a few MPEG frames per file may
                        // differ.
                        let errors: Vec<f32> = ours
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .zip(reference.as_chunks::<2>().0)
                            .map(|(mine, theirs)| {
                                let error = |c: usize| (mine[c].clamp(-1.0, 32_767.0 / 32_768.0) - theirs[c]).abs();
                                error(0).max(error(1))
                            })
                            .collect();
                        let differing = errors.iter().filter(|e| **e > tolerance).count();
                        if differing > 0 {
                            tally.concealed += 1;
                            eprintln!("an MP3 file differs from lame --decode in {differing} frames");
                        }
                        if differing > MP3_DAMAGED_FRAMES {
                            errors.iter().copied().fold(0.0, f32::max)
                        } else {
                            errors.iter().copied().filter(|e| *e <= tolerance).fold(0.0, f32::max)
                        }
                    } else {
                        max_abs_diff(&ours, &reference)
                    };
                    tally.worst_reference = tally.worst_reference.max(diff);
                    if diff > tolerance {
                        fail(format!("differs from the reference decoder by {diff:e}"));
                    }
                }
                None => fail("no reference decode".into()),
            }

            if frames > 40_000 {
                let targets = [0, 1, 12_345, (frames / 3) | 1, frames * 2 / 3, frames - 30_000, frames - 1000];
                for target in targets {
                    match decoder_seek(&file, &mapper, &ours, target) {
                        Ok(diff) => {
                            tally.worst_decoder_seek = tally.worst_decoder_seek.max(diff);
                            if diff > seek_tolerance {
                                fail(format!("a seek to {target} differs by {diff:e}"));
                            }
                        }
                        Err(message) => fail(message),
                    }
                }
                match engine_seek(&file, info.sample_rate, &ours, &[(frames / 2) | 1, 777, frames - 25_000]) {
                    Ok(diff) => {
                        tally.worst_engine_seek = tally.worst_engine_seek.max(diff);
                        if diff > seek_tolerance {
                            fail(format!("a seek through the engine differs by {diff:e}"));
                        }
                    }
                    Err(message) => fail(message),
                }
            }
            tally.files += 1;
            tally.seconds += frames as f64 / f64::from(info.sample_rate);
        }
        eprintln!(
            "{codec:?}: {} of {} files checked in {:.1?} ({} left out as too long, {} without a stated length), {:.1} h of audio; largest difference to the reference decoder {:.2e} ({} files with a few frames concealed differently), after a seek {:.2e} (decoder) and {:.2e} (engine)",
            tally.files,
            of_codec.len(),
            begun.elapsed(),
            tally.left_out,
            tally.unstated,
            tally.seconds / 3600.0,
            tally.worst_reference,
            tally.concealed,
            tally.worst_decoder_seek,
            tally.worst_engine_seek,
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "{failures:#?}");
}

// ---------------------------------------------------------------------------------------------
// A long queue in device time
// ---------------------------------------------------------------------------------------------

#[test]
fn a_long_queue_plays_in_device_time_without_underruns() {
    let Some(root) = library() else { return };
    let albums = library_albums(&root);
    // Albums from all over the library, so that formats and sample rates change on the way.
    let mut queue = Vec::new();
    let mut infos = Vec::new();
    let mut length = Duration::ZERO;
    let step = (albums.len() / 12).max(1);
    'albums: for files in albums.iter().step_by(step) {
        for file in files {
            let Ok(decoder) = TrackDecoder::open(file) else { continue };
            let Some(duration) = decoder.info().duration() else { continue };
            queue.push(Track::new(queue.len() as u64 + 1, file));
            infos.push(decoder.info().clone());
            length += duration;
        }
        if length >= LONG_RUN {
            break 'albums;
        }
    }
    // One resampler session per run of tracks at the same rate, each ending with its exact tail.
    let out_rate = 48_000u32;
    let mut expected_frames = 0u64;
    let mut index = 0;
    while index < infos.len() {
        let rate = infos[index].sample_rate;
        let mut run = 0u64;
        while index < infos.len() && infos[index].sample_rate == rate {
            run += infos[index].frames.unwrap_or(0);
            index += 1;
        }
        expected_frames += (u128::from(run) * u128::from(out_rate)).div_ceil(u128::from(rate)) as u64;
    }

    let sink = NullSink::paced(out_rate, LONG_RUN_SPEED);
    let counter = sink.frames();
    let (engine, events) = Engine::with_channel(EngineConfig::default(), sink).unwrap();
    let begun = Instant::now();
    engine.play(queue.clone());
    let mut seen = Vec::new();
    let mut problems = Vec::new();
    // How far into each track the position was when its start was reported, in track time.
    let mut latest_start = Duration::ZERO;
    loop {
        let event = match events.recv_timeout(Duration::from_secs(60)) {
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                panic!("the engine went quiet; events so far: {seen:#?}")
            }
        };
        match &event {
            Event::TrackStarted { id, info } => match engine.position() {
                Some(position) if position.id == *id => {
                    latest_start = latest_start.max(position.time());
                    if position.frames != info.frames {
                        problems.push(format!("track {id:?}: position of a track of {:?} frames", position.frames));
                    }
                }
                // A later track already: this one was short.
                Some(position) if position.id > *id => {}
                other => problems.push(format!("track {id:?} started at position {other:?}")),
            },
            Event::TrackError { .. } | Event::Underrun { .. } | Event::DeviceLost { .. } => {
                problems.push(format!("{event:?}"));
            }
            _ => {}
        }
        let done = matches!(event, Event::QueueEnded);
        seen.push(event);
        if done {
            break;
        }
    }
    let took = begun.elapsed();
    let underruns = engine.underruns();
    drop(engine);
    let ids: Vec<u64> = (1..=queue.len() as u64).collect();
    let rates: std::collections::BTreeSet<u32> = infos.iter().map(|info| info.sample_rate).collect();
    eprintln!(
        "{} tracks, {:.1} min of audio at {rates:?} Hz, played at 48 kHz in {took:.1?}; underruns {underruns}; \
         a start was reported at most {latest_start:.3?} into its track",
        queue.len(),
        length.as_secs_f64() / 60.0,
    );
    assert_eq!(started(&seen), ids);
    assert_eq!(finished(&seen), ids);
    assert!(problems.is_empty(), "{problems:#?}");
    assert_eq!(underruns, 0);
    assert_eq!(counter.load(Ordering::Relaxed), expected_frames);
    // The test looks at the position a moment after the event; at twenty times real time, five
    // seconds of track time are a quarter of a second.
    assert!(latest_start < Duration::from_secs(5), "{latest_start:?}");
}
