//! The library thread: opens the library from its cache, rescans it, follows the file
//! watcher, loads the lyrics and builds the search index, all away from the player's own
//! thread. Results go to the player as [`LibraryMessage`]s.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use honeyamp_library::watch::{self, LibraryWatcher, WatchOptions};
use honeyamp_library::{CoverKey, LibraryStore, LyricsStore, Rgb, ScanOptions, ScanOutcome};

use crate::catalog::Catalog;

use super::Input;
use super::search::{self, IndexJob, SearchShared};

/// Work for the library thread.
pub(crate) enum LibraryJob {
    /// Rescan everything, or the given folders.
    Rescan(Option<Vec<PathBuf>>),
    /// Use these library folders and rescan.
    SetRoots(Vec<PathBuf>),
    /// Store cover colours.
    CoverColours(Vec<(CoverKey, Rgb)>),
    /// Build the search index.
    Index(IndexJob),
    /// Save the cache and end the thread.
    Shutdown,
}

/// What the library thread tells the player.
pub(crate) enum LibraryMessage {
    /// The library as it was at the last run, read from the cache.
    Opened(Arc<Catalog>),
    /// The library cache cannot be used at all; the player has no library.
    Failed(String),
    /// A rescan finished.
    Rescanned { catalog: Arc<Catalog>, summary: ScanSummary },
    /// The same library with cover colours filled in.
    Coloured(Arc<Catalog>),
    /// The lyrics for a library.
    Lyrics(LyricsStore),
    /// A search index is in use.
    Indexed { generation: u64 },
    /// Something worth telling the user, in plain words.
    Notice(String),
}

/// What a rescan found, in numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanSummary {
    /// Albums that appeared.
    pub albums_added: usize,
    /// Albums that changed.
    pub albums_changed: usize,
    /// Albums that are gone.
    pub albums_removed: usize,
    /// Files and folders that could not be used.
    pub problems: usize,
    /// The first of them, at most [`PROBLEMS_NAMED`], as `path: what is wrong`, for the
    /// log: a count alone does not say which file to look at.
    pub named_problems: Vec<String>,
    /// How long the rescan took.
    pub elapsed: Duration,
}

/// The most problems a [`ScanSummary`] names: a library with thousands of broken
/// files should not flood the log.
pub const PROBLEMS_NAMED: usize = 20;

impl ScanSummary {
    fn of(outcome: &ScanOutcome) -> ScanSummary {
        ScanSummary {
            albums_added: outcome.changes.albums_added.len(),
            albums_changed: outcome.changes.albums_changed.len(),
            albums_removed: outcome.changes.albums_removed.len(),
            problems: outcome.problems.len(),
            named_problems: outcome
                .problems
                .iter()
                .take(PROBLEMS_NAMED)
                .map(|problem| format!("{}: {}", problem.path.display(), problem.kind))
                .collect(),
            elapsed: outcome.stats.total_time,
        }
    }

    /// The problems named, one per line, with how many more there are: the lines to
    /// log after the summary.
    pub fn problem_lines(&self) -> Vec<String> {
        let mut lines = self.named_problems.clone();
        let more = self.problems.saturating_sub(self.named_problems.len());
        if more > 0 {
            lines.push(format!("and {more} more"));
        }
        lines
    }
}

/// How the library thread starts.
pub(crate) struct LibrarySetup {
    pub(crate) cache_dir: PathBuf,
    pub(crate) roots: Vec<PathBuf>,
    pub(crate) rescan: bool,
    pub(crate) watch: bool,
    pub(crate) search: Arc<SearchShared>,
    /// Set when the player shuts down: work not started yet is skipped.
    pub(crate) stopping: Arc<AtomicBool>,
}

/// The library thread as the player thread holds it: the thread can be waited for with a
/// time limit, so that a long scan never holds up quitting.
pub(crate) struct LibraryThread {
    pub(crate) handle: JoinHandle<()>,
    pub(crate) done: Receiver<()>,
    pub(crate) stopping: Arc<AtomicBool>,
}

impl LibraryThread {
    /// Asks the thread to stop after what it is doing and waits for it at most `patience`;
    /// a thread still busy then is left to finish on its own. Returns whether it ended.
    pub(crate) fn stop(self, jobs: &Sender<LibraryJob>, patience: Duration) -> bool {
        self.stopping.store(true, Ordering::Release);
        let _ = jobs.send(LibraryJob::Shutdown);
        match self.done.recv_timeout(patience) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                let _ = self.handle.join();
                true
            }
            Err(RecvTimeoutError::Timeout) => false,
        }
    }
}

/// Tells the player thread that the library thread ended, also when it panicked.
pub(crate) struct DoneSignal(pub(crate) Sender<()>);

