//! The player end to end at the edges: starts the engine does not take up, broken files
//! while shuffled, the queue going on by itself, track boundaries, sessions whose tracks
//! are missing, restarts, the user's settings and the library folders.

mod common;

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use common::{Fixture, Harness};
use honeyamp_audio::OutputError;
use honeyamp_audio::output::{NullSink, Output, OutputEvents, OutputInfo, Renderer};
use honeyamp_core::command::Command;
use honeyamp_core::player::{OutputChoice, Playback, PlayerEvent, Request, Target};
use honeyamp_core::queue::{Placement, QueueEndPolicy, Shuffle};
use honeyamp_core::store::UserStore;

fn failures(h: &Harness) -> usize {
    h.events.iter().filter(|e| matches!(e, PlayerEvent::TrackFailed { .. })).count()
}

fn notices<'a>(h: &'a Harness, needle: &'a str) -> impl Iterator<Item = &'a String> + 'a {
    h.events.iter().filter_map(move |e| match e {
        PlayerEvent::Notice(text) | PlayerEvent::Error(text) if text.contains(needle) => Some(text),
        _ => None,
    })
}

/// The titles shown as playing, in order, until playback stops or `time` runs out.
fn heard_until_stopped(h: &mut Harness, first: &str, time: Duration) -> Vec<String> {
    let mut heard = vec![first.to_string()];
    let deadline = Instant::now() + time;
    while Instant::now() < deadline && h.state.playback != Playback::Stopped {
        h.settle(Duration::from_millis(20));
        if let Some(now) = h.now()
            && heard.last().map(String::as_str) != Some(now)
        {
            heard.push(now.to_string());
        }
    }
    heard
}

#[test]
fn queueing_right_after_playing_starts_playback() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    // Both requests reach the player in one go, and the engine gets both before decoding.
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
    let first = h.album("Amber Fields");
    h.wait("Alpha 1 to play", |h| {
        h.position.is_some_and(|(_, p)| p > Duration::from_millis(300))
            && h.state.now_playing.as_ref().is_some_and(|now| now.album == first)
    });
    assert_eq!(h.state.queue.track_count, 5);
}

/// An output that takes its time to open, like a device that hangs.
struct SlowOutput {
    inner: NullSink,
    delay: Duration,
}

impl Output for SlowOutput {
    fn prepare(&mut self) -> Result<OutputInfo, OutputError> {
        thread::sleep(std::mem::take(&mut self.delay));
        self.inner.prepare()
    }

    fn start(&mut self, renderer: Renderer, events: OutputEvents) -> Result<(), OutputError> {
        self.inner.start(renderer, events)
    }

    fn pause(&mut self) -> Result<(), OutputError> {
        self.inner.pause()
    }

    fn resume(&mut self) -> Result<(), OutputError> {
        self.inner.resume()
    }

    fn close(&mut self) {
        self.inner.close();
    }
}

#[test]
fn a_start_that_never_sounds_is_reported_instead_of_showing_playing() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let mut options = fixture.options(fixture.config());
    options.output = OutputChoice::Custom(Box::new(SlowOutput {
        inner: NullSink::paced(48_000, 1.0),
        delay: Duration::from_secs(2),
    }));
    options.start_timeout = Duration::from_millis(300);
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("the failed start", |h| notices(h, "did not start").next().is_some());
    h.wait("stopped", |h| h.state.playback == Playback::Stopped);
}

#[test]
fn a_missing_file_while_shuffled_is_skipped_once_and_the_queue_goes_on() {
    require_encoders!();
    for shuffle in [Shuffle::Off, Shuffle::Albums, Shuffle::Tracks] {
        let fixture = Fixture::new(800);
        let mut config = fixture.config();
        config.playback.queue_end = QueueEndPolicy::NextAlbum;
        let mut h = Harness::start(fixture.paced_options(config));
        h.wait_ready();
        fs::remove_file(fixture.flac_root.join("Tin Foxes/1999 - Amber Fields/1-02. Alpha 2.flac")).expect("removed");
        h.player.command(Command::Shuffle(Some(shuffle))).expect("a player command");
        h.player.send(Request::Play(Target::Track(h.track("Alpha 1"))));
        h.wait("Alpha 1", |h| h.now() == Some("Alpha 1"));
        h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
        // After the queue (with Alpha 2 failing), the next album of the view follows.
        h.wait("the next album", |h| h.queue_titles().iter().any(|t| t == "Charlie 1"));
        h.wait("Charlie playing", |h| h.now().is_some_and(|now| now.starts_with("Charlie")));
        assert!(failures(&h) >= 1, "{shuffle:?}: {:?}", h.events);
        let failed = failures(&h);
        h.settle(Duration::from_millis(300));
        assert_eq!(failures(&h), failed, "{shuffle:?}: the broken file is not tried again");
        let ahead = h.state.up_next.len();
        assert!(ahead <= 2, "{shuffle:?}: only Copper Lake is left, not Alpha 2: {ahead}");
        h.player.command(Command::Stop).expect("a player command");
    }
}

