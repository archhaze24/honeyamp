use super::listen::Listen;
use crate::{net::playback::Remote, queue::EntryId};
use honeyamp_audio::{TrackId, decode::TrackInfo};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

/// A change in one playback of a provider track.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamPhase {
    /// Output advanced for the first time.
    Started,
    /// Playback paused.
    Paused,
    /// Playback continued after a pause.
    Resumed,
    /// The decoder landed at a new position.
    Seeked,
    /// The listener selected another track.
    Skipped,
    /// Playback stopped without reaching the end.
    Stopped,
    /// Playback failed.
    Failed,
    /// The stream reached its end.
    Finished,
}

/// Delivered only to the approved source of the playing queue entry.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamEvent {
    /// Provider and package identity.
    pub item: Arc<Remote>,
    /// Queue occurrence.
    pub entry: EntryId,
    /// Playback occurrence within this player process.
    pub play_id: u64,
    /// Change in playback.
    pub kind: StreamPhase,
    /// Time heard, excluding pauses and seek jumps.
    pub played_ms: u64,
    /// Current position in the track.
    pub position_ms: u64,
    /// Unix time in milliseconds.
    pub at_ms: u64,
}

pub(super) struct Run {
    pub(super) id: TrackId,
    pub(super) format: String,
    item: Arc<Remote>,
    play_id: u64,
    phase: Option<StreamPhase>,
}

impl Run {
    pub(super) fn new(item: Arc<Remote>, id: TrackId, format: String) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { item, id, format, play_id: NEXT.fetch_add(1, Ordering::Relaxed), phase: None }
    }

    pub(super) fn restarted(self) -> Self {
        Self::new(self.item, self.id, self.format)
    }

    pub(super) fn event(&mut self, entry: EntryId, listen: &Listen, kind: StreamPhase) -> Option<StreamEvent> {
        use StreamPhase::*;
        if self.item.offline_only() {
            return None;
        }
        match (self.phase, kind) {
            (None, Started) if !listen.heard().is_zero() => self.phase = Some(Started),
            (Some(Started | Resumed), Paused) | (Some(Paused), Resumed) => self.phase = Some(kind),
            (Some(Started | Paused | Resumed), Seeked) => (),
            (Some(Started | Paused | Resumed), Skipped | Stopped | Failed | Finished) | (None, Failed) => {
                self.phase = Some(kind)
            }
            _ => return None,
        }
        Some(StreamEvent {
            item: self.item.clone(),
            entry,
            play_id: self.play_id,
            kind,
            played_ms: listen.heard().as_millis() as u64,
            position_ms: listen.position().unwrap_or_default().as_millis() as u64,
            at_ms: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
        })
    }
}

pub(super) fn decoded_format(info: &TrackInfo) -> String {
    let codec = format!("{:?}", info.codec).to_ascii_uppercase();
    let depth = info.bits_per_sample.map(|bits| format!(" · {bits} bit")).unwrap_or_default();
    format!("{codec}{depth} · {} kHz", f64::from(info.sample_rate) / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::{StreamPhase::*, *};
    use std::time::Duration;

    #[test]
    fn a_seek_changes_position_without_adding_listening_time() {
        let item = serde_json::from_value(serde_json::json!({
            "provider":"test","digest":vec![0_u8;32],"id":"42","title":"Rain",
            "artist":"Cloud","album":"Sky","duration_ms":90000,"extension":"mp3"
        }))
        .unwrap();
        let mut run = Run::new(Arc::new(item), TrackId(8), String::new());
        let mut listen = Listen::new(String::new(), String::new(), None, Duration::ZERO);
        let entry = EntryId(8);
        assert!(run.event(entry, &listen, Started).is_none());
        listen.reached(Duration::from_secs(3));
        let start = run.event(entry, &listen, Started).unwrap();
        assert!(run.event(entry, &listen, Started).is_none());
        assert!(run.event(entry, &listen, Paused).is_some());
        assert!(run.event(entry, &listen, Paused).is_none());
        listen.seek_from(None);
        listen.landed(Duration::from_secs(40));
        let seek = run.event(entry, &listen, Seeked).unwrap();
        assert_eq!((seek.position_ms, seek.played_ms), (40000, 3000));
        assert!(run.event(entry, &listen, Resumed).is_some());
        listen.reached(Duration::from_secs(42));
        let end = run.event(entry, &listen, Failed).unwrap();
        assert_eq!((end.play_id, end.played_ms), (start.play_id, 5000));
        assert!(run.event(entry, &listen, Skipped).is_none());
        assert!(run.event(entry, &listen, Finished).is_none());
        assert_ne!(run.restarted().play_id, start.play_id);
    }
}
