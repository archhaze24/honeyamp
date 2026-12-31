//! The player end to end over a generated library: playback, the queue, gain, play
//! counting, the session, rescans and search.

use crate::common;

use std::fs;
use std::process::Command as Process;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use common::{Fixture, Harness, LYRIC, LYRIC_MS};
use honeyamp_audio::loudness::db_to_linear;
use honeyamp_audio::output::{FileSink, NullSink};
use honeyamp_audio::{WavFormat, waveform_peaks};
use honeyamp_core::browse::{GroupKey, UnitKey};
use honeyamp_core::command::{
    CacheBuildAction, Change, Command, FilterOrder, Instrumental, LyricsChoice, LyricsFetchScope, LyricsSync,
    LyricsVisual, PowerSetting, Switch, Zoom,
};
use honeyamp_core::config::{Config, OutputDelaySetting};
use honeyamp_core::gain::{GainMode, GainSetting};
use honeyamp_core::library::{AlbumKey, ArtistKey, TrackKey};
use honeyamp_core::net::{ArtistWish, Http, HttpError, HttpResponse};
use honeyamp_core::player::{
    LyricsSource, OutputChoice, Playback, PlayerEvent, PlayerOptions, Request, SectionKind, Target, UiSettings,
};
use honeyamp_core::queue::{Cursor, Placement, QueueEndPolicy, Shuffle};
use honeyamp_core::store::{BrowseState, UserStore, WindowFrame};

#[test]
fn merge_data_command_imports_into_the_running_player() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let source = dir.path().join("another machine #1.sqlite");
    let remote = UserStore::open(&source).expect("source");
    remote.set_setting("ui.waveform", "false").expect("waveform setting");
    remote.set_setting("volume", "5").expect("remote volume");
    remote.set_lyric_offset("remote track", 100).expect("offset");
    drop(remote);
    let local = dir.path().join("local.sqlite");
    let store = UserStore::open(&local).expect("local");
    store.set_setting("volume", "42").expect("local volume");
    drop(store);

    let options = honeyamp_core::player::PlayerOptions::with_paths(
        honeyamp_core::config::Config::default(),
        dir.path().join("cache"),
        local.clone(),
    );
    let mut h = Harness::start(options);
    let command = honeyamp_core::command::parse(&format!("merge-data {}", source.display())).expect("command");
    h.player.command(command).expect("player command");
    h.wait("merge notice and updated preferences", |h| {
        !h.state.ui.waveform
            && h.events.iter().any(|e| matches!(e, PlayerEvent::Notice(text) if text.contains("1 lyric offsets")))
    });
    assert_eq!(h.state.volume, 42);
    let report = h.player.merge_data(source).recv_timeout(common::patience()).expect("merge reply").expect("merge");
    assert!(report.contains("0 lyric offsets"), "{report}");
    h.player.shutdown();
    assert_eq!(UserStore::open(&local).expect("store").lyric_offset("remote track").expect("offset"), 100);
}

#[test]
fn external_session_pauses_the_queue_until_explicit_resume() {
    require_encoders!();
    let fixture = Fixture::new(2000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 75);
    h.wait("Alpha 1", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Playing);
    h.player.send(Request::ExternalSession(Some(42)));
    h.wait("handover", |h| h.state.external_session == Some(42) && h.state.playback == Playback::Paused);
    let queue = h.state.queue.clone();
    let errors = h.events.len();
    h.player.send(Request::Play(Target::Album(h.album("Blue Harbor"))));
    h.player.send(Request::ResumeLibrary(None));
    h.player.send(Request::Counted(Command::Next, 2));
    h.player.send(Request::Command(Command::Play));
    h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
    h.player.send(Request::Command(Command::QueueClear));
    h.player.send(Request::Command(Command::Shuffle(Some(Shuffle::Tracks))));
    h.wait("refused local playback and edits", |h| {
        h.events[errors..].iter().filter(|e| matches!(e, PlayerEvent::Error(_))).count() >= 7
    });
    h.player.send(Request::ExternalSession(None));
    h.wait("released", |h| h.state.external_session.is_none());
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.state.queue, queue);
    let before = h.state.clone();
    h.player.command(Command::Play).expect("resume");
    audio.advance(&mut h, 25);
    h.wait("same track", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Playing);
    assert!(Arc::ptr_eq(&before.queue, &h.state.queue));
    assert!(Arc::ptr_eq(&before.up_next, &h.state.up_next));
    h.player.shutdown();
}

#[test]
fn plays_an_album_and_counts_every_track() {
    require_encoders!();
    let fixture = Fixture::new(400);
    let mut h = Harness::start(fixture.options(fixture.config()));
    h.wait_ready();
    // Album A lies in both roots; it is shown once, from the root listed first.
    let view = h.view.clone().expect("a view");
    let library = view.catalog.library();
    assert_eq!(library.albums.len(), 4, "the library has both copies");
    let titles: Vec<&str> = view.albums().filter_map(|id| library.album(id)).map(|a| a.title.as_str()).collect();
    assert_eq!(titles, ["Amber Fields", "Blue Harbor", "Copper Lake"]);
    let amber = h.album("Amber Fields");
    h.player.send(Request::Play(Target::Album(amber)));
    let chosen = view.catalog.album(amber).and_then(|id| library.album_dir(id)).expect("album A");
    assert!(chosen.starts_with(&fixture.flac_root), "{chosen:?}");
    h.wait("the album to play out", |h| h.plays_counted() == 3 && h.state.playback == Playback::Stopped);
    assert!(h.state.now_playing.is_none(), "the queue has run out");
    assert!(h.events.iter().all(|e| !matches!(e, PlayerEvent::TrackFailed { .. })), "{:?}", h.events);
    h.player.shutdown();

    let store = UserStore::open(&fixture.user_store).expect("the store");
    assert_eq!(store.album_play_count(&amber.to_string()).expect("count"), 3);
    assert_eq!(store.track_play_counts().expect("counts").len(), 3);
}

#[test]
fn a_missing_last_file_reported_early_does_not_stop_the_next_album() {
    require_encoders!();
    let fixture = Fixture::new(800);
    let mut config = fixture.config();
    config.playback.queue_end = QueueEndPolicy::NextAlbum;
    let (mut options, mut audio) = fixture.manual_options(config);
    // The engine tries the final file before the penultimate track starts.
    options.engine.buffer = Duration::from_secs(3);
    let mut h = Harness::start(options);
    h.wait_ready();
    fs::remove_file(fixture.flac_root.join("Tin Foxes/1999 - Amber Fields/1-03. Alpha 3.flac")).expect("removed");
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 800);
    assert_eq!(h.now(), Some("Alpha 2"));
    audio.advance(&mut h, 800);
    h.sync_playback();
    assert_eq!(h.events.iter().filter(|e| matches!(e, PlayerEvent::TrackFailed { .. })).count(), 1);
    assert_eq!(h.now(), Some("Bravo 1"));
}

#[test]
fn the_queue_continues_with_the_next_album_of_the_view() {
    require_encoders!();
    let fixture = Fixture::new(300);
    let mut config = fixture.config();
    config.playback.queue_end = QueueEndPolicy::NextAlbum;
    let mut h = Harness::start(fixture.options(config));
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Blue Harbor"))));
    // After Blue Harbor comes Copper Lake, then round to Amber Fields.
    h.wait("Copper Lake", |h| h.queue_titles().iter().any(|t| t == "Charlie 2"));
    h.wait("Amber Fields", |h| h.queue_titles().iter().any(|t| t == "Alpha 1"));
    let titles = h.queue_titles();
    assert_eq!(titles[..6], ["Bravo 1", "Bravo 2", "Charlie 1", "Charlie 2", "Alpha 1", "Alpha 2"]);
    h.player.command(Command::Stop).expect("a player command");
    h.player.command(Command::QueueClear).expect("a player command");
    h.wait("an empty queue", |h| h.state.queue.track_count == 0 && h.state.playback == Playback::Stopped);
    assert!(h.state.can_advance, "next can still pick the first album");
}

#[test]
fn selection_plays_only_the_chosen_tracks_and_counts_them() {
    require_encoders!();
    let fixture = Fixture::new(400);
    let mut h = Harness::start(fixture.options(fixture.config()));
    h.wait_ready();
    let chosen = h.track("Alpha 2");
    h.player.send(Request::Selection(vec![Target::Track(chosen)], None));
    h.wait("selected track to finish", |h| h.plays_counted() == 1 && h.state.playback == Playback::Stopped);
    assert_eq!(h.queue_titles(), ["Alpha 2"]);
    assert!(!h.state.can_advance, "the only song has ended");
    let first = h.track("Alpha 1");
    h.player.send(Request::Selection(vec![Target::Track(first), Target::Track(chosen)], None));
    h.wait("selected pair to finish", |h| h.plays_counted() == 3 && h.state.playback == Playback::Stopped);
    assert_eq!(h.queue_titles(), ["Alpha 1", "Alpha 2"]);
    h.player.shutdown();
    let store = UserStore::open(&fixture.user_store).expect("the store");
    let counts = store.track_play_counts().expect("counts");
    assert_eq!(counts.len(), 2);
    assert_eq!(counts.get(&first.to_string()), Some(&1));
    assert_eq!(counts.get(&chosen.to_string()), Some(&2));
}

