//! The local lyrics of the whole library, held in memory.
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
use crate::model::{FileStamp, Library, LibraryGeneration, TrackId, index_u32};
use crate::problem::{Problem, ProblemKind};
use crate::snapshot::{self, Format, SnapshotError};

const SNAPSHOT_FILE: &str = "lyrics.snapshot";

/// Layout of the lyrics snapshot: raised with every change to [`Data`].
const SNAPSHOT_LAYOUT: u32 = 3;

/// The lyrics snapshot's format: the layout combined with the version of the parser
/// (below 65536), so that lyrics parsed by other rules are parsed again.
const SNAPSHOT_FORMAT: Format = Format { magic: *b"HNYLYRIC", version: (SNAPSHOT_LAYOUT << 16) | lrc::PARSER_VERSION };

/// Marks a track without lyrics in the track table.
const NONE: u32 = u32::MAX;

/// What became of one `.lrc` file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
enum State {
    /// It has timed lines.
    Synced,
    /// Plain words or an empty file.
    Unsynced,
    /// It was read but is not text in a known encoding. Tried again when it changes.
    Failed(String),
    /// It could not be read at all (missing, no permission, a drive not connected). Tried
    /// again at every load, since the cause may be gone while the file is unchanged.
    Unread(String),
}

/// Why an `.lrc` file gave no lyrics.
enum ReadFailure {
    /// The file could not be read.
    Unread(String),
    /// The file is not text in a known encoding.
    Undecodable(String),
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
    embedded: bool,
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
    /// the file: the file's offset ([`TrackLyrics::offset_ms`]) is not applied yet.
    pub time_ms: u32,
    /// The text; empty for an instrumental gap.
    pub text: &'a str,
}

/// The local lyrics of one track.
#[derive(Clone, Copy)]
pub struct TrackLyrics<'a> {
    data: &'a Data,
    entry: &'a Entry,
}

impl<'a> TrackLyrics<'a> {
    /// Whether lines carry real playback times.
    pub fn is_synced(&self) -> bool {
        matches!(self.entry.state, State::Synced)
    }

    /// Whether these words came from the audio file's tags.
    pub fn is_embedded(&self) -> bool {
        self.entry.embedded
    }

    /// The file's `[offset:]` tag in milliseconds, if it has one. It is not applied to the
    /// line times this store returns, so that the caller decides: a positive value means
    /// the lyrics should appear that much earlier (see [`lrc::shift_time_ms`]). Offsets
    /// of many seconds exist in the wild. The player does apply it, before the
    /// listener's own offset for the track.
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
        if !self.is_synced() {
            return None;
        }
        let first = self.entry.first_line as usize;
        let times = self.data.line_times.get(first..first + self.len())?;
        times.partition_point(|&start| start <= time_ms).checked_sub(1)
    }
}

/// How loading or refreshing the lyrics went.
#[derive(Clone, Debug, Default)]
pub struct LyricsReport {
    /// Tracks with local lyrics.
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

/// The lyrics store was made for another library than the one it is asked about: a
/// [`TrackId`] of one library means another track in the next. Make a fresh store with
/// [`LyricsStore::refresh`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the lyrics were loaded for another version of the library")]
pub struct StaleLyrics;

/// The local lyrics of a library.
///
/// A store answers only for the library it was made for: every lookup takes that
/// library and fails with [`StaleLyrics`] for any other one, and for one whose tracks
/// were changed since.
#[derive(Clone, Debug)]
pub struct LyricsStore {
    data: Arc<Data>,
    /// For every track of the library, the position of its lyrics in `data.entries`.
    by_track: Vec<u32>,
    /// The library the store was made for.
    generation: LibraryGeneration,
}

/// Where the lyrics of an `.lrc` file come from when the store is rebuilt.
enum Origin {
    /// The entry at this position of the previous data, unchanged.
    Previous(usize),
    /// Parsed just now.
    Parsed(Result<lrc::LocalLyrics, ReadFailure>),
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
        build(Arc::new(previous), library, Scope::All(cache_dir, &mut || {}), notes, started)
    }

    /// Brings the lyrics in line with a new version of the library, reusing everything
    /// that did not change. Returns a new store; this one stays valid for the old library.
    pub fn refresh(&self, library: &Library, cache_dir: &Path) -> (LyricsStore, LyricsReport) {
        self.refresh_with(library, cache_dir, || {})
    }

    /// Like [`Self::refresh`], but lets the caller yield the disk to playback
    /// between batches, without sleeping on the shared Rayon pool.
    pub fn refresh_with(
        &self,
        library: &Library,
        cache_dir: &Path,
        mut before_batch: impl FnMut(),
    ) -> (LyricsStore, LyricsReport) {
        build(self.data.clone(), library, Scope::All(cache_dir, &mut before_batch), Vec::new(), Instant::now())
    }

