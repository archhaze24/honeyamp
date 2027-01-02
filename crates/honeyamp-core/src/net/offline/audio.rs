use super::{
    Connection, Error, Grant, Offline, OptionalExtension, Part, Remote, Restriction, Result, cache, initialized, key,
    params, unix_now,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Total payload across accounts, including locked copies. No titles or IDs leave the store.
pub fn pinned_bytes(db: &Connection) -> Result<u64> {
    if !initialized(db)? {
        return Ok(0);
    }
    Ok(db.query_row("SELECT coalesce(sum(length(data)),0) FROM offline_audio", [], |r| r.get::<_, i64>(0))? as u64)
}

/// A pending track remains in the index after a failed transfer or a restart.
#[derive(Clone, Debug)]
pub struct Download {
    pub track: Remote,
    pub restriction: Option<Restriction>,
    pub(super) ticket: i64,
    pub(super) grant: i64,
    pub(super) metadata_only: bool,
}

impl Download {
    pub fn needs_metadata(&self) -> bool {
        self.track.extension.is_empty()
    }
}

/// The stream reader supplies these opaque keys for this track and session only.
/// Buffered sizes exclude the expiry prefix. Ranges must share one validated version.
pub(super) enum Cached<'a> {
    Buffered { track: &'a Remote, entry: [u8; 32], size: usize },
    Ranges { track: &'a Remote, version: [u8; 32], size: usize, block: usize },
}

impl<'a> Cached<'a> {
    pub(super) fn from_part(track: &'a Remote, part: Part) -> Self {
        let size = part.size as usize;
        if part.block == 0 {
            Self::Buffered { track, entry: part.version, size }
        } else {
            Self::Ranges { track, version: part.version, size, block: part.block as usize }
        }
    }

    fn read(self, db: &Connection, expires: u64, mut visit: impl FnMut([u8; 32], [u8; 32])) -> Result<Recording> {
        match self {
            Self::Buffered { entry, size, .. } => {
                const PREFIX: usize = size_of::<u64>();
                let (mut data, version) =
                    read(db, &entry, size.checked_add(PREFIX).ok_or(Error::Incomplete)?, &mut visit)?;
                let end = u64::from_le_bytes(data[..PREFIX].try_into().unwrap());
                data.drain(..PREFIX);
                Ok(Recording { data, expires: expires.min(end), version })
            }
            Self::Ranges { version, size, block, .. } if block > 0 => {
                let mut data = Vec::new();
                data.try_reserve_exact(size).map_err(|_| Error::Incomplete)?;
                while data.len() < size {
                    let start = (data.len() as u64).to_le_bytes();
                    let id = key(&[&version, &start]);
                    let (part, _) = read(db, &id, (size - data.len()).min(block), &mut visit)?;
                    data.extend_from_slice(&part);
                }
                Ok(Recording { data, expires, version })
            }
            _ => Err(Error::Incomplete),
        }
    }
}

pub(in crate::net) struct Recording {
    pub(in crate::net) data: Vec<u8>,
    pub(in crate::net) version: [u8; 32],
    pub(in crate::net) expires: u64,
}

// The grant and lookup already bind both tracks to the same account, package
// and opaque ID. A service can still change the recording behind a catalog row.
// The transport (ranges or a single response) doesn't matter for complete bytes.
fn matches_recording(request: &Remote, saved: &Remote) -> bool {
    request.offline_only()
        || (request.extension == saved.extension
            && request.duration_ms == saved.duration_ms
            && request.album_id.as_ref().zip(saved.album_id.as_ref()).is_none_or(|(a, b)| a == b)
            && request.bitrate_kbps.zip(saved.bitrate_kbps).is_none_or(|(a, b)| a == b))
}

fn cached_part(db: &Connection, grant: &Grant, track: &Remote) -> Result<Option<Part>> {
    Ok(cache::lookup(db, grant, &track.id)?.and_then(|(saved, part)| matches_recording(track, &saved).then_some(part)))
}

impl Offline<'_> {
    /// One row per available track, including complete, unexpired ordinary cache hits.
    pub fn available(&mut self) -> Result<Vec<Remote>> {
        self.available_until().map(|(tracks, _)| tracks)
    }

    /// The first Unix second when the account or any displayed copy needs a new check.
    pub fn available_until(&mut self) -> Result<(Vec<Remote>, u64)> {
        let cache = self.cache;
        let generation = cache.generation();
        self.run(false, |db, grant| {
            let mut query = db.prepare(
                "SELECT id,metadata,expires FROM offline_tracks JOIN offline_audio USING(ticket)
                 WHERE ?1 AND scope=?2 AND expires>?3 AND size>0 AND size=length(data) AND length(checksum)=32
                 UNION ALL
                 SELECT id,metadata,expires FROM offline_complete WHERE ?4 AND scope=?2 AND expires>?3",
            )?;
            let include_cache = grant.rights.cache && cache.readable();
            let mut rows = query.query(params![grant.rights.pin, grant.scope, unix_now() as i64, include_cache])?;
            let mut seen = HashSet::new();
            let mut valid_until = grant.rights.expires;
            let mut tracks = Vec::new();
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                if !seen.contains(&id)
                    && let Some(track) = grant.playable_metadata(&id, &row.get::<_, Vec<u8>>(1)?)
                {
                    seen.insert(id);
                    valid_until = valid_until.min(row.get::<_, i64>(2)? as u64);
                    tracks.push(track);
                }
            }
            if include_cache && generation != cache.generation() {
                return Err(Error::Stale);
            }
            Ok((tracks, valid_until))
        })
    }

    /// Return occurrence indices in their original order. Check payload hashes on open.
    pub fn playable(&mut self, tracks: &[Remote]) -> Result<Vec<usize>> {
        let cache = self.cache;
        let generation = cache.generation();
        self.run(false, |db, grant| {
            let mut query = db.prepare(
                "SELECT metadata FROM offline_tracks JOIN offline_audio USING(ticket)
                 WHERE scope=?1 AND id=?2 AND expires>?3 AND size>0 AND size=length(data) AND length(checksum)=32",
            )?;
            let mut known = HashMap::new();
            let mut playable = Vec::new();
            let include_cache = grant.rights.cache && cache.readable();
            for (position, track) in tracks.iter().enumerate() {
                if !grant.owns(track) {
                    return Err(Error::Denied);
                }
                let ready = if let Some(&ready) = known.get(&track.id) {
                    ready
                } else {
                    let pinned = grant.rights.pin
                        && query
                            .query_row(params![grant.scope, track.id, unix_now() as i64], |r| r.get::<_, Vec<u8>>(0))
                            .optional()?
                            .is_some_and(|bytes| grant.playable_metadata(&track.id, &bytes).is_some());
                    let ready = pinned || include_cache && cache::lookup(db, grant, &track.id)?.is_some();
                    known.insert(&track.id, ready);
                    ready
                };
                if ready {
                    playable.push(position);
                }
            }
            if include_cache && generation != cache.generation() {
                return Err(Error::Stale);
            }
            Ok(playable)
        })
    }

    // A paused session needs only the key for its peaks. Do not copy the audio
    // blob or open a decoder. Buffered URLs can outlive a particular response.
    pub(in crate::net) fn recording_version(&mut self, track: &Remote) -> Result<Option<([u8; 32], u64)>> {
        let cache = self.cache;
        self.run(false, |db, grant| {
            if !grant.owns(track) {
                return Err(Error::Denied);
            }
            if grant.rights.pin
                && let Some(pin) = db
                    .query_row(
                        "SELECT checksum,expires,metadata FROM offline_tracks JOIN offline_audio USING(ticket)
                     WHERE scope=?1 AND id=?2 AND expires>?3 AND size BETWEEN 1 AND ?4 AND size=length(data)
                     AND length(checksum)=32",
                        params![grant.scope, track.id, unix_now() as i64, super::MAX_BYTES as i64],
                        |r| {
                            let valid = grant
                                .playable_metadata(&track.id, &r.get::<_, Vec<u8>>(2)?)
                                .is_some_and(|saved| matches_recording(track, &saved));
                            Ok(valid.then_some((r.get(0)?, r.get::<_, i64>(1)? as u64)))
                        },
                    )
                    .optional()?
                    .flatten()
            {
                return Ok(Some(pin));
            }
            if !cache.readable() {
                return Ok(None);
            }
            let Some(part) = cached_part(db, grant, track)? else { return Ok(None) };
            let version = if part.block == 0 {
                db.query_row("SELECT checksum FROM entries WHERE id=?1", [part.version], |r| r.get(0))?
            } else {
                part.version
            };
            Ok(Some((version, part.expires)))
        })
    }

    pub(in crate::net) fn recording(&mut self, track: &Remote) -> Result<Option<Recording>> {
        let cache = self.cache;
        let generation = cache.generation();
        self.run(false, |db, grant| {
            if !grant.owns(track) {
                return Err(Error::Denied);
            }
            if grant.rights.pin
                && let Some(audio) = db
                    .query_row(
                        "SELECT expires,metadata,checksum,data FROM offline_tracks JOIN offline_audio USING(ticket)
                         WHERE scope=?1 AND id=?2 AND expires>?3 AND size BETWEEN 1 AND ?4 AND size=length(data)
                         AND length(checksum)=32",
                        params![grant.scope, track.id, unix_now() as i64, super::MAX_BYTES as i64],
                        |r| {
                            if !grant
                                .playable_metadata(&track.id, &r.get::<_, Vec<u8>>(1)?)
                                .is_some_and(|saved| matches_recording(track, &saved))
                            {
                                return Ok(None);
                            }
                            let data: Vec<u8> = r.get(3)?;
                            let checksum: [u8; 32] = r.get(2)?;
                            let expires = r.get::<_, i64>(0)? as u64;
                            Ok((key(&[&data]) == checksum).then_some(Recording { data, expires, version: checksum }))
                        },
                    )
                    .optional()?
                    .flatten()
            {
                return Ok(Some(audio));
            }
            if !cache.readable() {
                return Ok(None);
            }
            let Some(part) = cached_part(db, grant, track)? else { return Ok(None) };
            let recording = Cached::from_part(track, part).read(db, part.expires, |_, _| {})?;
            if generation != cache.generation() || recording.expires <= unix_now() {
                return Err(Error::Stale);
            }
            Ok(Some(recording))
        })
    }

    pub fn pending(&mut self) -> Result<Vec<Download>> {
        self.run(false, |db, grant| {
            if !grant.rights.pin {
                return Ok(Vec::new());
            }
            let restrictions = restrictions(db, grant)?;
            let mut query = db.prepare(
                "SELECT ticket,id,metadata,expires IS NOT NULL AND expires>?2 AND size>0
                     AND size=length(data) AND length(checksum)=32
                 FROM offline_tracks LEFT JOIN offline_audio USING(ticket) WHERE scope=?1 ORDER BY ticket",
            )?;
            let mut rows = query.query(params![grant.scope, unix_now() as i64])?;
            let mut pending = Vec::new();
            while let Some(row) = rows.next()? {
                let id: String = row.get(1)?;
                let metadata_only: bool = row.get(3)?;
                let track = match grant.restore(&id, &row.get::<_, Vec<u8>>(2)?) {
                    Some(track) if metadata_only && !track.extension.is_empty() => continue,
                    Some(track) => track,
                    None if super::valid_id(&id) => grant.unavailable(&id),
                    None => continue,
                };
                let ticket = row.get(0)?;
                let restriction = restrictions.get(&ticket).copied();
                pending.push(Download { track, ticket, grant: grant.revision, restriction, metadata_only });
            }
            Ok(pending)
        })
    }

    /// Keep a storage restriction only for this version of a pending recording.
    pub fn record_restriction(&mut self, job: &Download, reason: Restriction) -> Result<()> {
        self.run(true, |db, grant| {
            if grant.revision != job.grant || job.needs_metadata() {
                return Err(Error::Stale);
            }
            db.execute_batch(RESTRICTIONS)?;
            let code = match reason {
                Restriction::TooLarge => "size",
                Restriction::NotCacheable => "storage",
            };
            let stored = db.execute(
                "INSERT OR REPLACE INTO offline_restrictions(ticket,reason)
                 SELECT ticket,?1 FROM offline_tracks WHERE ticket=?2 AND scope=?3 AND id=?4 AND metadata=?5
                 AND NOT EXISTS(SELECT 1 FROM offline_audio WHERE ticket=?2 AND expires>?6
                     AND size>0 AND size=length(data) AND length(checksum)=32)",
                params![code, job.ticket, grant.scope, job.track.id, grant.metadata(&job.track)?, unix_now() as i64],
            )?;
            if stored != 1 {
                return Err(Error::Stale);
            }
            Ok(())
        })
    }

    /// A retry can supply a previously unavailable track. Discard its reply if
    /// the last pin was removed and added back during the request.
    pub fn supply_metadata(&mut self, job: &Download, track: Remote) -> Result<Download> {
        self.run(true, |db, grant| {
            if !job.needs_metadata() || track.extension.is_empty() || track.id != job.track.id {
                return Err(Error::Invalid);
            }
            if !grant.rights.pin || grant.revision != job.grant {
                return Err(Error::Stale);
            }
            let metadata = grant.metadata(&track)?;
            let changed = db.execute(
                "UPDATE offline_tracks SET metadata=?1 WHERE scope=?2 AND id=?3 AND ticket=?4",
                params![metadata, grant.scope, track.id, job.ticket],
            )?;
            if changed != 1 {
                return Err(Error::Stale);
            }
            Ok(Download { track, ..*job })
        })
    }

    /// Call after the transport has validated the complete response. Keep a per-recording
    /// expiry even if the listener renews the service grant before the next playback.
    pub(super) fn save_if(
        &mut self,
        job: &Download,
        data: &[u8],
        expected: usize,
        expires: u64,
        current: impl Fn() -> bool,
    ) -> Result<[u8; 32]> {
        if expected != data.len() || data.is_empty() || data.len() as u64 > super::MAX_BYTES {
            return Err(Error::Incomplete);
        }
        let checksum = key(&[data]);
        self.run(true, |db, grant| {
            save(db, grant, job, data, checksum, expires)?;
            if !current() {
                return Err(Error::Stale);
            }
            Ok(checksum)
        })
    }

    // Write only after the audio transaction commits. A miss in the metadata
    // cache can cost another decode but must never fail a download.
    pub(super) fn save_peaks(
        &self,
        job: &Download,
        checksum: &[u8; 32],
        generation: u64,
        peaks: &honeyamp_audio::Peaks,
        current: impl Fn() -> bool,
    ) {
        let version = self.grant.cache_key(checksum);
        let cache = crate::net::stream::WaveformCache::new(self.metadata, generation, &version, &job.track.extension);
        cache.save(peaks, || current() && (self.current)() && self.grant.check(self.db, self.registry).is_ok());
    }

    /// Atomically move verified entries out of the LRU. A miss, interrupted clear or
    /// failed write rolls back every deletion. Check the original cache generation
    /// and the live transfer permission in `current`.
    pub(super) fn promote_checked(
        &mut self,
        job: &Download,
        cached: Cached<'_>,
        expires: u64,
        current: impl Fn() -> bool,
        verify: impl FnOnce(Vec<u8>) -> Result<(Arc<[u8]>, honeyamp_audio::Peaks)>,
    ) -> Result<()> {
        let mut entries = Vec::new();
        let generation = self.metadata.generation();
        let Recording { data, expires, .. } = self.run(false, |db, grant| {
            let (Cached::Buffered { track, .. } | Cached::Ranges { track, .. }) = &cached;
            if !grant.rights.pin || !grant.rights.cache || !grant.owns(track) || track.id != job.track.id || !current()
            {
                return Err(Error::Denied);
            }
            cached.read(db, expires, |id, checksum| entries.push((id, checksum)))
        })?;
        // Decoding may take longer than a playback worker can wait for SQLite.
        // Release the snapshot, then move exactly the entries we verified.
        let (data, peaks) = verify(data)?;
        let checksum = key(&[&data]);
        self.run(true, |db, grant| {
            let mut remove = db.prepare("DELETE FROM entries WHERE id=?1 AND checksum=?2")?;
            for (id, checksum) in entries {
                if remove.execute(params![id, checksum])? != 1 {
                    return Err(Error::Incomplete);
                }
            }
            save(db, grant, job, &data, checksum, expires)?;
            if !current() {
                return Err(Error::Stale);
            }
            Ok(())
        })?;
        self.save_peaks(job, &checksum, generation, &peaks, current);
        Ok(())
    }
}