#[test]
fn selection_preserves_album_and_track_order_and_rejects_stale_items() {
    require_encoders!();
    let fixture = Fixture::new(5_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    let amber = Target::Album(h.album("Amber Fields"));
    let blue = Target::Album(h.album("Blue Harbor"));
    let copper = Target::Album(h.album("Copper Lake"));
    h.player.send(Request::Selection(vec![blue.clone(), copper], None));
    h.wait("selected albums", |h| h.now() == Some("Bravo 1") && h.state.playback == Playback::Playing);
    assert_eq!(h.queue_titles(), ["Bravo 1", "Bravo 2", "Charlie 1", "Charlie 2"]);
    assert_eq!(h.state.gain.expect("gain").mode, GainMode::Album);
    let playing = h.entry("Bravo 1");
    let second = Target::Track(h.track("Alpha 2"));
    let third = Target::Track(h.track("Alpha 3"));
    let missing_album = Target::Album(AlbumKey::from_names("missing", "missing"));
    let missing_track = Target::Track(TrackKey::from_names("missing", "missing", 1, None, "missing"));
    h.player.send(Request::Selection(vec![], None));
    h.player.send(Request::Selection(vec![amber.clone(), missing_album], None));
    h.player.send(Request::Selection(vec![second.clone(), missing_track], Some(Placement::Next)));
    h.player.send(Request::Selection(vec![blue.clone(), Target::Year(2020)], Some(Placement::End)));
    h.player.send(Request::Selection(vec![Target::Year(2020)], None));
    h.wait("rejected selections", |h| {
        h.events.iter().filter(|e| matches!(e, PlayerEvent::Notice(text) if text.contains("selection"))).count() == 5
    });
    assert_eq!(h.queue_titles(), ["Bravo 1", "Bravo 2", "Charlie 1", "Charlie 2"]);
    h.player.send(Request::Selection(vec![second.clone(), third.clone()], Some(Placement::Next)));
    h.player.send(Request::Selection(vec![amber], Some(Placement::End)));
    h.wait("queued selections", |h| h.state.queue.track_count == 9);
    assert_eq!(
        h.queue_titles(),
        ["Bravo 1", "Alpha 2", "Alpha 3", "Bravo 2", "Charlie 1", "Charlie 2", "Alpha 1", "Alpha 2", "Alpha 3"]
    );
    assert_eq!(h.entry("Bravo 1"), playing);
    assert_eq!(h.now(), Some("Bravo 1"));
    h.player.command(Command::Next).expect("next");
    h.wait("first selected track", |h| h.now() == Some("Alpha 2"));
    assert_eq!(h.state.gain.expect("gain").mode, GainMode::Track);
    h.player.send(Request::Selection(vec![third, blue, second], None));
    h.wait("mixed selection", |h| h.now() == Some("Alpha 3"));
    assert_eq!(h.queue_titles(), ["Alpha 3", "Bravo 1", "Bravo 2", "Alpha 2"]);
    h.player.command(Command::Next).expect("next");
    h.wait("whole album inside selection", |h| h.now() == Some("Bravo 1"));
    assert_eq!(h.state.gain.expect("gain").mode, GainMode::Album);
}

#[test]
fn removing_a_range_across_albums_advances_once_and_keeps_other_occurrences() {
    require_encoders!();
    let fixture = Fixture::new(5_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    let albums = ["Amber Fields", "Blue Harbor", "Amber Fields"].map(|name| Target::Album(h.album(name)));
    h.player.send(Request::Selection(albums.to_vec(), None));
    h.wait("all three blocks", |h| h.state.queue.track_count == 8 && h.now() == Some("Alpha 1"));
    let entries: Vec<_> = h.state.queue.albums.iter().flat_map(|album| album.tracks.iter().map(|t| t.entry)).collect();
    h.player.send(Request::Remove(entries[..4].to_vec()));
    h.wait("advance to the first surviving song", |h| h.now() == Some("Bravo 2"));
    assert_eq!(h.queue_titles(), ["Bravo 2", "Alpha 1", "Alpha 2", "Alpha 3"]);
    assert_eq!(h.entry("Alpha 1"), entries[5]);
}

#[test]
fn counted_steps_keep_pause_and_only_restart_once() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut config = fixture.config();
    config.playback.previous_restarts_after = Duration::from_millis(500);
    config.playback.queue_end = QueueEndPolicy::NextAlbum;
    let mut h = Harness::start(fixture.paced_options(config));
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("Alpha 1", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Playing);
    h.player.command(Command::Pause).expect("pause");
    h.wait("paused", |h| h.state.playback == Playback::Paused);
    h.player.send(Request::Counted(Command::Next, 3));
    h.wait("across the album boundary", |h| h.now() == Some("Bravo 1") && h.state.playback == Playback::Paused);
    h.player.command(Command::Seek(Change::To(1_000))).expect("seek");
    let bravo = h.entry("Bravo 1");
    h.sync_playback();
    assert_eq!(
        h.player.position(),
        Some((bravo, Duration::from_secs(1))),
        "state {:?}, latest {:?}",
        h.state.position,
        h.position
    );
    h.player.send(Request::Counted(Command::Previous, 3));
    h.wait("restart, then back twice", |h| h.now() == Some("Alpha 2") && h.state.playback == Playback::Paused);
    h.player.send(Request::Counted(Command::Previous, 9999));
    h.wait("clamp to the first song", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Paused);
    assert_eq!(h.plays_counted(), 0);

    h.player.send(Request::Counted(Command::Zoom(Zoom::In), 9999));
    h.wait("maximum zoom", |h| h.state.ui.zoom == UiSettings::MAX_ZOOM);
    h.player.send(Request::Counted(Command::Zoom(Zoom::Out), 3));
    h.wait("three zoom steps", |h| h.state.ui.zoom == UiSettings::MAX_ZOOM - 3 * UiSettings::ZOOM_STEP);
    h.player.command(Command::View("3".into())).expect("third view");
    h.wait("third view", |h| h.state.view == "Years");
    h.player.send(Request::Counted(Command::PreviousView, 2));
    h.wait("first view", |h| h.state.view == "Albums");
}

#[test]
fn transport_queueing_and_gain() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut config = fixture.config();
    config.playback.previous_restarts_after = Duration::from_millis(1_500);
    let mut h = Harness::start(fixture.paced_options(config));
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("Alpha 1", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Playing);
    let gain = h.state.gain.expect("gain");
    assert_eq!(gain.mode, GainMode::Album);
    assert!((gain.db - -6.0).abs() < 0.01, "{gain:?}");

    // Play next and add to the end.
    h.player.send(Request::Enqueue(Target::Track(h.track("Bravo 1")), Placement::Next));
    h.player.send(Request::Enqueue(Target::Album(h.album("Copper Lake")), Placement::End));
    h.wait("the queue to change", |h| h.state.queue.track_count == 6);
    assert_eq!(h.queue_titles(), ["Alpha 1", "Bravo 1", "Alpha 2", "Alpha 3", "Charlie 1", "Charlie 2"]);

    h.player.command(Command::Next).expect("a player command");
    h.wait("Bravo 1", |h| h.now() == Some("Bravo 1"));
    let gain = h.state.gain.expect("gain");
    assert_eq!(gain.mode, GainMode::Track, "a track queued alone plays with its track gain");
    // -768 / 256 = -3 dB plus the 5 dB R128 offset is +2 dB: below the cap for a track
    // whose peak is not known yet.
    assert!((gain.db - 2.0).abs() < 1e-9, "{gain:?}");
    assert!(!gain.missing_tags);

    // Previous in the first seconds goes back; later it restarts the track.
    h.player.command(Command::Previous).expect("a player command");
    h.wait("back to Alpha 1", |h| h.now() == Some("Alpha 1"));
    let alpha = h.entry("Alpha 1");
    h.wait("2 s into Alpha 1", |h| h.position.is_some_and(|(e, p)| e == alpha && p > Duration::from_secs(2)));
    h.player.command(Command::Previous).expect("a player command");
    h.wait("Alpha 1 again from the start", |h| {
        h.position.is_some_and(|(e, p)| e == alpha && p < Duration::from_millis(800))
    });
    assert_eq!(h.now(), Some("Alpha 1"));

    // Removing a track of Amber Fields makes it incomplete: track gain from then on.
    h.player.send(Request::Remove(vec![h.entry("Alpha 3")]));
    h.wait("Alpha 3 removed", |h| h.state.queue.track_count == 5);
    assert_eq!(h.state.gain.expect("gain").mode, GainMode::Track);

    // Shuffling tracks means track gain too; jumping plays the entry.
    h.player.command(Command::Shuffle(Some(Shuffle::Tracks))).expect("a player command");
    h.player.send(Request::JumpTo(h.entry("Charlie 1")));
    h.wait("Charlie 1", |h| h.now() == Some("Charlie 1") && h.state.shuffle == Shuffle::Tracks);
    let gain = h.state.gain.expect("gain");
    assert_eq!(gain.mode, GainMode::Track);
    assert!(gain.missing_tags, "Copper Lake has no gain tags");

    h.player.command(Command::Pause).expect("a player command");
    h.wait("paused", |h| h.state.playback == Playback::Paused);
    h.player.command(Command::Volume(Change::By(-30))).expect("a player command");
    h.player.command(Command::ToggleMute).expect("a player command");
    h.wait("volume and mute", |h| h.state.volume == 70 && h.state.muted);
    assert!(h.player.command(Command::TogglePanel(honeyamp_core::command::Panel::Left)).is_err());
}

/// The gain of the tone of the test files with its peak known: the tone peaks at about
/// 3000 / 32768 of full scale, so about 20.8 dB fit (Opus moves the peak a little).
fn fits_the_tone(db: f64) -> bool {
    (19.5..22.0).contains(&db)
}

#[test]
fn a_quiet_opus_track_uses_its_measured_peak_on_replay() {
    require_tools!("ffmpeg", "opusenc");
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = dir.path().join("music");
    fs::create_dir(&root).expect("music folder");
    let pcm = dir.path().join("tone.wav");
    let opus = root.join("Tone.opus");
    common::run(
        Process::new("ffmpeg")
            .args(["-loglevel", "error", "-f", "lavfi", "-i", "sine=sample_rate=48000:duration=2", "-ac", "2"])
            .arg(&pcm),
    );
    common::run(
        Process::new("opusenc")
            .args([
                "--quiet",
                "--title",
                "Tone",
                "--artist",
                "Sine",
                "--album",
                "Tones",
                "--comment",
                "R128_TRACK_GAIN=7680",
            ])
            .arg(&pcm)
            .arg(&opus),
    );
    let options = || {
        let mut config = Config::default();
        config.library.roots = vec![root.clone()];
        config.playback.max_gain_without_peak_db = 0.0;
        config.playback.gain = GainSetting::Track;
        let mut options = PlayerOptions::with_paths(config, dir.path().join("cache"), dir.path().join("data.sqlite"));
        options.watch = false;
        options.search_threads = Some(2);
        options.waveform_buckets = 64;
        options
    };
    let mut paced = options();
    paced.output = OutputChoice::Custom(Box::new(NullSink::paced(48_000, 1.0)));
    let mut h = Harness::start(paced);
    let has_album = |h: &Harness| h.view.as_ref().is_some_and(|view| view.albums().next().is_some());
    h.wait("the tone's album", has_album);
    let tone = h.track("Tone");
    h.player.send(Request::Play(Target::Track(tone)));
    h.wait("Tone", |h| h.now() == Some("Tone") && h.state.playback == Playback::Playing);
    let gain = h.state.gain.expect("gain");
    assert_eq!(gain.mode, GainMode::Track);
    assert_eq!(gain.db, 0.0, "no peak known under the strict cap: {gain:?}");

    // Its waveform measures the peak while it plays, and the playing track keeps its gain:
    // a change now would be heard.
    h.wait("the waveform", |h| h.waveforms >= 1);
    h.player.command(Command::Pause).expect("a player command");
    h.wait("paused", |h| h.state.playback == Playback::Paused);
    assert_eq!(h.state.gain.expect("gain").db, 0.0);

    // Replay the same queue entry. The level shown is the limited gain the engine gets.
    let entry = h.entry("Tone");
    h.player.command(Command::Stop).expect("a player command");
    h.wait("stopped", |h| h.state.playback == Playback::Stopped);
    h.player.command(Command::Play).expect("a player command");
    h.wait("Tone again", |h| h.now() == Some("Tone") && h.state.playback == Playback::Playing);
    assert_eq!(h.entry("Tone"), entry);
    let gain = h.state.gain.expect("gain");
    let raw = waveform_peaks(&opus, 1, &AtomicBool::new(false)).expect("decoded peak");
    let peak = f64::from(raw.min[0].abs().max(raw.max[0].abs()));
    assert!(gain.db > 0.0 && gain.db < 35.0, "{gain:?}");
    assert!((peak * db_to_linear(gain.db) - 1.0).abs() < 1e-6, "{peak}, {gain:?}");
    h.player.shutdown();

    // A new run uses the cached peak from its first sample. FileSink captures float audio
    // before device limiting or integer conversion can hide a clipped peak.
    let rendered = dir.path().join("rendered.wav");
    let mut captured = options();
    captured.output = OutputChoice::Custom(Box::new(FileSink::new(&rendered, 48_000, WavFormat::F32)));
    let mut h = Harness::start(captured);
    h.wait("the tone's album", has_album);
    h.player.command(Command::Volume(Change::To(100))).expect("a player command");
    h.player.send(Request::Play(Target::Track(tone)));
    h.wait("Tone to play out", |h| h.plays_counted() == 1 && h.state.playback == Playback::Stopped);
    h.player.shutdown();
    let wav = fs::read(rendered).expect("rendered WAV");
    assert_eq!(&wav[36..40], b"data");
    let samples = wav[44..].as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes);
    let output_peak = samples.map(f32::abs).fold(0.0, f32::max);
    assert!((0.95..=1.0).contains(&output_peak), "rendered peak {output_peak}");
}

#[test]
fn album_gain_uses_the_album_peak_once_every_track_was_measured() {
    require_encoders!();
    let fixture = Fixture::new(1_000);
    let mut config = fixture.config();
    config.playback.preamp_db = 25.0;
    let mut h = Harness::start(fixture.paced_options(config));
    h.wait_ready();
    let blue = h.album("Blue Harbor");
    h.player.send(Request::Play(Target::Album(blue)));
    h.wait("Bravo 1", |h| h.now() == Some("Bravo 1") && h.state.playback == Playback::Playing);
    let gain = h.state.gain.expect("gain");
    assert_eq!(gain.mode, GainMode::Album);
    assert_eq!(gain.db, 6.0, "{gain:?}");
    // The second track of the album was decided with the first: one level for the album.
    h.wait("Bravo 2", |h| h.now() == Some("Bravo 2"));
    assert_eq!(h.state.gain.expect("gain").db, 6.0);
    h.wait("both waveforms and the end", |h| h.waveforms >= 2 && h.state.playback == Playback::Stopped);

    h.player.send(Request::Play(Target::Album(blue)));
    h.wait("Bravo 1 again", |h| h.now() == Some("Bravo 1") && h.state.playback == Playback::Playing);
    let gain = h.state.gain.expect("gain");
    assert_eq!(gain.mode, GainMode::Album);
    assert!(fits_the_tone(gain.db), "{gain:?}");
}

