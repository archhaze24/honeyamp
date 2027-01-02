use super::{Download, Error, Grant, Offline, Registry, Result, audio::Cached, cache, params};
use crate::{
    media_cache::MediaCache,
    net::{playback, stream::WaveformCache},
};
use std::{
    io,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

impl Offline<'_> {
    fn check_job(&mut self, job: &Download) -> Result<()> {
        self.run(false, |db, grant| {
            if !grant.rights.pin || !grant.owns(&job.track) {
                return Err(Error::Denied);
            }
            if grant.revision != job.grant
                || !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM offline_tracks WHERE ticket=?1 AND scope=?2 AND id=?3
                     AND EXISTS(SELECT 1 FROM offline_audio WHERE ticket=?1 AND expires>?4
                         AND size>0 AND size=length(data) AND length(checksum)=32)=?5)",
                    params![job.ticket, grant.scope, job.track.id, super::unix_now() as i64, job.metadata_only],
                    |row| row.get::<_, bool>(0),
                )?
            {
                return Err(Error::Stale);
            }
            Ok(())
        })
    }

    /// Save a complete ordinary cache hit without requesting another copy.
    pub fn promote_cached(&mut self, job: &Download, cancelled: &AtomicBool) -> Result<bool> {
        self.check_job(job)?;
        // A metadata repair can finish the job without replacing a still valid recording.
        if job.metadata_only {
            return if job.needs_metadata() { Err(Error::Incomplete) } else { Ok(true) };
        }
        let store = self.cache;
        let generation = store.generation();
        if !store.readable() {
            return Ok(false);
        }
        let Some((_, part)) = cache::lookup(self.db, self.grant, &job.track.id)? else { return Ok(false) };
        let cached = Cached::from_part(&job.track, part);
        let current = || !cancelled.load(Ordering::Acquire) && generation == store.generation() && store.readable();
        match self.promote_checked(job, cached, part.expires, current, |bytes| verify(bytes, job, cancelled)) {
            Ok(()) => Ok(true),
            Err(Error::Incomplete) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

// A successful HTTP response can still be an error page or a truncated recording.
// Keep the peaks from this mandatory decode for the first play.
fn verify(data: Vec<u8>, job: &Download, cancelled: &AtomicBool) -> Result<(Arc<[u8]>, honeyamp_audio::Peaks)> {
    let data: Arc<[u8]> = data.into();
    let reader = io::Cursor::new(data.clone());
    let peaks = honeyamp_audio::stream_peaks(Box::new(reader), &job.track.extension, WaveformCache::N, cancelled);
    if cancelled.load(Ordering::Acquire) {
        return Err(Error::Stale);
    }
    let peaks = peaks.map_err(|_| Error::Incomplete)?;
    if peaks.frames == 0 {
        return Err(Error::Incomplete);
    }
    Ok((data, peaks))
}

impl MediaCache {
    /// Finish a pending pin on a worker. A local promotion needs no network. For
    /// background jobs the caller's live network switch must also honor Data Saver.
    pub fn download_offline(
        &self,
        grant: &Grant,
        job: &Download,
        online: impl Fn() -> bool + Send + Sync + 'static,
        cancelled: Arc<AtomicBool>,
    ) -> Result<()> {
        let path = crate::paths::data_dir().ok_or(Error::Denied)?.join("plugins.sqlite");
        self.download_from(&path, grant, job, online, cancelled)
    }

    pub(in crate::net) fn download_from(
        &self,
        path: &Path,
        grant: &Grant,
        job: &Download,
        online: impl Fn() -> bool + Send + Sync + 'static,
        cancelled: Arc<AtomicBool>,
    ) -> Result<()> {
        if cancelled.load(Ordering::Acquire) {
            return Err(Error::Stale);
        }
        if job.needs_metadata() {
            return Err(Error::Incomplete);
        }
        let registry = Registry::open(path).map_err(|_| Error::Denied)?;
        if self.offline(&registry, grant, |store| store.promote_cached(job, &cancelled))? {
            return Ok(());
        }
        let cache = self.clone();
        let pending = job.clone();
        let approved = grant.clone();
        let db = Mutex::new(registry);
        let stop = cancelled.clone();
        let active = move || {
            !stop.load(Ordering::Acquire)
                && online()
                && db.lock().is_ok_and(|registry| {
                    cache.offline(&registry, &approved, |store| store.check_job(&pending)).is_ok()
                })
        };
        let generation = self.metadata.generation();
        let (data, expires, allowed) = playback::download(path, &job.track, active, cancelled.clone())?;
        let (data, peaks) = verify(data, job, &cancelled)?;
        if !allowed() {
            return Err(Error::Stale);
        }
        let registry = Registry::open(path).map_err(|_| Error::Denied)?;
        self.offline(&registry, grant, |store| {
            let checksum =
                store.save_if(job, &data, data.len(), expires, || !cancelled.load(Ordering::Acquire) && allowed())?;
            store.save_peaks(job, &checksum, generation, &peaks, || !cancelled.load(Ordering::Acquire));
            Ok(())
        })
    }
}
