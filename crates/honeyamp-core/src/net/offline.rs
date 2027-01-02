//! Service downloads share the audio database. The audio cache never evicts pinned recordings.
//! A saved list owns ordered occurrences, each referring to one recording.

mod artwork;
mod audio;
mod cache;
pub(crate) mod readers;
#[cfg(test)]
mod tests;
mod transfer;

use super::{playback::Remote, unix_now};
use crate::media_cache::{MediaCache, Store, key};
pub use audio::Download;
pub(crate) use audio::pinned_bytes;
pub(crate) use cache::{CacheRecord, Part};
use honeyamp_plugins::{Registry, source::Kind};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

// A worker verifies a whole recording before committing the BLOB.
pub(super) const MAX_BYTES: u64 = 256 << 20;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS offline_access (
    provider TEXT PRIMARY KEY, digest BLOB NOT NULL, session INTEGER NOT NULL, scope BLOB NOT NULL,
    revision INTEGER NOT NULL DEFAULT (random()), expires INTEGER NOT NULL,
    cache INTEGER NOT NULL, pin INTEGER NOT NULL, retain INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS offline_pins (
    revision INTEGER PRIMARY KEY AUTOINCREMENT, scope BLOB NOT NULL, kind TEXT NOT NULL,
    id TEXT NOT NULL, title TEXT NOT NULL, UNIQUE(scope,kind,id)
);
CREATE TABLE IF NOT EXISTS offline_members (
    list INTEGER NOT NULL, position INTEGER NOT NULL, track INTEGER NOT NULL,
    PRIMARY KEY(list,position)
);
CREATE INDEX IF NOT EXISTS offline_refs ON offline_members(track);
CREATE TABLE IF NOT EXISTS offline_tracks (
    ticket INTEGER PRIMARY KEY AUTOINCREMENT, scope BLOB NOT NULL, id TEXT NOT NULL,
    metadata BLOB NOT NULL, UNIQUE(scope,id)
);
-- Updating display metadata during a refresh must leave the recording alone.
CREATE TABLE IF NOT EXISTS offline_audio (
    ticket INTEGER PRIMARY KEY, expires INTEGER NOT NULL, size INTEGER NOT NULL,
    checksum BLOB NOT NULL, data BLOB NOT NULL
);
CREATE TRIGGER IF NOT EXISTS offline_track_removed AFTER DELETE ON offline_tracks
BEGIN DELETE FROM offline_audio WHERE ticket=OLD.ticket; END;
-- Recordings are immutable. Replacements use INSERT OR REPLACE.
CREATE TRIGGER IF NOT EXISTS offline_audio_changed AFTER UPDATE OF data,checksum,size ON offline_audio
BEGIN DELETE FROM offline_audio WHERE ticket=OLD.ticket; END;";

/// The same response cannot be saved by retrying an interrupted download.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Restriction {
    #[error("The recording exceeds the offline size limit")]
    TooLarge,
    #[error("The recording cannot be stored offline")]
    NotCacheable,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Offline access is unavailable")]
    Denied,
    #[error("The offline selection changed")]
    Stale,
    #[error("Invalid offline metadata")]
    Invalid,
    #[error("The recording is incomplete or expired")]
    Incomplete,
    #[error(transparent)]
    Restricted(#[from] Restriction),
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    #[error(transparent)]
    Transfer(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Explicit permission from the service. An export to the local library has its own policy.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rights {
    /// Exclusive upper bound in Unix seconds.
    pub expires: u64,
    pub cache: bool,
    pub pin: bool,
    pub retain_on_logout: bool,
}

impl Rights {
    /// Keeping a copy after sign-out requires permission at the time of sign-out.
    pub fn can_retain(self) -> bool {
        self.can_retain_at(unix_now())
    }

    pub(super) fn can_retain_at(self, at: u64) -> bool {
        self.pin && self.retain_on_logout && self.expires > at
    }
}

/// Capture this before starting work. A change to the grant invalidates outstanding replies.
#[derive(Clone)]
pub struct Grant {
    provider: String,
    digest: [u8; 32],
    session: u64,
    scope: [u8; 32],
    revision: i64,
    rights: Rights,
}

impl Grant {
    /// Use the stable, nonsecret account ID verified by the service. The registry's
    /// credential slot changes on sign-out and cannot identify a returning listener.
    pub(crate) fn authorize(
        db: &mut Connection,
        registry: &Registry,
        (provider, digest): (&str, [u8; 32]),
        session: u64,
        account: &str,
        rights: Rights,
        current: impl Fn() -> bool,
    ) -> Result<Self> {
        if !valid(account, 256)
            || account.trim() != account
            || rights.expires > i64::MAX as u64
            || rights.retain_on_logout && !rights.pin
            || registry.session_epoch(provider, digest).ok() != Some(session)
            || !registry.get(provider).is_ok_and(|p| p.digest == digest && p.manifest.provides_offline())
        {
            return Err(Error::Denied);
        }
        let scope = key(&[b"offline-v1", provider.as_bytes(), &digest, account.as_bytes()]);
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !current() {
            return Err(Error::Stale);
        }
        let commit = |tx: rusqlite::Transaction<'_>| -> Result<()> {
            if registry.session_epoch(provider, digest).ok() != Some(session) {
                return Err(Error::Denied);
            }
            if !current() {
                return Err(Error::Stale);
            }
            tx.commit()?;
            Ok(())
        };
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(cache::SCHEMA)?;
        let prior: Option<(i64, [u8; 32], bool)> = tx
            .query_row(
                "SELECT session,scope,pin AND retain AND expires>?2 FROM offline_access WHERE provider=?1",
                params![provider, unix_now() as i64],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((old_session, old_scope, retain)) = prior {
            // A Remote carries a session epoch. It cannot distinguish two listeners within that epoch.
            if old_session as u64 == session && old_scope != scope {
                cache::forget(&tx, old_scope)?;
                tx.execute("UPDATE offline_access SET expires=0,revision=random() WHERE provider=?1", [provider])?;
                commit(tx)?;
                return Err(Error::Denied);
            }
            if old_session as u64 != session || !rights.cache {
                cache::forget(&tx, old_scope)?;
            }
            // Sign-out can retire the registry session just before the player exits.
            if old_session as u64 != session && !retain {
                forget(&tx, old_scope)?;
            }
        }
        let revision = tx.query_row(
            "INSERT INTO offline_access(provider,digest,session,scope,expires,cache,pin,retain)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(provider) DO UPDATE SET digest=?2,session=?3,scope=?4,expires=?5,cache=?6,pin=?7,retain=?8,
             revision=CASE WHEN digest=?2 AND session=?3 AND scope=?4 AND expires<=?5 AND cache=?6 AND pin=?7
                 AND retain=?8 THEN revision ELSE excluded.revision END RETURNING revision",
            params![
                provider,
                digest,
                session as i64,
                scope,
                rights.expires as i64,
                rights.cache,
                rights.pin,
                rights.retain_on_logout
            ],
            |r| r.get(0),
        )?;
        let grant = Self { provider: provider.into(), digest, session, scope, revision, rights };
        // A negative response must retire a previous grant even in the same session.
        commit(tx)?;
        grant.check(db, registry)?;
        Ok(grant)
    }

    /// Restore a still valid session without contacting the source or opening a credential.
    pub(crate) fn resume(db: &Connection, registry: &Registry, provider: &str, digest: [u8; 32]) -> Result<Self> {
        let grant = Self::stored(db, provider, digest)?.ok_or(Error::Denied)?;
        grant.check(db, registry)?;
        Ok(grant)
    }

    pub(crate) fn stored(db: &Connection, provider: &str, digest: [u8; 32]) -> Result<Option<Self>> {
        if !initialized(db)? {
            return Ok(None);
        }
        Ok(db
            .query_row(
                "SELECT session,scope,revision,expires,cache,pin,retain FROM offline_access
                 WHERE provider=?1 AND digest=?2",
                params![provider, digest],
                |r| {
                    Ok(Self {
                        provider: provider.into(),
                        digest,
                        session: r.get::<_, i64>(0)? as u64,
                        scope: r.get(1)?,
                        revision: r.get(2)?,
                        rights: Rights {
                            expires: r.get::<_, i64>(3)?.max(0) as u64,
                            cache: r.get(4)?,
                            pin: r.get(5)?,
                            retain_on_logout: r.get(6)?,
                        },
                    })
                },
            )
            .optional()?)
    }

    pub fn rights(&self) -> Rights {
        self.rights
    }

    pub(crate) fn provider(&self) -> &str {
        &self.provider
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub(super) fn cache_key(&self, online: &[u8; 32]) -> [u8; 32] {
        key(&[&self.scope, online])
    }

    /// Call on the decoder worker as well, including while reading locally saved bytes.
    pub(crate) fn check(&self, db: &Connection, registry: &Registry) -> Result<()> {
        if registry.session_epoch(&self.provider, self.digest).ok() != Some(self.session) || !self.current(db)? {
            return Err(Error::Denied);
        }
        Ok(())
    }

    fn current(&self, db: &Connection) -> rusqlite::Result<bool> {
        Ok((self.rights.cache || self.rights.pin)
            && unix_now() < self.rights.expires
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM offline_access WHERE provider=?1 AND revision=?2 AND scope=?3)",
                params![self.provider, self.revision, self.scope],
                |r| r.get::<_, bool>(0),
            )?)
    }

    pub(crate) fn open<'a>(
        &'a self,
        db: &'a mut Connection,
        registry: &'a Registry,
        cache: &'a MediaCache,
        current: &'a dyn Fn() -> bool,
    ) -> Offline<'a> {
        Offline { db, grant: self, registry, cache: &cache.audio, metadata: &cache.metadata, current }
    }

    pub(super) fn belongs_to(&self, provider: &str, digest: [u8; 32], session: u64) -> bool {
        self.provider == provider && self.digest == digest && self.session == session
    }

    pub(crate) fn has_pins(&self, db: &Connection) -> Result<bool> {
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM offline_pins WHERE scope=?1)", [self.scope], |row| row.get(0))?)
    }

    /// The registry can already have retired the session. A late logout must never
    /// remove a more recent grant or a different listener's recordings.
    pub(crate) fn logout_at(&self, db: &mut Connection, keep: bool, at: u64) -> Result<()> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute(
            "DELETE FROM offline_access WHERE provider=?1 AND revision=?2 AND scope=?3",
            params![self.provider, self.revision, self.scope],
        )? != 1
        {
            return Err(Error::Stale);
        }
        cache::forget(&tx, self.scope)?;
        if !(keep && self.rights.can_retain_at(at)) {
            forget(&tx, self.scope)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn owns(&self, track: &Remote) -> bool {
        track.provider == self.provider && track.digest == self.digest && track.session == Some(self.session)
    }

    fn metadata(&self, track: &Remote) -> Result<Vec<u8>> {
        if !self.owns(track) || !valid_id(&track.id) {
            return Err(Error::Invalid);
        }
        // Remote already omits artwork, queue context, likes and provider actions.
        let mut copy = track.clone();
        copy.session = None;
        copy.radio_cursor = None;
        copy.collection = None;
        copy.offline_only = false;
        copy.album_id = copy.album_id.filter(|id| valid_id(id));
        copy.artist_id = copy.artist_id.filter(|id| valid_id(id));
        let bytes = serde_json::to_vec(&copy).map_err(|_| Error::Invalid)?;
        if bytes.windows(3).any(|s| s == b"://") {
            return Err(Error::Invalid);
        }
        Ok(bytes)
    }

    // A bad metadata blob invalidates this copy. Database and grant errors still abort the read.
    fn restore(&self, id: &str, bytes: &[u8]) -> Option<Remote> {
        let track: Remote = serde_json::from_slice(bytes).ok()?;
        if !valid_id(id) || track.id != id || track.provider != self.provider || track.digest != self.digest {
            return None;
        }
        Some(track.in_session(self.session).for_offline())
    }

    fn playable_metadata(&self, id: &str, bytes: &[u8]) -> Option<Remote> {
        self.restore(id, bytes).filter(|track| !track.extension.is_empty())
    }

    fn unavailable(&self, id: &str) -> Remote {
        let id = if valid_id(id) { id } else { "" };
        Remote::missing_offline(
            self.provider.clone(),
            self.digest,
            id.to_owned(),
            honeyamp_i18n::tr("playlist-unavailable").into(),
        )
        .in_session(self.session)
    }
}

