//! How long a track was actually heard, for counting plays.
//!
//! Heard time is the sum of the stretches played between seeks: each stretch runs from
//! where playback started or landed after a seek to the last position seen before the
//! next seek, skip or end. Jumping over a part of the track therefore never counts it,
//! and neither does pausing. Positions come from the engine's reports and from polling;
//! the result does not depend on how often it is polled.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use crate::history::{Play, PlayCountRule};

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The uninterrupted stretch of audio since a position was sampled.
#[derive(Clone, Copy)]
pub(super) struct Stretch {
    mark: Duration,
    pub(super) tempo: f64,
}

impl Stretch {
    pub(super) fn elapsed(self, position: Duration) -> Duration {
        let elapsed = position.saturating_sub(self.mark);
        if self.tempo == 1.0 { elapsed } else { elapsed.div_f64(self.tempo) }
    }
}

/// The listening of one queue entry, from its start to its end.
#[derive(Debug)]
pub(crate) struct Listen {
    pub(crate) id: u64,
    track_key: String,
    album_key: String,
    started_at: SystemTime,
    length: Option<Duration>,
    heard: Duration,
    tempo: f64,
    /// Where the current stretch began or was last seen; `None` while a seek is under way.
    mark: Option<Duration>,
    counted: bool,
}

impl Listen {
    /// A listen that begins at `position` (a session restored mid-track begins there).
    pub(crate) fn new(track_key: String, album_key: String, length: Option<Duration>, position: Duration) -> Listen {
        Listen {
            id: next_id(),
            track_key,
            album_key,
            started_at: SystemTime::now(),
            length,
            heard: Duration::ZERO,
            tempo: 1.0,
            mark: Some(position),
            counted: false,
        }
    }

    /// A new listen of the same track from its start, for a deliberate restart: what was
    /// heard before counts for this listen, not for the new one, which begins once the
    /// seek to the start has landed.
    pub(crate) fn restarted(&self) -> Listen {
        Listen {
            id: next_id(),
            track_key: self.track_key.clone(),
            album_key: self.album_key.clone(),
            started_at: SystemTime::now(),
            length: self.length,
            heard: Duration::ZERO,
            tempo: self.tempo,
            mark: None,
            counted: false,
        }
    }

    /// A rescan can supply stable IDs before this play reaches the counting threshold.
    pub(crate) fn move_keys(&mut self, tracks: &HashMap<String, String>, albums: &HashMap<String, String>) {
        if let Some(key) = tracks.get(&self.track_key) {
            self.track_key.clone_from(key);
        }
        if let Some(key) = albums.get(&self.album_key) {
            self.album_key.clone_from(key);
        }
    }

    /// The track's length, once the file has told it.
    pub(crate) fn set_length(&mut self, length: Option<Duration>) {
        if length.is_some() {
            self.length = length;
        }
    }

    /// Called after counting the final position at the previous speed.
    pub(crate) fn set_tempo(&mut self, tempo: f64) {
        self.tempo = tempo;
    }

    pub(super) fn stretch(&self) -> Option<Stretch> {
        self.mark.map(|mark| Stretch { mark, tempo: self.tempo })
    }

    /// Playback has reached `position` without a seek in between.
    pub(crate) fn reached(&mut self, position: Duration) {
        if let Some(stretch) = self.stretch() {
            self.heard += stretch.elapsed(position);
            self.mark = Some(position.max(stretch.mark));
        }
    }

    /// A seek leaves `from`; nothing counts until it lands.
    pub(crate) fn seek_from(&mut self, from: Option<Duration>) {
        if let Some(from) = from {
            self.reached(from);
        }
        self.mark = None;
    }

    /// A seek landed at `position`, or failed and playback goes on from there.
    pub(crate) fn landed(&mut self, position: Duration) {
        self.mark = Some(position);
    }

    /// The track played to its end.
    pub(crate) fn finished(&mut self) {
        if let Some(length) = self.length {
            self.reached(length);
        }
    }

    /// The play to record, once: when enough has been heard and it was not recorded yet.
    pub(crate) fn take_play(&mut self, rule: &PlayCountRule) -> Option<Play> {
        if self.counted || !rule.counts(self.heard, self.length) {
            return None;
        }
        self.counted = true;
        Some(Play {
            track_key: self.track_key.clone(),
            album_key: self.album_key.clone(),
            started_at: self.started_at,
            heard: self.heard,
        })
    }

