//! The scanner: what a rescan looks at, how it decides which files to read again, and the
//! reading itself.
//!
//! A rescan walks the library roots (or only some folders), compares what it finds with
//! what is known by size and modification time, reads the tags of new and changed files in
//! parallel and forgets the files that are gone. Unreadable folders and files end up in a
//! list of problems; nothing here fails.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rayon::prelude::*;

use crate::assemble::{DirKey, FileRecord};
use crate::model::{EmbeddedPicture, FileStamp, Library, Sidecar};
use crate::names::is_within;
use crate::problem::{Problem, ProblemKind};
use crate::tags;
use crate::walk::{AudioEntry, DirListing, RootState, WalkOutput, Walker, probe_root};

/// How many files are read between two progress reports.
const READ_PROGRESS_STEP: usize = 32;

/// How a rescan behaves.
#[derive(Clone, Debug)]
pub struct ScanOptions {
    /// Number of threads for walking and reading. `None` uses two per CPU core (at most
    /// 32): a scan mostly waits for the disk.
    pub threads: Option<usize>,
    /// Read every file again, whether it looks changed or not.
    pub force: bool,
    /// A file modified less than this long before the scan is read again by the next
    /// rescan: on a file system with coarse timestamps, a write right after the scan would
    /// not change the modification time.
    pub settle_window: Duration,
}

impl Default for ScanOptions {
    fn default() -> ScanOptions {
        ScanOptions { threads: None, force: false, settle_window: Duration::from_secs(2) }
    }
}

/// Progress of a rescan, reported while it runs. Reports come from worker threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanProgress {
    /// Folders are being listed.
    Walking {
        /// Folders listed so far.
        dirs: usize,
        /// Audio files found so far.
        files: usize,
    },
    /// Tags of new and changed files are being read.
    Reading {
        /// Files read so far.
        done: usize,
        /// Files to read.
        total: usize,
    },
    /// The database and the snapshot are being written.
    Saving,
}

/// Numbers and timings of one rescan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanStats {
    /// Nothing differed from the known state: no file was opened, and nothing was written
    /// except a snapshot that [`set_cover_colours`](crate::LibraryStore::set_cover_colours)
    /// had left behind the library.
    pub unchanged: bool,
    /// Folders listed.
    pub dirs_walked: usize,
    /// Audio files found by the walk.
    pub files_found: usize,
    /// Files whose tags were read.
    pub files_read: usize,
    /// Files that are gone since the last scan.
    pub files_removed: usize,
    /// Time spent listing folders.
    pub walk_time: Duration,
    /// Time spent comparing the listing with the known state.
    pub compare_time: Duration,
    /// Time spent loading the known files from the database.
    pub load_time: Duration,
    /// Time spent reading tags.
    pub read_time: Duration,
    /// Time spent writing the database.
    pub store_time: Duration,
    /// Time spent building the model and the list of changes.
    pub build_time: Duration,
    /// Time spent writing the snapshot.
    pub snapshot_time: Duration,
    /// The whole rescan.
    pub total_time: Duration,
}

/// Which part of the library a rescan looks at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// Every root.
    All,
    /// These folders and everything below them: root position and relative path.
    Dirs(Vec<(u32, String)>),
}

impl Scope {
    /// A scope of folders, without repeats and without folders that lie inside others.
    pub(crate) fn dirs(mut dirs: Vec<(u32, String)>) -> Scope {
        dirs.sort();
        dirs.dedup();
        let mut kept: Vec<(u32, String)> = Vec::with_capacity(dirs.len());
        for (root, dir) in dirs {
            if !kept.iter().any(|(kept_root, kept_dir)| *kept_root == root && is_within(&dir, kept_dir)) {
                kept.push((root, dir));
            }
        }
        Scope::Dirs(kept)
    }

    /// Whether the folder is looked at.
    pub(crate) fn covers(&self, root: u32, dir: &str) -> bool {
        match self {
            Scope::All => true,
            Scope::Dirs(dirs) => {
                dirs.iter().any(|(scope_root, scope_dir)| *scope_root == root && is_within(dir, scope_dir))
            }
        }
    }
}

/// What a rescan does with a root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RootUse {
    /// Walk it; what the walk does not find is gone.
    Active,
    /// It cannot be reached right now: keep everything known about it.
    Offline,
    /// It duplicates another root: drop everything known under it.
    Excluded,
}

