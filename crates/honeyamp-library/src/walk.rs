//! The directory walk: which audio files exist, with their sizes, modification times,
//! lyrics files and covers. Nothing is opened here; folders are listed in parallel.

use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use rayon::prelude::*;

use crate::model::{Codec, FileStamp, Sidecar};
use crate::names::{INCOMPLETE_MARKER, cover_rank, is_ignored, is_lrc, nfc, split_extension};
use crate::problem::{Problem, ProblemKind};

/// Folders nested deeper than this below a root are not entered. A music library is a few
/// levels deep; the limit only stops runaway trees such as symbolic link loops.
const MAX_DEPTH: usize = 24;

/// How many folders are listed between two progress reports.
const PROGRESS_STEP: usize = 64;

/// Size and modification time from file metadata.
pub(crate) fn stamp_of(metadata: &Metadata) -> FileStamp {
    let mtime_ns = match metadata.modified() {
        Ok(time) => match time.duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_nanos()).unwrap_or(i64::MAX),
            Err(before) => i64::try_from(before.duration().as_nanos()).map_or(i64::MIN, |ns| -ns),
        },
        Err(_) => 0,
    };
    FileStamp { size: metadata.len(), mtime_ns }
}

/// An audio file found by the walk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AudioEntry {
    pub name: String,
    pub codec: Codec,
    pub stamp: FileStamp,
    /// The `.lrc` file with the same stem in the same folder.
    pub lyrics: Option<Sidecar>,
}

/// One folder that holds audio files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DirListing {
    /// Index of the library root.
    pub root: u32,
    /// Path relative to the root, `/`-separated, empty for the root itself.
    pub dir: String,
    /// Audio files, sorted by name.
    pub audio: Vec<AudioEntry>,
    /// The best cover image in the folder.
    pub cover: Option<Sidecar>,
}

/// What a walk found.
#[derive(Debug, Default)]
pub(crate) struct WalkOutput {
    pub dirs: Vec<DirListing>,
    pub problems: Vec<Problem>,
    /// Folders skipped because they carry the incomplete marker.
    pub incomplete: Vec<PathBuf>,
    /// Folders listed.
    pub dir_count: usize,
}

impl WalkOutput {
    fn merge(&mut self, other: WalkOutput) {
        self.dirs.extend(other.dirs);
        self.problems.extend(other.problems);
        self.incomplete.extend(other.incomplete);
        self.dir_count += other.dir_count;
    }

    /// Number of audio files found.
    pub(crate) fn audio_count(&self) -> usize {
        self.dirs.iter().map(|dir| dir.audio.len()).sum()
    }
}

/// Whether a library root can be scanned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RootState {
    /// The folder exists and has entries.
    Available,
    /// The folder exists and holds nothing at all, not even hidden files.
    Empty,
    /// The folder is missing or cannot be listed.
    Unavailable(String),
}

/// Looks at a root without walking it.
pub(crate) fn probe_root(root: &Path) -> RootState {
    match fs::read_dir(root) {
        Ok(mut entries) => match entries.next() {
            Some(_) => RootState::Available,
            None => RootState::Empty,
        },
        Err(error) => RootState::Unavailable(error.to_string()),
    }
}

/// Shared state of one walk.
pub(crate) struct Walker<'a> {
    root_index: u32,
    root: &'a Path,
    /// Canonical targets of the directory links already followed, and of the root.
    visited: Mutex<HashSet<PathBuf>>,
    dirs_done: &'a AtomicUsize,
    files_seen: &'a AtomicUsize,
    on_progress: &'a (dyn Fn(usize, usize) + Sync),
}

