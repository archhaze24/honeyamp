use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use audio_spike::cpal_sink::CpalSink;
use audio_spike::decode::{Codec, TrackDecoder};
use audio_spike::engine::{self, PlayReport, QueueItem, Shared};
use audio_spike::file_sink::FileSink;
use audio_spike::gain::{self, AppliedGain, GainMode, GainSource, GainTags};
use audio_spike::measure;
use audio_spike::verify::{self, FlacCheck, OpusCheck};
use audio_spike::wav::WavFormat;
use audio_spike::{Result, collect_audio_files};

const USAGE: &str = "\
audio-spike: honeyamp audio stack prototype

USAGE:
  audio-spike verify <dir>... [--opus-per-album N] [--min-age SECONDS] [--jobs N]
                              [--no-flac-tool] [--quiet]
      Check every FLAC against its STREAMINFO MD5 and `flac -d`, and every Opus file
      against `opusdec`. --opus-per-album limits how many Opus files of each album
      folder are checked. Files modified less than --min-age seconds ago are skipped
      (default 60), because they may still be being copied.

  audio-spike render <file or dir>... --out <wav> [--rate HZ] [--bits 16|24|32f]
                                      [--gain album|track|off] [--r128-offset DB]
      Play the queue through the engine into a WAV file. The default rate is the
      rate of the first track, the default format 32-bit float, the default gain
      mode album.

  audio-spike play <file or dir>... [--gain album|track|off] [--r128-offset DB]
                                    [--buffer-ms N]
      Play the queue on the default output device. Enter stops playback.

  audio-spike gain <file or dir>... [--r128-offset DB]
      Print the loudness tags of every track and the gain each mode would apply.

  --r128-offset is the dB added to Opus R128_*_GAIN tags. The default 0 fits files
  tagged by `rsgain -o r` (values relative to -18 LUFS, like ReplayGain). Use 5 for
  tags that follow RFC 7845 (relative to -23 LUFS, e.g. `rsgain -o s`).

  audio-spike bench <file or dir>... [--buckets N] [--repeat N]
      Measure single-thread decode speed and waveform peak extraction.
";

/// Command line arguments split into positional paths and `--key value` options.
struct Args {
    paths: Vec<PathBuf>,
    options: BTreeMap<String, String>,
}

/// Options that take no value.
const SWITCHES: [&str; 2] = ["--no-flac-tool", "--quiet"];

impl Args {
    fn parse(raw: &[String]) -> Result<Self> {
        let mut paths = Vec::new();
        let mut options = BTreeMap::new();
        let mut iter = raw.iter();
        while let Some(arg) = iter.next() {
            if SWITCHES.contains(&arg.as_str()) {
                options.insert(arg.clone(), String::new());
            } else if arg.starts_with("--") {
                let value = iter.next().ok_or_else(|| format!("{arg} needs a value"))?;
                options.insert(arg.clone(), value.clone());
            } else {
                paths.push(PathBuf::from(arg));
            }
        }
        Ok(Self { paths, options })
    }

    fn has(&self, key: &str) -> bool {
        self.options.contains_key(key)
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.options.get(key).map(String::as_str)
    }

    fn number<T: std::str::FromStr>(&self, key: &str) -> Result<Option<T>> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => v.parse().map(Some).map_err(|_| format!("{key}: bad number {v:?}").into()),
        }
    }

    fn gain_mode(&self) -> Result<GainMode> {
        match self.get("--gain") {
            None => Ok(GainMode::Album),
            Some(v) => {
                GainMode::parse(v).ok_or_else(|| format!("--gain: expected album, track or off, got {v:?}").into())
            }
        }
    }

    /// dB added to `R128_*_GAIN` values. The default is 0: what `rsgain -o r` tags need.
    fn r128_offset(&self) -> Result<f64> {
        Ok(self.number("--r128-offset")?.unwrap_or(gain::R128_RSGAIN_MODE_R_OFFSET_DB))
    }

    fn files(&self) -> Result<Vec<PathBuf>> {
        if self.paths.is_empty() {
            return Err("no files or directories given".into());
        }
        let files = collect_audio_files(&self.paths)?;
        if files.is_empty() {
            return Err("no audio files found".into());
        }
        Ok(files)
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = raw.split_first() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let result = Args::parse(rest).and_then(|args| match command.as_str() {
        "verify" => cmd_verify(&args),
        "render" => cmd_render(&args),
        "play" => cmd_play(&args),
        "gain" => cmd_gain(&args),
        "bench" => cmd_bench(&args),
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(true)
        }
        other => Err(format!("unknown command {other:?}\n\n{USAGE}").into()),
    });
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// verify
// ---------------------------------------------------------------------------------------------

