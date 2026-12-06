//! Tries the search on a real music folder, to judge ranking by eye.
//!
//! The folder is read from its layout alone, no tags:
//! `<artist>/<year> - <album>/<disc>-<number>. [<artist> - ]<title>.<ext>`, with a synced
//! `.lrc` file next to a track for its lyrics. Nothing is written.
//!
//! ```sh
//! HONEYAMP_TEST_LIBRARY=~/Music/library cargo run --release --example library_probe -- "quiet water" "qw"
//! ```
//!
//! Without queries on the command line they are read from standard input, one per line.
//! Options: `--threads N` (default: all cores), `--limit N` results per section (default 5).

use std::error::Error;
use std::io::BufRead;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;

use honeyamp_search::{Cancel, Item, Kind, Query, SearchEngine, SearchOptions, TrackLyrics};

struct Album {
    artist: String,
    title: String,
    year: Option<u16>,
}

struct Track {
    album: usize,
    artist: String,
    title: String,
    lyrics: Vec<(u32, String)>,
}

#[derive(Default)]
struct Library {
    artists: Vec<String>,
    albums: Vec<Album>,
    tracks: Vec<Track>,
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> =
        std::fs::read_dir(dir).map(|entries| entries.flatten().map(|entry| entry.path()).collect()).unwrap_or_default();
    entries.retain(|path| !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')));
    entries.sort();
    entries
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Parses `[mm:ss.xx]text` lines; a line may carry several times.
fn parse_lrc(text: &str) -> Vec<(u32, String)> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while let Some(tag) = rest.strip_prefix('[').and_then(|after| after.split_once(']')) {
            let Some((minutes, seconds)) = tag.0.split_once(':') else { break };
            let (Ok(minutes), Ok(seconds)) = (minutes.parse::<u32>(), seconds.replace(':', ".").parse::<f64>()) else {
                break;
            };
            times.push(minutes.saturating_mul(60_000).saturating_add((seconds * 1000.0) as u32));
            rest = tag.1;
        }
        lines.extend(times.into_iter().map(|time| (time, rest.trim().to_string())));
    }
    lines.sort_by_key(|line| line.0);
    lines
}

fn read_library(root: &Path) -> Library {
    let mut library = Library::default();
    for artist_dir in sorted_entries(root).into_iter().filter(|path| path.is_dir()) {
        let artist = name_of(&artist_dir);
        library.artists.push(artist.clone());
        for album_dir in sorted_entries(&artist_dir).into_iter().filter(|path| path.is_dir()) {
            let folder = name_of(&album_dir);
            let (year, title) = match folder.split_once(" - ") {
                Some((year, title)) if year.len() == 4 && year.parse::<u16>().is_ok() => (year.parse().ok(), title),
                _ => (None, folder.as_str()),
            };
            let album = library.albums.len();
            library.albums.push(Album { artist: artist.clone(), title: title.to_string(), year });
            let files: Vec<PathBuf> = sorted_entries(&album_dir)
                .into_iter()
                .filter(|path| {
                    path.extension()
                        .is_some_and(|ext| ["opus", "flac", "mp3"].iter().any(|known| ext.eq_ignore_ascii_case(known)))
                })
                .collect();
            let stems: Vec<String> = files
                .iter()
                .map(|path| {
                    let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
                    // Drop "<disc>-<number>. ".
                    match stem.split_once(". ") {
                        Some((number, rest)) if number.chars().all(|c| c.is_ascii_digit() || c == '-') => {
                            rest.to_string()
                        }
                        _ => stem,
                    }
                })
                .collect();
            // The track artist is in the file name only when the album has several artists.
            let various = stems.len() > 1 && stems.iter().all(|stem| stem.contains(" - "));
            for (path, stem) in files.iter().zip(&stems) {
                let (track_artist, title) = match stem.split_once(" - ") {
                    Some((track_artist, title)) if various => (track_artist.to_string(), title.to_string()),
                    _ => (artist.clone(), stem.clone()),
                };
                let lyrics = std::fs::read_to_string(path.with_extension("lrc"))
                    .map(|text| parse_lrc(&text))
                    .unwrap_or_default();
                library.tracks.push(Track { album, artist: track_artist, title, lyrics });
            }
        }
    }
    library
}

