//! Building the caches of the whole library ahead of time (`cache-build`): the waveform of
//! every track, which is otherwise computed when the track first plays, and the images
//! and colour of every cover, otherwise made when the cover first shows.
//!
//! The build runs on threads below the interface
//! ([`cache_builder`](honeyamp_library::priority::cache_builder)), so that the music, the
//! interface and covers on screen always come first: at full power (mains power, no saver
//! mode) on half of the cores, 2 to 6, at a priority just below the interface; otherwise
//! on one or two threads of the lowest priority. A build that runs follows a change of
//! the power ([`Request::FullPower`]). It skips what is cached
//! and valid already, so a build that was stopped (or a library that grew) goes on where
//! the last one ended. Covers come first, as the grid shows them, after one waveform for
//! each builder: the time left is worked out from how fast each kind of work goes.
//!
//! [`estimate`] works out beforehand what is missing, how much room it takes and about
//! how long it takes: it times the first missing waveform and cover for real (they stay
//! in the cache) and scales by what is left.

use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use honeyamp_i18n::tr;
use honeyamp_library::covers::{CoverCache, CoverSource, Variant};
use honeyamp_library::{AlbumId, CoverKey, Rgb};

use crate::catalog::Catalog;
use crate::command::CacheBuildAction;
use crate::net::{Gate, NetworkSwitch};
use crate::task::{self, Eta, TaskKind, TaskProgress};

use super::{Input, Publish, Request, Update, waveform};

pub(super) mod automatic;
mod network;
pub(super) mod retry;

/// How many threads build: on mains power (`fast`) half of the cores, at least 2 and at
/// most 6; otherwise a quarter of them, 1 or 2. Never most of the processor.
fn workers(fast: bool) -> usize {
    let cores = thread::available_parallelism().map_or(2, std::num::NonZero::get);
    if fast { (cores / 2).clamp(2, 6) } else { (cores / 4).clamp(1, 2) }
}

/// How long a builder that is not needed in the gentle mode waits before it looks again.
const IDLE_BUILDER_NAP: Duration = Duration::from_millis(500);

/// What a cover weighs against a waveform, in seconds of audio: about what decoding that
/// much audio takes while one cover is made.
const COVER_WEIGHT_SECONDS: f64 = 8.0;
/// The room the images of a cover take when none was measured.
const COVER_BYTES_GUESS: u64 = 220_000;
/// How many seconds of audio a second of decoding gets through when it was not measured.
const SPEED_GUESS: f64 = 60.0;
/// How often a build reports its progress.
const REPORT_EVERY: Duration = Duration::from_millis(500);
/// How often the colours measured meanwhile go to the library.
const COLOURS_EVERY: Duration = Duration::from_secs(5);
/// The most missing waveforms tried for timing before giving up on measuring.
const PROBES: usize = 3;
/// How much of a builder's speed each builder adds when several run at once.
const SCALING: f64 = 0.85;

/// What building the caches would take.
#[derive(Clone, Debug, PartialEq)]
pub struct CacheEstimate {
    /// Whether an automatic build is waiting for the battery to start charging.
    pub waiting_for_power: bool,
    /// Tracks in the library (the copies that play).
    pub tracks: usize,
    /// Tracks whose waveform is not cached.
    pub tracks_missing: usize,
    /// Covers in the library.
    pub covers: usize,
    /// Covers whose images or colour are not cached.
    pub covers_missing: usize,
    /// About how much room the missing caches take, in bytes.
    pub bytes: u64,
    /// About how long building them takes.
    pub time: Duration,
    /// Artists to look up with the network on; none while artist pictures are off.
    pub pictures_missing: usize,
    /// Tracks to look up with the network on.
    pub lyrics_missing: usize,
    /// The cache folder they go to.
    pub dir: PathBuf,
}

fn counted(n: usize, id: &str) -> String {
    honeyamp_i18n::format(id, &[("count", n.into()), ("text", task::count(n as u64).into())])
}

fn combined(first: &str, second: &str) -> String {
    format!("{first} {} {second}", tr("card-and"))
}

impl CacheEstimate {
    /// Counts for the completion notice and terminal output.
    pub fn totals(&self) -> String {
        combined(&counted(self.tracks, "card-track-count"), &counted(self.covers, "card-cover-count"))
    }

    /// Whether everything is cached already.
    pub fn is_complete(&self) -> bool {
        self.tracks_missing == 0 && self.covers_missing == 0 && self.pictures_missing == 0 && self.lyrics_missing == 0
    }

