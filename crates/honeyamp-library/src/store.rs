//! The library store: the model in memory, its snapshot and its database on disk, and
//! the rescans that keep them in step with the music folders.
//!
//! Three layers hold the same knowledge, each rebuildable from the one before:
//!
//! 1. The music files. Read-only, always: nothing in this crate writes into a library
//!    folder.
//! 2. The SQLite database `library.sqlite`: one row per audio file with everything read
//!    from it. The store of record; only new and changed files are ever read again.
//! 3. The snapshot `library.snapshot`: the finished model in one flat file, which is all
//!    that is read at startup.
//!
//! Both files live in the cache folder the caller names. Either may be missing, damaged or
//! written by another version: the snapshot is then rebuilt from the database, the
//! database from the files.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::assemble::{FileRecord, assemble};
use crate::db::{Db, Delta, Stored, is_damage};
use crate::diff::{Changes, diff};
use crate::error::{Error, Result};
use crate::ids::TrackKey;
use crate::model::{CoverKey, Library, Rgb, index_u32};
use crate::problem::{Problem, ProblemKind};
use crate::scan::{self, ScanOptions, ScanProgress, ScanStats, Scope};
use crate::snapshot::{self, Format, SnapshotError};
use crate::versions::{SavedRecording, TrackVersions};

/// The most threads a scan starts when the caller does not say how many.
const MAX_SCAN_THREADS: usize = 32;

const DATABASE_FILE: &str = "library.sqlite";
const SNAPSHOT_FILE: &str = "library.snapshot";

/// Layout of the library snapshot: raised with every change to the model's types. A test
/// pins the encoding so that such a change cannot go unnoticed.
const SNAPSHOT_LAYOUT: u32 = 5;

/// The library snapshot's format. Its version combines the layout with the versions of
/// the rules that build the model and of the tag reader (each below 256), so that a
/// snapshot made by other rules is not used: the model is then built afresh.
const SNAPSHOT_FORMAT: Format = Format {
    magic: *b"HNYLIBRY",
    version: (SNAPSHOT_LAYOUT << 16) | (crate::assemble::RULES_VERSION << 8) | crate::tags::READER_VERSION,
};

/// Where the library came from when the store was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenSource {
    /// From the snapshot: the fast path.
    Snapshot,
    /// The snapshot was missing or unusable; the model was rebuilt from the database.
    Database,
    /// Neither held anything: the library is empty until the first scan.
    Empty,
}

/// How opening the store went.
#[derive(Clone, Debug)]
pub struct OpenReport {
    /// Where the library came from.
    pub source: OpenSource,
    /// What had to be rebuilt and why, in plain words. Empty on a normal start.
    pub notes: Vec<String>,
    /// How long opening took.
    pub elapsed: Duration,
}

/// The result of a rescan.
#[derive(Clone, Debug)]
pub struct ScanOutcome {
    /// The library after the rescan.
    pub library: Arc<Library>,
    /// The library before the rescan; the old positions in `changes` refer to it.
    pub previous: Arc<Library>,
    /// What changed.
    pub changes: Changes,
    /// Everything that could not be used: folders and files this rescan stumbled over, and
    /// every audio file known to be unreadable.
    pub problems: Vec<Problem>,
    /// Album folders skipped because they carry the incomplete marker.
    pub incomplete_albums: Vec<PathBuf>,
    /// Trouble with the cache files, in plain words: a database that had to be started
    /// afresh, a file that could not be written. The library in memory is complete all the
    /// same; the next start just has more to do.
    pub cache_errors: Vec<String>,
    /// Numbers and timings.
    pub stats: ScanStats,
}

/// The library and its cache.
///
/// Dropping the store writes the snapshot if [`set_cover_colours`](Self::set_cover_colours)
/// changed the library since it was last written; [`flush`](Self::flush) does that
/// explicitly and reports errors.
pub struct LibraryStore {
    cache_dir: PathBuf,
    versions: TrackVersions,
    versions_changed: bool,
    saved: RecordingHistory,
    /// The roots to scan. They differ from the library's roots between a call to
    /// [`LibraryStore::set_roots`] and the next rescan.
    roots: Vec<PathBuf>,
    library: Arc<Library>,
    /// The database, opened when it is first needed.
    db: Option<Db>,
    /// The library in memory is newer than its snapshot.
    snapshot_stale: bool,
    /// The last rescan could not write its changes to the database, so the database is
    /// older than the library in memory. The next rescan walks everything and plans
    /// against the database, which writes the missing changes.
    database_behind: bool,
}

type Recordings = Vec<(TrackKey, SavedRecording)>;

/// Saved FLAC identities used when a scan encounters new files. A profile
/// that was busy at startup may also have reservations missing from the cache.
#[derive(Default)]
pub struct RecordingProfile {
    /// Recordings known to share a name with another master.
    pub versions: TrackVersions,
    /// FLACs still used by the queue, playlists and other saved data.
    pub tracks: Vec<(TrackKey, SavedRecording)>,
}

// Keep warm, unchanged scans off the profile database. A changed scan needs
// the same evidence as a full rebuild if a file was absent on the last scan.
enum RecordingHistory {
    Unread(Box<dyn FnOnce() -> Option<RecordingProfile> + Send>),
    Busy { previous: Arc<Library>, versions: TrackVersions },
    Ready(Recordings),
}