/// The roots the library knows albums or files in.
fn roots_with_content(library: &Library) -> HashSet<&Path> {
    library
        .albums
        .iter()
        .map(|album| album.root)
        .chain(library.unreadable.iter().map(|file| file.root))
        .filter_map(|root| library.roots.get(root as usize).map(PathBuf::as_path))
        .collect()
}

/// Why a root that is not nested in another cannot be walked now, or `None` if it can.
fn unavailable_reason(root: &Path, had_content: bool) -> Option<String> {
    match probe_root(root) {
        RootState::Available => None,
        // An empty folder where music used to be is most likely the mount point of a
        // drive that is not connected.
        RootState::Empty if had_content => Some("the folder is empty".to_string()),
        RootState::Empty => None,
        RootState::Unavailable(reason) => Some(reason),
    }
}

/// Which roots of `library` can be reached right now, in the order of
/// [`Library::roots`]: a root is unreachable when it is missing, cannot be listed, or is
/// empty where music used to be (the mount point of a drive that is not connected), the
/// same test a rescan makes before it walks. Only the roots themselves are looked at, so
/// it is cheap; a network share that does not answer may hold it up, as it would a scan.
pub fn available_roots(library: &Library) -> Vec<bool> {
    let with_content = roots_with_content(library);
    library.roots.iter().map(|root| unavailable_reason(root, with_content.contains(root.as_path())).is_none()).collect()
}

// The outermost folder owns the scan. For aliases of the same folder the first wins.
fn root_owner<'a>(roots: &'a [Option<PathBuf>], folder: &Path) -> Option<(usize, &'a Path)> {
    roots
        .iter()
        .enumerate()
        .filter_map(|(i, path)| Some((i, path.as_deref()?)))
        .filter(|(_, path)| folder.starts_with(path))
        .min_by_key(|(_, path)| path.as_os_str().len())
}

/// A single library folder to recheck across a slow operation, without retaining
/// the catalog or probing all the other drives again.
#[derive(Debug)]
pub struct RootProbe {
    selected: PathBuf,
    canonical: PathBuf,
    indexed: PathBuf,
    had_content: bool,
}

impl RootProbe {
    /// Resolve an absolute library folder off the UI thread. A folder with no
    /// entries of its own may be an alias or a child of another scanned root.
    pub fn new(library: &Library, selected: &Path) -> Option<Self> {
        let canonical = selected.canonicalize().ok()?;
        let known = |index: usize, relative: &Path| {
            library
                .albums
                .iter()
                .map(|a| (a.root, &a.dir))
                .chain(library.unreadable.iter().map(|f| (f.root, &f.dir)))
                .any(|(root, dir)| root as usize == index && Path::new(dir).starts_with(relative))
        };
        let mut indexed = selected.to_owned();
        let mut had_content =
            library.roots.iter().position(|root| root == selected).is_some_and(|index| known(index, Path::new("")));
        if !had_content && library.roots.iter().any(|root| root != selected) {
            let paths: Vec<_> = library.roots.iter().map(|root| root.canonicalize().ok()).collect();
            if let Some((index, path)) = root_owner(&paths, &canonical) {
                let relative = canonical.strip_prefix(path).ok()?;
                indexed = library.roots[index].join(relative);
                had_content = known(index, relative);
            }
        }
        Some(Self { selected: selected.to_owned(), canonical, indexed, had_content })
    }

    /// The folder must still resolve to the original path and pass the scan's mount check.
    pub fn available(&self) -> bool {
        self.selected.canonicalize().is_ok_and(|path| path == self.canonical)
            && (self.selected == self.indexed || self.indexed.canonicalize().is_ok_and(|path| path == self.canonical))
            && unavailable_reason(&self.canonical, self.had_content).is_none()
    }

    /// The resolved path, including any platform prefix.
    pub fn path(&self) -> &Path {
        &self.canonical
    }

    /// The path the next scan will use for files in this folder.
    pub fn indexed(&self) -> &Path {
        &self.indexed
    }
}

/// Decides what to do with each root.
pub(crate) fn check_roots(roots: &[PathBuf], library: &Library) -> (Vec<RootUse>, Vec<Problem>) {
    let mut problems = Vec::new();
    let with_content = roots_with_content(library);
    let canonical: Vec<Option<PathBuf>> = roots.iter().map(|root| fs::canonicalize(root).ok()).collect();

    let uses = roots
        .iter()
        .enumerate()
        .map(|(position, root)| {
            if canonical[position]
                .as_ref()
                .is_some_and(|path| root_owner(&canonical, path).is_some_and(|(i, _)| i != position))
            {
                problems.push(Problem { path: root.clone(), kind: ProblemKind::NestedRoot });
                return RootUse::Excluded;
            }
            let Some(reason) = unavailable_reason(root, with_content.contains(root.as_path())) else {
                return RootUse::Active;
            };
            problems.push(Problem { path: root.clone(), kind: ProblemKind::RootUnavailable(reason) });
            RootUse::Offline
        })
        .collect();
    (uses, problems)
}