    /// Reads only the playing track while the full index is being built. Never
    /// writes the snapshot. Use the result only for `track`, not for search.
    pub fn for_track(library: &Library, track: TrackId) -> Self {
        build(Arc::default(), library, Scope::One(track), Vec::new(), Instant::now()).0
    }

    /// Whether the store was made for `library`.
    pub fn is_for(&self, library: &Library) -> bool {
        library.generation() == self.generation
    }

    /// The local lyrics of a track of `library`, if it has any.
    ///
    /// # Errors
    ///
    /// [`StaleLyrics`] when the store was made for another library, or the track's
    /// lyrics file is not the one the store read.
    pub fn get(&self, library: &Library, track: TrackId) -> Result<Option<TrackLyrics<'_>>, StaleLyrics> {
        if !self.is_for(library) {
            return Err(StaleLyrics);
        }
        let Some(model_track) = library.track(track) else { return Ok(None) };
        let entry = match self.by_track.get(track.index()).copied() {
            Some(NONE) | None => None,
            Some(position) => self.data.entries.get(position as usize),
        };
        let embedded = model_track.embedded_lyrics != crate::EmbeddedLyrics::None;
        let Some(entry) = entry else {
            return if model_track.lyrics.is_none() && !embedded { Ok(None) } else { Err(StaleLyrics) };
        };
        let album = library.album(model_track.album).ok_or(StaleLyrics)?;
        let matches = if entry.embedded {
            embedded && entry.name == model_track.file_name && entry.stamp == model_track.stamp
        } else {
            model_track.lyrics.as_ref().is_some_and(|file| entry.name == file.file_name && entry.stamp == file.stamp)
        };
        if !matches || entry.root != album.root || entry.dir != album.dir {
            return Err(StaleLyrics);
        }
        Ok((entry.line_count > 0).then_some(TrackLyrics { data: &self.data, entry }))
    }

    /// Every track of `library` that has local lyrics, with them, in order of track
    /// position.
    ///
    /// # Errors
    ///
    /// [`StaleLyrics`] as for [`LyricsStore::get`].
    pub fn iter<'a>(&'a self, library: &Library) -> Result<Vec<(TrackId, TrackLyrics<'a>)>, StaleLyrics> {
        let mut all = Vec::new();
        for position in 0..library.tracks.len() {
            let track = TrackId(index_u32(position));
            if let Some(lyrics) = self.get(library, track)? {
                all.push((track, lyrics));
            }
        }
        Ok(all)
    }

    /// Number of tracks with local lyrics.
    pub fn track_count(&self) -> usize {
        self.by_track
            .iter()
            .filter_map(|&position| self.data.entries.get(position as usize))
            .filter(|entry| entry.line_count > 0)
            .count()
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

enum Scope<'a> {
    All(&'a Path, &'a mut dyn FnMut()),
    One(TrackId),
}