impl RecordingHistory {
    fn load(&mut self, previous: &Arc<Library>, versions: &mut TrackVersions) -> &[(TrackKey, SavedRecording)] {
        if matches!(self, Self::Unread(_))
            && let Self::Unread(read) = std::mem::replace(self, Self::Ready(Vec::new()))
        {
            *self = match read() {
                Some(mut profile) => {
                    profile.versions.include_cached(versions);
                    *versions = profile.versions;
                    Self::Ready(profile.tracks)
                }
                None => Self::Busy { previous: previous.clone(), versions: versions.clone() },
            };
        }
        match self {
            Self::Ready(entries) => entries,
            _ => &[],
        }
    }
}

impl LibraryStore {
    /// Opens the library kept in `cache_dir`, creating the folder if needed.
    ///
    /// Reads only the snapshot when there is a usable one, which takes a few milliseconds
    /// and touches neither the database nor the music. Nothing is checked against the
    /// music folders here: call [`rescan`](LibraryStore::rescan) afterwards, typically in
    /// the background once the user interface is up.
    ///
    /// # Errors
    ///
    /// Fails when the cache folder cannot be created, or when there is no usable snapshot
    /// and the database cannot be used (created, or read while another connection holds
    /// it locked). Missing, damaged and outdated cache files are rebuilt.
    pub fn open(cache_dir: impl Into<PathBuf>) -> Result<(LibraryStore, OpenReport)> {
        Self::open_with_versions(cache_dir, TrackVersions::default)
    }

    /// Like [`Self::open`], preserving the original FLAC masters if the
    /// index has to be rebuilt. Load the snapshot in parallel with the profile.
    ///
    /// # Errors
    ///
    /// See [`Self::open`].
    pub fn open_with_versions(
        cache_dir: impl Into<PathBuf>,
        versions: impl FnOnce() -> TrackVersions,
    ) -> Result<(LibraryStore, OpenReport)> {
        Self::open_with_profile(cache_dir, versions, || Some(RecordingProfile::default()))
    }

    /// Like [`Self::open_with_versions`], but also consult the recordings
    /// kept by the listener when assembling fresh file tags. Return `None`
    /// from `recordings` for a busy profile, then call [`Self::resume_rebuild`].
    ///
    /// # Errors
    ///
    /// See [`Self::open`].
    pub fn open_with_profile(
        cache_dir: impl Into<PathBuf>,
        versions: impl FnOnce() -> TrackVersions,
        recordings: impl FnOnce() -> Option<RecordingProfile> + Send + 'static,
    ) -> Result<(LibraryStore, OpenReport)> {
        let started = Instant::now();
        let cache_dir = cache_dir.into();
        std::fs::create_dir_all(&cache_dir).map_err(|source| Error::CacheDir { path: cache_dir.clone(), source })?;
        let mut store = LibraryStore {
            cache_dir,
            versions: TrackVersions::default(),
            versions_changed: false,
            saved: RecordingHistory::Unread(Box::new(recordings)),
            roots: Vec::new(),
            library: Arc::default(),
            db: None,
            snapshot_stale: false,
            database_behind: false,
        };
        let mut notes = Vec::new();

        let snapshot = snapshot::read::<(Library, TrackVersions)>(&store.snapshot_path(), SNAPSHOT_FORMAT);
        let mut profile = versions();
        if let Ok((_, cached)) = &snapshot {
            store.versions_changed = profile.include_cached(cached);
        }
        store.versions = profile;
        let source = match snapshot {
            Ok((library, cached)) if cached == store.versions => {
                store.library = Arc::new(library);
                OpenSource::Snapshot
            }
            other => {
                if let Err(error) = other
                    && !matches!(error, SnapshotError::Missing)
                {
                    notes.push(format!("the library snapshot was not used: {error}"));
                }
                let stored = store.load_stored(&mut notes)?;
                if stored.roots.is_empty() && stored.files.is_empty() {
                    OpenSource::Empty
                } else {
                    let Stored { roots, files, covers, colours } = stored;
                    let mut library = assemble(roots, files, &covers, &colours);
                    let saved = store.saved.load(&store.library, &mut store.versions);
                    store.versions_changed |= store.versions.assign(&store.library, &mut library, saved);
                    store.library = Arc::new(library);
                    if let Err(error) = store.write_snapshot() {
                        notes.push(error.to_string());
                    }
                    OpenSource::Database
                }
            }
        };
        store.roots = store.library.roots.clone();
        Ok((store, OpenReport { source, notes, elapsed: started.elapsed() }))
    }

    /// Whether a cold rebuild still needs access to the saved recordings.
    pub fn waiting_for_profile(&self) -> bool {
        matches!(self.saved, RecordingHistory::Busy { .. })
    }

    /// The profile became readable. The next scan reuses the database's
    /// file tags, but never transfers user data from the provisional keys.
    pub fn resume_rebuild(&mut self, profile: RecordingProfile) {
        let RecordingProfile { mut versions, tracks } = profile;
        if let RecordingHistory::Busy { previous, versions: cached } = &self.saved {
            self.versions_changed = versions.include_cached(cached);
            self.versions = versions;
            self.library = previous.clone();
            self.saved = RecordingHistory::Ready(tracks);
            self.snapshot_stale = false;
            // A second change could have undone the first while the database
            // was locked. Compare the walk with the files on disk either way.
            self.database_behind = true;
        }
    }

    /// Recover title edits when the previous scan had no songs. A warm
    /// scan can use the more complete evidence in [`Changes::key_moves`].
    pub fn recording_moves(&self) -> Vec<(TrackKey, TrackKey)> {
        match &self.saved {
            RecordingHistory::Ready(saved) => SavedRecording::corrections(saved, &self.library),
            _ => Vec::new(),
        }
    }

