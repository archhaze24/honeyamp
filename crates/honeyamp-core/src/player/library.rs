//! The library thread: opens the library from its cache, rescans it, follows the file
//! watcher, loads the lyrics and builds the search index, all away from the player's own
//! thread. Results go to the player as [`LibraryMessage`]s.
//!
//! It also keeps track of which library folders can be reached: each catalog it hands
//! out prefers the copies in folders that can ([`Catalog::with_available_roots`]). The
//! folders are looked at when the library is opened or rescanned and whenever the system
//! mounts or unmounts a drive ([`honeyamp_library::mounts`]). The mount watcher also
//! checks periodically on platforms where notifications may miss a change.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use honeyamp_library::mounts::{self, MountWatcher};
use honeyamp_library::watch::{self, LibraryWatcher, WatchOptions};
use honeyamp_library::{
    CoverKey, Library, LibraryStore, LyricsStore, ProblemKind, RecordingProfile, Rgb, ScanOptions, ScanOutcome,
    ScanProgress, available_roots, is_audio_extension,
};

use crate::catalog::Catalog;
use crate::task::{Eta, TaskKind, TaskProgress};

use super::Input;
use super::cache_build::automatic::Scope;
use super::search::{self, IndexJob, LyricChanges, SearchShared};

/// Work for the library thread.
pub(crate) enum LibraryJob {
    /// Rescan everything, or the given folders.
    Rescan(Option<Vec<PathBuf>>),
    /// Use these library folders and rescan.
    SetRoots(Vec<PathBuf>),
    /// Store cover colours.
    CoverColours(Vec<(CoverKey, Rgb)>),
    /// The system mounted or unmounted a drive: see which folders can be reached now.
    Mounts,
    /// A saved queue can outlive its files between scans. Check without blocking playback.
    CheckSession { request: Weak<str>, files: HashSet<PathBuf> },
    /// Build the search index.
    Index(IndexJob),
    /// Refresh the selected lyrics of recordings in the current index.
    UpdateLyrics(LyricChanges),
    /// Save the cache and end the thread.
    Shutdown,
}

/// What the library thread tells the player.
pub(crate) enum LibraryMessage {
    /// The library as it was at the last run, read from the cache.
    Opened { catalog: Arc<Catalog>, scanning: bool, moves: Option<honeyamp_library::KeyMoves> },
    /// A named track has more than one FLAC master.
    Versions(honeyamp_library::TrackVersions),
    /// The library cache cannot be used at all; the player has no library.
    Failed(String),
    /// Files that can still be opened for this resume request.
    SessionFiles { request: Arc<str>, files: HashSet<PathBuf> },
    /// Delay pending builds until this scan has chosen the copies to play.
    Scanning,
    /// A rescan finished.
    /// `moves` follow tag corrections and new MusicBrainz IDs.
    /// A busy profile defers the moves and the saved queue until the next scan.
    Rescanned { catalog: Arc<Catalog>, summary: ScanSummary, moves: Option<honeyamp_library::KeyMoves>, caches: Scope },
    /// The same library with cover colours filled in.
    Coloured(Arc<Catalog>),
    /// The same library with other folders reachable: a drive came or went.
    Availability(Arc<Catalog>),
    /// How far a rescan is.
    Task(TaskProgress),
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
    /// Every failed audio file, plus the first [`PROBLEMS_NAMED`] other problems, for the log.
    pub named_problems: Vec<String>,
    /// How long the rescan took.
    pub elapsed: Duration,
}

/// The most non-audio problems a [`ScanSummary`] names.
pub const PROBLEMS_NAMED: usize = 20;