    /// What will be looked up alongside the local build.
    pub fn network_summary(&self) -> Option<String> {
        let (pictures, lyrics) = (self.pictures_missing, self.lyrics_missing);
        (pictures + lyrics > 0).then(|| {
            let looked_up = [
                (pictures > 0).then(|| counted(pictures, "card-picture-lookup")),
                (lyrics > 0).then(|| counted(lyrics, "card-lyrics-lookup")),
            ];
            let lookups = looked_up.into_iter().flatten().collect::<Vec<_>>().join(", ");
            let time = task::rough_duration(network::estimate_time(pictures, lyrics));
            honeyamp_i18n::format("card-network-summary", &[("lookups", lookups.into()), ("time", time.into())])
        })
    }

    /// What is missing, in a few words: `9,120 waveforms and 40 covers`.
    pub fn missing(&self) -> String {
        let tracks = (self.tracks_missing > 0).then(|| counted(self.tracks_missing, "card-wave-count"));
        let covers = (self.covers_missing > 0).then(|| counted(self.covers_missing, "card-cover-count"));
        match (tracks, covers) {
            (Some(tracks), Some(covers)) => combined(&tracks, &covers),
            (Some(one), None) | (None, Some(one)) => one,
            (None, None) => tr("card-nothing").to_string(),
        }
    }

    /// The estimate for a terminal.
    pub fn describe(&self) -> String {
        if self.tracks == 0 && self.covers == 0 {
            return "There is no music in the library to build caches for.".to_string();
        }
        if self.is_complete() {
            return format!("Cache complete · {} in {}.", self.totals(), crate::paths::display(&self.dir));
        }
        let local = if self.tracks_missing + self.covers_missing == 0 {
            "All waveforms and covers are cached.".to_string()
        } else {
            format!(
                "Missing {}.\nLocal estimate · {} in {} · {}",
                self.missing(),
                task::size(self.bytes),
                crate::paths::display(&self.dir),
                task::rough_duration(self.time)
            )
        };
        let local = if self.waiting_for_power { format!("{}\n{local}", tr("cache-waiting-for-power")) } else { local };
        match self.network_summary() {
            Some(network) => format!(
                "{local}\n{network}\nLookups run alongside local work. To skip them, run `honeyamp cmd network off` first.\nThis setting persists until you run `honeyamp cmd network on`."
            ),
            None => local,
        }
    }
}

/// What a build did, for the player to tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BuildReport {
    pub(crate) waveforms: usize,
    pub(crate) covers: usize,
    pub(crate) failed: usize,
    online: network::Report,
    network_stopped: bool,
    pub(crate) elapsed: Duration,
    /// The share done when it was stopped; `None` when it ran to its end.
    pub(crate) stopped_at: Option<f32>,
    /// Whether there was nothing to build.
    nothing: Option<CacheBuildAction>,
}

impl BuildReport {
    pub(super) fn automatic_notice(&self) -> Option<String> {
        if self.stopped_at.is_some() || self.network_stopped {
            return None;
        }
        let source = match (self.online.failed_lyrics > 0, self.online.failed_pictures > 0) {
            (true, false) => tr("card-lyrics").to_string(),
            (false, true) => tr("settings-artist-pictures").to_string(),
            (true, true) => format!("{} / {}", tr("card-lyrics"), tr("settings-artist-pictures")),
            (false, false) => return None,
        };
        Some(format!("{source} · {}", self.lookup_failure()))
    }

    fn lookup_failure(&self) -> String {
        let failures = self.online.failed_pictures + self.online.failed_lyrics;
        honeyamp_i18n::format("card-lookup-error", &[("items", counted(failures, "card-failed-count").into())])
    }

