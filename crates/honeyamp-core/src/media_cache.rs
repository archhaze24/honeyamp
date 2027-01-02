//! Profile-local media. The caller must validate live grants before using a hit.
mod offline;
mod source;
use crate::net::offline::{CacheRecord, Part, pinned_bytes};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
pub use source::SourceCache;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

const PLAYBACK_WAIT: Duration = Duration::from_millis(250);
const WORKER_WAIT: Duration = Duration::from_secs(5);
const GIB: u64 = 1 << 30;
const METADATA: u64 = 512 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CacheKind {
    Audio,
    Metadata,
    All,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CacheUsage {
    pub audio_bytes: u64,
    pub pinned_bytes: u64,
    pub metadata_bytes: u64,
}

#[derive(Clone)]
pub struct MediaCache {
    pub(crate) audio: Store,
    pub(crate) readers: Arc<crate::net::offline::readers::Readers>,
    pub(crate) metadata: Store,
}

type BufferedWrite = Box<dyn FnOnce() + Send>;

#[derive(Clone)]
pub(crate) struct Store {
    // Present only on the decoder's clone, for a service with explicit permission.
    offline: Option<Arc<CacheRecord>>,
    path: Arc<PathBuf>,
    limit: Arc<AtomicU64>,
    // A download can finish after the listener has cleared the cache.
    generation: Arc<AtomicU64>,
    // Zero disables reads immediately. Remember the pending deletion even
    // if the limit goes back up before the worker gets the SQLite writer.
    pending_clear: Arc<AtomicU64>,
    // Keep a single connection warm so each LRU touch need not close and
    // checkpoint the WAL. Never hold this lock while SQLite is busy.
    idle: Arc<Mutex<Option<Connection>>>,
    writer: Arc<OnceLock<Option<mpsc::SyncSender<BufferedWrite>>>>,
}

struct Lease<'a> {
    db: Option<Connection>,
    idle: Option<&'a Mutex<Option<Connection>>>,
}

impl std::ops::Deref for Lease<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.db.as_ref().unwrap()
    }
}

impl std::ops::DerefMut for Lease<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.db.as_mut().unwrap()
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(idle) = self.idle
            && self.is_autocommit()
            && let Ok(mut slot) = idle.lock()
            && slot.is_none()
        {
            *slot = self.db.take();
        }
    }
}

impl MediaCache {
    #[cfg(test)]
    pub(crate) fn new(root: &Path, gib: u16) -> Self {
        Self::open(root, gib, || {})
    }

    pub(crate) fn open(root: &Path, gib: u16, trimmed: impl FnOnce() + Send + 'static) -> Self {
        let cache = Self {
            audio: Store::new(root, "audio-v1.sqlite", u64::from(gib) * GIB),
            metadata: Store::metadata(root),
            readers: Arc::default(),
        };
        if cache.audio.path.exists() {
            cache.trim_audio(true, trimmed);
        }
        cache
    }

    #[cfg(test)]
    pub(crate) fn set_limit(&self, gib: u16) {
        self.set_limit_then(gib, || {});
    }

    pub(crate) fn set_limit_then(&self, gib: u16, trimmed: impl FnOnce() + Send + 'static) {
        if self.audio.update_limit(u64::from(gib) * GIB) {
            self.trim_audio(false, trimmed);
        }
    }

    fn trim_audio(&self, startup: bool, trimmed: impl FnOnce() + Send + 'static) {
        let audio = self.audio.clone();
        let _ = std::thread::Builder::new().name("ha-cache-trim".into()).spawn(move || {
            if matches!(audio.trim(startup), Ok(true)) {
                trimmed();
            }
        });
    }

    /// Payload bytes, excluding SQLite overhead. Run on a worker.
    pub fn usage(&self) -> io::Result<CacheUsage> {
        let mut usage = CacheUsage { metadata_bytes: self.metadata.size()?, ..CacheUsage::default() };
        if let Some(db) = self.audio.existing_cache(WORKER_WAIT)? {
            usage.audio_bytes = total(&db).map_err(io::Error::other)?;
            usage.pinned_bytes = pinned_bytes(&db).map_err(io::Error::other)?;
        }
        Ok(usage)
    }

