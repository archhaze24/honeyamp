//! Reads album folders for `--covers`, so that the gallery can be looked at with
//! real covers and names. Nothing is written, and audio files are never opened:
//! track names come from file names, durations are invented.
//!
//! Expected layout: `<root>/<artist>/<YYYY> - <album>/cover.jpg`, tracks named
//! `<disc>-<NN>. <title>.<ext>`, lyrics next to them as `.lrc`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use honeyamp_ui::{album_grid::fallback_colors, lyrics::LyricLine};

use crate::data::{Album, Track};

/// An album folder.
pub struct Folder {
    pub album: Album,
    pub dir: PathBuf,
    pub cover: PathBuf,
}

fn sorted_dirs(path: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// The album folders under a library root, sorted by title.
pub fn scan(root: &Path) -> Vec<Folder> {
    let mut folders = Vec::new();
    for artist_dir in sorted_dirs(root) {
        let Some(artist) = artist_dir.file_name().and_then(|name| name.to_str()).map(str::to_string) else { continue };
        for dir in sorted_dirs(&artist_dir) {
            let Some(name) = dir.file_name().and_then(|name| name.to_str()) else { continue };
            let (year, title) = match name.split_once(" - ") {
                Some((year, title)) if year.len() == 4 && year.chars().all(|c| c.is_ascii_digit()) => {
                    (year.parse().unwrap_or(0), title)
                }
                _ => (0, name),
            };
            let cover = dir.join("cover.jpg");
            if !cover.is_file() {
                continue;
            }
            let album = Album {
                title: title.to_string(),
                artist: artist.clone(),
                year,
                date: year.to_string(),
                genre: String::new(),
                colors: fallback_colors(folders.len()),
                tracks: tracks(&dir),
            };
            folders.push(Folder { album, dir, cover });
        }
    }
    folders.sort_by_key(|folder| folder.album.sort_key());
    folders
}

fn is_audio(path: &Path) -> bool {
    matches!(path.extension().and_then(|extension| extension.to_str()), Some("opus" | "flac" | "mp3" | "ogg" | "m4a"))
}

/// The tracks of an album folder, from its file names.
fn tracks(dir: &Path) -> Vec<Track> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_audio(path))
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|path| {
            let stem = path.file_stem()?.to_str()?;
            let (position, title) = stem.split_once(". ").unwrap_or(("", stem));
            let (disc, number) = position.split_once('-').unwrap_or(("1", position));
            // No audio file is read: a length that only depends on the name.
            let hash = stem.bytes().fold(17_u32, |hash, byte| hash.wrapping_mul(31).wrapping_add(u32::from(byte)));
            Some(Track {
                disc: disc.parse().unwrap_or(1),
                number: number.parse().unwrap_or(0),
                title: title.to_string(),
                duration: 110.0 + (hash % 220) as f32,
            })
        })
        .collect()
}

/// The synced lyrics of a track of an album folder, if it has a `.lrc` file.
pub fn lyrics(dir: &Path, track: &Track) -> Option<Vec<LyricLine>> {
    let files: Vec<PathBuf> = fs::read_dir(dir).ok()?.flatten().map(|entry| entry.path()).collect();
    let prefix = format!("{}-{:02}. ", track.disc, track.number);
    let path = files.iter().find(|path| {
        path.extension().is_some_and(|extension| extension == "lrc")
            && path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(&prefix))
    })?;
    let lines = parse_lrc(&fs::read_to_string(path).ok()?);
    (!lines.is_empty()).then_some(lines)
}

/// Parses `[mm:ss.xx]text` lines; a line may carry several timestamps. Lines
/// without a timestamp (metadata) are skipped.
fn parse_lrc(text: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while let Some(stamp) = rest.strip_prefix('[').and_then(|after| after.split_once(']')) {
            let Some(time) = parse_stamp(stamp.0) else { break };
            times.push(time);
            rest = stamp.1;
        }
        for time in times {
            lines.push(LyricLine { time, text: rest.trim().to_string().into() });
        }
    }
    lines.sort_by(|a, b| a.time.total_cmp(&b.time));
    lines
}

fn parse_stamp(stamp: &str) -> Option<f32> {
    let (minutes, seconds) = stamp.split_once(':')?;
    let minutes: f32 = minutes.trim().parse().ok()?;
    let seconds: f32 = seconds.trim().replace(':', ".").parse().ok()?;
    Some(minutes * 60.0 + seconds)
}
