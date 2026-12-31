//! A generated music library and a player driven over it, for the end-to-end tests.
//!
//! The audio files are tones made with the `flac` and `opusenc` command line encoders,
//! with made-up tags. Tests that need them return early, with a note, when an encoder is
//! missing.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use honeyamp_audio::OutputError;
use honeyamp_audio::output::{NullSink, Output, OutputEvents, OutputInfo, Pulled, Renderer, StreamState};
use honeyamp_core::browse::ArrangedView;
use honeyamp_core::config::Config;
use honeyamp_core::player::{
    CacheEstimate, CurrentLyrics, OutputChoice, Player, PlayerEvent, PlayerOptions, PlayerState, SearchResponse,
    Update, ViewFilter,
};
use honeyamp_core::queue::EntryId;
use honeyamp_core::task::TaskProgress;
use honeyamp_library::{AlbumKey, TrackKey};

pub const FRAMES_PER_MS: usize = 48;

/// Whether the test tools are installed; prints a note otherwise.
pub fn have_tools(tools: &[&str]) -> bool {
    let found = tools.iter().all(|tool| {
        let version = if *tool == "ffmpeg" { "-version" } else { "--version" };
        Command::new(tool).arg(version).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    });
    if !found {
        let thread = std::thread::current();
        eprintln!("SKIPPED {}: needs {} on PATH", thread.name().unwrap_or("a test"), tools.join(", "));
    }
    found
}

/// Returns from the test when a tool is missing.
#[macro_export]
macro_rules! require_tools {
    ($($tool:literal),+ $(,)?) => {
        if !$crate::common::have_tools(&[$($tool),+]) {
            return;
        }
    };
}

/// Returns from the test when a fixture encoder is missing.
#[macro_export]
macro_rules! require_encoders {
    () => {
        $crate::require_tools!("flac", "opusenc");
    };
}

pub const RELEASE_A: &str = "a1a1a1a1-0000-4000-8000-000000000001";
pub const RELEASE_B: &str = "b2b2b2b2-0000-4000-8000-000000000002";
pub const RELEASE_C: &str = "c3c3c3c3-0000-4000-8000-000000000003";
pub const ARTIST: &str = "dddddddd-0000-4000-8000-000000000004";

/// The lyric line written for the first track of album B.
pub const LYRIC: &str = "Lanterns drifting over violet water";
/// When it is sung.
pub const LYRIC_MS: u64 = 1_500;

/// A temporary folder with two library roots, a cache and a user data file.
///
/// - `flac/` holds album A (FLAC, ReplayGain tags), album B (Opus, R128 tags, a `.lrc`
///   for its first track) and album C (Opus, no gain tags).
/// - `opus/` holds an Opus copy of album A, which the player must not show twice.
pub struct Fixture {
    temp: tempfile::TempDir,
    pub flac_root: PathBuf,
    pub opus_root: PathBuf,
    pub cache: PathBuf,
    pub user_store: PathBuf,
    /// Length of every track.
    pub track_ms: u32,
}

impl Fixture {
    /// Builds the library with tracks of `track_ms` milliseconds.
    pub fn new(track_ms: u32) -> Fixture {
        Self::with_copper_lyrics(track_ms, [None, None])
    }

