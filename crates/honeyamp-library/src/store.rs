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
use crate::db::{Db, Delta, Stored};
use crate::diff::{Changes, diff};
use crate::error::{Error, Result};
use crate::model::{CoverKey, Library, Rgb, index_u32};
use crate::problem::{Problem, ProblemKind};
use crate::scan::{self, ScanOptions, ScanProgress, ScanStats, Scope};
use crate::snapshot::{self, Format, SnapshotError};

/// The most threads a scan starts when the caller does not say how many.
const MAX_SCAN_THREADS: usize = 32;

const DATABASE_FILE: &str = "library.sqlite";
const SNAPSHOT_FILE: &str = "library.snapshot";

/// Layout of the library snapshot. The version changes with every change to the model's
/// types; a test pins the encoding so that such a change cannot go unnoticed.
const SNAPSHOT_FORMAT: Format = Format { magic: *b"HNYLIBRY", version: 1 };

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
pub struct LibraryStore {
    cache_dir: PathBuf,
    /// The roots to scan. They differ from the library's roots between a call to
    /// [`LibraryStore::set_roots`] and the next rescan.
    roots: Vec<PathBuf>,
    library: Arc<Library>,
    /// The database, opened when it is first needed.
    db: Option<Db>,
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
    /// Fails only when the cache folder cannot be created or the database cannot be
    /// created in it. Missing, damaged and outdated cache files are rebuilt.
    pub fn open(cache_dir: impl Into<PathBuf>) -> Result<(LibraryStore, OpenReport)> {
        let started = Instant::now();
        let cache_dir = cache_dir.into();
        std::fs::create_dir_all(&cache_dir).map_err(|source| Error::CacheDir { path: cache_dir.clone(), source })?;
        let mut store = LibraryStore { cache_dir, roots: Vec::new(), library: Arc::default(), db: None };
        let mut notes = Vec::new();

        let source = match snapshot::read::<Library>(&store.snapshot_path(), SNAPSHOT_FORMAT) {
            Ok(library) => {
                store.library = Arc::new(library);
                OpenSource::Snapshot
            }
            Err(error) => {
                if !matches!(error, SnapshotError::Missing) {
                    notes.push(format!("the library snapshot was not used: {error}"));
                }
                let stored = store.load_stored(&mut notes)?;
                if stored.roots.is_empty() && stored.files.is_empty() {
                    OpenSource::Empty
                } else {
                    let Stored { roots, files, covers, colours } = stored;
                    store.library = Arc::new(assemble(roots, files, &covers, &colours));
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

    /// Stores the dominant colours of covers, as computed while making thumbnails, so that
    /// they are part of the albums from the next start on. Returns the library with the
    /// colours filled in.
    ///
    /// # Errors
    ///
    /// Fails when the database or the snapshot cannot be written; the colours are then
    /// set in memory only.
    pub fn set_cover_colours(&mut self, colours: &[(CoverKey, Rgb)]) -> Result<Arc<Library>> {
        if colours.is_empty() {
            return Ok(self.library.clone());
        }
        let by_key: HashMap<CoverKey, Rgb> = colours.iter().copied().collect();
        let library = Arc::make_mut(&mut self.library);
        let mut changed = false;
        for cover in library.albums.iter_mut().filter_map(|album| album.cover.as_mut()) {
            if let Some(colour) = by_key.get(&cover.key) {
                changed |= cover.colour != Some(*colour);
                cover.colour = Some(*colour);
            }
        }
        if changed {
            self.database()?.set_colours(colours)?;
            self.write_snapshot()?;
        }
        Ok(self.library.clone())
    }

    fn snapshot_path(&self) -> PathBuf {
        self.cache_dir.join(SNAPSHOT_FILE)
    }

    fn write_snapshot(&self) -> Result<u64> {
        let path = self.snapshot_path();
        snapshot::write(&path, SNAPSHOT_FORMAT, self.library.as_ref()).map_err(|source| Error::Write { path, source })
    }

    /// The database, opened on first use.
    fn database(&mut self) -> Result<&mut Db> {
        if self.db.is_none() {
            let (db, _) = Db::open(&self.cache_dir.join(DATABASE_FILE))?;
            self.db = Some(db);
        }
        self.db.as_mut().ok_or(Error::Database(rusqlite::Error::InvalidQuery))
    }

    /// Loads everything from the database. A database that does not read is started
    /// afresh, which is noted and leaves nothing stored.
    fn load_stored(&mut self, notes: &mut Vec<String>) -> Result<Stored> {
        if self.db.is_none() {
            let (db, note) = Db::open(&self.cache_dir.join(DATABASE_FILE))?;
            notes.extend(note);
            self.db = Some(db);
        }
        let db = self.database()?;
        match db.load() {
            Ok(stored) => Ok(stored),
            Err(error) => {
                notes.push(format!("the library database could not be read and was rebuilt: {error}"));
                db.recreate()?;
                Ok(Stored::default())
            }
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
        match rayon::ThreadPoolBuilder::new().num_threads(threads.max(1)).build() {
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
        // New roots have to be walked whole, and dropped ones have to disappear.
        let scope = if roots_changed { Scope::All } else { scope };
        let mut stats = ScanStats::default();
        let mut cache_errors = Vec::new();

        let (uses, mut problems) = scan::check_roots(&roots, &previous);
        let nothing_to_walk = matches!(&scope, Scope::Dirs(dirs) if dirs.is_empty());

        let phase = Instant::now();
        let walked =
            if nothing_to_walk { Default::default() } else { scan::walk_scope(&roots, &uses, &scope, progress) };
        stats.walk_time = phase.elapsed();
        stats.dirs_walked = walked.dir_count;
        stats.files_found = walked.audio_count();
        problems.extend(walked.problems);
        let incomplete_albums = walked.incomplete;

        let phase = Instant::now();
        let unchanged = nothing_to_walk
            || (!roots_changed && !options.force && scan::matches_model(&previous, &walked.dirs, &scope, &uses));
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

            let plan = scan::plan(files, covers, walked.dirs, &scope, &uses, options.force);
            let phase = Instant::now();
            stats.files_read = plan.jobs.len();
            stats.files_removed = plan.removed.len();
            let read = scan::read_jobs(&roots, plan.jobs, options.settle_window, progress);
            stats.read_time = phase.elapsed();

            progress(ScanProgress::Saving);
            let phase = Instant::now();
            let delta = Delta {
                upserts: plan.updated.iter().chain(&read).collect(),
                deletes: plan.removed.iter().map(|(root, dir, name)| (*root, dir.as_str(), name.as_str())).collect(),
            };
            let everything = || plan.unchanged.iter().chain(&plan.updated).chain(&read).collect::<Vec<_>>();
            if let Err(error) = self.store_delta(&roots, &delta, &plan.covers, &colours, everything) {
                cache_errors.push(format!("the library database was not updated: {error}"));
            }
            stats.store_time = phase.elapsed();

            let phase = Instant::now();
            let mut records: Vec<FileRecord> = plan.unchanged;
            records.extend(plan.updated);
            records.extend(read);
            let library = assemble(roots, records, &plan.covers, &colours);
            self.forget_stale_colours(&library, &colours);
            self.library = Arc::new(library);
            stats.build_time = phase.elapsed();

            let phase = Instant::now();
            if let Err(error) = self.write_snapshot() {
                cache_errors.push(error.to_string());
            }
            stats.snapshot_time = phase.elapsed();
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

    /// Writes a rescan's changes to the database. If that fails, the database is started
    /// afresh and filled with every record, which `everything` lists.
    fn store_delta<'a>(
        &mut self,
        roots: &[PathBuf],
        delta: &Delta<'_>,
        covers: &HashMap<crate::assemble::DirKey, crate::model::Sidecar>,
        colours: &HashMap<CoverKey, Rgb>,
        everything: impl Fn() -> Vec<&'a FileRecord>,
    ) -> Result<()> {
        let db = self.database()?;
        if db.apply(roots, delta, covers).is_ok() {
            return Ok(());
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
        with_lyrics.lyrics =
            Some(Sidecar { file_name: "Loose.lrc".to_string(), stamp: FileStamp { size: 9, mtime_ns: -1 } });
        with_lyrics.unsettled = true;
        let mut broken = record("The Tin Foxes", "Broken.opus", |_| {});
        broken.content = Err("cut short".to_string());

        let mut covers = HashMap::new();
        let cover_stamp = FileStamp { size: 4_000, mtime_ns: 77 };
        let cover = Sidecar { file_name: "cover.jpg".to_string(), stamp: cover_stamp };
        covers.insert((0, "The Tin Foxes/1997 - Quiet Water".to_string()), cover);
        let key = crate::assemble::cover_key(
            Path::new("/music/The Tin Foxes/1997 - Quiet Water/cover.jpg"),
            cover_stamp,
            false,
        );
        let colours: HashMap<CoverKey, Rgb> = [(key, Rgb { r: 1, g: 2, b: 3 })].into();
        let library = assemble(vec![PathBuf::from("/music")], vec![full, with_lyrics, broken], &covers, &colours);
        assert_eq!((library.albums.len(), library.tracks.len(), library.unreadable.len()), (2, 2, 1));
        assert!(library.albums.iter().any(|album| album.cover.as_ref().is_some_and(|cover| cover.colour.is_some())));

        let bytes = postcard::to_stdvec(&library).expect("encode");
        assert_eq!(postcard::from_bytes::<Library>(&bytes).expect("decode"), library);
        assert_eq!(
            (SNAPSHOT_FORMAT.version, xxhash_rust::xxh3::xxh3_64(&bytes)),
            (1, 574_477_161_255_512_209),
            "the encoding of the model changed: raise the version of SNAPSHOT_FORMAT, then update both values here"
        );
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