fn build(
    previous: Arc<Data>,
    library: &Library,
    mut scope: Scope<'_>,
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

    // Cache the two sources independently so retagging never invalidates a sidecar.
    struct Wanted<'a> {
        root: u32,
        dir: &'a str,
        name: &'a str,
        stamp: FileStamp,
        embedded: bool,
        previous: Option<usize>,
    }
    let mut wanted: Vec<Wanted<'_>> = Vec::new();
    let mut wanted_at: HashMap<(u32, &str, &str), u32> = HashMap::new();
    let mut by_track = vec![NONE; library.tracks.len()];
    let mut alternatives = Vec::new();
    let positions = match scope {
        Scope::All(..) => 0..library.tracks.len(),
        Scope::One(id) => id.index()..(id.index() + 1).min(library.tracks.len()),
    };
    for position in positions {
        let track = &library.tracks[position];
        let Some(album) = library.album(track.album) else { continue };
        let sidecar = track.lyrics.as_ref().map(|file| (file.file_name.as_str(), file.stamp, false));
        let tags = (track.embedded_lyrics != crate::EmbeddedLyrics::None).then_some((
            track.file_name.as_str(),
            track.stamp,
            true,
        ));
        for (name, stamp, embedded) in sidecar.into_iter().chain(tags) {
            let location = (album.root, album.dir.as_str(), name);
            let at = *wanted_at.entry(location).or_insert_with(|| {
                let previous = previous_root
                    .get(album.root as usize)
                    .copied()
                    .flatten()
                    .and_then(|root| known.get(&(root, location.1, location.2)).copied())
                    // A file that could not be read is tried again: the reason may be gone
                    // (a drive that was not connected) while the stamp stays the same.
                    .filter(|&at| {
                        previous.entries.get(at).is_some_and(|entry| {
                            entry.stamp == stamp
                                && entry.embedded == embedded
                                && !matches!(entry.state, State::Unread(_))
                        })
                    });
                wanted.push(Wanted { root: album.root, dir: location.1, name: location.2, stamp, embedded, previous });
                index_u32(wanted.len() - 1)
            });
            if by_track[position] == NONE {
                by_track[position] = at;
            } else {
                alternatives.push((position, at));
            }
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
        let read = |file: &Wanted<'_>| match file.previous {
            Some(at) => Origin::Previous(at),
            None => Origin::Parsed(read_source(library, file.root, file.dir, file.name, file.embedded)),
        };
        // A foreground request must not queue behind the bulk reads in Rayon.
        let origins: Vec<Origin> = match &mut scope {
            Scope::All(_, before_batch) => {
                let mut origins = Vec::with_capacity(wanted.len());
                let mut batch = Vec::new();
                for files in wanted.chunks(64) {
                    if files.iter().any(|file| file.previous.is_none()) {
                        before_batch();
                    }
                    files.par_iter().map(read).collect_into_vec(&mut batch);
                    origins.append(&mut batch);
                }
                origins
            }
            Scope::One(_) => wanted.iter().map(read).collect(),
        };

        let mut data = Data { roots: library.roots.clone(), ..Data::default() };
        data.entries.reserve(wanted.len());
        for (file, origin) in wanted.iter().zip(origins) {
            let mut entry = Entry {
                root: file.root,
                dir: file.dir.to_string(),
                name: file.name.to_string(),
                stamp: file.stamp,
                embedded: file.embedded,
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
                            entry.state = if parsed.timed { State::Synced } else { State::Unsynced };
                            let parsed = parsed.lyrics;
                            entry.offset_ms = parsed.offset_ms;
                            data.push_lines(parsed.lines.iter().map(|line| (line.time_ms, line.text.as_str())))
                        }
                        Err(ReadFailure::Unread(reason)) => {
                            entry.state = State::Unread(reason);
                            Some((0, 0))
                        }
                        Err(ReadFailure::Undecodable(reason)) => {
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

        // Files tried again that still cannot be read change nothing worth writing.
        if let Scope::All(cache_dir, _) = scope
            && data != *previous
        {
            let path = cache_dir.join(SNAPSHOT_FILE);
            match snapshot::write(&path, SNAPSHOT_FORMAT, &data) {
                Ok(_) => report.snapshot_written = true,
                Err(error) => report.notes.push(format!("cannot write {}: {error}", path.display())),
            }
        }
        Arc::new(data)
    };

    for entry in &data.entries {
        match &entry.state {
            State::Synced => {}
            State::Unsynced => report.unsynced += 1,
            State::Failed(reason) | State::Unread(reason) => {
                let folder = library.dir_path(entry.root, &entry.dir).unwrap_or_default();
                let kind = ProblemKind::UnreadableLyrics(reason.clone());
                report.problems.push(Problem { path: folder.join(&entry.name), kind });
            }
        }
    }
    for (position, alternative) in alternatives {
        let sidecar = &data.entries[by_track[position] as usize];
        let tags = &data.entries[alternative as usize];
        if tags.line_count > 0
            && (sidecar.line_count == 0
                || (matches!(tags.state, State::Synced) && !matches!(sidecar.state, State::Synced)))
        {
            by_track[position] = alternative;
        }
    }
    let store = LyricsStore { data, by_track, generation: library.generation() };
    report.tracks = store.track_count();
    report.lines = store.line_count();
    report.elapsed = started.elapsed();
    (store, report)
}

/// Reads and parses one `.lrc` file.
fn read_source(
    library: &Library,
    root: u32,
    dir: &str,
    name: &str,
    embedded: bool,
) -> Result<lrc::LocalLyrics, ReadFailure> {
    let folder =
        library.dir_path(root, dir).ok_or_else(|| ReadFailure::Unread("the library folder is unknown".to_string()))?;
    if embedded {
        return crate::tags::read_embedded_lyrics(&folder.join(name))
            .map_err(|error| ReadFailure::Unread(error.to_string()));
    }
    let bytes = std::fs::read(folder.join(name)).map_err(|error| ReadFailure::Unread(error.to_string()))?;
    lrc::decode_bytes(&bytes)
        .map(|text| lrc::LocalLyrics::parse(&text))
        .map_err(|error| ReadFailure::Undecodable(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
            embedded: false,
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
        let library = Library::default();
        let (store, report) = LyricsStore::load(&library, dir.path());
        assert_eq!((store.track_count(), store.line_count(), report.parsed), (0, 0, 0));
        assert_eq!(store.get(&library, TrackId(0)).map(|lyrics| lyrics.is_some()), Ok(false));
        assert!(report.notes.is_empty());
    }

    /// A library of one track whose lyrics file is `1-01. A.lrc` in `root`.
    fn library_with_lyrics(root: &Path, title: &str) -> Library {
        use crate::model::Sidecar;
        let mut record = crate::assemble::tests::record("A/2001 - One", "1-01. A.opus", |tags| {
            tags.title = Some(title.to_string());
        });
        let stamp = FileStamp { size: 20, mtime_ns: 30, changed_ns: 40 };
        record.lyrics = Some(Sidecar { file_name: "1-01. A.lrc".to_string(), stamp });
        crate::assemble::assemble(vec![root.to_path_buf()], vec![record], &HashMap::new(), &HashMap::new())
    }

    #[test]
    fn foreground_lyrics_read_only_the_requested_track() {
        let music = tempfile::tempdir().expect("temp dir");
        let folder = music.path().join("A/2001 - One");
        fs::create_dir_all(&folder).expect("create");
        fs::write(folder.join("1-01. A.lrc"), "[00:01.00]line\n").expect("write");
        let mut library = library_with_lyrics(music.path(), "A");
        library.tracks.push(library.tracks[0].clone());
        let store = LyricsStore::for_track(&library, TrackId(1));
        assert_eq!(store.track_count(), 1);
        assert!(store.get(&library, TrackId(0)).is_err());
        let lyrics = store.get(&library, TrackId(1)).unwrap().unwrap();
        assert_eq!(lyrics.line(0).unwrap().text, "line");
    }

    #[test]
    fn a_file_that_could_not_be_read_is_tried_again() {
        let (music, cache) = (tempfile::tempdir().expect("temp dir"), tempfile::tempdir().expect("temp dir"));
        let library = library_with_lyrics(music.path(), "A");
        // The drive with the lyrics is not there: nothing to read.
        let (store, report) = LyricsStore::load(&library, cache.path());
        assert_eq!((store.track_count(), report.problems.len()), (0, 1));

        // It comes back with the same files: the lyrics are read now, at the next load.
        let folder = music.path().join("A/2001 - One");
        fs::create_dir_all(&folder).expect("create");
        fs::write(folder.join("1-01. A.lrc"), "[00:01.00]back\n").expect("write");
        let (store, report) = LyricsStore::load(&library, cache.path());
        assert_eq!((store.track_count(), report.parsed, report.problems.len()), (1, 1, 0));
        let (store, report) = LyricsStore::load(&library, cache.path());
        assert_eq!((store.track_count(), report.parsed, report.reused), (1, 0, 1), "now it comes from the snapshot");
        assert!(!report.snapshot_written);

        // A file that is not text stays failed until it changes: it is not read again.
        fs::write(folder.join("1-01. A.lrc"), [0xff, 0xfe, 0x00, 0xd8]).expect("write");
        let mut changed = library.clone();
        if let Some(lyrics) = changed.tracks[0].lyrics.as_mut() {
            lyrics.stamp.size = 4;
        }
        let (_, report) = store.refresh(&changed, cache.path());
        assert_eq!((report.parsed, report.problems.len()), (1, 1));
        let (_, report) = LyricsStore::load(&changed, cache.path());
        assert_eq!((report.parsed, report.reused, report.problems.len()), (0, 1, 1));
    }

    #[test]
    fn a_store_answers_only_for_its_own_library() {
        let (music, cache) = (tempfile::tempdir().expect("temp dir"), tempfile::tempdir().expect("temp dir"));
        let folder = music.path().join("A/2001 - One");
        fs::create_dir_all(&folder).expect("create");
        fs::write(folder.join("1-01. A.lrc"), "[00:01.00]line\n").expect("write");
        let library = library_with_lyrics(music.path(), "A");
        let (store, _) = LyricsStore::load(&library, cache.path());
        assert!(store.is_for(&library));
        assert!(store.get(&library, TrackId(0)).expect("current").is_some());
        assert_eq!(store.iter(&library).expect("current").len(), 1);
        assert!(store.is_for(&library.clone()), "a copy is the same library");

        // Another library, even with the same content, is another generation.
        let rebuilt = library_with_lyrics(music.path(), "A");
        assert!(!store.is_for(&rebuilt));
        assert_eq!(store.get(&rebuilt, TrackId(0)).map(|lyrics| lyrics.is_some()), Err(StaleLyrics));
        assert!(store.iter(&rebuilt).is_err());

        // A copy whose track was changed in place gives itself away too.
        let mut changed = library.clone();
        if let Some(lyrics) = changed.tracks[0].lyrics.as_mut() {
            lyrics.file_name = "other.lrc".to_string();
        }
        assert_eq!(store.get(&changed, TrackId(0)).map(|lyrics| lyrics.is_some()), Err(StaleLyrics));
        changed.tracks[0].lyrics = None;
        assert_eq!(store.get(&changed, TrackId(0)).map(|lyrics| lyrics.is_some()), Err(StaleLyrics));
    }
}