    /// Optional LYRICS tags for the two tracks of Copper Lake.
    pub fn with_copper_lyrics(track_ms: u32, lyrics: [Option<&str>; 2]) -> Fixture {
        let temp = tempfile::tempdir().expect("temporary folder");
        let base = fs::canonicalize(temp.path()).expect("resolve the temporary folder");
        let fixture = Fixture {
            flac_root: base.join("flac"),
            opus_root: base.join("opus"),
            cache: base.join("cache"),
            user_store: base.join("data").join("user-data.sqlite"),
            track_ms,
            temp,
        };
        let wav = base.join("tone.wav");
        write_wav(&wav, track_ms);
        let rg = [
            ("REPLAYGAIN_TRACK_GAIN", "-4.00 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "0.300000"),
            ("REPLAYGAIN_ALBUM_GAIN", "-6.00 dB"),
            ("REPLAYGAIN_ALBUM_PEAK", "0.300000"),
        ];
        for n in 1..=3u16 {
            let name = format!("1-0{n}. Alpha {n}");
            let tags = tags("Amber Fields", RELEASE_A, n, &format!("Alpha {n}"), 1999);
            fixture.flac(
                &wav,
                &fixture.flac_root.join(format!("Tin Foxes/1999 - Amber Fields/{name}.flac")),
                &tags,
                &rg,
            );
            fixture.opus(
                &wav,
                &fixture.opus_root.join(format!("Tin Foxes/1999 - Amber Fields/{name}.opus")),
                &tags,
                &[],
            );
        }
        for n in 1..=2u16 {
            let tags = tags("Blue Harbor", RELEASE_B, n, &format!("Bravo {n}"), 2004);
            let r128 = [("R128_TRACK_GAIN", "-768"), ("R128_ALBUM_GAIN", "-1024")];
            let path = fixture.flac_root.join(format!("Tin Foxes/2004 - Blue Harbor/1-0{n}. Bravo {n}.opus"));
            fixture.opus(&wav, &path, &tags, &r128);
        }
        fs::write(
            fixture.flac_root.join("Tin Foxes/2004 - Blue Harbor/1-01. Bravo 1.lrc"),
            format!("[00:00.50]First words\n[00:01.50]{LYRIC}\n"),
        )
        .expect("write the lyrics");
        for n in 1..=2u16 {
            let mut tags = tags("Copper Lake", RELEASE_C, n, &format!("Charlie {n}"), 2010);
            if let Some(text) = lyrics[usize::from(n - 1)] {
                tags.push(("LYRICS".into(), text.into()));
            }
            let path = fixture.flac_root.join(format!("Tin Foxes/2010 - Copper Lake/1-0{n}. Charlie {n}.opus"));
            fixture.opus(&wav, &path, &tags, &[]);
        }
        fixture
    }

    pub fn flac(&self, wav: &Path, path: &Path, tags: &[(String, String)], extra: &[(&str, &str)]) {
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        let mut command = Command::new("flac");
        command.args(["--silent", "--force", "-o"]).arg(path);
        for (key, value) in tags.iter().map(|(k, v)| (k.as_str(), v.as_str())).chain(extra.iter().copied()) {
            command.arg(format!("--tag={key}={value}"));
        }
        run(command.arg(wav));
    }

    fn opus(&self, wav: &Path, path: &Path, tags: &[(String, String)], extra: &[(&str, &str)]) {
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        let mut command = Command::new("opusenc");
        command.args(["--quiet", "--bitrate", "48"]);
        for (key, value) in tags.iter().map(|(k, v)| (k.as_str(), v.as_str())).chain(extra.iter().copied()) {
            command.arg("--comment").arg(format!("{key}={value}"));
        }
        run(command.arg(wav).arg(path));
    }

    /// The config: both roots, the FLAC one first, so its copy of album A plays.
    pub fn config(&self) -> Config {
        let mut config = Config::default();
        config.library.roots = vec![self.flac_root.clone(), self.opus_root.clone()];
        config
    }

    /// Player options over this library, playing as fast as the engine decodes.
    pub fn options(&self, config: Config) -> PlayerOptions {
        let mut options = PlayerOptions::with_paths(config, self.cache.clone(), self.user_store.clone());
        options.output = OutputChoice::Custom(Box::new(NullSink::new(48_000)));
        options.watch = false;
        options.search_threads = Some(2);
        options.waveform_buckets = 64;
        options
    }

    /// Player options with an output that keeps the pace of a real device.
    pub fn paced_options(&self, config: Config) -> PlayerOptions {
        let mut options = self.options(config);
        options.output = OutputChoice::Custom(Box::new(NullSink::paced(48_000, 1.0)));
        options
    }

    /// Player options with audio that advances only when the test asks for frames.
    pub fn manual_options(&self, config: Config) -> (PlayerOptions, ManualPlayback) {
        let mut options = self.options(config);
        let (opened, streams) = mpsc::channel();
        let device = Arc::new(ManualDevice::default());
        options.output = OutputChoice::Custom(Box::new(ManualOutput { opened, worker: None, device: device.clone() }));
        // A step after a seek or restart measures frames at the new position.
        options.engine.ramp = Duration::ZERO;
        (options, ManualPlayback { streams, steps: None, device })
    }

    pub fn path(&self) -> &Path {
        self.temp.path()
    }
}

struct Step {
    frames: usize,
    done: Sender<Pulled>,
}

#[derive(Default)]
struct ManualDevice {
    unavailable: AtomicBool,
    events: Mutex<Option<OutputEvents>>,
}

struct ManualOutput {
    device: Arc<ManualDevice>,
    opened: Sender<Sender<Option<Step>>>,
    worker: Option<(Sender<Option<Step>>, JoinHandle<()>)>,
}

impl Output for ManualOutput {
    fn prepare(&mut self) -> Result<OutputInfo, OutputError> {
        if self.device.unavailable.load(Ordering::Acquire) {
            return Err(OutputError::NoDevice);
        }
        Ok(OutputInfo { name: "manual".into(), device_id: None, sample_rate: 48_000, channels: 2 })
    }

