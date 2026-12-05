//! Library spike: scan, cache and search measurements on a real music library.
//!
//! Throwaway code. See README.md for the commands.

mod bench;
mod cache;
mod fold;
mod lrc;
mod model;
mod scan;
mod search;
mod synth;
mod tags;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use model::{Library, LyricsStore};
use scan::{ReadOptions, ScanResult};
use search::{LyricIndex, NameIndex, SearchIndex};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const USAGE: &str = "\
library-spike: scan, cache and search measurements for honeyamp

USAGE:
    library-spike scan  <root> [--repeat N] [--no-properties] [--no-lyrics] [--pictures]
    library-spike tags  <root> [--examples N] [--pictures]
    library-spike lrc   <root> [--examples N]
    library-spike cache <root> [--tracks N] [--runs N]
    library-spike load  [--synthetic]
    library-spike query <root> <text> [--tracks N] [--limit N] [--min-quality PERCENT]
    library-spike bench <root> [--tracks N] [--rounds N]

    scan   walk the tree, read tags in parallel, print counts, timings and memory
    tags   report every tag key, multi-valued tags, ID coverage and layout deviations
    lrc    parse every .lrc file and report format variants and failures
    cache  write the model to SQLite and to a postcard snapshot, time loading it back,
           also for a synthetic library of N tracks (default 100000)
    load   load the cache files written by `cache` once (for cold-start timing)
    query  search names and lyrics, print the top results per section with timings
    bench  simulate typing queries character by character, print latency percentiles
           for the real library and for a synthetic one of N tracks (default 100000)

Cache files go to $XDG_CACHE_HOME/honeyamp-spike (default ~/.cache/honeyamp-spike).
Nothing is ever written below <root>.";

struct Args {
    positional: Vec<String>,
    options: BTreeMap<String, String>,
}

impl Args {
    fn parse(raw: impl Iterator<Item = String>) -> Args {
        const FLAGS: [&str; 4] = ["--no-properties", "--no-lyrics", "--pictures", "--synthetic"];
        let mut args = Args { positional: Vec::new(), options: BTreeMap::new() };
        let mut raw = raw.peekable();
        while let Some(arg) = raw.next() {
            if FLAGS.contains(&arg.as_str()) {
                args.options.insert(arg, String::new());
            } else if arg.starts_with("--") && arg.len() > 2 {
                let value = raw.next().unwrap_or_default();
                args.options.insert(arg, value);
            } else {
                args.positional.push(arg);
            }
        }
        args
    }

    fn flag(&self, name: &str) -> bool {
        self.options.contains_key(name)
    }

    fn number(&self, name: &str, default: usize) -> Result<usize> {
        match self.options.get(name) {
            Some(v) => v.parse().map_err(|_| format!("{name} needs a number, got {v:?}").into()),
            None => Ok(default),
        }
    }

    fn root(&self) -> Result<PathBuf> {
        let root = self.positional.first().ok_or("missing <root>")?;
        let path = PathBuf::from(root);
        if !path.is_dir() {
            return Err(format!("{root} is not a directory").into());
        }
        Ok(path)
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn mib(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Resident set size of this process in bytes (Linux only).
fn rss_bytes() -> Option<usize> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: usize = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}

/// One-minute load average (Linux only): other work on the machine distorts the timings.
fn load_average() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string())
}