#[test]
fn the_output_delay_correction_is_kept_per_device() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    assert_eq!(h.state.output.device, None);
    assert_eq!(h.state.output.setting, OutputDelaySetting::Auto);
    // No device yet: nothing to keep a correction for.
    h.player.set_output_delay_correction(Change::By(100));
    h.wait("a notice", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::Notice(text) if text.contains("delay"))));

    h.player.send(Request::Play(Target::Track(h.track("Alpha 1"))));
    h.wait("a device", |h| h.state.output.device.is_some());
    let device = h.state.output.device.clone().expect("a device");
    assert_eq!(h.state.output.reported, None, "the null sink reports no latency");
    h.player.set_output_delay_correction(Change::By(150));
    h.player.set_output_delay_correction(Change::By(-30));
    h.wait("the correction", |h| h.state.output.correction_ms == 120);
    assert_eq!(h.state.output.delay, Duration::from_millis(120));
    // Clamped either way.
    h.player.set_output_delay_correction(Change::To(-90_000));
    h.wait("the clamped correction", |h| h.state.output.correction_ms == -2_000);
    assert_eq!(h.state.output.delay, Duration::ZERO, "never before the sound was rendered");
    h.player.set_output_delay_correction(Change::To(120));
    h.wait("the correction again", |h| h.state.output.correction_ms == 120);
    h.player.shutdown();

    // The next run finds it for the same device once that device plays.
    let store = UserStore::open(&fixture.user_store).expect("the store");
    assert_eq!(store.output_delay_correction(&device).expect("read"), 120);
    drop(store);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    h.player.send(Request::Play(Target::Track(h.track("Alpha 1"))));
    h.wait("the kept correction", |h| h.state.output.device.is_some() && h.state.output.correction_ms == 120);
    assert_eq!(h.state.output.delay, Duration::from_millis(120));
    h.player.shutdown();

    // A fixed delay in the config replaces the report and the correction.
    let mut config = fixture.config();
    config.playback.output_delay = OutputDelaySetting::Fixed(250);
    let mut h = Harness::start(fixture.paced_options(config));
    h.wait_ready();
    assert_eq!(h.state.output.delay, Duration::from_millis(250));
    h.player.send(Request::Play(Target::Track(h.track("Alpha 1"))));
    h.wait("the device", |h| h.state.output.device.is_some());
    assert_eq!(h.state.output.correction_ms, 120, "kept, for when the config says auto again");
    assert_eq!(h.state.output.delay, Duration::from_millis(250));
    let mut auto = fixture.config();
    auto.playback.output_delay = OutputDelaySetting::Auto;
    h.player.send(Request::SetConfig(Box::new(auto)));
    h.wait("auto again", |h| h.state.output.delay == Duration::from_millis(120));
}

#[test]
fn seeking_over_a_track_does_not_count_it() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    h.player.send(Request::Play(Target::Track(h.track("Charlie 2"))));
    h.wait("Charlie 2", |h| h.now() == Some("Charlie 2") && h.position.is_some());
    // Half of 3 s counts; jumping to 2.5 s leaves only 0.5 s to hear.
    h.player.command(Command::Seek(Change::To(2_500))).expect("a player command");
    h.wait("the end of the queue", |h| h.state.playback == Playback::Stopped);
    h.settle(Duration::from_millis(200));
    assert_eq!(h.plays_counted(), 0, "{:?}", h.events);

    // Played through, the same track counts.
    h.player.send(Request::Play(Target::Track(h.track("Charlie 2"))));
    h.wait("a play", |h| h.plays_counted() == 1);
}

#[test]
fn seeking_a_stopped_song_prepares_the_position_without_playing() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.command(Command::Seek(Change::To(500))).expect("seek with no song");
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Stopped);
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 100);
    let entry = h.entry("Alpha 1");
    h.player.command(Command::Stop).expect("stop");
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Stopped);
    h.player.command(Command::Seek(Change::To(1_200))).expect("seek");
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.player.position(), Some((entry, Duration::from_millis(1200))));
    h.player.command(Command::Play).expect("resume");
    audio.advance(&mut h, 200);
    assert_eq!(h.player.position(), Some((entry, Duration::from_millis(1400))));
    assert_eq!(h.plays_counted(), 0);
}

#[test]
fn a_seek_before_the_device_is_available_survives_a_restart() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    audio.set_unavailable(true);
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Paused);
    h.player.send(Request::SaveSession);
    for change in [Change::To(1000), Change::By(200)] {
        h.player.command(Command::Seek(change)).expect("seek");
        h.sync_playback();
    }
    assert_eq!(h.state.position, Duration::from_millis(1200));
    h.player.shutdown();
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("session restored", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Paused);
    assert_eq!(h.state.position, Duration::from_millis(1200));
    h.player.command(Command::Play).expect("resume");
    audio.advance(&mut h, 200);
    assert_eq!(h.player.position(), Some((h.entry("Alpha 1"), Duration::from_millis(1400))));
}

#[test]
fn quick_device_controls_are_applied_in_order() {
    require_encoders!();
    let fixture = Fixture::new(3000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.player.command(Command::PlayPause).expect("pause before output opens");
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Paused);
    for command in [Command::Play, Command::PlayPause, Command::PlayPause, Command::Pause, Command::Play] {
        h.player.command(command).expect("transport");
    }
    audio.advance(&mut h, 250);
    assert_eq!(h.player.position(), Some((h.entry("Alpha 1"), Duration::from_millis(250))));
}

#[test]
fn correcting_output_latency_does_not_take_back_heard_time() {
    require_encoders!();
    let fixture = Fixture::new(3000);
    let mut config = fixture.config();
    config.playback.output_delay = OutputDelaySetting::Auto;
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    h.player.set_position_visible(false);
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.sync_playback();
    let frames = 40 * common::FRAMES_PER_MS;
    assert_eq!(audio.pull_without_sync(frames).frames, frames);
    let first = h.player.progress().unwrap();
    assert_eq!(first.position, Duration::from_millis(40));
    h.player.set_output_delay_correction(Change::To(100));
    h.sync_playback();
    let corrected = h.player.progress().unwrap();
    assert_eq!(corrected.position, Duration::ZERO);
    assert_eq!(corrected.listen, first.listen);

    h.player.set_position_visible(true);
    h.sync_playback();
    assert_eq!(h.player.progress().unwrap().listen, first.listen);
}

#[test]
fn background_progress_reads_the_output_without_counting_a_seek_as_music() {
    require_encoders!();
    let fixture = Fixture::new(3000);
    let mut config = fixture.config();
    config.playback.output_delay = OutputDelaySetting::Fixed(0);
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    h.player.set_position_visible(false);
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.sync_playback();
    let id = h.player.progress().unwrap().listen.unwrap().0;

    // Read without a command or a timer giving the player a chance to refresh.
    let advance = |audio: &mut common::ManualPlayback| {
        let frames = 40 * common::FRAMES_PER_MS;
        assert_eq!(audio.pull_without_sync(frames).frames, frames);
    };
    advance(&mut audio);
    let first = h.player.progress().unwrap();
    assert_eq!(first.position, Duration::from_millis(40));
    assert_eq!(first.listen, Some((id, first.position)));

    h.player.command(Command::Seek(Change::To(1200))).unwrap();
    h.sync_playback();
    let speed = honeyamp_audio::PlaybackSpeed { tempo: 1.5, pitch_semitones: 0.0 };
    h.player.send(Request::Sound { profiles: Default::default(), speed });
    h.sync_playback();
    advance(&mut audio);
    let after = h.player.progress().unwrap();
    assert_eq!(after.position, Duration::from_millis(1260));
    assert_eq!(after.listen, Some((id, Duration::from_millis(80))));
    assert_eq!(h.player.progress().unwrap().listen, after.listen);

    h.player.set_position_visible(true);
    h.sync_playback();
    assert_eq!(h.player.progress().unwrap().listen, after.listen);
    assert_eq!(h.position, Some((after.entry, after.position)));

    h.player.set_position_visible(false);
    h.sync_playback();
    advance(&mut audio);
    let at_loss = h.player.progress().unwrap();
    audio.set_unavailable(true);
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Paused);
    h.player.set_position_visible(true);
    h.sync_playback();
    assert_eq!(h.player.progress().unwrap().listen, at_loss.listen);
    assert_eq!(h.player.progress().unwrap().position, at_loss.position);
}

#[test]
fn output_delay_never_credits_the_end_of_the_previous_repeat() {
    use honeyamp_audio::PlaybackSpeed;
    use honeyamp_core::queue::Repeat;

    require_encoders!();
    let fixture = Fixture::new(3000);
    let mut config = fixture.config();
    config.playback.output_delay = OutputDelaySetting::Fixed(250);
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    for tempo in [1.0, 1.6] {
        for repeat in [Repeat::All, Repeat::One] {
            h.player.command(Command::Repeat(Some(repeat))).unwrap();
            let speed = PlaybackSpeed { tempo, pitch_semitones: -2.0 };
            h.player.send(Request::Sound { profiles: Default::default(), speed });
            h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
            h.sync_playback();
            let target = 3000 - (500.0 * tempo) as i64;
            h.player.command(Command::Seek(Change::To(target))).unwrap();
            h.sync_playback();
            let first = h.player.progress().unwrap();
            let counted = h.plays_counted();

            // The decoder has started the next play. The output is still 150 ms
            // away from it, even when both plays refer to the same queue entry.
            audio.advance(&mut h, 600);
            h.settle(Duration::from_millis(100));
            h.sync_playback();
            let old = h.player.progress().unwrap();
            assert_eq!(old.entry, first.entry);
            assert!(old.listen.is_none_or(|(id, _)| id == first.listen.unwrap().0), "{repeat:?}, {tempo}: {old:?}");
            assert_eq!(h.plays_counted(), counted);

            audio.advance(&mut h, 300);
            h.settle(Duration::from_millis(100));
            h.sync_playback();
            let next = h.player.progress().unwrap();
            assert_eq!(first.entry == next.entry, repeat == Repeat::One);
            let (id, heard) = next.listen.unwrap();
            assert_ne!(id, first.listen.unwrap().0);
            assert!(next.position.as_millis().abs_diff((tempo * 150.0) as u128) <= 1, "{next:?}");
            assert!(heard.as_millis().abs_diff(150) <= 1, "{next:?}");
            assert_eq!(h.plays_counted(), counted);
        }
    }
}

#[test]
fn repeated_device_loss_keeps_one_listen() {
    require_encoders!();
    let fixture = Fixture::new(3000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    for elapsed in [600, 1200, 1800, 2400] {
        audio.advance(&mut h, 600);
        audio.set_unavailable(true);
        h.sync_playback();
        assert_eq!(h.state.playback, Playback::Paused);
        h.player.command(Command::Play).expect("retry");
        h.sync_playback();
        assert_eq!(h.state.playback, Playback::Paused);
        assert_eq!(h.player.position(), Some((h.entry("Alpha 1"), Duration::from_millis(elapsed))));
        audio.set_unavailable(false);
        h.player.command(Command::Play).expect("resume");
        h.sync_playback();
        assert_eq!(h.state.playback, Playback::Playing);
    }
    audio.advance(&mut h, 900);
    assert_eq!(h.now(), Some("Alpha 2"));
    assert_eq!(h.plays_counted(), 1, "{:?}", h.events);
}

#[test]
fn rapid_relative_seeks_start_from_the_last_requested_position() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 500);
    h.player.command(Command::Pause).expect("pause");
    h.sync_playback();
    for change in [Change::To(1000), Change::By(500), Change::By(-200), Change::By(100)] {
        h.player.command(Command::Seek(change)).expect("seek");
    }
    h.sync_playback();
    assert_eq!(h.state.position, Duration::from_millis(1400));
    audio.set_unavailable(true);
    h.sync_playback();
    for change in [Change::By(-2000), Change::By(300), Change::By(200)] {
        h.player.command(Command::Seek(change)).expect("seek without a device");
    }
    h.sync_playback();
    assert_eq!(h.state.position, Duration::from_millis(500));
    audio.set_unavailable(false);
    h.player.command(Command::Play).expect("resume");
    audio.advance(&mut h, 100);
    assert_eq!(h.player.position(), Some((h.entry("Alpha 1"), Duration::from_millis(600))));
}

#[test]
fn the_session_keeps_a_seek_while_paused_after_a_save() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 500);
    h.player.command(Command::Pause).expect("pause");
    h.sync_playback();
    h.player.send(Request::SaveSession);
    h.player.command(Command::Seek(Change::To(1_200))).expect("seek");
    h.sync_playback();
    assert_eq!(h.state.position, Duration::from_millis(1_200));
    h.player.shutdown();

    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("session restored", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Paused);
    assert_eq!(h.state.position, Duration::from_millis(1_200));
}

