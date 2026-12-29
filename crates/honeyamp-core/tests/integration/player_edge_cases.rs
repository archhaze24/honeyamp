//! The player end to end at the edges: starts the engine does not take up, broken files
//! while shuffled, the queue going on by itself, track boundaries, sessions whose tracks
//! are missing, restarts, the user's settings and the library folders.

use crate::common;

use std::fs;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use common::{FRAMES_PER_MS, Fixture, Harness};
use honeyamp_audio::OutputError;
use honeyamp_audio::output::{NullSink, Output, OutputEvents, OutputInfo, Renderer};
use honeyamp_core::command::{Change, Command, FilterOrder, PowerSetting, Switch};
use honeyamp_core::config::Config;
use honeyamp_core::player::{OutputChoice, Playback, PlayerEvent, PlayerOptions, Request, StreamGrant, Target};
use honeyamp_core::queue::{Placement, QueueEndPolicy, Repeat, Shuffle};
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

#[test]
fn a_source_can_play_one_local_track_when_playlists_are_disabled() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let mut config = fixture.config();
    config.library.playlists = false;
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    let key = h.track("Alpha 2");
    h.player.send(Request::Selection(vec![Target::Track(key)], None));
    audio.advance(&mut h, 100);
    assert_eq!(h.queue_titles(), ["Alpha 2"]);
    assert_eq!(h.now(), Some("Alpha 2"));
}

#[test]
fn source_tracks_keep_the_prefix_and_start_at_the_selected_occurrence() {
    use honeyamp_core::store::PlaylistTrack;
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let tracks = ["Alpha 1", "Alpha 2", "Alpha 1"].map(|title| PlaylistTrack::Local(h.track(title)));
    for name in [None, Some("Mix".into())] {
        h.player.send(Request::SourceTracks("music".into(), name, tracks.to_vec(), 1, None));
        audio.advance(&mut h, 100);
        assert_eq!(h.queue_titles(), ["Alpha 1", "Alpha 2", "Alpha 1"]);
        assert_eq!(h.now(), Some("Alpha 2"));
        let entries: Vec<_> = h.state.queue.albums.iter().flat_map(|a| a.tracks.iter().map(|t| t.entry)).collect();
        assert_eq!(h.state.queue.current, Some(entries[1]));
        assert_eq!(*h.state.up_next, entries[2..]);
    }
}

#[test]
fn source_shuffle_starts_at_the_pick_and_shuffles_the_remaining_occurrences() {
    use honeyamp_core::store::PlaylistTrack;
    require_encoders!();
    let fixture = Fixture::new(4_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let tracks = vec![PlaylistTrack::Local(h.track("Alpha 1")); 32];
    h.player.send(Request::SourceTracks("music".into(), Some("Likes".into()), tracks.clone(), 0, None));
    audio.advance(&mut h, 100);
    h.player.command(Command::Shuffle(Some(Shuffle::Tracks))).unwrap();
    h.player.send(Request::SourceTracks("music".into(), Some("Likes".into()), tracks, 7, None));
    audio.advance(&mut h, 100);
    let entries: Vec<_> = h.state.queue.albums.iter().flat_map(|a| a.tracks.iter().map(|t| t.entry)).collect();
    assert_eq!(h.state.queue.current, Some(entries[7]));
    assert_eq!(h.state.upcoming_count, 24);
    assert_ne!(*h.state.up_next, entries[8..]);
    let mut next = h.state.up_next.as_ref().clone();
    next.sort_by_key(|entry| entry.0);
    assert_eq!(next, entries[8..]);
}

#[test]
fn collection_refill_belongs_to_one_insertion_and_one_grant_even_for_local_tracks() {
    use honeyamp_core::net::playback::{QueueCollection, QueueContext, QueueList, Remote};
    use honeyamp_core::store::PlaylistTrack;
    use std::sync::Arc;

    require_encoders!();
    let fixture = Fixture::new(4_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let collection = Arc::new(QueueCollection {
        source: ("music".into(), [1; 32]),
        list: Arc::new(QueueList {
            session: 4,
            id: "likes".into(),
            tab: true,
            section: None,
            collection: None,
            tracks: None,
        }),
        context: Arc::new(QueueContext { name: "Likes".into(), subtitle: None, portrait: None }),
    });
    let grant = |digest, session| Request::StreamGrants(vec![("music".into(), StreamGrant::new(digest, session))]);
    let first = PlaylistTrack::Local(h.track("Alpha 1"));
    let last = PlaylistTrack::Local(h.track("Alpha 2"));
    let start =
        |collection| Request::PlayCollection { collection, tracks: vec![first.clone(), last.clone()], start: 1 };
    let more = |collection, tail, tracks| Request::ContinueCollection { collection, tail, tracks };
    h.player.send(grant([1; 32], 4));
    let old = Arc::new((*collection).clone());
    h.player.send(start(old.clone()));
    audio.advance(&mut h, 100);
    let prior = h.entry("Alpha 2");
    h.player.send(start(collection.clone()));
    audio.advance(&mut h, 100);
    let tail = h.entry("Alpha 2");
    assert_ne!(prior, tail);
    assert!(Arc::ptr_eq(h.state.queue.tail_collection.as_ref().unwrap(), &collection));
    assert_eq!(h.state.queue.current, Some(tail));
    let stream = Remote::from_metadata(
        "music".into(),
        [1; 32],
        "x".into(),
        serde_json::from_value(serde_json::json!({
            "artist":"A","album":"B","title":"T","extension":"mp3","duration_ms":1000
        }))
        .unwrap(),
    )
    .in_session(4);
    for invalid in [
        more(old, tail, vec![first.clone()]),
        more(collection.clone(), prior, vec![first.clone()]),
        more(collection.clone(), tail, vec![first.clone(); 21]),
        more(collection.clone(), tail, vec![first.clone(), PlaylistTrack::Stream(stream.into())]),
    ] {
        h.player.send(invalid);
    }
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 2, "stale and offline batches are atomic");
    h.player.send(more(collection.clone(), tail, vec![first.clone(), last.clone()]));
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 4);
    assert_eq!(h.state.queue.albums.len(), 1);
    assert_eq!(h.state.queue.current, Some(tail));
    let new_tail = h.state.queue.albums[0].tracks[3].entry;
    for (digest, epoch) in [([1; 32], 5), ([2; 32], 4)] {
        h.player.send(grant(digest, epoch));
        h.player.send(more(collection.clone(), new_tail, vec![first.clone()]));
        h.player.send(start(collection.clone()));
        h.sync_playback();
        assert_eq!(h.state.queue.track_count, 4);
    }
    h.player.send(grant([1; 32], 4));
    h.player.send(Request::SourceTracks("music".into(), Some("Likes".into()), vec![last.clone()], 0, None));
    audio.advance(&mut h, 100);
    assert!(h.state.queue.tail_collection.is_none());
    h.player.send(more(collection, h.entry("Alpha 2"), vec![first]));
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 1);
}

#[test]
fn radio_continuations_only_extend_the_requested_playing_queue() {
    use honeyamp_core::net::{Http, HttpError, HttpResponse, playback::Remote};
    use std::sync::Arc;

    struct Offline;
    impl Http for Offline {
        fn get(&self, _: &str) -> Result<HttpResponse, HttpError> {
            Ok(HttpResponse { status: 404, body: Vec::new() })
        }
    }

    require_encoders!();
    let fixture = Fixture::new(4_000);
    let mut config = fixture.config();
    config.network.enabled = true;
    let (mut options, mut audio) = fixture.manual_options(config);
    options.http = Some(Arc::new(Offline));
    let mut h = Harness::start(options);
    h.wait_ready();
    let provider = "example.radio";
    let digest = [1; 32];
    let item = |source: &str, digest| {
        Arc::new(
            Remote::new(
                source.into(),
                digest,
                "song".into(),
                &honeyamp_plugins::source::Stream {
                    sequential: false,
                    buffered: false,
                    url: "https://audio.example.org/radio.wav".into(),
                    title: "Radio".into(),
                    artist: "Sky".into(),
                    album: "Moon".into(),
                    duration_ms: 12000,
                    liked: None,
                    actions: None,
                    artwork: None,
                    artist_id: None,
                    album_id: None,
                    album_artist: None,
                    genre: None,
                    year: None,
                    disc: None,
                    number: None,
                    bitrate_kbps: None,
                    extension: "wav".into(),
                },
            )
            .in_session(4),
        )
    };
    let track = item(provider, digest);
    let batch = |tail, tracks| Request::ContinueLibrary { provider: provider.into(), digest, tail, tracks };
    let grants = || {
        Request::StreamGrants(vec![
            (provider.into(), StreamGrant::new(digest, 4)),
            ("other".into(), StreamGrant::new(digest, 4)),
        ])
    };
    let targets = vec![Target::Track(h.track("Alpha 1")), Target::Track(h.track("Alpha 2"))];
    let play = || Request::LibrarySelection(provider.into(), targets.clone(), None);
    h.player.send(play());
    audio.advance(&mut h, 100);
    let old = h.entry("Alpha 2").0;
    h.player.send(batch(old, vec![track.clone()]));
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 2, "no grants yet");
    h.player.send(grants());
    h.player.send(play());
    audio.advance(&mut h, 150);
    let tail = h.entry("Alpha 2").0;
    assert_ne!(old, tail);
    let current = h.state.queue.current.unwrap();
    for rejected in [
        batch(old, vec![track.clone()]),
        batch(current.0, vec![track.clone()]),
        batch(tail, vec![]),
        batch(tail, vec![track.clone(); 21]),
        batch(tail, vec![track.clone(), item("other", digest)]),
        batch(tail, vec![Arc::new(track.as_ref().clone().in_session(5))]),
        batch(tail, vec![track.clone(), item(provider, [2; 32])]),
        Request::ContinueLibrary { provider: "other".into(), digest, tail, tracks: vec![item("other", digest)] },
    ] {
        h.player.send(rejected);
    }
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 2);
    h.player.send(Request::StreamGrants(vec![(provider.into(), StreamGrant::new([2; 32], 4))]));
    h.player.send(batch(tail, vec![track.clone()]));
    h.player.send(grants());
    h.player.command(Command::Network(Switch::Off)).unwrap();
    h.player.send(batch(tail, vec![track.clone()]));
    h.player.command(Command::Network(Switch::On)).unwrap();
    h.player.command(Command::Pause).unwrap();
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Paused);
    h.player.send(batch(tail, vec![track.clone()]));
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 2);
    h.player.command(Command::Play).unwrap();
    audio.advance(&mut h, 100);
    h.player.send(batch(tail, vec![track.clone(); 20]));
    h.player.send(batch(tail, vec![track.clone()]));
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 22);
    assert_eq!(h.state.queue.current, Some(current));
    assert_eq!(h.state.playback, Playback::Playing);
    assert_eq!(h.state.position, Duration::from_millis(250));
    assert_eq!(&h.queue_titles()[..3], ["Alpha 1", "Alpha 2", "Radio"]);
    let tail = h.state.queue.albums.last().unwrap().tracks.last().unwrap().entry.0;
    h.player.command(Command::Stop).unwrap();
    h.player.send(batch(tail, vec![track]));
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Stopped);
    assert_eq!(h.state.queue.track_count, 22);
}