    /// Save these choices with the profile, separately from the rebuildable index.
    /// Returns a value only once per batch of new conflicts.
    pub fn take_version_changes(&mut self) -> Option<TrackVersions> {
        (!self.waiting_for_profile() && std::mem::take(&mut self.versions_changed)).then(|| self.versions.clone())
    }

    /// The library as of the last rescan (or as loaded from the cache).
    pub fn library(&self) -> &Arc<Library> {
        &self.library
    }

    /// The folders the next rescan walks.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// The cache folder.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Sets the library folders. The change takes effect with the next
    /// [`rescan`](LibraryStore::rescan): albums of folders no longer listed disappear, new
    /// folders are scanned. Relative paths are resolved against the current directory.
    ///
    /// # Errors
    ///
    /// Fails for a path that is not valid Unicode or cannot be made absolute; the roots
    /// stay as they were.
    pub fn set_roots(&mut self, roots: impl IntoIterator<Item = PathBuf>) -> Result<()> {
        let mut resolved: Vec<PathBuf> = Vec::new();
        for root in roots {
            let absolute =
                std::path::absolute(&root).map_err(|source| Error::RootNotResolved { path: root.clone(), source })?;
            if absolute.to_str().is_none() {
                return Err(Error::RootNotUnicode(absolute));
            }
            if !resolved.contains(&absolute) {
                resolved.push(absolute);
            }
        }
        self.roots = resolved;
        Ok(())
    }

    /// Brings the library up to date with the music folders.
    ///
    /// Walks every root, reads the files that are new or whose size or modification time
    /// changed, forgets the files that are gone, and reports what changed. When nothing
    /// changed, nothing is opened and nothing is written. The first scan of a library is
    /// the same call: then every file is new.
    ///
    /// `progress` is called from worker threads while the rescan runs; it should return
    /// quickly.
    pub fn rescan(&mut self, options: &ScanOptions, progress: &(dyn Fn(ScanProgress) + Sync)) -> ScanOutcome {
        self.rescan_in_pool(Scope::All, options, progress)
    }

    /// Brings the library up to date for some folders only: each folder in `dirs` and
    /// everything below it. Meant for the folders a file watcher reports. Folders outside
    /// the library roots are ignored; a folder that no longer exists drops what was known
    /// below it.
    pub fn rescan_dirs(
        &mut self,
        dirs: &[PathBuf],
        options: &ScanOptions,
        progress: &(dyn Fn(ScanProgress) + Sync),
    ) -> ScanOutcome {
        let located: Vec<(u32, String)> = dirs.iter().filter_map(|dir| locate(&self.roots, dir)).collect();
        self.rescan_in_pool(Scope::dirs(located), options, progress)
    }

    /// Stores a batch of dominant cover colours, as computed while making thumbnails, so
    /// that they are part of the albums from the next start on. Returns the library with
    /// the colours filled in.
    ///
    /// Colours that are already set are skipped, and only the database is written: one
    /// small transaction, cheap enough to call for every few covers. The snapshot follows
    /// at the next rescan that writes it, at [`flush`](Self::flush), or when the store is
    /// dropped. Colours of covers the library does not have are ignored.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written; the colours are then set in memory
    /// only.
    pub fn set_cover_colours(&mut self, colours: &[(CoverKey, Rgb)]) -> Result<Arc<Library>> {
        let by_key: HashMap<CoverKey, Rgb> = colours.iter().copied().collect();
        let needs_change = self
            .library
            .albums
            .iter()
            .filter_map(|album| album.cover.as_ref())
            .any(|cover| by_key.get(&cover.key).is_some_and(|colour| cover.colour != Some(*colour)));
        if !needs_change {
            return Ok(self.library.clone());
        }
        let library = Arc::make_mut(&mut self.library);
        let mut changed: Vec<(CoverKey, Rgb)> = Vec::new();
        for cover in library.albums.iter_mut().filter_map(|album| album.cover.as_mut()) {
            if let Some(colour) = by_key.get(&cover.key)
                && cover.colour != Some(*colour)
            {
                cover.colour = Some(*colour);
                if !changed.iter().any(|(key, _)| *key == cover.key) {
                    changed.push((cover.key, *colour));
                }
            }
        }
        self.snapshot_stale = true;
        self.database()?.set_colours(&changed)?;
        Ok(self.library.clone())
    }

    /// Writes the snapshot if the library in memory is newer than it (after
    /// [`set_cover_colours`](Self::set_cover_colours)). Does nothing otherwise.
    ///
    /// # Errors
    ///
    /// Fails when the snapshot cannot be written; the next start then rebuilds the model
    /// from the database, which has everything.
    pub fn flush(&mut self) -> Result<()> {
        // While the database is behind, the snapshot on disk stays the older one that
        // agrees with it (see `rescan_scope`).
        if self.snapshot_stale && !self.database_behind {
            self.write_snapshot()?;
        }
        Ok(())
    }

    fn snapshot_path(&self) -> PathBuf {
        self.cache_dir.join(SNAPSHOT_FILE)
    }

    fn write_snapshot(&mut self) -> Result<u64> {
        if self.waiting_for_profile() {
            return Ok(0);
        }
        let path = self.snapshot_path();
        let size = snapshot::write(&path, SNAPSHOT_FORMAT, &(self.library.as_ref(), &self.versions))
            .map_err(|source| Error::Write { path, source })?;
        self.snapshot_stale = false;
        Ok(size)
    }

    /// The database, opened on first use.
    fn database(&mut self) -> Result<&mut Db> {
        if self.db.is_none() {
            let (db, _) = Db::open(&self.cache_dir.join(DATABASE_FILE))?;
            self.db = Some(db);
        }
        self.db.as_mut().ok_or(Error::Database(rusqlite::Error::InvalidQuery))
    }