fn cache_dir() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?).join(".cache"),
    };
    let dir = base.join("honeyamp-spike");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn print_scan(scan: &ScanResult, label: &str) {
    let walk = &scan.walk;
    let lib = &scan.library;
    let audio = walk.audio_count();
    let mut by_format: BTreeMap<&str, usize> = BTreeMap::new();
    for f in &scan.files {
        *by_format.entry(f.entry.format.name()).or_insert(0) += 1;
    }
    let unreadable = scan.unreadable().count();
    let core = scan.walk_time + scan.tags_time + scan.build_time;
    println!("-- {label} --");
    println!(
        "files: {} in {} directories, by extension {:?}",
        walk.file_count(),
        walk.dir_count,
        walk.count_by_extension()
    );
    println!("audio files: {audio} {by_format:?}, unreadable: {unreadable}");
    println!(
        "skipped: {} hidden entries, {} sync-conflict/temporary files, {} folders with {}",
        walk.hidden_skipped,
        walk.sync_conflicts_skipped,
        walk.incomplete_dirs.len(),
        scan::INCOMPLETE_MARKER
    );
    println!(
        "time: walk {:.1} ms + tags {:.1} ms + model {:.1} ms = {:.1} ms ({:.0} tracks/s on {} threads); lyrics {:.1} ms",
        ms(scan.walk_time),
        ms(scan.tags_time),
        ms(scan.build_time),
        ms(core),
        audio as f64 / core.as_secs_f64().max(1e-9),
        rayon::current_num_threads(),
        ms(scan.lyrics_time),
    );
    let bytes = lib.approx_bytes();
    println!(
        "model: {} artists, {} albums, {} tracks, {} genres; about {:.2} MiB ({:.0} bytes per track)",
        lib.artists.len(),
        lib.albums.len(),
        lib.tracks.len(),
        lib.genres.len(),
        mib(bytes),
        bytes as f64 / lib.tracks.len().max(1) as f64
    );
    let store = &scan.lyrics.store;
    println!(
        "lyrics: {} files read ({:.2} MiB), {} tracks with lyrics, {} lines, {:.2} MiB of text, about {:.2} MiB in memory; {} failed",
        scan.lyrics.parsed.len() + scan.lyrics.failed.len(),
        mib(scan.lyrics.bytes_read as usize),
        store.tracks.len(),
        store.line_count(),
        mib(store.text_bytes()),
        mib(store.approx_bytes()),
        scan.lyrics.failed.len()
    );
}

fn cmd_scan(args: &Args) -> Result<()> {
    let root = args.root()?;
    let opts = ReadOptions { properties: !args.flag("--no-properties"), pictures: args.flag("--pictures") };
    let repeat = args.number("--repeat", 1)?.max(1);
    println!("root: {}", root.display());
    println!(
        "options: properties {}, embedded pictures {}",
        if opts.properties { "read" } else { "skipped" },
        if opts.pictures { "decoded" } else { "skipped" }
    );
    let rss_before = rss_bytes();
    let mut last = None;
    for run in 1..=repeat {
        // Release the previous run before the next one, so memory figures stay honest.
        drop(last.take());
        let scan = scan::scan(&root, opts, !args.flag("--no-lyrics"));
        print_scan(&scan, &format!("run {run} of {repeat}"));
        last = Some(scan);
    }
    if let (Some(before), Some(after)) = (rss_before, rss_bytes()) {
        println!(
            "process RSS: {:.1} MiB before, {:.1} MiB now (includes raw tags kept for reports)",
            mib(before),
            mib(after)
        );
    }
    if let Some(scan) = &last {
        for (path, err) in scan.unreadable().take(10) {
            println!("unreadable: {path}: {err}");
        }
    }
    Ok(())
}

fn cmd_tags(args: &Args) -> Result<()> {
    let root = args.root()?;
    let opts = ReadOptions { properties: true, pictures: args.flag("--pictures") };
    let scan = scan::scan(&root, opts, true);
    print_scan(&scan, "scan");
    if !opts.pictures {
        println!("note: embedded pictures were not decoded; pass --pictures to count them");
    }
    tags::report(&scan, args.number("--examples", 8)?);
    Ok(())
}