enum Outcome {
    Flac(FlacCheck),
    Opus(OpusCheck),
    /// The file could not be opened or decoded at all.
    Unreadable(String),
}

fn cmd_verify(args: &Args) -> Result<bool> {
    let quiet = args.has("--quiet");
    let per_album: Option<usize> = args.number("--opus-per-album")?;
    let min_age = Duration::from_secs(args.number("--min-age")?.unwrap_or(60));
    let jobs: usize =
        args.number("--jobs")?.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    let use_flac_tool = !args.has("--no-flac-tool") && verify::have_tool("flac");
    let have_opusdec = verify::have_tool("opusdec");
    if !args.has("--no-flac-tool") && !use_flac_tool {
        eprintln!("note: `flac` not found, FLAC files are checked against STREAMINFO MD5 only");
    }
    if !have_opusdec {
        eprintln!("note: `opusdec` not found, Opus files are skipped");
    }

    let now = SystemTime::now();
    let mut too_young = 0usize;
    let mut per_album_count: BTreeMap<PathBuf, usize> = BTreeMap::new();
    let mut work: Vec<PathBuf> = Vec::new();
    for path in args.files()? {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext != "flac" && ext != "opus" {
            continue;
        }
        let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok());
        if age.is_some_and(|a| a < min_age) {
            too_young += 1;
            continue;
        }
        if ext == "opus" {
            if !have_opusdec {
                continue;
            }
            if let Some(limit) = per_album {
                let album = path.parent().map(Path::to_path_buf).unwrap_or_default();
                let count = per_album_count.entry(album).or_insert(0);
                if *count >= limit {
                    continue;
                }
                *count += 1;
            }
        }
        work.push(path);
    }

    let started = Instant::now();
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Outcome)>> = Mutex::new(Vec::with_capacity(work.len()));
    std::thread::scope(|scope| {
        for _ in 0..jobs.clamp(1, work.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = work.get(i) else { break };
                    let is_flac =
                        path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("flac"));
                    let outcome = if is_flac {
                        verify::check_flac(path, use_flac_tool).map(Outcome::Flac)
                    } else {
                        verify::check_opus(path).map(Outcome::Opus)
                    }
                    .unwrap_or_else(|e| Outcome::Unreadable(e.to_string()));
                    results.lock().unwrap().push((i, outcome));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, _)| *i);

    let (mut flac_ok, mut flac_bad, mut opus_ok, mut opus_bad, mut unreadable) = (0, 0, 0, 0, 0);
    let (mut flac_frames, mut opus_frames) = (0u64, 0u64);
    let mut flac_formats: BTreeMap<String, usize> = BTreeMap::new();
    let mut pre_skips: BTreeMap<u16, usize> = BTreeMap::new();
    let mut header_gains: BTreeMap<i64, usize> = BTreeMap::new();
    let mut opus_albums: std::collections::BTreeSet<PathBuf> = Default::default();
    let mut worst_diff = 0.0f32;
    let mut worst_rms = f64::NEG_INFINITY;
    let mut length_prediction_ok = 0usize;
    let mut raw_length_includes_pre_skip = 0usize;

    for (i, outcome) in &results {
        let path = &work[*i];
        match outcome {
            Outcome::Flac(c) => {
                let ok = c.passed();
                if ok {
                    flac_ok += 1;
                } else {
                    flac_bad += 1;
                }
                flac_frames += c.frames;
                *flac_formats
                    .entry(format!("{} Hz / {} bit / {} ch", c.sample_rate, c.bits, c.channels))
                    .or_insert(0) += 1;
                if !quiet || !ok {
                    println!(
                        "{}  FLAC  {} frames  md5 {}  streaminfo: {}  flac -d: {}  {}",
                        if ok { "ok  " } else { "FAIL" },
                        c.frames,
                        verify::hex(&c.md5),
                        match c.streaminfo_match {
                            Some(true) => "match",
                            Some(false) => "MISMATCH",
                            None => "absent",
                        },
                        match c.tool_match {
                            Some(true) => "match",
                            Some(false) => "MISMATCH",
                            None => "not run",
                        },
                        path.display(),
                    );
                }
            }
            Outcome::Opus(c) => {
                let ok = c.passed();
                if ok {
                    opus_ok += 1;
                } else {
                    opus_bad += 1;
                }
                opus_frames += c.frames;
                *pre_skips.entry(c.pre_skip).or_insert(0) += 1;
                *header_gains.entry((c.header_gain_db * 256.0).round() as i64).or_insert(0) += 1;
                if let Some(album) = path.parent() {
                    opus_albums.insert(album.to_path_buf());
                }
                worst_diff = worst_diff.max(c.max_diff_with_header_gain);
                worst_rms = worst_rms.max(c.rms_diff_db);
                if c.expected_frames == Some(c.frames) {
                    length_prediction_ok += 1;
                }
                if c.num_frames_raw == Some(c.frames + u64::from(c.pre_skip)) {
                    raw_length_includes_pre_skip += 1;
                }
                if !quiet || !ok {
                    println!(
                        "{}  Opus  {} frames (opusdec {})  max diff {:.2e}  rms {:.1} dB  pre-skip {}  header gain {:+.2} dB  {}",
                        if ok { "ok  " } else { "FAIL" },
                        c.frames,
                        c.reference_frames,
                        c.max_diff_with_header_gain,
                        c.rms_diff_db,
                        c.pre_skip,
                        c.header_gain_db,
                        path.display(),
                    );
                    if c.header_gain_db != 0.0 {
                        println!(
                            "      header gain: max diff {:.2e} when we apply it, {:.2e} when we do not",
                            c.max_diff_with_header_gain, c.max_diff_raw
                        );
                    }
                }
            }
            Outcome::Unreadable(reason) => {
                unreadable += 1;
                println!("skip  {reason}  {}", path.display());
            }
        }
    }

    println!();
    println!("checked {} files in {:.1} s with {jobs} threads", results.len(), started.elapsed().as_secs_f64());
    if too_young > 0 {
        println!("skipped {too_young} files modified less than {} s ago", min_age.as_secs());
    }
    if unreadable > 0 {
        println!("skipped {unreadable} files that could not be read");
    }
    if flac_ok + flac_bad > 0 {
        println!("FLAC: {flac_ok} bit-exact, {flac_bad} failed, {flac_frames} frames");
        for (format, count) in &flac_formats {
            println!("      {count} x {format}");
        }
    }
    if opus_ok + opus_bad > 0 {
        println!(
            "Opus: {opus_ok} match opusdec, {opus_bad} failed, {} albums, {opus_frames} frames",
            opus_albums.len()
        );
        println!(
            "      worst sample difference {worst_diff:.3e} (tolerance {:.0e}), worst rms difference {worst_rms:.1} dB",
            verify::OPUS_TOLERANCE
        );
        println!("      pre-skip values: {pre_skips:?}");
        println!("      header gain values (Q7.8): {header_gains:?}");
        println!(
            "      length known before decoding (num_frames - pre-skip): {length_prediction_ok} of {}",
            opus_ok + opus_bad
        );
        println!(
            "      Symphonia num_frames == decoded frames + pre-skip: {raw_length_includes_pre_skip} of {}",
            opus_ok + opus_bad
        );
    }
    Ok(flac_bad == 0 && opus_bad == 0 && flac_ok + opus_ok > 0)
}