#[test]
fn stopping_a_saved_song_clears_its_position_on_restart() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 750);
    h.player.command(Command::Pause).expect("pause");
    h.sync_playback();
    assert_eq!(h.state.position, Duration::from_millis(750));
    h.player.send(Request::SaveSession);
    h.player.command(Command::Stop).expect("stop");
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Stopped);
    assert_eq!(h.state.position, Duration::ZERO);
    h.player.shutdown();

    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("session restored", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Paused);
    assert_eq!(h.state.position, Duration::ZERO);
    h.player.command(Command::Play).expect("play");
    audio.advance(&mut h, 150);
    assert_eq!(h.player.position(), Some((h.entry("Alpha 1"), Duration::from_millis(150))));
}

#[test]
fn seeking_the_audible_track_cannot_skip_part_of_its_successor() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let mut config = fixture.config();
    config.playback.output_delay = OutputDelaySetting::Fixed(250);
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 1_000);
    let before = h.state.clone();
    audio.advance(&mut h, 1_100);
    assert!(Arc::ptr_eq(&before.queue, &h.state.queue));
    assert!(Arc::ptr_eq(&before.up_next, &h.state.up_next));
    assert_eq!(h.state.up_next.first(), Some(&h.entry("Alpha 2")));
    assert_eq!(h.state.upcoming_count + 1, before.upcoming_count);
    let audible = (h.entry("Alpha 1"), Duration::from_millis(1_850));
    assert_eq!(h.player.position(), Some(audible));
    for change in [Change::To(1_000), Change::By(500)] {
        h.player.command(Command::Seek(change)).unwrap();
        h.sync_playback();
        assert_eq!(h.now(), Some("Alpha 1"));
        assert_eq!(h.player.position(), Some(audible));
    }
    audio.advance(&mut h, 250);
    assert_eq!(h.now(), Some("Alpha 2"));
    assert_eq!(h.state.queue.current, Some(h.entry("Alpha 2")));
    assert_eq!(&h.state.up_next[..], &before.up_next[1..]);
    let next = (h.entry("Alpha 2"), Duration::from_millis(100));
    assert_eq!(h.player.position(), Some(next));
    h.player.seek_for(audible.0, Change::To(1_200));
    h.sync_playback();
    assert_eq!(h.player.position(), Some(next));
    h.player.seek_for(next.0, Change::To(500));
    h.sync_playback();
    assert_eq!(h.player.position(), Some((next.0, Duration::from_millis(500))));
}

#[test]
fn the_session_keeps_the_audible_track_during_a_delayed_shuffled_transition() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let mut config = fixture.config();
    config.playback.output_delay = OutputDelaySetting::Fixed(250);
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    h.player.command(Command::Shuffle(Some(Shuffle::Tracks))).expect("shuffle");
    h.player.send(Request::Play(Target::Track(h.track("Alpha 3"))));
    audio.advance(&mut h, 1_000);
    let before = h.state.clone();
    audio.advance(&mut h, 1_100);
    assert!(Arc::ptr_eq(&before.queue, &h.state.queue));
    assert!(Arc::ptr_eq(&before.up_next, &h.state.up_next));
    assert_eq!(h.now(), Some("Alpha 3"));
    assert_eq!(h.player.position(), Some((h.entry("Alpha 3"), Duration::from_millis(1_850))));
    h.player.shutdown();

    let mut store = UserStore::open(&fixture.user_store).expect("store");
    let session = store.load_session().expect("load").expect("session");
    assert_eq!(session.queue.shuffle, Shuffle::Tracks);
    assert_eq!(session.queue.order[0], 2);
    assert_eq!(session.queue.cursor, Cursor::At(0));
    assert_eq!(session.position, Duration::from_millis(1_850));
}

#[test]
fn the_session_is_restored_paused_and_stale_tracks_are_dropped() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    h.player.send(Request::Play(Target::Track(h.track("Alpha 2"))));
    h.wait("Alpha 2", |h| h.now() == Some("Alpha 2"));
    h.player.command(Command::Seek(Change::To(1_200))).expect("a player command");
    let alpha = h.entry("Alpha 2");
    h.wait("past the seek", |h| h.position.is_some_and(|(e, p)| e == alpha && p > Duration::from_millis(1_300)));
    h.player.shutdown();

    // Alpha 3 disappears from both roots while the player is not running.
    for root in [&fixture.flac_root, &fixture.opus_root] {
        let album = root.join("Tin Foxes/1999 - Amber Fields");
        let file = fs::read_dir(&album)
            .expect("album")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| path.file_name().is_some_and(|name| name.to_string_lossy().contains("Alpha 3")))
            .expect("Alpha 3");
        fs::remove_file(file).expect("removed");
    }

    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait("the restored session", |h| h.now() == Some("Alpha 2") && h.state.playback == Playback::Paused);
    assert!(h.state.position >= Duration::from_millis(1_200), "{:?}", h.state.position);
    h.wait("the stale track to go", |h| h.state.queue.track_count == 2);
    assert_eq!(h.queue_titles(), ["Alpha 1", "Alpha 2"]);
    assert!(
        h.events.iter().any(|e| matches!(e, PlayerEvent::Notice(text) if text.contains("no longer in the library")))
    );
    h.player.command(Command::Play).expect("a player command");
    h.wait("playing on", |h| h.state.playback == Playback::Playing && h.position.is_some());
}

#[test]
fn a_rescan_maps_the_queue_to_moved_files() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Blue Harbor"))));
    h.wait("Bravo 1", |h| h.now() == Some("Bravo 1"));
    h.player.command(Command::Pause).expect("a player command");
    let old = fixture.flac_root.join("Tin Foxes/2004 - Blue Harbor");
    let new = fixture.flac_root.join("Tin Foxes/2004 - Blue Harbor (remaster)");
    fs::rename(&old, &new).expect("moved");
    let scans = |h: &Harness| h.events.iter().filter(|e| matches!(e, PlayerEvent::LibraryScanned(_))).count();
    let before = scans(&h);
    h.player.send(Request::Rescan);
    h.wait("the rescan", |h| scans(h) > before);
    assert_eq!(h.queue_titles(), ["Bravo 1", "Bravo 2"], "the entries stay, matched by their keys");
    // Whether the engine gave up on the vanished file meanwhile depends on its buffers;
    // either way, playing goes on from the new location.
    if h.state.playback != Playback::Paused {
        h.player.send(Request::JumpTo(h.entry("Bravo 1")));
    } else {
        h.player.command(Command::Play).expect("a player command");
    }
    let entry = h.entry("Bravo 1");
    h.wait("playing from the new file", |h| {
        h.position.is_some_and(|(e, p)| e == entry && p > Duration::from_millis(500))
            && h.state.now_playing.as_ref().is_some_and(|now| now.path.starts_with(&new))
    });
}

#[test]
fn search_results_play_albums_tracks_and_lyric_lines() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    h.wait_search("an index with lyrics", "violet wat", |r| r.sections.iter().any(|s| s.kind == SectionKind::Lyrics));

    h.player.search("amber");
    h.wait("album results", |h| h.search.as_ref().is_some_and(|r| r.query == "amber"));
    let response = h.search.clone().expect("results");
    let albums = response.sections.iter().find(|s| s.kind == SectionKind::Albums).expect("albums");
    assert_eq!(albums.hits.len(), 1, "one copy of the album is indexed");
    assert_eq!(albums.hits[0].title, "Amber Fields");
    h.player.send(Request::Play(albums.hits[0].target.clone()));
    h.wait("Alpha 1", |h| h.now() == Some("Alpha 1"));

    h.player.search("bravo 2");
    h.wait("track results", |h| h.search.as_ref().is_some_and(|r| r.query == "bravo 2"));
    let response = h.search.clone().expect("results");
    let tracks = response.sections.iter().find(|s| s.kind == SectionKind::Tracks).expect("tracks");
    assert_eq!(tracks.hits[0].title, "Bravo 2");
    // Shift+Enter: queued alone at the end.
    h.player.send(Request::Enqueue(tracks.hits[0].target.clone(), Placement::End));
    h.wait("Bravo 2 queued", |h| h.queue_titles().last().is_some_and(|t| t == "Bravo 2"));
    // Enter: its album from it.
    h.player.send(Request::Play(tracks.hits[0].target.clone()));
    h.wait("Bravo 2 playing", |h| h.now() == Some("Bravo 2") && h.state.queue.track_count == 2);

    h.player.search("violet wat");
    h.wait("lyric results", |h| h.search.as_ref().is_some_and(|r| r.query == "violet wat"));
    let response = h.search.clone().expect("results");
    let lines = response.sections.iter().find(|s| s.kind == SectionKind::Lyrics).expect("lyrics");
    assert_eq!(lines.hits[0].title, LYRIC);
    // Enter: the track from its start.
    let before = h.state.now_playing.as_ref().map(|now| now.entry);
    h.player.send(Request::Play(lines.hits[0].target.clone()));
    h.wait("Bravo 1 from the start", |h| {
        h.state.now_playing.as_ref().is_some_and(|now| now.title == "Bravo 1" && Some(now.entry) != before)
    });
    assert!(h.state.position < Duration::from_millis(LYRIC_MS), "{:?}", h.state.position);
    // Command+Enter: from the line.
    let before = h.state.now_playing.as_ref().map(|now| now.entry);
    h.player.send(Request::PlayFromLine(lines.hits[0].target.clone()));
    h.wait("Bravo 1 again", |h| h.state.now_playing.as_ref().is_some_and(|now| Some(now.entry) != before));
    assert!(h.state.position >= Duration::from_millis(LYRIC_MS), "{:?}", h.state.position);
    h.wait("Bravo 1 from the line", |h| {
        let entry = h.state.now_playing.as_ref().filter(|now| now.title == "Bravo 1").map(|now| now.entry);
        entry.is_some() && h.position.is_some_and(|(e, p)| Some(e) == entry && p >= Duration::from_millis(LYRIC_MS))
    });
    h.wait("its lyrics", |h| h.lyrics.as_ref().is_some_and(|l| l.lines.len() == 2));
    let lyrics = h.lyrics.clone().expect("lyrics");
    assert_eq!(lyrics.line_at(Duration::from_millis(LYRIC_MS)), Some(1));

    // The lyric offset moves the lines and is kept.
    h.player.command(Command::LyricsOffset(Change::By(250))).expect("a player command");
    h.wait("shifted lyrics", |h| h.lyrics.as_ref().is_some_and(|l| l.offset_ms == 250));
    assert_eq!(h.lyrics.as_ref().expect("lyrics").lines[1].time, Duration::from_millis(LYRIC_MS + 250));
    h.wait("a waveform", |h| h.waveforms > 0);

    // An empty query: the recent listening, the playing track first.
    h.player.search("");
    h.wait("recent listening", |h| h.search.as_ref().is_some_and(|r| r.query.is_empty()));
    let response = h.search.clone().expect("results");
    assert_eq!(response.sections.len(), 1);
    assert_eq!(response.sections[0].kind, SectionKind::Recent);
    assert_eq!(response.sections[0].hits[0].title, "Bravo 1");
}

#[test]
fn playlist_tab_cycles_restores_and_leaves_when_disabled() {
    require_encoders!();
    let fixture = Fixture::new(300);
    let mut config = fixture.config();
    config.views.truncate(1);
    let mut h = Harness::start(fixture.options(config.clone()));
    h.wait_ready();
    h.player.command(Command::PreviousView).expect("wrap to playlists");
    h.wait("playlist tab", |h| {
        h.state.view == "Playlists" && h.view.as_ref().is_some_and(|view| view.name == "Playlists")
    });
    h.player.command(Command::NextView).expect("wrap to albums");
    h.wait("album tab", |h| h.state.view == "Albums");
    h.player.command(Command::View("2".into())).expect("playlist number");
    h.wait("playlist tab by number", |h| h.state.view == "Playlists");
    h.player.send(Request::SaveBrowseState(BrowseState {
        view: "Playlists".into(),
        selected: None,
        open_album: None,
        open_group: None,
        track_cursor: None,
        scroll: 0.0,
        focus: "grid".into(),
    }));
    h.player.shutdown();

    let mut h = Harness::start(fixture.options(config.clone()));
    h.wait_ready();
    assert_eq!(h.state.view, "Playlists");
    config.library.playlists = false;
    h.player.send(Request::SetConfig(Box::new(config.clone())));
    h.wait("disabled playlists", |h| h.state.view == "Albums");
    h.player.shutdown();

    let mut h = Harness::start(fixture.options(config));
    h.wait_ready();
    assert_eq!(h.state.view, "Albums");
    assert_eq!(h.state.browse, None);
}

