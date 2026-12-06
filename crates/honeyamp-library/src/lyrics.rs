//! The synced lyrics of the whole library, held in memory.
//!
//! Lyrics are loaded apart from the model, typically in the background once the user
//! interface is up: [`LyricsStore::load`] reads its own snapshot (`lyrics.snapshot` in the
//! cache folder), parses only the `.lrc` files that are new or changed since, and writes
//! the snapshot back when anything changed. After a rescan, [`LyricsStore::refresh`] does
//! the same against the new library.
//!
//! All text lives in one buffer with a table of line times next to it, so that loading
//! does not allocate per line and a search can run over the lines of every track.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::lrc;
use crate::model::{FileStamp, Library, TrackId, index_u32};
use crate::problem::{Problem, ProblemKind};
use crate::snapshot::{self, Format, SnapshotError};

const SNAPSHOT_FILE: &str = "lyrics.snapshot";

/// Layout of the lyrics snapshot; the version changes with every change to [`Data`].
const SNAPSHOT_FORMAT: Format = Format { magic: *b"HNYLYRIC", version: 1 };

/// Marks a track without lyrics in the track table.
const NONE: u32 = u32::MAX;

/// What became of one `.lrc` file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
enum State {
    /// It has timed lines.
    Synced,
    /// It parses but has no timed line: not lyrics for a player that only shows synced ones.
    Unsynced,
    /// It could not be read or decoded.
    Failed(String),
}

/// One `.lrc` file as last seen.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Entry {
    /// Position of the file's root in [`Data::roots`].
    root: u32,
    /// Folder relative to the root, `/`-separated.
    dir: String,
    /// File name.
    name: String,
    stamp: FileStamp,
    state: State,
    offset_ms: Option<i32>,
    /// Position of the file's first line in the line tables.
    first_line: u32,
    line_count: u32,
}

/// Everything the snapshot holds.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
struct Data {
    roots: Vec<PathBuf>,
    entries: Vec<Entry>,
    /// Start time of every line of every file, in milliseconds.
    line_times: Vec<u32>,
    /// Where every line's text ends in `text`; it starts where the line before it ends.
    line_ends: Vec<u32>,
    text: String,
}

impl Data {
    fn line_text(&self, line: usize) -> &str {
        let start = match line.checked_sub(1) {
            Some(before) => self.line_ends.get(before).copied().unwrap_or(0),
            None => 0,
        };
        let end = self.line_ends.get(line).copied().unwrap_or(start);
        self.text.get(start as usize..end as usize).unwrap_or("")
    }

    /// Appends a file's lines. Returns the position of the first one, or `None` when the
    /// tables are full (four gigabytes of lyrics).
    fn push_lines<'a>(&mut self, lines: impl Iterator<Item = (u32, &'a str)>) -> Option<(u32, u32)> {
        let first = u32::try_from(self.line_times.len()).ok()?;
        let mut count = 0u32;
        for (time_ms, text) in lines {
            let end = u32::try_from(self.text.len() + text.len()).ok()?;
            self.text.push_str(text);
            self.line_times.push(time_ms);
            self.line_ends.push(end);
            count = count.checked_add(1)?;
        }
        Some((first, count))
    }
}

/// One line of a track's lyrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LyricLine<'a> {
    /// When the line starts, in milliseconds from the start of the track, as written in
    /// the file (the file's offset is not applied).
    pub time_ms: u32,
    /// The text; empty for an instrumental gap.
    pub text: &'a str,
}

/// The synced lyrics of one track.
#[derive(Clone, Copy)]
pub struct TrackLyrics<'a> {
    data: &'a Data,
    entry: &'a Entry,
}

impl<'a> TrackLyrics<'a> {
    /// The file's `[offset:]` tag in milliseconds, if it has one. It is not applied to the
    /// line times: a positive value means the lyrics should appear that much earlier
    /// (see [`lrc::shift_time_ms`]). Offsets of many seconds exist in the wild.
    pub fn offset_ms(&self) -> Option<i32> {
        self.entry.offset_ms
    }

    /// Number of lines.
    pub fn len(&self) -> usize {
        self.entry.line_count as usize
    }

    /// Whether there are no lines. Lyrics handed out by the store always have some.
    pub fn is_empty(&self) -> bool {
        self.entry.line_count == 0
    }