#[test]
fn library_sessions_resume_independently_across_switches_and_restart() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let provider = "example.music";
    let grants = || Request::StreamGrants(vec![(provider.into(), StreamGrant::new([1; 32], 4))]);
    h.player.send(grants());
    h.player.send(Request::PlayTracks(vec![h.track("Alpha 1"), h.track("Alpha 2")]));
    h.player.command(Command::Next).unwrap();
    audio.advance(&mut h, 450);
    let first = h.state.queue.current.unwrap();
    h.player.send(Request::LibrarySelection(provider.into(), vec![Target::Track(h.track("Bravo 2"))], None));
    audio.advance(&mut h, 850);
    assert_eq!(h.state.playing_library.as_deref(), Some(provider));
    assert_eq!(h.queue_titles(), ["Bravo 2"]);
    h.player.send(Request::ResumeLibrary(Some("missing".into())));
    h.sync_playback();
    assert_eq!(h.now(), Some("Bravo 2"));
    h.player.send(Request::ResumeLibrary(None));
    h.sync_playback();
    assert_eq!(h.state.playing_library, None);
    assert_eq!(h.queue_titles(), ["Alpha 1", "Alpha 2"]);
    assert_eq!(h.now(), Some("Alpha 2"));
    assert_ne!(h.state.queue.current, Some(first));
    assert_eq!(h.state.position, Duration::from_millis(450));
    audio.advance(&mut h, 100);
    h.player.send(Request::StreamGrants(Vec::new()));
    h.player.send(Request::ResumeLibrary(Some(provider.into())));
    h.sync_playback();
    assert_eq!(h.now(), Some("Alpha 2"));
    assert_eq!(h.state.playback, Playback::Playing);
    h.player.send(grants());
    h.player.send(Request::ResumeLibrary(Some(provider.into())));
    h.sync_playback();
    assert_eq!(h.now(), Some("Bravo 2"));
    assert_eq!(h.state.position, Duration::from_millis(850));
    h.player.shutdown();

    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.wait("the provider queue", |h| h.now() == Some("Bravo 2"));
    assert_eq!(h.state.playing_library.as_deref(), Some(provider));
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.state.position, Duration::from_millis(850));
    h.player.send(Request::ResumeLibrary(None));
    h.sync_playback();
    assert_eq!(h.now(), Some("Alpha 2"));
    assert_eq!(h.state.position, Duration::from_millis(550));
}

#[test]
fn starting_a_service_keeps_the_local_queue_waiting_for_missing_files() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let titles = ["Alpha 1", "Bravo 1", "Bravo 2"];
    h.player.send(Request::PlayTracks(titles.map(|name| h.track(name)).to_vec()));
    audio.advance(&mut h, 450);
    h.player.shutdown();

    let album = fixture.flac_root.join("Tin Foxes/2004 - Blue Harbor");
    let away = fixture.path().join("away");
    fs::rename(&album, &away).unwrap();
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("missing album", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 0);
    let provider = "example.music";
    h.player.send(Request::StreamGrants(vec![(provider.into(), StreamGrant::new([1; 32], 4))]));
    h.player.send(Request::LibrarySelection(provider.into(), vec![Target::Track(h.track("Alpha 2"))], None));
    audio.advance(&mut h, 250);
    assert_eq!(h.state.playing_library.as_deref(), Some(provider));
    h.player.shutdown();

    fs::rename(&away, &album).unwrap();
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::ResumeLibrary(None));
    h.sync_playback();
    assert_eq!(h.queue_titles(), titles);
    assert_eq!(h.state.position, Duration::from_millis(450));
}

#[test]
fn resume_checks_files_before_replacing_a_playing_queue_even_before_the_next_scan() {
    require_encoders!();
    let fixture = Fixture::new(3000);
    let mut config = fixture.config();
    config.library.roots.truncate(1);
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    let other = "example.music";
    h.player.send(Request::StreamGrants(vec![(other.into(), StreamGrant::new([1; 32], 4))]));
    let picks = ["Alpha 1", "Alpha 2", "Alpha 3", "Alpha 3"];
    h.player.send(Request::PlayTracks(picks.iter().map(|title| h.track(title)).collect()));
    h.player.command(Command::Next).unwrap();
    audio.advance(&mut h, 450);
    h.player.send(Request::LibrarySelection(other.into(), vec![Target::Track(h.track("Bravo 2"))], None));
    audio.advance(&mut h, 850);
    let active = h.state.queue.clone();
    let path = |n| fixture.flac_root.join(format!("Tin Foxes/1999 - Amber Fields/1-0{n}. Alpha {n}.flac"));
    let away = |n| fixture.path().join(format!("{n}.away"));

    // The watcher is off. The catalog still lists all three files.
    for missing in [&[2][..], &[1, 3]] {
        for &n in missing {
            fs::rename(path(n), away(n)).unwrap();
        }
        let count = h.events.len();
        h.player.send(Request::ResumeLibrary(None));
        h.sync_playback();
        assert_eq!(h.state.queue, active);
        assert_eq!(h.state.playing_library.as_deref(), Some(other));
        assert_eq!(h.state.playback, Playback::Playing);
        assert_eq!(h.state.position, Duration::from_millis(850));
        assert!(h.events[count..].iter().any(|e| matches!(e, PlayerEvent::Notice(_))));
        for &n in missing {
            fs::rename(away(n), path(n)).unwrap();
        }
    }

    // One missing file accounts for two of four entries. Exactly half is enough.
    fs::rename(path(3), away(3)).unwrap();
    h.player.send(Request::ResumeLibrary(None));
    h.sync_playback();
    assert_eq!(h.state.playing_library, None);
    assert_eq!(h.queue_titles(), ["Alpha 1", "Alpha 2"]);
    assert_eq!(h.now(), Some("Alpha 2"));
    assert_eq!(h.state.position, Duration::from_millis(450));
}

#[test]
fn a_saved_stream_restores_offline_without_opening_a_file_or_losing_position() {
    check_restored_stream(false, false, Some("Sky & Friends"), Some("Ambient"));
}

#[test]
fn a_sequential_stream_restores_at_zero_and_rejects_seek() {
    check_restored_stream(true, false, None, None);
}

#[test]
fn a_buffered_stream_restores_the_position_and_mode_offline() {
    check_restored_stream(false, true, None, None);
}