fn cmd_lrc(args: &Args) -> Result<()> {
    let root = args.root()?;
    let examples = args.number("--examples", 8)?;
    let scan = scan::scan(&root, ReadOptions::default(), true);
    let lyrics = &scan.lyrics;
    let files = lyrics.parsed.len() + lyrics.failed.len();
    println!(
        ".lrc files: {files}; read and parsed in {:.1} ms; with timed lines: {}",
        ms(scan.lyrics_time),
        lyrics.parsed.iter().filter(|p| p.3 > 0).count()
    );

    let mut counts: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
    let mut bump = |name: &'static str, n: u32| {
        if n > 0 {
            let e = counts.entry(name).or_insert((0, 0));
            e.0 += 1;
            e.1 += u64::from(n);
        }
    };
    let mut meta_keys: BTreeMap<String, usize> = BTreeMap::new();
    let mut offsets: BTreeMap<String, usize> = BTreeMap::new();
    let mut mixed_precision = 0;
    let mut line_counts: Vec<usize> = Vec::new();
    for (_, stats, meta, lines) in &lyrics.parsed {
        bump("timestamps [mm:ss.xx]", stats.ts_centis);
        bump("timestamps [mm:ss.xxx]", stats.ts_millis);
        bump("timestamps [mm:ss]", stats.ts_plain);
        bump("timestamps [mm:ss.x]", stats.ts_tenths);
        bump("timestamps with : or , before the fraction", stats.ts_odd_separator);
        bump("lines with several timestamps", stats.multi_ts_lines);
        bump("word-level <mm:ss.xx> marks", stats.word_marks);
        bump("timed lines with empty text", stats.empty_timed_lines);
        bump("untimed non-empty lines (ignored)", stats.untimed_lines);
        bump("byte order mark", u32::from(stats.bom));
        bump("CRLF line endings", u32::from(stats.crlf));
        bump("timestamps out of order", u32::from(stats.unsorted));
        bump("[offset:] tag", u32::from(stats.has_offset));
        bump("metadata tags", meta.len() as u32);
        let kinds = [stats.ts_centis, stats.ts_millis, stats.ts_plain, stats.ts_tenths];
        if kinds.iter().filter(|&&k| k > 0).count() > 1 {
            mixed_precision += 1;
        }
        for (key, value) in meta {
            *meta_keys.entry(key.clone()).or_insert(0) += 1;
            if key == "offset" {
                *offsets.entry(value.clone()).or_insert(0) += 1;
            }
        }
        line_counts.push(*lines);
    }
    println!("{:<46} {:>7} {:>10}", "variant", "files", "occurrences");
    for (name, (files, total)) in &counts {
        println!("{name:<46} {files:>7} {total:>10}");
    }
    println!("files mixing timestamp precisions: {mixed_precision}");
    println!("metadata keys (key -> files): {meta_keys:?}");
    println!("offset values (value -> files): {offsets:?}");
    line_counts.sort_unstable();
    println!(
        "timed lines per file: median {}, max {}",
        line_counts.get(line_counts.len() / 2).copied().unwrap_or(0),
        line_counts.last().copied().unwrap_or(0)
    );

    let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, why) in &lyrics.failed {
        *reasons.entry(why.as_str()).or_insert(0) += 1;
    }
    println!("files that failed: {} {:?}", lyrics.failed.len(), reasons);
    for (path, why) in lyrics.failed.iter().take(examples) {
        println!("    {path}: {why}");
    }
    println!(".lrc files without a track of the same name: {}", lyrics.orphans.len());
    for path in lyrics.orphans.iter().take(examples) {
        println!("    {path}");
    }
    Ok(())
}

/// Runs `f` `runs` times and returns the fastest and the median time.
fn time_runs<T>(runs: usize, mut f: impl FnMut() -> Result<T>) -> Result<(Duration, Duration)> {
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs.max(1) {
        let t = Instant::now();
        let value = f()?;
        times.push(t.elapsed());
        drop(value);
    }
    times.sort();
    Ok((times[0], times[times.len() / 2]))
}

struct CacheFiles {
    sqlite: PathBuf,
    library: PathBuf,
    lyrics: PathBuf,
}

fn cache_files(prefix: &str) -> Result<CacheFiles> {
    let dir = cache_dir()?;
    Ok(CacheFiles {
        sqlite: dir.join(format!("{prefix}.sqlite")),
        library: dir.join(format!("{prefix}.library.postcard")),
        lyrics: dir.join(format!("{prefix}.lyrics.postcard")),
    })
}

fn file_mib(path: &Path) -> f64 {
    mib(std::fs::metadata(path).map_or(0, |m| m.len() as usize))
}