    /// The line at `index`, in order of time.
    pub fn line(&self, index: usize) -> Option<LyricLine<'a>> {
        if index >= self.len() {
            return None;
        }
        let position = self.entry.first_line as usize + index;
        Some(LyricLine { time_ms: *self.data.line_times.get(position)?, text: self.data.line_text(position) })
    }

    /// All lines in order of time.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = LyricLine<'a>> + use<'a> {
        let (data, first) = (self.data, self.entry.first_line as usize);
        (first..first + self.len()).map(move |position| LyricLine {
            time_ms: data.line_times.get(position).copied().unwrap_or(0),
            text: data.line_text(position),
        })
    }

    /// The line that is current at `time_ms`: the last one starting at or before it.
    /// `None` before the first line.
    pub fn line_index_at(&self, time_ms: u32) -> Option<usize> {
        let first = self.entry.first_line as usize;
        let times = self.data.line_times.get(first..first + self.len())?;
        times.partition_point(|&start| start <= time_ms).checked_sub(1)
    }
}

/// How loading or refreshing the lyrics went.
#[derive(Clone, Debug, Default)]
pub struct LyricsReport {
    /// Tracks with synced lyrics.
    pub tracks: usize,
    /// Lines in total.
    pub lines: usize,
    /// `.lrc` files taken from the snapshot unchanged.
    pub reused: usize,
    /// `.lrc` files read and parsed this time.
    pub parsed: usize,
    /// `.lrc` files without any timed line. They are not lyrics.
    pub unsynced: usize,
    /// `.lrc` files that could not be read or decoded.
    pub problems: Vec<Problem>,
    /// What went wrong with the snapshot itself, in plain words. The lyrics are complete
    /// all the same.
    pub notes: Vec<String>,
    /// Whether the snapshot was written.
    pub snapshot_written: bool,
    /// How long it took.
    pub elapsed: Duration,
}

/// The synced lyrics of a library.
#[derive(Clone, Debug, Default)]
pub struct LyricsStore {
    data: Arc<Data>,
    /// For every track of the library, the position of its lyrics in `data.entries`.
    by_track: Vec<u32>,
}

/// Where the lyrics of an `.lrc` file come from when the store is rebuilt.
enum Origin {
    /// The entry at this position of the previous data, unchanged.
    Previous(usize),
    /// Parsed just now.
    Parsed(Result<lrc::Lrc, String>),
}

impl LyricsStore {
    /// Loads the lyrics of every track of `library`: from the snapshot in `cache_dir`
    /// where the `.lrc` file is unchanged, from the file otherwise.
    ///
    /// Never fails. A missing, damaged or outdated snapshot means every file is parsed;
    /// files that cannot be read are listed in the report.
    pub fn load(library: &Library, cache_dir: &Path) -> (LyricsStore, LyricsReport) {
        let started = Instant::now();
        let mut notes = Vec::new();
        let previous = match snapshot::read::<Data>(&cache_dir.join(SNAPSHOT_FILE), SNAPSHOT_FORMAT) {
            Ok(data) => data,
            Err(SnapshotError::Missing) => Data::default(),
            Err(error) => {
                notes.push(format!("the lyrics snapshot was not used: {error}"));
                Data::default()
            }
        };
        build(Arc::new(previous), library, cache_dir, notes, started)
    }

    /// Brings the lyrics in line with a new version of the library, reusing everything
    /// that did not change. Returns a new store; this one stays valid for the old library.
    pub fn refresh(&self, library: &Library, cache_dir: &Path) -> (LyricsStore, LyricsReport) {
        build(self.data.clone(), library, cache_dir, Vec::new(), Instant::now())
    }

    /// The synced lyrics of a track, if it has any.
    pub fn get(&self, track: TrackId) -> Option<TrackLyrics<'_>> {
        let position = *self.by_track.get(track.index())?;
        let entry = self.data.entries.get(position as usize)?;
        (entry.line_count > 0).then_some(TrackLyrics { data: &self.data, entry })
    }

    /// Every track that has synced lyrics, with them, in order of track position.
    pub fn iter(&self) -> impl Iterator<Item = (TrackId, TrackLyrics<'_>)> {
        (0..self.by_track.len()).filter_map(|position| {
            let track = TrackId(index_u32(position));
            Some((track, self.get(track)?))
        })
    }

    /// Number of tracks with synced lyrics.
    pub fn track_count(&self) -> usize {
        self.iter().count()
    }

    /// Number of lines over all `.lrc` files.
    pub fn line_count(&self) -> usize {
        self.data.line_times.len()
    }

    /// Size of all lyric text in bytes.
    pub fn text_len(&self) -> usize {
        self.data.text.len()
    }
}