fn check_restored_stream(sequential: bool, buffered: bool, album_artist: Option<&str>, genre: Option<&str>) {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let stream = honeyamp_plugins::source::Stream {
        sequential,
        buffered,
        url: "https://audio.example.org/sample.wav".into(),
        title: "Night".into(),
        artist: "Sky".into(),
        album: "Moon".into(),
        duration_ms: 12000,
        liked: None,
        actions: None,
        artwork: None,
        artist_id: None,
        album_id: None,
        album_artist: album_artist.map(str::to_owned),
        genre: genre.map(str::to_owned),
        year: None,
        disc: None,
        number: None,
        bitrate_kbps: None,
        extension: "wav".into(),
    };
    let item = honeyamp_core::net::playback::Remote::new("example.music".into(), [1; 32], "SongA".into(), &stream);
    let mut queue = honeyamp_core::queue::Queue::new();
    queue.insert_track(std::sync::Arc::new(item).queued(), Placement::End);
    queue.next(QueueEndPolicy::Stop);
    let position = Duration::from_secs(3);
    UserStore::open(&fixture.user_store)
        .unwrap()
        .save_session(&honeyamp_core::store::Session { queue: queue.snapshot(), position })
        .unwrap();
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.wait("a paused stream", |h| h.now() == Some("Night"));
    assert_eq!(h.state.playback, Playback::Paused);
    let position = if sequential { Duration::ZERO } else { position };
    let now = h.state.now_playing.as_ref().unwrap();
    assert_eq!(now.seekable(), !sequential);
    assert_eq!(now.remote.as_ref().unwrap().buffered, buffered);
    assert_eq!(now.artist, "Sky");
    assert_eq!(now.album_artist, album_artist.unwrap_or("Sky"));
    assert_eq!(now.genres, genre.as_slice());
    assert_eq!(h.state.queue.albums[0].artist, now.album_artist);
    assert_eq!(h.state.queue.albums[0].tracks[0].artist, now.artist);
    assert_eq!(h.state.position, position);
    assert_eq!(h.queue_titles(), ["Night"]);
    // The restored stream has no decoder yet. Editing the queue must not count as a new start.
    h.player.send(Request::Enqueue(Target::Track(h.track("Alpha 1")), Placement::End));
    h.sync_playback();
    assert_eq!(h.queue_titles(), ["Night", "Alpha 1"]);
    let added = h.entry("Alpha 1");
    h.player.send(Request::MoveQueue { entries: vec![added], anchor: added, after: true });
    h.player.command(Command::Seek(Change::To(60_000))).unwrap();
    h.player.command(Command::Undo).unwrap();
    h.sync_playback();
    assert_eq!(h.queue_titles(), ["Night"]);
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.state.position, if sequential { Duration::ZERO } else { Duration::from_secs(12) });
    h.player.command(Command::Previous).unwrap();
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.state.position, Duration::ZERO);
    h.player.command(Command::Seek(Change::By(3000))).unwrap();
    h.sync_playback();
    assert_eq!(failures(&h), 0);
    h.player.shutdown();
    assert_eq!(UserStore::open(&fixture.user_store).unwrap().load_session().unwrap().unwrap().position, position);
}

#[test]
fn playlist_plays_exact_occurrences_and_undo_restores_the_prior_queue() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Copper Lake"))));
    audio.advance(&mut h, 100);
    let prior = h.state.queue.clone();
    let [a, b] = ["Alpha 3", "Bravo 2"].map(|title| h.track(title));
    for shuffle in [Shuffle::Off, Shuffle::Tracks, Shuffle::Albums] {
        h.player.command(Command::Shuffle(Some(shuffle))).unwrap();
        h.player.send(Request::PlayTracks(vec![a, b, a]));
        audio.advance(&mut h, 100);
        assert_eq!(h.state.shuffle, shuffle);
        assert_eq!(h.queue_titles(), ["Alpha 3", "Bravo 2", "Alpha 3"]);
        let entries: Vec<_> =
            h.state.queue.albums.iter().flat_map(|album| album.tracks.iter().map(|t| t.entry)).collect();
        assert_ne!(entries[0], entries[2]);
        assert_eq!(h.state.queue.current, Some(entries[0]));
        assert_eq!(*h.state.up_next, entries[1..]);
        for &entry in &entries[1..] {
            h.player.command(Command::Next).unwrap();
            audio.advance(&mut h, 100);
            assert_eq!(h.state.queue.current, Some(entry));
        }
        h.player.command(Command::Undo).unwrap();
        h.sync_playback();
        assert_eq!(h.state.queue, prior);
    }
}

#[test]
fn rejected_playlists_report_errors_without_changing_playback_or_undo() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let track = h.track("Alpha 2");
    h.player.send(Request::PlayTracks(vec![track]));
    audio.advance(&mut h, 150);
    assert_eq!(h.queue_titles(), ["Alpha 2"]);
    let queue = h.state.queue.clone();
    let position = h.player.position();
    let missing = honeyamp_library::TrackKey::from_names("missing", "missing", 1, None, "missing");
    for (enabled, tracks, expected) in [
        (true, vec![], "empty"),
        (true, vec![track, missing, track], "not in the library"),
        (false, vec![track], "disabled"),
    ] {
        if !enabled {
            let mut config = fixture.config();
            config.library.playlists = false;
            h.player.send(Request::SetConfig(Box::new(config)));
            h.sync_playback();
        }
        h.events.clear();
        h.player.send(Request::PlayTracks(tracks));
        h.sync_playback();
        assert!(
            h.events.iter().any(|event| matches!(event, PlayerEvent::Error(text) if text.contains(expected))),
            "{:?}",
            h.events
        );
        assert_eq!(h.state.queue, queue);
        assert_eq!(h.player.position(), position);
    }
    h.player.command(Command::Undo).unwrap();
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 0);
}

#[test]
fn pause_publishes_the_last_frame_of_the_fade_without_another_command() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let (mut options, mut audio) = fixture.manual_options(fixture.config());
    options.engine.ramp = Duration::from_millis(20);
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 450);
    h.player.command(Command::PlayPause).unwrap();
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.state.position, Duration::from_millis(450));
    assert_eq!(audio.pull_without_sync(21 * FRAMES_PER_MS).frames, 20 * FRAMES_PER_MS);
    let settled = Duration::from_millis(470);
    h.wait("the pause fade to finish", |h| h.state.playback == Playback::Paused && h.state.position == settled);
    let position = Some((h.entry("Alpha 1"), settled));
    assert_eq!(h.player.position(), position);
    h.player.command(Command::QueueClear).unwrap();
    h.sync_playback();
    h.player.command(Command::Undo).unwrap();
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.player.position(), position);
    assert_eq!(audio.pull_without_sync(FRAMES_PER_MS).frames, 0);
    h.player.command(Command::Play).unwrap();
    audio.advance(&mut h, 50);
    assert_eq!(h.player.position(), Some((h.entry("Alpha 1"), Duration::from_millis(520))));
}

#[test]
fn undo_restores_the_previous_song_and_pause_after_a_replacement() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 450);
    h.player.command(Command::Pause).unwrap();
    h.sync_playback();
    let position = h.player.position();
    let order = h.state.up_next.clone();
    assert_eq!(position, Some((h.entry("Alpha 1"), Duration::from_millis(450))));
    h.player.send(Request::Play(Target::Album(h.album("Blue Harbor"))));
    audio.advance(&mut h, 200);
    assert_eq!(h.now(), Some("Bravo 1"));
    let discarded = h.entry("Bravo 1");
    h.player.command(Command::ToggleMute).unwrap();
    h.player.command(Command::Next).unwrap();
    h.sync_playback();
    h.player.command(Command::Undo).unwrap();
    h.sync_playback();
    assert_eq!(h.now(), Some("Alpha 1"));
    assert_eq!(h.state.playback, Playback::Paused);
    assert!(h.state.muted);
    assert_eq!(h.player.position(), position);
    assert_eq!(h.state.up_next, order);
    h.player.command(Command::Undo).unwrap();
    h.sync_playback();
    assert_eq!(h.player.position(), position);
    assert_eq!(notices(&h, "Nothing to undo").count(), 1);
    h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
    h.sync_playback();
    assert_ne!(h.entry("Bravo 1"), discarded);
}

#[test]
fn undo_of_a_reorder_after_the_queue_ends_stays_stopped() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let mut config = fixture.config();
    config.playback.queue_end = QueueEndPolicy::Stop;
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 350);
    let [a, b, c] = ["Alpha 1", "Alpha 2", "Alpha 3"].map(|name| h.entry(name));
    h.player.send(Request::MoveQueue { entries: vec![c], anchor: b, after: false });
    h.sync_playback();
    assert_eq!(*h.state.up_next, [c, b]);
    for _ in [a, c, b] {
        h.player.command(Command::Next).unwrap();
        h.sync_playback();
    }
    assert_eq!(h.state.playback, Playback::Stopped);
    h.player.command(Command::Undo).unwrap();
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Stopped);
    assert!(h.state.up_next.is_empty());
    h.player.command(Command::Previous).unwrap();
    h.sync_playback();
    assert_eq!(h.now(), Some("Alpha 3"));
}

#[test]
fn undo_of_an_edit_keeps_live_progress_and_ignores_invalid_moves() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 350);
    let [a, b, c] = ["Alpha 1", "Alpha 2", "Alpha 3"].map(|name| h.entry(name));
    h.player.send(Request::MoveQueue { entries: vec![a], anchor: b, after: true });
    h.player.send(Request::MoveQueue { entries: vec![a], anchor: a, after: true });
    audio.advance(&mut h, 400);
    h.player.command(Command::Undo).unwrap();
    h.sync_playback();
    assert_eq!(h.player.position(), Some((a, Duration::from_millis(750))));
    assert_eq!(*h.state.up_next, [b, c]);
    h.player.command(Command::QueueClear).unwrap();
    h.sync_playback();
    assert_eq!(h.now(), None);
    h.player.command(Command::Undo).unwrap();
    audio.advance(&mut h, 50);
    assert_eq!(h.player.position(), Some((a, Duration::from_millis(800))));
    assert_eq!(*h.state.up_next, [b, c]);
}