#[test]
fn the_view_is_filtered_as_typed_and_follows_the_view() {
    require_encoders!();
    let fixture = Fixture::new(300);
    let mut h = Harness::start(fixture.options(fixture.config()));
    h.wait_ready();
    h.wait_search("an index with lyrics", "violet wat", |r| r.sections.iter().any(|s| s.kind == SectionKind::Lyrics));

    h.player.filter("violet");
    h.wait("the filter", |h| h.filter.as_ref().is_some_and(|f| f.text == "violet" && f.complete));
    let filter = h.filter.clone().expect("a filter");
    assert_eq!(filter.view_generation, h.view.as_ref().expect("a view").generation);
    assert_eq!(filter.units.len(), 1);
    let album = &filter.units[0].albums[0];
    assert_eq!(album.key, h.album("Blue Harbor"));
    assert!(album.by_lyrics() && !album.name);

    // Another view, chosen by its number: the filter follows.
    h.player.command(Command::View("2".into())).expect("a player command");
    h.wait("the artists, filtered", |h| {
        let generation = h.view.as_ref().map(|view| view.generation);
        h.state.view == "Artists"
            && h.filter.as_ref().is_some_and(|f| f.complete && Some(f.view_generation) == generation)
    });
    let filter = h.filter.clone().expect("a filter");
    assert_eq!(filter.units.len(), 1);
    assert!(matches!(filter.units[0].key, UnitKey::Group(GroupKey::Artist(_))));

    h.player.filter("");
    h.wait("no filter", |h| h.filter.as_ref().is_some_and(|f| !f.active && f.units.is_empty()));

    // What was played lately answers an empty search.
    h.player.send(Request::Play(Target::Album(h.album("Copper Lake"))));
    h.wait("the album to play out", |h| h.plays_counted() == 2 && h.state.playback == Playback::Stopped);
    h.player.search("");
    h.wait("recent listening", |h| h.search.as_ref().is_some_and(|r| r.query.is_empty() && !r.sections.is_empty()));
    let recent = &h.search.as_ref().expect("results").sections[0];
    assert_eq!(recent.kind, SectionKind::Recent);
    assert_eq!(recent.hits[0].target, Target::Album(h.album("Copper Lake")));
}

#[test]
fn next_and_previous_album_skip_by_albums() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("Alpha 1", |h| h.now() == Some("Alpha 1"));
    // Paused, the tracks never end by themselves and each one stays "just started":
    // what follows depends on the commands alone, not on how fast a loaded machine
    // gets to them (the tracks are 3 s long, as long as "previous" restarts within).
    h.player.command(Command::Pause).expect("a player command");
    h.wait("paused", |h| h.state.playback == Playback::Paused);
    h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
    h.player.send(Request::Enqueue(Target::Album(h.album("Copper Lake")), Placement::End));
    h.wait("three albums queued", |h| h.queue_titles().last().is_some_and(|title| title.starts_with("Charlie")));
    h.player.command(Command::NextAlbum).expect("a player command");
    h.wait("Bravo 1", |h| h.now() == Some("Bravo 1"));
    h.player.command(Command::Next).expect("a player command");
    h.wait("Bravo 2", |h| h.now() == Some("Bravo 2"));
    // A later track of the album: back to its first track.
    h.player.command(Command::PreviousAlbum).expect("a player command");
    h.wait("Bravo 1 again", |h| h.now() == Some("Bravo 1"));
    // At its first track, just started: the album before.
    h.player.command(Command::PreviousAlbum).expect("a player command");
    h.wait("Alpha 1 again", |h| h.now() == Some("Alpha 1"));
    h.player.command(Command::NextAlbum).expect("a player command");
    h.player.command(Command::NextAlbum).expect("a player command");
    h.wait("Charlie 1", |h| h.now() == Some("Charlie 1"));
}

/// Answers like LRCLIB, from memory: synced lyrics for "Charlie 1", nothing for the rest.
#[derive(Default)]
struct FakeLrclib {
    asked: Mutex<Vec<String>>,
    queried: Condvar,
}

impl FakeLrclib {
    fn wait_for(&self, title: &str) {
        let asked = self.asked.lock().unwrap();
        let (asked, _) = self
            .queried
            .wait_timeout_while(asked, common::patience(), |urls| !urls.iter().any(|url| url.contains(title)))
            .unwrap();
        assert!(asked.iter().any(|url| url.contains(title)), "{asked:?}");
    }
}

impl Http for FakeLrclib {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        self.asked.lock().expect("lock").push(url.to_string());
        self.queried.notify_all();
        let body = if url.contains("track_name=Charlie%201") {
            r#"{"trackName":"Charlie 1","artistName":"Tin Foxes","syncedLyrics":"[00:00.10] From the web\n[00:00.20] Second"}"#
        } else if url.contains("/api/search") {
            "[]"
        } else {
            return Ok(HttpResponse { status: 404, body: br#"{"code":404}"#.to_vec() });
        };
        Ok(HttpResponse { status: 200, body: body.as_bytes().to_vec() })
    }
}

fn open_lyric_query(h: &Harness, text: &str) {
    h.player.search(text);
    h.player.filter(text);
}

/// Keep both queries open across changes. Reissuing either here would hide a missed refresh.
fn wait_lyric_query(h: &mut Harness, text: &str, target: Option<Target>) {
    h.wait(text, |h| {
        let Some(results) = h.search.as_ref().filter(|r| r.query == text) else { return false };
        let Some(filter) = h.filter.as_ref().filter(|f| f.text == text && f.complete) else { return false };
        let hit = results.sections.iter().find(|s| s.kind == SectionKind::Lyrics).and_then(|s| s.hits.first());
        let track = filter.units.iter().find_map(|unit| unit.first_lyric()).map(|(_, track)| {
            track.line.map_or(Target::Track(track.key), |time| Target::LyricLine { track: track.key, time })
        });
        hit.map(|hit| &hit.target) == target.as_ref() && track == target
    });
}

fn write_cached_lyrics(fixture: &Fixture, track: TrackKey, mut answer: serde_json::Value) -> std::path::PathBuf {
    let dir = fixture.cache.join("lyrics-lrclib");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}.json", track.to_string().replacen(':', "-", 1)));
    answer["version"] = 1.into();
    answer["source"] = "lrclib".into();
    answer["fetched_at"] = 1.into();
    fs::write(&file, answer.to_string()).unwrap();
    file
}

#[test]
fn cached_lyrics_work_offline_with_offsets_and_plain_text() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let mut config = fixture.config();
    config.network.enabled = false;
    let (mut h, _) = Harness::start_manual(&fixture, config.clone());
    h.wait_ready();
    let timed = h.track("Charlie 1");
    let plain = h.track("Charlie 2");
    h.player.shutdown();
    write_cached_lyrics(
        &fixture,
        timed,
        serde_json::json!({
            "outcome":"synced", "synced":"[offset:200]\n[00:00.90] Magnolias\n[00:01.50] Magnolias"
        }),
    );
    write_cached_lyrics(&fixture, plain, serde_json::json!({"outcome":"plain", "plain":"Marigolds"}));
    UserStore::open(&fixture.user_store).unwrap().set_lyric_offset(&timed.to_string(), 250).unwrap();

    // No HTTP client. The old cache and tags are the only sources available.
    let (mut h, mut audio) = Harness::start_manual(&fixture, config.clone());
    h.wait_ready();
    let query = "magnolias album:\"Copper Lake\"";
    open_lyric_query(&h, query);
    let target = Target::LyricLine { track: timed, time: Duration::from_millis(700) };
    wait_lyric_query(&mut h, query, Some(target.clone()));
    h.player.send(Request::PlayFromLine(target));
    audio.advance(&mut h, 1);
    h.wait("selected cached line", |h| h.lyrics.as_ref().is_some_and(|l| l.track == timed));
    assert_eq!(h.lyrics.as_ref().unwrap().lines[0].time, Duration::from_millis(950));
    assert_eq!(h.player.position(), Some((h.entry("Charlie 1"), Duration::from_millis(951))));

    open_lyric_query(&h, "marigolds");
    wait_lyric_query(&mut h, "marigolds", Some(Target::Track(plain)));
    h.player.send(Request::PlayFromLine(Target::Track(plain)));
    audio.advance(&mut h, 1);
    h.wait("cached plain text", |h| h.lyrics.as_ref().is_some_and(|l| l.track == plain && !l.is_synced()));
    assert_eq!(h.player.position(), Some((h.entry("Charlie 2"), Duration::from_millis(1))));
    config.playback.synced_lyrics_only = true;
    h.player.send(Request::SetConfig(Box::new(config.clone())));
    wait_lyric_query(&mut h, "marigolds", None);
    config.playback.synced_lyrics_only = false;
    h.player.send(Request::SetConfig(Box::new(config)));
    wait_lyric_query(&mut h, "marigolds", Some(Target::Track(plain)));
}

#[test]
fn cached_lyrics_follow_manual_fetch_and_cache_removal() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let (mut h, _) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let track = h.track("Charlie 1");
    h.player.shutdown();
    let file = write_cached_lyrics(
        &fixture,
        track,
        serde_json::json!({
            "outcome":"synced", "synced":"[00:00.40] Magnolias", "checked_lyricsfile":true
        }),
    );
    let http = Arc::new(FakeLrclib::default());
    let (mut options, mut audio) = fixture.manual_options(fixture.config());
    options.http = Some(http.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    open_lyric_query(&h, "magnolias");
    wait_lyric_query(&mut h, "magnolias", Some(Target::LyricLine { track, time: Duration::from_millis(400) }));
    assert!(http.asked.lock().unwrap().is_empty());
    h.player.send(Request::Play(Target::Track(track)));
    audio.advance(&mut h, 1);
    h.wait("old cached answer", |h| h.lyrics.as_ref().is_some_and(|l| l.lines[0].text == "Magnolias"));
    h.player.command(Command::LyricsFetch(LyricsFetchScope::Current)).unwrap();
    wait_lyric_query(&mut h, "magnolias", None);
    open_lyric_query(&h, "from the web");
    wait_lyric_query(&mut h, "from the web", Some(Target::LyricLine { track, time: Duration::from_millis(100) }));
    h.player.command(Command::Network(Switch::Off)).unwrap();
    h.sync_playback();
    fs::remove_file(file).unwrap();
    h.player.send(Request::Rescan);
    wait_lyric_query(&mut h, "from the web", None);
    h.wait("deleted cache entry also leaves the panel", |h| h.lyrics.is_none());
}

#[test]
fn cached_lyrics_survive_a_file_move_and_leave_with_the_track() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let (mut h, _) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let track = h.track("Charlie 1");
    let target = Target::LyricLine { track, time: Duration::from_millis(400) };
    write_cached_lyrics(
        &fixture,
        track,
        serde_json::json!({
            "outcome":"synced", "synced":"[00:00.40] Magnolias"
        }),
    );
    h.player.command(Command::Rescan).unwrap();
    open_lyric_query(&h, "magnolias");
    wait_lyric_query(&mut h, "magnolias", Some(target.clone()));
    let generation = h.search.as_ref().unwrap().generation;
    let original = fixture.flac_root.join("Tin Foxes/2010 - Copper Lake/1-01. Charlie 1.opus");
    let moved = original.with_file_name("Moved.opus");
    fs::rename(original, &moved).unwrap();
    h.player.command(Command::Rescan).unwrap();
    h.wait("new index after move", |h| h.search.as_ref().is_some_and(|r| r.generation > generation));
    wait_lyric_query(&mut h, "magnolias", Some(target));
    fs::remove_file(moved).unwrap();
    h.player.command(Command::Rescan).unwrap();
    h.wait("track removed", |h| h.view.as_ref().is_some_and(|v| v.catalog.track(track).is_none()));
    wait_lyric_query(&mut h, "magnolias", None);
    assert!(h.view.as_ref().unwrap().catalog.track(h.track("Charlie 2")).is_some());
}

