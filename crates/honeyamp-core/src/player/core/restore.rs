//! Restore a saved queue without starting a decoder against a stale file path.

use super::{Arc, Command, Core, Duration, HashMap, Input, Instant, Path, PathBuf, Queue, remap};

/// A startup restore ends when the queue is installed or the listener takes over.
#[derive(Default)]
pub(super) struct Restore {
    phase: RestorePhase,
    play: bool,
    // A profile may become readable before the writer applies a tag correction.
    renamed: HashMap<String, String>,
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
    Checking(Box<StartupQueue>),
}

/// Keep each occurrence and the cursor until the scan can resolve a moved file.
struct StartupQueue {
    library: String,
    queue: Queue,
    position: Duration,
}

impl Core {
    pub(super) fn startup_file_ready(&mut self, path: &Path) {
        if let Some(Restore { phase: RestorePhase::Checking(saved), .. }) = &self.restore
            && self.startup_file(&saved.queue).is_some_and(|(file, _)| file == path)
        {
            self.restore_session(false);
        }
    }

    fn startup_file(&self, queue: &Queue) -> Option<(PathBuf, honeyamp_library::FileStamp)> {
        let (id, track) = self.catalog.queued(queue.current()?)?;
        Some((self.catalog.library().track_path(id)?, track.stamp))
    }

    /// Keep the persisted session until we can restore it or the user starts a new one.
    pub(super) fn restore_session(&mut self, scanning: bool) {
        let Some(mut restore) = self.restore.take() else { return };
        if !self.queue.is_empty() {
            return;
        }
        if let RestorePhase::Checking(saved) = std::mem::take(&mut restore.phase) {
            return self.install_startup(*saved, restore);
        }
        restore.phase = RestorePhase::Retry { at: Instant::now() + Duration::from_secs(1), scanning };
        let (library, session) = match self.data.load_session(None) {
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
        let queue = match Queue::from_snapshot(session.queue, fastrand::Rng::new()) {
            Ok(queue) => queue,
            Err(error) => {
                self.notice(format!("the last session cannot be restored: {error}"));
                return;
            }
        };
        let saved = StartupQueue { library, queue, position: session.position };
        if scanning && saved.queue.current().is_some_and(|t| t.remote.is_none()) {
            // A warm catalog can still name a moved file. A matching stamp lets
            // us resume early without blocking playback on a slow filesystem.
            // Otherwise the scan supplies the new path and any changed keys.
            if let Some((path, stamp)) = self.startup_file(&saved.queue) {
                if !self.catalog.is_reachable(&path) {
                    return self.install_startup(saved, restore);
                }
                let input = self.input.clone();
                let _ = std::thread::Builder::new().name("ha-resume".into()).spawn(move || {
                    if std::fs::metadata(&path).is_ok_and(|metadata| {
                        metadata.is_file() && honeyamp_library::FileStamp::from_metadata(&metadata) == stamp
                    }) {
                        let _ = input.send(Input::StartupFileReady(path));
                    }
                });
            }
            restore.phase = RestorePhase::Checking(Box::new(saved));
            self.restore = Some(restore);
            return;
        }
        self.install_startup(saved, restore);
    }

    fn install_startup(&mut self, saved: StartupQueue, restore: Restore) {
        let StartupQueue { library, mut queue, position } = saved;
        let before = queue.len();
        let current_removed = queue.retain_tracks(|track| {
            if track.remote.is_none()
                && let Some(new) = restore.renamed.get(&track.key)
            {
                track.key.clone_from(new);
            }
            remap(&self.catalog, track)
        });
        let dropped = before - queue.len();
        if dropped > 0 && (queue.is_empty() || dropped * 2 > before) {
            // Kept as it is stored until a scan finds its tracks (or the user plays
            // something else).
            self.restore = Some(Restore { renamed: restore.renamed, ..Restore::default() });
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
            let playing = restore.play && self.external_session.is_none();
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