    pub(crate) fn heard(&self) -> Duration {
        self.heard
    }

    pub(crate) fn position(&self) -> Option<Duration> {
        self.mark
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn listen(length: u64) -> Listen {
        Listen::new("t".into(), "a".into(), Some(secs(length)), Duration::ZERO)
    }

    #[test]
    fn listening_time_excludes_seeks_and_follows_tempo_across_restarts() {
        let mut current = listen(100);
        current.reached(secs(10));
        current.set_tempo(2.0);
        current.seek_from(Some(secs(30)));
        current.landed(secs(80));
        current.finished();
        assert_eq!(current.heard(), secs(30));
        let mut restarted = current.restarted();
        restarted.landed(Duration::ZERO);
        restarted.reached(secs(10));
        restarted.set_tempo(0.5);
        restarted.reached(secs(20));
        assert_eq!(restarted.heard(), secs(25));
    }

    #[test]
    fn retagging_preserves_heard_time_and_counts_once_under_the_new_keys() {
        let rule = PlayCountRule::default();
        let mut listen = listen(200);
        listen.reached(secs(70));
        assert_eq!(listen.take_play(&rule), None);
        let tracks = HashMap::from([("t".into(), "new track".into())]);
        let albums = HashMap::from([("a".into(), "new album".into())]);
        listen.move_keys(&tracks, &albums);
        listen.reached(secs(110));
        let play = listen.take_play(&rule).unwrap();
        assert_eq!(play.track_key, "new track");
        assert_eq!(play.album_key, "new album");
        assert_eq!(play.heard, secs(110));
        listen.move_keys(&tracks, &albums);
        listen.finished();
        assert_eq!(listen.take_play(&rule), None);
    }

    #[test]
    fn seeking_ahead_does_not_count() {
        let rule = PlayCountRule::default();
        let mut listen = listen(200);
        listen.reached(secs(30));
        listen.seek_from(Some(secs(31)));
        // Polls while the seek is under way see either side; neither counts.
        listen.reached(secs(150));
        listen.landed(secs(150));
        listen.reached(secs(160));
        assert_eq!(listen.heard(), secs(41));
        assert_eq!(listen.take_play(&rule), None);
        listen.finished();
        assert_eq!(listen.heard(), secs(81));
        assert_eq!(listen.take_play(&rule), None, "less than half of 200 s was heard");
        let lenient = PlayCountRule { fraction: 0.4, ..rule };
        let play = listen.take_play(&lenient).expect("80 s of 200 s");
        assert_eq!(play.heard, secs(81));
        assert_eq!(listen.take_play(&lenient), None, "counted once");
    }

    #[test]
    fn seeking_back_counts_again() {
        let mut listen = listen(100);
        listen.reached(secs(40));
        listen.seek_from(None);
        listen.landed(secs(10));
        listen.reached(secs(30));
        assert_eq!(listen.heard(), secs(60));
        // A stale, earlier position does not subtract.
        listen.reached(secs(20));
        assert_eq!(listen.heard(), secs(60));
    }

    #[test]
    fn a_restart_is_a_new_listen_that_can_count_again() {
        let rule = PlayCountRule::default();
        let mut first = listen(100);
        first.reached(secs(80));
        assert!(first.take_play(&rule).is_some());
        let mut again = first.restarted();
        assert_ne!(again.id, first.id);
        // Nothing counts until the seek to the start lands.
        again.reached(secs(81));
        assert_eq!(again.heard(), Duration::ZERO);
        again.landed(Duration::ZERO);
        again.reached(secs(60));
        assert!(again.take_play(&rule).is_some(), "heard again in full: a second play");
    }

    #[test]
    fn a_restored_session_starts_mid_track() {
        let mut listen = Listen::new("t".into(), "a".into(), None, secs(100));
        listen.finished();
        assert_eq!(listen.heard(), Duration::ZERO, "unknown length: the end adds nothing");
        listen.set_length(Some(secs(180)));
        listen.finished();
        assert_eq!(listen.heard(), secs(80));
    }
}