    /// What to tell the listener.
    pub(crate) fn message(&self) -> String {
        if let Some(fraction) = self.stopped_at {
            let percent = (fraction.clamp(0.0, 1.0) * 100.0).floor();
            return honeyamp_i18n::format("card-cache-paused", &[("percent", percent.into())]);
        }
        if let Some(action) = self.nothing {
            return match action {
                CacheBuildAction::Pictures => tr("card-no-artists"),
                CacheBuildAction::Lyrics => tr("card-no-text"),
                _ => tr("card-already"),
            }
            .into();
        }
        let mut made = Vec::new();
        if self.waveforms > 0 {
            made.push(counted(self.waveforms, "card-wave-count"));
        }
        if self.covers > 0 {
            made.push(counted(self.covers, "card-cover-count"));
        }
        if self.online.pictures > 0 {
            made.push(counted(self.online.pictures, "card-picture-count"));
        }
        if self.online.lyrics > 0 {
            made.push(counted(self.online.lyrics, "card-synced-count"));
        }
        let made =
            if made.is_empty() { tr("card-no-new").to_string() } else { made.join(&format!(" {} ", tr("card-and"))) };
        let failed = if self.failed == 0 { String::new() } else { counted(self.failed, "card-file-failed") };
        let mut message = honeyamp_i18n::format(
            "card-cache-done",
            &[("made", made.into()), ("time", task::rough_duration(self.elapsed).into()), ("failed", failed.into())],
        );
        if self.online.failed_pictures + self.online.failed_lyrics > 0 {
            message.push_str(" · ");
            message.push_str(&self.lookup_failure());
        }
        if self.network_stopped {
            message.push_str(" · ");
            message.push_str(tr("card-network-disabled"));
        }
        message
    }
}

/// Where the caches are and how the build reports.
#[derive(Clone)]
pub(crate) struct CacheSetup {
    pub(crate) automatic: Option<Arc<automatic::Plan>>,
    pub(crate) decoding_waveform: Arc<AtomicBool>,
    pub(crate) fetching_lyrics: Arc<AtomicBool>,
    pub(crate) catalog: Arc<Catalog>,
    pub(crate) cache_dir: PathBuf,
    pub(crate) waveform_dir: PathBuf,
    pub(crate) buckets: usize,
    pub(crate) covers: CoverCache,
    pub(crate) input: Sender<Input>,
    pub(crate) publish: Publish,
    /// Whether the machine runs at full power (mains power, no saver mode): the build
    /// then uses more builders at a higher priority. Followed while it runs.
    pub(crate) fast: Arc<AtomicBool>,
    pub(crate) gate: Option<Gate>,
    /// Whether artist pictures are looked up: the `artist-pictures` setting, followed
    /// while the build runs.
    pub(crate) artist_pictures: NetworkSwitch,
}

impl CacheSetup {
    fn albums(&self) -> Cow<'_, [AlbumId]> {
        match &self.automatic {
            Some(plan) => Cow::Owned(plan.albums(&self.catalog)),
            None => Cow::Borrowed(self.catalog.albums()),
        }
    }
}

/// A track whose waveform is missing.
#[derive(Clone, Debug)]
struct TrackJob {
    path: PathBuf,
    seconds: f64,
}

impl TrackJob {
    /// Its length in whole milliseconds.
    fn millis(&self) -> u64 {
        (self.seconds * 1000.0) as u64
    }
}

/// A cover whose images or colour are missing.
#[derive(Clone, Debug)]
struct CoverJob {
    source: CoverSource,
    need_colour: bool,
}

/// What is in the library and what of it is missing from the caches.
#[derive(Default)]
struct Survey {
    tracks: usize,
    covers: usize,
    missing_tracks: Vec<TrackJob>,
    missing_covers: Vec<CoverJob>,
}

impl Survey {
    /// Looks at every track and cover of the copies that play; `None` when cancelled.
    fn take(setup: &CacheSetup, cancel: &AtomicBool) -> Option<Survey> {
        let library = setup.catalog.library();
        let mut survey = Survey::default();
        let mut seen: HashSet<CoverKey> = HashSet::new();
        for (at, &album_id) in setup.albums().iter().enumerate() {
            if at % 64 == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            let Some(album) = library.album(album_id) else { continue };
            if let Some(source) = CoverSource::of_album(library, album_id)
                && seen.insert(source.key)
            {
                survey.covers += 1;
                let need_colour = album.cover.as_ref().is_some_and(|cover| cover.colour.is_none());
                let cached = [Variant::Small, Variant::Large, Variant::Backdrop]
                    .iter()
                    .all(|&variant| setup.covers.has_cached(source.key, variant));
                if !cached || need_colour {
                    survey.missing_covers.push(CoverJob { source, need_colour });
                }
            }
            for id in album.track_ids() {
                let (Some(track), Some(path)) = (library.track(id), library.track_path(id)) else { continue };
                survey.tracks += 1;
                if !waveform::is_cached(&setup.waveform_dir, &path, setup.buckets) {
                    survey.missing_tracks.push(TrackJob { path, seconds: f64::from(track.duration_ms) / 1000.0 });
                }
            }
        }
        Some(survey)
    }

    fn seconds(&self) -> f64 {
        self.missing_tracks.iter().map(|job| job.seconds).sum()
    }