#[test]
fn queueing_right_after_playing_starts_playback() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    // Both requests reach the player in one go, and the engine gets both before decoding.
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
    audio.advance(&mut h, 350);
    assert_eq!(h.now(), Some("Alpha 1"));
    assert_eq!(h.player.position(), Some((h.entry("Alpha 1"), Duration::from_millis(350))));
    assert_eq!(h.state.queue.track_count, 5);
}

/// An output whose device probe is held until the player reports the timeout.
struct SlowOutput {
    inner: NullSink,
    release: Receiver<()>,
}

impl Output for SlowOutput {
    fn prepare(&mut self) -> Result<OutputInfo, OutputError> {
        let _ = self.release.recv();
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
    let (release, blocked) = mpsc::channel();
    options.output = OutputChoice::Custom(Box::new(SlowOutput { inner: NullSink::new(48_000), release: blocked }));
    options.start_timeout = Duration::from_millis(300);
    let mut h = Harness::start(options);
    // Drop the sender before the player, including on panic while waiting for the timeout.
    let release = release;
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.wait("the failed start", |h| notices(h, "did not start").next().is_some());
    h.wait("stopped", |h| h.state.playback == Playback::Stopped);
    drop(release);
}

#[test]
fn repeat_switches_gaplessly_and_next_skips_repeat_one() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let mut config = fixture.config();
    config.playback.queue_end = QueueEndPolicy::NextAlbum;
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 100);
    h.player.command(Command::Repeat(Some(Repeat::One))).unwrap();
    for _ in 0..3 {
        audio.advance(&mut h, 1_200);
        assert_eq!(h.now(), Some("Alpha 1"));
    }
    h.player.command(Command::Next).unwrap();
    audio.advance(&mut h, 100);
    assert_eq!(h.now(), Some("Alpha 2"));
    h.player.command(Command::Repeat(Some(Repeat::Block))).unwrap();
    h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
    for title in ["Alpha 3", "Alpha 1", "Alpha 2"] {
        audio.advance(&mut h, 1_200);
        assert_eq!(h.now(), Some(title));
    }
    h.player.command(Command::Repeat(Some(Repeat::All))).unwrap();
    for title in ["Alpha 3", "Bravo 1", "Bravo 2", "Alpha 1"] {
        audio.advance(&mut h, 1_200);
        assert_eq!(h.now(), Some(title));
    }
    assert_eq!(h.state.queue.albums.len(), 2);
    h.player.shutdown();
    let (mut restored, _audio) = Harness::start_manual(&fixture, fixture.config());
    restored.wait_ready();
    assert_eq!(restored.state.repeat, Repeat::All);
}

#[test]
fn previous_wraps_within_the_repeated_queue_or_block() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
    audio.advance(&mut h, 100);
    h.player.command(Command::Repeat(Some(Repeat::All))).unwrap();
    h.player.command(Command::Previous).unwrap();
    audio.advance(&mut h, 100);
    assert_eq!(h.now(), Some("Bravo 2"));
    h.player.command(Command::Repeat(Some(Repeat::Block))).unwrap();
    h.player.send(Request::Counted(Command::Previous, 2));
    audio.advance(&mut h, 100);
    assert_eq!(h.now(), Some("Bravo 2"));
    h.player.command(Command::Repeat(Some(Repeat::One))).unwrap();
    h.player.command(Command::Previous).unwrap();
    audio.advance(&mut h, 100);
    assert_eq!(h.now(), Some("Bravo 1"));
}

#[test]
fn repeat_skips_a_broken_entry_on_every_lap_after_one_failure() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    fs::remove_file(fixture.flac_root.join("Tin Foxes/1999 - Amber Fields/1-02. Alpha 2.flac")).unwrap();
    h.player.command(Command::Repeat(Some(Repeat::All))).unwrap();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 100);
    for title in ["Alpha 3", "Alpha 1", "Alpha 3"] {
        audio.advance(&mut h, 1_200);
        assert_eq!(h.now(), Some(title));
    }
    assert_eq!(failures(&h), 1);
}

#[test]
fn repeat_stops_when_the_only_entry_fails() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let track = h.track("Alpha 2");
    fs::remove_file(fixture.flac_root.join("Tin Foxes/1999 - Amber Fields/1-02. Alpha 2.flac")).unwrap();
    for (count, mode) in [Repeat::One, Repeat::Block, Repeat::All].into_iter().enumerate() {
        h.player.command(Command::Repeat(Some(mode))).unwrap();
        h.player.send(Request::PlayTracks(vec![track]));
        h.wait("failed and stopped", |h| failures(h) > count && h.state.playback == Playback::Stopped);
        h.sync_playback();
        assert_eq!(failures(&h), count + 1);
    }
}

#[test]
fn a_missing_file_while_shuffled_is_skipped_once_and_the_queue_goes_on() {
    require_encoders!();
    for shuffle in [Shuffle::Off, Shuffle::Albums, Shuffle::Tracks] {
        let fixture = Fixture::new(800);
        let mut config = fixture.config();
        config.playback.queue_end = QueueEndPolicy::NextAlbum;
        let (mut h, mut audio) = Harness::start_manual(&fixture, config);
        h.wait_ready();
        fs::remove_file(fixture.flac_root.join("Tin Foxes/1999 - Amber Fields/1-02. Alpha 2.flac")).expect("removed");
        h.player.command(Command::Shuffle(Some(shuffle))).expect("a player command");
        h.player.send(Request::Play(Target::Track(h.track("Alpha 1"))));
        audio.advance(&mut h, 1);
        h.wait("Alpha 1", |h| h.now() == Some("Alpha 1"));
        h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
        // After the queue (with Alpha 2 failing), the next album of the view follows.
        for _ in 0..4 {
            audio.advance(&mut h, 800);
        }
        assert!(h.now().is_some_and(|now| now.starts_with("Charlie")), "{shuffle:?}: {:?}", h.now());
        audio.advance(&mut h, 300);
        assert_eq!(failures(&h), 1, "{shuffle:?}: the broken file is skipped once: {:?}", h.events);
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
fn moving_upcoming_entries_updates_buffered_audio_and_the_saved_session() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    h.player.send(Request::Enqueue(Target::Album(h.album("Blue Harbor")), Placement::End));
    audio.advance(&mut h, 350);
    let playing = h.player.position();
    let [a, b, c, d, e] = ["Alpha 1", "Alpha 2", "Alpha 3", "Bravo 1", "Bravo 2"].map(|name| h.entry(name));
    h.player.send(Request::MoveQueue { entries: vec![d, e], anchor: a, after: true });
    h.sync_playback();
    assert_eq!(h.player.position(), playing);
    assert_eq!(*h.state.up_next, [d, e, b, c]);
    assert!(h.state.queue.albums[1].whole);
    audio.advance(&mut h, 900);
    assert_eq!(h.now(), Some("Bravo 1"));
    h.player.send(Request::MoveQueue { entries: vec![c], anchor: e, after: false });
    h.sync_playback();
    assert_eq!(*h.state.up_next, [c, e, b]);
    assert_eq!(h.player.position(), Some((d, Duration::from_millis(50))));
    h.player.shutdown();

    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("restored queue", |h| h.now() == Some("Bravo 1") && h.state.playback == Playback::Paused);
    assert_eq!(h.queue_titles(), ["Alpha 1", "Bravo 1", "Alpha 3", "Bravo 2", "Alpha 2"]);
    assert!(h.state.queue.albums.iter().all(|block| !block.whole));
}

#[test]
fn playing_an_album_row_with_a_repeated_track_id_starts_at_the_selected_file() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let file = fixture.flac_root.join("Tin Foxes/1999 - Amber Fields/1-01. Alpha 1.flac");
    let second = file.with_file_name("1-01. Second copy.flac");
    fs::copy(&file, &second).unwrap();
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let key = h.track("Alpha 1");
    h.player.send(Request::PlayAlbumFile(key, second.clone()));
    audio.advance(&mut h, 100);
    assert_eq!(h.state.now_playing.as_ref().unwrap().path, second);
    assert_eq!(h.queue_titles(), ["Alpha 1", "Alpha 1", "Alpha 2", "Alpha 3"]);
    h.player.send(Request::SelectionAtFiles(vec![(Target::Track(key), Some(second.clone()))], Some(Placement::End)));
    h.sync_playback();
    let last = h.state.queue.albums.last().unwrap().tracks.last().unwrap();
    assert_eq!(last.file.as_ref(), Some(&second));
    h.player.send(Request::PlayAlbumFile(key, file.with_extension("gone")));
    h.sync_playback();
    assert_eq!(h.state.now_playing.as_ref().unwrap().path, second);
    assert_eq!(h.state.queue.track_count, 5);
}