    /// Loads everything from the database. A damaged database is started afresh, which is
    /// noted and leaves nothing stored; any other failure (another connection holds a
    /// lock, the disk is full) is returned and the database left alone.
    fn load_stored(&mut self, notes: &mut Vec<String>) -> Result<Stored> {
        if self.db.is_none() {
            let (db, note) = Db::open(&self.cache_dir.join(DATABASE_FILE))?;
            notes.extend(note);
            self.db = Some(db);
        }
        let db = self.database()?;
        match db.load() {
            Ok(stored) => Ok(stored),
            Err(error) if is_damage(&error) => {
                notes.push(format!("the library database could not be read and was rebuilt: {error}"));
                db.recreate()?;
                Ok(Stored::default())
            }
            Err(error) => Err(error.into()),
        }
    }

    fn rescan_in_pool(
        &mut self,
        scope: Scope,
        options: &ScanOptions,
        progress: &(dyn Fn(ScanProgress) + Sync),
    ) -> ScanOutcome {
        // A scan mostly waits for the disk, so it gets more threads than there are cores:
        // on a cold cache that nearly halves the time, on a warm one it costs nothing.
        let threads = options.threads.unwrap_or_else(|| {
            let cores = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
            (cores * 2).clamp(2, MAX_SCAN_THREADS)
        });
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads.max(1))
            .thread_name(|number| format!("ha-scan-{number}"))
            .build();
        match pool {
            Ok(pool) => pool.install(|| self.rescan_scope(scope, options, progress)),
            // Without threads of its own the scan runs on the shared pool.
            Err(_) => self.rescan_scope(scope, options, progress),
        }
    }

    fn rescan_scope(
        &mut self,
        scope: Scope,
        options: &ScanOptions,
        progress: &(dyn Fn(ScanProgress) + Sync),
    ) -> ScanOutcome {
        let started = Instant::now();
        let previous = self.library.clone();
        let roots = self.roots.clone();
        let roots_changed = previous.roots != roots;
        // New roots have to be walked whole, and dropped ones have to disappear; a database
        // that missed changes needs a full comparison to catch up.
        let scope = if roots_changed || self.database_behind { Scope::All } else { scope };
        let mut stats = ScanStats::default();
        let mut cache_errors = Vec::new();

        let (mut uses, mut problems) = scan::check_roots(&roots, &previous);
        let nothing_to_walk = matches!(&scope, Scope::Dirs(dirs) if dirs.is_empty());

        let phase = Instant::now();
        let mut walked =
            if nothing_to_walk { Default::default() } else { scan::walk_scope(&roots, &uses, &scope, progress) };
        if !nothing_to_walk {
            scan::recheck_roots(&roots, &previous, &mut uses, &mut walked, &mut problems);
        }
        stats.walk_time = phase.elapsed();
        stats.dirs_walked = walked.dir_count;
        stats.files_found = walked.audio_count();
        problems.append(&mut walked.problems);
        let incomplete_albums = std::mem::take(&mut walked.incomplete);

        let phase = Instant::now();
        let unchanged = nothing_to_walk
            || (!roots_changed
                && !options.force
                && !self.database_behind
                && scan::matches_model(&previous, &walked, &scope, &uses));
        stats.compare_time = phase.elapsed();

        if !unchanged {
            // Something differs. The database knows every file as it was last read.
            let phase = Instant::now();
            let stored = match self.load_stored(&mut cache_errors) {
                Ok(stored) => stored,
                Err(error) => {
                    cache_errors.push(error.to_string());
                    Stored::default()
                }
            };
            if scope != Scope::All && stored.files.len() != previous.tracks.len() + previous.unreadable.len() {
                // The database and the library in memory disagree (one of them was lost or
                // is older). Only a full rescan can bring them together again.
                return self.rescan_scope(Scope::All, options, progress);
            }
            let Stored { roots: stored_roots, files, covers, colours } = stored;
            let (files, covers) = remap_roots(&stored_roots, &roots, files, covers);
            stats.load_time = phase.elapsed();

            let mut plan = scan::plan(files, covers, walked.dirs, &walked.failed, &scope, &uses, options.force);
            let phase = Instant::now();
            stats.files_read = plan.jobs.len();
            let mut read = scan::read_jobs(&roots, plan.jobs, options.settle_window, progress);
            let lost = scan::disconnected(&roots, &read, &mut problems);
            if !lost.is_empty() {
                // Fetch the old records only on disconnect. Keeping a second
                // copy throughout a forced scan can double tag memory.
                let saved = match self.database().and_then(|db| db.load().map_err(Error::Database)) {
                    Ok(saved) => saved,
                    Err(error) => {
                        cache_errors.push(error.to_string());
                        self.database_behind = true;
                        stats.total_time = started.elapsed();
                        return ScanOutcome {
                            library: previous.clone(),
                            previous,
                            changes: Changes::default(),
                            problems,
                            incomplete_albums,
                            cache_errors,
                            stats,
                        };
                    }
                };
                let (old, covers) = remap_roots(&saved.roots, &roots, saved.files, saved.covers);
                read.retain(|r| !lost.contains(&r.root));
                plan.removed.retain(|(root, _, _)| !lost.contains(root));
                plan.updated.retain(|r| !lost.contains(&r.root));
                plan.unchanged.retain(|r| !lost.contains(&r.root));
                plan.unchanged.extend(old.into_iter().filter(|r| lost.contains(&r.root)));
                plan.covers.retain(|(root, _), _| !lost.contains(root));
                plan.covers.extend(covers.into_iter().filter(|((root, _), _)| lost.contains(root)));
            }
            stats.files_removed = plan.removed.len();
            stats.read_time = phase.elapsed();

            progress(ScanProgress::Saving);
            let phase = Instant::now();
            let delta = Delta {
                upserts: plan.updated.iter().chain(&read).collect(),
                deletes: plan.removed.iter().map(|(root, dir, name)| (*root, dir.as_str(), name.as_str())).collect(),
            };
            let everything = || plan.unchanged.iter().chain(&plan.updated).chain(&read).collect::<Vec<_>>();
            let stored = self.store_delta(&roots, &delta, &plan.covers, &colours, everything);
            self.database_behind = stored.is_err();
            if let Err(error) = stored {
                cache_errors.push(format!("the library database was not updated: {error}"));
            }
            stats.store_time = phase.elapsed();

            let phase = Instant::now();
            let mut records: Vec<FileRecord> = plan.unchanged;
            records.extend(plan.updated);
            records.extend(read);
            let mut library = assemble(roots, records, &plan.covers, &colours);
            let saved = self.saved.load(&previous, &mut self.versions);
            self.versions_changed |= self.versions.assign(&previous, &mut library, saved);
            self.forget_stale_colours(&library, &colours);
            self.library = Arc::new(library);
            stats.build_time = phase.elapsed();

            // A snapshot ahead of the database would hide the missed changes at the next
            // start; the old one, which agrees with the database, makes that start's
            // rescan find and store them.
            let phase = Instant::now();
            if !self.database_behind
                && let Err(error) = self.write_snapshot()
            {
                cache_errors.push(error.to_string());
            }
            stats.snapshot_time = phase.elapsed();
        }

        if unchanged
            && self.snapshot_stale
            && let Err(error) = self.write_snapshot()
        {
            cache_errors.push(error.to_string());
        }

        let phase = Instant::now();
        let changes = if unchanged { Changes::default() } else { diff(&previous, &self.library) };
        stats.build_time += phase.elapsed();
        stats.unchanged = unchanged;

        problems.extend(self.library.unreadable.iter().filter_map(|file| {
            let path = self.library.dir_path(file.root, &file.dir)?.join(&file.file_name);
            Some(Problem { path, kind: ProblemKind::UnreadableAudio(file.reason.clone()) })
        }));
        stats.total_time = started.elapsed();
        ScanOutcome {
            library: self.library.clone(),
            previous,
            changes,
            problems,
            incomplete_albums,
            cache_errors,
            stats,
        }
    }

    /// Writes a rescan's changes to the database. If that fails because the database is
    /// damaged, it is started afresh and filled with every record, which `everything`
    /// lists; any other failure is returned and the database left as it was.
    fn store_delta<'a>(
        &mut self,
        roots: &[PathBuf],
        delta: &Delta<'_>,
        covers: &HashMap<crate::assemble::DirKey, crate::model::Sidecar>,
        colours: &HashMap<CoverKey, Rgb>,
        everything: impl Fn() -> Vec<&'a FileRecord>,
    ) -> Result<()> {
        let db = self.database()?;
        match db.apply(roots, delta, covers) {
            Ok(()) => return Ok(()),
            Err(error) if !is_damage(&error) => return Err(error.into()),
            Err(_) => {}
        }
        db.recreate()?;
        db.apply(roots, &Delta { upserts: everything(), deletes: Vec::new() }, covers)?;
        let colours: Vec<(CoverKey, Rgb)> = colours.iter().map(|(key, colour)| (*key, *colour)).collect();
        db.set_colours(&colours)?;
        Ok(())
    }

    /// Removes the stored colours of covers that are not in the library any more.
    fn forget_stale_colours(&mut self, library: &Library, colours: &HashMap<CoverKey, Rgb>) {
        if colours.is_empty() {
            return;
        }
        let live: HashSet<CoverKey> =
            library.albums.iter().filter_map(|album| album.cover.as_ref()).map(|cover| cover.key).collect();
        let stale: Vec<CoverKey> = colours.keys().filter(|key| !live.contains(key)).copied().collect();
        if !stale.is_empty()
            && let Ok(db) = self.database()
        {
            // Stale colours are harmless; a failure to delete them is not worth reporting.
            let _ = db.delete_colours(&stale);
        }
    }
}

