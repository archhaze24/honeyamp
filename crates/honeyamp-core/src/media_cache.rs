//! Profile-local media. The caller must validate live grants before using a hit.
mod source;
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
pub use source::SourceCache;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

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
    pub metadata_bytes: u64,
}

#[derive(Clone)]
pub struct MediaCache {
    pub(crate) audio: Store,
    metadata: Store,
}

#[derive(Clone)]
pub(crate) struct Store {
    path: Arc<PathBuf>,
    limit: Arc<AtomicU64>,
}

impl MediaCache {
    pub(crate) fn new(root: &Path, gib: u16) -> Self {
        let cache =
            Self { audio: Store::new(root, "audio-v1.sqlite", u64::from(gib) * GIB), metadata: Store::metadata(root) };
        if cache.audio.path.exists() {
            cache.trim_audio(true);
        }
        cache
    }

    pub(crate) fn set_limit(&self, gib: u16) {
        let limit = u64::from(gib) * GIB;
        if self.audio.limit.swap(limit, Ordering::Relaxed) > limit {
            self.trim_audio(false);
        }
    }

    fn trim_audio(&self, startup: bool) {
        let audio = self.audio.clone();
        let _ = std::thread::Builder::new().name("ha-cache-trim".into()).spawn(move || {
            let _ = audio.trim(startup);
        });
    }

    /// Payload bytes, excluding SQLite overhead. Run on a worker.
    pub fn usage(&self) -> io::Result<CacheUsage> {
        Ok(CacheUsage { audio_bytes: self.audio.size()?, metadata_bytes: self.metadata.size()? })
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
        Self { path: Arc::new(root.join("media").join(file)), limit: Arc::new(AtomicU64::new(limit)) }
    }

    fn open(&self) -> io::Result<Connection> {
        let mut dir = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
        dir.recursive(true).create(self.path.parent().unwrap())?;
        let db = Connection::open(&*self.path).map_err(io::Error::other)?;
        db.busy_timeout(PLAYBACK_WAIT).map_err(io::Error::other)?;
        db.execute_batch(
            "PRAGMA auto_vacuum=FULL;
             CREATE TABLE IF NOT EXISTS entries (
                 id BLOB PRIMARY KEY, used INTEGER NOT NULL, size INTEGER NOT NULL,
                 checksum BLOB NOT NULL, data BLOB NOT NULL
             );
             CREATE INDEX IF NOT EXISTS lru ON entries(used, size);",
        )
        .map_err(io::Error::other)?;
        Ok(db)
    }

    // Reads never initialize the schema. Playback has a shorter deadline
    // than Settings and the background trim.
    fn existing_cache(&self, patience: Duration) -> io::Result<Option<Connection>> {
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
        Ok(initialized.then_some(db))
    }

    fn size(&self) -> io::Result<u64> {
        let Some(db) = self.existing_cache(WORKER_WAIT)? else { return Ok(0) };
        total(&db).map_err(io::Error::other)
    }

    fn clear(&self) -> io::Result<()> {
        if let Some(db) = self.existing_cache(WORKER_WAIT)? {
            db.execute("DELETE FROM entries", []).map_err(io::Error::other)?;
        }
        Ok(())
    }

    pub(crate) fn get(&self, id: &[u8; 32], max: usize) -> Option<Vec<u8>> {
        if self.limit.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let db = self.existing_cache(PLAYBACK_WAIT).ok()??;
        let (checksum, data): ([u8; 32], Vec<u8>) = db
            .query_row(
                "SELECT checksum, data FROM entries WHERE id=?1 AND length(data)<=?2",
                params![id, max as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        if checksum != key(&[&data]) || self.limit.load(Ordering::Relaxed) == 0 {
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
        !data.is_empty() && self.fits(data.len() as u64) && self.write(Some((id, data))).is_ok()
    }

    fn trim(&self, startup: bool) -> rusqlite::Result<()> {
        // On startup a cache within budget needs no write. A limit change,
        // however, must wait for downloads that started under the previous limit.
        if startup && self.size().is_ok_and(|bytes| bytes <= self.limit.load(Ordering::Relaxed)) {
            return Ok(());
        }
        self.write(None)
    }

    fn write(&self, entry: Option<(&[u8; 32], &[u8])>) -> rusqlite::Result<()> {
        let invalid = |_| rusqlite::Error::InvalidPath((*self.path).clone());
        let mut db = if entry.is_some() {
            self.open().map_err(invalid)?
        } else {
            let Some(db) = self.existing_cache(WORKER_WAIT).map_err(invalid)? else {
                return Ok(());
            };
            db
        };
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let limit = self.limit.load(Ordering::Relaxed);
        if limit == 0 {
            tx.execute("DELETE FROM entries", [])?;
            return tx.commit();
        }
        if let Some((id, data)) = entry {
            tx.execute(
                "INSERT OR REPLACE INTO entries VALUES
                 (?1,(SELECT coalesce(max(used),0)+1 FROM entries),?2,?3,?4)",
                params![id, data.len() as i64, key(&[data]), data],
            )?;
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
        tx.commit()
    }
}

fn total(db: &Connection) -> rusqlite::Result<u64> {
    db.query_row("SELECT coalesce(sum(size),0) FROM entries", [], |r| r.get::<_, i64>(0).map(|size| size as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(cache.usage().unwrap(), CacheUsage { audio_bytes: 0, metadata_bytes: 3 });
    }

    #[test]
    fn usage_waits_for_a_slow_cache_commit() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        assert!(cache.audio.put(&[1; 32], b"abc"));
        let db = cache.audio.open().unwrap();
        db.execute_batch("BEGIN EXCLUSIVE; DELETE FROM entries;").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || tx.send(cache.usage()).unwrap());
        assert!(matches!(rx.recv_timeout(Duration::from_millis(400)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
        db.execute_batch("ROLLBACK").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap().audio_bytes, 3);
        reader.join().unwrap();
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
        audio.limit.store(2, Ordering::Relaxed);
        audio.trim(true).expect("a smaller budget evicts the block");
        assert_eq!(audio.size().unwrap(), 0);
    }

    #[test]
    fn disabling_audio_waits_for_the_first_pending_download() {
        let root = tempfile::tempdir().unwrap();
        let audio = Store::new(root.path(), "ranges.sqlite", 6);
        let db = audio.open().unwrap();
        db.execute_batch("BEGIN IMMEDIATE; INSERT INTO entries VALUES (x'2a', 1, 1, x'00', x'00');").unwrap();
        audio.limit.store(0, Ordering::Relaxed);
        let worker = audio.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let trim = std::thread::spawn(move || tx.send(worker.trim(false)).unwrap());
        assert!(matches!(rx.recv_timeout(Duration::from_millis(400)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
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
        audio.limit.store(5, Ordering::Relaxed);
        assert!(audio.put(&[1; 32], b"aa"));
        assert!(audio.put(&[2; 32], b"bb"));
        assert_eq!(audio.get(&[1; 32], 2).unwrap(), b"aa");
        assert!(audio.put(&[3; 32], b"ccc"));
        assert!(audio.get(&[2; 32], 2).is_none());
        assert!(cache.metadata.put(&[1; 32], b"art"));
        let reopened = MediaCache::new(root.path(), 5);
        assert_eq!(reopened.usage().unwrap(), CacheUsage { audio_bytes: 5, metadata_bytes: 3 });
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