#[test]
fn selected_files_with_identical_tags_keep_their_own_paths() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let key = h.track("Alpha 1");
    let flac = fixture.flac_root.join("Tin Foxes/1999 - Amber Fields/1-01. Alpha 1.flac");
    let opus = fixture.opus_root.join("Tin Foxes/1999 - Amber Fields/1-01. Alpha 1.opus");
    let pick = |path| (Target::Track(key), Some(path));
    h.player.send(Request::SelectionAtFiles(vec![pick(opus.clone()), pick(flac.clone())], None));
    h.sync_playback();
    let files = |h: &Harness| {
        h.state
            .queue
            .albums
            .iter()
            .flat_map(|album| &album.tracks)
            .map(|track| track.file.clone().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(files(&h), [opus.clone(), flac.clone()]);
    h.player.send(Request::SelectionAtFiles(vec![pick(flac.clone()), pick(opus.with_extension("missing"))], None));
    h.sync_playback();
    assert_eq!(files(&h), [opus, flac]);
}

#[test]
fn moving_buffered_audio_before_the_cursor_does_not_replay_the_current_track() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 1_199);
    let first = h.entry("Alpha 1");
    let next = h.entry("Alpha 2");
    let last = h.entry("Alpha 3");
    h.player.send(Request::MoveQueue { entries: vec![next], anchor: first, after: false });
    audio.advance(&mut h, 2);
    assert_eq!(h.now(), Some("Alpha 2"));
    assert_eq!(*h.state.up_next, [last]);
    audio.advance(&mut h, 1_200);
    assert_eq!(h.now(), Some("Alpha 3"));
    audio.advance(&mut h, 1_199);
    assert_eq!(h.state.playback, Playback::Stopped);
}

#[test]
fn lyric_offset_after_queue_end_does_not_edit_the_previous_track() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    let track = h.track("Bravo 1");
    h.player.send(Request::Selection(vec![Target::Track(track)], None));
    audio.advance(&mut h, 100);
    assert!(h.lyrics.as_ref().is_some_and(|l| l.is_synced()));
    audio.pull(&mut h, 2_000 * FRAMES_PER_MS);
    assert_eq!(h.state.playback, Playback::Stopped);
    h.player.command(Command::LyricsOffset(Change::By(100))).unwrap();
    h.sync_playback();
    h.player.shutdown();
    assert_eq!(UserStore::open(&fixture.user_store).unwrap().lyric_offset(&track.to_string()).unwrap(), 0);
}

#[test]
fn moving_the_buffered_next_track_at_the_boundary_never_replays_it() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 1_199);
    let next = h.entry("Alpha 2");
    let last = h.entry("Alpha 3");
    h.player.send(Request::MoveQueue { entries: vec![next], anchor: last, after: true });
    audio.advance(&mut h, 2);
    assert_eq!(h.now(), Some("Alpha 2"));
    assert_eq!(*h.state.up_next, [last]);
    audio.advance(&mut h, 1_200);
    assert_eq!(h.now(), Some("Alpha 3"));
    audio.advance(&mut h, 1_199);
    assert_eq!(h.state.playback, Playback::Stopped);
}

#[test]
fn play_next_at_a_track_boundary_plays_every_track_once() {
    require_encoders!();
    let fixture = Fixture::new(2_000);
    let mut config = fixture.config();
    config.playback.play_count_fraction = 1.0;
    let (mut options, mut audio) = fixture.manual_options(config);
    // Alpha 2 is already buffered when we enqueue inside the engine's 250 ms window.
    options.engine.buffer = Duration::from_secs(3);
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    let track_frames = 2_000 * FRAMES_PER_MS;
    audio.advance_frames(&mut h, track_frames - 1);
    assert_eq!(h.now(), Some("Alpha 1"));
    let first = h.entry("Alpha 1");
    let before_boundary = Duration::from_secs(2) - Duration::from_secs_f64(1.0 / 48_000.0);
    assert_eq!(h.player.position(), Some((first, before_boundary)));
    h.player.send(Request::Enqueue(Target::Track(h.track("Charlie 1")), Placement::Next));
    h.sync_playback();
    assert_eq!(h.queue_titles(), ["Alpha 1", "Charlie 1", "Alpha 2", "Alpha 3"]);
    assert_eq!(h.player.position(), Some((first, before_boundary)));

    // The engine keeps Alpha 2, then plays the insertion and the remaining track.
    audio.advance_frames(&mut h, 2);
    assert_eq!(h.now(), Some("Alpha 2"));
    for next in ["Charlie 1", "Alpha 3"] {
        audio.advance_frames(&mut h, track_frames);
        assert_eq!(h.now(), Some(next));
    }
    audio.advance_frames(&mut h, track_frames - 1);
    h.wait("the queue to end", |h| h.state.playback == Playback::Stopped);
    let counted: Vec<_> = h
        .events
        .iter()
        .filter_map(|event| match event {
            PlayerEvent::PlayCounted { track, .. } => Some(*track),
            _ => None,
        })
        .collect();
    assert_eq!(counted, ["Alpha 1", "Alpha 2", "Charlie 1", "Alpha 3"].map(|title| h.track(title)));
    assert_eq!(failures(&h), 0);
}

/// Return after the catalog has moved an album. The index stays locked until
/// the caller has exercised the player against the previous snapshot.
fn delayed_startup(
    fixture: &Fixture,
    album: &str,
    before_scan: impl FnOnce(&mut Harness),
) -> (Harness, common::ManualPlayback, Duration) {
    let (mut h, mut audio) = Harness::start_manual(fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::PlayTracks(vec![h.track("Bravo 1"), h.track("Alpha 1"), h.track("Bravo 1")]));
    audio.advance(&mut h, 750);
    let saved = h.player.position().unwrap().1;
    h.player.shutdown();

    let album = fixture.flac_root.join("Tin Foxes").join(album);
    fs::rename(&album, album.with_file_name("Moved")).unwrap();
    let blocker = rusqlite::Connection::open(fixture.cache.join("library/library.sqlite")).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (mut h, audio) = Harness::start_manual(fixture, fixture.config());
    h.wait("cached album", |h| h.view.as_ref().is_some_and(|view| view.albums().count() == 3));
    before_scan(&mut h);
    h.sync_playback();
    assert!(!h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    drop(blocker);
    h.wait_ready();
    h.sync_playback();
    assert_eq!(failures(&h), 0);
    (h, audio, saved)
}

#[test]
fn a_missing_flac_keeps_its_lyric_offset_across_shutdown_and_a_new_master() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let wav = fixture.path().join("tone.wav");
    let original = fixture.flac_root.join("original/1.flac");
    let tags = [("TITLE", "Lullaby"), ("ALBUM", "Live"), ("ARTIST", "Tin Foxes"), ("TRACKNUMBER", "1")];
    fixture.flac(&wav, &original, &[], &tags);
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("original", |h| h.view.as_ref().is_some_and(|view| view.albums().count() == 4));
    let key = h.track("Lullaby");
    UserStore::open(&fixture.user_store).unwrap().set_lyric_offset(&key.to_string(), 320).unwrap();
    fs::remove_file(original).unwrap();
    h.events.clear();
    h.player.send(Request::Rescan);
    h.wait_ready();
    h.player.shutdown();

    // Neither index contains the first master now. The second copy must
    // start with its own offset, even though its tags and duration match.
    let mut bytes = fs::read(&wav).unwrap();
    bytes[48] ^= 0x20;
    fs::write(&wav, bytes).unwrap();
    fixture.flac(&wav, &fixture.flac_root.join("different/1.flac"), &[], &tags);
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("replacement", |h| h.view.as_ref().is_some_and(|view| view.albums().count() == 4));
    let other = h.track("Lullaby");
    h.player.shutdown();
    assert_ne!(other, key);
    let store = UserStore::open(&fixture.user_store).unwrap();
    assert_eq!(store.lyric_offset(&key.to_string()).unwrap(), 320);
    assert_eq!(store.lyric_offset(&other.to_string()).unwrap(), 0);
}

#[test]
fn upgrading_a_shared_flac_key_keeps_each_queued_file_and_the_saved_position() {
    require_encoders!();
    upgrade_shared_flac_queue(UpgradeIndex::Old);
}

#[test]
fn upgrading_a_shared_flac_key_without_the_old_index_keeps_each_queued_file() {
    require_encoders!();
    upgrade_shared_flac_queue(UpgradeIndex::Missing);
}

#[test]
fn upgrading_a_shared_flac_key_after_restoring_only_the_old_profile_keeps_each_file() {
    require_encoders!();
    upgrade_shared_flac_queue(UpgradeIndex::Current);
}

