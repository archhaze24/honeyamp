//! Restore a saved queue without starting a decoder against a stale file path.

use crate::store::{Session, StoredSession};

use super::{Arc, Catalog, Command, Core, Duration, HashMap, Input, Instant, PathBuf, Queue, TrackKey, remap};

/// A startup restore ends when the queue is installed or the listener takes over.
#[derive(Default)]
pub(super) struct Restore {
    phase: RestorePhase,
    play: bool,
    // A profile may become readable before the writer applies a tag correction.
    renamed: HashMap<String, String>,
    pub(super) split_files: HashMap<PathBuf, (TrackKey, TrackKey)>,
}

impl Restore {
    pub(super) fn command(&mut self, command: &Command) {
        match command {
            Command::PlayPause => self.play = !self.play,
            Command::Play => self.play = true,
            Command::Pause | Command::Stop => self.play = false,
            _ => {}
        }
    }

    pub(super) fn wait_for_scan(&mut self) {
        self.phase = RestorePhase::AfterScan;
    }

    pub(super) fn retry(&self) -> Option<(Instant, bool)> {
        match self.phase {
            RestorePhase::Retry { at, scanning } => Some((at, scanning)),
            _ => None,
        }
    }

    pub(super) fn remember(&mut self, tracks: HashMap<String, String>) {
        // Several scans can finish while the store is busy. A reader may see
        // either the first name or an intermediate one.
        for key in self.renamed.values_mut() {
            if let Some(new) = tracks.get(key) {
                key.clone_from(new);
            }
        }
        self.renamed.extend(tracks);
    }
}

#[derive(Default)]
enum RestorePhase {
    #[default]
    AfterScan,
    Retry {
        at: Instant,
        scanning: bool,
    },
    Checking(StartupQueue),
}

/// Keep each occurrence and the cursor until the scan can resolve a moved file.
struct StartupQueue {
    library: String,
    queue: Arc<Queue>,
    position: Duration,
}

/// A pre-0.5 backup may have outlived its original index. Wait for the
/// scan only if a saved key no longer identifies the exact file.
fn unmatched<'a>(catalog: &'a Catalog, session: &'a Session) -> impl Iterator<Item = (&'a std::path::Path, TrackKey)> {
    session.queue.entries.iter().filter_map(|entry| {
        let track = &entry.track;
        let key = track.key.parse().ok()?;
        if track.remote.is_some() || catalog.track_at_file(key, &track.path).is_some() {
            return None;
        }
        Some((track.path.as_path(), key))
    })
}

pub(super) fn resolve_files(catalog: &Catalog, mut saved: StoredSession) -> (String, Session) {
    if saved.legacy {
        let splits = catalog.library().legacy_flac_splits(unmatched(catalog, &saved.session));
        for entry in &mut saved.session.queue.entries {
            super::follow_split(&mut entry.track, &splits);
        }
    }
    (saved.library, saved.session)
}

/// Never drop an entry on the strength of an older snapshot. Check every
/// key, but only stat the current file and enough others to keep the session.
fn ready_before_scan(catalog: &Catalog, queue: &Arc<Queue>) -> bool {
    let mut verified = HashMap::new();
    let mut needed = queue.len().div_ceil(2);
    for (index, track) in queue.tracks().enumerate() {
        if Arc::strong_count(queue) == 1 || queue.len() - index < needed {
            return false;
        }
        if track.remote.is_some() {
            needed = needed.saturating_sub(1);
            continue;
        }
        let Some((id, file)) = catalog.queued(track) else { return false };
        let current = queue.current_index() == Some(index);
        if needed == 0 && !current {
            continue;
        }
        let present = *verified.entry(id).or_insert_with(|| {
            let Some(path) = catalog.library().track_path(id) else { return false };
            !catalog.is_reachable(&path)
                || std::fs::metadata(path).is_ok_and(|metadata| {
                    metadata.is_file() && honeyamp_library::FileStamp::from_metadata(&metadata) == file.stamp
                })
        });
        if present {
            needed = needed.saturating_sub(1);
        } else if current {
            return false;
        }
    }
    needed == 0
}

impl Core {
    pub(super) fn startup_queue_ready(&mut self, queue: std::sync::Weak<Queue>) {
        if let Some(Restore { phase: RestorePhase::Checking(saved), .. }) = &self.restore
            && queue.ptr_eq(&Arc::downgrade(&saved.queue))
        {
            self.restore_session(false);
        }
    }

