//! Online entries can play a saved recording without losing their service
//! actions. An Offline entry must never fall through to the service resolver.

use super::{Access, Analysis, Gate, MediaSource, Registry, Remote, Source, StreamBuffer, StreamRequest};
use crate::{
    net::{offline, stream, unix_now},
    player::Waveform,
    queue::EntryId,
};
use std::{
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc, Mutex, Weak,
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
    fn saved_gate(&self) -> Option<&Gate> {
        let gate = self.gate.as_ref()?;
        if gate.server_revoked.load(Ordering::Acquire) {
            return None;
        }
        // Online queues keep their network and server restrictions even if
        // the bytes turn out to be local.
        if !self.item.offline_only()
            && (!gate.is_on() || gate.server.as_ref().is_some_and(|pin| pin.plugin() == self.item.provider))
        {
            return None;
        }
        Some(gate)
    }

    /// Check already decoded packets without asking the database or the service.
    pub(crate) fn saved_expired(&self) -> bool {
        self.saved_expired_at(unix_now())
    }

    pub(super) fn saved_expired_at(&self, now: u64) -> bool {
        self.live.lock().map_or(true, |live| {
            live.saved.as_ref().is_some_and(|saved| now >= saved.expires || saved.permit.retired())
        })
    }

    /// Restore the paused entry without loading the audio or resolving a URL.
    pub(crate) fn saved_waveform(&self, entry: EntryId) -> Option<Waveform> {
        self.with_saved_peaks(|peaks| peaks.read(entry)).flatten()
    }

    /// A complete recording also needs no speculative download, even when
    /// its waveform hasn't been built yet.
    pub(super) fn with_saved_peaks<T>(&self, read: impl FnOnce(stream::WaveformCache) -> T) -> Option<T> {
        let gate = self.saved_gate()?;
        let cache = gate.media_cache.as_ref()?;
        let track = &self.item;
        let registry = Registry::open(gate.registry.as_ref()?).ok()?;
        let grant = cache.resume_offline(&registry, &track.provider, track.digest).ok()?;
        let generation = cache.audio.generation();
        let (version, expires) = cache.offline(&registry, &grant, |store| store.recording_version(track)).ok()??;
        let peaks = stream::WaveformCache::new(
            &cache.metadata,
            cache.metadata.generation(),
            &grant.cache_key(&version),
            &track.extension,
        );
        let wave = read(peaks);
        cache.check_offline(&registry, &grant).ok()?;
        self.saved_gate()?;
        (generation == cache.audio.generation() && unix_now() < expires).then_some(wave)
    }

    pub(super) fn saved_response(&self, cancelled: &Arc<AtomicBool>) -> io::Result<Option<Arc<dyn StreamBuffer>>> {
        match self.open_saved(cancelled.clone()) {
            Ok(saved) => Ok(Some(saved)),
            Err(_) if !self.item.offline_only() && !self.session_revoked() => Ok(None),
            Err(error) => {
                // A failed Offline retry must leave the entry paused. Cancelling
                // an obsolete decoder must not retire an otherwise valid source.
                if matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound)
                    && !cancelled.load(Ordering::Acquire)
                {
                    self.revoked.store(true, Ordering::Release);
                }
                Err(error)
            }
        }
    }

    fn open_saved(&self, cancelled: Arc<AtomicBool>) -> io::Result<Arc<dyn StreamBuffer>> {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let gate = self.saved_gate().ok_or_else(denied)?;
        let path = gate.registry.as_ref().ok_or_else(denied)?;
        let cache = gate.media_cache.clone().ok_or_else(denied)?;
        if cancelled.load(Ordering::Acquire) {
            return Err(denied());
        }
        let track = &self.item;
        let online = (!track.offline_only()).then(|| (gate.switch.clone(), gate.switch.0.load(Ordering::Acquire)));
        let registry = Registry::open(path).map_err(|_| denied())?;
        let grant = cache.resume_offline(&registry, &track.provider, track.digest).map_err(|_| denied())?;
        let audio = cache
            .offline(&registry, &grant, |store| store.recording(track))
            .map_err(|_| denied())?
            .ok_or(io::ErrorKind::NotFound)?;
        // Keep derived peaks in the metadata budget. Writing them must never
        // evict a block of the very song the listener just saved.
        let peaks = stream::WaveformCache::new(
            &cache.metadata,
            cache.metadata.generation(),
            &grant.cache_key(&audio.version),
            &track.extension,
        );
        let permit = cache.readers.watch(&grant);
        let expires = audio.expires.min(grant.rights().expires);
        let registry = Mutex::new(registry);
        let revoked = self.revoked.clone();
        let server = gate.server_revoked.clone();
        let active = permit.clone();
        let allowed: Access = Arc::new(move || {
            if cancelled.load(Ordering::Acquire)
                || online
                    .as_ref()
                    .is_some_and(|(switch, epoch)| !switch.is_on() || switch.0.load(Ordering::Acquire) != *epoch)
            {
                return false;
            }
            if unix_now() < expires
                && !active.retired()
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
        let data = Arc::new(audio.data);
        let mut live = self.live.lock().map_err(|_| denied())?;
        live.reset_response();
        live.saved = Some(Saved { check: allowed.clone(), permit, expires });
        live.pending = Some(Analysis::Saved(Pending { data: Arc::downgrade(&data), allowed: allowed.clone(), peaks }));
        Ok(Arc::new(SavedBuffer { data, allowed }))
    }
}

// A buffered stream keeps the same response across seeks. Reuse the checked
// bytes for every decoder cursor without retaining a copy in the queue.
struct SavedBuffer {
    data: Arc<Vec<u8>>,
    allowed: Access,
}

impl StreamBuffer for SavedBuffer {
    fn reader(self: Arc<Self>) -> io::Result<Box<dyn MediaSource>> {
        self.check_access()?;
        Ok(Box::new(Reader::new(self.data.clone(), self.allowed.clone())))
    }

    fn check_access(&self) -> io::Result<()> {
        if (self.allowed)() { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    fn decoded_to(&self, _: u64) {}

    fn is_complete(&self) -> bool {
        true
    }

    fn check_seek(&self, _: u64) -> Result<(), honeyamp_audio::DecodeError> {
        Ok(())
    }
}

// A queued successor can be discarded before it plays. Only the decoder
// keeps its recording alive until the waveform worker actually starts.
pub(super) struct Pending {
    data: Weak<Vec<u8>>,
    allowed: Access,
    peaks: stream::WaveformCache,
}

impl Pending {
    pub(super) fn analyse(self, extension: &str, entry: EntryId, cancel: &AtomicBool) -> Option<Waveform> {
        let active = || !cancel.load(Ordering::Acquire) && (self.allowed)();
        if !active() {
            return None;
        }
        if let Some(wave) = self.peaks.read(entry) {
            return active().then_some(wave);
        }
        let reader = Reader::new(self.data.upgrade()?, self.allowed.clone());
        let peaks = honeyamp_audio::stream_peaks(Box::new(reader), extension, stream::WaveformCache::N, cancel).ok()?;
        if peaks.frames == 0 || !active() {
            return None;
        }
        self.peaks.save(&peaks, || !cancel.load(Ordering::Acquire));
        active().then_some(Waveform { entry, path: Default::default(), min: peaks.min, max: peaks.max, rms: peaks.rms })
    }
}

// Give each cursor its own position without copying the recording into an Arc<[u8]>.
struct Bytes(Arc<Vec<u8>>);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

struct Reader {
    data: io::Cursor<Bytes>,
    allowed: Access,
}

impl Reader {
    fn new(data: Arc<Vec<u8>>, allowed: Access) -> Self {
        Self { data: io::Cursor::new(Bytes(data)), allowed }
    }
}

impl MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.data.get_ref().as_ref().len() as u64)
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