#[test]
fn after_upgrade_swapping_flac_paths_does_not_change_the_queued_recordings() {
    require_encoders!();
    let fixture = upgrade_shared_flac_queue(UpgradeIndex::Missing);
    let saved = UserStore::open(&fixture.user_store).unwrap().load_session().unwrap().unwrap();
    let first = &saved.queue.entries[0].track.path;
    let second = &saved.queue.entries[1].track.path;
    let temp = fixture.path().join("temp.flac");
    fs::rename(first, &temp).unwrap();
    fs::rename(second, first).unwrap();
    fs::rename(&temp, second).unwrap();
    fs::remove_file(fixture.cache.join("library/library.snapshot")).unwrap();
    fs::remove_file(fixture.cache.join("library/library.sqlite")).unwrap();

    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("swapped files", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    h.sync_playback();
    assert_eq!(&h.state.now_playing.as_ref().unwrap().path, second);
    assert_eq!(h.player.position().unwrap().1, saved.position);
    h.player.shutdown();
    let current = UserStore::open(&fixture.user_store).unwrap().load_session().unwrap().unwrap();
    assert_eq!(current.queue.entries.len(), saved.queue.entries.len());
    for (after, before) in current.queue.entries.iter().zip(&saved.queue.entries) {
        assert_eq!(after.track.key, before.track.key);
        assert_ne!(after.track.path, before.track.path);
    }
}

enum UpgradeIndex {
    Old,
    Missing,
    Current,
}

fn upgrade_shared_flac_queue(index: UpgradeIndex) -> Fixture {
    let fixture = Fixture::new(3_000);
    let wav = fixture.path().join("tone.wav");
    let tags = [("TITLE", "Lullaby"), ("ALBUM", "Live"), ("ARTIST", "Tin Foxes"), ("TRACKNUMBER", "1")];
    for folder in ["a", "b"] {
        fixture.flac(&wav, &fixture.flac_root.join(folder).join("1.flac"), &[], &tags);
        let mut bytes = fs::read(&wav).unwrap();
        bytes[48] ^= 0x20;
        fs::write(&wav, bytes).unwrap();
    }

    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("both masters", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    let library = h.view.as_ref().unwrap().catalog.library();
    let keys: Vec<_> = library.tracks.iter().filter(|t| t.title == "Lullaby").map(|t| t.key).collect();
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1]);
    h.player.send(Request::PlayTracks(vec![keys[1], keys[0], keys[1]]));
    audio.advance(&mut h, 450);
    h.player.shutdown();
    let expected = UserStore::open(&fixture.user_store).unwrap().load_session().unwrap().unwrap();

    // A 0.4.0 profile can return with its original index, no cache or a newer snapshot.
    if !matches!(index, UpgradeIndex::Current) {
        fs::remove_file(fixture.cache.join("library/library.snapshot")).unwrap();
    }
    let path = fixture.cache.join("library/library.sqlite");
    if matches!(index, UpgradeIndex::Old) {
        let index = rusqlite::Connection::open(path).unwrap();
        index.execute_batch("ALTER TABLE files DROP COLUMN flac_signature; UPDATE files SET unsettled = 0;").unwrap();
        index.pragma_update(None, "user_version", (3 << 16) | 5).unwrap();
    } else if matches!(index, UpgradeIndex::Missing) {
        fs::remove_file(path).unwrap();
    }
    let profile = rusqlite::Connection::open(&fixture.user_store).unwrap();
    profile.execute("INSERT INTO settings (key, value) VALUES ('library.legacy_queue.v1', '1')", []).unwrap();
    profile.execute("UPDATE session_entries SET track_key = ?1", [keys[0].to_string()]).unwrap();
    profile.execute("DELETE FROM settings WHERE key GLOB 'flac:*' OR key = 'library.flac_versions.v1'", []).unwrap();
    drop(profile);

    for _ in 0..2 {
        let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
        h.wait("upgraded index", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
        h.sync_playback();
        assert_eq!(h.state.now_playing.as_ref().unwrap().path, expected.queue.entries[0].track.path);
        assert_eq!(h.player.position().unwrap().1, expected.position);
        h.player.shutdown();
        let saved = UserStore::open(&fixture.user_store).unwrap().load_session().unwrap().unwrap();
        assert_eq!(saved.queue.entries, expected.queue.entries);
    }
    fixture
}

#[test]
fn a_queue_newer_than_the_startup_index_keeps_its_last_track() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.shutdown();
    let snapshot = fixture.cache.join("library/library.snapshot");
    let earlier = fs::read(&snapshot).unwrap();
    fixture.flac(
        &fixture.path().join("tone.wav"),
        &fixture.flac_root.join("late/1.flac"),
        &[],
        &[("TITLE", "Late"), ("ALBUM", "Live"), ("ARTIST", "Tin Foxes")],
    );
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("fourth album", |h| h.view.as_ref().is_some_and(|view| view.albums().count() == 4));
    let titles = ["Alpha 1", "Bravo 1", "Late"];
    h.player.send(Request::PlayTracks(titles.iter().map(|title| h.track(title)).collect()));
    audio.advance(&mut h, 450);
    h.player.shutdown();

    // The profile was saved but the last snapshot write did not finish.
    fs::write(&snapshot, earlier).unwrap();
    let blocker = rusqlite::Connection::open(fixture.cache.join("library/library.sqlite")).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait("older snapshot", |h| h.view.as_ref().is_some_and(|view| view.albums().count() == 3));
    h.settle(Duration::from_millis(100));
    assert!(!h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    drop(blocker);
    h.wait("full scan", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    h.sync_playback();
    assert_eq!(h.queue_titles(), titles);
    assert_eq!(failures(&h), 0);
}

#[test]
fn startup_keeps_a_warm_session_when_only_the_current_file_is_left() {
    require_encoders!();
    for played in [true, false] {
        let fixture = Fixture::new(3_000);
        let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
        h.wait_ready();
        let titles = ["Alpha 1", "Bravo 1", "Bravo 1"];
        if played {
            h.player.send(Request::PlayTracks(titles.map(|name| h.track(name)).to_vec()));
            audio.advance(&mut h, 750);
        } else {
            for name in titles {
                h.player.send(Request::Enqueue(Target::Track(h.track(name)), Placement::End));
            }
            h.wait("stopped queue", |h| h.state.queue.track_count == 3);
        }
        let position = h.player.position().map(|(_, p)| p);
        h.player.shutdown();

        let album = fixture.flac_root.join("Tin Foxes/2004 - Blue Harbor");
        let away = fixture.flac_root.with_file_name("away");
        fs::rename(&album, &away).unwrap();
        let blocker = rusqlite::Connection::open(fixture.cache.join("library/library.sqlite")).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
        h.wait("cached album", |h| h.view.as_ref().is_some_and(|v| v.albums().count() == 3));
        h.settle(Duration::from_millis(100));
        assert!(!h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
        drop(blocker);
        h.wait("scan after removal", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
        h.sync_playback();
        assert_eq!(h.state.queue.track_count, 0, "partial queue after rescan, played={played}");
        assert!(notices(&h, "kept until they are back").next().is_some());
        h.player.shutdown();

        let session = UserStore::open(&fixture.user_store).unwrap().load_session().unwrap().unwrap();
        assert_eq!(session.queue.entries.len(), 3);
        assert_eq!(session.position, position.unwrap_or_default());
        fs::rename(&away, &album).unwrap();
        let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
        h.wait_ready();
        h.sync_playback();
        assert_eq!(h.queue_titles(), titles);
        assert_eq!(h.player.position().map(|(_, p)| p), position);
    }
}

#[test]
fn a_moved_song_waits_for_the_startup_scan_without_skipping_or_losing_its_position() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio, saved) = delayed_startup(&fixture, "2004 - Blue Harbor", |_| {});
    assert_eq!(h.now(), Some("Bravo 1"));
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.player.position().unwrap().1, saved);
    assert_eq!(h.queue_titles(), ["Bravo 1", "Alpha 1", "Bravo 1"]);
    h.player.command(Command::Play).unwrap();
    audio.advance(&mut h, 100);
    assert_eq!(h.now(), Some("Bravo 1"));
    assert_eq!(h.player.position().unwrap().1, saved + Duration::from_millis(100));
}

#[test]
fn startup_plays_an_unchanged_file_before_a_slow_scan_finishes() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (h, _, saved) = delayed_startup(&fixture, "1999 - Amber Fields", |h| {
        h.wait("resume before scan", |h| h.now() == Some("Bravo 1") && h.state.playback == Playback::Paused);
    });
    assert_eq!(h.player.position().unwrap().1, saved);
}

#[test]
fn startup_obeys_play_while_waiting_for_a_moved_track() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio, saved) = delayed_startup(&fixture, "2004 - Blue Harbor", |h| {
        h.player.command(Command::PlayPause).unwrap();
    });
    audio.advance(&mut h, 100);
    assert_eq!(h.state.playback, Playback::Playing);
    assert_eq!(h.now(), Some("Bravo 1"));
    assert_eq!(h.player.position().unwrap().1, saved + Duration::from_millis(100));
}

#[test]
fn startup_keeps_the_saved_position_when_play_is_cancelled_during_the_scan() {
    require_encoders!();
    for cancel in [Command::PlayPause, Command::Pause, Command::Stop] {
        let fixture = Fixture::new(3_000);
        let (h, _, saved) = delayed_startup(&fixture, "2004 - Blue Harbor", |h| {
            h.player.command(Command::PlayPause).unwrap();
            h.player.command(cancel).unwrap();
        });
        assert_eq!(h.state.playback, Playback::Paused);
        assert_eq!(h.now(), Some("Bravo 1"));
        assert_eq!(h.player.position().unwrap().1, saved);
    }
}

#[test]
fn startup_does_not_revive_a_cleared_queue_after_a_late_scan() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (h, _, _) = delayed_startup(&fixture, "2004 - Blue Harbor", |h| {
        h.player.command(Command::Play).unwrap();
        h.player.command(Command::QueueClear).unwrap();
    });
    assert_eq!(h.state.queue.track_count, 0);
    h.player.shutdown();
    let (mut h, _) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.sync_playback();
    assert_eq!(h.state.queue.track_count, 0);
}

#[test]
fn startup_does_not_replace_a_new_queue_after_a_late_scan() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio, _) = delayed_startup(&fixture, "2004 - Blue Harbor", |h| {
        h.player.send(Request::PlayTracks(vec![h.track("Alpha 2")]));
    });
    audio.advance(&mut h, 100);
    assert_eq!(h.now(), Some("Alpha 2"));
    assert_eq!(h.queue_titles(), ["Alpha 2"]);
}

