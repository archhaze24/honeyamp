//! Watching the library folders for changes.
//!
//! [`watch`] reports which folders changed, in batches: a synchronization tool copying an
//! album produces thousands of file system events, and the library should be rescanned
//! once it has gone quiet, not after each of them. A batch is delivered when no event has
//! arrived for [`WatchOptions::quiet`], or [`WatchOptions::max_wait`] after its first
//! event during a burst that does not end. The folders of a batch go to
//! [`LibraryStore::rescan_dirs`].
//!
//! Memory stays bounded however many events arrive: events are gathered into a set of
//! folders on a thread of their own, a set larger than [`WatchOptions::max_dirs`] turns
//! into "rescan everything", and batches that arrive while the callback is still busy
//! are merged into one instead of queueing up.
//!
//! A root that is replaced (a drive unmounted and mounted again, the folder deleted and
//! created anew) or that appears only after the watch started is noticed by a check
//! every [`WatchOptions::root_check`]: it is watched again and reported for a rescan.
//!
//! Watching is optional. A library that is not watched is brought up to date by the
//! rescan at startup, which is also what repairs anything a watcher missed.
//!
//! [`LibraryStore::rescan_dirs`]: crate::LibraryStore::rescan_dirs

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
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
    /// How often the roots are looked at to notice one that was replaced or appeared.
    pub root_check: Duration,
    /// A batch with more folders than this asks for a rescan of everything instead.
    pub max_dirs: usize,
}

impl Default for WatchOptions {
    fn default() -> WatchOptions {
        WatchOptions {
            quiet: Duration::from_secs(2),
            max_wait: Duration::from_secs(20),
            root_check: Duration::from_secs(5),
            max_dirs: 10_000,
        }
    }
}

/// The folders that changed since the last batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatchBatch {
    /// Folders in which something changed, without duplicates and without folders lying
    /// inside others of the list. Rescan each with everything below it. Empty when
    /// `rescan_all` is set.
    pub dirs: Vec<PathBuf>,
    /// The operating system lost events or reported an error, too many folders changed,
    /// or the callback failed on an earlier batch: rescan the whole library.
    pub rescan_all: bool,
}

impl WatchBatch {
    /// Adds another batch to this one, keeping it within `max_dirs` folders.
    fn absorb(&mut self, other: WatchBatch, max_dirs: usize) {
        self.rescan_all |= other.rescan_all;
        if self.rescan_all {
            self.dirs.clear();
            return;
        }
        let mut dirs: BTreeSet<PathBuf> = std::mem::take(&mut self.dirs).into_iter().collect();
        dirs.extend(other.dirs);
        *self = WatchBatch::from_dirs(dirs, false, max_dirs);
    }

    /// A batch of the given folders, with nested ones dropped.
    fn from_dirs(dirs: BTreeSet<PathBuf>, rescan_all: bool, max_dirs: usize) -> WatchBatch {
        if rescan_all || dirs.len() > max_dirs {
            return WatchBatch { dirs: Vec::new(), rescan_all: true };
        }
        // Sorted, so a folder comes right after the folders it lies in.
        let mut kept: Vec<PathBuf> = Vec::with_capacity(dirs.len());
        for dir in dirs {
            if !kept.last().is_some_and(|last| dir.starts_with(last)) {
                kept.push(dir);
            }
        }
        WatchBatch { dirs: kept, rescan_all: false }
    }
}

/// Watching could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum WatchError {
    /// The operating system's file watcher could not be created.
    #[error("cannot create a file watcher: {0}")]
    Create(#[source] notify::Error),
    /// A thread that gathers or delivers the events could not be started.
    #[error("cannot start the watcher thread: {0}")]
    Thread(#[source] std::io::Error),
}

/// Panics of the callback of a [`LibraryWatcher`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallbackPanics {
    /// How often the callback panicked.
    pub count: usize,
    /// What the last panic said.
    pub last_message: Option<String>,
}

/// State shared by the watcher, its threads and its owner.
struct Shared {
    /// The operating system's watcher; taken out when the watch stops.
    watcher: Mutex<Option<RecommendedWatcher>>,
    /// Roots that cannot be watched right now, with the reason.
    unwatched: Mutex<Vec<(PathBuf, String)>>,
    /// The batch waiting for the callback, and whether the watch has stopped.
    outbox: Mutex<Outbox>,
    delivered: Condvar,
    panics: Mutex<CallbackPanics>,
    stop: AtomicBool,
}