impl ScanSummary {
    fn of(outcome: &ScanOutcome) -> ScanSummary {
        let mut audio_paths = HashSet::new();
        let mut other_problems = 0;
        let mut named_problems = Vec::new();
        for problem in &outcome.problems {
            let audio = match problem.kind {
                ProblemKind::UnreadableAudio(_) => true,
                ProblemKind::UnreadableEntry(_) | ProblemKind::NotAFile | ProblemKind::NameNotUnicode => {
                    problem.path.extension().and_then(|ext| ext.to_str()).is_some_and(is_audio_extension)
                }
                _ => false,
            };
            if audio {
                // A failed directory entry can also have a cached tag-reading error.
                if audio_paths.insert(&problem.path) {
                    named_problems.push(problem.to_string());
                }
            } else {
                other_problems += 1;
                if other_problems <= PROBLEMS_NAMED {
                    named_problems.push(problem.to_string());
                }
            }
        }
        ScanSummary {
            albums_added: outcome.changes.albums_added.len(),
            albums_changed: outcome.changes.albums_changed.len(),
            albums_removed: outcome.changes.albums_removed.len(),
            problems: audio_paths.len() + other_problems,
            named_problems,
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
    pub(crate) versions: Receiver<honeyamp_library::TrackVersions>,
    pub(crate) user_store: PathBuf,
    pub(crate) cache_dir: PathBuf,
    /// Only a config read error leaves the cached folders in effect.
    pub(crate) roots: Option<Vec<PathBuf>>,
    pub(crate) rescan: bool,
    pub(crate) watch: bool,
    pub(crate) search: Arc<SearchShared>,
    pub(crate) decoding_waveform: Arc<AtomicBool>,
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
    let profile = setup.user_store.clone();
    let notify = player.clone();
    let mut store = match LibraryStore::open_with_profile(
        &setup.cache_dir,
        || setup.versions.recv().unwrap_or_default(),
        move || {
            read_recordings(&profile, &|message| {
                let _ = notify.send(Input::Library(message));
            })
        },
    ) {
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
    if let Some(versions) = store.take_version_changes() {
        send(LibraryMessage::Versions(versions));
    }
    if let Some(roots) = &setup.roots
        && store.roots() != roots
        && let Err(error) = store.set_roots(roots.clone())
    {
        send(LibraryMessage::Notice(format!("the library folders cannot be used: {error}")));
    }
    let mut worker = Worker {
        store,
        watcher: None,
        mounts: None,
        available: Arc::from([]),
        lyrics: None,
        setup,
        own_jobs,
        player: player.clone(),
    };
    let catalog = worker.scan_availability();
    send(LibraryMessage::Opened {
        catalog,
        scanning: worker.setup.rescan,
        moves: (!worker.store.waiting_for_profile())
            .then(|| honeyamp_library::KeyMoves { tracks: worker.store.recording_moves(), ..Default::default() }),
    });
    worker.refresh_lyrics(&send);

    if worker.setup.rescan && !worker.stopping() {
        // Install watches before walking. A root that returns during
        // another root's tag reads must trigger a follow-up scan.
        worker.start_watching(&send);
        worker.rescan(None, &send, false);
    }
    // The watcher holds a sender of `jobs`, so the channel stays open: the player ends
    // this loop with `Shutdown`.
    let mut retry_at = None;
    'jobs: loop {
        // Cover and watcher jobs must not postpone a profile retry indefinitely.
        let job = if worker.store.waiting_for_profile() {
            let at = *retry_at.get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
            if let Some(wait) = at.checked_duration_since(Instant::now()) {
                match jobs.recv_timeout(wait) {
                    Ok(job) => job,
                    Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => continue,
                }
            } else {
                retry_at = None;
                let Some(profile) = read_recordings(&worker.setup.user_store, &send) else { continue };
                worker.store.resume_rebuild(profile);
                LibraryJob::Rescan(None)
            }
        } else {
            let Ok(job) = jobs.recv() else { break };
            job
        };
        let mut pending = vec![job];
        pending.extend(jobs.try_iter());
        for job in coalesce(pending) {
            // Quitting skips whatever work is still waiting.
            if worker.stopping() {
                break 'jobs;
            }
            match job {
                LibraryJob::Shutdown => break 'jobs,
                LibraryJob::Rescan(dirs) => worker.rescan(dirs, &send, false),
                LibraryJob::SetRoots(roots) => match worker.store.set_roots(roots) {
                    Ok(()) => {
                        worker.start_watching(&send);
                        worker.rescan(None, &send, true);
                    }
                    Err(error) => send(LibraryMessage::Notice(format!("the library folders cannot be used: {error}"))),
                },
                LibraryJob::CoverColours(colours) => match worker.store.set_cover_colours(&colours) {
                    Ok(library) if worker.current_library().is_some() => {
                        send(LibraryMessage::Coloured(worker.catalog(library)))
                    }
                    Ok(_) => {}
                    Err(error) => send(LibraryMessage::Notice(format!("cover colours were not stored: {error}"))),
                },
                LibraryJob::Mounts => worker.check_availability(&send),
                LibraryJob::CheckSession { request, mut files } => {
                    files.retain(|path| {
                        request.strong_count() > 0
                            && !worker.stopping()
                            && path.metadata().is_ok_and(|info| info.is_file() && info.len() > 0)
                            && std::fs::File::open(path).is_ok()
                    });
                    if let Some(request) = request.upgrade() {
                        send(LibraryMessage::SessionFiles { request, files });
                    }
                }
                LibraryJob::Index(job) => match search::index(&worker.setup.search, job) {
                    Ok(generation) => send(LibraryMessage::Indexed { generation }),
                    Err(error) => send(LibraryMessage::Notice(format!("the search index was not built: {error}"))),
                },
                LibraryJob::UpdateLyrics(changes) => match search::update_lyrics(&worker.setup.search, changes) {
                    Ok(Some(generation)) => send(LibraryMessage::Indexed { generation }),
                    Ok(None) => {}
                    Err(error) => send(LibraryMessage::Notice(format!("the lyrics index was not updated: {error}"))),
                },
            }
        }
    }
    if let Err(error) = worker.store.flush() {
        send(LibraryMessage::Notice(format!("the library cache was not saved: {error}")));
    }
}

// The library thread reads these only for a rebuild. A locked profile must
// not block browsing, but the queue has to wait until the keys are verified.
fn read_recordings(path: &std::path::Path, send: &dyn Fn(LibraryMessage)) -> Option<RecordingProfile> {
    if !path.is_file() {
        return Some(RecordingProfile::default());
    }
    let result = crate::store::UserStore::open_with_patience(path, Duration::ZERO).and_then(|store| {
        let versions = store
            .setting(super::core::TRACK_VERSIONS)?
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_default();
        let tracks = store.saved_recordings()?;
        Ok(RecordingProfile { versions, tracks })
    });
    match result {
        Ok(profile) => Some(profile),
        Err(error) if error.is_busy() => None,
        Err(error) => {
            send(LibraryMessage::Notice(format!("could not read saved FLAC recordings: {error}")));
            Some(RecordingProfile::default())
        }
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
                out.retain(|j| !matches!(j, LibraryJob::Index(_) | LibraryJob::UpdateLyrics(_)));
                out.push(LibraryJob::Index(job));
            }
            LibraryJob::UpdateLyrics(changes) => match out.last_mut() {
                Some(LibraryJob::Index(index)) => index.preferences.extend(changes),
                Some(LibraryJob::UpdateLyrics(pending)) => pending.extend(changes),
                _ => out.push(LibraryJob::UpdateLyrics(changes)),
            },
            other => out.push(other),
        }
    }
    out
}

