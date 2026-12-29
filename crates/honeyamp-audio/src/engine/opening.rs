//! One remote open at a time. A cancelled request holds the slot until its worker
//! returns, so rapid skips cannot create an unbounded number of blocked threads.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread;

use super::{Place, Track};
use crate::DecodeError;
use crate::decode::{StreamInput, TrackDecoder, duration_to_frames};

/// A pending open can be cancelled separately from the reader currently playing.
/// The caller can still interrupt both without waiting for the engine thread.
#[derive(Default)]
pub(crate) struct Cancellation {
    pub(super) all: Arc<AtomicBool>,
    readers: Mutex<Vec<Weak<AtomicBool>>>,
}

impl Cancellation {
    pub(super) fn cancel(&self) {
        self.all.store(true, Ordering::Release);
        for reader in self.readers.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
            if let Some(flag) = reader.upgrade() {
                flag.store(true, Ordering::Release);
            }
        }
    }

    fn reader(&self) -> Arc<AtomicBool> {
        let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        readers.retain(|reader| reader.strong_count() > 0);
        let flag = Arc::new(AtomicBool::new(self.all.load(Ordering::Acquire)));
        readers.push(Arc::downgrade(&flag));
        flag
    }
}

pub(super) struct Prepared {
    pub opened: Result<TrackDecoder, DecodeError>,
    pub seek: Option<Result<u64, DecodeError>>,
}

impl Prepared {
    fn failed(track: &Track, error: &io::Error) -> Self {
        Self { opened: Err(DecodeError::io(&track.path, error)), seek: None }
    }

    fn open(track: &Track, start: Option<Place>, flag: &Arc<AtomicBool>, retained: Option<&StreamInput>) -> Self {
        let mut opened = TrackDecoder::reopen(track, flag, retained);
        let mut seek = None;
        if let (Ok(decoder), Some(place)) = (&mut opened, start) {
            let frame = match place {
                Place::Frame(frame) => frame,
                Place::Time(time) => duration_to_frames(time, decoder.info().sample_rate),
            };
            // Seeking to zero would open the same remote source a second time.
            let reached = if frame == 0 { Ok(0) } else { decoder.seek(frame) };
            // A buffer miss is reported before moving the decoder. Keep the
            // original response at zero instead of requesting the track again.
            if reached.is_err() && !matches!(reached, Err(DecodeError::NotBuffered | DecodeError::BufferLimit)) {
                opened = TrackDecoder::reopen(track, flag, retained);
            }
            seek = Some(reached);
        }
        Self { opened, seek }
    }
}

pub(super) struct Opening {
    track: Track,
    start: Option<Place>,
    cancelled: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Prepared>>>,
}

impl Opening {
    pub fn spawn(track: &Track, start: Option<Place>, queue: &Cancellation, retained: Option<StreamInput>) -> Self {
        let cancelled = queue.reader();
        let flag = cancelled.clone();
        let source = track.clone();
        let engine = thread::current();
        let result = Arc::new(Mutex::new(None));
        let ready = result.clone();
        let worker = thread::Builder::new().name("ha-open".into()).spawn(move || {
            // Publish before waking, even if a source panics. No I/O under the lock.
            let prepared = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Prepared::open(&source, start, &flag, retained.as_ref())
            }))
            .unwrap_or_else(|_| Prepared::failed(&source, &io::Error::other("stream opener failed")));
            *ready.lock().unwrap_or_else(PoisonError::into_inner) = Some(prepared);
            engine.unpark();
        });
        if let Err(error) = worker {
            *result.lock().unwrap_or_else(PoisonError::into_inner) = Some(Prepared::failed(track, &error));
        }
        Self { track: track.clone(), start, cancelled, result }
    }

    pub fn matches(&self, track: &Track, start: Option<Place>) -> bool {
        !self.cancelled.load(Ordering::Acquire)
            && self.track.id == track.id
            && self.track.same_source(track)
            && self.start == start
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn ready(&self) -> bool {
        self.result.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    pub fn poll(&self) -> Option<Prepared> {
        self.result.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}
