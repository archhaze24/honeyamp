//! Network work for a cache build. Each service runs independently of the local
//! builders, using the same caches and request gate as on-demand lookups.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use honeyamp_library::{AlbumId, Artist, TrackKey};

use crate::command::CacheBuildAction;
#[cfg(test)]
use crate::net::lrclib::Found;
use crate::net::lrclib::{self, Query};
use crate::net::lyrics::LyricsCache;
use crate::net::pictures::PictureCache;
use crate::net::{ArtistWish, BULK_LYRICS_SPACING, Gate, HttpError, unix_now};
use crate::task::CacheNetworkProgress;

use super::retry::Failures;
use super::{CacheSetup, Input, Update};

// A typical lookup makes calls to several services; their own spacing still applies.
const PICTURE_TIME: Duration = Duration::from_secs(2);
const FIRST_BACKOFF: Duration = Duration::from_secs(4);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Jobs {
    pictures: Vec<ArtistWish>,
    lyrics: Vec<(TrackKey, Query)>,
    picture_failures: Failures,
    lyric_failures: Failures,
}

/// Automatic passes only look up artists credited on reachable, selected albums.
fn artists<'a>(setup: &'a CacheSetup, albums: &[AlbumId]) -> Vec<&'a Artist> {
    let library = setup.catalog.library();
    if setup.automatic.is_none() {
        return library.artists.iter().collect();
    }
    let mut ids = HashSet::new();
    for &id in albums {
        if let Some(album) = library.album(id) {
            ids.extend(album.artists.iter().copied());
        }
        for track in library.album_tracks(id) {
            ids.extend(track.artists.iter().copied());
        }
    }
    let mut ids = ids.into_iter().collect::<Vec<_>>();
    ids.sort_unstable();
    ids.into_iter().filter_map(|id| library.artist(id)).collect()
}

impl Jobs {
    pub(super) fn survey(setup: &CacheSetup, gate: Option<&Gate>, action: CacheBuildAction) -> Jobs {
        let Some(gate) = gate.filter(|gate| gate.is_on()) else { return Jobs::default() };
        let pictures = PictureCache::new(&setup.cache_dir);
        let lyrics = LyricsCache::new(&setup.cache_dir);
        Self::collect(setup, gate, &pictures, &lyrics, action)
    }

    fn collect(
        setup: &CacheSetup,
        gate: &Gate,
        pictures: &PictureCache,
        lyrics: &LyricsCache,
        action: CacheBuildAction,
    ) -> Jobs {
        let catalog = &setup.catalog;
        let library = catalog.library();
        let now = unix_now();
        let albums = setup.albums();
        let mut jobs = Jobs::default();
        if action != CacheBuildAction::Lyrics
            && setup.artist_pictures.is_on()
            && gate.pictures_allowed()
            && setup.automatic.as_ref().is_none_or(|plan| plan.pictures())
        {
            jobs.picture_failures = Failures::for_build(setup, crate::net::pictures::CACHE_FOLDER, now);
            jobs.pictures = artists(setup, &albums)
                .into_iter()
                .take_while(|_| gate.pictures_allowed())
                .filter(|artist| jobs.picture_failures.ready(artist.key.0) && pictures.missing(&artist.key, now))
                .map(|artist| ArtistWish { artist: artist.key, name: artist.name.clone() })
                .collect();
        }
        if action != CacheBuildAction::Pictures
            && gate.lyrics_allowed()
            && setup.automatic.as_ref().is_none_or(|plan| plan.lyrics())
        {
            jobs.lyric_failures = Failures::for_build(setup, crate::net::lyrics::CACHE_FOLDER, now);
            let mut seen = HashSet::new();
            jobs.lyrics = albums
                .iter()
                .filter_map(|&album| library.album(album))
                .flat_map(|album| album.track_ids())
                .take_while(|_| gate.lyrics_allowed())
                .filter_map(|id| library.track(id))
                .filter(|track| {
                    seen.insert(track.key)
                        && !gate.instrumental(&track.key)
                        && !track.title.trim().is_empty()
                        && jobs.lyric_failures.ready(track.key.0)
                        && lyrics.needs_lyricsfile(&track.key, now)
                })
                .map(|track| (track.key, Query::for_track(library, track)))
                .collect();
        }
        jobs
    }

    pub(super) fn counts(&self) -> (usize, usize) {
        (self.pictures.len(), self.lyrics.len())
    }