fn build(
    previous: Arc<Data>,
    library: &Library,
    cache_dir: &Path,
    notes: Vec<String>,
    started: Instant,
) -> (LyricsStore, LyricsReport) {
    let mut report = LyricsReport { notes, ..LyricsReport::default() };

    // Which root of the previous data each root of the library is.
    let previous_root: Vec<Option<u32>> =
        library.roots.iter().map(|root| previous.roots.iter().position(|known| known == root).map(index_u32)).collect();
    let mut known: HashMap<(u32, &str, &str), usize> = HashMap::with_capacity(previous.entries.len());
    for (position, entry) in previous.entries.iter().enumerate() {
        known.insert((entry.root, entry.dir.as_str(), entry.name.as_str()), position);
    }

    // Every distinct `.lrc` file the library refers to, in order of first use.
    struct Wanted<'a> {
        root: u32,
        dir: &'a str,
        name: &'a str,
        stamp: FileStamp,
        previous: Option<usize>,
    }
    let mut wanted: Vec<Wanted<'_>> = Vec::new();
    let mut wanted_at: HashMap<(u32, &str, &str), u32> = HashMap::new();
    let mut by_track = vec![NONE; library.tracks.len()];
    for (position, track) in library.tracks.iter().enumerate() {
        let (Some(lyrics), Some(album)) = (track.lyrics.as_ref(), library.album(track.album)) else { continue };
        let location = (album.root, album.dir.as_str(), lyrics.file_name.as_str());
        let at = *wanted_at.entry(location).or_insert_with(|| {
            let previous = previous_root
                .get(album.root as usize)
                .copied()
                .flatten()
                .and_then(|root| known.get(&(root, location.1, location.2)).copied())
                .filter(|&at| previous.entries.get(at).is_some_and(|entry| entry.stamp == lyrics.stamp));
            wanted.push(Wanted { root: album.root, dir: location.1, name: location.2, stamp: lyrics.stamp, previous });
            index_u32(wanted.len() - 1)
        });
        if let Some(slot) = by_track.get_mut(position) {
            *slot = at;
        }
    }

    let all_reused = wanted.iter().all(|file| file.previous.is_some());
    let same_layout = all_reused
        && previous.roots == library.roots
        && wanted.len() == previous.entries.len()
        && wanted.iter().enumerate().all(|(at, file)| file.previous == Some(at));

    let data = if same_layout {
        // Nothing changed: the previous data is the new data, entry for entry.
        report.reused = wanted.len();
        previous
    } else {
        let origins: Vec<Origin> = wanted
            .par_iter()
            .map(|file| match file.previous {
                Some(at) => Origin::Previous(at),
                None => Origin::Parsed(read_lrc(library, file.root, file.dir, file.name)),
            })
            .collect();

        let mut data = Data { roots: library.roots.clone(), ..Data::default() };
        data.entries.reserve(wanted.len());
        for (file, origin) in wanted.iter().zip(origins) {
            let mut entry = Entry {
                root: file.root,
                dir: file.dir.to_string(),
                name: file.name.to_string(),
                stamp: file.stamp,
                state: State::Unsynced,
                offset_ms: None,
                first_line: 0,
                line_count: 0,
            };
            let placed = match origin {
                Origin::Previous(at) => {
                    report.reused += 1;
                    previous.entries.get(at).and_then(|old| {
                        entry.state = old.state.clone();
                        entry.offset_ms = old.offset_ms;
                        let first = old.first_line as usize;
                        let lines = (first..first + old.line_count as usize).map(|line| {
                            (previous.line_times.get(line).copied().unwrap_or(0), previous.line_text(line))
                        });
                        data.push_lines(lines)
                    })
                }
                Origin::Parsed(parsed) => {
                    report.parsed += 1;
                    match parsed {
                        Ok(parsed) => {
                            entry.state = if parsed.is_synced() { State::Synced } else { State::Unsynced };
                            entry.offset_ms = parsed.offset_ms;
                            data.push_lines(parsed.lines.iter().map(|line| (line.time_ms, line.text.as_str())))
                        }
                        Err(reason) => {
                            entry.state = State::Failed(reason);
                            Some((0, 0))
                        }
                    }
                }
            };
            match placed {
                Some((first_line, line_count)) => (entry.first_line, entry.line_count) = (first_line, line_count),
                None => entry.state = State::Failed("there is no room left for more lyrics".to_string()),
            }
            data.entries.push(entry);
        }

        let path = cache_dir.join(SNAPSHOT_FILE);
        match snapshot::write(&path, SNAPSHOT_FORMAT, &data) {
            Ok(_) => report.snapshot_written = true,
            Err(error) => report.notes.push(format!("cannot write {}: {error}", path.display())),
        }
        Arc::new(data)
    };

    for entry in &data.entries {
        match &entry.state {
            State::Synced => {}
            State::Unsynced => report.unsynced += 1,
            State::Failed(reason) => {
                let folder = library.dir_path(entry.root, &entry.dir).unwrap_or_default();
                let kind = ProblemKind::UnreadableLyrics(reason.clone());
                report.problems.push(Problem { path: folder.join(&entry.name), kind });
            }
        }
    }
    let store = LyricsStore { data, by_track };
    report.tracks = store.track_count();
    report.lines = store.line_count();
    report.elapsed = started.elapsed();
    (store, report)
}