#[derive(Default)]
struct Outbox {
    batch: Option<WatchBatch>,
    /// The callback panicked: the next batch asks for a full rescan.
    owe_rescan: bool,
    closed: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A running watch. Dropping it stops the watch and waits for a callback in progress.
pub struct LibraryWatcher {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl LibraryWatcher {
    /// Roots that cannot be watched right now (missing, or the system's watch limit was
    /// reached), each with the reason. Changes below them are found by the next full
    /// rescan; a root that turns up later is watched from then on.
    pub fn unwatched(&self) -> Vec<(PathBuf, String)> {
        lock(&self.shared.unwatched).clone()
    }

    /// How often the callback panicked. A panic is caught, the watch goes on, and the
    /// next batch asks for a rescan of everything, since the failed batch is lost.
    pub fn callback_panics(&self) -> CallbackPanics {
        lock(&self.shared.panics).clone()
    }
}

impl Drop for LibraryWatcher {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Dropping the operating system's watcher closes the event channel.
        drop(lock(&self.shared.watcher).take());
        lock(&self.shared.outbox).closed = true;
        self.shared.delivered.notify_all();
        let current = thread::current().id();
        for thread in self.threads.drain(..) {
            // A watcher dropped from its own callback cannot wait for itself.
            if thread.thread().id() != current {
                let _ = thread.join();
            }
        }
    }
}

/// What identifies a root folder, to notice when it is replaced by another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RootIdentity {
    Missing,
    /// Device and inode on Unix, volume serial number and file index on Windows;
    /// elsewhere only that it exists.
    Present(u64, u64),
}

fn identity(root: &Path) -> RootIdentity {
    match std::fs::metadata(root) {
        Ok(metadata) if metadata.is_dir() => present(root, &metadata),
        _ => RootIdentity::Missing,
    }
}

#[cfg(unix)]
fn present(_root: &Path, metadata: &std::fs::Metadata) -> RootIdentity {
    use std::os::unix::fs::MetadataExt;
    RootIdentity::Present(metadata.dev(), metadata.ino())
}

#[cfg(windows)]
fn present(root: &Path, _metadata: &std::fs::Metadata) -> RootIdentity {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, GetFileInformationByHandle,
    };

    // A folder opens only with backup semantics; reading its attributes is enough, and
    // the handle shares everything, so the folder can still be moved or deleted.
    let opened = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root);
    let Ok(folder) = opened else { return RootIdentity::Present(0, 0) };
    // SAFETY: an all-zero struct of plain integers is valid; the call fills it from a
    // handle that `folder` keeps open.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    if unsafe { GetFileInformationByHandle(folder.as_raw_handle(), &mut info) } == 0 {
        return RootIdentity::Present(0, 0);
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    RootIdentity::Present(u64::from(info.dwVolumeSerialNumber), index)
}

#[cfg(not(any(unix, windows)))]
fn present(_root: &Path, _metadata: &std::fs::Metadata) -> RootIdentity {
    RootIdentity::Present(0, 0)
}