fn measure_cache(prefix: &str, lib: &Library, lyrics: &LyricsStore, runs: usize) -> Result<()> {
    let files = cache_files(prefix)?;
    println!();
    println!(
        "== {prefix}: {} tracks, {} albums, {} artists; {} tracks with lyrics, {} lines ==",
        lib.tracks.len(),
        lib.albums.len(),
        lib.artists.len(),
        lyrics.tracks.len(),
        lyrics.line_count()
    );
    println!("model in memory: about {:.1} MiB", mib(lib.approx_bytes()));

    let t = Instant::now();
    cache::save_sqlite(&files.sqlite, lib, lyrics)?;
    println!(
        "write SQLite (tables + lyrics + snapshot blobs): {:.1} ms, {:.1} MiB",
        ms(t.elapsed()),
        file_mib(&files.sqlite)
    );
    let t = Instant::now();
    cache::save_postcard(&files.library, lib)?;
    println!("write postcard library: {:.1} ms, {:.1} MiB", ms(t.elapsed()), file_mib(&files.library));
    let t = Instant::now();
    cache::save_postcard(&files.lyrics, lyrics)?;
    println!("write postcard lyrics: {:.1} ms, {:.1} MiB", ms(t.elapsed()), file_mib(&files.lyrics));

    if cache::load_sqlite(&files.sqlite)? != *lib
        || cache::load_postcard::<Library>(&files.library)? != *lib
        || cache::load_sqlite_snapshot(&files.sqlite)? != *lib
        || cache::load_postcard::<LyricsStore>(&files.lyrics)? != *lyrics
        || cache::load_sqlite_lyrics(&files.sqlite)? != *lyrics
    {
        return Err("a cache did not load back what was written".into());
    }
    println!("round trip: every format loads back the identical model");

    println!("warm load, {runs} runs each (fastest / median):");
    let report = |label: &str, (best, median): (Duration, Duration)| {
        println!("    {label:<44} {:>8.2} ms / {:>8.2} ms", ms(best), ms(median));
    };
    report("library from SQLite tables", time_runs(runs, || cache::load_sqlite(&files.sqlite))?);
    report("library from postcard blob inside SQLite", time_runs(runs, || cache::load_sqlite_snapshot(&files.sqlite))?);
    report("library from postcard file", time_runs(runs, || cache::load_postcard::<Library>(&files.library))?);
    report("lyrics from SQLite (one blob per track)", time_runs(runs, || cache::load_sqlite_lyrics(&files.sqlite))?);
    report("lyrics from postcard file", time_runs(runs, || cache::load_postcard::<LyricsStore>(&files.lyrics))?);
    report("build name index (fold + nucleo haystacks)", time_runs(runs.min(5), || Ok(NameIndex::build(lib)))?);
    report("build lyric index (fold into one buffer)", time_runs(runs.min(3), || Ok(LyricIndex::build(lyrics)))?);
    let names = NameIndex::build(lib);
    let lyric_index = LyricIndex::build(lyrics);
    println!(
        "index memory: names about {:.1} MiB; lyrics about {:.1} MiB ({} distinct lines, {:.1} MiB folded text)",
        mib(names.heap_bytes()),
        mib(lyric_index.heap_bytes()),
        lyric_index.line_count(),
        mib(lyric_index.buffer_bytes())
    );
    Ok(())
}

fn cmd_cache(args: &Args) -> Result<()> {
    let root = args.root()?;
    let target = args.number("--tracks", 100_000)?;
    let runs = args.number("--runs", 9)?.max(1);
    let scan = scan::scan(&root, ReadOptions::default(), true);
    print_scan(&scan, "scan");
    measure_cache("real", &scan.library, &scan.lyrics.store, runs)?;
    let t = Instant::now();
    let (lib, lyrics) = synth::multiply(&scan.library, &scan.lyrics.store, target);
    println!();
    println!("synthetic library generated in {:.0} ms", ms(t.elapsed()));
    measure_cache("synthetic", &lib, &lyrics, runs)?;
    println!();
    println!("cache files are in {}", cache_dir()?.display());
    Ok(())
}