    /// Keep the persisted session until we can restore it or the user starts a new one.
    pub(super) fn restore_session(&mut self, scanning: bool) {
        let Some(mut restore) = self.restore.take() else { return };
        if !self.queue.is_empty() {
            return;
        }
        if let RestorePhase::Checking(saved) = std::mem::take(&mut restore.phase) {
            return self.install_startup(saved, restore);
        }
        restore.phase = RestorePhase::Retry { at: Instant::now() + Duration::from_secs(1), scanning };
        let saved = match self.data.load_session(None) {
            None => {
                self.restore = Some(restore);
                return;
            }
            Some(Ok(Some(session))) => session,
            Some(Ok(None)) => return,
            Some(Err(error)) => {
                if error.is_busy() {
                    self.restore = Some(restore);
                } else {
                    self.notice(format!("the last session cannot be restored: {error}"));
                }
                return;
            }
        };
        if scanning && saved.legacy && unmatched(&self.catalog, &saved.session).next().is_some() {
            restore.wait_for_scan();
            self.restore = Some(restore);
            return;
        }
        let (library, session) = resolve_files(&self.catalog, saved);
        let queue = match Queue::from_snapshot(session.queue, fastrand::Rng::new()) {
            Ok(queue) => queue,
            Err(error) => {
                self.notice(format!("the last session cannot be restored: {error}"));
                return;
            }
        };
        let saved = StartupQueue { library, queue: Arc::new(queue), position: session.position };
        if scanning && saved.queue.tracks().any(|t| t.remote.is_none()) {
            let input = self.input.clone();
            let catalog = self.catalog.clone();
            let queue = saved.queue.clone();
            let _ = std::thread::Builder::new().name("ha-resume".into()).spawn(move || {
                if ready_before_scan(&catalog, &queue) {
                    let checked = Arc::downgrade(&queue);
                    drop(queue);
                    let _ = input.send(Input::StartupQueueReady(checked));
                }
            });
            restore.phase = RestorePhase::Checking(saved);
            self.restore = Some(restore);
            return;
        }
        self.install_startup(saved, restore);
    }

    fn install_startup(&mut self, saved: StartupQueue, restore: Restore) {
        let StartupQueue { library, queue, position } = saved;
        let mut queue = Arc::unwrap_or_clone(queue);
        let before = queue.len();
        let current_removed = queue.retain_tracks(|track| {
            if track.remote.is_none() {
                super::follow_split(track, &restore.split_files);
                if let Some(new) = restore.renamed.get(&track.key) {
                    track.key.clone_from(new);
                }
            }
            remap(&self.catalog, track)
        });
        let dropped = before - queue.len();
        if dropped > 0 && (queue.is_empty() || dropped * 2 > before) {
            // Kept as it is stored until a scan finds its tracks (or the user plays
            // something else).
            self.restore = Some(Restore { play: false, phase: RestorePhase::AfterScan, ..restore });
            self.notice(format!(
                "{dropped} of the {before} tracks of the last session are not in the library right now; the \
                 session is kept until they are back"
            ));
            return;
        }
        if dropped > 0 {
            self.notice(format!("{dropped} tracks of the last session are no longer in the library and were removed"));
        }
        if let Some(grants) = &self.stream_grants {
            queue.upgrade_streams(grants);
        }
        self.playing_library = library;
        self.queue = queue;
        self.queue_view = Arc::default();
        self.queue_changed();
        if !current_removed && self.queue.current_index().is_some() {
            let playing = restore.play
                && self.external_session.is_none()
                && self.queue.current().is_some_and(|t| t.remote.is_some() || self.catalog.is_reachable(&t.path));
            self.preload_requested = playing;
            self.start_playback(position, !playing);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_accepts_either_name_while_two_retags_wait_for_the_profile_writer() {
        let mut pending = Restore::default();
        pending.remember(HashMap::from([("first".into(), "second".into())]));
        pending.remember(HashMap::from([("second".into(), "third".into())]));
        assert_eq!(pending.renamed["first"], "third");
        assert_eq!(pending.renamed["second"], "third");
        assert!(!pending.renamed.contains_key("third"));
    }
}
