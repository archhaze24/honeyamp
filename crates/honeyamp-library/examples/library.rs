//! A command line look at a music library through `honeyamp-library`.
//!
//! ```text
//! cargo run --release -p honeyamp-library --example library -- scan ~/Music/library
//! cargo run --release -p honeyamp-library --example library -- open
//! ```
//!
//! Commands:
//!
//! - `scan <folder>...`: forget the cache and scan the folders from scratch, with timings.
//! - `open`: load the library from the cache, as a player does at startup, then bring it
//!   up to date and load the lyrics; with timings.
//! - `stats`: what the cached library holds, with a count of tag notes by kind.
//! - `problems`: every file and folder the library could not use.
//! - `covers`: make the thumbnails of all covers and store their colours.
//!
//! Options, before the command: `--cache <folder>` (default: `honeyamp-library-example`
//! in the user's cache folder, or `$HONEYAMP_CACHE_DIR`), `--threads <n>`.
//!
//! The music folders are only read. Everything the example writes goes to the cache
//! folder, which can be deleted at any time.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use honeyamp_library::covers::{CoverCache, CoverEvent, CoverOptions, CoverPool, CoverRequest, CoverSource};
use honeyamp_library::{
    AlbumId, AlbumKind, Codec, CoverKey, Library, LibraryStore, LyricsStore, Rgb, ScanOptions, ScanOutcome,
    ScanProgress, StableKey,
};

const USAGE: &str = "usage: library [--cache <folder>] [--threads <n>] <command>

commands:
  scan <folder>...   forget the cache and scan the folders from scratch
  open               load from the cache, bring it up to date, load the lyrics
  stats              what the cached library holds
  problems           what the library could not use
  covers             make all thumbnails and store the cover colours";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn default_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("HONEYAMP_CACHE_DIR") {
        return Some(PathBuf::from(dir));
    }
    let base = match std::env::var_os("XDG_CACHE_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => {
            let home = PathBuf::from(std::env::var_os("HOME")?);
            if cfg!(target_os = "macos") { home.join("Library/Caches") } else { home.join(".cache") }
        }
    };
    Some(base.join("honeyamp-library-example"))
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1).peekable();
    let mut cache_dir = default_cache_dir();
    let mut options = ScanOptions::default();
    while let Some(option) = args.next_if(|arg| arg.starts_with("--")) {
        let mut value = || args.next().ok_or_else(|| format!("{option} needs a value\n\n{USAGE}"));
        match option.as_str() {
            "--cache" => cache_dir = Some(PathBuf::from(value()?)),
            "--threads" => {
                options.threads = Some(value()?.parse().map_err(|_| "--threads needs a number".to_string())?);
            }
            "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => return Err(format!("unknown option {option}\n\n{USAGE}")),
        }
    }
    let cache_dir = cache_dir.ok_or("cannot tell where the cache folder is: pass --cache <folder>")?;
    let command = args.next().ok_or(USAGE)?;
    let rest: Vec<PathBuf> = args.map(PathBuf::from).collect();

    match command.as_str() {
        "scan" if !rest.is_empty() => scan(cache_dir, rest, &options),
        "open" if rest.is_empty() => open(cache_dir, &options),
        "stats" if rest.is_empty() => stats(cache_dir),
        "problems" if rest.is_empty() => problems(cache_dir, &options),
        "covers" if rest.is_empty() => covers(cache_dir),
        _ => Err(USAGE.to_string()),
    }
}

fn ms(duration: Duration) -> String {
    format!("{:.1} ms", duration.as_secs_f64() * 1000.0)
}

fn show_progress(progress: ScanProgress) {
    match progress {
        ScanProgress::Walking { dirs, files } => eprint!("\rwalking: {dirs} folders, {files} files   "),
        ScanProgress::Reading { done, total } => eprint!("\rreading tags: {done} of {total}        "),
        ScanProgress::Saving => eprint!("\rsaving                                  "),
    }
}