fn forget(db: &Connection, scope: [u8; 32]) -> Result<()> {
    db.execute(
        "DELETE FROM offline_members WHERE list IN (SELECT revision FROM offline_pins WHERE scope=?1)",
        [scope],
    )?;
    db.execute("DELETE FROM offline_pins WHERE scope=?1", [scope])?;
    db.execute("DELETE FROM offline_tracks WHERE scope=?1", [scope])?;
    Ok(())
}

fn initialized(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='offline_access')", [], |r| r.get(0))
}

fn valid(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= limit
        && !value.contains("://")
        && !value.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn valid_id(id: &str) -> bool {
    valid(id, 256) && id.trim() == id && !id.starts_with("//") && !id.contains('?')
}

/// The revision changes on every replacement, even after removing and adding the same ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub kind: Kind,
    pub id: String,
    pub title: String,
    revision: i64,
    grant: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refresh {
    None,
    Offer(Vec<Pin>),
    Automatic(Vec<Pin>),
}

/// Borrow the audio store's SQLite connection on a worker. No transaction spans a network request.
pub struct Offline<'a> {
    db: &'a mut Connection,
    registry: &'a Registry,
    grant: &'a Grant,
    cache: &'a Store,
    metadata: &'a Store,
    current: &'a dyn Fn() -> bool,
}