// ---------------------------------------------------------------------------------------------
// gain
// ---------------------------------------------------------------------------------------------

/// Read everything that affects the gain of one file.
fn read_gain_tags(path: &Path) -> Result<GainTags> {
    let mut tags = gain::read_tags(path)?;
    let is_opus = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("opus"));
    if is_opus {
        let decoder = TrackDecoder::open(path)?;
        tags.opus_header_gain = decoder.info().opus_head.map(|h| h.output_gain_q8);
    }
    Ok(tags)
}

fn describe_tags(tags: &GainTags) -> String {
    let mut parts = Vec::new();
    let db = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:+.2} dB"));
    let peak = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:.6}"));
    if tags.rg_track_gain.is_some()
        || tags.rg_album_gain.is_some()
        || tags.rg_track_peak.is_some()
        || tags.rg_album_peak.is_some()
    {
        parts.push(format!(
            "ReplayGain track {} peak {}, album {} peak {}",
            db(tags.rg_track_gain),
            peak(tags.rg_track_peak),
            db(tags.rg_album_gain),
            peak(tags.rg_album_peak),
        ));
    }
    if tags.r128_track_gain.is_some() || tags.r128_album_gain.is_some() {
        let q8 = |v: Option<i16>| v.map_or("-".to_string(), |v| format!("{v} ({:+.2} dB)", gain::q8_to_db(v)));
        parts.push(format!("R128 track {}, album {}", q8(tags.r128_track_gain), q8(tags.r128_album_gain)));
    }
    if let Some(h) = tags.opus_header_gain {
        parts.push(format!("Opus header gain {h} ({:+.2} dB)", gain::q8_to_db(h)));
    }
    if parts.is_empty() { "no loudness tags".to_string() } else { parts.join("; ") }
}

