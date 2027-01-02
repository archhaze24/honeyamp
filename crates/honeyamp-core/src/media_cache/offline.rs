//! Short database leases for decoder and download workers.

use super::{MediaCache, Ordering, PLAYBACK_WAIT, Store, WORKER_WAIT};
use crate::net::offline::{CacheRecord, Error, Grant, Offline, Part, Result, Rights};
use honeyamp_plugins::{Registry, source::offline::Access};
use std::sync::Arc;

impl MediaCache {
    /// Ask the service without a database lease. Recheck the request after
    /// waiting for the SQLite writer, including when the service denies access.
    pub fn verify_offline(
        &self,
        registry: &Registry,
        provider: &str,
        digest: [u8; 32],
        session: u64,
        current: impl Fn() -> bool,
        request: impl FnOnce() -> std::result::Result<Access, String>,
    ) -> Result<Grant> {
        if !current() {
            return Err(Error::Stale);
        }
        let reply = request();
        if !current() {
            return Err(Error::Stale);
        }
        let Ok(access) = reply else {
            // A failed call leaves the previous grant usable until its deadline.
            let grant = self.resume_offline(registry, provider, digest)?;
            if grant.session() != session {
                return Err(Error::Denied);
            }
            return if current() { Ok(grant) } else { Err(Error::Stale) };
        };
        let rights = Rights {
            expires: access.expires,
            cache: access.cache,
            pin: access.pin,
            retain_on_logout: access.retain_on_logout,
        };
        self.authorize_offline_if(registry, (provider, digest), session, &access.account, rights, current)
    }

    /// Record a live service response, including a denial. Only an opaque,
    /// service-verified account ID can unlock retained copies.
    pub fn authorize_offline(
        &self,
        registry: &Registry,
        provider: &str,
        digest: [u8; 32],
        session: u64,
        account: &str,
        rights: Rights,
    ) -> Result<Grant> {
        self.authorize_offline_if(registry, (provider, digest), session, account, rights, || true)
    }

    pub(crate) fn authorize_offline_if(
        &self,
        registry: &Registry,
        source: (&str, [u8; 32]),
        session: u64,
        account: &str,
        rights: Rights,
        current: impl Fn() -> bool,
    ) -> Result<Grant> {
        let mut db = self.audio.open()?;
        db.busy_timeout(WORKER_WAIT)?;
        let result = Grant::authorize(&mut db, registry, source, session, account, rights, current);
        // A denial can commit a revocation even though no usable grant comes back.
        if matches!(result, Ok(_) | Err(Error::Denied)) {
            self.readers.refresh(&db, source.0);
        }
        result
    }

    /// Check the installed package and the last service grant without a request.
    pub fn resume_offline(&self, registry: &Registry, provider: &str, digest: [u8; 32]) -> Result<Grant> {
        let db = self.audio.existing_cache(PLAYBACK_WAIT)?.ok_or(Error::Denied)?;
        Grant::resume(&db, registry, provider, digest)
    }

    /// Capture the session's cleanup handle and whether the listener has pins to lose.
    /// Expired access permits this warning and deletion, never listing or playing a copy.
    pub fn logout_grant(
        &self,
        registry: &Registry,
        provider: &str,
        digest: [u8; 32],
        session: u64,
    ) -> Result<Option<(Grant, bool)>> {
        let Some(db) = self.audio.existing_cache(WORKER_WAIT)? else { return Ok(None) };
        let grant = Grant::stored(&db, provider, digest)?;
        if registry.session_epoch(provider, digest).ok() != Some(session) {
            return Err(Error::Denied);
        }
        let Some(grant) = grant.filter(|grant| grant.session() == session) else { return Ok(None) };
        let has_pins = grant.has_pins(&db)?;
        Ok(Some((grant, has_pins)))
    }

    /// Check the current grant again before handling a saved track on a worker.
    pub fn check_offline(&self, registry: &Registry, grant: &Grant) -> Result<()> {
        let db = self.audio.existing_cache(PLAYBACK_WAIT)?.ok_or(Error::Denied)?;
        grant.check(&db, registry)
    }

    /// Run local operations on a worker. Release this lease before requesting any downloads.
    pub fn offline<T>(
        &self,
        registry: &Registry,
        grant: &Grant,
        action: impl FnOnce(&mut Offline<'_>) -> Result<T>,
    ) -> Result<T> {
        self.offline_if(registry, grant, || true, action)
    }

    /// Check cancellation after waiting for a writer and before committing a change.
    /// The check runs inside the transaction and must not perform I/O.
    pub fn offline_if<T>(
        &self,
        registry: &Registry,
        grant: &Grant,
        current: impl Fn() -> bool,
        action: impl FnOnce(&mut Offline<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut db = self.audio.existing_cache(WORKER_WAIT)?.ok_or(Error::Denied)?;
        grant.check(&db, registry)?;
        action(&mut grant.open(&mut db, registry, self, &current))
    }

    /// Lock or remove this account's pins. An ordinary cache hit never survives logout.
    pub fn logout_offline(&self, grant: &Grant, keep: bool) -> Result<()> {
        self.logout_offline_at(grant, keep, crate::net::unix_now())
    }

    pub(crate) fn logout_offline_at(&self, grant: &Grant, keep: bool, at: u64) -> Result<()> {
        let mut db = self.audio.existing_cache(WORKER_WAIT)?.ok_or(Error::Denied)?;
        grant.logout_at(&mut db, keep, at)?;
        self.readers.refresh(&db, grant.provider());
        Ok(())
    }
}

impl Store {
    pub(crate) fn for_offline(&self, record: CacheRecord) -> Self {
        Self { offline: Some(Arc::new(record)), ..self.clone() }
    }

    pub(crate) fn readable(&self) -> bool {
        self.pending_clear.load(Ordering::Acquire) == 0 && self.fits(1)
    }

    pub(crate) fn indexes_audio(&self) -> bool {
        self.offline.is_some()
    }

    pub(crate) fn active_record(&self) -> Option<&CacheRecord> {
        let record = self.offline.as_deref()?;
        let db = self.existing_cache(PLAYBACK_WAIT).ok()??;
        record.current(&db).ok()?.then_some(record)
    }

    pub(crate) fn put_audio(&self, id: &[u8; 32], data: &[u8], part: Part, current: impl Fn() -> bool) -> bool {
        !data.is_empty()
            && self.fits(data.len() as u64)
            && current()
            && self.write(Some((id, data)), Some(part), current).unwrap_or(false)
    }
}