/// Looks at the walked roots once more after the walk: a root that went away while it was
/// walked (a drive unplugged, a network share lost) is treated as offline, and what the
/// walk found in it is dropped, so that nothing known about it is forgotten.
pub(crate) fn recheck_roots(
    roots: &[PathBuf],
    library: &Library,
    uses: &mut [RootUse],
    walked: &mut WalkOutput,
    problems: &mut Vec<Problem>,
) {
    let with_content = roots_with_content(library);
    for (position, (root, root_use)) in roots.iter().zip(uses.iter_mut()).enumerate() {
        if *root_use != RootUse::Active {
            continue;
        }
        if let Some(reason) = unavailable_reason(root, with_content.contains(root.as_path())) {
            *root_use = RootUse::Offline;
            walked.forget_root(crate::model::index_u32(position));
            problems.push(Problem { path: root.clone(), kind: ProblemKind::RootUnavailable(reason) });
        }
    }
}

/// Only probe roots with failed reads. A successful walk followed by a
/// missing or empty mount point is not evidence of broken audio files.
pub(crate) fn disconnected(roots: &[PathBuf], records: &[FileRecord], problems: &mut Vec<Problem>) -> HashSet<u32> {
    let mut failed: HashSet<_> = records.iter().filter(|record| record.content.is_err()).map(|r| r.root).collect();
    failed.retain(|&index| {
        let root = &roots[index as usize];
        let reason = match probe_root(root) {
            RootState::Available => return false,
            RootState::Empty => "the folder is empty".to_string(),
            RootState::Unavailable(reason) => reason,
        };
        problems.push(Problem { path: root.clone(), kind: ProblemKind::RootUnavailable(reason) });
        true
    });
    failed
}

/// Whether a folder lies in one that could not be listed completely.
fn is_protected(failed: &[(u32, String)], root: u32, dir: &str) -> bool {
    failed.iter().any(|(failed_root, failed_dir)| *failed_root == root && is_within(dir, failed_dir))
}

/// Walks the part of the library the scope names, in the roots that can be walked.
pub(crate) fn walk_scope(
    roots: &[PathBuf],
    uses: &[RootUse],
    scope: &Scope,
    progress: &(dyn Fn(ScanProgress) + Sync),
) -> WalkOutput {
    let (dirs_done, files_seen) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let on_progress = |dirs: usize, files: usize| progress(ScanProgress::Walking { dirs, files });
    let starts: Vec<(u32, &str)> = match scope {
        Scope::All => (0..roots.len()).map(|position| (crate::model::index_u32(position), "")).collect(),
        Scope::Dirs(dirs) => dirs.iter().map(|(root, dir)| (*root, dir.as_str())).collect(),
    };
    let mut output = WalkOutput::default();
    for (root, dir) in starts {
        let (Some(path), Some(RootUse::Active)) = (roots.get(root as usize), uses.get(root as usize)) else { continue };
        let walker = Walker::new(root, path, &dirs_done, &files_seen, &on_progress);
        output.merge(walker.walk(dir));
    }
    progress(ScanProgress::Walking { dirs: output.dir_count, files: output.audio_count() });
    output
}

/// What the model knows about one file, for comparing with a listing.
struct KnownFile<'a> {
    name: &'a str,
    stamp: FileStamp,
    lyrics: Option<&'a Sidecar>,
    /// The file has to be read again whatever its stamp says.
    stale: bool,
    /// Nobody looked for an embedded picture in it.
    picture_unknown: bool,
    /// The file could not be read; the model keeps no lyrics file for it.
    unreadable: bool,
}

#[derive(Default)]
struct KnownDir<'a> {
    files: Vec<KnownFile<'a>>,
    /// The folder's cover file, if the folder has albums at all (`None` otherwise).
    cover: Option<Option<(&'a str, FileStamp)>>,
}

