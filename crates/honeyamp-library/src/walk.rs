//! The directory walk: which audio files exist, with their sizes, modification times,
//! lyrics files and covers. Nothing is opened here; folders are listed in parallel.

use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use rayon::prelude::*;

use crate::model::{FileFormat, FileStamp, Sidecar};
use crate::names::{INCOMPLETE_MARKER, cover_rank, is_ignored, is_lrc, nfc, split_extension};
use crate::problem::{Problem, ProblemKind};

/// Folders nested deeper than this below a root are not entered. A music library is a few
/// levels deep; the limit only stops runaway trees.
const MAX_DEPTH: usize = 24;

/// How many folders are listed between two progress reports.
const PROGRESS_STEP: usize = 64;

/// Size, modification time and change time from file metadata.
pub(crate) fn stamp_of(metadata: &Metadata) -> FileStamp {
    let mtime_ns = match metadata.modified() {
        Ok(time) => match time.duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_nanos()).unwrap_or(i64::MAX),
            Err(before) => i64::try_from(before.duration().as_nanos()).map_or(i64::MIN, |ns| -ns),
        },
        Err(_) => 0,
    };
    FileStamp { size: metadata.len(), mtime_ns, changed_ns: changed_ns(metadata) }
}

/// The status change time (`ctime`) in nanoseconds since the Unix epoch.
#[cfg(unix)]
fn changed_ns(metadata: &Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    metadata.ctime().saturating_mul(1_000_000_000).saturating_add(metadata.ctime_nsec())
}

/// Other platforms have no change time that every write sets.
#[cfg(not(unix))]
fn changed_ns(_metadata: &Metadata) -> i64 {
    0
}

/// An audio file found by the walk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AudioEntry {
    pub name: String,
    pub format: FileFormat,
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
    /// Folders that could not be listed, or not completely: root index and relative
    /// path. What is known below them is kept, since the walk cannot tell whether it is
    /// still there.
    pub failed: Vec<(u32, String)>,
    /// Folders listed.
    pub dir_count: usize,
}

impl WalkOutput {
    /// Adds what another walk found.
    pub(crate) fn merge(&mut self, other: WalkOutput) {
        self.dirs.extend(other.dirs);
        self.problems.extend(other.problems);
        self.incomplete.extend(other.incomplete);
        self.failed.extend(other.failed);
        self.dir_count += other.dir_count;
    }

    /// Number of audio files found.
    pub(crate) fn audio_count(&self) -> usize {
        self.dirs.iter().map(|dir| dir.audio.len()).sum()
    }

    /// Drops everything found in one root.
    pub(crate) fn forget_root(&mut self, root: u32) {
        self.dirs.retain(|listing| listing.root != root);
        self.failed.retain(|(failed_root, _)| *failed_root != root);
    }
}

/// Whether a library root can be scanned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RootState {
    /// The folder exists and has entries.
    Available,
    /// The folder has no entries other than desktop metadata and the journal.
    Empty,
    /// The folder is missing or cannot be listed.
    Unavailable(String),
}

/// Looks at a root without walking it.
pub(crate) fn probe_root(root: &Path) -> RootState {
    match fs::read_dir(root) {
        Ok(entries) => {
            // Use the same evidence of a mounted drive as history sync.
            for entry in entries {
                match entry {
                    Ok(entry) if entry.file_name().to_str().is_some_and(crate::names::is_root_metadata) => {}
                    Ok(_) => return RootState::Available,
                    Err(error) => return RootState::Unavailable(error.to_string()),
                }
            }
            RootState::Empty
        }
        Err(error) => RootState::Unavailable(error.to_string()),
    }
}

