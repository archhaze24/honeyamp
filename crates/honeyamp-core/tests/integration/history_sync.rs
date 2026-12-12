//! Listening history exchange between independent player stores.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::common::{Fixture, Harness, ManualPlayback, patience};
use honeyamp_core::command::{Change, Command};
use honeyamp_core::player::{Playback, Request, Target};
use honeyamp_core::store::UserStore;

const TRACK_MS: u32 = 600;

fn last_track(h: &mut Harness, audio: &mut ManualPlayback, title: &str) {
    let before = h.plays_counted();
    h.player.send(Request::Play(Target::Track(h.track(title))));
    audio.advance(h, TRACK_MS as usize);
    h.wait("a counted play", |h| h.plays_counted() == before + 1 && h.state.playback == Playback::Stopped);
}

fn wait_for_files(root: &Path, expected: usize) {
    let deadline = Instant::now() + patience();
    loop {
        let files = fs::read_dir(root.join(".honeyamp/history"))
            .unwrap()
            .flatten()
            .flat_map(|shard| fs::read_dir(shard.path()).unwrap().flatten())
            .filter(|file| file.path().extension().is_some_and(|ext| ext == "json"))
            .count();
        if files == expected {
            return;
        }
        assert!(Instant::now() < deadline, "expected {expected} plays, saw {files}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn broken_startup_config_pauses_sync_until_reload_and_respects_an_explicit_stop() {
    require_encoders!();
    let fixture = Fixture::new(TRACK_MS);
    let root = &fixture.flac_root;
    let store = UserStore::open(&fixture.user_store).unwrap();
    store.set_setting("history_sync.root", root.to_str().unwrap()).unwrap();
    drop(store);
    for stop in [false, true] {
        let fallback = honeyamp_core::config::Config::after_load_error();
        let (mut h, _audio) = Harness::start_manual(&fixture, fallback);
        h.wait("initial scan", |h| {
            h.events.iter().any(|e| matches!(e, honeyamp_core::player::PlayerEvent::LibraryScanned(_)))
        });
        assert!(!h.state.ui.network);
        assert!(h.state.history_sync.root.is_none());
        if stop {
            h.player.send(Request::HistorySync(None));
        }
        let mut config = fixture.config();
        config.network.enabled = false;
        h.player.send(Request::SetConfig(Box::new(config)));
        h.wait("applied config", |h| h.state.library_roots.contains(root));
        assert_eq!(h.state.history_sync.root.as_ref(), (!stop).then_some(root));
        h.player.shutdown();
    }
}

#[test]
fn a_locked_store_never_enables_network_or_loses_the_first_synced_play() {
    require_encoders!();
    let fixture = Fixture::new(TRACK_MS);
    let root = &fixture.flac_root;
    let store = UserStore::open(&fixture.user_store).unwrap();
    store.set_setting("network", "false").unwrap();
    store.set_setting("volume", "27").unwrap();
    store.set_setting("muted", "true").unwrap();
    store.set_setting("history_sync.root", root.to_str().unwrap()).unwrap();
    drop(store);
    let lock = rusqlite::Connection::open(&fixture.user_store).unwrap();
    lock.execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE;").unwrap();
    let mut config = fixture.config();
    config.network.enabled = true;
    let (mut options, mut audio) = fixture.manual_options(config);
    options.restore_session = false;
    let mut h = Harness::start(options);
    h.wait_ready();
    assert!(!h.state.ui.network, "the preference is still unreadable");
    assert!(h.state.muted);
    last_track(&mut h, &mut audio, "Alpha 3");
    drop(lock);
    h.wait("saved preferences", |h| h.state.volume == 27 && h.state.history_sync.status == "On");
    assert!(h.state.muted);
    assert!(!h.state.ui.network);
    wait_for_files(root, 1);
}

#[test]
fn disabling_sync_survives_shutdown_when_the_database_stays_locked() {
    require_encoders!();
    let fixture = Fixture::new(TRACK_MS);
    let root = &fixture.flac_root;
    let store = UserStore::open(&fixture.user_store).unwrap();
    store.set_setting("history_sync.root", root.to_str().unwrap()).unwrap();
    drop(store);
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("sync enabled", |h| h.state.history_sync.status == "On");
    let lock = rusqlite::Connection::open(&fixture.user_store).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    h.player.send(Request::HistorySync(None));
    h.wait("sync paused", |h| h.state.history_sync.status == "Off");
    h.player.shutdown();
    drop(lock);

    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    assert_eq!(h.state.history_sync.status, "Off");
    last_track(&mut h, &mut audio, "Alpha 3");
    h.player.send(Request::HistorySync(Some(root.clone())));
    h.wait("explicit opt-in", |h| h.state.history_sync.status == "On");
    last_track(&mut h, &mut audio, "Bravo 2");
    h.player.shutdown();
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("restored opt-in", |h| h.state.history_sync.status == "On");
    wait_for_files(root, 1);
}

#[test]
fn two_players_exchange_new_plays_without_copying_preferences_or_old_history() {
    require_encoders!();
    let fixture = Fixture::new(TRACK_MS);
    let root = &fixture.flac_root;
    let enable = Request::HistorySync(Some(root.clone()));
    let (mut a, mut audio_a) = Harness::start_manual(&fixture, fixture.config());
    a.wait_ready();
    assert_eq!(a.state.history_sync.status, "Off");
    last_track(&mut a, &mut audio_a, "Alpha 3");
    assert!(!root.join(".honeyamp").exists());
    a.player.send(enable.clone());
    a.wait("first journal scan", |h| h.state.history_sync.status == "On");
    a.player.command(Command::Volume(Change::By(-30))).unwrap();
    last_track(&mut a, &mut audio_a, "Bravo 2");
    wait_for_files(root, 1);

    let (mut options, mut audio_b) = fixture.manual_options(fixture.config());
    options.cache_dir = fixture.path().join("second-cache");
    options.user_store = fixture.path().join("second.sqlite");
    let second = options.user_store.clone();
    let mut b = Harness::start(options);
    b.wait_ready();
    b.player.send(enable);
    b.wait("imported journal", |h| h.state.history_sync.status == "On");
    assert_eq!(b.state.volume, 100);
    b.wait_search("imported recent listening", "", |response| {
        response
            .sections
            .first()
            .is_some_and(|section| section.hits.len() == 1 && section.hits[0].title == "Blue Harbor")
    });
    last_track(&mut b, &mut audio_b, "Charlie 2");
    wait_for_files(root, 2);
    b.player.shutdown();
    a.player.send(Request::Rescan);
    a.wait_search("the other player's album", "", |response| {
        response.sections.iter().flat_map(|s| &s.hits).any(|hit| hit.title == "Copper Lake")
    });
    a.player.shutdown();

    let first = UserStore::open(&fixture.user_store).unwrap().recent_plays(10).unwrap();
    let second = UserStore::open(&second).unwrap().recent_plays(10).unwrap();
    assert_eq!(first.len(), 3);
    assert_eq!(second.len(), 2);
    assert!(second.iter().all(|play| first.contains(play)));
}

#[test]
fn offline_plays_wait_for_the_same_confirmed_root_and_removing_it_disables_sync() {
    require_encoders!();
    let fixture = Fixture::new(TRACK_MS);
    let root = fixture.flac_root.with_file_name("offline");
    let mut config = fixture.config();
    let (mut h, mut audio) = Harness::start_manual(&fixture, config.clone());
    h.wait_ready();
    let enable = Request::HistorySync(Some(root.clone()));
    h.player.send(enable.clone());
    h.sync_playback();
    assert_eq!(h.state.history_sync.status, "Off", "unconfigured folder");
    config.library.roots.push(root.clone());
    h.player.send(Request::SetConfig(Box::new(config.clone())));
    h.player.send(enable.clone());
    h.wait("offline status", |h| h.state.history_sync.status == "Waiting for folder");
    assert_eq!(h.state.library_roots, config.library.resolved_roots());
    last_track(&mut h, &mut audio, "Bravo 2");
    h.player.shutdown();
    assert!(!root.exists());

    // A trailing separator in the config still names the confirmed folder.
    let with_separator = root.join("");
    *config.library.roots.last_mut().unwrap() = with_separator.clone();
    let (mut h, _audio) = Harness::start_manual(&fixture, config.clone());
    h.wait_ready();
    assert!(h.state.history_sync.root.is_some());
    h.wait("restored sync", |h| h.state.history_sync.status == "Waiting for folder");
    assert_eq!(h.state.history_sync.root.as_ref(), Some(&root));
    h.player.send(Request::HistorySync(None));
    h.wait("sync disabled", |h| h.state.history_sync.status == "Off");
    fs::create_dir(&root).unwrap();
    h.player.send(Request::HistorySync(Some(fixture.opus_root.clone())));
    h.wait("a different folder", |h| h.state.history_sync.status == "On");
    wait_for_files(&fixture.opus_root, 0);
    assert!(!root.join(".honeyamp").exists());
    h.player.send(Request::HistorySync(Some(with_separator)));
    h.wait("the original folder", |h| {
        h.state.history_sync.status == "On" && h.state.history_sync.root.as_ref() == Some(&root)
    });
    wait_for_files(&root, 1);
    h.player.send(Request::SetConfig(Box::new(fixture.config())));
    h.wait("removed root", |h| h.state.history_sync.status == "Off");
    assert!(!h.state.library_roots.contains(&root));
    h.player.shutdown();
    let (mut h, _audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    assert_eq!(h.state.history_sync.status, "Off");
}

#[test]
fn history_sync_recovers_from_a_partial_file_and_imports_it_once() {
    require_encoders!();
    let fixture = Fixture::new(TRACK_MS);
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let track = h.track("Alpha 1").to_string();
    let album = h.album("Amber Fields").to_string();
    let id = "ab".repeat(16);
    let shard = fixture.flac_root.join(".honeyamp/history/ab");
    fs::create_dir_all(&shard).unwrap();
    let file = shard.join(format!("{id}.json"));
    fs::write(&file, "{").unwrap();
    let enable = Request::HistorySync(Some(fixture.flac_root.clone()));
    h.player.send(enable.clone());
    h.wait("partial history file", |h| h.state.history_sync.status == "Needs attention");
    let record = serde_json::json!({
        "version": 1,
        "event": {
            "id": id, "track_key": track, "album_key": album, "started_at_ms": 1000, "heard_ms": 500
        }
    });
    fs::write(&file, record.to_string()).unwrap();
    fs::copy(&file, shard.join(format!("{id}.sync-conflict-123.json"))).unwrap();
    h.player.send(enable);
    h.wait("history sync resumed", |h| h.state.history_sync.status == "On");
    h.player.shutdown();
    assert_eq!(UserStore::open(&fixture.user_store).unwrap().track_play_count(&track).unwrap(), 1);
}