fn describe_applied(g: &AppliedGain, r128_offset: f64) -> String {
    let source = match g.source {
        GainSource::None => "no tag".to_string(),
        GainSource::ReplayGainTrack => "REPLAYGAIN_TRACK_GAIN".to_string(),
        GainSource::ReplayGainAlbum => "REPLAYGAIN_ALBUM_GAIN".to_string(),
        GainSource::R128Track => format!("R128_TRACK_GAIN {r128_offset:+} dB"),
        GainSource::R128Album => format!("R128_ALBUM_GAIN {r128_offset:+} dB"),
    };
    let mut text = format!("{:+.2} dB (x{:.4}) from {source}", g.total_db, g.linear);
    if g.limited {
        text.push_str(&format!(", limited by peak {:.6} (tag says {:+.2} dB)", g.peak.unwrap_or(0.0), g.tag_db));
    } else if g.source != GainSource::None && g.peak.is_none() {
        text.push_str(", no peak tag");
    }
    if g.header_db != 0.0 {
        text.push_str(&format!(", includes header gain {:+.2} dB", g.header_db));
    }
    if g.missing {
        text.push_str("  [WARNING: no loudness tags]");
    }
    text
}

fn cmd_gain(args: &Args) -> Result<bool> {
    let files = args.files()?;
    let r128_offset = args.r128_offset()?;
    let (mut tagged, mut untagged, mut limited, mut unreadable) = (0, 0, 0, 0);
    for path in &files {
        println!("{}", path.display());
        match read_gain_tags(path) {
            Ok(tags) => {
                let album = gain::resolve_with(&tags, GainMode::Album, r128_offset);
                let track = gain::resolve_with(&tags, GainMode::Track, r128_offset);
                println!("  tags:  {}", describe_tags(&tags));
                println!("  album: {}", describe_applied(&album, r128_offset));
                println!("  track: {}", describe_applied(&track, r128_offset));
                if album.missing {
                    untagged += 1;
                } else {
                    tagged += 1;
                }
                if album.limited || track.limited {
                    limited += 1;
                }
            }
            Err(e) => {
                unreadable += 1;
                println!("  unreadable: {e}");
            }
        }
    }
    println!();
    println!(
        "{} files: {tagged} with loudness tags, {untagged} without, {limited} limited by a peak tag, {unreadable} unreadable",
        files.len()
    );
    Ok(unreadable == 0)
}

// ---------------------------------------------------------------------------------------------
// render and play
// ---------------------------------------------------------------------------------------------