impl<'a> Walker<'a> {
    /// A walker for one root. `on_progress` receives the running totals of folders listed
    /// and audio files found, counted in `dirs_done` and `files_seen` across all walkers.
    pub(crate) fn new(
        root_index: u32,
        root: &'a Path,
        dirs_done: &'a AtomicUsize,
        files_seen: &'a AtomicUsize,
        on_progress: &'a (dyn Fn(usize, usize) + Sync),
    ) -> Walker<'a> {
        let mut visited = HashSet::new();
        if let Ok(canonical) = fs::canonicalize(root) {
            visited.insert(canonical);
        }
        Walker { root_index, root, visited: Mutex::new(visited), dirs_done, files_seen, on_progress }
    }

    /// Walks the folder `dir` (relative to the root, empty for the root) and everything
    /// below it.
    ///
    /// A start folder that is hidden, lies below a hidden folder or below a folder with the
    /// incomplete marker, or does not exist any more, yields nothing: for the library its
    /// content does not exist.
    pub(crate) fn walk(&self, dir: &str) -> WalkOutput {
        let mut output = WalkOutput::default();
        if self.start_is_excluded(dir) {
            return output;
        }
        let abs = if dir.is_empty() { self.root.to_path_buf() } else { self.root.join(dir) };
        let depth = crate::names::depth(dir);
        self.walk_dir(&abs, dir, depth, !dir.is_empty(), &mut output);
        output.dirs.sort_by(|a, b| a.dir.cmp(&b.dir));
        output
    }

    fn start_is_excluded(&self, dir: &str) -> bool {
        if dir.is_empty() {
            return false;
        }
        let mut abs = self.root.to_path_buf();
        let components: Vec<&str> = dir.split('/').collect();
        for (i, component) in components.iter().enumerate() {
            if is_ignored(component) {
                return true;
            }
            abs.push(component);
            // The marker in the start folder itself is noticed when the folder is listed.
            if i + 1 < components.len() && abs.join(INCOMPLETE_MARKER).exists() {
                return true;
            }
        }
        false
    }

    fn walk_dir(&self, abs: &Path, rel: &str, depth: usize, may_be_gone: bool, output: &mut WalkOutput) {
        let subdirs = self.list_dir(abs, rel, may_be_gone, output);
        if subdirs.is_empty() {
            return;
        }
        if depth >= MAX_DEPTH {
            output.problems.push(Problem { path: abs.to_path_buf(), kind: ProblemKind::TooDeep });
            return;
        }
        let children: Vec<WalkOutput> = subdirs
            .into_par_iter()
            .map(|(child_abs, child_rel)| {
                let mut child = WalkOutput::default();
                self.walk_dir(&child_abs, &child_rel, depth + 1, false, &mut child);
                child
            })
            .collect();
        children.into_iter().for_each(|child| output.merge(child));
    }

    /// Lists one folder, adds its listing to `output` and returns its sub-folders.
    fn list_dir(&self, abs: &Path, rel: &str, may_be_gone: bool, output: &mut WalkOutput) -> Vec<(PathBuf, String)> {
        let entries = match fs::read_dir(abs) {
            Ok(entries) => entries,
            Err(error) => {
                if !(may_be_gone && error.kind() == std::io::ErrorKind::NotFound) {
                    let kind = ProblemKind::UnreadableDir(error.to_string());
                    output.problems.push(Problem { path: abs.to_path_buf(), kind });
                }
                return Vec::new();
            }
        };
        output.dir_count += 1;

        let mut subdirs = Vec::new();
        let mut audio: Vec<AudioEntry> = Vec::new();
        let mut lyrics: HashMap<String, Sidecar> = HashMap::new();
        let mut cover: Option<(u8, Sidecar)> = None;
        let mut incomplete = false;

        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    let kind = ProblemKind::UnreadableDir(error.to_string());
                    output.problems.push(Problem { path: abs.to_path_buf(), kind });
                    continue;
                }
            };
            let name = match entry.file_name().into_string() {
                Ok(name) => name,
                Err(raw) => {
                    if !raw.to_string_lossy().starts_with('.') {
                        output.problems.push(Problem { path: entry.path(), kind: ProblemKind::NameNotUnicode });
                    }
                    continue;
                }
            };
            if name == INCOMPLETE_MARKER {
                incomplete = true;
                continue;
            }
            if is_ignored(&name) {
                continue;
            }
            let (stem, extension) = split_extension(&name);
            let codec = extension.and_then(Codec::from_extension);
            let wanted_file = codec.is_some() || is_lrc(&name) || cover_rank(&name).is_some();

            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    let kind = ProblemKind::UnreadableEntry(error.to_string());
                    output.problems.push(Problem { path: entry.path(), kind });
                    continue;
                }
            };
            let (is_dir, linked) = if file_type.is_symlink() {
                match fs::metadata(entry.path()) {
                    Ok(target) => (target.is_dir(), Some(target)),
                    Err(error) => {
                        if wanted_file {
                            let kind = ProblemKind::UnreadableEntry(error.to_string());
                            output.problems.push(Problem { path: entry.path(), kind });
                        }
                        continue;
                    }
                }
            } else {
                (file_type.is_dir(), None)
            };

            if is_dir {
                if linked.is_some() && !self.first_visit(&entry.path()) {
                    continue;
                }
                let child_rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                subdirs.push((entry.path(), child_rel));
                continue;
            }
            if !wanted_file {
                continue;
            }
            let metadata = match linked.map(Ok).unwrap_or_else(|| entry.metadata()) {
                Ok(metadata) => metadata,
                Err(error) => {
                    let kind = ProblemKind::UnreadableEntry(error.to_string());
                    output.problems.push(Problem { path: entry.path(), kind });
                    continue;
                }
            };
            let stamp = stamp_of(&metadata);
            if let Some(codec) = codec {
                audio.push(AudioEntry { name, codec, stamp, lyrics: None });
            } else if let Some(rank) = cover_rank(&name) {
                if cover.as_ref().is_none_or(|(best, _)| rank < *best) {
                    cover = Some((rank, Sidecar { file_name: name, stamp }));
                }
            } else {
                let key = nfc(stem).into_owned();
                lyrics.entry(key).or_insert(Sidecar { file_name: name, stamp });
            }
        }

        let dirs_done = self.dirs_done.fetch_add(1, Ordering::Relaxed) + 1;
        let files_seen = self.files_seen.fetch_add(audio.len(), Ordering::Relaxed) + audio.len();
        if dirs_done.is_multiple_of(PROGRESS_STEP) {
            (self.on_progress)(dirs_done, files_seen);
        }

        if incomplete {
            // The album is still being prepared: it and everything below it stay out.
            output.incomplete.push(abs.to_path_buf());
            return Vec::new();
        }
        if !audio.is_empty() {
            if !lyrics.is_empty() {
                for entry in &mut audio {
                    entry.lyrics = lyrics.get(nfc(split_extension(&entry.name).0).as_ref()).cloned();
                }
            }
            audio.sort_by(|a, b| a.name.cmp(&b.name));
            output.dirs.push(DirListing {
                root: self.root_index,
                dir: rel.to_string(),
                audio,
                cover: cover.map(|(_, sidecar)| sidecar),
            });
        }
        subdirs
    }

    /// Whether a linked folder is entered for the first time. Following every link once
    /// keeps link loops from being walked again and again.
    fn first_visit(&self, link: &Path) -> bool {
        let Ok(target) = fs::canonicalize(link) else { return false };
        match self.visited.lock() {
            Ok(mut visited) => visited.insert(target),
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create dirs");
        }
        fs::write(path, b"x").expect("write");
    }

    fn walk_all(root: &Path) -> WalkOutput {
        let (dirs, files) = (AtomicUsize::new(0), AtomicUsize::new(0));
        Walker::new(0, root, &dirs, &files, &|_, _| {}).walk("")
    }

    fn names(listing: &DirListing) -> Vec<&str> {
        listing.audio.iter().map(|entry| entry.name.as_str()).collect()
    }

    #[test]
    fn finds_audio_lyrics_and_covers() {
        let temp = tempfile::tempdir().expect("temp dir");
        let album = temp.path().join("The Tin Foxes/1997 - Quiet Water");
        for name in ["1-02. Lanterns.opus", "1-01. Harbor.opus", "1-01. Harbor.lrc", "cover.jpg", "notes.txt"] {
            touch(&album.join(name));
        }
        touch(&temp.path().join("The Tin Foxes/loose.MP3"));

        let output = walk_all(temp.path());
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        assert_eq!(output.dirs.len(), 2);
        let artist = &output.dirs[0];
        assert_eq!((artist.dir.as_str(), names(artist)), ("The Tin Foxes", vec!["loose.MP3"]));
        assert_eq!(artist.audio[0].codec, Codec::Mp3);
        assert_eq!(artist.cover, None);

        let listing = &output.dirs[1];
        assert_eq!(listing.dir, "The Tin Foxes/1997 - Quiet Water");
        assert_eq!(names(listing), ["1-01. Harbor.opus", "1-02. Lanterns.opus"]);
        assert_eq!(listing.audio[0].lyrics.as_ref().map(|l| l.file_name.as_str()), Some("1-01. Harbor.lrc"));
        assert_eq!(listing.audio[1].lyrics, None);
        assert_eq!(listing.audio[0].stamp.size, 1);
        assert_eq!(listing.cover.as_ref().map(|c| c.file_name.as_str()), Some("cover.jpg"));
        assert_eq!(output.audio_count(), 3);
    }

    #[test]
    fn skips_hidden_syncthing_and_incomplete() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        touch(&root.join("A/2001 - Ready/1-01. One.opus"));
        touch(&root.join("A/2001 - Ready/.syncthing.1-02. Two.opus.tmp"));
        touch(&root.join("A/2001 - Ready/~syncthing~1-03. Three.opus.tmp"));
        touch(&root.join("A/2001 - Ready/1-01. One.sync-conflict-20260101-101010-ABCDEFG.opus"));
        touch(&root.join("A/2001 - Ready/._1-01. One.opus"));
        touch(&root.join("A/2002 - Half/1-01. One.opus"));
        touch(&root.join("A/2002 - Half/CD2/2-01. Deep.opus"));
        touch(&root.join("A/2002 - Half").join(INCOMPLETE_MARKER));
        touch(&root.join(".stversions/A/2001 - Ready/1-01. One.opus"));
        touch(&root.join(".stfolder/marker"));
        touch(&root.join("A/.hidden/1-01. One.opus"));

        let output = walk_all(root);
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        assert_eq!(output.dirs.len(), 1);
        assert_eq!(names(&output.dirs[0]), ["1-01. One.opus"]);
        assert_eq!(output.incomplete, [root.join("A/2002 - Half")]);
    }

    #[test]
    fn a_scoped_walk_respects_what_lies_above_it() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        touch(&root.join("A/2002 - Half/CD2/2-01. Deep.opus"));
        touch(&root.join("A/2002 - Half").join(INCOMPLETE_MARKER));
        touch(&root.join("A/2003 - Whole/CD1/1-01. One.opus"));
        touch(&root.join(".stversions/A/1-01. One.opus"));

        let (dirs, files) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let walker = Walker::new(3, root, &dirs, &files, &|_, _| {});
        assert!(walker.walk("A/2002 - Half/CD2").dirs.is_empty());
        assert!(walker.walk("A/2002 - Half").dirs.is_empty());
        assert!(walker.walk(".stversions/A").dirs.is_empty());
        let gone = walker.walk("A/2004 - Gone");
        assert!(gone.dirs.is_empty() && gone.problems.is_empty());

        let whole = walker.walk("A/2003 - Whole");
        assert_eq!(whole.dirs.len(), 1);
        assert_eq!((whole.dirs[0].root, whole.dirs[0].dir.as_str()), (3, "A/2003 - Whole/CD1"));
    }

    #[test]
    fn lyrics_match_across_normalization_forms() {
        let temp = tempfile::tempdir().expect("temp dir");
        // The audio name is decomposed, the lyrics name composed.
        touch(&temp.path().join("A/B/1-01. Cafe\u{301}.opus"));
        touch(&temp.path().join("A/B/1-01. Caf\u{e9}.lrc"));
        let output = walk_all(temp.path());
        let entry = &output.dirs[0].audio[0];
        assert_eq!(entry.lyrics.as_ref().map(|l| l.file_name.as_str()), Some("1-01. Caf\u{e9}.lrc"));
    }

    #[test]
    fn cover_preference() {
        let temp = tempfile::tempdir().expect("temp dir");
        for name in ["1-01. One.flac", "folder.jpg", "cover.png", "back.jpg"] {
            touch(&temp.path().join("A/B").join(name));
        }
        let output = walk_all(temp.path());
        assert_eq!(output.dirs[0].cover.as_ref().map(|c| c.file_name.as_str()), Some("cover.png"));
    }

    #[test]
    fn root_states() {
        let temp = tempfile::tempdir().expect("temp dir");
        assert_eq!(probe_root(temp.path()), RootState::Empty);
        touch(&temp.path().join(".stfolder/marker"));
        assert_eq!(probe_root(temp.path()), RootState::Available);
        assert!(matches!(probe_root(&temp.path().join("missing")), RootState::Unavailable(_)));
    }

    #[cfg(unix)]
    #[test]
    fn link_loops_end() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        touch(&root.join("A/B/1-01. One.opus"));
        std::os::unix::fs::symlink(root, root.join("A/B/loop")).expect("symlink");
        std::os::unix::fs::symlink(root.join("A"), root.join("again")).expect("symlink");
        std::os::unix::fs::symlink(root.join("missing"), root.join("A/B/dangling.opus")).expect("symlink");

        let output = walk_all(root);
        // The loop back to the root is not followed; the link to `A` is followed once.
        let dirs: Vec<&str> = output.dirs.iter().map(|dir| dir.dir.as_str()).collect();
        assert_eq!(dirs, ["A/B", "again/B"]);
        // The dangling link is reported where it is seen: once per way into the folder.
        assert_eq!(output.problems.len(), 2);
        assert!(output.problems.iter().all(|problem| matches!(problem.kind, ProblemKind::UnreadableEntry(_))));
    }

    #[test]
    fn stamps_before_the_epoch_are_negative() {
        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("old.opus");
        touch(&path);
        let file = fs::File::options().write(true).open(&path).expect("open");
        if file.set_modified(UNIX_EPOCH - std::time::Duration::from_secs(10)).is_ok() {
            let stamp = stamp_of(&fs::metadata(&path).expect("metadata"));
            assert_eq!(stamp.mtime_ns, -10_000_000_000);
        }
    }
}