    fn start(&mut self, mut renderer: Renderer, events: OutputEvents) -> Result<(), OutputError> {
        *self.device.events.lock().unwrap() = Some(events);
        let (steps, requests) = mpsc::channel::<Option<Step>>();
        let worker = thread::Builder::new()
            .name("manual-output".into())
            .spawn(move || {
                let mut samples = Vec::new();
                while let Ok(Some(step)) = requests.recv() {
                    samples.resize(step.frames * 2, 0.0);
                    let _ = step.done.send(renderer.pull_blocking(&mut samples, false));
                }
            })
            .map_err(|error| OutputError::Backend(error.to_string()))?;
        let _ = self.opened.send(steps.clone());
        self.worker = Some((steps, worker));
        Ok(())
    }

    fn close(&mut self) {
        if let Some((steps, worker)) = self.worker.take() {
            // The engine closes the renderer before closing the output, releasing any pull.
            let _ = steps.send(None);
            worker.join().expect("manual output worker");
        }
    }
}

pub struct ManualPlayback {
    device: Arc<ManualDevice>,
    streams: Receiver<Sender<Option<Step>>>,
    steps: Option<Sender<Option<Step>>>,
}

impl ManualPlayback {
    pub fn set_unavailable(&self, unavailable: bool) {
        self.device.unavailable.store(unavailable, Ordering::Release);
        if unavailable && let Some(events) = self.device.events.lock().unwrap().take() {
            events.device_lost();
        }
    }

    pub fn advance(&mut self, h: &mut Harness, millis: usize) {
        self.advance_frames(h, millis * FRAMES_PER_MS);
    }

    pub fn advance_frames(&mut self, h: &mut Harness, frames: usize) {
        let pulled = self.pull(h, frames);
        assert_eq!(pulled.frames, frames, "expected {frames} frames: {pulled:?}");
    }

    pub fn pull(&mut self, h: &mut Harness, frames: usize) -> Pulled {
        h.sync_playback();
        let pulled = self.pull_without_sync(frames);
        h.sync_playback();
        pulled
    }