#[test]
fn cached_lyrics_refresh_both_queries_when_a_bulk_build_finishes() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let http = Arc::new(FakeLrclib::default());
    let (mut options, _) = fixture.manual_options(fixture.config());
    options.http = Some(http.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    h.wait_search("initial lyrics", "violet wat", |r| r.sections.iter().any(|s| s.kind == SectionKind::Lyrics));
    let track = h.track("Charlie 1");
    // All but one track are complete so the build needs just one request.
    for other in &h.view.as_ref().unwrap().catalog.library().tracks {
        if other.key != track {
            write_cached_lyrics(
                &fixture,
                other.key,
                serde_json::json!({
                    "outcome":"lyricsfile",
                    "lyricsfile":{"version":"1.0", "metadata":{"title":"A","artist":"B"},
                        "lines":[{"text":"Complete","start_ms":0}]}
                }),
            );
        }
    }
    open_lyric_query(&h, "from the web");
    wait_lyric_query(&mut h, "from the web", None);
    h.player.command(Command::CacheBuild(CacheBuildAction::Lyrics)).unwrap();
    wait_lyric_query(&mut h, "from the web", Some(Target::LyricLine { track, time: Duration::from_millis(100) }));
    assert_eq!(http.asked.lock().unwrap().len(), 1);
    h.player.send(Request::EstimateCaches);
    h.wait("recent bulk fallback is not requested again", |h| {
        h.estimate.as_ref().is_some_and(|e| e.lyrics_missing == 0)
    });
}

#[test]
fn plain_lyrics_are_searchable_without_a_seek_and_give_way_to_synced_lyrics() {
    require_encoders!();
    let fixture =
        Fixture::with_copper_lyrics(1_500, [Some("Cloudless morning\nOver the hills"), Some("[00:00.00] Dawn")]);
    let lrclib = Arc::new(FakeLrclib::default());
    let mut config = fixture.config();
    config.network.enabled = false;
    let (mut options, mut audio) = fixture.manual_options(config);
    options.http = Some(lrclib.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    h.wait_search("plain lyrics", "cloudless", |r| r.sections.iter().any(|s| s.kind == SectionKind::Lyrics));
    let result = h.search.as_ref().expect("search").sections.last().expect("lyrics").hits[0].clone();
    assert_eq!(result.target, Target::Track(h.track("Charlie 1")));
    h.player.filter("cloudless");
    h.wait("matching lyrics", |h| h.filter.as_ref().is_some_and(|f| f.text == "cloudless" && f.complete));
    let matched = &h.filter.as_ref().expect("filter").units[0].albums[0].tracks[0];
    assert!(matched.lyrics);
    assert_eq!(matched.line, None);

    h.player.send(Request::PlayFromLine(result.target));
    audio.advance(&mut h, 1);
    h.wait("plain lyrics", |h| h.lyrics.is_some());
    let lyrics = h.lyrics.as_ref().expect("lyrics");
    assert_eq!(lyrics.source, LyricsSource::Embedded);
    assert!(!lyrics.is_synced());
    assert_eq!(lyrics.lines[1].text, "Over the hills");
    assert_eq!(lyrics.line_at(Duration::from_secs(1)), None);
    h.player.command(Command::LyricsOffset(Change::By(250))).expect("a player command");
    h.player.command(Command::Network(Switch::On)).expect("a player command");
    h.wait("synced lyrics", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::Lrclib));
    let lyrics = h.lyrics.as_ref().expect("lyrics");
    assert!(lyrics.is_synced());
    assert_eq!(lyrics.offset_ms, 0, "plain lyrics cannot be shifted");
    wait_lyric_query(&mut h, "cloudless", None);
    let web = Target::LyricLine { track: h.track("Charlie 1"), time: Duration::from_millis(100) };
    open_lyric_query(&h, "from the web");
    wait_lyric_query(&mut h, "from the web", Some(web));

    h.player.command(Command::Next).expect("a player command");
    audio.advance(&mut h, 1);
    h.wait("timed tag", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::Embedded && l.is_synced()));
    assert_eq!(h.lyrics.as_ref().expect("lyrics").line_at(Duration::ZERO), Some(0));
    h.player.send(Request::FetchAlbumLyrics(h.album("Copper Lake")));
    h.wait("album already synced", |h| {
        h.events.iter().any(|e| matches!(e, PlayerEvent::Notice(text) if text.contains("every track of Copper Lake")))
    });
    lrclib.wait_for("Charlie%202");
    h.player.command(Command::Network(Switch::Off)).expect("a player command");
    h.player.send(Request::Play(Target::Album(h.album("Copper Lake"))));
    audio.advance(&mut h, 1);
    h.wait("cached synced lyrics", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::Lrclib));
}

#[test]
fn synced_lyrics_only_refreshes_a_paused_track_and_both_open_queries() {
    require_encoders!();
    let fixture = Fixture::with_copper_lyrics(2_000, [Some("Cloudless morning"), Some("[00:00.00] Dawn")]);
    let mut config = fixture.config();
    config.network.enabled = false;
    let (options, mut audio) = fixture.manual_options(config.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    h.wait_search("plain tag", "cloudless", |r| r.sections.iter().any(|s| s.kind == SectionKind::Lyrics));
    h.player.filter("cloudless");
    let matches = |h: &Harness, visible: bool| {
        h.search.as_ref().is_some_and(|r| {
            r.query == "cloudless" && r.sections.iter().any(|s| s.kind == SectionKind::Lyrics) == visible
        }) && h.filter.as_ref().is_some_and(|f| f.text == "cloudless" && f.complete && f.units.is_empty() != visible)
    };
    h.wait("matching tag", |h| matches(h, true));
    h.player.send(Request::Play(Target::Track(h.track("Charlie 1"))));
    audio.advance(&mut h, 300);
    h.player.command(Command::Pause).unwrap();
    h.player.command(Command::LyricsSource(LyricsChoice::Local)).unwrap();
    h.wait("local lyrics", |h| h.state.playback == Playback::Paused && h.state.lyrics_local_only && h.lyrics.is_some());
    let position = h.state.position;
    config.playback.synced_lyrics_only = true;
    h.player.send(Request::SetConfig(Box::new(config.clone())));
    h.wait("hidden in all three places", |h| h.lyrics.is_none() && matches(h, false));
    assert!(h.state.lyrics_local_only);
    assert_eq!(h.state.position, position);
    config.playback.synced_lyrics_only = false;
    h.player.send(Request::SetConfig(Box::new(config.clone())));
    h.wait("restored offline", |h| h.lyrics.as_ref().is_some_and(|l| l.local_only) && matches(h, true));
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.state.position, position);

    config.playback.synced_lyrics_only = true;
    h.player.send(Request::SetConfig(Box::new(config)));
    h.player.command(Command::LyricsSource(LyricsChoice::Auto)).unwrap();
    h.wait("auto remains available", |h| !h.state.lyrics_local_only && matches(h, false));
    h.player.command(Command::LyricsSource(LyricsChoice::Local)).unwrap();
    h.wait("no timed local lyrics", |h| {
        h.events.iter().any(|e| matches!(e, PlayerEvent::Notice(text) if text.contains("Synced lyrics only")))
    });
    assert!(!h.state.lyrics_local_only);
    h.player.send(Request::Play(Target::Track(h.track("Charlie 2"))));
    audio.advance(&mut h, 1);
    h.wait("timestamp at zero", |h| h.lyrics.as_ref().is_some_and(|l| l.is_synced() && l.lines[0].text == "Dawn"));
    h.wait_search("timestamp at zero", "dawn", |r| r.sections.iter().any(|s| s.kind == SectionKind::Lyrics));
}

#[test]
fn cached_lyricsfile_beats_synced_sidecar_offline_until_local_is_selected() {
    require_encoders!();
    let fixture = Fixture::new(1_500);
    let mut config = fixture.config();
    config.network.enabled = false;
    let (mut options, mut audio) = fixture.manual_options(config);
    let http = Arc::new(FakeLrclib::default());
    options.http = Some(http.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    let track = h.track("Bravo 1");
    write_cached_lyrics(
        &fixture,
        track,
        serde_json::json!({
            "outcome":"lyricsfile",
            "lyricsfile":{"version":"1.0","metadata":{"title":"Bravo 1","artist":"Tin Foxes"},
                "lines":[{"text":"Richer","start_ms":100,"words":[{"text":"Richer","start_ms":100}]}]}
        }),
    );
    h.player.send(Request::Play(Target::Track(track)));
    audio.advance(&mut h, 1);
    let rich = |h: &Harness| {
        h.lyrics
            .as_ref()
            .is_some_and(|l| l.source == LyricsSource::Lrclib && l.has_local && l.lines[0].words.len() == 1)
    };

    h.wait("prefer synced sidecar", |h| {
        h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::File && !l.local_only)
    });
    open_lyric_query(&h, "richer");
    wait_lyric_query(&mut h, "richer", None);
    let target = Target::LyricLine { track, time: Duration::from_millis(100) };
    h.player.command(Command::LyricsSync(None)).unwrap();
    h.wait("word edition selected", rich);
    wait_lyric_query(&mut h, "richer", Some(target.clone()));
    h.player.command(Command::LyricsSource(LyricsChoice::Local)).unwrap();
    h.wait("local LRC", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::File && l.is_synced()));
    wait_lyric_query(&mut h, "richer", None);
    h.player.command(Command::LyricsSource(LyricsChoice::Auto)).unwrap();
    h.wait("cached Lyricsfile restored", rich);
    wait_lyric_query(&mut h, "richer", Some(target));
    assert!(http.asked.lock().unwrap().is_empty());
}

#[test]
fn lyrics_source_survives_restart_and_can_restore_the_cached_version() {
    require_encoders!();
    let fixture = Fixture::with_copper_lyrics(1_500, [Some("Local words"), Some("[00:00] Evening")]);
    let http = Arc::new(FakeLrclib::default());
    let start = || {
        let (mut options, audio) = fixture.manual_options(fixture.config());
        options.http = Some(http.clone());
        let mut h = Harness::start(options);
        h.wait_ready();
        (h, audio)
    };
    let (mut h, mut audio) = start();
    h.player.send(Request::Play(Target::Album(h.album("Copper Lake"))));
    audio.advance(&mut h, 1);
    h.wait("synced lyrics", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::Lrclib && l.has_local));
    h.player.command(Command::LyricsSource(LyricsChoice::Local)).expect("local");
    let local = |h: &Harness| {
        h.state.lyrics_local_only
            && h.lyrics.as_ref().is_some_and(|l| {
                l.local_only && l.has_local && l.source == LyricsSource::Embedded && l.lines[0].text == "Local words"
            })
    };
    h.wait("local lyrics", local);
    h.player.shutdown();

    let (mut h, _) = start();
    h.wait("restored local lyrics", local);
    let track = h.track("Charlie 1");
    open_lyric_query(&h, "local words");
    wait_lyric_query(&mut h, "local words", Some(Target::Track(track)));
    let forced = |h: &Harness| {
        h.lyrics
            .as_ref()
            .is_some_and(|l| l.source == LyricsSource::Instrumental && l.instrumental && l.lines.is_empty())
    };
    h.player.command(Command::ForceInstrumental).unwrap();
    h.wait("ignore local and cached lyrics", forced);
    wait_lyric_query(&mut h, "local words", None);
    h.player.shutdown();
    let (mut h, _) = start();
    h.wait("restored instrumental", forced);
    h.wait_search("lyrics index", "evening", |r| r.sections.iter().any(|s| s.kind == SectionKind::Lyrics));
    open_lyric_query(&h, "local words");
    wait_lyric_query(&mut h, "local words", None);
    h.player.command(Command::LyricsFetch(LyricsFetchScope::Current)).unwrap();
    h.player.command(Command::ForceInstrumental).unwrap();
    h.wait("previous local choice", local);
    wait_lyric_query(&mut h, "local words", Some(Target::Track(track)));
    h.player.command(Command::LyricsSource(LyricsChoice::Auto)).expect("auto");
    h.wait("back to synced lyrics", |h| {
        !h.state.lyrics_local_only
            && h.lyrics.as_ref().is_some_and(|l| !l.local_only && l.source == LyricsSource::Lrclib)
    });
    wait_lyric_query(&mut h, "local words", None);
    h.player.shutdown();
    let (mut h, _) = start();
    h.wait("restored auto", |h| h.lyrics.as_ref().is_some_and(|l| !l.local_only && l.source == LyricsSource::Lrclib));
    assert_eq!(http.asked.lock().unwrap().iter().filter(|url| url.contains("Charlie%201")).count(), 1);
}

