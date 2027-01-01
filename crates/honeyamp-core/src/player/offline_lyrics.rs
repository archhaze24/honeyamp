//! Look up missing lyrics on the download worker. Neither playback nor the UI
//! waits for a saved album's lyric lookups to finish.

use super::{Input, cache_build::retry::Failures};
use crate::net::{
    Gate, HttpError,
    lrclib::Query,
    lyrics::{CACHE_FOLDER, LyricsCache},
    playback::Remote,
    unix_now,
};
use std::sync::{Arc, atomic::AtomicBool, mpsc};

/// A background handle to the same lyric provider and cache used by playback.
pub struct OfflineLyrics(pub(super) mpsc::Sender<Input>);

pub(crate) struct Batch {
    pub(super) gate: Gate,
    pub(super) cache_dir: std::path::PathBuf,
    pub(super) foreground: Arc<AtomicBool>,
}

impl OfflineLyrics {
    /// Call on the offline worker for distinct, playable recordings the listener
    /// chose to keep. Missing lyrics do not affect availability of the audio.
    pub fn save<'a>(
        &self,
        tracks: impl Iterator<Item = &'a Remote>,
        automatic: bool,
        cancel: Arc<AtomicBool>,
        active: impl Fn() -> bool,
        report: impl Fn(usize, usize),
    ) {
        let mut tracks = tracks.peekable();
        if tracks.peek().is_none() || !active() {
            return;
        }
        let (reply, rx) = mpsc::channel();
        if self.0.send(Input::OfflineLyrics(reply)).is_err() {
            return;
        }
        let Ok(batch) = rx.recv() else { return };
        let gate = batch.gate.for_build(cancel);
        let now = unix_now();
        let cache = LyricsCache::new(&batch.cache_dir);
        // An explicit update may retry immediately. Keep failures separate from
        // a concurrent library build so neither pass overwrites the other.
        let mut failures = if automatic {
            Failures::load(batch.cache_dir.join(CACHE_FOLDER).join("offline-retries-v1"), now)
        } else {
            Failures::default()
        };
        let jobs: Vec<_> = tracks
            .take_while(|_| gate.lyrics_allowed())
            .filter(|t| t.offline_only() && !t.offline_placeholder())
            .filter_map(|t| {
                let key = t.key();
                if !gate.allow_saved_lyrics(&key) || !failures.ready(key.0) || !cache.needs_lyricsfile(&key, now) {
                    return None;
                }
                Some((key, Query::for_stream(t)?))
            })
            .collect();
        let total = jobs.len();
        let mut consecutive_errors = 0;
        for (done, (key, query)) in jobs.into_iter().enumerate() {
            if !active() || !gate.lyrics_allowed() {
                break;
            }
            report(done, total);
            match cache.fetch_bulk(&gate, key, &query, &batch.foreground, || active() && gate.allow_saved_lyrics(&key))
            {
                Ok(answer) => {
                    consecutive_errors = 0;
                    if answer.is_some() {
                        let _ = self.0.send(Input::CacheLyrics(key));
                    }
                }
                Err(HttpError::Offline) if !gate.allow_saved_lyrics(&key) => continue,
                Err(HttpError::Offline) => break,
                Err(error @ HttpError::Transport(_)) => {
                    if !gate.lyrics_allowed() || !active() {
                        break;
                    }
                    failures.record(key.0, &error);
                    consecutive_errors += 1;
                    if consecutive_errors == 3 {
                        break;
                    }
                }
            }
        }
    }
}