    /// All the work in seconds of audio, a cover counted as [`COVER_WEIGHT_SECONDS`].
    fn work(&self) -> f64 {
        self.seconds() + self.missing_covers.len() as f64 * COVER_WEIGHT_SECONDS
    }
}

/// Makes the images of a cover (and its colour, if asked): the colour when one was
/// measured, `Err` when the cover cannot be made.
fn build_cover(covers: &CoverCache, job: &CoverJob) -> Result<Option<Rgb>, ()> {
    covers.prepare(&job.source, job.need_colour).map(|prepared| prepared.colour).map_err(|_| ())
}

/// The room the cached images of a cover take.
fn cover_bytes(covers: &CoverCache, key: CoverKey) -> u64 {
    [Variant::Small, Variant::Large, Variant::Backdrop]
        .iter()
        .filter_map(|&variant| std::fs::metadata(covers.cached_path(key, variant)).ok())
        .map(|metadata| metadata.len())
        .sum()
}

/// Every request must release the waiting windows and command-line clients,
/// even if a decoder panics while probing a file.
pub(super) fn estimate_update(probe: impl FnOnce() -> CacheEstimate) -> Update {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(probe))
        .map(Arc::new)
        .map_err(|_| tr("card-estimate-error").to_string());
    Update::CacheEstimate(result)
}

/// Works out what building the caches would take, timing the first missing waveform and
/// cover (which then stay built). Runs for a second or so: call it on a thread of its
/// own.
pub(crate) fn estimate(setup: &CacheSetup, waiting_for_power: bool) -> CacheEstimate {
    let fast = setup.fast.load(Ordering::Relaxed);
    honeyamp_library::priority::cache_builder(fast);
    let never = AtomicBool::new(false);
    let gate = setup.gate.as_ref().map(|gate| gate.for_build(Arc::default()));
    let (pictures_missing, lyrics_missing) =
        network::Jobs::survey(setup, gate.as_ref(), CacheBuildAction::Start).counts();
    let survey = Survey::take(setup, &never).unwrap_or_default();
    // How fast waveforms come, in seconds of audio a second.
    let mut speed = None;
    for job in survey.missing_tracks.iter().take(PROBES) {
        let started = Instant::now();
        if let Some(peak) = waveform::cache_one(&setup.waveform_dir, &job.path, setup.buckets, &never) {
            let _ = setup.input.send(Input::Peak(job.path.clone(), peak));
            let took = started.elapsed().as_secs_f64();
            if job.seconds > 0.0 && took > 0.0 {
                speed = Some(job.seconds / took);
            }
            break;
        }
    }
    let speed = speed.unwrap_or(SPEED_GUESS);
    // How long a cover takes and how much room it needs.
    let (mut cover_seconds, mut cover_room) = (COVER_WEIGHT_SECONDS / speed, COVER_BYTES_GUESS);
    if let Some(job) = survey.missing_covers.iter().find(|job| !setup.covers.has_cached(job.source.key, Variant::Large))
    {
        let started = Instant::now();
        if build_cover(&setup.covers, job).is_ok() {
            cover_seconds = started.elapsed().as_secs_f64();
            cover_room = cover_bytes(&setup.covers, job.source.key).max(1);
        }
    }
    let covers_without_images =
        survey.missing_covers.iter().filter(|job| !setup.covers.has_cached(job.source.key, Variant::Large)).count();
    // Builders share the disk and the memory bus: they do not scale perfectly.
    let threads = workers(fast) as f64;
    let seconds = (survey.seconds() / speed + survey.missing_covers.len() as f64 * cover_seconds) / (threads * SCALING);
    let bytes = survey.missing_tracks.len() as u64 * waveform::cache_file_len(setup.buckets)
        + covers_without_images as u64 * cover_room;
    CacheEstimate {
        waiting_for_power,
        tracks: survey.tracks,
        tracks_missing: survey.missing_tracks.len(),
        covers: survey.covers,
        covers_missing: survey.missing_covers.len(),
        bytes,
        time: Duration::from_secs_f64(seconds.max(0.0)),
        pictures_missing,
        lyrics_missing,
        dir: setup.cache_dir.clone(),
    }
}

/// A piece of work for a builder thread.
enum Job {
    Cover(CoverJob),
    Track(TrackJob),
}