/// Build the queue: one item per file with the gain for `mode`.
fn build_queue(files: &[PathBuf], mode: GainMode, r128_offset: f64) -> Vec<QueueItem> {
    files
        .iter()
        .map(|path| {
            let applied = match read_gain_tags(path) {
                Ok(tags) => gain::resolve_with(&tags, mode, r128_offset),
                Err(e) => {
                    eprintln!("warning: {}: cannot read tags ({e}), playing unchanged", path.display());
                    gain::resolve(&GainTags::default(), GainMode::Off)
                }
            };
            if applied.missing {
                eprintln!("warning: {}: no loudness tags, playing unchanged", path.display());
            }
            QueueItem { path: path.clone(), gain: applied.linear }
        })
        .collect()
}

fn print_report(report: &PlayReport) {
    let rate = f64::from(report.out_rate);
    for mark in &report.marks {
        let length_note = match mark.expected_frames {
            Some(n) if n == mark.source_frames => String::new(),
            Some(n) => format!("  [container promised {n} frames]"),
            None => "  [length unknown to the container]".to_string(),
        };
        println!(
            "  {:3}  starts at {:>10.3} s (frame {:>11})  {:>10} frames at {} Hz  gain x{:.4}{}{}  {}",
            mark.index + 1,
            mark.start_frame as f64 / rate,
            mark.start_frame,
            mark.source_frames,
            mark.source_rate,
            mark.gain,
            if mark.decode_errors > 0 { format!("  [{} decode errors]", mark.decode_errors) } else { String::new() },
            length_note,
            file_name(&mark.path),
        );
    }
    for (path, reason) in &report.skipped {
        println!("  skipped {}: {reason}", path.display());
    }
}

fn cmd_render(args: &Args) -> Result<bool> {
    let files = args.files()?;
    let out = PathBuf::from(args.get("--out").ok_or("render needs --out <wav>")?);
    let format = match args.get("--bits") {
        None => WavFormat::F32,
        Some(v) => WavFormat::parse(v).ok_or_else(|| format!("--bits: expected 16, 24 or 32f, got {v:?}"))?,
    };
    let mode = args.gain_mode()?;
    let rate = match args.number::<u32>("--rate")? {
        Some(rate) => rate,
        None => TrackDecoder::open(&files[0])?.info().sample_rate,
    };

    let queue = build_queue(&files, mode, args.r128_offset()?);
    let mut sink = FileSink::create(&out, rate, format)?;
    let started = Instant::now();
    // One second of lead is plenty for a sink that never waits.
    let report = engine::play(queue, &mut sink, rate as usize)?;
    let elapsed = started.elapsed();

    print_report(&report);
    let frames = sink.frames();
    println!();
    println!(
        "wrote {} frames at {rate} Hz ({:.3} s) to {} in {:.2} s ({:.0}x real time)",
        frames,
        frames as f64 / f64::from(rate),
        out.display(),
        elapsed.as_secs_f64(),
        frames as f64 / f64::from(rate) / elapsed.as_secs_f64(),
    );
    if sink.clipped() > 0 {
        println!("{} samples clipped while converting to integers", sink.clipped());
    }

    // The length check: without resampling, the output must be exactly the tracks laid end to
    // end. With resampling, every run of same-rate tracks adds ceil(frames * out / in).
    let mut expected = 0u64;
    let mut run: Option<(u32, u64)> = None;
    let close = |run: Option<(u32, u64)>| match run {
        Some((src, n)) if src == rate => n,
        Some((src, n)) => (n * u64::from(rate)).div_ceil(u64::from(src)),
        None => 0,
    };
    for mark in &report.marks {
        match &mut run {
            Some((src, n)) if *src == mark.source_rate => *n += mark.source_frames,
            _ => {
                expected += close(run);
                run = Some((mark.source_rate, mark.source_frames));
            }
        }
    }
    expected += close(run);
    let source_total: u64 = report.marks.iter().map(|m| m.source_frames).sum();
    let ok = frames == expected && report.skipped.is_empty();
    println!(
        "sum of track lengths: {source_total} source frames -> {expected} output frames expected: {}",
        if frames == expected { "equal" } else { "MISMATCH" }
    );
    Ok(ok)
}