    /// Drop stored data without interrupting an active decoder. Run on a worker.
    pub fn clear(&self, kind: CacheKind) -> io::Result<()> {
        if kind != CacheKind::Metadata {
            self.audio.clear()?;
        }
        if kind != CacheKind::Audio {
            self.metadata.clear()?;
        }
        Ok(())
    }
}

/// Length prefixes keep adjacent variable-length fields unambiguous.
pub(crate) fn key(parts: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().into()
}

impl Store {
    pub(crate) fn metadata(root: &Path) -> Self {
        Self::new(root, "metadata-v1.sqlite", METADATA)
    }

    fn new(root: &Path, file: &str, limit: u64) -> Self {
        // A disabled cache must forget existing audio even if the user
        // raises the limit before the startup worker runs.
        let pending = u64::from(limit == 0);
        Self {
            offline: None,
            path: Arc::new(root.join("media").join(file)),
            limit: Arc::new(AtomicU64::new(limit)),
            generation: Arc::new(AtomicU64::new(pending)),
            pending_clear: Arc::new(AtomicU64::new(pending)),
            idle: Arc::default(),
            writer: Arc::default(),
        }
    }

    /// Keep hashing and SQLite off the decoder thread. Clones of this cache
    /// share one pending write. A busy profile cannot evict another's work.
    pub(crate) fn write_buffered(&self, write: impl FnOnce() + Send + 'static) {
        if let Some(writer) = self.writer.get_or_init(|| {
            let (send, receive) = mpsc::sync_channel::<BufferedWrite>(1);
            std::thread::Builder::new()
                .name("ha-buffer-cache".into())
                .spawn(move || {
                    for write in receive {
                        write();
                    }
                })
                .ok()?;
            Some(send)
        }) {
            let _ = writer.try_send(Box::new(write));
        }
    }

    /// Apply any new limit immediately. Only a decrease needs a trim worker.
    fn update_limit(&self, limit: u64) -> bool {
        if self.limit.swap(limit, Ordering::Relaxed) <= limit {
            return false;
        }
        if limit == 0 {
            let epoch = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
            self.pending_clear.store(epoch, Ordering::Release);
        }
        true
    }