struct Worker {
    store: LibraryStore,
    watcher: Option<LibraryWatcher>,
    mounts: Option<MountWatcher>,
    /// Which roots could be reached when last looked at.
    available: Arc<[bool]>,
    lyrics: Option<LyricsStore>,
    setup: LibrarySetup,
    own_jobs: Sender<LibraryJob>,
    /// The player thread, for the progress of a rescan, which comes from the scanner's
    /// threads.
    player: Sender<Input>,
}

/// How often a rescan reports how far it is, and how long it runs before its first
/// report: rescans of a few folders are over long before.
const SCAN_REPORT_EVERY: Duration = Duration::from_millis(500);

/// What the progress of a rescan has reported so far.
struct ScanReports {
    started: Instant,
    last: Option<Instant>,
    /// Timing from when the tags began to be read.
    eta: Option<Eta>,
}

impl Worker {
    fn stopping(&self) -> bool {
        self.setup.stopping.load(Ordering::Acquire)
    }

    /// A snapshot can outlive a folder removed in the config. Wait for the
    /// scan before restoring its queue, probing its drives or reading lyrics.
    fn current_library(&self) -> Option<&Arc<Library>> {
        let library = self.store.library();
        let roots = self.store.roots();
        (library.roots == roots || library.roots.iter().all(|root| roots.contains(root))).then_some(library)
    }