/// What the builder threads share.
struct Shared {
    jobs: Mutex<VecDeque<Job>>,
    cancel: Arc<AtomicBool>,
    /// Items done, and the work done in milliseconds of audio.
    done: AtomicUsize,
    work_done_ms: AtomicU64,
    waveforms: AtomicUsize,
    covers: AtomicUsize,
    failed: AtomicUsize,
    colours: Mutex<Vec<(CoverKey, Rgb)>>,
    /// What is left: covers, and milliseconds of audio.
    covers_left: AtomicUsize,
    audio_left_ms: AtomicU64,
    /// How long the builders took for the covers they made, and for the waveforms they
    /// computed with how much audio: the speed the time left is worked out from.
    cover_ns: AtomicU64,
    covers_timed: AtomicUsize,
    track_ns: AtomicU64,
    audio_timed_ms: AtomicU64,
}

impl Shared {
    fn new(jobs: VecDeque<Job>, cancel: Arc<AtomicBool>, covers_left: usize, audio_left_ms: u64) -> Shared {
        Shared {
            jobs: Mutex::new(jobs),
            cancel,
            done: AtomicUsize::new(0),
            work_done_ms: AtomicU64::new(0),
            waveforms: AtomicUsize::new(0),
            covers: AtomicUsize::new(0),
            failed: AtomicUsize::new(0),
            colours: Mutex::new(Vec::new()),
            covers_left: AtomicUsize::new(covers_left),
            audio_left_ms: AtomicU64::new(audio_left_ms),
            cover_ns: AtomicU64::new(0),
            covers_timed: AtomicUsize::new(0),
            track_ns: AtomicU64::new(0),
            audio_timed_ms: AtomicU64::new(0),
        }
    }

    /// About how long the rest takes with `workers` builders, from how fast covers and
    /// waveforms went so far; `None` until both speeds that the rest needs are known.
    fn time_left(&self, workers: usize) -> Option<Duration> {
        let covers_left = self.covers_left.load(Ordering::Relaxed) as f64;
        let audio_left = self.audio_left_ms.load(Ordering::Relaxed) as f64 / 1000.0;
        let covers_timed = self.covers_timed.load(Ordering::Relaxed);
        let cover_seconds = match covers_timed {
            _ if covers_left == 0.0 => 0.0,
            0 => return None,
            timed => self.cover_ns.load(Ordering::Relaxed) as f64 / 1e9 / timed as f64,
        };
        let audio_timed = self.audio_timed_ms.load(Ordering::Relaxed) as f64 / 1000.0;
        let track_seconds = self.track_ns.load(Ordering::Relaxed) as f64 / 1e9;
        let decoding = match audio_timed {
            _ if audio_left == 0.0 => 0.0,
            timed if timed > 0.0 && track_seconds > 0.0 => audio_left * track_seconds / timed,
            _ => return None,
        };
        Some(Duration::from_secs_f64((covers_left * cover_seconds + decoding) / workers.max(1) as f64))
    }
}