    fn reuse(&self, patience: Duration) -> io::Result<Option<Lease<'_>>> {
        let Some(db) = self.idle.lock().ok().and_then(|mut slot| slot.take()) else {
            return Ok(None);
        };
        // A best-effort LRU touch sets the timeout to zero.
        db.busy_timeout(patience).map_err(io::Error::other)?;
        Ok(Some(Lease { db: Some(db), idle: Some(&self.idle) }))
    }

    fn open(&self) -> io::Result<Lease<'_>> {
        if let Some(db) = self.reuse(PLAYBACK_WAIT)? {
            return Ok(db);
        }
        let mut dir = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
        dir.recursive(true).create(self.path.parent().unwrap())?;
        let db = Connection::open(&*self.path).map_err(io::Error::other)?;
        db.busy_timeout(PLAYBACK_WAIT).map_err(io::Error::other)?;
        db.execute_batch("PRAGMA auto_vacuum=FULL;").map_err(io::Error::other)?;
        let mode: String = db.pragma_query_value(None, "journal_mode", |r| r.get(0)).map_err(io::Error::other)?;
        if mode != "wal" {
            db.pragma_update(None, "journal_mode", "WAL").map_err(io::Error::other)?;
        }
        db.pragma_update(None, "synchronous", "NORMAL").map_err(io::Error::other)?;
        db.execute_batch(
            "BEGIN;
             CREATE TABLE IF NOT EXISTS entries (
                 id BLOB PRIMARY KEY, used INTEGER NOT NULL, size INTEGER NOT NULL,
                 checksum BLOB NOT NULL, data BLOB NOT NULL
             );
             CREATE INDEX IF NOT EXISTS lru ON entries(used, size);
             COMMIT;",
        )
        .map_err(io::Error::other)?;
        Ok(Lease { db: Some(db), idle: Some(&self.idle) })
    }

    // Reads never initialize the schema. Playback has a shorter deadline
    // than Settings and the background trim.
    fn existing_cache(&self, patience: Duration) -> io::Result<Option<Lease<'_>>> {
        if let Some(db) = self.reuse(patience)? {
            return Ok(Some(db));
        }
        if !self.path.try_exists()? {
            return Ok(None);
        }
        let db = Connection::open(&*self.path).map_err(io::Error::other)?;
        db.busy_timeout(patience).map_err(io::Error::other)?;
        // The first download may have created the file but not the table yet.
        let initialized: bool = db
            .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='entries')", [], |row| {
                row.get(0)
            })
            .map_err(io::Error::other)?;
        if !initialized {
            return Ok(None);
        }
        // A cache from an earlier release switches journals on its next
        // write. Reading it should still work under a reserved writer.
        let mode: String = db.pragma_query_value(None, "journal_mode", |r| r.get(0)).map_err(io::Error::other)?;
        let idle = (mode == "wal").then_some(&*self.idle);
        if idle.is_some() {
            db.pragma_update(None, "synchronous", "NORMAL").map_err(io::Error::other)?;
        }
        Ok(Some(Lease { db: Some(db), idle }))
    }

    fn size(&self) -> io::Result<u64> {
        let Some(db) = self.existing_cache(WORKER_WAIT)? else { return Ok(0) };
        total(&db).map_err(io::Error::other)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn clear(&self) -> io::Result<()> {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(db) = self.existing_cache(WORKER_WAIT)? {
            db.execute("DELETE FROM entries", []).map_err(io::Error::other)?;
            release_journal(&db, WORKER_WAIT);
        }
        Ok(())
    }

    pub(crate) fn get(&self, id: &[u8; 32], max: usize) -> Option<Vec<u8>> {
        self.read(id, max, false)
    }

    pub(crate) fn get_audio(&self, id: &[u8; 32], max: usize) -> Option<Vec<u8>> {
        self.read(id, max, true)
    }

    fn read(&self, id: &[u8; 32], max: usize, audio: bool) -> Option<Vec<u8>> {
        let generation = self.generation();
        if !self.readable() {
            return None;
        }
        let db = self.existing_cache(PLAYBACK_WAIT).ok()??;
        if let Some(record) = &self.offline
            && (!record.current(&db).ok()? || audio && !record.fresh(&db, id).ok()?)
        {
            return None;
        }
        let (checksum, data): ([u8; 32], Vec<u8>) = db
            .query_row(
                "SELECT checksum, data FROM entries WHERE id=?1 AND length(data)<=?2",
                params![id, max as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        if checksum != key(&[&data]) || generation != self.generation() || self.limit.load(Ordering::Relaxed) == 0 {
            return None;
        }
        // A download can own the writer slot while the block is readable.
        // Skip the recency update in that case instead of fetching the block again.
        let _ = db.busy_timeout(Duration::ZERO);
        let _ = db.execute(
            "UPDATE entries SET used=(SELECT max(used)+1 FROM entries) WHERE id=?1 AND checksum=?2",
            params![id, checksum],
        );
        Some(data)
    }

    pub(crate) fn fits(&self, bytes: u64) -> bool {
        bytes <= self.limit.load(Ordering::Relaxed)
    }

    /// Validate consecutive preload hits and refresh their LRU positions in
    /// one commit. No audio leaves the store. A miss or a damaged block ends
    /// the prefix so the stream reader can fetch that exact range again.
    pub(crate) fn refresh_prefix(&self, blocks: impl Iterator<Item = ([u8; 32], usize)>) -> usize {
        let Some(mut db) = self.open().ok() else { return 0 };
        let Ok(tx) = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) else { return 0 };
        if self.pending_clear.load(Ordering::Acquire) != 0 || self.limit.load(Ordering::Relaxed) == 0 {
            return 0;
        }
        if self.offline.as_ref().is_some_and(|record| !record.current(&tx).unwrap_or(false)) {
            return 0;
        }
        let mut count = 0;
        {
            let Ok(mut read) = tx.prepare("SELECT checksum, data FROM entries WHERE id=?1 AND length(data)=?2") else {
                return 0;
            };
            let Ok(mut touch) = tx.prepare("UPDATE entries SET used=(SELECT max(used)+1 FROM entries) WHERE id=?1")
            else {
                return 0;
            };
            for (id, len) in blocks {
                if self.offline.as_ref().is_some_and(|record| !record.fresh(&tx, &id).unwrap_or(false)) {
                    break;
                }
                let valid = read.query_row(params![id, len as i64], |row| {
                    let checksum: [u8; 32] = row.get(0)?;
                    Ok(row.get_ref(1)?.as_blob().is_ok_and(|bytes| key(&[bytes]) == checksum))
                });
                if !matches!(valid, Ok(true)) || touch.execute([id]).is_err() {
                    break;
                }
                count += 1;
            }
        }
        if tx.commit().is_ok() { count } else { 0 }
    }

    pub(crate) fn put(&self, id: &[u8; 32], data: &[u8]) -> bool {
        self.put_if(id, data, || true)
    }

    /// Check the grant and the cache generation again after waiting for a writer.
    pub(crate) fn put_if(&self, id: &[u8; 32], data: &[u8], current: impl Fn() -> bool) -> bool {
        !data.is_empty()
            && self.fits(data.len() as u64)
            && current()
            && self.write(Some((id, data)), None, current).unwrap_or(false)
    }

    fn trim(&self, startup: bool) -> rusqlite::Result<bool> {
        // On startup a cache within budget needs no write. A limit change,
        // however, must wait for downloads that started under the previous limit.
        if startup
            && self.pending_clear.load(Ordering::Acquire) == 0
            && self.size().is_ok_and(|bytes| bytes <= self.limit.load(Ordering::Relaxed))
        {
            return Ok(false);
        }
        self.write(None, None, || true)
    }

    fn write(
        &self,
        entry: Option<(&[u8; 32], &[u8])>,
        part: Option<Part>,
        current: impl Fn() -> bool,
    ) -> rusqlite::Result<bool> {
        // Hash large responses before taking the SQLite writer lock.
        let entry = entry.map(|(id, data)| (id, data, key(&[data])));
        let invalid = |_| rusqlite::Error::InvalidPath((*self.path).clone());
        let mut db = if entry.is_some() {
            self.open().map_err(invalid)?
        } else {
            let Some(db) = self.existing_cache(WORKER_WAIT).map_err(invalid)? else {
                return Ok(true);
            };
            db
        };
        let (tx, limit) = loop {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let pending = self.pending_clear.load(Ordering::Acquire);
            let limit = self.limit.load(Ordering::Relaxed);
            if limit != 0 && pending == 0 {
                break (tx, limit);
            }
            tx.execute("DELETE FROM entries", [])?;
            tx.commit()?;
            let _ = self.pending_clear.compare_exchange(pending, 0, Ordering::AcqRel, Ordering::Acquire);
            if entry.is_none() {
                release_journal(&db, WORKER_WAIT);
                return Ok(true);
            }
            // A download must not wait for readers to release old pages.
            release_journal(&db, Duration::ZERO);
            if limit == 0 {
                return Ok(false);
            }
            db.busy_timeout(PLAYBACK_WAIT)?;
            // The first new writer can beat the trim worker. Insert only
            // once the deletion has committed and no newer one is pending.
        };
        if let Some((id, data, checksum)) = entry {
            if !current() || data.len() as u64 > limit {
                return Ok(false);
            }
            tx.execute(
                "INSERT OR REPLACE INTO entries VALUES
                 (?1,(SELECT coalesce(max(used),0)+1 FROM entries),?2,?3,?4)",
                params![id, data.len() as i64, checksum, data],
            )?;
            if let (Some(record), Some(part)) = (&self.offline, part)
                && !record.record(&tx, id, part)?
            {
                return Ok(false);
            }
        }
        let mut size = total(&tx)?;
        while size > limit {
            let removed: i64 = tx.query_row(
                "DELETE FROM entries WHERE rowid=(SELECT rowid FROM entries ORDER BY used LIMIT 1) RETURNING size",
                [],
                |r| r.get(0),
            )?;
            size = size.saturating_sub(removed as u64);
        }
        if !current() || matches!(&self.offline, Some(record) if !record.current(&tx)?) {
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }
}

// Even without a busy timeout, TRUNCATE holds the writer lock while it
// copies pages back to disk. Do that work without the lock first. An old
// reader can pin the journal, but new downloads must still be able to write.
fn try_release_journal(db: &Connection) -> rusqlite::Result<bool> {
    let ready = db.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
        Ok(row.get::<_, i32>(0)? == 0 && row.get::<_, i32>(1)? == row.get::<_, i32>(2)?)
    })?;
    if !ready {
        return Ok(false);
    }
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| Ok(row.get::<_, i32>(0)? == 0))
}