fn cmd_play(args: &Args) -> Result<bool> {
    let files = args.files()?;
    let mode = args.gain_mode()?;
    let buffer_ms: usize = args.number("--buffer-ms")?.unwrap_or(2000);

    let mut sink = CpalSink::open_default()?;
    let rate = engine::Sink::sample_rate(&sink);
    println!(
        "device: {}   {} Hz, {} channels, {} samples",
        sink.device_name(),
        rate,
        sink.channels(),
        sink.sample_format(),
    );
    println!("queue: {} tracks, gain mode {mode:?}, {buffer_ms} ms of buffer. Enter stops.", files.len());

    let queue = build_queue(&files, mode, args.r128_offset()?);
    let shared = Arc::new(Shared::default());
    {
        // Enter stops playback. End of input (no terminal) must not: leave the flag alone then.
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || {
            let mut line = String::new();
            if matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0) {
                shared.stop.store(true, Ordering::Release);
            }
        });
    }

    let ring_frames = rate as usize * buffer_ms / 1000;
    let report = engine::play_with(queue, &mut sink, ring_frames, Arc::clone(&shared))?;
    print_report(&report);
    println!();
    println!(
        "played {:.1} s; underruns: {} callbacks ({} frames of silence); xruns reported by the device: {}",
        report.frames_played as f64 / f64::from(rate),
        report.underruns,
        report.underrun_frames,
        sink.device_xruns(),
    );
    Ok(report.skipped.is_empty())
}

// ---------------------------------------------------------------------------------------------
// bench
// ---------------------------------------------------------------------------------------------

fn cmd_bench(args: &Args) -> Result<bool> {
    let files = args.files()?;
    let buckets: usize = args.number("--buckets")?.unwrap_or(2000);
    let repeat: usize = args.number("--repeat")?.unwrap_or(3).max(1);

    #[derive(Default)]
    struct Total {
        files: usize,
        audio: f64,
        decode: f64,
        peaks: f64,
    }
    let mut totals: BTreeMap<&'static str, Total> = BTreeMap::new();

    println!("{:>5}  {:>9}  {:>8}  {:>10}  {:>9}  {:>10}", "codec", "length", "open", "decode", "speed", "peaks");
    for path in &files {
        // Best of N: the first run also pays for reading the file into the page cache.
        let mut best: Option<measure::DecodeTiming> = None;
        for _ in 0..repeat {
            let timing = measure::time_decode(path)?;
            if best.is_none_or(|b| timing.decode < b.decode) {
                best = Some(timing);
            }
        }
        let timing = best.expect("repeat is at least 1");
        let mut peaks_time = Duration::MAX;
        for _ in 0..repeat {
            let t = Instant::now();
            let peaks = measure::waveform_peaks(path, buckets)?;
            std::hint::black_box(&peaks);
            peaks_time = peaks_time.min(t.elapsed());
        }
        let codec = match timing.codec {
            Codec::Flac => "FLAC",
            Codec::Opus => "Opus",
            Codec::Mp3 => "MP3",
            Codec::Other => "other",
        };
        println!(
            "{:>5}  {:>7.1} s  {:>5.1} ms  {:>7.1} ms  {:>7.0} x  {:>7.1} ms  {}",
            codec,
            timing.audio_seconds(),
            timing.open.as_secs_f64() * 1e3,
            timing.decode.as_secs_f64() * 1e3,
            timing.realtime_factor(),
            peaks_time.as_secs_f64() * 1e3,
            file_name(path),
        );
        let total = totals.entry(codec).or_default();
        total.files += 1;
        total.audio += timing.audio_seconds();
        total.decode += timing.decode.as_secs_f64();
        total.peaks += peaks_time.as_secs_f64();
    }
    println!();
    for (codec, t) in &totals {
        println!(
            "{codec}: {} files, {:.0} s of audio, decode {:.0}x real time on one thread, {buckets} peak buckets take {:.1} ms per minute of audio",
            t.files,
            t.audio,
            t.audio / t.decode,
            t.peaks * 1e3 / (t.audio / 60.0),
        );
    }
    Ok(true)
}