fn cmd_load(args: &Args, started: Instant) -> Result<()> {
    let prefix = if args.flag("--synthetic") { "synthetic" } else { "real" };
    let files = cache_files(prefix)?;
    if !files.sqlite.exists() || !files.library.exists() {
        return Err(format!("no {prefix} cache files; run `library-spike cache <root>` first").into());
    }
    println!("process start to first load: {:.2} ms", ms(started.elapsed()));
    let t = Instant::now();
    let lib: Library = cache::load_postcard(&files.library)?;
    println!(
        "library from postcard file: {:.2} ms ({} tracks, {:.1} MiB file)",
        ms(t.elapsed()),
        lib.tracks.len(),
        file_mib(&files.library)
    );
    let t = Instant::now();
    let from_tables = cache::load_sqlite(&files.sqlite)?;
    println!(
        "library from SQLite tables: {:.2} ms ({} tracks, {:.1} MiB file)",
        ms(t.elapsed()),
        from_tables.tracks.len(),
        file_mib(&files.sqlite)
    );
    let t = Instant::now();
    let names = NameIndex::build(&lib);
    println!(
        "build name index: {:.2} ms ({} names)",
        ms(t.elapsed()),
        names.albums.len() + names.artists.len() + names.tracks.len()
    );
    let t = Instant::now();
    let lyrics: LyricsStore = cache::load_postcard(&files.lyrics)?;
    let loaded = t.elapsed();
    let t = Instant::now();
    let index = LyricIndex::build(&lyrics);
    println!(
        "lyrics from postcard file: {:.2} ms; build lyric index: {:.2} ms ({} lines)",
        ms(loaded),
        ms(t.elapsed()),
        index.line_count()
    );
    Ok(())
}

fn format_time(ms: u32) -> String {
    format!("{:02}:{:02}.{:02}", ms / 60_000, ms / 1000 % 60, ms % 1000 / 10)
}

fn build_index(lib: &Library, lyrics: &LyricsStore) -> SearchIndex {
    let t = Instant::now();
    let names = NameIndex::build(lib);
    let names_time = t.elapsed();
    let t = Instant::now();
    let lyric_index = LyricIndex::build(lyrics);
    println!(
        "index: {} albums, {} artists, {} tracks built in {:.1} ms; {} lyric lines ({:.1} MiB folded) built in {:.1} ms",
        names.albums.len(),
        names.artists.len(),
        names.tracks.len(),
        ms(names_time),
        lyric_index.line_count(),
        mib(lyric_index.buffer_bytes()),
        ms(t.elapsed())
    );
    SearchIndex { names, lyrics: lyric_index }
}

fn cmd_query(args: &Args) -> Result<()> {
    let root = args.root()?;
    let text = args.positional.get(1).ok_or("missing <text>")?;
    let limit = args.number("--limit", 8)?.max(1);
    let target = args.number("--tracks", 0)?;
    let scan = scan::scan(&root, ReadOptions::default(), true);
    let (lib, lyrics) = if target > scan.library.tracks.len() {
        synth::multiply(&scan.library, &scan.lyrics.store, target)
    } else {
        (scan.library, scan.lyrics.store)
    };
    println!("library: {} tracks, {} albums, {} artists", lib.tracks.len(), lib.albums.len(), lib.artists.len());
    let index = build_index(&lib, &lyrics);

    let mut query = search::Query::new(text);
    query.min_quality = args.number("--min-quality", search::MIN_QUALITY as usize)? as u32;
    let mut out = index.search_query(&query, limit);
    let mut names_times = Vec::new();
    let mut lyrics_times = Vec::new();
    for _ in 0..9 {
        out = index.search_query(&query, limit);
        names_times.push(out.names_time);
        lyrics_times.push(out.lyrics_time);
    }
    names_times.sort();
    lyrics_times.sort();
    println!();
    println!(
        "query {text:?} searched as {:?}; name matches below {}% quality dropped",
        query.variants, query.min_quality
    );
    println!(
        "names: {:.3} ms, lyrics: {:.3} ms (median of 9, {} threads)",
        ms(names_times[names_times.len() / 2]),
        ms(lyrics_times[lyrics_times.len() / 2]),
        rayon::current_num_threads()
    );

    println!();
    println!("albums ({} matched)", out.names.albums.total);
    for hit in &out.names.albums.top {
        let a = &lib.albums[hit.index as usize];
        println!(
            "  {:>5} {:>3}%  {} — {} ({})",
            hit.score,
            hit.quality,
            a.title,
            a.album_artist,
            a.date.as_deref().unwrap_or("?")
        );
    }
    println!("artists ({} matched)", out.names.artists.total);
    for hit in &out.names.artists.top {
        let a = &lib.artists[hit.index as usize];
        println!(
            "  {:>5} {:>3}%  {} ({} albums, {} tracks)",
            hit.score, hit.quality, a.name, a.album_count, a.track_count
        );
    }
    println!("tracks ({} matched)", out.names.tracks.total);
    for hit in &out.names.tracks.top {
        let t = &lib.tracks[hit.index as usize];
        let a = &lib.albums[t.album as usize];
        println!("  {:>5} {:>3}%  {} — {} [{}]", hit.score, hit.quality, t.title, t.artist, a.title);
    }
    println!(
        "lyric lines ({} matched, {} layout variants skipped by the letter-pair filter)",
        out.lyrics.total, out.lyrics.variants_skipped
    );
    for hit in &out.lyrics.top {
        let t = &lib.tracks[hit.track as usize];
        let line = &lyrics.tracks[hit.lyrics_index as usize].lines[hit.line_index as usize];
        println!("  [{}] {} — {}: {}", format_time(hit.time_ms), t.artist, t.title, line.text);
    }
    Ok(())
}