    fn scan_availability(&mut self) -> Arc<Catalog> {
        let library = self.current_library().cloned().unwrap_or_default();
        self.available = available_roots(&library).into();
        self.catalog(library)
    }

    /// The catalog of `library` with the roots that could be reached when last looked at.
    fn catalog(&self, library: Arc<Library>) -> Arc<Catalog> {
        Arc::new(Catalog::with_available_roots(library, self.available.clone()))
    }

    /// Looks at which roots can be reached; when that changed, hands out the catalog that
    /// follows from it, and rescans the roots that came back (what changed on a drive
    /// while it was away).
    fn check_availability(&mut self, send: &dyn Fn(LibraryMessage)) {
        let Some(library) = self.current_library().cloned() else { return };
        let now = available_roots(&library);
        if *now == *self.available {
            return;
        }
        let roots = &library.roots;
        let back: Vec<PathBuf> = now
            .iter()
            .enumerate()
            .filter(|&(root, &reachable)| reachable && !self.available.get(root).copied().unwrap_or(true))
            .filter_map(|(root, _)| roots.get(root).cloned())
            .collect();
        self.available = now.into();
        send(LibraryMessage::Availability(self.catalog(library)));
        if !back.is_empty() {
            let _ = self.own_jobs.send(LibraryJob::Rescan(Some(back)));
        }
    }

    fn rescan(&mut self, dirs: Option<Vec<PathBuf>>, send: &dyn Fn(LibraryMessage), roots_changed: bool) {
        send(LibraryMessage::Scanning);
        let outcome = self.scan(dirs, roots_changed);
        self.report(&outcome, send);
        self.refresh_lyrics(send);
    }

    fn refresh_lyrics(&mut self, send: &dyn Fn(LibraryMessage)) {
        let Some(library) = self.current_library() else { return };
        // A rescan can replace the snapshot without reporting album changes.
        if self.stopping() || self.lyrics.as_ref().is_some_and(|lyrics| lyrics.is_for(library)) {
            return;
        }
        let (fresh, report) = if let Some(lyrics) = &self.lyrics {
            // Bound the total pause even for a long recording or rapid track changes.
            let mut budget = Duration::from_secs(2);
            lyrics.refresh_with(library, &self.setup.cache_dir, || {
                while !budget.is_zero() && self.setup.decoding_waveform.load(Ordering::Relaxed) && !self.stopping() {
                    let start = Instant::now();
                    std::thread::sleep(budget.min(Duration::from_millis(10)));
                    budget = budget.saturating_sub(start.elapsed());
                }
            })
        } else {
            LyricsStore::load(library, &self.setup.cache_dir)
        };
        lyrics_notes(send, &report);
        send(LibraryMessage::Lyrics(fresh.clone()));
        self.lyrics = Some(fresh);
    }