/// Whether the walk found exactly what the library already knows: the same files with the
/// same sizes and modification times, the same lyrics files and covers. If so, a rescan
/// has nothing to read and nothing to write.
///
/// Folders that could not be listed (`failed`) are taken to hold what the library knows
/// about them.
///
/// `library.roots` must be the roots that were walked.
pub(crate) fn matches_model(library: &Library, walked: &WalkOutput, scope: &Scope, uses: &[RootUse]) -> bool {
    let failed = walked.failed.as_slice();
    let in_scope = |root: u32, dir: &str| match uses.get(root as usize) {
        Some(RootUse::Active) => scope.covers(root, dir),
        Some(RootUse::Offline) => false,
        // Anything known under an excluded root has to go: that is a change.
        Some(RootUse::Excluded) | None => true,
    };
    let mut known: HashMap<(u32, &str), KnownDir<'_>> = HashMap::new();
    for album in &library.albums {
        if !in_scope(album.root, &album.dir) {
            continue;
        }
        let dir = known.entry((album.root, album.dir.as_str())).or_default();
        let cover_file = album.cover.as_ref().filter(|cover| !cover.embedded);
        dir.cover = Some(cover_file.map(|cover| (cover.file_name.as_str(), cover.stamp)));
        for track in library.tracks.get(album.track_range()).unwrap_or(&[]) {
            dir.files.push(KnownFile {
                name: &track.file_name,
                stamp: track.stamp,
                lyrics: track.lyrics.as_ref(),
                stale: track.unsettled,
                picture_unknown: track.picture == EmbeddedPicture::Unknown,
                unreadable: false,
            });
        }
    }
    for file in &library.unreadable {
        if in_scope(file.root, &file.dir) {
            known.entry((file.root, file.dir.as_str())).or_default().files.push(KnownFile {
                name: &file.file_name,
                stamp: file.stamp,
                lyrics: None,
                stale: false,
                picture_unknown: false,
                unreadable: true,
            });
        }
    }

    for listing in &walked.dirs {
        if is_protected(failed, listing.root, &listing.dir) {
            // Listed in part only: let the plan sort it out.
            return false;
        }
        let Some(mut dir) = known.remove(&(listing.root, listing.dir.as_str())) else { return false };
        if dir.files.len() != listing.audio.len() {
            return false;
        }
        dir.files.sort_by(|a, b| a.name.cmp(b.name));
        let listed_cover = listing.cover.as_ref().map(|cover| (cover.file_name.as_str(), cover.stamp));
        if dir.cover.is_some_and(|cover| cover != listed_cover) {
            return false;
        }
        let same_files = dir.files.iter().zip(&listing.audio).all(|(known, found)| {
            known.name == found.name
                && known.stamp == found.stamp
                && !known.stale
                && (known.unreadable || known.lyrics == found.lyrics.as_ref())
                && !(listing.cover.is_none() && known.picture_unknown)
        });
        if !same_files {
            return false;
        }
    }
    // Folders the library knows and the walk did not find are gone, unless they lie in a
    // folder that could not be listed.
    known.keys().all(|(root, dir)| is_protected(failed, *root, dir))
}

/// One file whose tags have to be read.
pub(crate) struct ReadJob {
    pub root: u32,
    pub dir: String,
    pub entry: AudioEntry,
    /// The folder has no cover file, so an embedded picture would be the cover.
    pub look_for_pictures: bool,
}

/// What a rescan does with every known and every found file.
#[derive(Default)]
pub(crate) struct Plan {
    /// Records to keep as they are stored.
    pub unchanged: Vec<FileRecord>,
    /// Records whose file is unchanged but whose lyrics file changed: to store again.
    pub updated: Vec<FileRecord>,
    /// Files to read.
    pub jobs: Vec<ReadJob>,
    /// Files that are gone: root, folder, name.
    pub removed: Vec<(u32, String, String)>,
    /// The cover file of every folder that has one.
    pub covers: HashMap<DirKey, Sidecar>,
}