/// Watches `roots` and everything below them, calling `on_change` on a thread of its own
/// with each batch of changed folders.
///
/// Events for files and folders the scanner ignores (Syncthing's temporary files and
/// conflict copies, the leftovers of operating systems) are dropped. Creating or removing
/// the incomplete marker of an album does count.
///
/// # Errors
///
/// Fails when the watcher or its threads cannot be created. A root that cannot be watched
/// is not an error: see [`LibraryWatcher::unwatched`].
pub fn watch(
    roots: &[PathBuf],
    options: WatchOptions,
    on_change: impl FnMut(WatchBatch) + Send + 'static,
) -> Result<LibraryWatcher, WatchError> {
    let (sender, receiver) = mpsc::channel::<notify::Result<Event>>();
    let mut watcher = notify::recommended_watcher(sender).map_err(WatchError::Create)?;
    let mut unwatched = Vec::new();
    let mut identities = Vec::with_capacity(roots.len());
    for root in roots {
        identities.push(identity(root));
        if let Err(error) = watcher.watch(root, RecursiveMode::Recursive) {
            unwatched.push((root.clone(), error.to_string()));
        }
    }
    let shared = Arc::new(Shared {
        watcher: Mutex::new(Some(watcher)),
        unwatched: Mutex::new(unwatched),
        outbox: Mutex::new(Outbox::default()),
        delivered: Condvar::new(),
        panics: Mutex::new(CallbackPanics::default()),
        stop: AtomicBool::new(false),
    });
    let mut owner = LibraryWatcher { shared: shared.clone(), threads: Vec::new() };

    let deliverer_shared = shared.clone();
    let deliverer = thread::Builder::new()
        .name("ha-watch-events".into())
        .spawn(move || deliver(&deliverer_shared, on_change))
        .map_err(WatchError::Thread)?;
    owner.threads.push(deliverer);

    let roots = roots.to_vec();
    let gatherer = thread::Builder::new()
        .name("ha-watch-files".into())
        .spawn(move || gather(&shared, &roots, identities, &receiver, options))
        .map_err(WatchError::Thread)?;
    owner.threads.push(gatherer);
    Ok(owner)
}

