//! A completed response is one cache entry. A URL change, another session or an
//! expired entry requires a new GET. Never join two bodies without a validator.
use std::sync::{Arc, OnceLock, mpsc};

use super::super::{Access, RangeCache, header, plugin_http};
use super::LIMIT;
use crate::media_cache::{Store, key};
use crate::net::{offline::Part, unix_now};
use ureq::http::HeaderMap;

// Keep the absolute expiration time under the same checksum as the audio.
pub(super) const PREFIX: usize = size_of::<u64>();

#[derive(Clone)]
pub(super) struct Slot {
    store: Store,
    generation: u64,
    id: [u8; 32],
}

impl Slot {
    pub(super) fn new((store, scope): &RangeCache, url: &str) -> Option<Self> {
        store.fits(1).then(|| Self {
            store: store.clone(),
            generation: store.generation(),
            id: key(&[scope, b"buffered-v1", url.as_bytes()]),
        })
    }

    pub(super) fn current(&self, len: u64) -> bool {
        self.store.generation() == self.generation && self.store.fits(len.saturating_add(PREFIX as u64))
    }

    pub(super) fn indexes_audio(&self) -> bool {
        self.store.indexes_audio()
    }

    pub(super) fn save_peaks(
        &self,
        bytes: &[u8],
        extension: &str,
        peaks: &honeyamp_audio::Peaks,
        active: impl Fn() -> bool,
    ) {
        let Some(record) = self.store.active_record() else { return };
        // A temporary URL can serve different bytes on a later play. Match
        // the checksum of the complete entry, including its expiry prefix.
        let waveform = record.waveform(&key(&[bytes]), extension);
        waveform.save(peaks, || active() && self.store.active_record().is_some());
    }

    pub(super) fn can_store(&self, length: Option<u64>) -> bool {
        // A connection close alone cannot prove that the recording is complete.
        (length.is_some() || !self.store.indexes_audio()) && self.current(length.unwrap_or_default())
    }

    pub(super) fn load(&self) -> Option<Vec<u8>> {
        let bytes = self.store.get_audio(&self.id, LIMIT + PREFIX)?;
        (bytes.len() > PREFIX && fresh(&bytes) && self.current((bytes.len() - PREFIX) as u64)).then_some(bytes)
    }

    pub(super) fn save(&self, bytes: Arc<Vec<u8>>, access: &Access) {
        // Keep hashing and SQLite off the decoder thread. Skip an optional write
        // if another completed response is already waiting for disk space.
        static WRITER: OnceLock<Option<mpsc::SyncSender<Job>>> = OnceLock::new();
        if let Some(writer) = WRITER.get_or_init(|| {
            let (send, receive) = mpsc::sync_channel::<Job>(1);
            std::thread::Builder::new()
                .name("ha-buffer-cache".into())
                .spawn(move || {
                    for job in receive {
                        job.write();
                    }
                })
                .ok()?;
            Some(send)
        }) {
            let _ = writer.try_send(Job { slot: self.clone(), bytes, access: access.clone() });
        }
    }
}

struct Job {
    slot: Slot,
    bytes: Arc<Vec<u8>>,
    access: Access,
}

impl Job {
    fn write(self) {
        let slot = &self.slot;
        let Some(expires) = expiration(&self.bytes) else { return };
        let part = Part { version: slot.id, size: (self.bytes.len() - PREFIX) as u64, block: 0, expires };
        slot.store.put_audio(&slot.id, &self.bytes, part, || {
            slot.current((self.bytes.len() - PREFIX) as u64) && fresh(&self.bytes) && self.access.check().is_ok()
        });
    }
}

fn fresh(bytes: &[u8]) -> bool {
    expiration(bytes).is_some_and(|end| end > unix_now())
}

fn expiration(bytes: &[u8]) -> Option<u64> {
    bytes.get(..PREFIX).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes)
}

pub(in crate::net::stream) fn expiry(headers: &HeaderMap, now: u64, offline: bool) -> Option<u64> {
    // All requests use the same identity encoding. Do not reuse a response
    // selected by any other request header.
    for vary in headers.get_all("vary") {
        if vary.to_str().ok()?.split(',').any(|name| !name.trim().eq_ignore_ascii_case("accept-encoding")) {
            return None;
        }
    }
    let age = header(headers, "age").ok()?.map(str::parse::<u64>).transpose().ok()?.unwrap_or(0);
    // Indexed audio has its own service deadline. Do not silently shorten a
    // week-long offline grant to the ordinary one-day HTTP cache lifetime.
    let remaining = if offline {
        plugin_http::limited_lifetime(headers, i64::MAX as u64)
    } else {
        plugin_http::storage_lifetime(headers)
    }?
    .as_secs();
    let date = |value: &str| u64::try_from(chrono::DateTime::parse_from_rfc2822(value).ok()?.timestamp()).ok();
    let mut end = now.checked_add(remaining)?;
    if let Some(sent) = header(headers, "date").ok()? {
        end = end.min(date(sent)?.checked_add(remaining)?.checked_add(age)?);
    }
    if let Some(expires) = header(headers, "expires").ok()? {
        end = end.min(date(expires)?);
    }
    (end > now).then_some(end)
}
