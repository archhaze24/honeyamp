//! A cover belongs to a track while a pin or an ordinary cache entry still owns it.
//! Each account stores one copy of the image, with a separate expiry for each track.

use super::{Connection, Error, Grant, Offline, OptionalExtension, Result, key, params, unix_now, valid_id};
use crate::media_cache::SourceCache;
use std::collections::{HashMap, HashSet};

const MAX_IMAGE: usize = 2 << 20;
const BUDGET: i64 = 256 << 20;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS offline_images (
    checksum BLOB PRIMARY KEY, size INTEGER NOT NULL, data BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS offline_image_sizes ON offline_images(size);
CREATE TABLE IF NOT EXISTS offline_covers (
    scope BLOB NOT NULL, id TEXT NOT NULL, checksum BLOB NOT NULL, expires INTEGER NOT NULL,
    PRIMARY KEY(scope,id)
);
CREATE INDEX IF NOT EXISTS offline_cover_refs ON offline_covers(checksum);
CREATE INDEX IF NOT EXISTS offline_cover_expiry ON offline_covers(expires);
-- The first range can arrive before the rest of the recording.
CREATE VIEW IF NOT EXISTS offline_cover_owners AS
    SELECT scope,id,1 AS pinned FROM offline_tracks
    UNION ALL
    SELECT scope,id,0 FROM offline_cache c WHERE EXISTS(
        SELECT 1 FROM offline_parts WHERE version=c.version AND expires>unixepoch()
    );
CREATE TRIGGER IF NOT EXISTS offline_cover_unpinned AFTER DELETE ON offline_tracks
BEGIN
    DELETE FROM offline_covers WHERE scope=OLD.scope AND id=OLD.id
        AND NOT EXISTS(SELECT 1 FROM offline_cache WHERE scope=OLD.scope AND id=OLD.id);
END;
CREATE TRIGGER IF NOT EXISTS offline_cover_evicted AFTER DELETE ON offline_cache
BEGIN
    DELETE FROM offline_covers WHERE scope=OLD.scope AND id=OLD.id
        AND NOT EXISTS(SELECT 1 FROM offline_tracks WHERE scope=OLD.scope AND id=OLD.id);
END;
CREATE TRIGGER IF NOT EXISTS offline_cover_removed AFTER DELETE ON offline_covers
BEGIN
    DELETE FROM offline_images WHERE checksum=OLD.checksum
        AND NOT EXISTS(SELECT 1 FROM offline_covers WHERE checksum=OLD.checksum);
END;
CREATE TRIGGER IF NOT EXISTS offline_image_removed AFTER DELETE ON offline_images
BEGIN DELETE FROM offline_covers WHERE checksum=OLD.checksum; END;
-- Images are immutable. Let a retry repair a damaged copy even when the bytes have the same digest.
CREATE TRIGGER IF NOT EXISTS offline_image_changed AFTER UPDATE ON offline_images
BEGIN
    DELETE FROM offline_covers WHERE checksum=OLD.checksum;
    DELETE FROM offline_images WHERE rowid=NEW.rowid;
END;";

impl Offline<'_> {
    fn with_artwork<T: Default>(
        &mut self,
        write: bool,
        action: impl FnOnce(&Connection, &Grant, bool) -> Result<T>,
    ) -> Result<T> {
        let cache = self.cache;
        let generation = cache.generation();
        let current = self.current;
        self.transaction(write, |db, grant| {
            // A resumed library from an earlier version needs no write until the first save.
            let cached = grant.rights.cache && cache.readable();
            let installed = db.table_exists(None, "offline_covers")?;
            let result = if !installed && !write {
                T::default()
            } else {
                if !installed {
                    db.execute_batch(SCHEMA)?;
                }
                action(db, grant, cached)?
            };
            if cached && generation != cache.generation() || !write && !current() {
                return Err(Error::Stale);
            }
            Ok(result)
        })
    }

    /// Read a locally saved image without resolving a service URL.
    pub fn cover(&mut self, id: &str) -> Result<Option<Vec<u8>>> {
        self.with_artwork(false, |db, grant, cached| {
            let image: Option<([u8; 32], Vec<u8>)> = db
                .query_row(
                    "SELECT checksum,data FROM offline_covers JOIN offline_images USING(checksum)
                     JOIN offline_cover_owners USING(scope,id)
                     WHERE scope=?1 AND id=?2 AND expires>?3 AND CASE WHEN pinned THEN ?4 ELSE ?5 END
                     AND size BETWEEN 1 AND ?6 AND size=length(data)",
                    params![grant.scope, id, unix_now() as i64, grant.rights.pin, cached, MAX_IMAGE as i64],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            Ok(image.and_then(|(checksum, data)| (key(&[&grant.scope, &data]) == checksum).then_some(data)))
        })
    }

    /// Find fresh covers in one snapshot without loading the images or track metadata.
    pub fn cover_ids(&mut self) -> Result<HashSet<String>> {
        self.with_artwork(false, |db, grant, cached| {
            let mut query = db.prepare(
                "SELECT id FROM offline_covers JOIN offline_cover_owners USING(scope,id)
                 JOIN offline_images USING(checksum)
                 WHERE scope=?1 AND expires>?2 AND CASE WHEN pinned THEN ?3 ELSE ?4 END",
            )?;
            let ids =
                query.query_map(params![grant.scope, unix_now() as i64, grant.rights.pin, cached], |r| r.get(0))?;
            Ok(ids.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Unpinned streams use the existing metadata cache. A new copy in the
    /// offline store is only needed when the listener actually pins a track.
    pub fn cached_cover_ids(&mut self, source: &SourceCache<'_>) -> Result<HashSet<String>> {
        let mut refs = self.with_cached_covers(|db, grant| {
            let mut query = db.prepare(
                "SELECT id,image FROM offline_complete JOIN offline_cache_art USING(version)
                 WHERE scope=?1 AND source=?2 AND expires>?3",
            )?;
            let rows = query.query_map(params![grant.scope, source.cover_scope(), unix_now() as i64], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            rows.collect::<rusqlite::Result<HashMap<_, _>>>()
        })?;
        if source.fresh_covers(&mut refs).is_none() {
            return Ok(HashSet::new());
        }
        Ok(refs.into_keys().collect())
    }

    /// Return the original expiry with the data so a pin cannot renew the image.
    pub fn cached_cover(&mut self, source: &SourceCache<'_>, id: &str) -> Result<Option<(Vec<u8>, u64)>> {
        let reference = self.with_cached_covers(|db, grant| {
            db.query_row(
                "SELECT image FROM offline_complete JOIN offline_cache_art USING(version)
                 WHERE scope=?1 AND id=?2 AND source=?3 AND expires>?4",
                params![grant.scope, id, source.cover_scope(), unix_now() as i64],
                |r| r.get::<_, [u8; 32]>(0),
            )
            .optional()
        })?;
        let image = reference.and_then(|key| source.referenced_cover(&key, MAX_IMAGE));
        if image.is_some() {
            self.grant.check(self.db, self.registry)?;
        }
        Ok(image)
    }

    fn with_cached_covers<T: Default>(
        &mut self,
        action: impl FnOnce(&Connection, &Grant) -> rusqlite::Result<T>,
    ) -> Result<T> {
        let cache = self.cache;
        let generation = cache.generation();
        self.run(false, |db, grant| {
            if !grant.rights.cache || !cache.readable() || !db.table_exists(None, "offline_cache_art")? {
                return Ok(T::default());
            }
            let result = action(db, grant)?;
            if generation != cache.generation() {
                return Err(Error::Stale);
            }
            Ok(result)
        })
    }

    /// The caller validates the image. Its expiry is an exclusive Unix timestamp.
    pub fn save_cover(&mut self, id: &str, bytes: &[u8], expires: u64) -> Result<()> {
        if !valid_id(id) {
            return Err(Error::Invalid);
        }
        if bytes.is_empty() || bytes.len() > MAX_IMAGE {
            return Err(Error::Incomplete);
        }
        let checksum = key(&[&self.grant.scope, bytes]);
        self.with_artwork(true, |db, grant, cached| {
            let expires = expires.min(grant.rights.expires);
            let now = unix_now();
            if expires <= now {
                return Err(Error::Incomplete);
            }
            db.execute(
                "DELETE FROM offline_covers WHERE expires<=?1 OR (scope=?2 AND id=?3 AND checksum<>?4)",
                params![now as i64, grant.scope, id, checksum],
            )?;
            if db.execute(
                "INSERT INTO offline_covers(scope,id,checksum,expires)
                 SELECT scope,id,?3,?4 FROM offline_cover_owners
                 WHERE scope=?1 AND id=?2 AND CASE WHEN pinned THEN ?5 ELSE ?6 END LIMIT 1
                 ON CONFLICT(scope,id) DO UPDATE SET expires=excluded.expires",
                params![grant.scope, id, checksum, expires as i64, grant.rights.pin, cached],
            )? != 1
            {
                return Err(Error::Stale);
            }
            if db.execute(
                "INSERT OR IGNORE INTO offline_images(checksum,size,data) VALUES(?1,?2,?3)",
                params![checksum, bytes.len() as i64, bytes],
            )? == 1
            {
                trim(db, BUDGET)?;
            }
            Ok(())
        })
    }
}

// Evict the oldest images first. This never changes the audio or its download state.
pub(super) fn trim(db: &Connection, budget: i64) -> rusqlite::Result<()> {
    let mut total: i64 = db.query_row("SELECT coalesce(sum(size),0) FROM offline_images", [], |r| r.get(0))?;
    while total > budget {
        let size: i64 = db.query_row(
            "DELETE FROM offline_images WHERE rowid=(SELECT min(rowid) FROM offline_images) RETURNING size",
            [],
            |r| r.get(0),
        )?;
        total -= size;
    }
    Ok(())
}
