//! A local queue entry never falls through to the service resolver.

use super::{Access, MediaSource, Registry, Remote, Source, StreamRequest};
use crate::net::{offline, stream, unix_now};
use std::{
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

impl Remote {
    /// Keep a position in an album or playlist when its provider returns no stream metadata.
    /// A valid provider stream always includes a decoder extension.
    pub fn unavailable_offline(provider: String, digest: [u8; 32], row: honeyamp_plugins::source::Item) -> Self {
        let mut track = Self::missing_offline(provider, digest, row.id, row.title);
        track.artist = row.subtitle.unwrap_or_default();
        track.duration_ms = row.duration_ms.unwrap_or_default();
        track.disc = row.disc.and_then(|n| n.try_into().ok());
        track.number = row.number.and_then(|n| n.try_into().ok());
        track
    }

    pub(in crate::net) fn missing_offline(provider: String, digest: [u8; 32], id: String, title: String) -> Self {
        let metadata = super::StreamMetadata {
            title,
            artist: String::new(),
            album: String::new(),
            duration_ms: 0,
            extension: String::new(),
            disc: None,
            number: None,
            year: None,
            bitrate_kbps: None,
            album_artist: None,
            genre: None,
            artist_id: None,
            album_id: None,
            liked: None,
            actions: None,
            artwork: None,
            sequential: false,
            buffered: false,
        };
        Self::from_metadata(provider, digest, id, metadata).for_offline()
    }

    /// A saved list can keep a provider row while it has no decoder metadata.
    pub fn offline_placeholder(&self) -> bool {
        self.offline_only && self.extension.is_empty()
    }

    /// Require locally available bytes even if the network is enabled again.
    pub fn for_offline(mut self) -> Self {
        self.offline_only = true;
        self.actions = Some(Vec::new());
        self.liked = None;
        self.artwork = None;
        self.radio_cursor = None;
        self.station_id = None;
        self.event_context = None;
        self.queue_origin = None;
        self.queue_context = None;
        self
    }

    pub fn offline_only(&self) -> bool {
        self.offline_only
    }
}

pub(super) struct Saved {
    pub(super) check: Access,
    permit: Arc<offline::readers::Permit>,
    expires: u64,
}

impl Source {
    /// Check already decoded packets without asking the database or the service.
    pub(crate) fn saved_expired(&self) -> bool {
        self.item.offline_only() && self.saved_expired_at(unix_now())
    }

    pub(super) fn saved_expired_at(&self, now: u64) -> bool {
        self.live.lock().map_or(true, |live| {
            live.saved.as_ref().is_some_and(|saved| now >= saved.expires || saved.permit.retired())
        })
    }

    pub(super) fn open_saved(&self, cancelled: Arc<AtomicBool>) -> io::Result<Box<dyn MediaSource>> {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let gate = self.gate.as_ref().ok_or_else(denied)?;
        let path = gate.registry.as_ref().ok_or_else(denied)?;
        let cache = gate.media_cache.clone().ok_or_else(denied)?;
        if cancelled.load(Ordering::Acquire) || gate.server_revoked.load(Ordering::Acquire) {
            return Err(denied());
        }
        let registry = Registry::open(path).map_err(|_| denied())?;
        let track = &self.item;
        let grant = cache.resume_offline(&registry, &track.provider, track.digest).map_err(|_| denied())?;
        let audio = cache
            .offline(&registry, &grant, |store| store.recording(track))
            .map_err(|_| denied())?
            .ok_or(io::ErrorKind::NotFound)?;
        let permit = cache.readers.watch(&grant);
        let expires = audio.expires.min(grant.rights().expires);
        let registry = Mutex::new(registry);
        let revoked = self.revoked.clone();
        let server = gate.server_revoked.clone();
        let allowed: Access = Arc::new(move || {
            if cancelled.load(Ordering::Acquire) {
                return false;
            }
            if unix_now() < expires
                && !server.load(Ordering::Acquire)
                && registry.lock().is_ok_and(|db| cache.check_offline(&db, &grant).is_ok())
            {
                return true;
            }
            revoked.store(true, Ordering::Release);
            false
        });
        if !allowed() {
            return Err(denied());
        }
        let mut live = self.live.lock().map_err(|_| denied())?;
        live.reset_analysis();
        live.saved = Some(Saved { check: allowed.clone(), permit, expires });
        Ok(Box::new(Reader { data: io::Cursor::new(audio.data), allowed }))
    }
}

struct Reader {
    data: io::Cursor<Vec<u8>>,
    allowed: Access,
}

impl MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.data.get_ref().len() as u64)
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if !(self.allowed)() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.data.read(out)
    }
}

impl Seek for Reader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        if !(self.allowed)() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.data.seek(from)
    }
}

pub(in crate::net) fn download(
    path: &Path,
    track: &Remote,
    online: impl Fn() -> bool + Send + Sync + 'static,
    cancelled: Arc<AtomicBool>,
) -> offline::Result<(Vec<u8>, u64, Access)> {
    let denied = || offline::Error::Transfer(io::ErrorKind::PermissionDenied.into());
    if !online() || cancelled.load(Ordering::Acquire) {
        return Err(denied());
    }
    let request = StreamRequest {
        provider: track.provider.clone(),
        digest: track.digest,
        session: track.session.ok_or_else(denied)?,
        id: track.id.clone(),
        artwork: None,
        revoked: Arc::default(),
        media_cache: None,
        server: None,
    };
    let (stream, allowed, targets) =
        request.resolve(path, online, &cancelled, Instant::now() + Duration::from_secs(10))?;
    if stream.extension != track.extension || !allowed() {
        return Err(denied());
    }
    let single = stream.sequential || stream.buffered;
    let (data, expires) = stream::download(stream.url, single, allowed.clone(), cancelled, targets)?;
    Ok((data, expires, allowed))
}