impl Drop for LibraryStore {
    fn drop(&mut self) {
        // Nothing to report to: a snapshot that cannot be written is rebuilt from the
        // database at the next start.
        let _ = self.flush();
    }
}

/// Finds the root a folder lies in and its path relative to that root.
fn locate(roots: &[PathBuf], dir: &Path) -> Option<(u32, String)> {
    let relative_to = |root: &Path, dir: &Path| -> Option<String> {
        let relative = dir.strip_prefix(root).ok()?;
        let mut parts = Vec::new();
        for component in relative.components() {
            match component {
                std::path::Component::Normal(part) => parts.push(part.to_str()?),
                std::path::Component::CurDir => {}
                _ => return None,
            }
        }
        Some(parts.join("/"))
    };
    // Should one root lie inside another, the outer one wins: the inner one is not scanned.
    let outermost = |candidates: Vec<(u32, String)>| {
        let mut best: Option<(u32, String)> = None;
        for candidate in candidates {
            if best.as_ref().is_none_or(|(_, known)| candidate.1.len() > known.len()) {
                best = Some(candidate);
            }
        }
        best
    };
    let direct = roots
        .iter()
        .enumerate()
        .filter_map(|(position, root)| Some((index_u32(position), relative_to(root, dir)?)))
        .collect();
    outermost(direct).or_else(|| {
        // The watcher of the operating system may name the folder by its real path while
        // the root was given through a symbolic link, or the other way round.
        let real_dir = std::fs::canonicalize(dir).ok();
        let mut candidates = Vec::new();
        for (position, root) in roots.iter().enumerate() {
            let Ok(real_root) = std::fs::canonicalize(root) else { continue };
            let relative = relative_to(&real_root, dir).or_else(|| relative_to(&real_root, real_dir.as_deref()?));
            candidates.extend(relative.map(|relative| (index_u32(position), relative)));
        }
        outermost(candidates)
    })
}