/// Compares the stored records with a walk.
///
/// A stored file the walk did not find is gone, unless it lies in one of the `failed`
/// folders, which could not be listed completely: then it is kept as it is, with its
/// folder's cover.
pub(crate) fn plan(
    stored: Vec<FileRecord>,
    stored_covers: HashMap<DirKey, Sidecar>,
    walked: Vec<DirListing>,
    failed: &[(u32, String)],
    scope: &Scope,
    uses: &[RootUse],
    force: bool,
) -> Plan {
    let mut plan = Plan::default();
    let protected = |root: u32, dir: &str| is_protected(failed, root, dir);
    // Stored records inside the scope, by folder; the rest is kept or dropped right away.
    let mut scoped: HashMap<DirKey, Vec<FileRecord>> = HashMap::new();
    for record in stored {
        match uses.get(record.root as usize) {
            Some(RootUse::Active) if scope.covers(record.root, &record.dir) => {
                scoped.entry((record.root, record.dir.clone())).or_default().push(record);
            }
            Some(RootUse::Active | RootUse::Offline) => plan.unchanged.push(record),
            Some(RootUse::Excluded) | None => plan.removed.push((record.root, record.dir, record.name)),
        }
    }
    for ((root, dir), cover) in stored_covers {
        let kept = match uses.get(root as usize) {
            Some(RootUse::Active) => !scope.covers(root, &dir) || protected(root, &dir),
            Some(RootUse::Offline) => true,
            Some(RootUse::Excluded) | None => false,
        };
        if kept {
            plan.covers.insert((root, dir), cover);
        }
    }

    for listing in walked {
        let DirListing { root, dir, audio, cover } = listing;
        let look_for_pictures = cover.is_none();
        let listed_in_part = protected(root, &dir);
        let mut known = scoped.remove(&(root, dir.clone())).unwrap_or_default();
        known.sort_by(|a, b| b.name.cmp(&a.name));
        // Both lists are sorted by name; `known` backwards, so that its end is its start.
        for mut entry in audio {
            while known.last().is_some_and(|record| record.name < entry.name) {
                if let Some(gone) = known.pop() {
                    if listed_in_part {
                        plan.unchanged.push(gone);
                    } else {
                        plan.removed.push((gone.root, gone.dir, gone.name));
                    }
                }
            }
            let record = if known.last().is_some_and(|record| record.name == entry.name) { known.pop() } else { None };
            // A partial listing can miss an existing sidecar. Keep its identity
            // until a complete scan confirms removal, even when re-reading tags.
            if listed_in_part && entry.lyrics.is_none() {
                entry.lyrics = record.as_ref().and_then(|known| known.lyrics.clone());
            }
            let reusable = record.as_ref().is_some_and(|record| {
                let picture_missing = look_for_pictures
                    && record.content.as_ref().is_ok_and(|tags| tags.picture == EmbeddedPicture::Unknown);
                !force && record.stamp == entry.stamp && !record.unsettled && !picture_missing
            });
            match record {
                Some(mut record) if reusable => {
                    if record.lyrics == entry.lyrics {
                        plan.unchanged.push(record);
                    } else {
                        record.lyrics = entry.lyrics;
                        plan.updated.push(record);
                    }
                }
                _ => plan.jobs.push(ReadJob { root, dir: dir.clone(), entry, look_for_pictures }),
            }
        }
        if listed_in_part {
            plan.unchanged.extend(known);
        } else {
            plan.removed.extend(known.into_iter().map(|gone| (gone.root, gone.dir, gone.name)));
        }
        match cover {
            Some(cover) => {
                plan.covers.insert((root, dir), cover);
            }
            None if !listed_in_part => {
                plan.covers.remove(&(root, dir));
            }
            None => {}
        }
    }
    // Folders that were known and were not found: gone, or in a folder that could not
    // be listed.
    for ((root, dir), records) in scoped {
        if protected(root, &dir) {
            plan.unchanged.extend(records);
        } else {
            plan.removed.extend(records.into_iter().map(|gone| (gone.root, gone.dir, gone.name)));
        }
    }
    plan
}

/// Nanoseconds since the Unix epoch.
fn now_ns() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| i64::try_from(since.as_nanos()).unwrap_or(i64::MAX))
}

/// Reads the tags of the planned files in parallel. A file that cannot be read becomes a
/// record carrying the reason.
pub(crate) fn read_jobs(
    roots: &[PathBuf],
    jobs: Vec<ReadJob>,
    settle_window: Duration,
    progress: &(dyn Fn(ScanProgress) + Sync),
) -> Vec<FileRecord> {
    let total = jobs.len();
    let done = AtomicUsize::new(0);
    let started_ns = now_ns();
    let window_ns = i64::try_from(settle_window.as_nanos()).unwrap_or(i64::MAX);
    progress(ScanProgress::Reading { done: 0, total });
    let records = jobs
        .into_par_iter()
        .filter_map(|job| {
            let ReadJob { root, dir, entry, look_for_pictures } = job;
            let folder = roots.get(root as usize)?;
            let path = if dir.is_empty() { folder.join(&entry.name) } else { folder.join(&dir).join(&entry.name) };
            let content = tags::read_file(&path, entry.format, look_for_pictures).map_err(|error| error_text(&error));
            let finished = done.fetch_add(1, Ordering::Relaxed) + 1;
            if finished.is_multiple_of(READ_PROGRESS_STEP) {
                progress(ScanProgress::Reading { done: finished, total });
            }
            Some(FileRecord {
                root,
                dir,
                name: entry.name,
                stamp: entry.stamp,
                lyrics: entry.lyrics,
                unsettled: entry.stamp.mtime_ns.abs_diff(started_ns) < window_ns.unsigned_abs(),
                content,
            })
        })
        .collect();
    progress(ScanProgress::Reading { done: total, total });
    records
}