fn bench_library(label: &str, lib: &Library, lyrics: &LyricsStore, rounds: usize) -> Result<()> {
    println!();
    println!(
        "== {label}: {} tracks, {} albums, {} artists, {} tracks with lyrics ==",
        lib.tracks.len(),
        lib.albums.len(),
        lib.artists.len(),
        lyrics.tracks.len()
    );
    let mut index = build_index(lib, lyrics);
    let queries = bench::queries(lib, lyrics);
    let keystrokes: usize = queries.iter().map(|q| q.chars().count()).sum();
    println!(
        "{} queries, {keystrokes} keystrokes per round, {rounds} rounds; limit 50 results per section",
        queries.len()
    );

    let all = rayon::current_num_threads();
    let mut thread_counts = vec![all];
    if all > 4 {
        thread_counts.push(4);
    }
    if all > 1 {
        thread_counts.push(1);
    }
    for threads in thread_counts {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build()?;
        index.lyrics.use_bigrams = true;
        let with = pool.install(|| bench::simulate_typing(&index, &queries, rounds, 50, true));
        index.lyrics.use_bigrams = false;
        let without = pool.install(|| bench::simulate_typing(&index, &queries, rounds, 50, false));
        index.lyrics.use_bigrams = true;
        println!("-- {threads} thread(s), load average {} --", load_average());
        println!("names   {}", with.names.summary(&queries, bench::NAMES_BUDGET));
        println!("        {}", with.names.by_prefix_length());
        println!("names without the character-mask filter");
        println!("        {}", without.names.summary(&queries, bench::NAMES_BUDGET));
        println!("lyrics  {}", with.lyrics.summary(&queries, bench::LYRICS_BUDGET));
        println!("        {}", with.lyrics.by_prefix_length());
        println!("lyrics without the letter-pair filter");
        println!("        {}", without.lyrics.summary(&queries, bench::LYRICS_BUDGET));
    }
    Ok(())
}

fn cmd_bench(args: &Args) -> Result<()> {
    let root = args.root()?;
    let target = args.number("--tracks", 100_000)?;
    let rounds = args.number("--rounds", 5)?.max(1);
    let scan = scan::scan(&root, ReadOptions::default(), true);
    print_scan(&scan, "scan");
    println!(
        "budgets per keystroke: names {:.0} ms, lyrics {:.0} ms",
        ms(bench::NAMES_BUDGET),
        ms(bench::LYRICS_BUDGET)
    );
    bench_library("real library", &scan.library, &scan.lyrics.store, rounds)?;
    let (lib, lyrics) = synth::multiply(&scan.library, &scan.lyrics.store, target);
    drop(scan);
    bench_library("synthetic library", &lib, &lyrics, rounds)?;
    Ok(())
}

fn run() -> Result<()> {
    let started = Instant::now();
    let mut raw = std::env::args().skip(1);
    let command = raw.next().unwrap_or_default();
    let args = Args::parse(raw);
    match command.as_str() {
        "scan" => cmd_scan(&args),
        "tags" => cmd_tags(&args),
        "lrc" => cmd_lrc(&args),
        "cache" => cmd_cache(&args),
        "load" => cmd_load(&args, started),
        "query" => cmd_query(&args),
        "bench" => cmd_bench(&args),
        "" | "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command {other:?}\n\n{USAGE}").into()),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