/// Renumbers stored records and covers from the roots the database holds to the roots now
/// configured. What belongs to a root that is no longer configured is dropped.
fn remap_roots(
    stored_roots: &[PathBuf],
    roots: &[PathBuf],
    files: Vec<FileRecord>,
    covers: HashMap<crate::assemble::DirKey, crate::model::Sidecar>,
) -> (Vec<FileRecord>, HashMap<crate::assemble::DirKey, crate::model::Sidecar>) {
    if stored_roots == roots {
        return (files, covers);
    }
    let map: Vec<Option<u32>> =
        stored_roots.iter().map(|stored| roots.iter().position(|root| root == stored).map(index_u32)).collect();
    let new_root = |old: u32| map.get(old as usize).copied().flatten();
    let files = files
        .into_iter()
        .filter_map(|mut record| {
            record.root = new_root(record.root)?;
            Some(record)
        })
        .collect();
    let covers = covers.into_iter().filter_map(|((root, dir), cover)| Some(((new_root(root)?, dir), cover))).collect();
    (files, covers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_located_in_their_root() {
        let roots = vec![PathBuf::from("/music/opus"), PathBuf::from("/music/opus/nested"), PathBuf::from("/flac")];
        assert_eq!(locate(&roots, Path::new("/music/opus/A/B")), Some((0, "A/B".to_string())));
        assert_eq!(locate(&roots, Path::new("/music/opus")), Some((0, String::new())));
        assert_eq!(locate(&roots, Path::new("/music/opus/nested/A")), Some((0, "nested/A".to_string())));
        assert_eq!(locate(&roots, Path::new("/flac/./A")), Some((2, "A".to_string())));
        assert_eq!(locate(&roots, Path::new("/elsewhere/A")), None);
        assert_eq!(locate(&roots, Path::new("/music/opus2/A")), None);
    }

    #[test]
    fn the_snapshot_layout_is_pinned() {
        use crate::assemble::tests::record;
        use crate::model::{EmbeddedPicture, FileStamp, PartialDate, Sidecar};

        // A library that fills every field of the model at least once.
        let id = |text: &str| crate::ids::Mbid::parse(text);
        let full = record("The Tin Foxes/1997 - Quiet Water", "1-01. Harbor.opus", |tags| {
            tags.title = Some("Harbor".to_string());
            tags.artist = Some("The Tin Foxes".to_string());
            tags.artists = vec!["The Tin Foxes".to_string()];
            tags.artist_mbids = id("aaaaaaaa-0000-4000-8000-000000000001").into_iter().collect();
            tags.artist_sort = Some("Tin Foxes, The".to_string());
            tags.album = Some("Quiet Water".to_string());
            tags.album_artist = Some("The Tin Foxes".to_string());
            tags.album_artist_mbids = id("aaaaaaaa-0000-4000-8000-000000000001").into_iter().collect();
            tags.album_artist_sort = Some("Tin Foxes, The".to_string());
            tags.album_mbid = id("11111111-0000-4000-8000-000000000001");
            tags.release_group_mbid = id("22222222-0000-4000-8000-000000000002");
            tags.recording_mbid = id("33333333-0000-4000-8000-000000000003");
            tags.release_track_mbid = id("44444444-0000-4000-8000-000000000004");
            tags.track_number = Some(1);
            tags.disc_number = Some(1);
            tags.date = PartialDate::parse("1997-03-11");
            tags.original_date = PartialDate::parse("1996");
            tags.genres = vec!["Dream Pop".to_string()];
            tags.loudness.replaygain_track_gain_db = Some(-6.5);
            tags.loudness.replaygain_track_peak = Some(0.5);
            tags.loudness.replaygain_album_gain_db = Some(-7.5);
            tags.loudness.replaygain_album_peak = Some(0.75);
            tags.loudness.r128_track_gain_q8 = Some(-512);
            tags.loudness.r128_album_gain_q8 = Some(-700);
            tags.loudness.opus_header_gain_q8 = Some(0);
            tags.picture = EmbeddedPicture::Present;
        });
        let mut with_lyrics =
            record("The Tin Foxes", "Loose.opus", |tags| tags.artist = Some("The Tin Foxes".to_string()));
        with_lyrics.lyrics = Some(Sidecar {
            file_name: "Loose.lrc".to_string(),
            stamp: FileStamp { size: 9, mtime_ns: -1, changed_ns: 3 },
        });
        with_lyrics.unsettled = true;
        let mut broken = record("The Tin Foxes", "Broken.opus", |_| {});
        broken.content = Err("cut short".to_string());

        let mut covers = HashMap::new();
        let cover_stamp = FileStamp { size: 4_000, mtime_ns: 77, changed_ns: 78 };
        let cover = Sidecar { file_name: "cover.jpg".to_string(), stamp: cover_stamp };
        covers.insert((0, "The Tin Foxes/1997 - Quiet Water".to_string()), cover);
        // Joined as the library joins it: Windows puts its own separator between the parts.
        let key = crate::assemble::cover_key(
            &Path::new("/music").join("The Tin Foxes/1997 - Quiet Water").join("cover.jpg"),
            cover_stamp,
            false,
        );
        let colours: HashMap<CoverKey, Rgb> = [(key, Rgb { r: 1, g: 2, b: 3 })].into();
        let library = assemble(vec![PathBuf::from("/music")], vec![full, with_lyrics, broken], &covers, &colours);
        assert_eq!((library.albums.len(), library.tracks.len(), library.unreadable.len()), (2, 2, 1));
        assert!(library.albums.iter().any(|album| album.cover.as_ref().is_some_and(|cover| cover.colour.is_some())));
        assert!(!library.tag_notes.is_empty(), "the loose track has tag notes");

        let cached = (library, TrackVersions::default());
        let bytes = postcard::to_stdvec(&cached).expect("encode");
        assert_eq!(postcard::from_bytes::<(Library, TrackVersions)>(&bytes).expect("decode"), cached);
        // The cover's key hashes its path, which Windows joins with its own separator.
        if cfg!(unix) {
            assert_eq!(
                (SNAPSHOT_LAYOUT, xxhash_rust::xxh3::xxh3_64(&bytes)),
                (5, 787_120_568_016_559_133),
                "the encoding of the model changed: raise SNAPSHOT_LAYOUT, then update both values here"
            );
        }
    }

    /// A store over a temporary cache whose database holds one album with a cover.
    fn store_with_an_album(cache: &Path) -> (LibraryStore, Vec<PathBuf>) {
        use crate::assemble::tests::record;
        use crate::model::{FileStamp, Sidecar};
        let roots = vec![PathBuf::from("/music")];
        let records = vec![record("A/2001 - One", "1-01. A.opus", |tags| tags.title = Some("A".to_string()))];
        let mut covers = HashMap::new();
        let stamp = FileStamp { size: 10, mtime_ns: 20, changed_ns: 30 };
        covers.insert((0, "A/2001 - One".to_string()), Sidecar { file_name: "cover.jpg".to_string(), stamp });
        let (mut store, _) = LibraryStore::open(cache).expect("open");
        let delta = Delta { upserts: records.iter().collect(), deletes: Vec::new() };
        store.database().expect("database").apply(&roots, &delta, &covers).expect("apply");
        store.library = Arc::new(assemble(roots.clone(), records, &covers, &HashMap::new()));
        store.roots = roots.clone();
        (store, roots)
    }

    #[test]
    fn provisional_keys_never_enter_a_snapshot_and_warm_opens_skip_saved_recordings() {
        let cache = tempfile::tempdir().unwrap();
        drop(store_with_an_album(cache.path()));
        let snapshot = cache.path().join(SNAPSHOT_FILE);
        let (mut provisional, report) =
            LibraryStore::open_with_profile(cache.path(), TrackVersions::default, || None).unwrap();
        assert_eq!(report.source, OpenSource::Database);
        assert!(provisional.waiting_for_profile());
        assert_eq!(provisional.library().tracks.len(), 1);
        assert!(provisional.take_version_changes().is_none());
        let key = provisional.library().albums[0].cover.as_ref().unwrap().key;
        provisional.set_cover_colours(&[(key, Rgb { r: 12, g: 34, b: 56 })]).unwrap();
        provisional.flush().unwrap();
        drop(provisional);
        assert!(!snapshot.exists());

        let (store, report) = LibraryStore::open(cache.path()).unwrap();
        assert_eq!(report.source, OpenSource::Database);
        assert_eq!(store.library().tracks.len(), 1);
        drop(store);
        assert!(snapshot.exists());
        let (store, report) = LibraryStore::open_with_profile(cache.path(), TrackVersions::default, || {
            panic!("an unchanged snapshot does not need to read the profile")
        })
        .unwrap();
        assert_eq!(report.source, OpenSource::Snapshot);
        assert!(!store.waiting_for_profile());
    }

    #[test]
    fn a_locked_database_is_left_alone() {
        let cache = tempfile::tempdir().expect("temp dir");
        let (mut store, roots) = store_with_an_album(cache.path());
        let other = rusqlite::Connection::open(cache.path().join(DATABASE_FILE)).expect("open another connection");
        other.execute_batch("BEGIN EXCLUSIVE").expect("lock");
        store.database().expect("database").set_busy_timeout(Duration::from_millis(20)).expect("timeout");

        let record = crate::assemble::tests::record("B/2002 - Two", "1-01. B.opus", |_| {});
        let delta = Delta { upserts: vec![&record], deletes: Vec::new() };
        let result = store.store_delta(&roots, &delta, &HashMap::new(), &HashMap::new(), || vec![&record]);
        assert!(matches!(result, Err(Error::Database(_))), "{result:?}");
        other.execute_batch("ROLLBACK").expect("unlock");
        let stored = store.database().expect("database").load().expect("load");
        assert_eq!(stored.files.len(), 1, "the database was not started afresh");
        assert_eq!(stored.covers.len(), 1);
    }

    #[test]
    fn changes_the_database_missed_are_stored_by_the_next_rescan() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (root, cache) = (temp.path().join("music"), temp.path().join("cache"));
        let file = root.join("A/2001 - One/1-01. A.opus");
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("create");
        std::fs::write(&file, b"not audio").expect("write");
        let options = ScanOptions { settle_window: Duration::ZERO, ..ScanOptions::default() };
        let (mut store, _) = LibraryStore::open(&cache).expect("open");
        store.set_roots([root.clone()]).expect("roots");
        store.rescan(&options, &|_| {});
        let snapshot = std::fs::read(cache.join(SNAPSHOT_FILE)).expect("the snapshot");

        // The file changes while another connection holds the database.
        std::fs::write(&file, b"still not audio, but longer").expect("rewrite");
        let other = rusqlite::Connection::open(cache.join(DATABASE_FILE)).expect("open another connection");
        other.execute_batch("BEGIN EXCLUSIVE").expect("lock");
        store.database().expect("database").set_busy_timeout(Duration::from_millis(20)).expect("timeout");
        let blocked = store.rescan(&options, &|_| {});
        assert_eq!(blocked.cache_errors.len(), 1, "{:?}", blocked.cache_errors);
        assert_eq!(blocked.library.unreadable[0].stamp.size, 27, "the library in memory is current");
        assert_eq!(std::fs::read(cache.join(SNAPSHOT_FILE)).expect("read"), snapshot, "the snapshot waits");
        other.execute_batch("ROLLBACK").expect("unlock");

        // Nothing changes on disk, yet the next rescan catches the database up.
        let caught_up = store.rescan(&options, &|_| {});
        assert!(!caught_up.stats.unchanged && caught_up.cache_errors.is_empty(), "{:?}", caught_up.cache_errors);
        assert!(caught_up.changes.is_empty());
        let stored = store.database().expect("database").load().expect("load");
        assert_eq!(stored.files[0].stamp.size, 27);
        assert!(store.rescan(&options, &|_| {}).stats.unchanged);
        drop(store);
        let (reopened, report) = LibraryStore::open(&cache).expect("open");
        assert_eq!(report.source, OpenSource::Snapshot);
        assert_eq!(reopened.library().unreadable[0].stamp.size, 27);
    }

    #[test]
    fn colours_are_stored_in_batches_and_the_snapshot_follows() {
        let cache = tempfile::tempdir().expect("temp dir");
        let (mut store, _) = store_with_an_album(cache.path());
        let key = store.library.albums[0].cover.as_ref().expect("a cover").key;
        let snapshot = cache.path().join(SNAPSHOT_FILE);

        let red = Rgb { r: 200, g: 10, b: 10 };
        let library = store.set_cover_colours(&[(key, red), (CoverKey([9; 16]), red)]).expect("store");
        assert_eq!(library.albums[0].cover.as_ref().and_then(|cover| cover.colour), Some(red));
        assert!(!snapshot.exists(), "storing colours writes only the database");
        assert_eq!(store.database().expect("database").load().expect("load").colours.get(&key), Some(&red));
        store.flush().expect("flush");
        let written = std::fs::read(&snapshot).expect("the snapshot is written");
        // The same colours again change nothing.
        store.set_cover_colours(&[(key, red)]).expect("store");
        store.flush().expect("flush");
        assert_eq!(std::fs::read(&snapshot).expect("read"), written);

        // A dropped store writes what is pending.
        let blue = Rgb { r: 10, g: 10, b: 200 };
        store.set_cover_colours(&[(key, blue)]).expect("store");
        drop(store);
        let (reopened, report) = LibraryStore::open(cache.path()).expect("open");
        assert_eq!(report.source, OpenSource::Snapshot);
        assert_eq!(reopened.library().albums[0].cover.as_ref().and_then(|cover| cover.colour), Some(blue));
    }

    #[test]
    fn a_snapshot_made_by_other_rules_is_rebuilt() {
        let cache = tempfile::tempdir().expect("temp dir");
        let (mut store, _) = store_with_an_album(cache.path());
        store.write_snapshot().expect("write");
        drop(store);
        assert_eq!(LibraryStore::open(cache.path()).expect("open").1.source, OpenSource::Snapshot);

        let older_rules = Format { version: SNAPSHOT_FORMAT.version - (1 << 8), ..SNAPSHOT_FORMAT };
        let library = LibraryStore::open(cache.path()).expect("open").0.library().clone();
        snapshot::write(&cache.path().join(SNAPSHOT_FILE), older_rules, library.as_ref()).expect("write");
        let (reopened, report) = LibraryStore::open(cache.path()).expect("open");
        assert_eq!(report.source, OpenSource::Database);
        assert_eq!(reopened.library().as_ref(), library.as_ref());
    }

    #[test]
    fn stored_roots_are_renumbered() {
        let record = |root: u32, name: &str| FileRecord {
            root,
            dir: String::new(),
            name: name.to_string(),
            stamp: Default::default(),
            lyrics: None,
            unsettled: false,
            content: Err("unread".to_string()),
        };
        let stored_roots = [PathBuf::from("/a"), PathBuf::from("/b"), PathBuf::from("/c")];
        let roots = [PathBuf::from("/c"), PathBuf::from("/a")];
        let files = vec![record(0, "in a"), record(1, "in b"), record(2, "in c")];
        let mut covers = HashMap::new();
        let cover = crate::model::Sidecar { file_name: "cover.jpg".to_string(), stamp: Default::default() };
        covers.insert((1, String::new()), cover.clone());
        covers.insert((2, String::new()), cover);
        let (files, covers) = remap_roots(&stored_roots, &roots, files, covers);
        let placed: Vec<(u32, &str)> = files.iter().map(|record| (record.root, record.name.as_str())).collect();
        assert_eq!(placed, [(1, "in a"), (0, "in c")]);
        assert_eq!(covers.keys().collect::<Vec<_>>(), [&(0, String::new())]);
    }
}
