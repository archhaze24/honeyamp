//! Watching the library folders for changes.
//!
//! [`watch`] reports which folders changed, in batches: a synchronization tool copying an
//! album produces thousands of file system events, and the library should be rescanned
//! once it has gone quiet, not after each of them. A batch is delivered when no event has
//! arrived for [`WatchOptions::quiet`], or [`WatchOptions::max_wait`] after its first
//! event during a burst that does not end. The folders of a batch go to
//! [`LibraryStore::rescan_dirs`].
//!
//! Watching is optional. A library that is not watched is brought up to date by the
//! rescan at startup, which is also what repairs anything a watcher missed.
//!
//! [`LibraryStore::rescan_dirs`]: crate::LibraryStore::rescan_dirs

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{AccessKind, AccessMode, EventKind};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

use crate::names::{INCOMPLETE_MARKER, is_ignored};

/// How events are gathered into batches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchOptions {
    /// A batch is delivered once no event has arrived for this long.
    pub quiet: Duration,
    /// A batch is delivered at the latest this long after its first event, even if events
    /// keep coming, so that a long synchronization shows up in steps.
    pub max_wait: Duration,
}

impl Default for WatchOptions {
    fn default() -> WatchOptions {
        WatchOptions { quiet: Duration::from_secs(2), max_wait: Duration::from_secs(20) }
    }
}

/// The folders that changed since the last batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatchBatch {
    /// Folders in which something changed, without duplicates and without folders lying
    /// inside others of the list. Rescan each with everything below it.
    pub dirs: Vec<PathBuf>,
    /// The operating system lost events or reported an error: rescan the whole library.
    pub rescan_all: bool,
}