#[test]
fn next_album_moves_on_through_a_recently_played_view() {
    require_encoders!();
    let fixture = Fixture::new(300);
    let mut config = fixture.config();
    config.playback.queue_end = QueueEndPolicy::NextAlbum;
    let mut h = Harness::start(fixture.options(config));
    h.wait_ready();
    h.player.command(Command::View("Recently played".into())).expect("a player command");
    h.wait("the view", |h| h.state.view == "Recently played");
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("three albums queued", |h| h.state.queue.albums.len() >= 3);
    let albums: Vec<String> = h.state.queue.albums.iter().take(3).map(|a| a.title.clone()).collect();
    let mut distinct = albums.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), 3, "every album before any comes again: {albums:?}");
    h.player.command(Command::Stop).expect("a player command");
}

#[test]
fn play_next_at_a_track_boundary_plays_every_track_once() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("Alpha 1", |h| h.now() == Some("Alpha 1"));
    let first = h.entry("Alpha 1");
    // The last 140 ms of Alpha 1 is a short window to hit when the machine is slow and
    // position reports come late: if the track has already ended, the enqueue just
    // follows the boundary instead of waiting for a position that never comes. What is
    // asserted below holds either way.
    h.wait("the end of Alpha 1", |h| h.position.is_some_and(|(e, p)| e != first || p >= Duration::from_millis(1_860)));
    h.player.send(Request::Enqueue(Target::Track(h.track("Charlie 1")), Placement::Next));
    // Four tracks of two seconds in real time; a stalled playback ends the wait.
    let heard = heard_until_stopped(&mut h, "Alpha 1", common::patience());
    let mut distinct = heard.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), heard.len(), "nothing plays twice: {heard:?}");
    assert_eq!(heard.len(), 4, "{heard:?}");
    h.wait("every play counted", |h| h.plays_counted() == 4);
}

#[test]
fn a_session_whose_tracks_are_missing_is_kept_until_they_are_back() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("playing", |h| h.position.is_some());
    h.player.shutdown();

    // The cache is gone and the music folders are not there (a drive not mounted).
    let away =
        |path: &Path| path.with_file_name(format!("{}-away", path.file_name().and_then(|n| n.to_str()).unwrap_or("")));
    fs::remove_dir_all(&fixture.cache).expect("cache removed");
    for root in [&fixture.flac_root, &fixture.opus_root] {
        fs::rename(root, away(root)).expect("moved away");
    }
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait("the scan", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    h.wait("the notice", |h| notices(h, "kept until they are back").next().is_some());
    h.player.shutdown();
    let mut store = UserStore::open(&fixture.user_store).expect("store");
    let session = store.load_session().expect("readable").expect("still there");
    assert_eq!(session.queue.entries.len(), 3);

    for root in [&fixture.flac_root, &fixture.opus_root] {
        fs::rename(away(root), root).expect("back");
    }
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait("the restored session", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Paused);
    assert_eq!(h.state.queue.track_count, 3);
}

#[test]
fn a_deliberate_restart_counts_again_and_a_moved_file_does_not() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut config = fixture.config();
    config.playback.previous_restarts_after = Duration::from_millis(500);
    // A play counts after 0.9 s of 3 s: what is left after a move would count again if
    // the move started a new listen.
    config.playback.play_count_fraction = 0.3;
    let mut h = Harness::start(fixture.paced_options(config));
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Blue Harbor"))));
    h.wait("Bravo 1", |h| h.now() == Some("Bravo 1"));
    h.wait("one play", |h| h.plays_counted() == 1);
    // "Previous" after the threshold plays it again from the start: a new listen.
    h.player.command(Command::Previous).expect("a player command");
    let entry = h.entry("Bravo 1");
    h.wait("the restart", |h| h.position.is_some_and(|(e, p)| e == entry && p < Duration::from_millis(500)));
    h.wait("a second play", |h| h.plays_counted() == 2);

    // Its file moves while it plays: it goes on from there, and that is not a new play.
    let old = fixture.flac_root.join("Tin Foxes/2004 - Blue Harbor");
    let new = fixture.flac_root.join("Tin Foxes/2004 - Blue Harbor (remaster)");
    fs::rename(&old, &new).expect("moved");
    let scans = |h: &Harness| h.events.iter().filter(|e| matches!(e, PlayerEvent::LibraryScanned(_))).count();
    let before = scans(&h);
    h.player.send(Request::Rescan);
    h.wait("the rescan", |h| scans(h) > before);
    assert_eq!(h.now(), Some("Bravo 1"), "moved while it plays");
    h.wait("Bravo 2", |h| h.now() == Some("Bravo 2"));
    assert!(h.state.now_playing.as_ref().is_some_and(|now| now.path.starts_with(&new)));
    let counted = h
        .events
        .iter()
        .filter(|e| matches!(e, PlayerEvent::PlayCounted { track, .. } if Some(*track) == h.state.now_playing.as_ref().map(|now| now.track)))
        .count();
    assert_eq!(counted, 0, "Bravo 2 is not counted yet");
    assert_eq!(h.plays_counted(), 2, "the moved Bravo 1 was not counted again: {:?}", h.events);
}