fn print_outcome(outcome: &ScanOutcome) {
    let stats = &outcome.stats;
    eprint!("\r                                              \r");
    println!(
        "rescan: {} in total; {} folders, {} audio files found, {} read, {} gone{}",
        ms(stats.total_time),
        stats.dirs_walked,
        stats.files_found,
        stats.files_read,
        stats.files_removed,
        if stats.unchanged { "; nothing changed" } else { "" }
    );
    println!(
        "  walk {}, compare {}, load database {}, read tags {}, write database {}, build model {}, write snapshot {}",
        ms(stats.walk_time),
        ms(stats.compare_time),
        ms(stats.load_time),
        ms(stats.read_time),
        ms(stats.store_time),
        ms(stats.build_time),
        ms(stats.snapshot_time)
    );
    let changes = &outcome.changes;
    println!(
        "  albums: {} added, {} changed, {} removed; tracks: {} added, {} changed, {} removed",
        changes.albums_added.len(),
        changes.albums_changed.len(),
        changes.albums_removed.len(),
        changes.tracks_added.len(),
        changes.tracks_changed.len(),
        changes.tracks_removed.len()
    );
    if !outcome.incomplete_albums.is_empty() {
        println!("  {} incomplete albums skipped", outcome.incomplete_albums.len());
    }
    if !outcome.problems.is_empty() {
        println!("  {} problems (see the `problems` command)", outcome.problems.len());
    }
    for error in &outcome.cache_errors {
        println!("  cache: {error}");
    }
}

fn open_store(cache_dir: PathBuf) -> Result<LibraryStore, String> {
    let (store, report) = LibraryStore::open(cache_dir).map_err(|error| error.to_string())?;
    println!("open: {} from {:?}; {} tracks", ms(report.elapsed), report.source, store.library().tracks.len());
    for note in &report.notes {
        println!("  {note}");
    }
    Ok(store)
}

fn scan(cache_dir: PathBuf, roots: Vec<PathBuf>, options: &ScanOptions) -> Result<(), String> {
    // A first scan: whatever the cache holds is forgotten. Only the library's own files
    // are removed; cover thumbnails stay, they are keyed by the covers themselves.
    for name in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm", "library.snapshot", "lyrics.snapshot"] {
        let _ = std::fs::remove_file(cache_dir.join(name));
    }
    let (mut store, _) = LibraryStore::open(cache_dir.clone()).map_err(|error| error.to_string())?;
    store.set_roots(roots).map_err(|error| error.to_string())?;
    let outcome = store.rescan(options, &show_progress);
    print_outcome(&outcome);
    let read_seconds = outcome.stats.read_time.as_secs_f64();
    if read_seconds > 0.0 {
        println!("  {:.0} files per second while reading tags", outcome.stats.files_read as f64 / read_seconds);
    }
    print_lyrics(&outcome.library, &cache_dir);
    println!("cache: {}", cache_dir.display());
    Ok(())
}

fn print_lyrics(library: &Library, cache_dir: &std::path::Path) -> LyricsStore {
    let (lyrics, report) = LyricsStore::load(library, cache_dir);
    println!(
        "lyrics: {}; {} tracks, {} lines, {} kB of text; {} files parsed, {} from the snapshot, {} unsynced, {} unusable",
        ms(report.elapsed),
        report.tracks,
        report.lines,
        lyrics.text_len() / 1024,
        report.parsed,
        report.reused,
        report.unsynced,
        report.problems.len()
    );
    for note in &report.notes {
        println!("  {note}");
    }
    lyrics
}

fn open(cache_dir: PathBuf, options: &ScanOptions) -> Result<(), String> {
    let mut store = open_store(cache_dir.clone())?;
    if store.roots().is_empty() {
        return Err("the cache holds no library yet: run `scan <folder>...` first".to_string());
    }
    let outcome = store.rescan(options, &show_progress);
    print_outcome(&outcome);
    print_lyrics(&outcome.library, &cache_dir);
    Ok(())
}

fn percent(part: usize, whole: usize) -> String {
    if whole == 0 { "-".to_string() } else { format!("{:.1}%", part as f64 * 100.0 / whole as f64) }
}