/// Marks the matched ranges with brackets.
fn highlight(text: &str, ranges: &[Range<usize>]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for range in ranges {
        let (Some(before), Some(matched)) = (text.get(at..range.start), text.get(range.clone())) else {
            return format!("{text} (bad range {range:?})");
        };
        out.push_str(before);
        out.push('[');
        out.push_str(matched);
        out.push(']');
        at = range.end;
    }
    out.push_str(&text[at..]);
    out
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = std::env::var_os("HONEYAMP_TEST_LIBRARY").ok_or("set HONEYAMP_TEST_LIBRARY to a music folder")?;
    let mut threads = 0;
    let mut limit = 5;
    let mut queries = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--threads" => threads = args.next().ok_or("--threads needs a number")?.parse()?,
            "--limit" => limit = args.next().ok_or("--limit needs a number")?.parse()?,
            _ => queries.push(arg),
        }
    }

    let started = Instant::now();
    let library = read_library(Path::new(&root));
    let line_count: usize = library.tracks.iter().map(|track| track.lyrics.len()).sum();
    eprintln!(
        "read {} artists, {} albums, {} tracks, {} lyric lines in {:.1?}",
        library.artists.len(),
        library.albums.len(),
        library.tracks.len(),
        line_count,
        started.elapsed()
    );

    let engine = SearchEngine::new(threads)?;
    let mut items: Vec<Item<'_>> = Vec::new();
    for (id, artist) in library.artists.iter().enumerate() {
        items.push(Item::new(Kind::Artist, id as u64, artist));
    }
    for (id, album) in library.albums.iter().enumerate() {
        items.push(Item {
            artist: Some(&album.artist),
            year: album.year,
            ..Item::new(Kind::Album, id as u64, &album.title)
        });
    }
    for (id, track) in library.tracks.iter().enumerate() {
        let album = &library.albums[track.album];
        items.push(Item {
            artist: Some(&track.artist),
            album: Some(&album.title),
            year: album.year,
            ..Item::new(Kind::Track, id as u64, &track.title)
        });
    }
    let lyrics: Vec<TrackLyrics<'_, String>> = library
        .tracks
        .iter()
        .enumerate()
        .map(|(id, track)| TrackLyrics { track: id as u64, lines: &track.lyrics, popularity: 0.0 })
        .collect();
    let started = Instant::now();
    let names = engine.build_names(&items)?;
    let names_time = started.elapsed();
    let started = Instant::now();
    let lyric_index = engine.build_lyrics(&lyrics)?;
    eprintln!(
        "indexed names in {names_time:.2?} ({} KiB), lyrics in {:.2?} ({} KiB, {} lines), {} threads",
        names.heap_bytes() / 1024,
        started.elapsed(),
        lyric_index.heap_bytes() / 1024,
        lyric_index.line_count(),
        engine.threads()
    );
    engine.set_snapshot(names, lyric_index);

    let options = SearchOptions { limit, ..SearchOptions::default() };
    let run = |text: &str| {
        let started = Instant::now();
        let query = Query::parse(text);
        let Ok(names) = engine.search_names(&query, &options, &Cancel::new()) else { return };
        let names_time = started.elapsed();
        let started = Instant::now();
        let Ok(lines) = engine.search_lyrics(&query, &options, &Cancel::new()) else { return };
        let lyrics_time = started.elapsed();
        println!("\n=== {text:?}  names {names_time:.2?}, lyrics {lyrics_time:.2?}");
        for (kind, section) in names.sections() {
            if section.total == 0 {
                continue;
            }
            println!("  {kind:?}: {}", section.total);
            for hit in &section.hits {
                let id = hit.id as usize;
                let (name, artist, album) = match kind {
                    Kind::Artist => (library.artists[id].as_str(), "", ""),
                    Kind::Album => (library.albums[id].title.as_str(), library.albums[id].artist.as_str(), ""),
                    Kind::Track => {
                        let track = &library.tracks[id];
                        (track.title.as_str(), track.artist.as_str(), library.albums[track.album].title.as_str())
                    }
                };
                let mut line = highlight(name, &hit.name_ranges);
                for (context, ranges) in [(artist, &hit.artist_ranges), (album, &hit.album_ranges)] {
                    if !context.is_empty() {
                        line.push_str(" / ");
                        line.push_str(&highlight(context, ranges));
                    }
                }
                let how = match &hit.correction {
                    Some(correction) => format!("{:?}, corrected to {correction:?}", hit.interpretation),
                    None => format!("{:?}", hit.interpretation),
                };
                println!("    {:>4}  {line}  ({how})", hit.score);
            }
        }
        if lines.total > 0 {
            println!("  Lyrics: {}", lines.total);
            for hit in &lines.hits {
                let track = &library.tracks[hit.track as usize];
                let seconds = hit.time_ms / 1000;
                println!(
                    "    {:>4}  {}  [{}:{:02}] {} / {}",
                    hit.score,
                    highlight(&hit.text, std::slice::from_ref(&hit.range)),
                    seconds / 60,
                    seconds % 60,
                    track.title,
                    track.artist
                );
            }
        }
    };
    if queries.is_empty() {
        for line in std::io::stdin().lock().lines() {
            run(&line?);
        }
    } else {
        for query in &queries {
            run(query);
        }
    }
    Ok(())
}