#[test]
fn reopening_after_folder_removal_never_publishes_the_old_catalog() {
    require_encoders!();
    for keep_opus in [false, true] {
        let fixture = Fixture::new(3_000);
        let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
        h.wait_ready();
        h.player.send(Request::Play(Target::Album(h.album("Blue Harbor"))));
        audio.advance(&mut h, 200);
        h.player.shutdown();

        let mut config = fixture.config();
        config.library.roots.remove(0);
        if !keep_opus {
            config.library.roots.clear();
        }
        let roots = config.library.roots.clone();
        let (mut h, _audio) = Harness::start_manual(&fixture, config);
        h.wait("only albums from configured folders", |h| {
            assert_eq!(h.state.queue.track_count, 0, "restored a track from a removed folder");
            if let Some(view) = &h.view {
                let library = view.catalog.library();
                assert!(library.roots.iter().all(|root| roots.contains(root)), "published a removed folder");
            }
            h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_)))
        });
        h.wait("the updated library", |h| {
            h.view.as_ref().is_some_and(|view| {
                view.catalog.library().roots == roots && view.catalog.library().albums.len() == usize::from(keep_opus)
            })
        });
        h.wait_search("removed album stays out of search", "Blue Harbor", |r| r.sections.is_empty());
        h.sync_playback();
        assert_eq!(h.state.queue.track_count, 0);
        h.player.shutdown();
    }
}

#[test]
fn removing_one_copy_keeps_the_queue_and_position_with_the_other() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 750);
    let saved = h.player.position().unwrap().1;
    let titles = h.queue_titles();
    h.player.shutdown();

    let mut config = fixture.config();
    config.library.roots.remove(0);
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait("session with the remaining copy", |h| h.state.playback == Playback::Paused);
    assert_eq!(h.queue_titles(), titles);
    assert_eq!(h.player.position().unwrap().1, saved);
    assert_eq!(h.view.as_ref().unwrap().catalog.library().roots, std::slice::from_ref(&fixture.opus_root));
    h.player.command(Command::Play).unwrap();
    audio.advance(&mut h, 100);
    assert_eq!(h.now(), Some("Alpha 1"));
    assert!(h.player.position().unwrap().1 > saved);
    assert_eq!(failures(&h), 0);
    h.player.shutdown();
}

#[test]
fn removing_the_playing_folder_skips_to_the_next_remaining_track() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Blue Harbor"))));
    h.player.send(Request::Enqueue(Target::Track(h.track("Alpha 1")), Placement::End));
    audio.advance(&mut h, 200);
    assert_eq!(h.now(), Some("Bravo 1"));

    let mut config = fixture.config();
    config.library.roots.remove(0);
    h.player.send(Request::SetConfig(Box::new(config)));
    h.wait("only the remaining track", |h| h.state.queue.track_count == 1);
    audio.advance(&mut h, 200);
    assert_eq!(h.now(), Some("Alpha 1"));
    assert_eq!(h.state.playback, Playback::Playing);
    assert_eq!(failures(&h), 0);
    h.player.shutdown();
}

#[test]
fn fixing_invalid_config_to_an_empty_list_drops_cached_roots() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.shutdown();

    let (mut h, _audio) = Harness::start_manual(&fixture, Config::after_load_error());
    h.wait_ready();
    assert!(!h.state.ui.network);
    h.player.send(Request::SetConfig(Box::default()));
    h.wait("valid empty folder list", |h| {
        h.view.as_ref().is_some_and(|view| {
            let library = view.catalog.library();
            library.roots.is_empty() && library.tracks.is_empty()
        })
    });
    h.player.shutdown();
}

#[test]
fn cached_session_keeps_its_position_while_the_drive_is_away() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 750);
    let saved = h.player.position().expect("playing").1;
    assert!(!saved.is_zero());
    h.player.shutdown();

    let away = |path: &Path| path.with_extension("away");
    for root in [&fixture.flac_root, &fixture.opus_root] {
        fs::rename(root, away(root)).unwrap();
    }
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.player.command(Command::Play).unwrap();
    h.wait("offline scan", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    h.player.command(Command::Play).unwrap();
    h.sync_playback();
    assert_eq!(h.state.playback, Playback::Paused);
    assert_eq!(h.now(), Some("Alpha 1"));
    assert_eq!(h.player.position().unwrap().1, saved);
    assert_eq!(failures(&h), 0);

    for root in [&fixture.flac_root, &fixture.opus_root] {
        fs::rename(away(root), root).unwrap();
    }
    h.events.clear();
    h.player.send(Request::Rescan);
    h.wait("drive restored", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    assert_eq!(h.state.playback, Playback::Paused);
    h.player.command(Command::Play).unwrap();
    audio.advance(&mut h, 100);
    assert_eq!(h.now(), Some("Alpha 1"));
    assert_eq!(h.player.position().unwrap().1, saved + Duration::from_millis(100));
}

#[test]
fn a_session_whose_tracks_are_missing_is_kept_until_they_are_back() {
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 100);
    assert_eq!(h.now(), Some("Alpha 1"));
    h.player.shutdown();

    // The cache is gone and the music folders are not there (a drive not mounted).
    let away =
        |path: &Path| path.with_file_name(format!("{}-away", path.file_name().and_then(|n| n.to_str()).unwrap_or("")));
    fs::remove_dir_all(&fixture.cache).expect("cache removed");
    for root in [&fixture.flac_root, &fixture.opus_root] {
        fs::rename(root, away(root)).expect("moved away");
    }
    let mut h = Harness::start(fixture.options(fixture.config()));
    h.wait("the scan", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    h.wait("the notice", |h| notices(h, "kept until they are back").next().is_some());
    h.player.shutdown();
    let mut store = UserStore::open(&fixture.user_store).expect("store");
    let session = store.load_session().expect("readable").expect("still there");
    assert_eq!(session.queue.entries.len(), 3);

    for root in [&fixture.flac_root, &fixture.opus_root] {
        fs::rename(away(root), root).expect("back");
    }
    let (mut h, _audio) = Harness::start_manual(&fixture, fixture.config());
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
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Blue Harbor"))));
    audio.advance(&mut h, 1_000);
    assert_eq!(h.now(), Some("Bravo 1"));
    h.wait("one play", |h| h.plays_counted() == 1);
    // "Previous" after the threshold plays it again from the start: a new listen.
    h.player.command(Command::Previous).expect("a player command");
    let entry = h.entry("Bravo 1");
    audio.advance(&mut h, 100);
    assert_eq!(h.player.position(), Some((entry, Duration::from_millis(100))));
    audio.advance(&mut h, 900);
    h.wait("a second play", |h| h.plays_counted() == 2);

    // Its file moves while it plays: it goes on from there, and that is not a new play.
    let old = fixture.flac_root.join("Tin Foxes/2004 - Blue Harbor");
    let new = fixture.flac_root.join("Tin Foxes/2004 - Blue Harbor (remaster)");
    fs::rename(&old, &new).expect("moved");
    let scans = |h: &Harness| h.events.iter().filter(|e| matches!(e, PlayerEvent::LibraryScanned(_))).count();
    let before = scans(&h);
    h.player.send(Request::Rescan);
    h.wait("the rescan", |h| scans(h) > before);
    h.sync_playback();
    assert_eq!(h.now(), Some("Bravo 1"), "moved while it plays");
    audio.advance(&mut h, 2_001);
    assert_eq!(h.now(), Some("Bravo 2"));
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
    let (mut options, mut audio) = fixture.manual_options(fixture.config());
    options.position_updates = false;
    let mut h = Harness::start(options);
    h.wait_ready();
    h.player.command(Command::Volume(honeyamp_core::command::Change::To(35))).expect("a player command");
    h.player.command(Command::ToggleMute).expect("a player command");
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 500);
    assert_eq!(h.player.position(), Some((h.entry("Alpha 1"), Duration::from_millis(500))));
    assert_eq!(h.position, None, "no position updates were sent");
    assert!(h.player.spectrum_tap().sample_rate() > 0, "the spectrum tap follows the output");
    h.player.shutdown();

    let mut h = Harness::start(fixture.options(fixture.config()));
    h.wait("the kept volume", |h| h.state.volume == 35 && h.state.muted);
}

#[test]
fn the_volume_reaching_zero_pauses_when_asked_and_rising_does_not_resume() {
    use honeyamp_core::command::Change;
    require_encoders!();
    let fixture = Fixture::new(3_000);
    let mut config = fixture.config();
    config.playback.pause_at_zero_volume = true;
    let (mut h, mut audio) = Harness::start_manual(&fixture, config);
    h.wait_ready();
    h.player.command(Command::Volume(Change::To(10))).expect("a player command");
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 1);
    assert_eq!(h.state.playback, Playback::Playing);
    h.player.command(Command::Volume(Change::By(-10))).expect("a player command");
    h.wait("paused at 0", |h| {
        h.state.playback == Playback::Paused && h.state.volume == 0 && h.state.paused_at_zero_volume
    });
    h.player.command(Command::Volume(Change::By(5))).expect("a player command");
    h.wait("louder, still paused", |h| h.state.volume == 5 && !h.state.paused_at_zero_volume);
    assert_eq!(audio.pull(&mut h, FRAMES_PER_MS).frames, 0);
    assert_eq!(h.state.playback, Playback::Paused, "raising the volume does not resume");
    // Muting is not the volume reaching 0.
    h.player.command(Command::Play).expect("a player command");
    h.player.command(Command::ToggleMute).expect("a player command");
    h.wait("muted, playing", |h| h.state.muted && h.state.playback == Playback::Playing);
    h.player.shutdown();

    // Off by default: the track plays on unheard.
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 1);
    assert_eq!(h.state.playback, Playback::Playing);
    h.player.command(Command::Volume(Change::To(0))).expect("a player command");
    h.wait("at 0", |h| h.state.volume == 0);
    audio.advance(&mut h, 200);
    assert_eq!(h.state.playback, Playback::Playing);
    assert!(!h.state.paused_at_zero_volume);
}

