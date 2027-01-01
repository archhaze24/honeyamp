//! Automatic cache passes use the same files, progress and stop command as manual ones.

use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::common::{Fixture, Harness};
use honeyamp_core::command::{CacheBuildAction, Command};
use honeyamp_core::config::Config;
use honeyamp_core::net::{Http, HttpError, HttpResponse, NetworkPermissions};
use honeyamp_core::player::{PlayerEvent, Request, SectionKind, Target};
use honeyamp_core::store::UserStore;
use honeyamp_core::task::TaskKind;

fn automatic(h: &Harness, data_saver: bool) {
    h.player.send(Request::AutomaticCaches { enabled: true, on_battery: false, data_saver });
}

fn passes(h: &Harness) -> usize {
    h.tasks.iter().filter(|task| task.kind == TaskKind::CacheBuild && task.finished).count()
}

fn waveforms(fixture: &Fixture) -> usize {
    fs::read_dir(fixture.cache.join("waveforms")).map_or(0, Iterator::count)
}

#[test]
fn setup_releases_local_work_and_only_changed_albums_are_revisited() {
    require_encoders!();
    let fixture = Fixture::new(500);
    let mut options = fixture.options(fixture.config());
    options.permissions = None;
    let mut h = Harness::start(options);
    automatic(&h, false);
    h.wait_ready();
    h.settle(Duration::from_millis(2300));
    assert_eq!(waveforms(&fixture), 0);

    UserStore::open(&fixture.user_store).unwrap().finish_setup(false, false).unwrap();
    h.player.send(Request::ReloadPermissions);
    h.wait("local build after setup with both providers off", |h| passes(h) == 1);
    assert_eq!(waveforms(&fixture), 7);

    h.events.clear();
    h.player.send(Request::Rescan);
    h.wait("unchanged rescan", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    h.settle(Duration::from_millis(2300));
    assert_eq!(passes(&h), 1);

    let track = fixture.flac_root.join("Tin Foxes/2010 - Copper Lake/1-02. Charlie 2.opus");
    fs::rename(&track, track.with_file_name("02 - Charlie 2.opus")).unwrap();
    h.player.send(Request::Rescan);
    h.wait("new waveform for the moved file", |h| passes(h) == 2);
    assert_eq!(waveforms(&fixture), 8);
}

#[derive(Default)]
struct Lyrics {
    requests: Mutex<Vec<String>>,
    fail_first: bool,
}

impl Http for Lyrics {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        let mut requests = self.requests.lock().unwrap();
        requests.push(url.to_owned());
        if self.fail_first && requests.len() == 1 {
            return Ok(HttpResponse { status: 503, body: Vec::new() });
        }
        Ok(HttpResponse { status: 200, body: br#"{"syncedLyrics":"[00:00.10] Cobalt petals"}"#.to_vec() })
    }
}

fn solo() -> (Fixture, Config) {
    let fixture = Fixture::new(500);
    let folder = fixture.path().join("solo");
    fs::create_dir(&folder).unwrap();
    let song = fixture.flac_root.join("Tin Foxes/1999 - Amber Fields/1-01. Alpha 1.flac");
    fs::copy(song, folder.join("01. Alpha 1.flac")).unwrap();
    let mut config = fixture.config();
    config.library.roots = vec![folder];
    config.network.enabled = true;
    (fixture, config)
}

fn open(fixture: &Fixture, config: Config, http: &Arc<Lyrics>, saver: bool) -> Harness {
    let mut options = fixture.options(config);
    options.http = Some(http.clone());
    options.permissions = Some(NetworkPermissions::new(true, false));
    let h = Harness::start(options);
    automatic(&h, saver);
    h
}

#[test]
fn data_saver_defers_granted_lookups_and_manual_build_reuses_the_answer() {
    require_encoders!();
    let (fixture, config) = solo();
    let http = Arc::new(Lyrics::default());
    let mut h = open(&fixture, config.clone(), &http, true);
    h.wait("waveform while saving data", |h| passes(h) == 1);
    assert_eq!(waveforms(&fixture), 1);
    assert!(http.requests.lock().unwrap().is_empty());

    automatic(&h, false);
    h.wait("deferred lyrics", |h| passes(h) == 2);
    h.wait_search("new lyric in search", "cobalt", |r| r.sections.iter().any(|s| s.kind == SectionKind::Lyrics));
    h.player.command(Command::CacheBuild(CacheBuildAction::Start)).unwrap();
    h.wait("manual build after the automatic one", |h| passes(h) == 3);
    h.player.shutdown();

    let mut h = open(&fixture, config, &http, false);
    h.wait("library reopened", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    h.settle(Duration::from_millis(2300));
    assert_eq!(passes(&h), 0);
    let requests = http.requests.lock().unwrap();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(requests[0].starts_with("https://lrclib.net/"));
}

#[test]
fn failed_lookup_waits_across_restarts_but_manual_retry_can_fill_the_gap() {
    require_encoders!();
    let (fixture, config) = solo();
    let http = Arc::new(Lyrics { fail_first: true, ..Lyrics::default() });
    let mut h = open(&fixture, config.clone(), &http, false);
    h.wait("failed background lookup", |h| {
        passes(h) == 1
            && h.events.iter().any(|e| matches!(e, PlayerEvent::Notice(s) if s == "Lyrics · 1 online lookup failed"))
    });
    assert_eq!(http.requests.lock().unwrap().len(), 1);
    h.player.shutdown();

    let mut h = open(&fixture, config, &http, false);
    h.wait("reopened library", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    h.settle(Duration::from_millis(2300));
    assert_eq!(http.requests.lock().unwrap().len(), 1, "restart retried the same failure");
    assert_eq!(passes(&h), 0);
    h.player.command(Command::CacheBuild(CacheBuildAction::Lyrics)).unwrap();
    h.wait_search("manual retry updates search", "cobalt", |r| {
        r.sections.iter().any(|s| s.kind == SectionKind::Lyrics)
    });
    assert_eq!(http.requests.lock().unwrap().len(), 2);
}

#[test]
fn stop_clears_the_automatic_pass_waiting_for_a_quiet_library() {
    require_encoders!();
    let fixture = Fixture::new(500);
    let mut h = Harness::start(fixture.options(fixture.config()));
    h.wait_ready();
    automatic(&h, false);
    h.player.command(Command::CacheBuild(CacheBuildAction::Stop)).unwrap();
    automatic(&h, false);
    h.settle(Duration::from_millis(2300));
    assert_eq!(waveforms(&fixture), 0);
    h.player.command(Command::CacheBuild(CacheBuildAction::Start)).unwrap();
    h.wait("explicit build still works", |h| passes(h) == 1);
    assert_eq!(waveforms(&fixture), 7);
}

#[test]
fn battery_defers_a_large_build_but_the_current_waveform_is_available() {
    require_encoders!();
    let fixture = Fixture::new(500);
    let folder = fixture.path().join("many");
    fs::create_dir(&folder).unwrap();
    let song = fixture.flac_root.join("Tin Foxes/1999 - Amber Fields/1-01. Alpha 1.flac");
    for number in 1..=100 {
        fs::copy(&song, folder.join(format!("{number:03}.flac"))).unwrap();
    }
    let mut config = fixture.config();
    config.library.roots = vec![folder];
    let (options, mut audio) = fixture.manual_options(config);
    let mut h = Harness::start(options);
    h.player.send(Request::AutomaticCaches { enabled: true, on_battery: true, data_saver: false });
    h.wait("all copies scanned", |h| h.view.as_ref().is_some_and(|v| v.catalog.library().tracks.len() == 100));
    h.settle(Duration::from_millis(2300));
    assert_eq!(waveforms(&fixture), 0);
    h.player.send(Request::Play(Target::Track(h.track("Alpha 1"))));
    audio.advance(&mut h, 1);
    h.wait("current waveform on battery", |h| h.waveforms > 0);
    assert_eq!(waveforms(&fixture), 1);
    let building = |h: &Harness| h.tasks.iter().any(|task| task.kind == TaskKind::CacheBuild);
    assert!(!building(&h), "a deferred pass should stay out of the player bar");

    automatic(&h, false);
    h.wait("resume when plugged in", building);
    // The interface sends the current power tier on the first progress report.
    h.player.send(Request::FullPower(true));
    h.wait("finish the resumed build", |h| passes(h) == 1);
    assert_eq!(waveforms(&fixture), 100);
    for task in h.tasks.iter().filter(|task| task.kind == TaskKind::CacheBuild) {
        assert!(task.total.is_none_or(|pending| pending == 99));
    }
}
