//! A complete version can be found by track ID without resolving its URL.
//! The payload remains in the ordinary LRU until the listener pins it.

use super::{Connection, Grant, OptionalExtension, Remote, Result, Store, params, unix_now};
use crate::net::stream::WaveformCache;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS offline_cache (
    scope BLOB NOT NULL, id TEXT NOT NULL, metadata BLOB NOT NULL,
    version BLOB NOT NULL UNIQUE, size INTEGER NOT NULL, block INTEGER NOT NULL,
    PRIMARY KEY (scope,id)
);
CREATE TABLE IF NOT EXISTS offline_cache_art (
    version BLOB PRIMARY KEY, source BLOB NOT NULL, image BLOB NOT NULL
);
CREATE TRIGGER IF NOT EXISTS offline_cache_art_removed AFTER DELETE ON offline_cache
BEGIN DELETE FROM offline_cache_art WHERE version=OLD.version; END;
CREATE TABLE IF NOT EXISTS offline_parts (
    entry BLOB PRIMARY KEY, version BLOB NOT NULL, expires INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS offline_version ON offline_parts(version,expires);
CREATE TRIGGER IF NOT EXISTS offline_evicted AFTER DELETE ON entries
BEGIN DELETE FROM offline_parts WHERE entry=OLD.id; END;
CREATE TRIGGER IF NOT EXISTS offline_changed AFTER UPDATE OF checksum,size,data ON entries
BEGIN DELETE FROM offline_parts WHERE entry=OLD.id; END;
CREATE TRIGGER IF NOT EXISTS offline_part_removed AFTER DELETE ON offline_parts
BEGIN
    DELETE FROM offline_cache WHERE version=OLD.version
        AND NOT EXISTS(SELECT 1 FROM offline_parts WHERE version=OLD.version);
END;
CREATE VIEW IF NOT EXISTS offline_complete AS
    SELECT c.*, (SELECT min(expires) FROM offline_parts WHERE version=c.version) AS expires
    FROM offline_cache c
    WHERE (SELECT count(*) FROM offline_parts WHERE version=c.version)
        = CASE WHEN block=0 THEN 1 ELSE (size+block-1)/block END;";

/// One version of a track. A single buffered entry uses block size zero.
#[derive(Clone, Copy)]
pub(crate) struct Part {
    pub(crate) version: [u8; 32],
    pub(crate) size: u64,
    pub(crate) block: u64,
    pub(crate) expires: u64,
}

pub(crate) struct CacheRecord {
    grant: Grant,
    id: String,
    metadata: Vec<u8>,
    cover: Option<([u8; 32], [u8; 32])>,
    waveforms: Store,
    generation: u64,
}

impl CacheRecord {
    pub(crate) fn new(grant: Grant, track: &Remote, waveforms: &Store) -> Result<Self> {
        if !grant.rights.cache {
            return Err(super::Error::Denied);
        }
        let metadata = grant.metadata(track)?;
        Ok(Self {
            grant,
            id: track.id.clone(),
            metadata,
            cover: None,
            waveforms: waveforms.clone(),
            generation: waveforms.generation(),
        })
    }

    pub(in crate::net) fn waveform(&self, version: &[u8; 32], extension: &str) -> WaveformCache {
        WaveformCache::new(&self.waveforms, self.generation, &self.grant.cache_key(version), extension)
    }

    pub(crate) fn with_cover(mut self, cover: Option<([u8; 32], [u8; 32])>) -> Self {
        self.cover = cover;
        self
    }

    pub(crate) fn current(&self, db: &Connection) -> rusqlite::Result<bool> {
        self.grant.current(db)
    }

    pub(crate) fn fresh(&self, db: &Connection, entry: &[u8; 32]) -> rusqlite::Result<bool> {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM offline_parts JOIN offline_cache USING(version)
             WHERE entry=?1 AND scope=?2 AND id=?3 AND expires>?4)",
            params![entry, self.grant.scope, self.id, unix_now() as i64],
            |r| r.get(0),
        )
    }

    /// Record the bytes and their lifetime in the same transaction as the LRU write.
    pub(crate) fn record(&self, db: &Connection, entry: &[u8; 32], part: Part) -> rusqlite::Result<bool> {
        let until = self.grant.rights.expires.min(part.expires);
        if until <= unix_now() || part.size == 0 || part.size > super::MAX_BYTES {
            return Ok(false);
        }
        // The first range fixes the representation. A late reply for an old
        // version must not replace a more recent first range.
        if part.block == 0 || entry == &super::key(&[&part.version, &0u64.to_le_bytes()]) {
            let previous: Option<[u8; 32]> = db
                .query_row(
                    "SELECT version FROM offline_cache WHERE scope=?1 AND id=?2 AND version!=?3",
                    params![self.grant.scope, self.id, part.version],
                    |row| row.get(0),
                )
                .optional()?;
            db.execute(
                "INSERT INTO offline_cache(scope,id,metadata,version,size,block) VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(scope,id) DO UPDATE SET metadata=excluded.metadata,version=excluded.version,
                    size=excluded.size,block=excluded.block",
                params![self.grant.scope, self.id, self.metadata, part.version, part.size as i64, part.block as i64],
            )?;
            // A library created before cover references were added can still be
            // resumed without an online grant renewal or a schema upgrade.
            if (previous.is_some() || self.cover.is_some()) && db.table_exists(None, "offline_cache_art")? {
                if let Some(old) = previous {
                    db.execute("DELETE FROM offline_cache_art WHERE version=?1", [old])?;
                }
                if let Some((source, image)) = self.cover {
                    db.execute(
                        "INSERT OR REPLACE INTO offline_cache_art(version,source,image) VALUES(?1,?2,?3)",
                        params![part.version, source, image],
                    )?;
                }
            }
            // Switch versions before retiring the old parts so the track keeps its cover.
            if let Some(version) = previous {
                db.execute(
                    "DELETE FROM entries WHERE id IN (SELECT entry FROM offline_parts WHERE version=?1)",
                    [version],
                )?;
            }
        }
        Ok(db.execute(
            "INSERT INTO offline_parts(entry,version,expires)
             SELECT ?1,version,?2 FROM offline_cache WHERE scope=?3 AND id=?4 AND version=?5
             ON CONFLICT(entry) DO UPDATE SET expires=excluded.expires",
            params![entry, until.min(i64::MAX as u64) as i64, self.grant.scope, self.id, part.version],
        )? == 1)
    }
}

pub(super) fn lookup(db: &Connection, grant: &Grant, id: &str) -> Result<Option<(Remote, Part)>> {
    if !grant.rights.cache {
        return Ok(None);
    }
    let mut query = db.prepare_cached(
        "SELECT version,size,block,expires,metadata FROM offline_complete
         WHERE scope=?1 AND id=?2 AND size BETWEEN 1 AND ?3 AND expires>?4",
    )?;
    Ok(query
        .query_row(params![grant.scope, id, super::MAX_BYTES as i64, unix_now() as i64], |row| {
            let Some(track) = grant.playable_metadata(id, &row.get::<_, Vec<u8>>(4)?) else { return Ok(None) };
            let part = Part {
                version: row.get(0)?,
                size: row.get::<_, i64>(1)? as u64,
                block: row.get::<_, i64>(2)? as u64,
                expires: row.get::<_, i64>(3)? as u64,
            };
            Ok(Some((track, part)))
        })
        .optional()?
        .flatten())
}

pub(super) fn forget(db: &Connection, scope: [u8; 32]) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM entries WHERE id IN
            (SELECT entry FROM offline_parts JOIN offline_cache USING(version) WHERE scope=?1)",
        [scope],
    )?;
    Ok(())
}