fn start_with_preferences(dir: &Path) -> Harness {
    let path = dir.join("config.toml");
    let config = Config::load(&path).map_or_else(|_| Config::after_load_error(), |loaded| loaded.config);
    let mut options = PlayerOptions::with_paths(config, dir.join("cache"), dir.join("user.db"));
    options.config_file = Some(path);
    options.output = OutputChoice::Custom(Box::new(NullSink::new(48_000)));
    options.watch = false;
    options.search_threads = Some(2);
    let mut h = Harness::start(options);
    h.sync_playback();
    h
}

#[test]
fn preferences_migrate_once_then_commands_and_manual_edits_use_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let store = UserStore::open(dir.path().join("user.db")).unwrap();
    for (key, value) in [
        ("ui.waveform", "false"),
        ("ui.spectrum", "false"),
        ("ui.language", "ru"),
        ("ui.scale", "115"),
        ("ui.filter_order", "view"),
        ("ui.power", "saver"),
        ("network", "false"),
        ("ui.musicbrainz_warnings", "false"),
        ("ui.artist_pictures", "false"),
    ] {
        store.set_setting(key, value).unwrap();
    }
    let other = "# my settings\n[playback]\nqueue_end = \"stop\"\n\n";
    fs::write(&path, format!("{other}[appearance]\nui_scale = 90 # laptop\n")).unwrap();
    let mut h = start_with_preferences(dir.path());
    assert_eq!(h.state.ui.ui_scale, 115);
    assert!(!h.state.ui.network);
    let migrated = Config::load(&path).unwrap().config;
    let appearance = migrated.appearance;
    assert_eq!(appearance.ui_scale, 115);
    assert_eq!(appearance.language.code(), "ru");
    assert_eq!(appearance.filter_order, FilterOrder::View);
    assert_eq!(appearance.power, PowerSetting::Saver);
    assert!(!appearance.waveform && !appearance.spectrum && !appearance.artist_pictures);
    assert!(!migrated.network.enabled && !migrated.library.musicbrainz_warnings);

    h.player.command(Command::UiScale(125)).unwrap();
    h.player.command(Command::Network(Switch::On)).unwrap();
    h.sync_playback();
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with(other) && saved.contains("ui_scale = 125 # laptop"), "{saved}");
    assert!(Config::load(&path).unwrap().config.network.enabled);

    let manual = "[appearance]\nui_scale = 105\nwaveform = true\n[network]\nenabled = true\n";
    fs::write(&path, manual).unwrap();
    h.player.send(Request::SetConfig(Box::new(Config::load(&path).unwrap().config)));
    h.sync_playback();
    assert_eq!(h.state.ui.ui_scale, 105);
    assert!(h.state.ui.waveform && h.state.ui.network);
    h.player.shutdown();
    assert_eq!(store.setting("ui.scale").unwrap().as_deref(), Some("115"));
    assert_eq!(store.setting("network").unwrap().as_deref(), Some("false"));

    let restarted = start_with_preferences(dir.path());
    assert_eq!(restarted.state.ui.ui_scale, 105);
    assert!(restarted.state.ui.waveform && restarted.state.ui.network);
    assert_eq!(fs::read_to_string(&path).unwrap(), manual);
}

#[test]
fn preferences_migration_preserves_an_offline_choice_in_either_place() {
    for (legacy, file, expected) in [(true, false, false), (false, true, false), (true, true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let store = UserStore::open(dir.path().join("user.db")).unwrap();
        store.set_setting("network", &legacy.to_string()).unwrap();
        fs::write(&path, format!("[network]\nenabled = {file} # laptop\n")).unwrap();
        let mut h = start_with_preferences(dir.path());
        assert_eq!(h.state.ui.network, expected);
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("[network]\nenabled = {expected} # laptop\n"));
        h.player.command(Command::Network(Switch::On)).unwrap();
        h.sync_playback();
        h.player.shutdown();
        assert!(start_with_preferences(dir.path()).state.ui.network);
    }
}

#[test]
fn preferences_can_go_offline_when_a_pending_file_edit_is_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut h = start_with_preferences(dir.path());
    assert!(h.state.ui.network);
    let broken = "[network]\nenabled = ";
    fs::write(&path, broken).unwrap();
    h.player.command(Command::Network(Switch::Off)).unwrap();
    h.sync_playback();
    assert!(!h.state.ui.network);
    assert_eq!(fs::read_to_string(&path).unwrap(), broken);
    assert!(h.events.iter().any(|e| matches!(e, PlayerEvent::Error(s)
        if s.contains("Network access is off for this session") && s.contains("config.toml"))));
    h.events.clear();
    h.player.command(Command::Network(Switch::On)).unwrap();
    h.sync_playback();
    assert!(h.state.ui.network);
    assert_eq!(fs::read_to_string(&path).unwrap(), broken);
    assert!(h.events.iter().any(|e| matches!(e, PlayerEvent::Error(s)
        if s.contains("Network access is on for this session") && s.contains("config.toml"))));
}

#[test]
fn preferences_wait_for_a_valid_config_and_retry_migration_on_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let store = UserStore::open(dir.path().join("user.db")).unwrap();
    store.set_setting("network", "true").unwrap();
    store.set_setting("ui.scale", "120").unwrap();
    let broken = "# unfinished\n[appearance]\nui_scale = ";
    fs::write(&path, broken).unwrap();
    let mut h = start_with_preferences(dir.path());
    assert!(!h.state.ui.network);
    assert_eq!(fs::read_to_string(&path).unwrap(), broken);

    fs::write(&path, "[appearance]\nui_scale = 90 # repaired\n[network]\nenabled = false\n").unwrap();
    h.player.send(Request::SetConfig(Box::new(Config::load(&path).unwrap().config)));
    h.sync_playback();
    assert!(!h.state.ui.network);
    assert_eq!(h.state.ui.ui_scale, 120);
    assert!(fs::read_to_string(&path).unwrap().contains("ui_scale = 120 # repaired"));
    assert!(!Config::load(&path).unwrap().config.network.enabled);
    h.player.shutdown();
    assert!(!start_with_preferences(dir.path()).state.ui.network);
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
    assert_eq!(h.state.library_folders, 1);

    let opus = fixture.opus_root.to_string_lossy().into_owned();
    h.player.command(Command::LibraryAdd(opus.clone())).expect("a player command");
    h.wait("the copy in the new folder", |h| library_size(h) == 4);
    assert_eq!(h.state.library_folders, 2, "the state counts the new folder");
    h.player.command(Command::LibraryRemove(flac.clone())).expect("a player command");
    h.wait("only the new folder", |h| library_size(h) == 1);
    let text = fs::read_to_string(&config_file).expect("read");
    assert!(text.starts_with("# mine\n") && text.contains("queue_end = \"stop\""), "{text}");
    assert!(text.contains(&opus) && !text.contains(&flac), "{text}");
    h.player.command(Command::LibraryAdd(fixture.path().join("nowhere").to_string_lossy().into_owned())).ok();
    h.wait("a refusal", |h| notices(h, "is not a folder").next().is_some());
    // The last folder removed: the window learns there is none left.
    h.player.command(Command::LibraryRemove(opus.clone())).expect("a player command");
    h.wait("no folder left", |h| h.state.library_folders == 0);
}

#[test]
fn moving_the_playing_track_preserves_audio_and_uses_the_new_order() {
    require_encoders!();
    let fixture = Fixture::new(1_200);
    let (mut h, mut audio) = Harness::start_manual(&fixture, fixture.config());
    h.wait_ready();
    h.player.send(Request::Play(Target::Album(h.album("Amber Fields"))));
    audio.advance(&mut h, 350);
    let playing = h.player.position();
    let [a, b, c] = ["Alpha 1", "Alpha 2", "Alpha 3"].map(|name| h.entry(name));
    h.player.send(Request::MoveQueue { entries: vec![a], anchor: b, after: true });
    h.sync_playback();
    assert_eq!(h.player.position(), playing);
    assert_eq!(*h.state.up_next, [c]);
    h.player.send(Request::MoveQueue { entries: vec![b], anchor: c, after: true });
    h.sync_playback();
    assert_eq!(h.player.position(), playing);
    assert_eq!(*h.state.up_next, [c, b]);
    audio.advance(&mut h, 900);
    assert_eq!(h.now(), Some("Alpha 3"));
    audio.advance(&mut h, 1_200);
    assert_eq!(h.now(), Some("Alpha 2"));
}