#[test]
fn lyrics_are_requested_for_the_next_song_queued_after_playback_starts() {
    require_encoders!();
    let fixture = Fixture::with_copper_lyrics(1_500, [None, Some("[00:00] Evening")]);
    let http = Arc::new(FakeLrclib::default());
    let (mut options, mut audio) = fixture.manual_options(fixture.config());
    options.http = Some(http.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.send(Request::Selection(vec![Target::Track(h.track("Charlie 2"))], None));
    audio.advance(&mut h, 1);
    h.wait("playing with local lyrics", |h| h.lyrics.as_ref().is_some_and(|l| l.lines[0].text == "Evening"));
    assert!(!http.asked.lock().unwrap().iter().any(|url| url.contains("Charlie%201")));

    h.player.send(Request::Enqueue(Target::Track(h.track("Charlie 1")), Placement::End));
    h.wait("new next song", |h| h.queue_titles().len() == 2);
    http.wait_for("Charlie%201");
    assert_eq!(h.now(), Some("Charlie 2"));
}

#[test]
fn local_lyrics_source_blocks_playback_and_preview_lookups_even_if_the_file_empties() {
    require_encoders!();
    let fixture = Fixture::with_copper_lyrics(1_500, [Some("[00:00] Evening"), None]);
    let path = fixture.flac_root.join("Tin Foxes/2010 - Copper Lake/1-02. Charlie 2.lrc");
    fs::write(&path, "Local words").expect("sidecar");
    let http = Arc::new(FakeLrclib::default());
    let mut config = fixture.config();
    config.network.enabled = false;
    let (mut options, mut audio) = fixture.manual_options(config);
    options.http = Some(http.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.send(Request::Play(Target::Track(h.track("Charlie 2"))));
    audio.advance(&mut h, 1);
    h.wait("sidecar", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::File));
    h.player.command(Command::LyricsSource(LyricsChoice::Local)).expect("local");
    h.wait("local", |h| h.state.lyrics_local_only);
    h.player.command(Command::Network(Switch::On)).expect("network");
    h.player.send(Request::Play(Target::Album(h.album("Copper Lake"))));
    audio.advance(&mut h, 1);
    h.wait("local choice applies only to Charlie 2", |h| h.now() == Some("Charlie 1") && !h.state.lyrics_local_only);
    h.player.command(Command::Next).expect("next");
    audio.advance(&mut h, 1);
    h.wait("back to local", |h| h.now() == Some("Charlie 2") && h.state.lyrics_local_only);
    fs::write(&path, "").expect("empty sidecar");
    h.player.command(Command::Rescan).expect("rescan");
    h.wait("words gone", |h| h.lyrics.is_none() && h.state.lyrics_local_only);
    assert!(!h.state.lyrics_fetching);
    assert!(!http.asked.lock().unwrap().iter().any(|url| url.contains("Charlie%202")));
    h.player.command(Command::LyricsSource(LyricsChoice::Auto)).expect("auto");
    h.wait("lookup enabled", |h| !h.state.lyrics_local_only && h.state.lyrics_fetching);
    h.player.command(Command::LyricsSource(LyricsChoice::Local)).expect("local");
    h.wait("missing local lyrics", |h| {
        h.events.iter().any(|e| matches!(e, PlayerEvent::Notice(text) if text.contains("no local lyrics")))
    });
    assert!(!h.state.lyrics_local_only);
}

#[test]
fn forced_instrumental_skips_album_cache_and_next_track_lookups() {
    require_encoders!();
    let fixture = Fixture::with_copper_lyrics(1_500, [None, Some("A short refrain")]);
    let http = Arc::new(FakeLrclib::default());
    let mut config = fixture.config();
    config.network.enabled = false;
    let (mut options, mut audio) = fixture.manual_options(config);
    options.http = Some(http.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.send(Request::Play(Target::Track(h.track("Charlie 2"))));
    audio.advance(&mut h, 1);
    h.wait("embedded", |h| h.lyrics.is_some());
    h.player.command(Command::ForceInstrumental).unwrap();
    h.wait("forced", |h| h.lyrics.as_ref().is_some_and(|l| l.instrumental));
    h.player.command(Command::Network(Switch::On)).unwrap();
    h.player.send(Request::EstimateCaches);
    h.wait("estimate", |h| h.estimate.is_some());
    assert_eq!(h.estimate.as_ref().unwrap().lyrics_missing, 6);
    h.player.command(Command::LyricsFetch(LyricsFetchScope::Current)).unwrap();
    h.player.send(Request::FetchAlbumLyrics(h.album("Copper Lake")));
    h.player.send(Request::Play(Target::Album(h.album("Copper Lake"))));
    audio.advance(&mut h, 1);
    h.wait("other track", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::Lrclib));
    h.player.command(Command::Next).unwrap();
    audio.advance(&mut h, 1);
    h.wait("forced again", |h| h.now() == Some("Charlie 2") && h.lyrics.as_ref().is_some_and(|l| l.instrumental));
    h.player.shutdown();
    assert!(!http.asked.lock().unwrap().iter().any(|url| url.contains("Charlie%202")));
}

#[test]
fn plain_sidecars_allow_cache_builds_and_manual_fetches() {
    require_encoders!();
    let fixture = Fixture::with_copper_lyrics(1_500, [None, Some("[00:01] Evening")]);
    fs::write(fixture.flac_root.join("Tin Foxes/2010 - Copper Lake/1-01. Charlie 1.lrc"), "Pale moonlight")
        .expect("sidecar");
    let lrclib = Arc::new(FakeLrclib::default());
    let (mut options, mut audio) = fixture.manual_options(fixture.config());
    options.http = Some(lrclib.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    h.wait_search("plain sidecar", "moonlight", |r| r.sections.iter().any(|s| s.kind == SectionKind::Lyrics));
    h.player.send(Request::EstimateCaches);
    h.wait("cache estimate", |h| h.estimate.is_some());
    // The bulk build looks for word timings even for Bravo 1 (synced
    // sidecar) and Charlie 2 (synced tag). A manual album fetch still
    // requests only Charlie 1, whose local lyrics are plain.
    assert_eq!(h.estimate.as_ref().expect("estimate").lyrics_missing, 7);
    assert!(lrclib.asked.lock().unwrap().is_empty());
    open_lyric_query(&h, "from the web");
    wait_lyric_query(&mut h, "from the web", None);
    h.player.send(Request::FetchAlbumLyrics(h.album("Copper Lake")));
    h.wait("album fetch", |h| {
        h.events
            .iter()
            .any(|e| matches!(e, PlayerEvent::Notice(text) if text.contains("Lyrics from LRCLIB for 1 of 1")))
    });
    let track = h.track("Charlie 1");
    wait_lyric_query(&mut h, "from the web", Some(Target::LyricLine { track, time: Duration::from_millis(100) }));
    h.player.send(Request::Play(Target::Album(h.album("Copper Lake"))));
    audio.advance(&mut h, 1);
    h.wait("cached lyrics", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::Lrclib));
    h.player.command(Command::LyricsFetch(LyricsFetchScope::Current)).expect("a player command");
    h.wait("refetch", |h| {
        h.events.iter().any(
            |e| matches!(e, PlayerEvent::Notice(text) if text.contains("asking LRCLIB for the lyrics of this track")),
        )
    });
}

#[test]
fn a_network_default_cannot_open_streams_before_profile_setup() {
    use honeyamp_core::net::playback::Remote;
    use honeyamp_core::store::SetupStatus;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("user.db");
    let mut options = PlayerOptions::with_paths(Config::default(), dir.path().join("cache"), db.clone());
    options.permissions = None;
    options.http = Some(Arc::new(FakeLrclib::default()));
    options.output = OutputChoice::Custom(Box::new(NullSink::new(48_000)));
    options.watch = false;
    options.search_threads = Some(2);
    let mut h = Harness::start(options);
    h.sync_playback();
    assert_eq!(h.state.setup, Some(SetupStatus::New));
    let stream = Arc::new(Remote::from_metadata(
        "music".into(),
        [1; 32],
        "day".into(),
        serde_json::from_value(serde_json::json!({
            "artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":10000
        }))
        .unwrap(),
    ));
    let enqueue = || Request::Stream(stream.clone(), Some(Placement::End));
    h.player.send(enqueue());
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 0);
    h.player.send(Request::SetConfig(Box::default()));
    h.player.send(enqueue());
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 0);
    UserStore::open(&db).unwrap().finish_setup(false, false).unwrap();
    h.player.send(Request::ReloadPermissions);
    h.player.send(enqueue());
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 1);
}

#[test]
fn profile_grants_allow_current_lyrics_only_after_consent() {
    require_encoders!();
    use honeyamp_core::store::SetupStatus;

    let fixture = Fixture::new(1_500);
    let http = Arc::new(FakeLrclib::default());
    let (mut options, mut audio) = fixture.manual_options(fixture.config());
    options.permissions = None;
    options.http = Some(http.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    assert_eq!(h.state.setup, Some(SetupStatus::New));
    h.player.send(Request::Play(Target::Album(h.album("Copper Lake"))));
    audio.advance(&mut h, 1);
    h.sync_playback();
    assert!(http.asked.lock().unwrap().is_empty());
    let store = UserStore::open(&fixture.user_store).unwrap();
    store.finish_setup(false, true).unwrap();
    h.player.send(Request::SetConfig(Box::new(fixture.config())));
    h.wait("pictures only", |h| h.state.setup == Some(SetupStatus::Complete { lyrics: false, pictures: true }));
    assert!(http.asked.lock().unwrap().is_empty());
    store.finish_setup(true, false).unwrap();
    h.player.send(Request::SetConfig(Box::new(fixture.config())));
    h.wait("current lyrics after consent", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::Lrclib));
    store.finish_setup(false, false).unwrap();
    h.player.send(Request::ReloadPermissions);
    h.wait("grants revoked", |h| h.state.setup == Some(SetupStatus::Complete { lyrics: false, pictures: false }));
    assert!(h.state.ui.network);
}

#[test]
fn synced_lyrics_only_checks_late_device_replies_and_keeps_the_cached_text() {
    require_encoders!();
    use std::sync::mpsc;

    struct PlainLyrics {
        requested: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl Http for PlainLyrics {
        fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
            if !url.contains("/api/get?") {
                return Ok(HttpResponse { status: 200, body: b"[]".to_vec() });
            }
            self.requested.send(()).unwrap();
            self.release.lock().unwrap().recv_timeout(common::patience()).expect("release request");
            let body = br#"{"trackName":"Charlie 1","artistName":"Tin Foxes","plainLyrics":"Rain"}"#;
            Ok(HttpResponse { status: 200, body: body.to_vec() })
        }
    }

    let fixture = Fixture::new(3_000);
    let mut config = fixture.config();
    let mut options = fixture.options(config.clone());
    let (release, replies) = mpsc::channel();
    let (requested, requests) = mpsc::channel();
    options.http = Some(Arc::new(PlainLyrics { requested, release: Mutex::new(replies) }));
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.send(Request::StreamGrants(vec![("music".into(), honeyamp_core::player::StreamGrant::new([1; 32], 4))]));
    h.player.send(Request::ExternalSession(Some(42)));
    h.player.send(Request::ExternalLyrics {
        session: 42,
        source: ("music".into(), [1; 32]),
        id: Some("track".into()),
        artist: "Tin Foxes".into(),
        title: "Charlie 1".into(),
        album: "Copper Lake".into(),
        duration_ms: 3000,
    });
    requests.recv_timeout(common::patience()).expect("device lookup");
    config.playback.synced_lyrics_only = true;
    h.player.send(Request::SetConfig(Box::new(config.clone())));
    h.sync_playback();
    assert!(h.device_lyrics.as_ref().is_some_and(|d| d.fetching));
    release.send(()).unwrap();
    h.wait("late text hidden", |h| h.device_lyrics.as_ref().is_some_and(|d| !d.fetching && d.lyrics.is_none()));
    config.network.enabled = false;
    config.playback.synced_lyrics_only = false;
    h.player.send(Request::SetConfig(Box::new(config.clone())));
    h.sync_playback();
    assert!(h.device_lyrics.as_ref().is_some_and(|d| d.lyrics.is_none()), "device access still requires the network");
    config.network.enabled = true;
    h.player.send(Request::SetConfig(Box::new(config.clone())));
    h.wait("device text restored without another lookup", |h| {
        h.device_lyrics
            .as_ref()
            .and_then(|d| d.lyrics.as_ref())
            .is_some_and(|l| !l.is_synced() && l.lines[0].text == "Rain")
    });
    config.playback.synced_lyrics_only = true;
    h.player.send(Request::SetConfig(Box::new(config)));
    h.wait("device text hidden again", |h| h.device_lyrics.as_ref().is_some_and(|d| d.lyrics.is_none()));
    assert!(requests.try_recv().is_err());
}