fn stats(cache_dir: PathBuf) -> Result<(), String> {
    let store = open_store(cache_dir.clone())?;
    let library = store.library();
    for root in &library.roots {
        println!("root: {}", root.display());
    }
    let (tracks, albums) = (&library.tracks, &library.albums);
    println!(
        "{} artists, {} albums, {} tracks, {} genres",
        library.artists.len(),
        albums.len(),
        tracks.len(),
        library.genres.len()
    );

    let mut by_codec: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
    for track in tracks {
        let entry = by_codec.entry(track.audio.codec.name()).or_default();
        entry.0 += 1;
        entry.1 += track.stamp.size;
    }
    for (codec, (count, bytes)) in &by_codec {
        println!("  {codec}: {count} tracks, {:.1} GB", *bytes as f64 / 1e9);
    }
    let hours = albums.iter().map(|album| album.duration_ms).sum::<u64>() as f64 / 3_600_000.0;
    println!("  {hours:.0} hours of music");

    let count = |test: &dyn Fn(&honeyamp_library::Track) -> bool| tracks.iter().filter(|track| test(track)).count();
    let total = tracks.len();
    let with_lyrics = count(&|track| track.lyrics.is_some());
    println!("tracks with an .lrc file: {with_lyrics} ({})", percent(with_lyrics, total));
    let mbid_keys = count(&|track| matches!(track.key.0, StableKey::Mbid(_)));
    println!("tracks keyed by MusicBrainz release-track ID: {mbid_keys} ({})", percent(mbid_keys, total));
    let distinct: HashSet<_> = tracks.iter().map(|track| track.key).collect();
    println!("tracks sharing their key with another track: {}", total - distinct.len());
    let no_gain = count(&|track| !track.loudness.has_gain());
    let r128 = count(&|track| track.loudness.r128_track_gain_q8.is_some());
    let replaygain = count(&|track| track.loudness.replaygain_track_gain_db.is_some());
    let header_gain = count(&|track| track.loudness.opus_header_gain_q8.is_some_and(|gain| gain != 0));
    println!(
        "loudness: {r128} with R128 gain, {replaygain} with ReplayGain, {no_gain} without any, {header_gain} with a non-zero Opus header gain"
    );
    let opus = count(&|track| track.audio.codec == Codec::Opus);
    println!("  (Opus tracks: {opus})");

    let albums_total = albums.len();
    let with_cover = albums.iter().filter(|album| album.cover.is_some()).count();
    let embedded = albums.iter().filter(|album| album.cover.as_ref().is_some_and(|cover| cover.embedded)).count();
    let with_colour =
        albums.iter().filter(|album| album.cover.as_ref().is_some_and(|cover| cover.colour.is_some())).count();
    println!(
        "albums with a cover: {with_cover} ({}), {embedded} of them embedded; with a stored colour: {with_colour}",
        percent(with_cover, albums_total)
    );
    let album_mbids = albums.iter().filter(|album| album.mbid.is_some()).count();
    println!("albums with a MusicBrainz release ID: {album_mbids} ({})", percent(album_mbids, albums_total));
    println!("multi-disc albums: {}", albums.iter().filter(|album| album.disc_count > 1).count());
    println!(
        "groups of non-album tracks: {}",
        albums.iter().filter(|album| album.kind == AlbumKind::NonAlbumTracks).count()
    );
    println!("albums without a year: {}", albums.iter().filter(|album| album.year.is_none()).count());
    // Tag notes by kind: the name of the variant, without its fields.
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    for (_, notes) in library.albums_with_notes() {
        for note in notes {
            let debug = format!("{note:?}");
            let kind = debug.split([' ', '{', '(']).next().unwrap_or_default().to_string();
            *by_kind.entry(kind).or_default() += 1;
        }
    }
    println!("albums with tag notes: {}", library.albums_with_notes().count());
    for (kind, count) in &by_kind {
        println!("  {kind}: {count}");
    }
    let artist_mbids = library.artists.iter().filter(|artist| artist.mbid.is_some()).count();
    let spellings = library.artists.iter().filter(|artist| !artist.other_names.is_empty()).count();
    println!(
        "artists with a MusicBrainz ID: {artist_mbids} ({}); credited under several spellings: {spellings}",
        percent(artist_mbids, library.artists.len())
    );
    println!("unreadable audio files: {}", library.unreadable.len());

    for name in ["library.snapshot", "library.sqlite", "lyrics.snapshot"] {
        if let Ok(metadata) = std::fs::metadata(cache_dir.join(name)) {
            println!("{name}: {:.1} MB", metadata.len() as f64 / 1e6);
        }
    }
    Ok(())
}

