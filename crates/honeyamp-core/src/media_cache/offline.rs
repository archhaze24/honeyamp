//! Short database leases for decoder and download workers.

use super::{MediaCache, Ordering, PLAYBACK_WAIT, Store, WORKER_WAIT};
use crate::net::offline::{CacheRecord, Error, Grant, Offline, Part, Result, Rights};
use honeyamp_plugins::Registry;
use std::sync::Arc;

impl MediaCache {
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
        let mut db = self.audio.open()?;
        db.busy_timeout(WORKER_WAIT)?;
        Grant::authorize(&mut db, registry, provider, digest, session, account, rights)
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

    pub(crate) fn check_offline(&self, registry: &Registry, grant: &Grant) -> Result<()> {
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
        let mut db = self.audio.existing_cache(WORKER_WAIT)?.ok_or(Error::Denied)?;
        grant.check(&db, registry)?;
        action(&mut grant.open(&mut db, registry, &self.audio))
    }

    /// Lock or remove this account's pins. An ordinary cache hit never survives logout.
    pub fn logout_offline(&self, grant: &Grant, keep: bool) -> Result<()> {
        self.logout_offline_at(grant, keep, crate::net::unix_now())
    }

    pub(crate) fn logout_offline_at(&self, grant: &Grant, keep: bool, at: u64) -> Result<()> {
        let mut db = self.audio.existing_cache(WORKER_WAIT)?.ok_or(Error::Denied)?;
        grant.logout_at(&mut db, keep, at)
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

    pub(crate) fn put_audio(&self, id: &[u8; 32], data: &[u8], part: Part, current: impl Fn() -> bool) -> bool {
        !data.is_empty()
            && self.fits(data.len() as u64)
            && current()
            && self.write(Some((id, data)), Some(part), current).unwrap_or(false)
    }
}