#[test]
fn volume_and_mute_are_kept_and_positions_can_be_read_instead_of_sent() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut options = fixture.paced_options(fixture.config());
    options.position_updates = false;
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.command(Command::Volume(honeyamp_core::command::Change::To(35))).expect("a player command");
    h.player.command(Command::ToggleMute).expect("a player command");
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    let started = Instant::now();
    while h.player.position().is_none_or(|(_, p)| p < Duration::from_millis(500)) {
        assert!(started.elapsed() < common::patience(), "the position advances");
        h.settle(Duration::from_millis(20));
    }
    assert_eq!(h.position, None, "no position updates were sent");
    assert!(h.player.spectrum_tap().sample_rate() > 0, "the spectrum tap follows the output");
    h.player.shutdown();

    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait("the kept volume", |h| h.state.volume == 35 && h.state.muted);
}

#[test]
fn the_volume_reaching_zero_pauses_when_asked_and_rising_does_not_resume() {
    use honeyamp_core::command::Change;
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut config = fixture.config();
    config.playback.pause_at_zero_volume = true;
    let mut h = Harness::start(fixture.paced_options(config));
    h.wait_ready();
    h.player.command(Command::Volume(Change::To(10))).expect("a player command");
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("playing", |h| h.state.playback == Playback::Playing);
    h.player.command(Command::Volume(Change::By(-10))).expect("a player command");
    h.wait("paused at 0", |h| {
        h.state.playback == Playback::Paused && h.state.volume == 0 && h.state.paused_at_zero_volume
    });
    h.player.command(Command::Volume(Change::By(5))).expect("a player command");
    h.wait("louder, still paused", |h| h.state.volume == 5 && !h.state.paused_at_zero_volume);
    h.settle(Duration::from_millis(200));
    assert_eq!(h.state.playback, Playback::Paused, "raising the volume does not resume");
    // Muting is not the volume reaching 0.
    h.player.command(Command::Play).expect("a player command");
    h.player.command(Command::ToggleMute).expect("a player command");
    h.wait("muted, playing", |h| h.state.muted && h.state.playback == Playback::Playing);
    h.player.shutdown();

    // Off by default: the track plays on unheard.
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("playing", |h| h.state.playback == Playback::Playing);
    h.player.command(Command::Volume(Change::To(0))).expect("a player command");
    h.wait("at 0", |h| h.state.volume == 0);
    h.settle(Duration::from_millis(200));
    assert_eq!(h.state.playback, Playback::Playing);
    assert!(!h.state.paused_at_zero_volume);
}

#[test]
fn library_folders_are_added_and_removed_in_the_config_file() {
    require_encoders!();
    let fixture = Fixture::new(300);
    let config_file = fixture.path().join("config.toml");
    let flac = fixture.flac_root.to_string_lossy().into_owned();
    fs::write(&config_file, format!("# mine\n[library]\nroots = [{flac:?}]\n\n[playback]\nqueue_end = \"stop\"\n"))
        .expect("written");
    let mut config = fixture.config();
    config.library.roots = vec![fixture.flac_root.clone()];
    let mut options = fixture.options(config);
    options.config_file = Some(config_file.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    let library_size = |h: &Harness| h.view.as_ref().map_or(0, |view| view.catalog.library().albums.len());
    assert_eq!(library_size(&h), 3);

    let opus = fixture.opus_root.to_string_lossy().into_owned();
    h.player.command(Command::LibraryAdd(opus.clone())).expect("a player command");
    h.wait("the copy in the new folder", |h| library_size(h) == 4);
    h.player.command(Command::LibraryRemove(flac.clone())).expect("a player command");
    h.wait("only the new folder", |h| library_size(h) == 1);
    let text = fs::read_to_string(&config_file).expect("read");
    assert!(text.starts_with("# mine\n") && text.contains("queue_end = \"stop\""), "{text}");
    assert!(text.contains(&opus) && !text.contains(&flac), "{text}");
    h.player.command(Command::LibraryAdd(fixture.path().join("nowhere").to_string_lossy().into_owned())).ok();
    h.wait("a refusal", |h| notices(h, "is not a folder").next().is_some());
}