/// A build running in the background. Dropping it stops the build and waits for it.
pub(crate) struct CacheBuild {
    pub(crate) automatic: Option<Arc<automatic::Plan>>,
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl CacheBuild {
    /// Starts building; the progress goes out as [`Update::Task`], and the end as
    /// [`Input::CacheBuilt`] to the player.
    pub(crate) fn start(setup: CacheSetup, action: CacheBuildAction) -> std::io::Result<CacheBuild> {
        let automatic = setup.automatic.clone();
        let cancel = automatic.as_ref().map_or_else(Arc::default, |plan| plan.stop.clone());
        let stop = cancel.clone();
        let stop_network = automatic.as_ref().map_or_else(|| stop.clone(), |plan| plan.stop_network.clone());
        let gate = setup
            .gate
            .as_ref()
            .filter(|_| automatic.as_ref().is_none_or(|plan| plan.pictures() || plan.lyrics()))
            .map(|gate| gate.for_build(stop_network))
            .filter(Gate::is_on);
        let thread =
            thread::Builder::new().name("ha-cache-build".into()).spawn(move || run(&setup, &stop, gate, action))?;
        Ok(CacheBuild { automatic, cancel, thread: Some(thread) })
    }

    /// Asks the build to stop; it reports when it has.
    pub(crate) fn stop(&self) {
        if let Some(plan) = &self.automatic {
            plan.cancel();
        } else {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for CacheBuild {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Give the first successful worker slot zero. In power-saving mode it may
/// be the only slot allowed to take work.
fn start_workers<T>(count: usize, mut spawn: impl FnMut(usize) -> std::io::Result<T>) -> Vec<T> {
    let mut started = Vec::new();
    for _ in 0..count {
        if let Ok(worker) = spawn(started.len()) {
            started.push(worker);
        }
    }
    started
}

/// If a worker unwinds, wake any parked peers and report a stopped build
/// instead of waiting indefinitely for a missing slot.
fn guard_worker(cancel: &AtomicBool, work: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
        cancel.store(true, Ordering::Relaxed);
    }
}

/// The build's own thread: surveys, hands the work to the builders and reports.
fn run(setup: &CacheSetup, cancel: &Arc<AtomicBool>, gate: Option<Gate>, action: CacheBuildAction) {
    let started = Instant::now();
    let publish = |progress: TaskProgress| (setup.publish)(Update::Task(progress));
    // Keep an empty or battery-deferred automatic pass out of the player bar.
    let manual = setup.automatic.is_none();
    if manual {
        publish(TaskProgress::started(TaskKind::CacheBuild));
    }
    let finish = |report: BuildReport, visible: bool| {
        if visible {
            publish(TaskProgress::finished(TaskKind::CacheBuild));
        }
        let _ = setup.input.send(Input::CacheBuilt(report));
    };
    let survey = if action == CacheBuildAction::Start { Survey::take(setup, cancel) } else { Some(Survey::default()) };
    let Some(survey) = survey else {
        finish(BuildReport { elapsed: started.elapsed(), stopped_at: Some(0.0), ..BuildReport::default() }, manual);
        return;
    };
    let total = survey.missing_covers.len() + survey.missing_tracks.len();
    let network_jobs = network::Jobs::survey(setup, gate.as_ref(), action);
    let network_interrupted = gate.as_ref().is_some_and(|gate| !gate.is_on());
    let (pictures, lyrics) = network_jobs.counts();
    let missing = total + pictures + lyrics;
    if let Some(plan) = &setup.automatic {
        plan.surveyed(missing);
    }
    if missing == 0 || cancel.load(Ordering::Acquire) {
        finish(
            BuildReport {
                elapsed: started.elapsed(),
                stopped_at: cancel.load(Ordering::Relaxed).then_some(0.0),
                network_stopped: network_interrupted,
                nothing: (!network_interrupted).then_some(action),
                ..BuildReport::default()
            },
            manual,
        );
        return;
    }
    if !manual {
        publish(TaskProgress::started(TaskKind::CacheBuild));
    }
    let work_ms = (survey.work() * 1000.0).max(1.0);
    // As many builders as full power allows; those beyond what the power of the moment
    // allows wait.
    let threads = workers(true);
    let active = || workers(setup.fast.load(Ordering::Relaxed));
    let covers_left = survey.missing_covers.len();
    let audio_left_ms = survey.missing_tracks.iter().map(TrackJob::millis).sum();
    // A track for each builder first, so that the speed of both kinds of work is known
    // early; then the covers, which the grid shows; then the other tracks.
    let mut tracks = survey.missing_tracks.into_iter();
    let jobs: VecDeque<Job> = tracks
        .by_ref()
        .take(active())
        .map(Job::Track)
        .collect::<Vec<_>>()
        .into_iter()
        .chain(survey.missing_covers.into_iter().map(Job::Cover))
        .chain(tracks.map(Job::Track))
        .collect();
    let shared = Arc::new(Shared::new(jobs, cancel.clone(), covers_left, audio_left_ms));
    let online = network_jobs.start(setup, gate);
    let builders = start_workers(threads.min(total), |number| {
        let shared = shared.clone();
        let setup = setup.clone();
        thread::Builder::new().name(format!("ha-cache-{number}")).spawn(move || {
            guard_worker(&shared.cancel, || build(&setup, &shared, number));
        })
    });
    if builders.is_empty() && total > 0 {
        // The coordinator already has a thread. Keep cancellation working even
        // when the OS cannot provide another one.
        guard_worker(cancel, || build(setup, &shared, 0));
    }
    // The share done: from the time it took and the time left once the speeds are
    // known, by the work's weight in seconds of audio before.
    let fraction = |shared: &Shared, now: Instant| {
        if shared.done.load(Ordering::Relaxed) == total {
            return 1.0;
        }
        let by_weight = (shared.work_done_ms.load(Ordering::Relaxed) as f64 / work_ms).min(1.0);
        let elapsed = now.duration_since(started).as_secs_f64();
        let by_time = shared.time_left(active()).map(|left| elapsed / (elapsed + left.as_secs_f64()).max(1e-9));
        by_time.unwrap_or(by_weight) as f32
    };
    let mut eta = Eta::new(started, None);
    let mut colours_sent = Instant::now();
    let progress = |local: f32, ignore_stopped: bool| {
        let Some(online) = online.progress().filter(|online| !ignore_stopped || !online.stopped) else { return local };
        let network =
            (online.pictures_done + online.lyrics_done) as f32 / (online.pictures_total + online.lyrics_total) as f32;
        local.min(network)
    };
    while builders.iter().any(|builder| !builder.is_finished()) || online.running() {
        if cancel.load(Ordering::Relaxed)
            && let Some(plan) = &setup.automatic
        {
            plan.cancel();
        }
        let now = Instant::now();
        let done_fraction = fraction(&shared, now);
        let known = shared.time_left(active()).is_some();
        publish(TaskProgress {
            kind: TaskKind::CacheBuild,
            done: shared.done.load(Ordering::Relaxed) as u64,
            total: (total > 0).then_some(total as u64),
            fraction: Some(progress(done_fraction, true)),
            // Smoothed, and only once the speeds are measured.
            eta: eta.update(done_fraction, now).filter(|_| known),
            network: online.progress(),
            finished: false,
        });
        if now.duration_since(colours_sent) >= COLOURS_EVERY {
            colours_sent = now;
            send_colours(setup, &shared);
        }
        thread::sleep(REPORT_EVERY);
    }
    for builder in builders {
        let _ = builder.join();
    }
    send_colours(setup, &shared);
    let done_fraction = progress(fraction(&shared, Instant::now()), false);
    let stopped =
        cancel.load(Ordering::Relaxed) && (shared.done.load(Ordering::Relaxed) < total || done_fraction < 1.0);
    let network_stopped = !stopped && (network_interrupted || online.progress().is_some_and(|online| online.stopped));
    let online = online.finish();
    finish(
        BuildReport {
            waveforms: shared.waveforms.load(Ordering::Relaxed),
            covers: shared.covers.load(Ordering::Relaxed),
            failed: shared.failed.load(Ordering::Relaxed),
            online,
            network_stopped,
            elapsed: started.elapsed(),
            stopped_at: stopped.then_some(done_fraction),
            nothing: None,
        },
        true,
    );
}

/// Hands the colours measured so far to the library, which keeps them.
fn send_colours(setup: &CacheSetup, shared: &Shared) {
    let colours = std::mem::take(&mut *shared.colours.lock().unwrap_or_else(PoisonError::into_inner));
    if !colours.is_empty() {
        let _ = setup.input.send(Input::Request(Request::CoverColours(colours)));
    }
}

/// A builder thread, the `number`th: takes work until there is none or the build stops.
/// Its priority follows the power; a builder beyond what the power allows waits.
fn build(setup: &CacheSetup, shared: &Shared, number: usize) {
    let mut priority = None;
    loop {
        if shared.cancel.load(Ordering::Relaxed) {
            return;
        }
        if setup.decoding_waveform.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let fast = setup.fast.load(Ordering::Relaxed);
        if number >= workers(fast) {
            if shared.jobs.lock().unwrap_or_else(PoisonError::into_inner).is_empty() {
                return;
            }
            thread::sleep(IDLE_BUILDER_NAP);
            continue;
        }
        if priority != Some(fast) {
            priority = Some(fast);
            honeyamp_library::priority::cache_builder(fast);
        }
        let Some(job) = shared.jobs.lock().unwrap_or_else(PoisonError::into_inner).pop_front() else { return };
        let started = Instant::now();
        let nanos = |started: Instant| u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        let weight = match &job {
            Job::Cover(job) => {
                let made = build_cover(&setup.covers, job);
                shared.cover_ns.fetch_add(nanos(started), Ordering::Relaxed);
                shared.covers_timed.fetch_add(1, Ordering::Relaxed);
                shared.covers_left.fetch_sub(1, Ordering::Relaxed);
                match made {
                    Ok(colour) => {
                        shared.covers.fetch_add(1, Ordering::Relaxed);
                        if let (true, Some(colour)) = (job.need_colour, colour) {
                            let mut colours = shared.colours.lock().unwrap_or_else(PoisonError::into_inner);
                            colours.push((job.source.key, colour));
                        }
                    }
                    Err(()) => {
                        shared.failed.fetch_add(1, Ordering::Relaxed);
                    }
                }
                COVER_WEIGHT_SECONDS
            }
            Job::Track(job) => {
                if !waveform::is_cached(&setup.waveform_dir, &job.path, setup.buckets) {
                    match waveform::cache_one(&setup.waveform_dir, &job.path, setup.buckets, &shared.cancel) {
                        Some(peak) => {
                            shared.track_ns.fetch_add(nanos(started), Ordering::Relaxed);
                            shared.audio_timed_ms.fetch_add(job.millis(), Ordering::Relaxed);
                            shared.waveforms.fetch_add(1, Ordering::Relaxed);
                            let _ = setup.input.send(Input::Peak(job.path.clone(), peak));
                        }
                        // Stopped in the middle: the track is still to do.
                        None if shared.cancel.load(Ordering::Relaxed) => return,
                        None => {
                            shared.failed.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                // The total was summed from the same values: it never goes below zero.
                shared.audio_left_ms.fetch_sub(job.millis(), Ordering::Relaxed);
                job.seconds
            }
        };
        shared.done.fetch_add(1, Ordering::Relaxed);
        shared.work_done_ms.fetch_add((weight * 1000.0) as u64, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_threads_do_not_leave_holes_in_power_saving_slots() {
        let mut attempts = [false, true, false, true].into_iter();
        let slots = start_workers(4, |slot| {
            if attempts.next() == Some(true) { Ok(slot) } else { Err(std::io::ErrorKind::WouldBlock.into()) }
        });
        assert_eq!(slots, [0, 1]);
        let cancel = AtomicBool::new(false);
        guard_worker(&cancel, || panic!("worker failed"));
        assert!(cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn a_failed_probe_still_answers_the_estimate_request() {
        let update = estimate_update(|| panic!("probe failed"));
        assert!(matches!(update, Update::CacheEstimate(Err(_))));
    }

    #[test]
    fn the_time_left_comes_from_the_speed_of_each_kind_of_work() {
        // 10 covers and 1000 s of audio left.
        let shared = Shared::new(VecDeque::new(), Arc::default(), 10, 1_000_000);
        assert_eq!(shared.time_left(2), None, "nothing timed yet");
        // A waveform of 100 s in 1 s: a hundred times as fast as it plays.
        shared.track_ns.store(1_000_000_000, Ordering::Relaxed);
        shared.audio_timed_ms.store(100_000, Ordering::Relaxed);
        assert_eq!(shared.time_left(2), None, "covers are left, and none was timed");
        // Two covers in a second: half a second each.
        shared.cover_ns.store(1_000_000_000, Ordering::Relaxed);
        shared.covers_timed.store(2, Ordering::Relaxed);
        // (10 × 0.5 s + 1000 s / 100) / 2 builders.
        assert_eq!(shared.time_left(2), Some(Duration::from_secs_f64(7.5)));
        // The covers done, the covers need no speed.
        let tracks_only = Shared::new(VecDeque::new(), Arc::default(), 0, 1_000_000);
        tracks_only.track_ns.store(1_000_000_000, Ordering::Relaxed);
        tracks_only.audio_timed_ms.store(100_000, Ordering::Relaxed);
        assert_eq!(tracks_only.time_left(1), Some(Duration::from_secs(10)));
    }

    #[test]
    fn the_report_says_what_was_made() {
        let report = BuildReport {
            waveforms: 9_120,
            covers: 40,
            failed: 2,
            elapsed: Duration::from_secs(25 * 60),
            stopped_at: None,
            ..BuildReport::default()
        };
        assert_eq!(
            report.message(),
            "caches built: 9,120 waveforms and 40 covers in 25 min; 2 files could not be read"
        );
        let single = BuildReport {
            waveforms: 1,
            online: network::Report { lyrics: 1, failed_pictures: 1, ..Default::default() },
            elapsed: report.elapsed,
            ..Default::default()
        };
        assert_eq!(report.automatic_notice(), None);
        assert_eq!(single.automatic_notice().unwrap(), "Artist photos · 1 online lookup failed");
        let mut both = single.clone();
        both.online.failed_lyrics = 2;
        assert_eq!(both.automatic_notice().unwrap(), "Lyrics / Artist photos · 3 online lookups failed");
        both.network_stopped = true;
        assert_eq!(both.automatic_notice(), None);
        assert_eq!(
            single.message(),
            "caches built: 1 waveform and synced lyrics for 1 track in 25 min · 1 online lookup failed"
        );
        let stopped = BuildReport { stopped_at: Some(0.426), ..report.clone() };
        assert_eq!(stopped.message(), "the cache build stopped at 42%; cache-build goes on from there");
        let nothing = BuildReport { nothing: Some(CacheBuildAction::Start), ..report };
        assert_eq!(nothing.message(), "every cache is built already");
    }
}