/// Whether one of two paths lies inside the other (or they are the same).
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Shared state of one walk.
///
/// Symbolic links to folders are followed, with one rule that keeps the walk finite and
/// free of duplicates whatever order the folders are listed in: a link is not followed
/// when its target overlaps the root or the target of a link already followed on the
/// way down to it. Links into the library itself therefore add nothing (the folder is
/// walked where it really is), and a loop ends at its first turn. Two links to the same
/// folder outside the library are both followed, so that folder shows up twice.
pub(crate) struct Walker<'a> {
    root_index: u32,
    root: &'a Path,
    /// The real path of the root, if it can be resolved.
    real_root: Option<PathBuf>,
    dirs_done: &'a AtomicUsize,
    files_seen: &'a AtomicUsize,
    on_progress: &'a (dyn Fn(usize, usize) + Sync),
}

/// What [`Walker::start`] found out about the folder a walk starts in.
enum Start {
    /// The folder is excluded: ignored, below an incomplete album, or reached through a
    /// link the full walk does not follow.
    Excluded,
    /// The folder is walked; these are the targets of the links on the way to it.
    Walk(Vec<PathBuf>),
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
        let real_root = fs::canonicalize(root).ok();
        Walker { root_index, root, real_root, dirs_done, files_seen, on_progress }
    }

    /// Walks the folder `dir` (relative to the root, empty for the root) and everything
    /// below it. The result is the part of a walk of the whole root that lies in `dir`.
    ///
    /// A start folder that is ignored, lies below an ignored folder or below a folder with
    /// the incomplete marker, is reached through a link the walk does not follow, or does
    /// not exist any more, yields nothing: for the library its content does not exist.
    pub(crate) fn walk(&self, dir: &str) -> WalkOutput {
        let mut output = WalkOutput::default();
        let Start::Walk(links) = self.start(dir) else { return output };
        let abs = if dir.is_empty() { self.root.to_path_buf() } else { self.root.join(dir) };
        let depth = crate::names::depth(dir);
        self.walk_dir(&abs, dir, depth, !dir.is_empty(), &links, &mut output);
        output.dirs.sort_by(|a, b| a.dir.cmp(&b.dir));
        output
    }

    fn start(&self, dir: &str) -> Start {
        let mut links = Vec::new();
        if dir.is_empty() {
            return Start::Walk(links);
        }
        let mut abs = self.root.to_path_buf();
        let components: Vec<&str> = dir.split('/').collect();
        for (i, component) in components.iter().enumerate() {
            if is_ignored(component) {
                return Start::Excluded;
            }
            abs.push(component);
            if fs::symlink_metadata(&abs).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
                match fs::canonicalize(&abs) {
                    Ok(target) if self.may_follow(&target, &links) => links.push(target),
                    // A link the walk would not follow, or one that leads nowhere.
                    _ => return Start::Excluded,
                }
            }
            // The marker in the start folder itself is noticed when the folder is listed.
            if i + 1 < components.len() && abs.join(INCOMPLETE_MARKER).exists() {
                return Start::Excluded;
            }
        }
        Start::Walk(links)
    }

    /// Whether a link to `target` is followed, given the targets of the links followed on
    /// the way to it.
    fn may_follow(&self, target: &Path, links: &[PathBuf]) -> bool {
        self.real_root.as_deref().is_some_and(|root| !overlaps(target, root))
            && !links.iter().any(|followed| overlaps(target, followed))
    }

    fn walk_dir(
        &self,
        abs: &Path,
        rel: &str,
        depth: usize,
        may_be_gone: bool,
        links: &[PathBuf],
        output: &mut WalkOutput,
    ) {
        let subdirs = self.list_dir(abs, rel, may_be_gone, links, output);
        if subdirs.is_empty() {
            return;
        }
        if depth >= MAX_DEPTH {
            output.problems.push(Problem { path: abs.to_path_buf(), kind: ProblemKind::TooDeep });
            return;
        }
        let children: Vec<WalkOutput> = subdirs
            .into_par_iter()
            .map(|subdir| {
                let mut child = WalkOutput::default();
                let child_links = match subdir.link_target {
                    Some(target) => [links, &[target]].concat(),
                    None => links.to_vec(),
                };
                self.walk_dir(&subdir.abs, &subdir.rel, depth + 1, false, &child_links, &mut child);
                child
            })
            .collect();
        children.into_iter().for_each(|child| output.merge(child));
    }

    /// Lists one folder, adds its listing to `output` and returns its sub-folders.
    fn list_dir(
        &self,
        abs: &Path,
        rel: &str,
        may_be_gone: bool,
        links: &[PathBuf],
        output: &mut WalkOutput,
    ) -> Vec<Subdir> {
        let entries = match fs::read_dir(abs) {
            Ok(entries) => entries,
            Err(error) => {
                if !(may_be_gone && error.kind() == std::io::ErrorKind::NotFound) {
                    let kind = ProblemKind::UnreadableDir(error.to_string());
                    output.problems.push(Problem { path: abs.to_path_buf(), kind });
                    output.failed.push((self.root_index, rel.to_string()));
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
        // Whether something in the folder could not be looked at: then the listing may
        // miss files that are still there.
        let mut partial = false;

        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    let kind = ProblemKind::UnreadableDir(error.to_string());
                    output.problems.push(Problem { path: abs.to_path_buf(), kind });
                    partial = true;
                    continue;
                }
            };
            let name = match entry.file_name().into_string() {
                Ok(name) => name,
                Err(raw) => {
                    if !is_ignored(&raw.to_string_lossy()) {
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
            let format = extension.and_then(FileFormat::from_extension);
            let wanted_file = format.is_some() || is_lrc(&name) || cover_rank(&name).is_some();

            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    let kind = ProblemKind::UnreadableEntry(error.to_string());
                    output.problems.push(Problem { path: entry.path(), kind });
                    partial = true;
                    continue;
                }
            };
            // The metadata of a link's target; a link that leads nowhere is skipped.
            let linked = if file_type.is_symlink() {
                match fs::metadata(entry.path()) {
                    Ok(target) => Some(target),
                    Err(error) => {
                        if wanted_file {
                            let kind = ProblemKind::UnreadableEntry(error.to_string());
                            output.problems.push(Problem { path: entry.path(), kind });
                        }
                        continue;
                    }
                }
            } else {
                None
            };
            let is_dir = linked.as_ref().map_or(file_type.is_dir(), Metadata::is_dir);

            if is_dir {
                let link_target = if linked.is_some() {
                    match fs::canonicalize(entry.path()) {
                        Ok(target) if self.may_follow(&target, links) => Some(target),
                        _ => continue,
                    }
                } else {
                    None
                };
                let child_rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                subdirs.push(Subdir { abs: entry.path(), rel: child_rel, link_target });
                continue;
            }
            if !wanted_file {
                continue;
            }
            let metadata = match linked.map(Ok).unwrap_or_else(|| entry.metadata()) {
                Ok(metadata) => metadata,
                // Gone since the folder was listed.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    let kind = ProblemKind::UnreadableEntry(error.to_string());
                    output.problems.push(Problem { path: entry.path(), kind });
                    partial = true;
                    continue;
                }
            };
            if !metadata.is_file() {
                // A named pipe would block whoever opens it; a socket or device is no file.
                output.problems.push(Problem { path: entry.path(), kind: ProblemKind::NotAFile });
                continue;
            }
            let stamp = stamp_of(&metadata);
            if let Some(format) = format {
                audio.push(AudioEntry { name, format, stamp, lyrics: None });
            } else if let Some(rank) = cover_rank(&name) {
                if cover
                    .as_ref()
                    .is_none_or(|(best, old)| rank < *best || (rank == *best && preferred_name(&name, &old.file_name)))
                {
                    cover = Some((rank, Sidecar { file_name: name, stamp }));
                }
            } else {
                let key = nfc(stem).into_owned();
                if lyrics.get(&key).is_none_or(|old| preferred_name(&name, &old.file_name)) {
                    lyrics.insert(key, Sidecar { file_name: name, stamp });
                }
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
        if partial {
            output.failed.push((self.root_index, rel.to_string()));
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
}

/// Equal-rank files can coexist on case-sensitive drives. Prefer the usual
/// lowercase extension, then the same name regardless of directory order.
fn preferred_name(candidate: &str, previous: &str) -> bool {
    let uppercase = |s: &str| s.bytes().any(|byte| byte.is_ascii_uppercase());
    let rank = |name: &str| (split_extension(name).1.is_some_and(uppercase), uppercase(name));
    (rank(candidate), candidate) < (rank(previous), previous)
}

/// A sub-folder to walk.
struct Subdir {
    abs: PathBuf,
    rel: String,
    /// The real path of the folder when it is reached through a link.
    link_target: Option<PathBuf>,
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

    fn dirs(output: &WalkOutput) -> Vec<&str> {
        output.dirs.iter().map(|dir| dir.dir.as_str()).collect()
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
        assert!(output.failed.is_empty());
        assert_eq!(output.dirs.len(), 2);
        let artist = &output.dirs[0];
        assert_eq!((artist.dir.as_str(), names(artist)), ("The Tin Foxes", vec!["loose.MP3"]));
        assert_eq!(artist.audio[0].format, FileFormat::Mp3);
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
    fn skips_syncthing_leftovers_and_incomplete_albums_silently() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        touch(&root.join("A/2001 - Ready/1-01. One.opus"));
        touch(&root.join("A/2001 - Ready/.syncthing.1-02. Two.opus.tmp"));
        touch(&root.join("A/2001 - Ready/~syncthing~1-03. Three.opus.tmp"));
        touch(&root.join("A/2001 - Ready/1-01. One.sync-conflict-20260101-101010-ABCDEFG.opus"));
        touch(&root.join("A/2001 - Ready/._1-01. One.opus"));
        touch(&root.join("A/2001 - Ready/.DS_Store"));
        touch(&root.join("A/2002 - Half/1-01. One.opus"));
        touch(&root.join("A/2002 - Half/CD2/2-01. Deep.opus"));
        touch(&root.join("A/2002 - Half").join(INCOMPLETE_MARKER));
        touch(&root.join(".stversions/A/2001 - Ready/1-01. One.opus"));
        touch(&root.join(".stfolder/marker"));
        touch(&root.join(".Trash-1000/files/1-01. One.opus"));
        touch(&root.join(".Spotlight-V100/Store/1-01. One.opus"));

        let output = walk_all(root);
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        assert_eq!(output.dirs.len(), 1);
        assert_eq!(names(&output.dirs[0]), ["1-01. One.opus"]);
        assert_eq!(output.incomplete, [root.join("A/2002 - Half")]);
    }

    #[test]
    fn names_with_a_leading_dot_are_music_like_any_other() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        touch(&root.join("...And the Tin Foxes/2002 - Source/1-01. One.opus"));
        touch(&root.join(".38 Calibre/2001 - Ready/1-01. One.opus"));
        touch(&root.join(".38 Calibre/2001 - Ready/.1-02. Dotted Track.flac"));

        let output = walk_all(root);
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        assert_eq!(dirs(&output), ["...And the Tin Foxes/2002 - Source", ".38 Calibre/2001 - Ready"]);
        assert_eq!(names(&output.dirs[1]), [".1-02. Dotted Track.flac", "1-01. One.opus"]);
        let (done, seen) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let walker = Walker::new(0, root, &done, &seen, &|_, _| {});
        assert_eq!(dirs(&walker.walk("...And the Tin Foxes")), ["...And the Tin Foxes/2002 - Source"]);
    }

    #[test]
    fn a_scoped_walk_respects_what_lies_above_it() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        touch(&root.join("A/2002 - Half/CD2/2-01. Deep.opus"));
        touch(&root.join("A/2002 - Half").join(INCOMPLETE_MARKER));
        touch(&root.join("A/2003 - Whole/CD1/1-01. One.opus"));
        touch(&root.join(".stversions/A/1-01. One.opus"));
        touch(&root.join(".Trashes/A/1-01. One.opus"));

        let (dirs, files) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let walker = Walker::new(3, root, &dirs, &files, &|_, _| {});
        assert!(walker.walk("A/2002 - Half/CD2").dirs.is_empty());
        assert!(walker.walk("A/2002 - Half").dirs.is_empty());
        assert!(walker.walk(".stversions/A").dirs.is_empty());
        assert!(walker.walk(".Trashes/A").dirs.is_empty());
        let gone = walker.walk("A/2004 - Gone");
        assert!(gone.dirs.is_empty() && gone.problems.is_empty() && gone.failed.is_empty());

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
    fn sidecar_ties_do_not_depend_on_directory_order() {
        for (preferred, other) in
            [("cover.jpg", "COVER.JPG"), ("cover.jpg", "Cover.jpg"), ("Song.lrc", "Song.LRC"), ("A.lrc", "B.lrc")]
        {
            assert!(preferred_name(preferred, other));
            assert!(!preferred_name(other, preferred));
            assert!(!preferred_name(preferred, preferred));
        }
    }

    #[test]
    fn case_variants_pick_the_same_sidecars_when_both_exist() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        touch(&root.join("One.flac"));
        touch(&root.join("One.LRC"));
        touch(&root.join("Cover.jpg"));
        if root.join("cover.jpg").exists() {
            return; // A case-insensitive volume cannot hold both files.
        }
        touch(&root.join("cover.jpg"));
        touch(&root.join("One.lrc"));
        let output = walk_all(root);
        let album = &output.dirs[0];
        assert_eq!(album.cover.as_ref().unwrap().file_name, "cover.jpg");
        assert_eq!(album.audio[0].lyrics.as_ref().unwrap().file_name, "One.lrc");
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
        touch(&temp.path().join(".honeyamp/history/ab/play.json"));
        assert_eq!(probe_root(temp.path()), RootState::Empty);
        for file in [".DS_Store", "Thumbs.db", "DESKTOP.INI", ".directory", "._cover.jpg", ".Trash-1000/file"] {
            touch(&temp.path().join(file));
            assert_eq!(probe_root(temp.path()), RootState::Empty);
        }
        touch(&temp.path().join(".stfolder/marker"));
        assert_eq!(probe_root(temp.path()), RootState::Available);
        assert!(matches!(probe_root(&temp.path().join("missing")), RootState::Unavailable(_)));
    }

    #[cfg(unix)]
    #[test]
    fn links_into_the_library_and_loops_add_nothing() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        touch(&root.join("A/B/1-01. One.opus"));
        std::os::unix::fs::symlink(root, root.join("A/B/loop")).expect("symlink");
        std::os::unix::fs::symlink(root.join("A"), root.join("again")).expect("symlink");
        std::os::unix::fs::symlink(root.join("A/B"), root.join("A/B/self")).expect("symlink");
        std::os::unix::fs::symlink(root.join("missing"), root.join("A/B/dangling.opus")).expect("symlink");

        let output = walk_all(root);
        assert_eq!(dirs(&output), ["A/B"], "every folder is walked once, where it really is");
        assert_eq!(output.problems.len(), 1, "the dangling link: {:?}", output.problems);
        assert!(matches!(output.problems[0].kind, ProblemKind::UnreadableEntry(_)));
        assert!(output.failed.is_empty(), "a dangling link does not make the listing partial");
    }

    #[cfg(unix)]
    #[test]
    fn links_to_outside_folders_are_followed_the_same_way_every_time() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (root, outside) = (temp.path().join("root"), temp.path().join("outside"));
        touch(&outside.join("2007 - X/1-01. One.opus"));
        // A loop inside the linked folder, and a link from it to a sibling inside it.
        std::os::unix::fs::symlink(&outside, outside.join("2007 - X/back")).expect("symlink");
        fs::create_dir_all(outside.join("Other")).expect("create");
        std::os::unix::fs::symlink(outside.join("2007 - X"), outside.join("Other/sideways")).expect("symlink");
        for artist in ["A", "B"] {
            for pad in 0..20 {
                fs::create_dir_all(root.join(artist).join(format!("pad {pad}"))).expect("create");
            }
            std::os::unix::fs::symlink(&outside, root.join(artist).join("link")).expect("symlink");
        }

        let first = walk_all(&root);
        assert_eq!(dirs(&first), ["A/link/2007 - X", "B/link/2007 - X"], "each link is followed, loops are not");
        for _ in 0..10 {
            assert_eq!(dirs(&walk_all(&root)), dirs(&first));
        }
        // A walk of one folder finds what the whole walk found there.
        let (done, seen) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let walker = Walker::new(0, &root, &done, &seen, &|_, _| {});
        assert_eq!(dirs(&walker.walk("B/link")), ["B/link/2007 - X"]);
        assert!(walker.walk("B/link/2007 - X/back").dirs.is_empty(), "the loop is not entered from inside either");
        assert!(walker.walk("B/link/Other/sideways").dirs.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn entries_that_are_not_files_are_reported_not_opened() {
        let temp = tempfile::tempdir().expect("temp dir");
        let album = temp.path().join("A/2001 - B");
        touch(&album.join("1-01. One.opus"));
        let status = std::process::Command::new("mkfifo").arg(album.join("1-02. Pipe.opus")).status();
        assert!(status.is_ok_and(|status| status.success()), "mkfifo must work on this system");
        let _socket = std::os::unix::net::UnixListener::bind(album.join("cover.jpg")).expect("bind a socket");

        let output = walk_all(temp.path());
        assert_eq!(names(&output.dirs[0]), ["1-01. One.opus"]);
        assert_eq!(output.dirs[0].cover, None);
        let mut reported: Vec<PathBuf> = output
            .problems
            .iter()
            .filter(|problem| problem.kind == ProblemKind::NotAFile)
            .map(|problem| problem.path.clone())
            .collect();
        reported.sort();
        assert_eq!(reported, [album.join("1-02. Pipe.opus"), album.join("cover.jpg")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_listed_is_marked_failed() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().expect("temp dir");
        let locked = temp.path().join("A/2001 - Locked");
        touch(&locked.join("1-01. One.opus"));
        touch(&temp.path().join("A/2002 - Open/1-01. One.opus"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("lock");
        let readable_anyway = fs::read_dir(&locked).is_ok();
        let output = walk_all(temp.path());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
        if readable_anyway {
            // Running with privileges that ignore permissions: nothing to see.
            return;
        }
        assert_eq!(dirs(&output), ["A/2002 - Open"]);
        assert_eq!(output.failed, [(0, "A/2001 - Locked".to_string())]);
        assert!(matches!(output.problems[0].kind, ProblemKind::UnreadableDir(_)));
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

    #[cfg(unix)]
    #[test]
    fn a_rewrite_that_restores_size_and_time_changes_the_stamp() {
        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("1-01. One.flac");
        fs::write(&path, b"original tags").expect("write");
        let before = stamp_of(&fs::metadata(&path).expect("metadata"));
        let modified = fs::metadata(&path).and_then(|metadata| metadata.modified()).expect("mtime");
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&path, b"retagged tags").expect("rewrite");
        fs::File::options().write(true).open(&path).and_then(|file| file.set_modified(modified)).expect("restore");
        let after = stamp_of(&fs::metadata(&path).expect("metadata"));
        assert_eq!((after.size, after.mtime_ns), (before.size, before.mtime_ns));
        assert_ne!(after, before, "the change time gives the rewrite away");
    }
}
