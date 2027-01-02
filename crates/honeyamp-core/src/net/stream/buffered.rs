//! One finite response per play. Playback and optional analysis can advance
//! the same reader. Already received bytes remain readable during a slow GET.
mod cache;
#[cfg(test)]
mod tests;

use super::{Access, Allowed, Foreground, RangeCache, Targets, invalid, sequential};
use crate::{net::unix_now, player::Waveform, queue::EntryId};
pub(super) use cache::expiry;
use cache::{PREFIX, Slot};
use honeyamp_audio::{DecodeError, MediaSource, StreamBuffer};
use std::{
    io::{self, ErrorKind, Read, Seek, SeekFrom},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use ureq::{Body, http::Response};

// Bound RAM even if an origin omits Content-Length or sends a live feed by
// mistake. Continue larger files on the same connection in forward-only mode.
const LIMIT: usize = 64 * 1024 * 1024;

pub(in crate::net) struct Buffer {
    access: Access,
    network: Mutex<Option<sequential::Reader>>,
    state: Mutex<State>,
    decoded: AtomicU64,
    slot: Option<Slot>,
}

#[derive(Clone, Copy)]
enum Status {
    Growing,
    Complete,
    Failed(ErrorKind),
    Forward(u64),
}

struct State {
    // The expiration prefix is never part of a decoder's byte offsets.
    bytes: Arc<Vec<u8>>,
    status: Status,
    saved: bool,
}

impl State {
    fn len(&self) -> u64 {
        (self.bytes.len() - PREFIX) as u64
    }

    fn read_at(&self, pos: u64, out: &mut [u8]) -> io::Result<Option<usize>> {
        if let Status::Forward(offset) = self.status {
            return if pos == offset { Ok(None) } else { Err(ErrorKind::Unsupported.into()) };
        }
        if pos < self.len() {
            let start = PREFIX + pos as usize;
            let n = out.len().min(self.bytes.len() - start);
            out[..n].copy_from_slice(&self.bytes[start..start + n]);
            return Ok(Some(n));
        }
        match self.status {
            Status::Complete => Ok(Some(0)),
            Status::Failed(kind) => Err(kind.into()),
            _ if pos == self.len() => Ok(None),
            _ => Err(invalid()),
        }
    }
}

impl Buffer {
    pub(in crate::net) fn open(
        url: &str,
        allowed: Allowed,
        cancelled: Arc<AtomicBool>,
        targets: &Targets,
    ) -> io::Result<Arc<Self>> {
        let access = Access { allowed, cancelled };
        Self::open_with(url, access, targets.cache.as_ref(), |grant| sequential::response(url, grant, targets))
    }

    fn open_with(
        url: &str,
        access: Access,
        cache: Option<&RangeCache>,
        send: impl FnOnce(&Access) -> io::Result<Response<Body>>,
    ) -> io::Result<Arc<Self>> {
        access.check()?;
        let mut slot = cache.and_then(|scope| Slot::new(scope, url));
        let (reader, state) = if let Some(bytes) = slot.as_ref().and_then(Slot::load) {
            (None, State { bytes: Arc::new(bytes), status: Status::Complete, saved: true })
        } else {
            access.check()?;
            let response = send(&access)?;
            let expiry = cache::expiry(response.headers(), unix_now(), slot.as_ref().is_some_and(Slot::indexes_audio));
            let reader = sequential::Reader::from_response(response, access.clone())?;
            let size = reader.remaining().unwrap_or(0);
            let status = if size > LIMIT as u64 { Status::Forward(0) } else { Status::Growing };
            slot = slot.filter(|s| expiry.is_some() && size <= LIMIT as u64 && s.can_store(reader.remaining()));
            let bytes = Arc::new(expiry.unwrap_or_default().to_le_bytes().to_vec());
            (Some(reader), State { bytes, status, saved: false })
        };
        access.check()?;
        Ok(Arc::new(Self {
            access,
            network: Mutex::new(reader),
            state: Mutex::new(state),
            decoded: AtomicU64::default(),
            slot,
        }))
    }

    fn length(&self) -> Option<u64> {
        let state = self.state.lock().ok()?;
        matches!(state.status, Status::Complete).then(|| state.len())
    }

    // Complete bytes alone aren't enough. Wait until a decoder recognizes audio
    // so a service error page with HTTP 200 doesn't poison the next play.
    fn save(&self, state: &mut State) {
        if !state.saved
            && matches!(state.status, Status::Complete)
            && self.decoded.load(Ordering::Acquire) > 0
            && let Some(slot) = &self.slot
        {
            state.saved = true;
            slot.save(state.bytes.clone(), &self.access);
        }
    }

    fn analysis_active(&self, stop: &AtomicBool, pos: u64) -> bool {
        !stop.load(Ordering::Acquire) && self.access.active() && self.slot.as_ref().is_some_and(|s| s.current(pos))
    }

    fn read_at(&self, pos: u64, out: &mut [u8], stop: Option<&AtomicBool>) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if stop.is_some_and(|flag| !self.analysis_active(flag, pos)) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        self.access.check()?;
        if let Some(n) = self.state.lock().map_err(|_| invalid())?.read_at(pos, out)? {
            return Ok(n);
        }
        if let Some(flag) = stop {
            while Foreground::busy() {
                if !self.analysis_active(flag, pos) {
                    return Err(ErrorKind::ConnectionAborted.into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        // Only a cursor at the frontier needs the network lock. The other
        // cursor may have extended the prefix since the first read_at.
        let mut source = self.network.lock().map_err(|_| invalid())?;
        self.access.check()?;
        let data = self.state.lock().map_err(|_| invalid())?;
        if let Some(n) = data.read_at(pos, out)? {
            return Ok(n);
        }
        let forward = matches!(data.status, Status::Forward(_)) || pos >= LIMIT as u64;
        if stop.is_some_and(|flag| forward || !self.analysis_active(flag, pos)) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        drop(data);
        let len = if forward { out.len() } else { out.len().min(LIMIT - pos as usize) };
        let reader = source.as_mut().ok_or_else(invalid)?;
        let result = reader.read(&mut out[..len]);
        let complete = reader.remaining() == Some(0);
        let mut data = self.state.lock().map_err(|_| invalid())?;
        let n = match result {
            Ok(n) => n,
            Err(error) => {
                data.status = Status::Failed(error.kind());
                *source = None;
                return Err(error);
            }
        };
        if forward && (n > 0 || matches!(data.status, Status::Forward(_))) {
            if data.len() > 0 {
                data.bytes = Arc::new(vec![0; PREFIX]);
            }
            data.status = Status::Forward(pos + n as u64);
            return Ok(n);
        }
        if n > 0 {
            let bytes = Arc::get_mut(&mut data.bytes).ok_or_else(invalid)?;
            if bytes.len() + n > bytes.capacity() && bytes.capacity() > LIMIT / 2 {
                bytes.try_reserve_exact(LIMIT + PREFIX - bytes.len()).map_err(|_| ErrorKind::OutOfMemory)?;
            }
            bytes.extend_from_slice(&out[..n]);
        }
        if complete || n == 0 {
            *source = None;
            if data.len() == 0 {
                data.status = Status::Failed(ErrorKind::UnexpectedEof);
                return Err(ErrorKind::UnexpectedEof.into());
            }
            data.status = Status::Complete;
            self.save(&mut data);
        }
        Ok(n)
    }

    pub(in crate::net) fn analyse(
        self: Arc<Self>,
        extension: &str,
        entry: EntryId,
        stop: Arc<AtomicBool>,
    ) -> Option<Waveform> {
        if !self.analysis_active(&stop, 0) {
            return None;
        }
        let cursor = Cursor { buffer: self.clone(), pos: 0, stop: Some(stop.clone()) };
        let peaks = honeyamp_audio::stream_peaks_with_progress(
            Box::new(cursor),
            extension,
            super::WaveformCache::N,
            &stop,
            |frame| self.decoded_to(frame),
        )
        .ok()?;
        // A demuxer can stop at the last audio packet before trailing tags or
        // the HTTP end marker. Never persist an unconfirmed prefix.
        let mut tail = [0; 8192];
        let bytes = loop {
            let pos = {
                let state = self.state.lock().ok()?;
                match state.status {
                    Status::Complete => break state.bytes.clone(),
                    Status::Growing => state.len(),
                    _ => return None,
                }
            };
            self.read_at(pos, &mut tail, Some(&stop)).ok()?;
        };
        self.access.check().ok()?;
        if peaks.frames > 0 && self.analysis_active(&stop, 0) {
            self.slot.as_ref()?.save_peaks(&bytes, extension, &peaks, || self.analysis_active(&stop, 0));
        }
        (peaks.frames > 0 && self.analysis_active(&stop, 0)).then_some(Waveform {
            entry,
            path: Default::default(),
            min: peaks.min,
            max: peaks.max,
            rms: peaks.rms,
        })
    }

    pub(in crate::net) fn can_analyse(&self) -> bool {
        self.slot.as_ref().is_some_and(|s| s.current(0))
    }
}

impl StreamBuffer for Buffer {
    fn reader(self: Arc<Self>) -> io::Result<Box<dyn MediaSource>> {
        self.check_access()?;
        Ok(Box::new(Cursor { buffer: self, pos: 0, stop: None }))
    }

    fn check_access(&self) -> io::Result<()> {
        self.access.check()
    }

    fn decoded_to(&self, frame: u64) {
        if self.decoded.fetch_max(frame, Ordering::AcqRel) == 0
            && frame > 0
            && let Ok(mut state) = self.state.lock()
        {
            self.save(&mut state);
        }
    }

    fn is_complete(&self) -> bool {
        self.length().is_some()
    }

    fn check_seek(&self, frame: u64) -> Result<(), DecodeError> {
        let state = self.state.lock().map_err(|_| DecodeError::NotBuffered)?;
        match state.status {
            Status::Complete => Ok(()),
            Status::Growing if frame <= self.decoded.load(Ordering::Acquire) => Ok(()),
            Status::Forward(_) => Err(DecodeError::BufferLimit),
            _ => Err(DecodeError::NotBuffered),
        }
    }
}

struct Cursor {
    buffer: Arc<Buffer>,
    pos: u64,
    stop: Option<Arc<AtomicBool>>,
}

impl Read for Cursor {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.buffer.read_at(self.pos, out, self.stop.as_deref())?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Cursor {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.buffer.check_access()?;
        let end = self.buffer.length().ok_or(ErrorKind::Unsupported)?;
        self.pos = match from {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
            SeekFrom::End(n) => end.checked_add_signed(n),
        }
        .ok_or(ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

impl MediaSource for Cursor {
    fn is_seekable(&self) -> bool {
        self.buffer.length().is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.buffer.length()
    }
}