/// Watching could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum WatchError {
    /// The operating system's file watcher could not be created.
    #[error("cannot create a file watcher: {0}")]
    Create(#[source] notify::Error),
    /// The thread that gathers the events could not be started.
    #[error("cannot start the watcher thread: {0}")]
    Thread(#[source] std::io::Error),
}

/// A running watch. Dropping it stops the watch and waits for a callback in progress.
pub struct LibraryWatcher {
    // Dropped first: that closes the event channel, which ends the thread.
    watcher: Option<RecommendedWatcher>,
    thread: Option<JoinHandle<()>>,
    unwatched: Vec<(PathBuf, String)>,
}

impl LibraryWatcher {
    /// Roots that could not be watched (missing, or the system's watch limit was
    /// reached), each with the reason. Changes below them are found by the next full
    /// rescan only.
    pub fn unwatched(&self) -> &[(PathBuf, String)] {
        &self.unwatched
    }
}

impl Drop for LibraryWatcher {
    fn drop(&mut self) {
        drop(self.watcher.take());
        if let Some(thread) = self.thread.take() {
            // A callback that panicked has nothing left to clean up.
            let _ = thread.join();
        }
    }
}

/// Watches `roots` and everything below them, calling `on_change` on a thread of its own
/// with each batch of changed folders.
///
/// Events for hidden files and folders, Syncthing's temporary files and its conflict
/// copies are ignored, like the scanner ignores those files. Creating or removing the
/// incomplete marker of an album does count.
///
/// # Errors
///
/// Fails when the watcher or its thread cannot be created. A root that cannot be watched
/// is not an error: see [`LibraryWatcher::unwatched`].
pub fn watch(
    roots: &[PathBuf],
    options: WatchOptions,
    mut on_change: impl FnMut(WatchBatch) + Send + 'static,
) -> Result<LibraryWatcher, WatchError> {
    let (sender, receiver) = mpsc::channel::<notify::Result<Event>>();
    let mut watcher = notify::recommended_watcher(sender).map_err(WatchError::Create)?;
    let mut unwatched = Vec::new();
    for root in roots {
        if let Err(error) = watcher.watch(root, RecursiveMode::Recursive) {
            unwatched.push((root.clone(), error.to_string()));
        }
    }

    let roots = roots.to_vec();
    let thread = thread::Builder::new()
        .name("library-watch".to_string())
        .spawn(move || {
            let mut pending = Pending::default();
            loop {
                let now = Instant::now();
                let received = match pending.deadline(options) {
                    Some(deadline) => receiver.recv_timeout(deadline.saturating_duration_since(now)),
                    None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match received {
                    Ok(Ok(event)) => pending.add(&event, &roots, Instant::now()),
                    Ok(Err(_)) => pending.add_error(Instant::now()),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                if pending.deadline(options).is_some_and(|deadline| deadline <= Instant::now()) {
                    on_change(pending.take());
                }
            }
        })
        .map_err(WatchError::Thread)?;
    Ok(LibraryWatcher { watcher: Some(watcher), thread: Some(thread), unwatched })
}

/// The folder to rescan for an event on `path`, or `None` when the scanner would not look
/// at the path anyway.
fn changed_dir(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let is_marker = path.file_name().is_some_and(|name| name == INCOMPLETE_MARKER);
    // Only names below the root count: the root itself may well lie in a hidden folder.
    let below_root = roots.iter().find_map(|root| path.strip_prefix(root).ok());
    let names: Vec<&std::ffi::OsStr> = match below_root {
        Some(relative) => relative.iter().collect(),
        None => path.file_name().into_iter().collect(),
    };
    let checked = if is_marker { names.len().saturating_sub(1) } else { names.len() };
    if names.iter().take(checked).any(|name| name.to_str().is_none_or(is_ignored)) {
        return None;
    }
    if !is_marker && path.is_dir() {
        return Some(path.to_path_buf());
    }
    path.parent().map(Path::to_path_buf)
}

/// Whether an event can mean that the library changed. Reads and opens cannot.
fn is_change(kind: &EventKind) -> bool {
    match kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) => false,
        _ => true,
    }
}

/// The batch being gathered.
#[derive(Default)]
struct Pending {
    dirs: BTreeSet<PathBuf>,
    rescan_all: bool,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Pending {
    fn touch(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    fn add(&mut self, event: &Event, roots: &[PathBuf], now: Instant) {
        if event.need_rescan() {
            self.add_error(now);
            return;
        }
        if !is_change(&event.kind) {
            return;
        }
        for dir in event.paths.iter().filter_map(|path| changed_dir(path, roots)) {
            self.dirs.insert(dir);
            self.touch(now);
        }
    }

    fn add_error(&mut self, now: Instant) {
        self.rescan_all = true;
        self.touch(now);
    }

    /// When the batch is due, if there is one.
    fn deadline(&self, options: WatchOptions) -> Option<Instant> {
        Some((self.last? + options.quiet).min(self.first? + options.max_wait))
    }

    fn take(&mut self) -> WatchBatch {
        let pending = std::mem::take(self);
        // Sorted, so a folder comes right after the folders it lies in.
        let mut dirs: Vec<PathBuf> = Vec::with_capacity(pending.dirs.len());
        for dir in pending.dirs {
            if !dirs.iter().any(|kept| dir.starts_with(kept)) {
                dirs.push(dir);
            }
        }
        WatchBatch { dirs, rescan_all: pending.rescan_all }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, Flag, ModifyKind};

    fn roots() -> Vec<PathBuf> {
        vec![PathBuf::from("/home/user/.music/library")]
    }

    fn event(kind: EventKind, path: &str) -> Event {
        Event::new(kind).add_path(PathBuf::from(path))
    }

    #[test]
    fn events_map_to_the_folder_to_rescan() {
        let roots = roots();
        let dir = |path: &str| changed_dir(Path::new(path), &roots);
        let album = "/home/user/.music/library/A/2001 - B";
        assert_eq!(dir(&format!("{album}/1-01. One.opus")), Some(PathBuf::from(album)));
        assert_eq!(dir(&format!("{album}/cover.jpg")), Some(PathBuf::from(album)));
        assert_eq!(dir(&format!("{album}/{INCOMPLETE_MARKER}")), Some(PathBuf::from(album)));
        for ignored in [
            format!("{album}/.syncthing.1-01. One.opus.tmp"),
            format!("{album}/~syncthing~1-01. One.opus.tmp"),
            format!("{album}/1-01. One.sync-conflict-20260101-101010-ABCDEFG.opus"),
            "/home/user/.music/library/.stversions/A/1-01. One.opus".to_string(),
            "/home/user/.music/library/.stfolder".to_string(),
            format!("/home/user/.music/library/.hidden/{INCOMPLETE_MARKER}"),
        ] {
            assert_eq!(dir(&ignored), None, "{ignored}");
        }
        // A path outside every root is judged by its own name.
        assert_eq!(dir("/elsewhere/.hidden/x.opus"), Some(PathBuf::from("/elsewhere/.hidden")));
        assert_eq!(dir("/elsewhere/.x.opus"), None);
    }

    #[test]
    fn existing_folders_are_rescanned_themselves() {
        let temp = tempfile::tempdir().expect("temp dir");
        let album = temp.path().join("A/2001 - B");
        std::fs::create_dir_all(&album).expect("create");
        let roots = vec![temp.path().to_path_buf()];
        assert_eq!(changed_dir(&album, &roots), Some(album.clone()));
        assert_eq!(changed_dir(&album.join("gone"), &roots), Some(album));
    }

    #[test]
    fn a_batch_has_no_nested_or_repeated_folders() {
        let roots = roots();
        let now = Instant::now();
        let mut pending = Pending::default();
        let create = EventKind::Create(CreateKind::File);
        for path in ["A/X/1.opus", "A/X/2.opus", "A/X/CD2/1.opus", "A/Y/1.opus", "B/.hidden.opus"] {
            pending.add(&event(create, &format!("/home/user/.music/library/{path}")), &roots, now);
        }
        // Reading a file is not a change.
        pending.add(&event(EventKind::Access(AccessKind::Read), "/home/user/.music/library/C/1.opus"), &roots, now);
        let batch = pending.take();
        let expected: Vec<PathBuf> =
            ["A/X", "A/Y"].iter().map(|dir| PathBuf::from(format!("/home/user/.music/library/{dir}"))).collect();
        assert_eq!(batch, WatchBatch { dirs: expected, rescan_all: false });
        assert_eq!(pending.take(), WatchBatch::default());
    }

    #[test]
    fn lost_events_ask_for_a_full_rescan() {
        let mut pending = Pending::default();
        let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        pending.add(&lost, &roots(), Instant::now());
        assert!(pending.take().rescan_all);
        pending.add_error(Instant::now());
        assert!(pending.take().rescan_all);
    }

    #[test]
    fn deadlines() {
        let options = WatchOptions { quiet: Duration::from_secs(2), max_wait: Duration::from_secs(10) };
        let roots = roots();
        let start = Instant::now();
        let mut pending = Pending::default();
        assert_eq!(pending.deadline(options), None);
        // Ignored events do not start a batch.
        let modify = EventKind::Modify(ModifyKind::Any);
        pending.add(&event(modify, "/home/user/.music/library/A/.x.tmp"), &roots, start);
        assert_eq!(pending.deadline(options), None);

        let path = "/home/user/.music/library/A/B/1.opus";
        pending.add(&event(modify, path), &roots, start);
        assert_eq!(pending.deadline(options), Some(start + Duration::from_secs(2)));
        // Events keep coming: the quiet period moves, up to the maximum wait.
        pending.add(&event(modify, path), &roots, start + Duration::from_secs(5));
        assert_eq!(pending.deadline(options), Some(start + Duration::from_secs(7)));
        pending.add(&event(modify, path), &roots, start + Duration::from_secs(9));
        assert_eq!(pending.deadline(options), Some(start + Duration::from_secs(10)));
    }

    #[test]
    fn a_real_change_arrives_as_one_batch() {
        let temp = tempfile::tempdir().expect("temp dir");
        // The watcher of the operating system reports real paths.
        let root = std::fs::canonicalize(temp.path()).expect("canonical");
        let album = root.join("A/2001 - B");
        std::fs::create_dir_all(&album).expect("create");

        let (sender, receiver) = mpsc::channel();
        let options = WatchOptions { quiet: Duration::from_millis(300), max_wait: Duration::from_secs(5) };
        let watcher = watch(std::slice::from_ref(&root), options, move |batch| {
            let _ = sender.send(batch);
        })
        .expect("watch");
        assert!(watcher.unwatched().is_empty(), "{:?}", watcher.unwatched());

        for number in 0..20 {
            std::fs::write(album.join(format!("1-{number:02}. Track.opus")), b"x").expect("write");
            std::fs::write(album.join(format!(".syncthing.{number}.tmp")), b"x").expect("write");
        }
        let batch = receiver.recv_timeout(Duration::from_secs(20)).expect("a batch");
        assert!(batch.rescan_all || batch.dirs.iter().any(|dir| album.starts_with(dir)), "{batch:?}");
        assert!(batch.dirs.len() <= 1, "twenty files in one folder are one folder: {batch:?}");
        // Dropping the watcher ends its thread, which closes the channel: the loop below
        // would never end otherwise.
        drop(watcher);
        assert!(receiver.iter().count() < 20);
    }

    #[test]
    fn a_missing_root_is_reported_not_fatal() {
        let temp = tempfile::tempdir().expect("temp dir");
        let missing = temp.path().join("missing");
        let watcher = watch(std::slice::from_ref(&missing), WatchOptions::default(), |_| {}).expect("watch");
        assert_eq!(watcher.unwatched().len(), 1);
        assert_eq!(watcher.unwatched()[0].0, missing);
    }
}