    /// Report folder changes immediately for setup. Delay automatic scans so
    /// small background updates don't flash a task in the player bar.
    fn scan(&mut self, dirs: Option<Vec<PathBuf>>, roots_changed: bool) -> ScanOutcome {
        let kind = if self.store.library().roots.is_empty() { TaskKind::Scan } else { TaskKind::Rescan };
        let options = ScanOptions::default();
        let reports = Mutex::new(ScanReports { started: Instant::now(), last: None, eta: None });
        let player = self.player.clone();
        let progress = |progress: ScanProgress| {
            let mut reports = reports.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            let interval = if roots_changed { Duration::from_millis(100) } else { SCAN_REPORT_EVERY };
            let due = reports.last.unwrap_or(reports.started) + interval;
            let reading = match progress {
                ScanProgress::Reading { done, total } => Some((done, total)),
                ScanProgress::Walking { .. } | ScanProgress::Saving => None,
            };
            // The timing of the reading starts with it, whether reported or not.
            if let (Some(_), None) = (reading, &reports.eta) {
                reports.eta = Some(Eta::new(now, None));
            }
            if now < due && !(roots_changed && (reports.last.is_none() || matches!(reading, Some((0, _))))) {
                return;
            }
            reports.last = Some(now);
            let task = match (progress, reading) {
                (_, Some((done, total))) => {
                    let fraction = if total == 0 { 1.0 } else { done as f32 / total as f32 };
                    TaskProgress {
                        kind,
                        done: done as u64,
                        total: Some(total as u64),
                        fraction: Some(fraction),
                        eta: reports.eta.as_mut().and_then(|eta| eta.update(fraction, now)),
                        network: None,
                        finished: false,
                    }
                }
                (ScanProgress::Walking { files, .. }, None) => {
                    TaskProgress { done: files as u64, ..TaskProgress::started(kind) }
                }
                (_, None) => TaskProgress { fraction: Some(1.0), ..TaskProgress::started(kind) },
            };
            let _ = player.send(Input::Library(LibraryMessage::Task(task)));
        };
        let outcome = match dirs {
            Some(dirs) => self.store.rescan_dirs(&dirs, &options, &progress),
            None => self.store.rescan(&options, &progress),
        };
        // Only a rescan that said it runs says that it is over.
        if reports.lock().unwrap_or_else(PoisonError::into_inner).last.is_some() {
            let _ = self.player.send(Input::Library(LibraryMessage::Task(TaskProgress::finished(kind))));
        }
        outcome
    }

    fn report(&mut self, outcome: &ScanOutcome, send: &dyn Fn(LibraryMessage)) {
        for error in &outcome.cache_errors {
            send(LibraryMessage::Notice(error.clone()));
        }
        if let Some(versions) = self.store.take_version_changes() {
            send(LibraryMessage::Versions(versions));
        }
        // A rescan looks at the roots anyway: what it found is what can be reached.
        let catalog = self.scan_availability();
        // Without changes the library value is the same and the player keeps what it has,
        // but still learns that the rescan is done.
        let moves = (!self.store.waiting_for_profile()).then(|| {
            let mut moves = outcome.changes.key_moves(&outcome.previous, &outcome.library);
            if outcome.previous.tracks.is_empty() {
                moves.tracks.extend(self.store.recording_moves());
            }
            moves
        });
        send(LibraryMessage::Rescanned {
            catalog,
            summary: ScanSummary::of(outcome),
            moves,
            caches: Scope::changed(outcome),
        });
    }