/// Gathers events into batches and hands them to the deliverer; checks the roots.
fn gather(
    shared: &Shared,
    roots: &[PathBuf],
    mut identities: Vec<RootIdentity>,
    receiver: &mpsc::Receiver<notify::Result<Event>>,
    options: WatchOptions,
) {
    let mut pending = Pending::default();
    let mut next_check = Instant::now() + options.root_check;
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let now = Instant::now();
        let wake = pending.deadline(options).map_or(next_check, |deadline| deadline.min(next_check));
        match receiver.recv_timeout(wake.saturating_duration_since(now)) {
            Ok(Ok(event)) => pending.add(&event, roots, Instant::now(), options.max_dirs),
            Ok(Err(_)) => pending.add_error(Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let now = Instant::now();
        if now >= next_check {
            check_roots(shared, roots, &mut identities, &mut pending, now, options.max_dirs);
            next_check = now + options.root_check;
        }
        if pending.deadline(options).is_some_and(|deadline| deadline <= Instant::now()) {
            let batch = pending.take(options.max_dirs);
            let mut outbox = lock(&shared.outbox);
            match outbox.batch.as_mut() {
                Some(waiting) => waiting.absorb(batch, options.max_dirs),
                None => outbox.batch = Some(batch),
            }
            drop(outbox);
            shared.delivered.notify_all();
        }
    }
    lock(&shared.outbox).closed = true;
    shared.delivered.notify_all();
}

/// Repairs watches on roots that appeared, were replaced or could not be watched.
fn check_roots(
    shared: &Shared,
    roots: &[PathBuf],
    identities: &mut [RootIdentity],
    pending: &mut Pending,
    now: Instant,
    max_dirs: usize,
) {
    for (root, known) in roots.iter().zip(identities.iter_mut()) {
        let rescan = check_root(root, known, &shared.unwatched, |current| {
            let mut watcher = lock(&shared.watcher);
            let Some(watcher) = watcher.as_mut() else { return Ok(()) };
            // A failed recursive watch may have installed only some of its watches.
            let _ = watcher.unwatch(root);
            if current == RootIdentity::Missing {
                return Err("the folder is missing or inaccessible".to_string());
            }
            watcher.watch(root, RecursiveMode::Recursive).map_err(|error| error.to_string())
        });
        if rescan {
            pending.add_dir(root.clone(), now, max_dirs);
        }
    }
}

/// Rescan a returning root even if watching fails, then once more when the watch
/// succeeds to pick up any changes made in the meantime.
fn check_root(
    root: &Path,
    known: &mut RootIdentity,
    unwatched: &Mutex<Vec<(PathBuf, String)>>,
    rewatch: impl FnOnce(RootIdentity) -> Result<(), String>,
) -> bool {
    let current = identity(root);
    let changed = current != *known;
    if !changed && (current == RootIdentity::Missing || !lock(unwatched).iter().any(|(path, _)| path == root)) {
        return false;
    }
    *known = current;
    let result = rewatch(current);
    let mut unwatched = lock(unwatched);
    unwatched.retain(|(path, _)| path != root);
    if let Err(error) = result {
        unwatched.push((root.to_path_buf(), error));
        return changed && current != RootIdentity::Missing;
    }
    current != RootIdentity::Missing
}

/// Hands batches to the callback, one at a time, catching its panics.
fn deliver(shared: &Shared, mut on_change: impl FnMut(WatchBatch)) {
    loop {
        let batch = {
            let mut outbox = lock(&shared.outbox);
            loop {
                if let Some(mut batch) = outbox.batch.take() {
                    if std::mem::take(&mut outbox.owe_rescan) {
                        batch = WatchBatch { dirs: Vec::new(), rescan_all: true };
                    }
                    break batch;
                }
                if outbox.closed {
                    return;
                }
                outbox = shared.delivered.wait(outbox).unwrap_or_else(PoisonError::into_inner);
            }
        };
        if let Err(panic) = catch_unwind(AssertUnwindSafe(|| on_change(batch))) {
            let mut panics = lock(&shared.panics);
            panics.count += 1;
            panics.last_message = Some(crate::covers::panic_message(panic.as_ref()));
            drop(panics);
            lock(&shared.outbox).owe_rescan = true;
        }
    }
}

/// The folder to rescan for an event on `path`, or `None` when the scanner would not look
/// at the path anyway.
fn changed_dir(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let is_marker = path.file_name().is_some_and(|name| name == INCOMPLETE_MARKER);
    // Only names below the root count: the root itself may well lie in an ignored folder.
    let names: Vec<&std::ffi::OsStr> = match roots.iter().find_map(|root| path.strip_prefix(root).ok()) {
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

    fn add(&mut self, event: &Event, roots: &[PathBuf], now: Instant, max_dirs: usize) {
        if event.need_rescan() {
            self.add_error(now);
            return;
        }
        if !is_change(&event.kind) {
            return;
        }
        for dir in event.paths.iter().filter_map(|path| changed_dir(path, roots)) {
            self.add_dir(dir, now, max_dirs);
        }
    }

    /// Adds a folder; past `max_dirs` folders the batch asks for a full rescan instead.
    fn add_dir(&mut self, dir: PathBuf, now: Instant, max_dirs: usize) {
        if !self.rescan_all {
            self.dirs.insert(dir);
            if self.dirs.len() > max_dirs {
                self.rescan_all = true;
                self.dirs.clear();
            }
        }
        self.touch(now);
    }

    fn add_error(&mut self, now: Instant) {
        self.rescan_all = true;
        self.dirs.clear();
        self.touch(now);
    }

    /// When the batch is due, if there is one.
    fn deadline(&self, options: WatchOptions) -> Option<Instant> {
        Some((self.last? + options.quiet).min(self.first? + options.max_wait))
    }

    fn take(&mut self, max_dirs: usize) -> WatchBatch {
        let pending = std::mem::take(self);
        WatchBatch::from_dirs(pending.dirs, pending.rescan_all, max_dirs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, Flag, ModifyKind};

    const MANY: usize = 10_000;

    fn roots() -> Vec<PathBuf> {
        vec![PathBuf::from("/home/user/.music/library")]
    }

    fn event(kind: EventKind, path: &str) -> Event {
        Event::new(kind).add_path(PathBuf::from(path))
    }

    fn options(quiet_ms: u64) -> WatchOptions {
        WatchOptions {
            quiet: Duration::from_millis(quiet_ms),
            max_wait: Duration::from_secs(5),
            root_check: Duration::from_millis(100),
            ..WatchOptions::default()
        }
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
            format!("{album}/.DS_Store"),
            "/home/user/.music/library/.stversions/A/1-01. One.opus".to_string(),
            "/home/user/.music/library/.stfolder".to_string(),
            "/home/user/.music/library/.honeyamp/history/ab/play.json".to_string(),
        ] {
            assert_eq!(dir(&ignored), None, "{ignored}");
        }
        // A leading dot is a name like any other.
        assert_eq!(
            dir("/home/user/.music/library/.38 Calibre/2001 - B/1-01. One.opus"),
            Some(PathBuf::from("/home/user/.music/library/.38 Calibre/2001 - B"))
        );
        assert_eq!(
            dir(&format!("/home/user/.music/library/.stversions/{INCOMPLETE_MARKER}")),
            None,
            "a marker inside an ignored folder"
        );
        // A path outside every root is judged by its own name.
        assert_eq!(dir("/elsewhere/.hidden/x.opus"), Some(PathBuf::from("/elsewhere/.hidden")));
        assert_eq!(dir("/elsewhere/.syncthing.x.opus.tmp"), None);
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
        for path in ["A/X/1.opus", "A/X/2.opus", "A/X/CD2/1.opus", "A/Y/1.opus", "B/.DS_Store"] {
            pending.add(&event(create, &format!("/home/user/.music/library/{path}")), &roots, now, MANY);
        }
        // Reading a file is not a change.
        let read = event(EventKind::Access(AccessKind::Read), "/home/user/.music/library/C/1.opus");
        pending.add(&read, &roots, now, MANY);
        let batch = pending.take(MANY);
        let expected: Vec<PathBuf> =
            ["A/X", "A/Y"].iter().map(|dir| PathBuf::from(format!("/home/user/.music/library/{dir}"))).collect();
        assert_eq!(batch, WatchBatch { dirs: expected, rescan_all: false });
        assert_eq!(pending.take(MANY), WatchBatch::default());
    }

    #[test]
    fn too_many_folders_become_one_full_rescan() {
        let roots = roots();
        let now = Instant::now();
        let mut pending = Pending::default();
        let create = EventKind::Create(CreateKind::File);
        for number in 0..50 {
            pending.add(&event(create, &format!("/home/user/.music/library/A{number}/1.opus")), &roots, now, 10);
        }
        assert!(pending.dirs.is_empty(), "the folders are not kept once the limit is passed");
        assert_eq!(pending.take(10), WatchBatch { dirs: Vec::new(), rescan_all: true });

        // Batches waiting for a busy callback merge, within the same limit.
        let dirs = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let mut waiting = WatchBatch { dirs: dirs(&["/m/A", "/m/C"]), rescan_all: false };
        waiting.absorb(WatchBatch { dirs: dirs(&["/m/A/X", "/m/B"]), rescan_all: false }, 10);
        assert_eq!(waiting.dirs, dirs(&["/m/A", "/m/B", "/m/C"]));
        waiting.absorb(WatchBatch { dirs: dirs(&["/m/D", "/m/E"]), rescan_all: false }, 4);
        assert_eq!(waiting, WatchBatch { dirs: Vec::new(), rescan_all: true });
    }

    #[test]
    fn lost_events_ask_for_a_full_rescan() {
        let mut pending = Pending::default();
        let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        pending.add(&lost, &roots(), Instant::now(), MANY);
        assert!(pending.take(MANY).rescan_all);
        pending.add_error(Instant::now());
        assert!(pending.take(MANY).rescan_all);
    }

    #[test]
    fn deadlines() {
        let options = WatchOptions {
            quiet: Duration::from_secs(2),
            max_wait: Duration::from_secs(10),
            ..WatchOptions::default()
        };
        let roots = roots();
        let start = Instant::now();
        let mut pending = Pending::default();
        assert_eq!(pending.deadline(options), None);
        // Ignored events do not start a batch.
        let modify = EventKind::Modify(ModifyKind::Any);
        pending.add(&event(modify, "/home/user/.music/library/A/.syncthing.x.tmp"), &roots, start, MANY);
        assert_eq!(pending.deadline(options), None);

        let path = "/home/user/.music/library/A/B/1.opus";
        pending.add(&event(modify, path), &roots, start, MANY);
        assert_eq!(pending.deadline(options), Some(start + Duration::from_secs(2)));
        // Events keep coming: the quiet period moves, up to the maximum wait.
        pending.add(&event(modify, path), &roots, start + Duration::from_secs(5), MANY);
        assert_eq!(pending.deadline(options), Some(start + Duration::from_secs(7)));
        pending.add(&event(modify, path), &roots, start + Duration::from_secs(9), MANY);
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
        let watcher = watch(std::slice::from_ref(&root), options(300), move |batch| {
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
        // Dropping the watcher ends its threads, which closes the channel: the loop below
        // would never end otherwise.
        drop(watcher);
        assert!(receiver.iter().count() < 20);
    }

    #[test]
    fn a_failed_watch_retries_without_rescanning_on_each_failure() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        let mut known = RootIdentity::Missing;
        let unwatched = Mutex::new(Vec::new());
        let fail = |_| Err("watch limit reached".to_string());
        assert!(check_root(root, &mut known, &unwatched, fail));
        assert!(!check_root(root, &mut known, &unwatched, fail));
        assert_eq!(lock(&unwatched).len(), 1);
        assert!(check_root(root, &mut known, &unwatched, |_| Ok(())));
        assert!(lock(&unwatched).is_empty());
        assert!(!check_root(root, &mut known, &unwatched, |_| panic!("already watched")));
    }

    #[test]
    fn a_replaced_root_is_watched_again() {
        let temp = tempfile::tempdir().expect("temp dir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical");
        let root = base.join("music");
        std::fs::create_dir_all(root.join("A")).expect("create");
        let (sender, receiver) = mpsc::channel();
        let watcher = watch(std::slice::from_ref(&root), options(100), move |batch| {
            let _ = sender.send(batch);
        })
        .expect("watch");

        // The drive goes and comes back: a new folder in the old place.
        std::fs::rename(&root, base.join("music.old")).expect("move away");
        std::fs::create_dir_all(root.join("B")).expect("create anew");
        let album = root.join("B/2001 - New");
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen = false;
        let mut written = false;
        while !seen && Instant::now() < deadline {
            let Ok(batch) = receiver.recv_timeout(Duration::from_millis(200)) else {
                if !written && watcher.unwatched().is_empty() {
                    // Changes in the new folder must be seen once it is watched again.
                    std::fs::create_dir_all(&album).expect("create");
                    std::fs::write(album.join("1-01. One.opus"), b"x").expect("write");
                    written = true;
                }
                continue;
            };
            seen = written && (batch.rescan_all || batch.dirs.iter().any(|dir| album.starts_with(dir)));
        }
        assert!(seen, "a change in the replaced root arrives");

        // And the new folder is watched from now on.
        thread::sleep(Duration::from_millis(300));
        while receiver.try_recv().is_ok() {}
        let later = root.join("C/2002 - Later");
        std::fs::create_dir_all(&later).expect("create");
        std::fs::write(later.join("1-01. One.opus"), b"x").expect("write");
        let batch = receiver.recv_timeout(Duration::from_secs(20)).expect("a batch for the new folder");
        assert!(batch.rescan_all || batch.dirs.iter().any(|dir| later.starts_with(dir)), "{batch:?}");
    }

    #[test]
    fn a_root_that_appears_later_is_watched() {
        let temp = tempfile::tempdir().expect("temp dir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical");
        let root = base.join("not yet");
        let (sender, receiver) = mpsc::channel();
        let watcher = watch(std::slice::from_ref(&root), options(100), move |batch| {
            let _ = sender.send(batch);
        })
        .expect("watch");
        assert_eq!(watcher.unwatched().len(), 1);
        assert_eq!(watcher.unwatched()[0].0, root);

        std::fs::create_dir_all(&root).expect("create");
        let batch = receiver.recv_timeout(Duration::from_secs(20)).expect("the new root is reported");
        assert!(batch.dirs.contains(&root) || batch.rescan_all, "{batch:?}");
        assert!(watcher.unwatched().is_empty(), "{:?}", watcher.unwatched());
    }

    #[test]
    fn a_panicking_callback_is_reported_and_the_next_batch_rescans_everything() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = std::fs::canonicalize(temp.path()).expect("canonical");
        let (sender, receiver) = mpsc::channel();
        let mut calls = 0;
        let watcher = watch(std::slice::from_ref(&root), options(100), move |batch| {
            calls += 1;
            if calls == 1 {
                panic!("the callback fails on the first batch");
            }
            let _ = sender.send(batch);
        })
        .expect("watch");

        std::fs::create_dir_all(root.join("A")).expect("create");
        let deadline = Instant::now() + Duration::from_secs(20);
        while watcher.callback_panics().count == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let panics = watcher.callback_panics();
        assert_eq!(panics.count, 1);
        assert_eq!(panics.last_message.as_deref(), Some("the callback fails on the first batch"));

        std::fs::create_dir_all(root.join("B")).expect("create");
        let batch = receiver.recv_timeout(Duration::from_secs(20)).expect("the watch goes on");
        assert_eq!(batch, WatchBatch { dirs: Vec::new(), rescan_all: true });
    }
}