fn problems(cache_dir: PathBuf, options: &ScanOptions) -> Result<(), String> {
    let mut store = open_store(cache_dir.clone())?;
    let outcome = store.rescan(options, &|_| {});
    let (_, lyrics) = LyricsStore::load(&outcome.library, &cache_dir);
    for folder in &outcome.incomplete_albums {
        println!("{}: skipped, the album is marked as incomplete", folder.display());
    }
    for problem in outcome.problems.iter().chain(&lyrics.problems) {
        println!("{problem}");
    }
    println!(
        "{} problems, {} incomplete albums, {} lyrics files without timed lines",
        outcome.problems.len() + lyrics.problems.len(),
        outcome.incomplete_albums.len(),
        lyrics.unsynced
    );
    Ok(())
}

fn covers(cache_dir: PathBuf) -> Result<(), String> {
    let mut store = open_store(cache_dir.clone())?;
    let library = store.library().clone();
    let sources: Vec<(CoverSource, bool)> = (0..library.albums.len())
        .filter_map(|position| {
            let album = AlbumId(u32::try_from(position).ok()?);
            let has_colour = library.album(album)?.cover.as_ref()?.colour.is_some();
            Some((CoverSource::of_album(&library, album)?, has_colour))
        })
        .collect();
    let unique: HashSet<CoverKey> = sources.iter().map(|(source, _)| source.key).collect();
    let requests: Vec<CoverRequest> = sources
        .into_iter()
        .map(|(source, has_colour)| CoverRequest::Prepare { source, need_colour: !has_colour })
        .collect();
    let expected = requests.len();

    let cache = CoverCache::new(CoverOptions::new(cache_dir.join("covers")));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    let (sender, receiver) = mpsc::channel();
    let sender = std::sync::Mutex::new(sender);
    let pool = CoverPool::new(cache.clone(), workers, move |event| {
        if let Ok(sender) = sender.lock() {
            let _ = sender.send(event);
        }
    })
    .map_err(|error| error.to_string())?;

    let started = Instant::now();
    pool.enqueue(requests);
    let (mut generated, mut failed) = (0, 0);
    let mut colours: Vec<(CoverKey, Rgb)> = Vec::new();
    for done in 1..=expected {
        match receiver.recv().map_err(|error| error.to_string())? {
            CoverEvent::Prepared { key, prepared } => {
                generated += usize::from(prepared.generated);
                colours.extend(prepared.colour.map(|colour| (key, colour)));
            }
            CoverEvent::Failed { reason, .. } => {
                failed += 1;
                eprintln!("\r{reason}");
            }
            CoverEvent::Image { .. } => {}
        }
        eprint!("\rcovers: {done} of {expected}   ");
    }
    eprintln!();
    let elapsed = started.elapsed();
    store.set_cover_colours(&colours).map_err(|error| error.to_string())?;
    store.flush().map_err(|error| error.to_string())?;
    let removed = cache.prune(&unique).map_err(|error| error.to_string())?;
    println!(
        "covers: {expected} in {:.2} s on {workers} threads; {generated} made, {} already cached, {failed} failed; {} colours stored; {removed} stale files removed",
        elapsed.as_secs_f64(),
        expected - generated - failed,
        colours.len()
    );
    println!("thumbnails: {}", cache.options().cache_dir.display());
    Ok(())
}