// Create these only after the first rejection. Existing offline libraries can
// open and play without a schema update or a connection to the service.
const RESTRICTIONS: &str = "
CREATE TABLE IF NOT EXISTS offline_restrictions (ticket INTEGER PRIMARY KEY, reason TEXT NOT NULL);
CREATE TRIGGER IF NOT EXISTS offline_restriction_removed AFTER DELETE ON offline_tracks
BEGIN DELETE FROM offline_restrictions WHERE ticket=OLD.ticket; END;
CREATE TRIGGER IF NOT EXISTS offline_restriction_changed AFTER UPDATE OF metadata ON offline_tracks
WHEN OLD.metadata <> NEW.metadata
BEGIN DELETE FROM offline_restrictions WHERE ticket=OLD.ticket; END;
CREATE TRIGGER IF NOT EXISTS offline_restriction_resolved AFTER INSERT ON offline_audio
BEGIN DELETE FROM offline_restrictions WHERE ticket=NEW.ticket; END;";

fn restrictions(db: &Connection, grant: &Grant) -> Result<HashMap<i64, Restriction>> {
    let mut result = HashMap::new();
    if db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='offline_restrictions')", [], |r| r.get(0))? {
        let mut query = db.prepare(
            "SELECT ticket,reason FROM offline_restrictions JOIN offline_tracks USING(ticket) WHERE scope=?1",
        )?;
        let mut rows = query.query([grant.scope])?;
        while let Some(row) = rows.next()? {
            let reason = match row.get::<_, String>(1)?.as_str() {
                "size" => Restriction::TooLarge,
                "storage" => Restriction::NotCacheable,
                _ => continue,
            };
            result.insert(row.get(0)?, reason);
        }
    }
    Ok(result)
}