/// An error with its causes in one line.
fn error_text(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AudioInfo, Codec, FileFormat};
    use crate::tags::FileTags;

    fn stamp(size: u64) -> FileStamp {
        FileStamp { size, mtime_ns: 1_000, changed_ns: 1_000 }
    }

    fn entry(name: &str, size: u64) -> AudioEntry {
        AudioEntry { name: name.to_string(), format: FileFormat::Opus, stamp: stamp(size), lyrics: None }
    }

    fn record(root: u32, dir: &str, name: &str, size: u64) -> FileRecord {
        let audio =
            AudioInfo { codec: Codec::Opus, sample_rate: 48_000, bit_depth: None, bitrate_kbps: 96, channels: 2 };
        FileRecord {
            root,
            dir: dir.to_string(),
            name: name.to_string(),
            stamp: stamp(size),
            lyrics: None,
            unsettled: false,
            content: Ok(FileTags { picture: EmbeddedPicture::Absent, ..FileTags::empty(audio) }),
        }
    }

    fn listing(root: u32, dir: &str, audio: Vec<AudioEntry>) -> DirListing {
        DirListing { root, dir: dir.to_string(), audio, cover: None }
    }

    fn names(records: &[FileRecord]) -> Vec<&str> {
        let mut names: Vec<&str> = records.iter().map(|record| record.name.as_str()).collect();
        names.sort();
        names
    }

    #[test]
    fn scopes() {
        let scope = Scope::dirs(vec![
            (0, "A/B".to_string()),
            (0, "A".to_string()),
            (0, "A".to_string()),
            (1, "A/B".to_string()),
            (0, "C".to_string()),
        ]);
        assert_eq!(scope, Scope::Dirs(vec![(0, "A".to_string()), (0, "C".to_string()), (1, "A/B".to_string())]));
        assert!(scope.covers(0, "A/B/C"));
        assert!(scope.covers(1, "A/B"));
        assert!(!scope.covers(1, "A"));
        assert!(!scope.covers(0, "AB"));
        assert!(Scope::dirs(vec![(0, String::new()), (0, "A".to_string())]).covers(0, "Z"));
        assert!(Scope::All.covers(7, "anything"));
    }

    #[test]
    fn plan_sorts_files_into_unchanged_changed_new_and_gone() {
        let stored = vec![
            record(0, "A/B", "1.opus", 10),
            record(0, "A/B", "2.opus", 10),
            record(0, "A/B", "3.opus", 10),
            record(0, "A/Gone", "1.opus", 10),
        ];
        let walked = vec![listing(0, "A/B", vec![entry("1.opus", 10), entry("2.opus", 11), entry("4.opus", 10)])];
        let plan = plan(stored, HashMap::new(), walked, &[], &Scope::All, &[RootUse::Active], false);
        assert_eq!(names(&plan.unchanged), ["1.opus"]);
        assert!(plan.updated.is_empty());
        let mut jobs: Vec<&str> = plan.jobs.iter().map(|job| job.entry.name.as_str()).collect();
        jobs.sort();
        assert_eq!(jobs, ["2.opus", "4.opus"]);
        let mut removed = plan.removed.clone();
        removed.sort();
        assert_eq!(
            removed,
            [(0, "A/B".to_string(), "3.opus".to_string()), (0, "A/Gone".to_string(), "1.opus".to_string())]
        );
    }

    #[test]
    fn plan_keeps_what_is_outside_the_scope_or_offline() {
        let stored = vec![
            record(0, "A/B", "1.opus", 10),
            record(0, "A/C", "1.opus", 10),
            record(1, "X", "1.opus", 10),
            record(2, "Y", "1.opus", 10),
        ];
        let mut covers = HashMap::new();
        let cover = Sidecar { file_name: "cover.jpg".to_string(), stamp: stamp(5) };
        for key in [(0, "A/B"), (0, "A/C"), (1, "X"), (2, "Y")] {
            covers.insert((key.0, key.1.to_string()), cover.clone());
        }
        let scope = Scope::dirs(vec![(0, "A/B".to_string())]);
        let uses = [RootUse::Active, RootUse::Offline, RootUse::Excluded];
        let plan = plan(stored, covers, Vec::new(), &[], &scope, &uses, false);
        let kept: Vec<(u32, &str)> = plan.unchanged.iter().map(|record| (record.root, record.dir.as_str())).collect();
        assert_eq!(kept, [(0, "A/C"), (1, "X")]);
        let mut removed: Vec<(u32, &str)> = plan.removed.iter().map(|(root, dir, _)| (*root, dir.as_str())).collect();
        removed.sort();
        assert_eq!(removed, [(0, "A/B"), (2, "Y")]);
        let mut cover_dirs: Vec<&DirKey> = plan.covers.keys().collect();
        cover_dirs.sort();
        assert_eq!(cover_dirs, [&(0, "A/C".to_string()), &(1, "X".to_string())]);
    }

    #[test]
    fn incomplete_listings_do_not_detach_missing_lyrics() {
        let lyrics = Sidecar { file_name: "one.lrc".to_string(), stamp: stamp(30) };
        let mut track = record(0, "A", "one.opus", 10);
        track.lyrics = Some(lyrics.clone());
        let rescan = |size, failed: &[(u32, String)]| {
            let walked = vec![listing(0, "A", vec![entry("one.opus", size)])];
            plan(vec![track.clone()], HashMap::new(), walked, failed, &Scope::All, &[RootUse::Active], false)
        };
        let failed = [(0, "A".to_string())];
        let unchanged = rescan(10, &failed);
        assert!(unchanged.updated.is_empty());
        assert_eq!(unchanged.unchanged[0].lyrics.as_ref(), Some(&lyrics));
        let changed = rescan(20, &failed);
        assert_eq!(changed.jobs[0].entry.lyrics.as_ref(), Some(&lyrics));
        let complete = rescan(10, &[]);
        assert!(complete.updated[0].lyrics.is_none());
    }

    #[test]
    fn plan_keeps_what_lies_in_folders_that_could_not_be_listed() {
        let stored = vec![
            record(0, "A/Locked", "1.opus", 10),
            record(0, "A/Locked/CD2", "1.opus", 10),
            record(0, "A/Partial", "1.opus", 10),
            record(0, "A/Partial", "2.opus", 10),
            record(0, "A/Gone", "1.opus", 10),
        ];
        let mut covers = HashMap::new();
        let cover = Sidecar { file_name: "cover.jpg".to_string(), stamp: stamp(5) };
        covers.insert((0, "A/Locked".to_string()), cover.clone());
        covers.insert((0, "A/Gone".to_string()), cover);
        // "A/Locked" could not be listed at all; "A/Partial" only in part, missing "1.opus".
        let walked = vec![listing(0, "A/Partial", vec![entry("2.opus", 10)])];
        let failed = [(0, "A/Locked".to_string()), (0, "A/Partial".to_string())];
        let plan = plan(stored, covers, walked, &failed, &Scope::All, &[RootUse::Active], false);
        let kept: Vec<(&str, &str)> =
            plan.unchanged.iter().map(|record| (record.dir.as_str(), record.name.as_str())).collect();
        let mut kept = kept;
        kept.sort();
        assert_eq!(
            kept,
            [("A/Locked", "1.opus"), ("A/Locked/CD2", "1.opus"), ("A/Partial", "1.opus"), ("A/Partial", "2.opus")]
        );
        assert_eq!(plan.removed, [(0, "A/Gone".to_string(), "1.opus".to_string())]);
        assert!(plan.jobs.is_empty());
        assert_eq!(plan.covers.keys().collect::<Vec<_>>(), [&(0, "A/Locked".to_string())]);
    }

    #[test]
    fn plan_rereads_unsettled_forced_and_pictureless_files() {
        let mut unsettled = record(0, "A", "1.opus", 10);
        unsettled.unsettled = true;
        let mut unknown_picture = record(0, "A", "2.opus", 10);
        if let Ok(tags) = &mut unknown_picture.content {
            tags.picture = EmbeddedPicture::Unknown;
        }
        let stored = vec![unsettled, unknown_picture, record(0, "A", "3.opus", 10)];
        let walked = || vec![listing(0, "A", vec![entry("1.opus", 10), entry("2.opus", 10), entry("3.opus", 10)])];
        let planned = plan(stored.clone(), HashMap::new(), walked(), &[], &Scope::All, &[RootUse::Active], false);
        assert_eq!(names(&planned.unchanged), ["3.opus"]);
        assert_eq!(planned.jobs.len(), 2);
        assert!(planned.jobs.iter().all(|job| job.look_for_pictures));

        let forced = plan(stored.clone(), HashMap::new(), walked(), &[], &Scope::All, &[RootUse::Active], true);
        assert_eq!(forced.jobs.len(), 3);

        // With a cover file nobody needs the embedded picture.
        let mut with_cover = walked();
        with_cover[0].cover = Some(Sidecar { file_name: "cover.jpg".to_string(), stamp: stamp(5) });
        let planned = plan(stored, HashMap::new(), with_cover, &[], &Scope::All, &[RootUse::Active], false);
        assert_eq!(names(&planned.unchanged), ["2.opus", "3.opus"]);
        assert_eq!(planned.covers.len(), 1);
    }

    #[test]
    fn plan_notices_lyrics_that_come_and_go() {
        let stored = vec![record(0, "A", "1.opus", 10)];
        let mut found = entry("1.opus", 10);
        found.lyrics = Some(Sidecar { file_name: "1.lrc".to_string(), stamp: stamp(3) });
        let planned = plan(
            stored,
            HashMap::new(),
            vec![listing(0, "A", vec![found])],
            &[],
            &Scope::All,
            &[RootUse::Active],
            false,
        );
        assert!(planned.unchanged.is_empty() && planned.jobs.is_empty());
        assert_eq!(planned.updated.len(), 1);
        assert_eq!(planned.updated[0].lyrics.as_ref().map(|lyrics| lyrics.file_name.as_str()), Some("1.lrc"));
    }

    #[test]
    fn a_root_that_goes_away_during_the_walk_is_offline() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (stays, goes) = (temp.path().join("stays"), temp.path().join("goes"));
        fs::create_dir_all(&stays).expect("create");
        fs::write(stays.join("file"), b"x").expect("write");
        let roots = vec![stays.clone(), goes.clone()];
        let mut walked = WalkOutput {
            dirs: vec![listing(0, "A", vec![entry("1.opus", 1)]), listing(1, "B", vec![entry("1.opus", 1)])],
            failed: vec![(1, "C".to_string())],
            ..WalkOutput::default()
        };
        let mut uses = vec![RootUse::Active, RootUse::Active];
        let mut problems = Vec::new();
        // The second root was there when the walk started; now it is not.
        recheck_roots(&roots, &Library::default(), &mut uses, &mut walked, &mut problems);
        assert_eq!(uses, [RootUse::Active, RootUse::Offline]);
        assert_eq!(walked.dirs.iter().map(|dir| dir.root).collect::<Vec<_>>(), [0]);
        assert!(walked.failed.is_empty());
        assert_eq!(problems.len(), 1);
        assert!(problems[0].path == goes && matches!(problems[0].kind, ProblemKind::RootUnavailable(_)));
    }

    #[test]
    fn roots_that_cannot_be_walked() {
        let temp = tempfile::tempdir().expect("temp dir");
        let full = temp.path().join("full");
        let inner = full.join("inner");
        let empty = temp.path().join("empty");
        let missing = temp.path().join("missing");
        fs::create_dir_all(&inner).expect("create");
        fs::create_dir_all(&empty).expect("create");
        fs::write(full.join("file"), b"x").expect("write");
        fs::write(inner.join("file"), b"x").expect("write");

        let roots = vec![full.clone(), inner.clone(), empty.clone(), missing.clone(), full.clone()];
        let (uses, problems) = check_roots(&roots, &Library::default());
        assert_eq!(uses, [RootUse::Active, RootUse::Excluded, RootUse::Active, RootUse::Offline, RootUse::Excluded]);
        let kinds: Vec<(&Path, bool)> = problems
            .iter()
            .map(|problem| (problem.path.as_path(), matches!(problem.kind, ProblemKind::NestedRoot)))
            .collect();
        assert_eq!(kinds, [(inner.as_path(), true), (missing.as_path(), false), (full.as_path(), true)]);
    }

    #[test]
    fn error_chains_become_one_line() {
        let error = tags::ReadError::Open(std::io::Error::other("disk on fire"));
        assert_eq!(error_text(&error), "cannot open the file: disk on fire");
    }
}
