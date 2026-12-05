//! Library model for the spike.
//!
//! The album list is built from folder names only, so the window can open at once.
//! Track files are listed and their tags read only when an album is opened.
//!
//! Expected layout:
//! `<album artist>/<YYYY> - <album>/<disc>-<NN>. [<artist> - ]<title>.<ext>`,
//! with a `cover.jpg` in each album folder.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::SharedString;
use lofty::prelude::*;

const AUDIO_EXTENSIONS: [&str; 7] = ["opus", "flac", "mp3", "ogg", "m4a", "wav", "aac"];

pub struct Album {
    pub title: SharedString,
    pub artist: SharedString,
    pub year: Option<u16>,
    pub dir: PathBuf,
    sort_key: String,
}

impl Album {
    pub fn cover_path(&self) -> PathBuf {
        self.dir.join("cover.jpg")
    }
}

/// Walks `<root>/<artist>/<album>` and returns the albums sorted by title.
/// Unreadable folders are skipped: the library may still be copying.
pub fn scan(root: &Path) -> Vec<Album> {
    let mut albums = Vec::new();
    for artist_dir in subdirectories(root) {
        let artist = file_name(&artist_dir);
        for album_dir in subdirectories(&artist_dir) {
            let (year, title) = split_year(&file_name(&album_dir));
            albums.push(Album {
                sort_key: title.to_lowercase(),
                title: title.into(),
                artist: artist.clone().into(),
                year,
                dir: album_dir,
            });
        }
    }
    albums.sort_by(|a, b| {
        a.sort_key.cmp(&b.sort_key).then_with(|| a.artist.cmp(&b.artist)).then_with(|| a.year.cmp(&b.year))
    });
    albums
}

fn subdirectories(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .filter(|path| !file_name(path).starts_with('.'))
        .collect()
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Splits `1997 - OK Computer` into the year and the title.
fn split_year(folder: &str) -> (Option<u16>, String) {
    if let Some((year, title)) = folder.split_once(" - ")
        && year.len() == 4
        && let Ok(year) = year.parse::<u16>()
    {
        return (Some(year), title.to_string());
    }
    (None, folder.to_string())
}

#[derive(Clone)]
pub struct Track {
    pub disc: u32,
    pub number: u32,
    /// From the file name at first, replaced by the tag once it is read.
    pub title: SharedString,
    /// Track artist, known only after the tags are read.
    pub artist: Option<SharedString>,
    pub duration: Option<Duration>,
    pub path: PathBuf,
}

/// Lists the audio files of an album and parses what the file names give.
/// One `read_dir`, no file is opened.
pub fn list_tracks(dir: &Path) -> Vec<Track> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut tracks: Vec<Track> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        })
        .map(|path| {
            let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
            let (disc, number, title) = split_track_name(&stem);
            Track { disc, number, title: title.into(), artist: None, duration: None, path }
        })
        .collect();
    tracks.sort_by(|a, b| (a.disc, a.number, &a.path).cmp(&(b.disc, b.number, &b.path)));
    tracks
}

/// Splits `2-07. Artist - Title` into disc 2, track 7 and the rest.
fn split_track_name(stem: &str) -> (u32, u32, String) {
    if let Some((position, rest)) = stem.split_once(". ")
        && let Some((disc, number)) = position.split_once('-')
        && let (Ok(disc), Ok(number)) = (disc.parse(), number.parse())
    {
        return (disc, number, rest.to_string());
    }
    (1, 0, stem.to_string())
}

/// Reads title, artist and duration of every track with lofty. Disc and track numbers
/// stay as the file names give them, so the number of lines in an open panel (and with
/// it the panel height) never changes after the tags arrive.
/// A file that cannot be parsed (still copying, truncated) keeps its file name data.
pub fn read_tags(mut tracks: Vec<Track>) -> Vec<Track> {
    for track in &mut tracks {
        let Ok(file) = lofty::read_from_path(&track.path) else {
            continue;
        };
        track.duration = Some(file.properties().duration());
        let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) else {
            continue;
        };
        if let Some(title) = tag.title() {
            track.title = title.into_owned().into();
        }
        if let Some(artist) = tag.artist() {
            track.artist = Some(artist.into_owned().into());
        }
    }
    tracks
}

pub fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_folder_names() {
        assert_eq!(split_year("1997 - OK Computer"), (Some(1997), "OK Computer".to_string()));
        assert_eq!(split_year("2000 - Lift - Your Fists"), (Some(2000), "Lift - Your Fists".to_string()));
        assert_eq!(split_year("Untitled"), (None, "Untitled".to_string()));
        assert_eq!(split_year("Live - 1997"), (None, "Live - 1997".to_string()));
    }

    #[test]
    fn track_file_names() {
        assert_eq!(split_track_name("1-01. Airbag"), (1, 1, "Airbag".to_string()));
        assert_eq!(split_track_name("2-07. Artist - Title"), (2, 7, "Artist - Title".to_string()));
        assert_eq!(split_track_name("3. How I See"), (1, 0, "3. How I See".to_string()));
        assert_eq!(split_track_name("no number"), (1, 0, "no number".to_string()));
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(5)), "0:05");
        assert_eq!(format_duration(Duration::from_secs(250)), "4:10");
        assert_eq!(format_duration(Duration::from_secs(3725)), "1:02:05");
    }

    #[test]
    fn missing_folders_give_empty_lists() {
        let missing = Path::new("/nonexistent/honeyamp-spike");
        assert!(scan(missing).is_empty());
        assert!(list_tracks(missing).is_empty());
    }
}