    /// Drive the output alone. A sync command would wake the player and refresh its position.
    pub fn pull_without_sync(&mut self, frames: usize) -> Pulled {
        for steps in self.streams.try_iter() {
            self.steps = Some(steps);
        }
        let steps = self.steps.as_ref().expect("the engine opened the output");
        let (done, pulled) = mpsc::channel();
        steps.send(Some(Step { frames, done })).expect("manual output is open");
        let pulled = pulled.recv_timeout(patience()).expect("the output finished the step");
        assert_ne!(pulled.state, StreamState::Closed);
        pulled
    }
}

fn tags(album: &str, release: &str, number: u16, title: &str, year: u16) -> Vec<(String, String)> {
    [
        ("TITLE", title.to_string()),
        ("ARTIST", "Tin Foxes".to_string()),
        ("MUSICBRAINZ_ARTISTID", ARTIST.to_string()),
        ("ALBUM", album.to_string()),
        ("ALBUMARTIST", "Tin Foxes".to_string()),
        ("MUSICBRAINZ_ALBUMARTISTID", ARTIST.to_string()),
        ("MUSICBRAINZ_ALBUMID", release.to_string()),
        ("DISCNUMBER", "1".to_string()),
        ("TRACKNUMBER", number.to_string()),
        ("DATE", year.to_string()),
        ("GENRE", "Dream Pop".to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// A stereo 16-bit 48 kHz WAV file with a quiet tone.
fn write_wav(path: &Path, millis: u32) {
    let rate = 48_000u32;
    let frames = rate / 1000 * millis;
    let data_len = frames * 4;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for frame in 0..frames {
        let phase = f64::from(frame) * 440.0 * std::f64::consts::TAU / f64::from(rate);
        let sample = (phase.sin() * 3000.0) as i16;
        bytes.extend_from_slice(&sample.to_le_bytes());
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    fs::write(path, bytes).expect("write the WAV file");
}

pub fn run(command: &mut Command) {
    let output = command.stdin(Stdio::null()).output().expect("start the encoder");
    assert!(output.status.success(), "{command:?} failed: {}", String::from_utf8_lossy(&output.stderr));
}

/// A running player and everything it published so far.
pub struct Harness {
    pub player: Player,
    updates: Receiver<Update>,
    pub state: Arc<PlayerState>,
    pub view: Option<Arc<ArrangedView>>,
    pub events: Vec<PlayerEvent>,
    pub search: Option<Arc<SearchResponse>>,
    pub filter: Option<Arc<ViewFilter>>,
    pub lyrics: Option<Arc<CurrentLyrics>>,
    pub device_lyrics: Option<Arc<honeyamp_core::player::ExternalLyrics>>,
    pub position: Option<(EntryId, Duration)>,
    pub waveforms: usize,
    /// Every report of long-running work, in order.
    pub tasks: Vec<TaskProgress>,
    pub estimate: Option<Arc<CacheEstimate>>,
}

/// How long a test waits for something before it fails: 20 seconds, and three times
/// that on a continuous integration runner (`CI` is set), where the machine is shared
/// and often slow. Waiting costs nothing when what is awaited arrives, so the limit
/// only has to tell a hang from a slow machine.
pub fn patience() -> Duration {
    let ci = std::env::var_os("CI").is_some_and(|value| !value.is_empty() && value != "false" && value != "0");
    Duration::from_secs(if ci { 60 } else { 20 })
}

impl Harness {
    pub fn start_manual(fixture: &Fixture, config: Config) -> (Self, ManualPlayback) {
        let (options, audio) = fixture.manual_options(config);
        (Self::start(options), audio)
    }

    pub fn start(options: PlayerOptions) -> Harness {
        let (player, updates) = Player::with_channel(options).expect("the player starts");
        Harness {
            player,
            updates,
            state: Arc::default(),
            view: None,
            events: Vec::new(),
            search: None,
            filter: None,
            lyrics: None,
            device_lyrics: None,
            position: None,
            waveforms: 0,
            tasks: Vec::new(),
            estimate: None,
        }
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::State(state) => self.state = state,
            Update::Position { entry, position } => self.position = Some((entry, position)),
            Update::View(view) => self.view = Some(view),
            Update::Lyrics(lyrics) => self.lyrics = lyrics,
            Update::ExternalLyrics(update) => self.device_lyrics = Some(update),
            Update::Waveform(_) => self.waveforms += 1,
            Update::Search(response) => self.search = Some(response),
            Update::Filter(filter) => self.filter = Some(filter),
            Update::Event(event) => self.events.push(event),
            Update::Task(progress) => self.tasks.push(progress),
            Update::CacheEstimate(estimate) => self.estimate = Some(estimate.expect("cache estimate")),
            Update::AudioCacheTrimmed | Update::ArtistPicture { .. } => {}
        }
    }

    pub fn sync_playback(&mut self) {
        assert!(self.player.sync_playback(patience()), "the player and engine responded");
        while let Ok(update) = self.updates.try_recv() {
            self.apply(update);
        }
    }

    /// Takes in updates until `done` holds; fails the test after a while.
    pub fn wait(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + patience();
        while !done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.updates.recv_timeout(left) {
                Ok(update) => self.apply(update),
                Err(RecvTimeoutError::Timeout) => {
                    panic!(
                        "timed out waiting for {what}; last task: {:?}; state: {:#?}; events: {:#?}",
                        self.tasks.last(),
                        self.state,
                        self.events
                    )
                }
                Err(RecvTimeoutError::Disconnected) => panic!("the player is gone while waiting for {what}"),
            }
        }
    }

    /// Takes in what arrives during `time`.
    pub fn settle(&mut self, time: Duration) {
        let deadline = Instant::now() + time;
        while let Ok(update) = self.updates.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            self.apply(update);
        }
    }

    /// Asks `query` until its results satisfy `done`; fails the test after a while.
    ///
    /// The index is rebuilt in the background and index builds that pile up are merged
    /// into one, so the number of [`PlayerEvent::SearchReady`] events says nothing about
    /// what the index holds: only its answers do.
    pub fn wait_search(&mut self, what: &str, query: &str, done: impl Fn(&SearchResponse) -> bool) {
        let deadline = Instant::now() + patience();
        loop {
            self.search = None;
            self.player.search(query);
            self.wait(what, |h| h.search.as_ref().is_some_and(|r| r.query == query));
            if self.search.as_deref().is_some_and(&done) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; last results: {:#?}; events: {:#?}",
                self.search,
                self.events
            );
            self.settle(Duration::from_millis(50));
        }
    }

    /// Waits for the library to be scanned and its albums to be in the view.
    pub fn wait_ready(&mut self) {
        self.wait("the first rescan", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
        self.wait("albums in the view", |h| h.view.as_ref().is_some_and(|view| view.albums().count() == 3));
    }

    /// The album with this title in the view.
    pub fn album(&self, title: &str) -> AlbumKey {
        let view = self.view.as_ref().expect("a view");
        let library = view.catalog.library();
        view.albums()
            .filter_map(|id| library.album(id))
            .find(|album| album.title == title)
            .map(|album| album.key)
            .unwrap_or_else(|| panic!("no album {title}"))
    }

    /// The track with this title.
    pub fn track(&self, title: &str) -> TrackKey {
        let library = self.view.as_ref().expect("a view").catalog.library();
        library.tracks.iter().find(|track| track.title == title).map(|track| track.key).expect("track")
    }

    /// The title of the current track.
    pub fn now(&self) -> Option<&str> {
        self.state.now_playing.as_ref().map(|now| now.title.as_str())
    }

    /// The titles of the queue in list order.
    pub fn queue_titles(&self) -> Vec<String> {
        self.state.queue.albums.iter().flat_map(|album| album.tracks.iter().map(|t| t.title.clone())).collect()
    }

    /// The entry of the queued track with this title.
    pub fn entry(&self, title: &str) -> EntryId {
        self.state
            .queue
            .albums
            .iter()
            .flat_map(|album| &album.tracks)
            .find(|track| track.title == title)
            .map(|track| track.entry)
            .expect("queued")
    }

    pub fn plays_counted(&self) -> usize {
        self.events.iter().filter(|e| matches!(e, PlayerEvent::PlayCounted { .. })).count()
    }
}