#[test]
fn device_lyrics_follow_the_approved_track_even_when_the_queue_is_paused() {
    require_encoders!();
    let fixture = Fixture::with_copper_lyrics(3_000, [None, Some("[00:01.00]Local")]);
    let (mut options, mut audio) = fixture.manual_options(fixture.config());
    let http = Arc::new(FakeLrclib::default());
    options.http = Some(http.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.send(Request::Play(Target::Track(h.track("Charlie 2"))));
    audio.advance(&mut h, 30);
    h.wait("embedded lyrics", |h| h.lyrics.as_ref().is_some_and(|l| l.is_synced()));
    h.player.command(Command::LyricsSource(LyricsChoice::Local)).unwrap();
    h.player.command(Command::LyricsOffset(Change::To(200))).unwrap();
    h.wait("local timing", |h| h.lyrics.as_ref().is_some_and(|l| l.local_only && l.offset_ms == 200));
    let local = h.lyrics.clone();
    let song = |session, id: Option<&str>| Request::ExternalLyrics {
        session,
        source: ("music".into(), [1; 32]),
        id: id.map(str::to_owned),
        artist: "Tin Foxes".into(),
        title: "Charlie 1".into(),
        album: "Copper Lake".into(),
        duration_ms: 3000,
    };
    let grant = |digest: u8| {
        Request::StreamGrants(vec![("music".into(), honeyamp_core::player::StreamGrant::new([digest; 32], 4))])
    };
    h.player.send(grant(1));
    h.player.send(Request::ExternalSession(Some(42)));
    h.player.send(song(42, Some("a")));
    h.wait("device timed lyrics", |h| {
        h.device_lyrics.as_ref().and_then(|d| d.lyrics.as_ref()).is_some_and(|l| l.is_synced())
    });
    let device = h.device_lyrics.as_ref().unwrap();
    assert_eq!(device.session, 42);
    assert_eq!(device.track, TrackKey::from_source("music", "a"));
    assert_eq!(device.lyrics.as_ref().unwrap().offset_ms, 0);

    h.player.send(song(41, Some("stale")));
    h.player.command(Command::LyricsOffset(Change::By(500))).unwrap();
    h.wait("device timing", |h| {
        h.device_lyrics.as_ref().and_then(|d| d.lyrics.as_ref()).is_some_and(|l| l.offset_ms == 500)
    });
    assert_eq!(h.device_lyrics.as_ref().unwrap().track, TrackKey::from_source("music", "a"));
    h.player.command(Command::LyricsSource(LyricsChoice::Local)).unwrap();
    h.wait("device lookup off", |h| h.device_lyrics.as_ref().is_some_and(|d| d.local_only && d.lyrics.is_none()));
    h.player.command(Command::ForceInstrumental).unwrap();
    h.wait("device instrumental", |h| {
        h.device_lyrics.as_ref().and_then(|d| d.lyrics.as_ref()).is_some_and(|l| l.instrumental)
    });
    h.player.command(Command::ForceInstrumental).unwrap();
    h.wait("restore device choice", |h| h.device_lyrics.as_ref().is_some_and(|d| d.local_only && d.lyrics.is_none()));
    h.player.command(Command::LyricsSource(LyricsChoice::Auto)).unwrap();
    h.wait("restore device timing", |h| {
        h.device_lyrics.as_ref().and_then(|d| d.lyrics.as_ref()).is_some_and(|l| l.offset_ms == 500)
    });
    h.player.send(grant(2));
    h.sync_playback();
    let requests = http.asked.lock().unwrap().clone();
    for request in [song(42, Some("revoked")), grant(1), song(42, None), song(42, Some("  "))] {
        h.device_lyrics = None;
        h.player.send(request);
        h.player.command(Command::LyricsOffset(Change::To(0))).unwrap();
        h.player.command(Command::LyricsSource(LyricsChoice::Auto)).unwrap();
        h.player.command(Command::ForceInstrumental).unwrap();
        h.player.command(Command::LyricsFetch(LyricsFetchScope::Current)).unwrap();
        h.sync_playback();
        assert!(h.device_lyrics.is_none());
        assert_eq!(h.lyrics, local);
    }
    assert_eq!(*http.asked.lock().unwrap(), requests);
    h.player.send(Request::ExternalSession(None));
    h.wait("paused local lyrics", |h| h.state.external_session.is_none());
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.lyrics, local);
}

#[test]
fn tracks_without_an_lrc_get_their_lyrics_from_lrclib() {
    require_encoders!();
    let fixture = Fixture::new(1_500);
    let lrclib = Arc::new(FakeLrclib::default());
    // Keep the track current while the network worker replies.
    let (mut options, mut audio) = fixture.manual_options(fixture.config());
    options.http = Some(lrclib.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Copper Lake"))));
    audio.advance(&mut h, 1);
    h.wait("lyrics from LRCLIB", |h| {
        h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::Lrclib && l.lines.len() == 2)
    });
    assert_eq!(h.lyrics.as_ref().expect("lyrics").lines[0].text, "From the web");
    let cached = fs::read_dir(fixture.cache.join("lyrics-lrclib")).expect("the cache folder").count();
    // Charlie 1, and Charlie 2 asked ahead because it plays next.
    // LRCLIB is asked once a second at most.
    {
        let asked = lrclib.asked.lock().expect("lock");
        let (asked, _) = lrclib
            .queried
            .wait_timeout_while(asked, common::patience(), |asked| !asked.iter().any(|u| u.contains("Charlie%202")))
            .expect("the network worker records its requests");
        assert!(asked.iter().any(|u| u.contains("Charlie%202")), "{asked:?}");
    }
    assert!(cached >= 1);

    // A synced sidecar remains visible during an automatic Lyricsfile lookup.
    h.player.send(Request::Play(Target::Album(h.album("Blue Harbor"))));
    audio.advance(&mut h, 1);
    h.wait("the file's lyrics", |h| h.lyrics.as_ref().is_some_and(|l| l.source == LyricsSource::File));
    lrclib.wait_for("Bravo%201");

    // Off, nothing is asked.
    h.player.command(Command::Network(Switch::Off)).expect("a player command");
    h.wait("offline", |h| !h.state.ui.network);
    let asked = lrclib.asked.lock().expect("lock").len();
    h.player.send(Request::FetchAlbumLyrics(h.album("Amber Fields")));
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 1);
    h.wait("Alpha 1", |h| h.now() == Some("Alpha 1"));
    h.settle(Duration::from_millis(300));
    assert_eq!(lrclib.asked.lock().expect("lock").len(), asked);
}

#[test]
fn interface_settings_survive_a_restart() {
    require_encoders!();
    let fixture = Fixture::new(300);
    let mut h = Harness::start(fixture.options(fixture.config()));
    h.wait_ready();
    assert_eq!(h.state.ui, UiSettings::default());
    assert_eq!(h.state.ui.lyrics_sync, LyricsSync::Lines);
    assert_eq!(h.state.ui.instrumental, Instrumental::Strings);
    for command in [
        Command::ToggleFormatInfo,
        Command::ToggleSpectrum,
        Command::Zoom(Zoom::In),
        Command::Language(honeyamp_i18n::Language::parse("ru").unwrap()),
        Command::UiScale(125),
        Command::LyricsBarCount(31),
        Command::LyricsBars(Switch::Toggle),
        Command::LyricsBars(Switch::On),
        Command::Zoom(Zoom::In),
        Command::LyricsVisual(Some(LyricsVisual::Off)),
        Command::LyricsSync(Some(LyricsSync::Words)),
        Command::Instrumental(Some(Instrumental::Pulse)),
        Command::FilterOrder(None),
        Command::Power(None),
        Command::Network(Switch::Toggle),
        Command::MusicbrainzWarnings(Switch::On),
        Command::ArtistPictures(Switch::Off),
    ] {
        h.player.command(command).expect("a player command");
    }
    let expected = UiSettings {
        format_info: true,
        spectrum: false,
        zoom: 120,
        language: honeyamp_i18n::Language::parse("ru").unwrap(),
        ui_scale: 125,
        lyrics_bars: true,
        lyrics_bar_count: 31,
        lyrics_visual: LyricsVisual::Off,
        lyrics_sync: LyricsSync::Words,
        instrumental: Instrumental::Pulse,
        filter_order: FilterOrder::View,
        power: PowerSetting::Full,
        network: false,
        musicbrainz_warnings: true,
        artist_pictures: false,
        ..UiSettings::default()
    };
    h.wait("the settings", |h| h.state.ui == expected);
    // Where the listener was, kept for the next start, which opens in its view.
    assert_eq!(h.state.browse, None);
    let browse = BrowseState {
        view: "Years".into(),
        selected: Some(UnitKey::Group(GroupKey::Year(1997))),
        open_album: None,
        open_group: Some(GroupKey::Year(1997)),
        track_cursor: None,
        scroll: 120.5,
        focus: "grid".into(),
    };
    h.player.send(Request::SaveBrowseState(browse.clone()));
    // The frame of the window, kept for the next start.
    let frame = WindowFrame {
        x: 40.0,
        y: -12.5,
        width: 1280.0,
        height: 820.0,
        display: Some("Built-in Display".into()),
        maximized: false,
        fullscreen: true,
    };
    h.player.send(Request::SaveWindowFrame(frame.clone()));
    h.player.shutdown();
    let store = UserStore::open(&fixture.user_store).expect("the store opens");
    assert_eq!(store.window_frame().expect("readable"), Some(frame));
    drop(store);

    let mut h = Harness::start(fixture.options(fixture.config()));
    h.wait("the settings again", |h| h.state.ui == expected);
    assert_eq!(h.state.browse.as_deref(), Some(&browse));
    assert_eq!(h.state.view, "Years", "started in the saved view");
    h.player.command(Command::Zoom(Zoom::Reset)).expect("a player command");
    h.wait("the zoom reset", |h| h.state.ui.zoom == 100);
    assert_eq!(h.state.ui.language.code(), "ru");
    assert_eq!(h.state.ui.ui_scale, 125);
    h.player.command(Command::LyricsVisual(None)).expect("a player command");
    h.wait("round to the first", |h| h.state.ui.lyrics_visual == LyricsVisual::Glow);
    h.player.command(Command::LyricsSync(None)).expect("a player command");
    h.wait("switch back to lines", |h| h.state.ui.lyrics_sync == LyricsSync::Lines);
    h.player.command(Command::Instrumental(None)).expect("a player command");
    h.wait("switch back to strings", |h| h.state.ui.instrumental == Instrumental::Strings);
    h.player.shutdown();

    // A value set by command wins over the config's starting value.
    let mut config = fixture.config();
    config.network.enabled = true;
    config.library.musicbrainz_warnings = false;
    config.appearance.artist_pictures = true;
    let mut h = Harness::start(fixture.options(config));
    h.wait("the kept switches", |h| {
        !h.state.ui.network && h.state.ui.musicbrainz_warnings && !h.state.ui.artist_pictures
    });
}

#[test]
fn artist_pictures_off_makes_no_lookups_and_cache_build_says_so() {
    require_encoders!();
    let fixture = Fixture::new(300);
    let http = Arc::new(FakeLrclib::default());
    let mut options = fixture.options(fixture.config());
    options.http = Some(http.clone());
    let mut h = Harness::start(options);
    h.wait_ready();
    let looked_up = |http: &FakeLrclib| {
        http.asked.lock().expect("lock").iter().any(|url| url.contains("musicbrainz") || url.contains("wikidata"))
    };
    let wish = ArtistWish { artist: ArtistKey::from_name("Tin Foxes"), name: "Tin Foxes".into() };

    h.player.command(Command::ArtistPictures(Switch::Off)).expect("a player command");
    h.wait("pictures off", |h| !h.state.ui.artist_pictures);
    h.player.artist_pictures(vec![wish.clone()]);
    h.player.search_artist_pictures(vec![wish.clone()]);
    h.player.command(Command::CacheBuild(CacheBuildAction::Pictures)).expect("a player command");
    h.wait("the answer", |h| {
        h.events.iter().any(|e| matches!(e, PlayerEvent::Notice(text) if text.contains("artist pictures are off")))
    });
    h.settle(Duration::from_millis(500));
    assert!(!looked_up(&http), "{:?}", http.asked.lock().expect("lock"));

    // On again, the same wish is looked up.
    h.player.command(Command::ArtistPictures(Switch::On)).expect("a player command");
    h.wait("pictures on", |h| h.state.ui.artist_pictures);
    h.player.artist_pictures(vec![wish]);
    // The lookup itself sends no update: ask the fake service until it was asked.
    for _ in 0..50 {
        if looked_up(&http) {
            break;
        }
        h.settle(Duration::from_millis(100));
    }
    assert!(looked_up(&http), "{:?}", http.asked.lock().expect("lock"));
}