fn save(db: &Connection, grant: &Grant, job: &Download, data: &[u8], checksum: [u8; 32], expires: u64) -> Result<()> {
    let expires = expires.min(grant.rights.expires);
    if data.is_empty() || expires <= unix_now() {
        return Err(Error::Incomplete);
    }
    if grant.revision != job.grant
        || !grant.owns(&job.track)
        || db.execute(
            "INSERT OR REPLACE INTO offline_audio(ticket,expires,size,checksum,data)
             SELECT ticket,?1,?2,?3,?4 FROM offline_tracks WHERE scope=?5 AND ticket=?6 AND id=?7
             AND NOT EXISTS(SELECT 1 FROM offline_audio WHERE ticket=?6 AND expires>?8
                 AND size>0 AND size=length(data) AND length(checksum)=32)",
            params![
                expires.min(i64::MAX as u64) as i64,
                data.len() as i64,
                checksum,
                data,
                grant.scope,
                job.ticket,
                job.track.id,
                unix_now() as i64
            ],
        )? != 1
    {
        return Err(Error::Stale);
    }
    Ok(())
}

fn read(
    db: &Connection,
    id: &[u8; 32],
    expected: usize,
    visit: &mut impl FnMut([u8; 32], [u8; 32]),
) -> Result<(Vec<u8>, [u8; 32])> {
    let (checksum, data): ([u8; 32], Vec<u8>) = db
        .query_row(
            "SELECT checksum,data FROM entries WHERE id=?1 AND size=?2 AND length(data)=?2",
            params![id, expected as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(Error::Incomplete)?;
    if key(&[&data]) != checksum {
        return Err(Error::Incomplete);
    }
    visit(*id, checksum);
    Ok((data, checksum))
}