/// Reads and parses one `.lrc` file.
fn read_lrc(library: &Library, root: u32, dir: &str, name: &str) -> Result<lrc::Lrc, String> {
    let folder = library.dir_path(root, dir).ok_or_else(|| "the library folder is unknown".to_string())?;
    let bytes = std::fs::read(folder.join(name)).map_err(|error| error.to_string())?;
    lrc::parse_bytes(&bytes).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_live_in_one_buffer() {
        let mut data = Data::default();
        let first = data.push_lines([(1_000, "one"), (2_000, ""), (3_000, "три")].into_iter());
        let second = data.push_lines([(500, "other")].into_iter());
        assert_eq!((first, second), (Some((0, 3)), Some((3, 1))));
        assert_eq!(data.text, "oneтриother");
        assert_eq!((0..4).map(|line| data.line_text(line)).collect::<Vec<_>>(), ["one", "", "три", "other"]);
        assert_eq!(data.line_text(9), "");
    }

    #[test]
    fn the_current_line_follows_the_time() {
        let mut data = Data::default();
        data.push_lines([(0, "skip")].into_iter());
        let (first_line, line_count) = data
            .push_lines([(1_000, "one"), (2_000, "two"), (2_000, "too"), (5_000, "five")].into_iter())
            .expect("room");
        let entry = Entry {
            root: 0,
            dir: String::new(),
            name: "x.lrc".to_string(),
            stamp: FileStamp::default(),
            state: State::Synced,
            offset_ms: Some(-250),
            first_line,
            line_count,
        };
        let lyrics = TrackLyrics { data: &data, entry: &entry };
        assert_eq!(lyrics.len(), 4);
        assert_eq!(lyrics.offset_ms(), Some(-250));
        assert_eq!(lyrics.line_index_at(0), None);
        assert_eq!(lyrics.line_index_at(999), None);
        assert_eq!(lyrics.line_index_at(1_000), Some(0));
        assert_eq!(lyrics.line_index_at(2_000), Some(2));
        assert_eq!(lyrics.line_index_at(60_000), Some(3));
        assert_eq!(lyrics.line(1), Some(LyricLine { time_ms: 2_000, text: "two" }));
        assert_eq!(lyrics.line(4), None);
        assert_eq!(lyrics.lines().map(|line| line.text).collect::<Vec<_>>(), ["one", "two", "too", "five"]);
    }

    #[test]
    fn an_empty_library_has_no_lyrics() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (store, report) = LyricsStore::load(&Library::default(), dir.path());
        assert_eq!((store.track_count(), store.line_count(), report.parsed), (0, 0, 0));
        assert!(store.get(TrackId(0)).is_none());
        assert!(report.notes.is_empty());
    }
}