impl Drop for DoneSignal {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

/// The thread's body: runs until the job channel closes.
pub(crate) fn run(
    setup: LibrarySetup,
    jobs: Receiver<LibraryJob>,
    own_jobs: Sender<LibraryJob>,
    player: Sender<Input>,
    done: DoneSignal,
) {
    let _done = done;
    let send = |message: LibraryMessage| {
        // The player may be gone when a scan outlived its shutdown: nothing to tell then.
        let _ = player.send(Input::Library(message));
    };
    let mut store = match LibraryStore::open(&setup.cache_dir) {
        Ok((store, report)) => {
            for note in report.notes {
                send(LibraryMessage::Notice(note));
            }
            store
        }
        Err(error) => {
            send(LibraryMessage::Failed(error.to_string()));
            return;
        }
    };
    if !setup.roots.is_empty()
        && store.roots() != setup.roots.as_slice()
        && let Err(error) = store.set_roots(setup.roots.clone())
    {
        send(LibraryMessage::Notice(format!("the library folders cannot be used: {error}")));
    }
    send(LibraryMessage::Opened(Arc::new(Catalog::new(store.library().clone()))));
    let (mut lyrics, report) = LyricsStore::load(store.library(), &setup.cache_dir);
    lyrics_notes(&send, &report);
    send(LibraryMessage::Lyrics(lyrics.clone()));

    let mut worker = Worker { store, watcher: None, setup, own_jobs };
    if worker.setup.rescan && !worker.stopping() {
        if let Some(fresh) = worker.rescan_with(None, &lyrics, &send) {
            lyrics = fresh;
        }
        worker.start_watching(&send);
    }
    // The watcher holds a sender of `jobs`, so the channel stays open: the player ends
    // this loop with `Shutdown`.
    'jobs: while let Ok(job) = jobs.recv() {
        let mut pending = vec![job];
        pending.extend(jobs.try_iter());
        for job in coalesce(pending) {
            // Quitting skips whatever work is still waiting.
            if worker.stopping() {
                break 'jobs;
            }
            match job {
                LibraryJob::Shutdown => break 'jobs,
                LibraryJob::Rescan(dirs) => {
                    if let Some(fresh) = worker.rescan_with(dirs, &lyrics, &send) {
                        lyrics = fresh;
                    }
                }
                LibraryJob::SetRoots(roots) => match worker.store.set_roots(roots) {
                    Ok(()) => {
                        if let Some(fresh) = worker.rescan_with(None, &lyrics, &send) {
                            lyrics = fresh;
                        }
                        worker.watcher = None;
                        worker.start_watching(&send);
                    }
                    Err(error) => send(LibraryMessage::Notice(format!("the library folders cannot be used: {error}"))),
                },
                LibraryJob::CoverColours(colours) => match worker.store.set_cover_colours(&colours) {
                    Ok(library) => send(LibraryMessage::Coloured(Arc::new(Catalog::new(library)))),
                    Err(error) => send(LibraryMessage::Notice(format!("cover colours were not stored: {error}"))),
                },
                LibraryJob::Index(job) => match search::index(&worker.setup.search, job) {
                    Ok(generation) => send(LibraryMessage::Indexed { generation }),
                    Err(error) => send(LibraryMessage::Notice(format!("the search index was not built: {error}"))),
                },
            }
        }
    }
    if let Err(error) = worker.store.flush() {
        send(LibraryMessage::Notice(format!("the library cache was not saved: {error}")));
    }
}

/// Merges a backlog of jobs: one rescan covers all the rescans asked for, and only the
/// newest index job matters. The order of the kinds is kept.
fn coalesce(jobs: Vec<LibraryJob>) -> Vec<LibraryJob> {
    let mut out: Vec<LibraryJob> = Vec::with_capacity(jobs.len());
    for job in jobs {
        match job {
            LibraryJob::Rescan(dirs) => {
                if let Some(LibraryJob::Rescan(existing)) = out.iter_mut().find(|j| matches!(j, LibraryJob::Rescan(_)))
                {
                    match (existing.as_mut(), dirs) {
                        (Some(known), Some(more)) => known.extend(more),
                        _ => *existing = None,
                    }
                } else {
                    out.push(LibraryJob::Rescan(dirs));
                }
            }
            LibraryJob::Index(job) => {
                out.retain(|j| !matches!(j, LibraryJob::Index(_)));
                out.push(LibraryJob::Index(job));
            }
            other => out.push(other),
        }
    }
    out
}

struct Worker {
    store: LibraryStore,
    watcher: Option<LibraryWatcher>,
    setup: LibrarySetup,
    own_jobs: Sender<LibraryJob>,
}