    pub(super) fn start(self, setup: &CacheSetup, gate: Option<Gate>) -> Workers {
        let mut workers = Workers::default();
        let Some(gate) = gate else { return workers };
        if !self.pictures.is_empty() && gate.pictures_allowed() && setup.artist_pictures.is_on() {
            let cache = PictureCache::new(&setup.cache_dir);
            let publish = setup.publish.clone();
            let wanted = setup.artist_pictures.clone();
            let mut failures = self.picture_failures;
            workers.pictures = Worker::start("ha-cache-pictures", gate.clone(), self.pictures, move |gate, wish| {
                // Switched off meanwhile: the rest of the artists are left alone.
                if !wanted.is_on() || !cache.missing(&wish.artist, unix_now()) {
                    return Ok(false);
                }
                let (picture, cached) = match cache.fetch(gate, &wanted, &wish, false) {
                    Err(HttpError::Offline) if gate.pictures_allowed() => return Ok(false),
                    result => result.inspect_err(|error| {
                        if gate.pictures_allowed() && wanted.is_on() {
                            failures.record(wish.artist.0, error);
                        }
                    })?,
                };
                let found = !cached && picture.is_some();
                publish(Update::ArtistPicture { artist: wish.artist, picture, cached });
                Ok(found)
            });
        }
        if !self.lyrics.is_empty() && gate.lyrics_allowed() {
            let cache = LyricsCache::new(&setup.cache_dir);
            let input = setup.input.clone();
            let foreground = setup.fetching_lyrics.clone();
            let mut failures = self.lyric_failures;
            workers.lyrics =
                Worker::start("ha-cache-lyrics", gate.clone(), self.lyrics, move |gate, (track, query)| {
                    let result = fetch_lyrics(gate, &cache, track, &query, &foreground);
                    let answer = result.inspect_err(|error| {
                        if gate.lyrics_allowed() && !gate.instrumental(&track) {
                            failures.record(track.0, error);
                        }
                    })?;
                    let Some(synced) = answer else { return Ok(false) };
                    let _ = input.send(Input::CacheLyrics(track));
                    Ok(synced)
                });
        }
        workers.gate = Some(gate);
        workers
    }
}

/// Playback can fill a gap after the survey, even while the builder waits for LRCLIB.
/// Return whether the new entry is synced, or `None` if the cache did not change.
fn fetch_lyrics(
    gate: &Gate,
    cache: &LyricsCache,
    track: TrackKey,
    query: &Query,
    foreground: &AtomicBool,
) -> Result<Option<bool>, HttpError> {
    let needed = || !gate.instrumental(&track) && cache.needs_lyricsfile(&track, unix_now());
    let Some(_lookup) = gate.claim_bulk_lyrics(track, foreground, needed)? else { return Ok(None) };
    let found = lrclib::fetch(gate, query)?;
    if !gate.lyrics_allowed() {
        return Err(HttpError::Offline);
    }
    if gate.instrumental(&track) {
        return Ok(None);
    }
    let written =
        cache.write_bulk(&track, &found, unix_now()).map_err(|error| HttpError::Transport(error.to_string()))?;
    Ok(written.then(|| found.synced()))
}

pub(super) fn estimate_time(pictures: usize, lyrics: usize) -> Duration {
    PICTURE_TIME.mul_f64(pictures as f64).max(BULK_LYRICS_SPACING.mul_f64(lyrics as f64))
}

#[derive(Default)]
struct Counts {
    done: AtomicUsize,
    found: AtomicUsize,
    failed: AtomicUsize,
}

#[derive(Default)]
struct Worker {
    total: usize,
    counts: Arc<Counts>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn start<T: Send + 'static>(
        name: &str,
        gate: Gate,
        jobs: Vec<T>,
        fetch: impl FnMut(&Gate, T) -> Result<bool, HttpError> + Send + 'static,
    ) -> Worker {
        let total = jobs.len();
        let counts = Arc::new(Counts::default());
        let report = counts.clone();
        let thread = thread::Builder::new().name(name.into()).spawn(move || run_jobs(&gate, jobs, &report, fetch)).ok();
        if thread.is_none() {
            counts.failed.store(total, Ordering::Relaxed);
        }
        Worker { total, counts, thread }
    }

    fn running(&self) -> bool {
        self.thread.as_ref().is_some_and(|thread| !thread.is_finished())
    }

    fn done(&self) -> usize {
        self.counts.done.load(Ordering::Relaxed)
    }
}