    fn start_watching(&mut self, send: &dyn Fn(LibraryMessage)) {
        self.watcher = None;
        if !self.setup.watch || self.store.roots().is_empty() {
            self.mounts = None;
            return;
        }
        if self.mounts.is_none() {
            let jobs = self.own_jobs.clone();
            match mounts::watch_mounts(move || {
                // The library thread may be gone at shutdown; nothing to do then.
                let _ = jobs.send(LibraryJob::Mounts);
            }) {
                Ok(watcher) => self.mounts = Some(watcher),
                Err(error) => send(LibraryMessage::Notice(format!("drives coming and going are not noticed: {error}"))),
            }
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
    fn a_mount_change_rescans_only_the_root_that_came_back() {
        let fixture = tempfile::tempdir().expect("fixture");
        let preferred = fixture.path().join("preferred");
        let fallback = fixture.path().join("fallback");
        let disconnected = fixture.path().join("disconnected");
        let roots = vec![preferred.clone(), fallback.clone()];
        for root in &roots {
            std::fs::create_dir(root).expect("create root");
        }
        let cache_dir = fixture.path().join("cache");
        let (mut store, _) = LibraryStore::open(&cache_dir).expect("store");
        store.set_roots(roots.clone()).expect("roots");
        store.rescan(&ScanOptions::default(), &|_| {});

        let (own_jobs, jobs) = mpsc::channel();
        let (send_message, messages) = mpsc::channel();
        let send = |message| send_message.send(message).expect("library message");
        let (player, _input) = mpsc::channel();
        let setup = LibrarySetup {
            versions: mpsc::channel().1,
            user_store: PathBuf::new(),
            cache_dir,
            roots: Some(roots),
            rescan: false,
            watch: false,
            search: Arc::new(SearchShared::new(Some(1)).expect("search")),
            decoding_waveform: Arc::new(AtomicBool::new(false)),
            stopping: Arc::new(AtomicBool::new(false)),
        };
        let available = available_roots(store.library()).into();
        let mut worker =
            Worker { store, watcher: None, mounts: None, available, lyrics: None, setup, own_jobs, player };

        worker.check_availability(&send);
        assert!(matches!(messages.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(matches!(jobs.try_recv(), Err(mpsc::TryRecvError::Empty)));

        std::fs::rename(&preferred, &disconnected).expect("remove preferred root");
        worker.check_availability(&send);
        assert!(matches!(messages.try_recv(), Ok(LibraryMessage::Availability(catalog))
            if catalog.available_roots() == [false, true]));
        assert!(matches!(jobs.try_recv(), Err(mpsc::TryRecvError::Empty)));

        std::fs::rename(&disconnected, &preferred).expect("return preferred root");
        worker.check_availability(&send);
        assert!(matches!(messages.try_recv(), Ok(LibraryMessage::Availability(catalog))
            if catalog.available_roots() == [true, true]));
        assert!(matches!(jobs.try_recv(), Ok(LibraryJob::Rescan(Some(dirs))) if dirs == [preferred]));
        assert!(matches!(jobs.try_recv(), Err(mpsc::TryRecvError::Empty)));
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

    #[test]
    fn scan_summary_names_every_failed_audio_file_once() {
        let music = tempfile::tempdir().expect("music");
        let cache = tempfile::tempdir().expect("cache");
        let (mut store, _) = LibraryStore::open(cache.path()).expect("store");
        store.set_roots(vec![music.path().into()]).expect("roots");
        let count = PROBLEMS_NAMED + 2;
        let extensions = ["ogg", "caf", "m4a", "opus"];
        let path = |i| music.path().join(format!("{i}.{}", extensions[i % extensions.len()]));
        for i in 0..count {
            std::fs::write(path(i), b"not an audio file").expect("write fixture");
        }
        let mut outcome = store.rescan(&ScanOptions::default(), &|_| {});
        assert_eq!(outcome.problems.len(), count);

        // A metadata failure for a file with a previously cached decoding error.
        for i in (0..extensions.len()).rev() {
            outcome.problems.insert(
                0,
                honeyamp_library::Problem {
                    path: path(i),
                    kind: ProblemKind::UnreadableEntry("metadata error".into()),
                },
            );
        }
        let summary = ScanSummary::of(&outcome);
        assert_eq!(summary.problems, count);
        let lines = summary.problem_lines();
        assert_eq!(lines.len(), count);
        for (i, line) in lines.iter().take(extensions.len()).enumerate() {
            assert_eq!(line, &format!("{}: cannot read the file's attributes: metadata error", path(i).display()));
        }
        for i in extensions.len()..count {
            let prefix = format!("{}: not a readable ", path(i).display());
            assert!(lines.iter().any(|line| line.starts_with(&prefix)), "{prefix}");
        }
    }
}