// The deletion already committed, so a busy journal is safe to leave in use.
fn release_journal(db: &Connection, patience: Duration) {
    if db.busy_timeout(Duration::ZERO).is_err() {
        return;
    }
    let deadline = Instant::now() + patience;
    let mut pause = Duration::from_millis(10);
    while let Ok(false) = try_release_journal(db) {
        if Instant::now() + pause > deadline {
            break;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(250));
    }
}

fn total(db: &Connection) -> rusqlite::Result<u64> {
    db.query_row("SELECT coalesce(sum(size),0) FROM entries", [], |r| r.get::<_, i64>(0).map(|size| size as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoring_the_limit_before_startup_trim_cannot_revive_old_audio() {
        let root = tempfile::tempdir().unwrap();
        assert!(Store::new(root.path(), "audio-v1.sqlite", GIB).put(&[1; 32], b"old"));
        // Model the interval between opening the store and the worker getting CPU time.
        let cache = MediaCache {
            audio: Store::new(root.path(), "audio-v1.sqlite", 0),
            metadata: Store::metadata(root.path()),
            readers: Arc::default(),
        };
        cache.set_limit(1);
        assert!(cache.audio.get(&[1; 32], 3).is_none());
        cache.audio.trim(true).unwrap();
        assert_eq!(cache.audio.size().unwrap(), 0);
        assert!(cache.audio.put(&[2; 32], b"new"));
        assert_eq!(cache.audio.get(&[2; 32], 3).as_deref(), Some(&b"new"[..]));
    }

    #[test]
    fn re_enabling_cannot_undo_a_clear_waiting_for_the_writer() {
        // A new download can acquire the writer before or after the trim worker.
        for trim_first in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let audio = Store::new(root.path(), "audio-v1.sqlite", GIB);
            assert!(audio.put(&[1; 32], b"old"));
            let db = audio.open().unwrap();
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
            assert!(audio.update_limit(0));
            assert!(!audio.update_limit(GIB));
            assert_eq!(audio.get(&[1; 32], 3), None, "the old generation is no longer readable");
            db.execute_batch("COMMIT").unwrap();
            if trim_first {
                audio.trim(false).unwrap();
            }
            assert!(audio.put(&[2; 32], b"new"));
            if !trim_first {
                audio.trim(false).unwrap();
            }
            assert_eq!(audio.get(&[2; 32], 3).as_deref(), Some(&b"new"[..]));
            assert_eq!(audio.get(&[1; 32], 3), None);
            assert_eq!(audio.size().unwrap(), 3);
        }
    }

    #[test]
    fn clearing_and_disabling_reject_pending_writes_even_when_reenabled() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        let store = &cache.audio;
        for clear in [true, false] {
            let generation = store.generation();
            if clear {
                cache.clear(CacheKind::Audio).unwrap();
            } else {
                cache.set_limit(0);
                cache.set_limit(1);
            }
            assert!(!store.put_if(&[3; 32], b"old", || store.generation() == generation));
            assert!(store.get(&[3; 32], 3).is_none());
        }
        assert!(store.put(&[4; 32], b"old"));
        let checks = std::cell::Cell::new(0);
        let rejected = store.put_if(&[4; 32], b"new", || {
            checks.set(checks.get() + 1);
            checks.get() < 3
        });
        assert!(!rejected);
        assert_eq!(store.get(&[4; 32], 3).unwrap(), b"old");
    }

    #[test]
    fn measuring_or_clearing_an_empty_cache_does_not_initialize_it() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        std::fs::create_dir_all(cache.audio.path.parent().unwrap()).unwrap();
        let db = Connection::open(&*cache.audio.path).unwrap();
        assert_eq!(cache.usage().unwrap(), CacheUsage::default());
        cache.clear(CacheKind::All).unwrap();
        assert!(!cache.metadata.path.exists());
        let objects: i64 = db.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0)).unwrap();
        assert_eq!(objects, 0);
    }

    #[test]
    fn clearing_audio_waits_for_a_writer_and_keeps_metadata() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        assert!(cache.audio.put(&[1; 32], b"abc"));
        assert!(cache.metadata.put(&[2; 32], b"art"));
        let db = cache.audio.open().unwrap();
        db.execute_batch("BEGIN IMMEDIATE; UPDATE entries SET used=used+1;").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = cache.clone();
        let clear = std::thread::spawn(move || tx.send(worker.clear(CacheKind::Audio)).unwrap());
        assert!(matches!(rx.recv_timeout(Duration::from_millis(400)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
        db.execute_batch("COMMIT").unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        clear.join().unwrap();
        assert_eq!(cache.usage().unwrap(), CacheUsage { audio_bytes: 0, metadata_bytes: 3, pinned_bytes: 0 });
    }

    #[test]
    fn a_partial_checkpoint_defers_truncation_until_the_reader_releases_its_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let audio = Store::new(root.path(), "ranges.sqlite", GIB);
        assert!(audio.put(&[1; 32], b"old"));
        let reader = audio.open().unwrap();
        reader.execute_batch("BEGIN").unwrap();
        assert_eq!(total(&reader).unwrap(), 3);
        let db = audio.open().unwrap();
        db.busy_timeout(Duration::ZERO).unwrap();
        db.execute("DELETE FROM entries", []).unwrap();
        assert!(!try_release_journal(&db).unwrap());
        assert!(audio.put(&[2; 32], b"newer"));
        assert!(!try_release_journal(&db).unwrap());
        assert_eq!(total(&reader).unwrap(), 3);
        reader.execute_batch("COMMIT").unwrap();
        assert!(try_release_journal(&db).unwrap());
        assert_eq!(total(&db).unwrap(), 5);
    }

    #[test]
    fn reclaiming_the_journal_leaves_the_writer_free_while_a_reader_finishes() {
        for disable in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let audio = Store::new(root.path(), "ranges.sqlite", GIB);
            assert!(audio.put(&[1; 32], b"old"));
            let reader = audio.open().unwrap();
            reader.execute_batch("BEGIN").unwrap();
            assert_eq!(total(&reader).unwrap(), 3);
            let worker = audio.clone();
            let clear = std::thread::spawn(move || {
                if disable {
                    assert!(worker.update_limit(0));
                    worker.trim(false).unwrap();
                } else {
                    worker.clear().unwrap();
                }
            });
            let deadline = Instant::now() + WORKER_WAIT;
            while audio.size().unwrap() != 0 {
                assert!(Instant::now() < deadline, "deletion did not commit");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!audio.update_limit(GIB));
            assert_eq!(audio.get(&[1; 32], 3), None);
            let saved = audio.put(&[2; 32], b"newer");
            assert_eq!(total(&reader).unwrap(), 3);
            reader.execute_batch("COMMIT").unwrap();
            clear.join().unwrap();
            assert!(saved, "the old reader blocked a new download");
            let journal = audio.path.with_extension("sqlite-wal");
            assert_eq!(journal.metadata().map_or(0, |info| info.len()), 0);
            assert_eq!(audio.get(&[2; 32], 5).as_deref(), Some(&b"newer"[..]));
        }
    }

    #[test]
    fn playback_can_read_the_last_commit_while_a_download_holds_the_writer() {
        let root = tempfile::tempdir().unwrap();
        let audio = Store::new(root.path(), "ranges.sqlite", 6);
        assert!(audio.put(&[1; 32], b"abc"));
        let db = audio.open().unwrap();
        db.execute_batch("BEGIN EXCLUSIVE; DELETE FROM entries;").unwrap();
        assert_eq!(audio.get(&[1; 32], 3).as_deref(), Some(&b"abc"[..]));
        assert_eq!(audio.size().unwrap(), 3);
        db.execute_batch("COMMIT").unwrap();
        assert_eq!(audio.size().unwrap(), 0);
    }

    #[test]
    fn reusing_a_connection_resets_the_deadline_and_drops_unfinished_work() {
        let root = tempfile::tempdir().unwrap();
        let audio = Store::new(root.path(), "ranges.sqlite", 6);
        assert!(audio.put(&[1; 32], b"abc"));
        assert_eq!(audio.get(&[1; 32], 3).as_deref(), Some(&b"abc"[..]));
        let wait = |db: &Connection| {
            let ms: u32 = db.pragma_query_value(None, "busy_timeout", |row| row.get(0)).unwrap();
            Duration::from_millis(ms.into())
        };
        assert_eq!(wait(&audio.open().unwrap()), PLAYBACK_WAIT);
        let db = audio.existing_cache(WORKER_WAIT).unwrap().unwrap();
        assert_eq!(wait(&db), WORKER_WAIT);
        db.execute_batch("BEGIN IMMEDIATE; DELETE FROM entries;").unwrap();
        drop(db);
        assert_eq!(audio.size().unwrap(), 3);
        assert!(audio.put(&[2; 32], b"xyz"));
    }

    #[test]
    fn clearing_and_disabling_the_cache_release_the_journal() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        let journal = cache.audio.path.with_extension("sqlite-wal");
        let bytes = || journal.metadata().map_or(0, |info| info.len());
        for disable in [false, true] {
            assert!(cache.audio.put(&[1; 32], &[3; 128 * 1024]));
            assert!(bytes() > 0);
            if disable {
                assert!(cache.audio.update_limit(0));
                cache.audio.trim(false).unwrap();
            } else {
                cache.clear(CacheKind::Audio).unwrap();
            }
            assert_eq!(bytes(), 0);
            assert_eq!(Store::new(root.path(), "audio-v1.sqlite", GIB).size().unwrap(), 0);
        }
    }

    #[test]
    fn usage_waits_for_a_slow_commit_in_an_older_cache() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        std::fs::create_dir_all(cache.audio.path.parent().unwrap()).unwrap();
        let db = Connection::open(&*cache.audio.path).unwrap();
        db.execute_batch(
            "CREATE TABLE entries (id BLOB PRIMARY KEY, used INTEGER, size INTEGER, checksum BLOB, data BLOB);
             CREATE INDEX lru ON entries(used, size);",
        )
        .unwrap();
        db.execute("INSERT INTO entries VALUES (?1,1,3,?2,?3)", params![[1u8; 32], key(&[b"abc"]), b"abc"]).unwrap();
        db.execute_batch("BEGIN EXCLUSIVE; DELETE FROM entries;").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = cache.clone();
        let reader = std::thread::spawn(move || tx.send(worker.usage()).unwrap());
        assert!(matches!(rx.recv_timeout(Duration::from_millis(400)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
        db.execute_batch("ROLLBACK").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap().audio_bytes, 3);
        reader.join().unwrap();
        drop(db);
        assert_eq!(cache.audio.get(&[1; 32], 3).as_deref(), Some(&b"abc"[..]));
        assert!(cache.audio.put(&[2; 32], b"xyz"));
        assert_eq!(cache.usage().unwrap().audio_bytes, 6);
        assert_eq!(cache.audio.get(&[1; 32], 3).as_deref(), Some(&b"abc"[..]));
    }

    #[test]
    fn a_busy_writer_does_not_hide_cached_audio_or_force_an_idle_trim_to_write() {
        let root = tempfile::tempdir().unwrap();
        let audio = Store::new(root.path(), "ranges.sqlite", 6);
        assert!(audio.put(&[1; 32], b"abc"));
        let db = audio.open().unwrap();
        db.execute_batch("BEGIN IMMEDIATE; INSERT INTO entries VALUES (x'2a', 2, 1, x'00', x'00');").unwrap();
        // Another download owns the writer slot, but committed blocks are readable.
        assert_eq!(audio.get(&[1; 32], 3).as_deref(), Some(&b"abc"[..]));
        assert!(audio.get(&[1; 32], 2).is_none());
        assert!(audio.get(&[2; 32], 3).is_none());
        audio.trim(true).expect("a cache within budget only needs a read");
        db.execute_batch("ROLLBACK").unwrap();
        assert!(audio.update_limit(2));
        audio.trim(true).expect("a smaller budget evicts the block");
        assert_eq!(audio.size().unwrap(), 0);
    }

    #[test]
    fn an_eviction_publishes_the_new_size_only_after_waiting_for_a_writer() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        assert!(cache.audio.put(&[1; 32], b"abc"));
        let db = cache.audio.open().unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let observe = cache.clone();
        cache.set_limit_then(0, move || tx.send(observe.usage().unwrap().audio_bytes).unwrap());
        assert!(matches!(rx.recv_timeout(Duration::from_millis(100)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
        db.execute_batch("COMMIT").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), 0);
        cache.set_limit_then(1, || panic!("raising a limit has nothing to evict"));
        cache.set_limit_then(1, || panic!("unchanged limit"));
    }

    #[test]
    fn disabling_audio_waits_for_the_first_pending_download() {
        let root = tempfile::tempdir().unwrap();
        let audio = Store::new(root.path(), "ranges.sqlite", 6);
        let db = audio.open().unwrap();
        db.execute_batch("BEGIN IMMEDIATE; INSERT INTO entries VALUES (x'2a', 1, 1, x'00', x'00');").unwrap();
        assert!(audio.update_limit(0));
        let worker = audio.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let trim = std::thread::spawn(move || tx.send(worker.trim(false)).unwrap());
        assert!(matches!(rx.recv_timeout(Duration::from_millis(400)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
        assert!(!audio.update_limit(6));
        db.execute_batch("COMMIT").unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        trim.join().unwrap();
        assert_eq!(audio.size().unwrap(), 0);
    }

    #[test]
    fn budget_survives_restart_and_hits_update_recency() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 5);
        let audio = &cache.audio;
        assert!(audio.update_limit(5));
        assert!(audio.put(&[1; 32], b"aa"));
        assert!(audio.put(&[2; 32], b"bb"));
        assert_eq!(audio.get(&[1; 32], 2).unwrap(), b"aa");
        assert!(audio.put(&[3; 32], b"ccc"));
        assert!(audio.get(&[2; 32], 2).is_none());
        assert!(cache.metadata.put(&[1; 32], b"art"));
        let reopened = MediaCache::new(root.path(), 5);
        assert_eq!(reopened.usage().unwrap(), CacheUsage { audio_bytes: 5, metadata_bytes: 3, pinned_bytes: 0 });
        assert_eq!(reopened.audio.get(&[1; 32], 2).unwrap(), b"aa");
        reopened.clear(CacheKind::Metadata).unwrap();
        assert_eq!(reopened.usage().unwrap().audio_bytes, 5);
        reopened.clear(CacheKind::All).unwrap();
        assert_eq!(reopened.usage().unwrap(), CacheUsage::default());
    }

    #[test]
    fn preloading_stops_at_missing_wrong_size_or_damaged_blocks_and_keeps_lru_order() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path(), "ranges.sqlite", 6);
        for i in 1..=3 {
            assert!(store.put(&[i; 32], &[i; 2]));
        }
        let prefix = |blocks: &[(u8, usize)]| store.refresh_prefix(blocks.iter().map(|&(i, len)| ([i; 32], len)));
        assert_eq!(prefix(&[(1, 2), (3, 2), (4, 2), (2, 2)]), 2);
        assert!(store.put(&[4; 32], &[4; 2]));
        assert!(store.get(&[2; 32], 2).is_none());
        assert_eq!(prefix(&[(1, 1)]), 0);
        store.open().unwrap().execute("UPDATE entries SET data=x'0000' WHERE id=?1", [[3u8; 32]]).unwrap();
        assert_eq!(prefix(&[(1, 2), (3, 2), (4, 2)]), 1);
    }

    #[test]
    fn disabled_and_corrupt_entries_are_misses() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 0);
        cache.audio.put(&[0; 32], b"audio");
        assert_eq!(cache.usage().unwrap().audio_bytes, 0);
        cache.metadata.put(&[0; 32], b"image");
        cache.metadata.open().unwrap().execute("UPDATE entries SET data=x'00'", []).unwrap();
        assert!(cache.metadata.get(&[0; 32], 100).is_none());
    }
}