impl Offline<'_> {
    fn run<T>(&mut self, write: bool, action: impl FnOnce(&Connection, &Grant) -> Result<T>) -> Result<T> {
        if write && !self.grant.rights.pin {
            return Err(Error::Denied);
        }
        self.transaction(write, action)
    }

    // Artwork can also belong to a cache entry under a grant that forbids pinning.
    fn transaction<T>(&mut self, write: bool, action: impl FnOnce(&Connection, &Grant) -> Result<T>) -> Result<T> {
        let tx = self.db.transaction_with_behavior(if write {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        })?;
        if !(self.current)() {
            return Err(Error::Stale);
        }
        self.grant.check(&tx, self.registry)?;
        let result = action(&tx, self.grant)?;
        if write {
            self.grant.check(&tx, self.registry)?;
            if !(self.current)() {
                return Err(Error::Stale);
            }
        }
        tx.commit()?;
        // A concurrent logout can commit while a read transaction sees an older snapshot.
        self.grant.check(self.db, self.registry)?;
        Ok(result)
    }

    pub fn has_pins(&mut self) -> Result<bool> {
        self.run(false, |db, grant| Ok(grant.rights.pin && grant.has_pins(db)?))
    }

    pub fn pins(&mut self) -> Result<Vec<Pin>> {
        self.run(false, |db, grant| {
            if !grant.rights.pin {
                return Ok(Vec::new());
            }
            let mut query =
                db.prepare("SELECT kind,id,title,revision FROM offline_pins WHERE scope=?1 ORDER BY revision")?;
            let mut rows = query.query([grant.scope])?;
            let mut pins = Vec::new();
            while let Some(row) = rows.next()? {
                let kind = match row.get::<_, String>(0)?.as_str() {
                    "track" => Kind::Track,
                    "album" => Kind::Album,
                    "playlist" => Kind::Playlist,
                    _ => return Err(Error::Invalid),
                };
                pins.push(Pin {
                    kind,
                    id: row.get(1)?,
                    title: row.get(2)?,
                    revision: row.get(3)?,
                    grant: grant.revision,
                });
            }
            Ok(pins)
        })
    }

    pub fn reconnect(&mut self, online: bool, data_saver: bool) -> Result<Refresh> {
        if !online {
            return Ok(Refresh::None);
        }
        let lists: Vec<_> = self.pins()?.into_iter().filter(|pin| pin.kind == Kind::Playlist).collect();
        Ok(if lists.is_empty() {
            Refresh::None
        } else if data_saver {
            Refresh::Offer(lists)
        } else {
            Refresh::Automatic(lists)
        })
    }

    pub fn pin(&mut self, kind: Kind, id: &str, title: &str, tracks: &[Remote]) -> Result<Pin> {
        self.replace(None, kind, id, title, tracks)
    }

    /// Submit only a complete playlist response. A failed page leaves the previous list in place.
    pub fn refresh(&mut self, previous: &Pin, title: &str, tracks: &[Remote]) -> Result<Pin> {
        if previous.kind != Kind::Playlist {
            return Err(Error::Invalid);
        }
        self.replace(Some(previous), previous.kind, &previous.id, title, tracks)
    }

    fn replace(&mut self, previous: Option<&Pin>, kind: Kind, id: &str, title: &str, tracks: &[Remote]) -> Result<Pin> {
        let tag = match kind {
            Kind::Track if tracks.len() == 1 && tracks[0].id == id => "track",
            Kind::Album if !tracks.is_empty() => "album",
            Kind::Playlist => "playlist",
            _ => return Err(Error::Invalid),
        };
        if !valid_id(id) || !valid(title, 512) {
            return Err(Error::Invalid);
        }
        self.run(true, |db, grant| {
            let old: Option<i64> = db
                .query_row(
                    "SELECT revision FROM offline_pins WHERE scope=?1 AND kind=?2 AND id=?3",
                    params![grant.scope, tag, id],
                    |r| r.get(0),
                )
                .optional()?;
            if previous.is_some_and(|pin| pin.grant != grant.revision || Some(pin.revision) != old) {
                return Err(Error::Stale);
            }
            if let Some(old) = old {
                db.execute("DELETE FROM offline_members WHERE list=?1", [old])?;
            }
            let revision = db.query_row(
                "INSERT OR REPLACE INTO offline_pins(scope,kind,id,title) VALUES(?1,?2,?3,?4) RETURNING revision",
                params![grant.scope, tag, id, title],
                |r| r.get::<_, i64>(0),
            )?;
            let mut save = db.prepare(
                "INSERT INTO offline_tracks(scope,id,metadata) VALUES(?1,?2,?3)
                 ON CONFLICT(scope,id) DO UPDATE SET metadata=CASE WHEN ?4 THEN excluded.metadata ELSE metadata END
                 RETURNING ticket",
            )?;
            let mut insert = db.prepare("INSERT INTO offline_members VALUES(?1,?2,?3)")?;
            for (position, track) in tracks.iter().enumerate() {
                let metadata = grant.metadata(track)?;
                let ticket: i64 = save
                    .query_row(params![grant.scope, track.id, metadata, !track.extension.is_empty()], |r| r.get(0))?;
                insert.execute(params![revision, position as i64, ticket])?;
            }
            if old.is_some() {
                prune(db, grant)?;
            }
            Ok(Pin { kind, id: id.into(), title: title.into(), revision, grant: grant.revision })
        })
    }

    pub fn unpin(&mut self, pin: &Pin) -> Result<()> {
        self.run(true, |db, grant| {
            if pin.grant != grant.revision
                || db.execute(
                    "DELETE FROM offline_pins WHERE scope=?1 AND revision=?2",
                    params![grant.scope, pin.revision],
                )? != 1
            {
                return Err(Error::Stale);
            }
            db.execute("DELETE FROM offline_members WHERE list=?1", [pin.revision])?;
            prune(db, grant)
        })
    }

    /// Remove all pins for this account, without changing ordinary cache entries.
    pub fn clear(&mut self) -> Result<()> {
        self.run(true, |db, grant| forget(db, grant.scope))
    }

    /// Include missing occurrences so that a partial list still shows its original order.
    pub fn tracks(&mut self, pin: &Pin) -> Result<Vec<Remote>> {
        let cache = self.cache;
        let generation = cache.generation();
        self.run(false, |db, grant| {
            if !grant.rights.pin
                || pin.grant != grant.revision
                || !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM offline_pins WHERE revision=?1 AND scope=?2)",
                    params![pin.revision, grant.scope],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(Error::Stale);
            }
            let mut query = db.prepare(
                "SELECT id,metadata FROM offline_members JOIN offline_tracks ON track=ticket
                 WHERE list=?1 AND scope=?2 ORDER BY position",
            )?;
            let mut rows = query.query(params![pin.revision, grant.scope])?;
            let mut tracks = Vec::new();
            let mut used_cache = false;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let track = grant.restore(&id, &row.get::<_, Vec<u8>>(1)?);
                if track.as_ref().is_none_or(Remote::offline_placeholder)
                    && cache.readable()
                    && let Some((cached, _)) = cache::lookup(db, grant, &id)?
                {
                    used_cache = true;
                    tracks.push(cached);
                } else {
                    tracks.push(track.unwrap_or_else(|| grant.unavailable(&id)));
                }
            }
            if used_cache && generation != cache.generation() {
                return Err(Error::Stale);
            }
            Ok(tracks)
        })
    }
}

fn prune(db: &Connection, grant: &Grant) -> Result<()> {
    db.execute(
        "DELETE FROM offline_tracks WHERE scope=?1 AND NOT EXISTS(SELECT 1 FROM offline_members WHERE track=ticket)",
        [grant.scope],
    )?;
    Ok(())
}