impl Worker {
    fn stopping(&self) -> bool {
        self.setup.stopping.load(Ordering::Acquire)
    }

    /// Rescans, and refreshes the lyrics from the ones loaded before when anything
    /// changed. Returns the new lyrics then.
    fn rescan_with(
        &mut self,
        dirs: Option<Vec<PathBuf>>,
        lyrics: &LyricsStore,
        send: &dyn Fn(LibraryMessage),
    ) -> Option<LyricsStore> {
        let outcome = self.scan(dirs);
        self.report(&outcome, send);
        if outcome.changes.is_empty() || self.stopping() {
            return None;
        }
        let (fresh, report) = lyrics.refresh(&outcome.library, &self.setup.cache_dir);
        lyrics_notes(send, &report);
        send(LibraryMessage::Lyrics(fresh.clone()));
        Some(fresh)
    }

    fn scan(&mut self, dirs: Option<Vec<PathBuf>>) -> ScanOutcome {
        let options = ScanOptions::default();
        match dirs {
            Some(dirs) => self.store.rescan_dirs(&dirs, &options, &|_| {}),
            None => self.store.rescan(&options, &|_| {}),
        }
    }

    fn report(&self, outcome: &ScanOutcome, send: &dyn Fn(LibraryMessage)) {
        for error in &outcome.cache_errors {
            send(LibraryMessage::Notice(error.clone()));
        }
        // Without changes the library value is the same and the player keeps what it has,
        // but still learns that the rescan is done.
        send(LibraryMessage::Rescanned {
            catalog: Arc::new(Catalog::new(outcome.library.clone())),
            summary: ScanSummary::of(outcome),
        });
    }

    fn start_watching(&mut self, send: &dyn Fn(LibraryMessage)) {
        if !self.setup.watch || self.store.roots().is_empty() {
            return;
        }
        let jobs = self.own_jobs.clone();
        let watched = watch::watch(self.store.roots(), WatchOptions::default(), move |batch| {
            let dirs = (!batch.rescan_all).then_some(batch.dirs);
            // The library thread may be gone at shutdown; nothing to do then.
            let _ = jobs.send(LibraryJob::Rescan(dirs));
        });
        match watched {
            Ok(watcher) => {
                for (root, reason) in watcher.unwatched() {
                    send(LibraryMessage::Notice(format!("{} is not watched for changes: {reason}", root.display())));
                }
                self.watcher = Some(watcher);
            }
            Err(error) => send(LibraryMessage::Notice(format!("the library is not watched for changes: {error}"))),
        }
    }
}

fn lyrics_notes(send: &dyn Fn(LibraryMessage), report: &honeyamp_library::LyricsReport) {
    for note in &report.notes {
        send(LibraryMessage::Notice(note.clone()));
    }
    if !report.problems.is_empty() {
        send(LibraryMessage::Notice(format!("{} lyrics files could not be read", report.problems.len())));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Instant;

    use super::*;

    fn thread_busy_for(time: Duration) -> (LibraryThread, Sender<LibraryJob>) {
        let (jobs, _receiver) = mpsc::channel();
        let (done, done_receiver) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let handle = std::thread::spawn(move || {
            let _done = DoneSignal(done);
            std::thread::sleep(time);
        });
        (LibraryThread { handle, done: done_receiver, stopping }, jobs)
    }

    #[test]
    fn quitting_waits_for_a_long_scan_only_so_long() {
        let (thread, jobs) = thread_busy_for(Duration::from_secs(5));
        let started = Instant::now();
        assert!(!thread.stop(&jobs, Duration::from_millis(100)), "still busy");
        assert!(started.elapsed() < Duration::from_secs(1));

        let (thread, jobs) = thread_busy_for(Duration::from_millis(20));
        assert!(thread.stop(&jobs, Duration::from_secs(5)), "ended in time");
    }

    #[test]
    fn a_summary_names_its_first_problems_and_counts_the_rest() {
        let named: Vec<String> = (0..PROBLEMS_NAMED).map(|n| format!("/m/{n}.flac: not audio")).collect();
        let summary = ScanSummary { problems: PROBLEMS_NAMED + 5, named_problems: named, ..ScanSummary::default() };
        let lines = summary.problem_lines();
        assert_eq!(lines.len(), PROBLEMS_NAMED + 1);
        assert_eq!(lines[0], "/m/0.flac: not audio");
        assert_eq!(lines.last().map(String::as_str), Some("and 5 more"));
        let few = ScanSummary { problems: 1, named_problems: vec!["/m/a.opus: bad".into()], ..ScanSummary::default() };
        assert_eq!(few.problem_lines(), ["/m/a.opus: bad"]);
        assert!(ScanSummary::default().problem_lines().is_empty());
    }
}