fn run_jobs<T>(gate: &Gate, jobs: Vec<T>, counts: &Counts, mut fetch: impl FnMut(&Gate, T) -> Result<bool, HttpError>) {
    let mut backoff = Duration::ZERO;
    for job in jobs {
        gate.wait(backoff);
        if !gate.is_on() {
            break;
        }
        match fetch(gate, job) {
            Ok(found) => {
                counts.found.fetch_add(usize::from(found), Ordering::Relaxed);
                backoff = Duration::ZERO;
            }
            Err(HttpError::Offline) => break,
            Err(HttpError::Transport(_)) => {
                counts.failed.fetch_add(1, Ordering::Relaxed);
                backoff = (backoff * 2).clamp(FIRST_BACKOFF, MAX_BACKOFF);
            }
        }
        counts.done.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Report {
    pub(super) pictures: usize,
    pub(super) lyrics: usize,
    pub(super) failed_pictures: usize,
    pub(super) failed_lyrics: usize,
}

#[derive(Default)]
pub(super) struct Workers {
    pictures: Worker,
    lyrics: Worker,
    gate: Option<Gate>,
}

impl Workers {
    pub(super) fn running(&self) -> bool {
        self.gate.as_ref().is_some_and(Gate::is_on) && (self.pictures.running() || self.lyrics.running())
    }

    pub(super) fn progress(&self) -> Option<CacheNetworkProgress> {
        let (pictures, lyrics) = (&self.pictures, &self.lyrics);
        (pictures.total + lyrics.total > 0).then(|| CacheNetworkProgress {
            pictures_done: pictures.done(),
            pictures_total: pictures.total,
            lyrics_done: lyrics.done(),
            lyrics_total: lyrics.total,
            stopped: self.gate.as_ref().is_some_and(|gate| !gate.is_on())
                && pictures.done() + lyrics.done() < pictures.total + lyrics.total,
        })
    }

    pub(super) fn finish(self) -> Report {
        // A cancelled request may still be reading from the network. Its gate
        // discards the response, so neither the build nor app exit needs to wait.
        let join_running = self.gate.as_ref().is_some_and(Gate::is_on);
        for thread in [self.pictures.thread, self.lyrics.thread].into_iter().flatten() {
            if join_running || thread.is_finished() {
                let _ = thread.join();
            }
        }
        Report {
            pictures: self.pictures.counts.found.load(Ordering::Relaxed),
            lyrics: self.lyrics.counts.found.load(Ordering::Relaxed),
            failed_pictures: self.pictures.counts.failed.load(Ordering::Relaxed),
            failed_lyrics: self.lyrics.counts.failed.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use honeyamp_library::Sidecar;
    use honeyamp_library::covers::{CoverCache, CoverOptions};

    use crate::net::{NetworkPermissions, NetworkSwitch, fixture::Fixtures};
    use crate::testlib::{self, AlbumSpec};

    fn setup(dir: &std::path::Path, catalog: Arc<Catalog>, gate: Gate) -> CacheSetup {
        CacheSetup {
            automatic: None,
            decoding_waveform: Arc::default(),
            fetching_lyrics: Arc::default(),
            artist_pictures: NetworkSwitch::new(true),
            catalog,
            cache_dir: dir.to_path_buf(),
            waveform_dir: dir.join("waveforms"),
            buckets: 2,
            covers: CoverCache::new(CoverOptions::new(dir)),
            input: std::sync::mpsc::channel().0,
            publish: Arc::new(|_| ()),
            fast: Arc::default(),
            gate: Some(gate),
        }
    }

    #[test]
    fn playback_takes_the_track_while_the_builder_waits_for_lrclib() {
        use crate::net::lyrics::{OnlineLyrics, Urgency};
        use crate::net::{Service, fixture};

        let dir = tempfile::tempdir().unwrap();
        let catalog = testlib::library(&[AlbumSpec::new("Album", "Artist", 2024)]);
        let http = Arc::new(Fixtures::default());
        http.answer("https://lrclib.net/api/get?", 200, r#"{"syncedLyrics":"[00:02] Song"}"#);
        let gate = Gate::unspaced(http.clone(), NetworkSwitch::new(true));
        let setup = setup(dir.path(), catalog, gate.clone());
        let mut build = gate.for_build(Arc::default());
        let mut jobs = Jobs::survey(&setup, Some(&build), CacheBuildAction::Lyrics);
        let second = jobs.lyrics.split_off(1);
        let (track, query) = second[0].clone();
        assert_eq!(jobs.start(&setup, Some(build.clone())).finish(), Report { lyrics: 1, ..Report::default() });

        let waiting = fixture::pause(&mut build, Service::Lrclib);
        let workers = Jobs { lyrics: second, ..Jobs::default() }.start(&setup, Some(build));
        let timeout = Duration::from_secs(5);
        let resume = waiting.recv_timeout(timeout).expect("bulk request waiting for its turn");
        let (send, answers) = std::sync::mpsc::channel();
        let mut online = OnlineLyrics::start(gate, dir.path(), move |done| send.send(done).unwrap()).unwrap();
        online.want(track, || Some(query.clone()), Urgency::Now);
        let done = answers.recv_timeout(timeout).expect("playback goes first");
        assert_eq!(done.synced, Some(true));
        online.done(&done);
        resume.send(()).unwrap();
        assert_eq!(workers.finish(), Report::default());
        let asked = http.asked();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert_ne!(asked[0], asked[1]);

        assert!(online.refetch(track, query));
        assert_eq!(answers.recv_timeout(timeout).unwrap().synced, Some(true));
        assert_eq!(http.asked().len(), 3, "an explicit retry still asks");
    }

    #[test]
    fn artists_view_reuses_a_miss_that_the_builder_is_still_fetching() {
        use crate::net::pictures::PictureFinder;
        use crate::net::{Service, fixture};

        let dir = tempfile::tempdir().unwrap();
        let catalog = testlib::library(&[AlbumSpec::new("A", "One", 2024), AlbumSpec::new("B", "Two", 2025)]);
        let http = Arc::new(Fixtures::default());
        http.answer("https://musicbrainz.org/", 200, r#"{"artists":[]}"#);
        let mut gate = Gate::unspaced(http.clone(), NetworkSwitch::new(true));
        let setup = setup(dir.path(), catalog, gate.clone());
        let mut build = gate.for_build(Arc::default());
        let mut jobs = Jobs::survey(&setup, Some(&build), CacheBuildAction::Pictures);
        let second = jobs.pictures.split_off(1);
        let wish = second[0].clone();
        assert_eq!(jobs.start(&setup, Some(build.clone())).finish(), Report::default());

        let timeout = Duration::from_secs(5);
        let building = fixture::pause(&mut build, Service::MusicBrainz);
        let workers = Jobs { pictures: second, ..Jobs::default() }.start(&setup, Some(build));
        let resume_build = building.recv_timeout(timeout).expect("builder looking up the second artist");
        let viewing = fixture::pause(&mut gate, Service::MusicBrainz);
        let (send, answers) = std::sync::mpsc::channel();
        let finder = PictureFinder::start(gate, dir.path(), setup.artist_pictures.clone(), move |id, path, cached| {
            send.send((id, path, cached)).unwrap();
        })
        .unwrap();
        finder.wish(vec![wish.clone()]);
        let resume_view = viewing.recv_timeout(timeout).expect("view waiting for the same artist");
        resume_build.send(()).unwrap();
        assert_eq!(workers.finish(), Report::default());
        resume_view.send(()).unwrap();
        let result = answers.recv_timeout(timeout).unwrap();
        let asked = http.asked();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert_ne!(asked[0], asked[1]);
        assert_eq!(result, (wish.artist, None, true));
    }

    #[test]
    fn automatic_pass_of_a_hundred_thousand_tracks_stops_decoders_when_power_changes() {
        use super::super::{
            CacheBuild, Survey,
            automatic::{Schedule, Scope},
        };

        let dir = tempfile::tempdir().unwrap();
        let catalog = testlib::big_library(10_000);
        let gate = Gate::unspaced(Arc::new(Fixtures::default()), NetworkSwitch::new(false));
        let mut setup = setup(dir.path(), catalog, gate);
        let mut schedule = Schedule::default();
        schedule.settings.enabled = true;
        let now = std::time::Instant::now();
        schedule.refresh(true, None, true, None, now);
        schedule.scanned(Scope::All, now);
        let plan = schedule.take(schedule.due().unwrap()).unwrap();
        setup.automatic = Some(plan.clone());
        // The playing track keeps the builders waiting at the start of each job.
        setup.decoding_waveform.store(true, Ordering::Release);
        let (progress, updates) = std::sync::mpsc::channel();
        setup.publish = Arc::new(move |update| {
            if let Update::Task(task) = update {
                let _ = progress.send(task);
            }
        });
        let (input, finished) = std::sync::mpsc::channel();
        setup.input = input;
        let build = CacheBuild::start(setup.clone(), CacheBuildAction::Start).unwrap();
        let patience = Duration::from_secs(30);
        let started = updates.recv_timeout(patience).unwrap();
        assert!(!started.finished);
        let progress = updates.recv_timeout(patience).unwrap();
        assert_eq!(progress.done, 0);
        assert_eq!(progress.total, Some(110_000));
        schedule.settings.on_battery = true;
        schedule.refresh(true, None, true, Some(&plan), now);
        let Input::CacheBuilt(report) = finished.recv_timeout(patience).unwrap() else { panic!("unexpected work") };
        assert_eq!(report.stopped_at, Some(0.0));
        assert_eq!((report.waveforms, report.covers, report.failed), (0, 0, 0));
        schedule.finished(&plan, now);
        assert_eq!(schedule.due(), None);
        drop(build);

        schedule.settings.on_battery = false;
        schedule.refresh(true, None, true, None, now);
        let resumed = schedule.take(schedule.due().unwrap()).unwrap();
        assert!(!resumed.stop.load(Ordering::Acquire));
        let album = setup.catalog.library().albums[42].key;
        schedule.scanned(Scope::Albums(HashSet::from([album])), now);
        setup.automatic = schedule.take(schedule.due().unwrap());
        let survey = Survey::take(&setup, &resumed.stop).unwrap();
        assert_eq!((survey.tracks, survey.covers), (10, 1));
    }

    #[test]
    fn build_fetches_lyricsfile_even_for_local_and_cached_lrc() {
        let dir = tempfile::tempdir().expect("cache directory");
        let catalog = testlib::library(&[
            AlbumSpec::new("One", "Already pictured", 2024).guest(0, "Guest"),
            AlbumSpec::new("Two", "No picture", 2025),
        ]);
        let mut library = catalog.library().as_ref().clone();
        library.tracks[0].lyrics = Some(Sidecar { file_name: "one.lrc".into(), stamp: Default::default() });
        let catalog = Arc::new(Catalog::new(Arc::new(library)));
        let library = catalog.library();
        let pictures = PictureCache::new(dir.path());
        let lyrics = LyricsCache::new(dir.path());
        let artist_key = |name| library.artists.iter().find(|artist| artist.name == name).expect("artist").key;
        pictures
            .keep_picture(
                &artist_key("Already pictured"),
                b"JPEG bytes",
                honeyamp_library::Mbid::parse("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0").expect("mbid"),
                1,
            )
            .expect("cached picture");
        pictures.keep_nothing(&artist_key("No picture"), unix_now()).expect("recent miss");
        lyrics.write(&library.tracks[1].key, &Found::Nothing, unix_now()).expect("recent LRCLIB miss");
        lyrics.write(&library.tracks[2].key, &Found::Synced("[00:05] words".into()), 1).expect("cached lyrics");
        let tracks = [0, 2, 3].map(|i| library.tracks[i].key);
        let fixtures = Arc::new(Fixtures::default());
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true));
        let setup = setup(dir.path(), catalog, gate.clone());
        let work = Jobs::survey(&setup, Some(&gate), CacheBuildAction::Start);
        assert_eq!(work.pictures.iter().map(|wish| wish.name.as_str()).collect::<Vec<_>>(), ["Guest"]);
        assert_eq!(work.lyrics.iter().map(|(key, _)| *key).collect::<Vec<_>>(), tracks);
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Pictures).counts(), (1, 0));
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Lyrics).counts(), (0, 3));
        assert!(fixtures.asked().is_empty(), "estimating never makes a request");

        fixtures.answer(
            "https://lrclib.net/api/get?",
            200,
            serde_json::json!({
                "syncedLyrics":"[00:05] words",
                "lyricsfile":"version: '1.0'\nmetadata: {artist: A, title: B}\nlines: [{text: words, start_ms: 5000}]"
            })
            .to_string(),
        );
        fixtures.answer("https://musicbrainz.org/", 200, r#"{"artists":[]}"#);
        assert_eq!(work.start(&setup, Some(gate.clone())).finish(), Report { lyrics: 3, ..Report::default() });
        assert_eq!(fixtures.asked().len(), 4);
        for track in tracks {
            assert!(matches!(lyrics.read(&track).expect("cached").found, Found::Lyricsfile(_)));
        }
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Start).counts(), (0, 0));
    }

    #[test]
    fn marking_a_track_instrumental_during_a_lookup_discards_the_response() {
        use crate::net::{Http, HttpResponse};
        use std::sync::Mutex;

        struct MarkOnRequest(TrackKey, Arc<Mutex<HashSet<TrackKey>>>);
        impl Http for MarkOnRequest {
            fn get(&self, _: &str) -> Result<HttpResponse, HttpError> {
                self.1.lock().unwrap().insert(self.0);
                Ok(HttpResponse { status: 404, body: Vec::new() })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let cache = LyricsCache::new(dir.path());
        let catalog = testlib::library(&[AlbumSpec::new("One", "Artist", 2024)]);
        let track = catalog.library().tracks[0].key;
        let marks = Arc::default();
        let query = Query { title: "Test".into(), artist: "Artist".into(), album: "One".into(), duration_s: None };
        let request = Arc::new(MarkOnRequest(track, Arc::clone(&marks)));
        let mut gate = Gate::unspaced(request, NetworkSwitch::new(true));
        gate.instrumental = marks;

        assert_eq!(fetch_lyrics(&gate, &cache, track, &query, &AtomicBool::new(false)).unwrap(), None);
        assert!(gate.instrumental(&track));
        assert!(cache.read(&track).is_none());
    }

    #[test]
    fn bulk_writes_refresh_untimed_lyrics_offline_but_only_count_synced_lyrics() {
        let dir = tempfile::tempdir().unwrap();
        let album = AlbumSpec::new("One", "Artist", 2024).tracks(&["Plain", "New", "Timed", "Miss", "Legacy"]);
        let catalog = testlib::library(&[album]);
        let [plain, new, timed, miss, legacy] = [0, 1, 2, 3, 4].map(|i| catalog.library().tracks[i].key);
        let fixtures = Arc::new(Fixtures::default());
        let get = "https://lrclib.net/api/get?artist_name=Artist&track_name=";
        for title in ["Plain", "New", "Timed"] {
            let body = if title == "Timed" { "lines: [{text: New, start_ms: 5000}]" } else { "plain: New" };
            let file = format!("version: '1.0'\nmetadata: {{artist: Artist, title: {title}}}\n{body}");
            fixtures.answer(&format!("{get}{title}"), 200, serde_json::json!({"lyricsfile":file}).to_string());
        }
        fixtures.answer(&format!("{get}Legacy"), 200, r#"{"plainLyrics":"Fallback"}"#);
        let switch = NetworkSwitch::new(true);
        let gate = Gate::unspaced(fixtures, switch.clone());
        let mut setup = setup(dir.path(), catalog, gate.clone());
        let (input, events) = std::sync::mpsc::channel();
        setup.input = input;
        let mut online = crate::net::lyrics::OnlineLyrics::start(gate.clone(), dir.path(), |_| {}).unwrap();
        LyricsCache::new(dir.path()).write(&plain, &Found::Plain("Old".into()), 1).unwrap();
        assert_eq!(online.cached(&plain).unwrap().found, Found::Plain("Old".into()));
        assert!(online.cached(&new).is_none());
        let work = Jobs::survey(&setup, Some(&gate), CacheBuildAction::Lyrics);
        assert_eq!(work.start(&setup, Some(gate)).finish(), Report { lyrics: 1, ..Report::default() });
        switch.set(false);
        let mut written = Vec::new();
        for event in events.try_iter() {
            let Input::CacheLyrics(track) = event else { panic!("unexpected event") };
            written.push(track);
            online.forget(&track);
        }
        assert_eq!(written, [plain, new, timed, miss, legacy]);
        for track in [plain, new] {
            let answer = online.cached(&track).unwrap();
            assert!(matches!(&answer.found, Found::Lyricsfile(file) if file.plain.as_deref() == Some("New")));
        }
        assert!(online.cached(&timed).unwrap().found.synced());
        assert_eq!(online.cached(&miss).unwrap().found, Found::Nothing);
        assert_eq!(online.cached(&legacy).unwrap().found, Found::Plain("Fallback".into()));
    }

    #[test]
    fn unusable_online_results_do_not_overwrite_lyrics_or_requeue_the_same_items() {
        use super::super::automatic::{Schedule, Scope};

        let dir = tempfile::tempdir().unwrap();
        let catalog = testlib::library(&[AlbumSpec::new("One", "Artist", 2024)]);
        let track = catalog.library().tracks[0].key;
        let other = catalog.library().tracks[1].key;
        let lyrics = LyricsCache::new(dir.path());
        let original = Found::Synced("[00:05] words".into());
        lyrics.write(&track, &original, 1).unwrap();
        let http = Arc::new(Fixtures::default());
        http.answer("https://lrclib.net/", 200, r#"{"syncedLyrics":"[00:02]"}"#);
        http.answer(
            "https://musicbrainz.org/",
            200,
            r#"{"artists":[{"id":"0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0","name":"Artist","score":100}]}"#,
        );
        http.answer(
            "https://www.wikidata.org/w/api.php?action=query",
            200,
            r#"{"query":{"search":[{"title":"Q42"}]}}"#,
        );
        http.answer(
            "https://www.wikidata.org/w/api.php?action=wbgetclaims",
            200,
            r#"{"claims":{"P18":[{"mainsnak":{"datavalue":{"value":"Cover.jpg"}}}]}}"#,
        );
        http.answer("https://commons.wikimedia.org/", 200, b"not an image".to_vec());
        let gate = Gate::unspaced(http.clone(), NetworkSwitch::new(true));
        let mut setup = setup(dir.path(), catalog, gate.clone());
        let mut schedule = Schedule::default();
        schedule.settings.enabled = true;
        let now = std::time::Instant::now();
        schedule.refresh(true, Some(&gate), true, None, now);
        schedule.scanned(Scope::All, now);
        setup.automatic = schedule.take(schedule.due().unwrap());
        let mut jobs = Jobs::survey(&setup, Some(&gate), CacheBuildAction::Start);
        assert_eq!(jobs.counts(), (1, 2));
        jobs.lyrics.truncate(1);
        assert_eq!(
            jobs.start(&setup, Some(gate.clone())).finish(),
            Report { failed_pictures: 1, failed_lyrics: 1, ..Report::default() }
        );
        assert!(http.asked().iter().any(|url| url.starts_with("https://commons.wikimedia.org/")));
        assert_eq!(lyrics.read(&track).unwrap().found, original);

        let pending = Jobs::survey(&setup, Some(&gate), CacheBuildAction::Start);
        assert_eq!(pending.counts(), (0, 1));
        assert_eq!(pending.lyrics[0].0, other);
        setup.automatic = None;
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Start).counts(), (1, 2));
    }

    #[test]
    fn revoked_automatic_lookup_discards_the_reply_and_a_fresh_grant_catches_up_once() {
        use super::super::automatic::{Schedule, Scope};
        use crate::net::{Http, HttpResponse};

        struct Revoke {
            grants: NetworkPermissions,
            asked: AtomicUsize,
        }

        impl Http for Revoke {
            fn get(&self, _: &str) -> Result<HttpResponse, HttpError> {
                if self.asked.fetch_add(1, Ordering::Relaxed) == 0 {
                    self.grants.set(false, false);
                }
                Ok(HttpResponse { status: 200, body: br#"{"syncedLyrics":"[00:00.10] Cobalt petals"}"#.to_vec() })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let catalog = testlib::library(&[AlbumSpec::new("One", "Artist", 2024)]);
        let grants = NetworkPermissions::new(true, false);
        let http = Arc::new(Revoke { grants: grants.clone(), asked: AtomicUsize::new(0) });
        let gate = Gate::unspaced(http.clone(), NetworkSwitch::new(true)).with_permissions(grants.clone());
        let mut setup = setup(dir.path(), catalog, gate.clone());
        let mut schedule = Schedule::default();
        schedule.settings.enabled = true;
        let now = std::time::Instant::now();
        schedule.refresh(true, Some(&gate), true, None, now);
        schedule.scanned(Scope::All, now);
        for expected in [0, 2] {
            let plan = schedule.take(schedule.due().unwrap()).unwrap();
            setup.automatic = Some(plan.clone());
            let online = gate.for_build(plan.stop_network.clone());
            let work = Jobs::survey(&setup, Some(&online), CacheBuildAction::Start);
            assert_eq!(work.counts(), (0, 2));
            assert_eq!(work.start(&setup, Some(online)).finish(), Report { lyrics: expected, ..Report::default() });
            schedule.refresh(true, Some(&gate), true, Some(&plan), now);
            schedule.finished(&plan, now);
            assert_eq!(schedule.due(), None);
            grants.set(true, false);
            schedule.refresh(true, Some(&gate), true, None, now);
        }
        assert_eq!(schedule.due(), None);
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Start).counts(), (0, 0));
        assert_eq!(http.asked.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn estimates_and_workers_follow_each_grant_independently() {
        let dir = tempfile::tempdir().expect("cache directory");
        let catalog = testlib::library(&[AlbumSpec::new("One", "Artist", 2024)]);
        let fixtures = Arc::new(Fixtures::default());
        let grants = NetworkPermissions::new(false, false);
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true))
            .with_permissions(grants.clone())
            .for_build(Arc::default());
        let setup = setup(dir.path(), catalog, gate.clone());
        let survey = |action| Jobs::survey(&setup, Some(&gate), action);
        assert_eq!(survey(CacheBuildAction::Start).counts(), (0, 0));
        grants.set(true, false);
        assert_eq!(survey(CacheBuildAction::Start).counts(), (0, 2));
        assert_eq!(survey(CacheBuildAction::Pictures).counts(), (0, 0));
        grants.set(false, true);
        assert_eq!(survey(CacheBuildAction::Start).counts(), (1, 0));
        assert_eq!(survey(CacheBuildAction::Lyrics).counts(), (0, 0));
        grants.set(true, true);
        let work = survey(CacheBuildAction::Start);
        assert_eq!(work.counts(), (1, 2));
        assert!(fixtures.asked().is_empty());

        // A revocation after estimation must keep the denied worker out of progress too.
        grants.set(false, true);
        fixtures.answer("https://musicbrainz.org/", 200, r#"{"artists":[]}"#);
        let workers = work.start(&setup, Some(gate.clone()));
        let progress = workers.progress().expect("picture lookup");
        assert_eq!((progress.pictures_total, progress.lyrics_total), (1, 0));
        assert_eq!(workers.finish(), Report::default());
        let asked = fixtures.asked();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].starts_with("https://musicbrainz.org/"));
    }

    #[test]
    fn artist_pictures_off_leaves_the_pictures_part_out() {
        let dir = tempfile::tempdir().expect("cache directory");
        let catalog = testlib::library(&[AlbumSpec::new("One", "Artist", 2024)]);
        let fixtures = Arc::new(Fixtures::default());
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true));
        let setup = setup(dir.path(), catalog, gate.clone());
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Start).counts(), (1, 2));
        setup.artist_pictures.set(false);
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Start).counts(), (0, 2));
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Pictures).counts(), (0, 0));
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Lyrics).counts(), (0, 2));
        // Switched off after the survey: the lookups that were to come are left out.
        setup.artist_pictures.set(true);
        let work = Jobs::survey(&setup, Some(&gate), CacheBuildAction::Pictures);
        assert_eq!(work.counts(), (1, 0));
        setup.artist_pictures.set(false);
        assert_eq!(work.start(&setup, Some(gate.clone())).finish(), Report::default());
        assert!(fixtures.asked().is_empty());
    }

    #[test]
    fn stopping_does_not_wait_for_an_in_flight_request() {
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gate = Gate::unspaced(Arc::new(Fixtures::default()), NetworkSwitch::new(true)).for_build(cancel.clone());
        let (entered, request_started) = std::sync::mpsc::channel();
        let (release, response_ready) = std::sync::mpsc::channel();
        let pictures = Worker::start("test-cache-request", gate.clone(), vec![()], move |gate, ()| {
            entered.send(()).expect("started");
            let _ = response_ready.recv();
            assert!(!gate.is_on());
            Err(HttpError::Offline)
        });
        let workers = Workers { pictures, gate: Some(gate), ..Workers::default() };
        request_started.recv_timeout(Duration::from_secs(5)).expect("request started");
        cancel.store(true, Ordering::Relaxed);
        assert!(!workers.running());

        let (report, finished) = std::sync::mpsc::channel();
        let finish = std::thread::spawn(move || {
            let _ = report.send(workers.finish());
        });
        let result = finished.recv_timeout(Duration::from_secs(5));
        let _ = release.send(());
        finish.join().expect("finish thread");
        assert_eq!(result.expect("build finished before the response"), Report::default());
    }

    #[test]
    fn offline_builds_and_cancelled_network_work_make_no_requests() {
        let dir = tempfile::tempdir().expect("cache directory");
        let catalog = testlib::library(&[AlbumSpec::new("One", "Artist", 2024)]);
        let fixtures = Arc::new(Fixtures::default());
        let switch = NetworkSwitch::new(false);
        let gate = Gate::unspaced(fixtures.clone(), switch.clone());
        let setup = setup(dir.path(), catalog, gate.clone());
        assert_eq!(Jobs::survey(&setup, Some(&gate), CacheBuildAction::Start).counts(), (0, 0));
        switch.set(true);
        let build_gate = gate.for_build(Arc::default());
        let work = Jobs::survey(&setup, Some(&build_gate), CacheBuildAction::Start);
        assert_eq!(work.counts(), (1, 2));
        switch.set(false);
        switch.set(true);
        assert_eq!(work.start(&setup, Some(build_gate)).finish(), Report::default());
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let build_gate = gate.for_build(cancel.clone());
        let work = Jobs::survey(&setup, Some(&build_gate), CacheBuildAction::Start);
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(work.start(&setup, Some(build_gate)).finish(), Report::default());
        assert!(fixtures.asked().is_empty());
    }
}
