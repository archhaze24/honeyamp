use super::{Gate, Registry, Remote, Source, StreamSource, tests};
use crate::{
    media_cache::{CacheKind, MediaCache},
    net::{
        NetworkSwitch,
        fixture::Fixtures,
        offline::{Error, Grant, Rights},
        unix_now,
    },
    player::Input,
    queue::EntryId,
};
use honeyamp_plugins::source::Kind;
use serde_json::json;
use std::{
    io::{ErrorKind, Read, Seek, SeekFrom},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

struct Service {
    registry: Registry,
    cache: MediaCache,
    gate: Gate,
    track: Remote,
    root: tempfile::TempDir,
}

impl Service {
    fn new(buffered: bool, offline: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("plugins.sqlite");
        let (registry, digest) = tests::install_fixture(&path, true, buffered, tests::TONE, offline);
        let cache = MediaCache::new(root.path(), 5);
        let mut gate =
            Gate::unspaced(Arc::new(Fixtures::default()), NetworkSwitch::new(true)).with_registry(Some(path));
        gate.media_cache = Some(cache.clone());
        let metadata = serde_json::from_value(json!({
            "artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":10000,"buffered":buffered
        }))
        .unwrap();
        let track = Remote::from_metadata("music".into(), digest, "a".into(), metadata)
            .in_session(registry.session_epoch("music", digest).unwrap());
        Self { registry, cache, gate, track, root }
    }

    fn grant(&self, cache: bool) -> crate::net::offline::Result<Grant> {
        let rights = Rights { cache, pin: true, expires: unix_now() + 600, retain_on_logout: true };
        self.cache.authorize_offline(
            &self.registry,
            "music",
            self.track.digest,
            self.track.session.unwrap(),
            "test-listener",
            rights,
        )
    }

    fn play(&self) {
        let source = Arc::new(self.track.clone()).source(Some(self.gate.clone()));
        let mut bytes = vec![];
        if self.track.buffered {
            let buffer = source.open_buffer(Arc::default()).unwrap().unwrap();
            buffer.clone().reader().unwrap().read_to_end(&mut bytes).unwrap();
            buffer.decoded_to(1);
        } else {
            source.open().unwrap().read_to_end(&mut bytes).unwrap();
        }
        assert_eq!(bytes.len(), 960044);
    }

    fn available(&self, grant: &Grant) -> Vec<Remote> {
        self.cache.offline(&self.registry, grant, |store| store.available()).unwrap()
    }

    fn cache_track(&self, grant: &Grant) -> Remote {
        self.play();
        self.wait_for_copy(grant)
    }

    fn wait_for_copy(&self, grant: &Grant) -> Remote {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(track) = self.available(grant).pop() {
                return track;
            }
            assert!(Instant::now() < end, "completed response never reached the offline index");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn pin_cached(&self, grant: &Grant) {
        let job = self
            .cache
            .offline(&self.registry, grant, |store| {
                store.pin(Kind::Track, "a", "Day", std::slice::from_ref(&self.track))?;
                Ok(store.pending()?.pop().unwrap())
            })
            .unwrap();
        self.cache
            .download_from(
                &self.root.path().join("plugins.sqlite"),
                grant,
                &job,
                || panic!("promotion contacted the service"),
                Arc::default(),
            )
            .unwrap();
    }
}

fn check_waveform(source: &Source, analyse_streams: bool) {
    let entry = EntryId(7);
    let (input, updates) = mpsc::channel();
    assert!(source.waveform(entry, analyse_streams, &input).is_none());
    // Disabling downloads while the job runs must leave local analysis alone.
    source.cancel_analysis();
    let Input::WaveformReady(cancel, wave) = updates.recv_timeout(Duration::from_secs(8)).unwrap() else {
        panic!("expected a full waveform");
    };
    assert_eq!(wave.entry, entry);
    assert!(wave.path.as_os_str().is_empty());
    assert_eq!(wave.rms.len(), 1024);
    assert!(wave.rms.iter().all(|v| *v > 0.01));
    assert_eq!(source.saved_waveform(entry).as_ref(), Some(wave.as_ref()));
    assert!(!cancel.load(Ordering::Acquire));
    assert!(source.waveform(entry, true, &input).is_none());
    drop(input);
    assert!(matches!(updates.recv_timeout(Duration::from_secs(8)), Err(mpsc::RecvTimeoutError::Disconnected)));
    source.clear_peaks();
    assert!(cancel.load(Ordering::Acquire));
}

#[test]
fn the_first_online_analysis_supplies_the_waveform_for_cached_replays() {
    for buffered in [false, true] {
        let service = Service::new(buffered, true);
        let grant = service.grant(true).unwrap();
        let source = Arc::new(service.track.clone()).source(Some(service.gate.clone()));
        let _reader = source.open().unwrap();
        let (input, updates) = mpsc::channel();
        let entry = EntryId(7);
        source.waveform(entry, true, &input);
        let Input::WaveformReady(_, wave) = updates.recv_timeout(Duration::from_secs(8)).unwrap() else {
            panic!("expected stream analysis");
        };
        let offline = Arc::new(service.wait_for_copy(&grant));
        assert_eq!(source.saved_waveform(entry).as_ref(), Some(wave.as_ref()), "buffered={buffered}");
        service.gate.switch.set(false);
        let replay = offline.source(Some(service.gate.clone()));
        assert_eq!(replay.saved_waveform(entry).as_ref(), Some(wave.as_ref()));
        service.cache.clear(CacheKind::Metadata).unwrap();
        assert!(replay.saved_waveform(entry).is_none());
    }
}

#[test]
fn online_playback_uses_complete_cache_hits_and_pins_without_losing_service_actions() {
    for buffered in [false, true] {
        let service = Service::new(buffered, true);
        let grant = service.grant(true).unwrap();
        let offline = service.cache_track(&grant);
        let mut online = service.track.clone();
        online.liked = Some(true);
        online.actions = Some(vec!["unlike".into()]);
        online.station_id = Some("radio".into());
        online.event_context = Some("playing".into());
        let online = Arc::new(online);
        for pinned in [false, true] {
            if pinned {
                service.pin_cached(&grant);
                assert_eq!(service.cache.usage().unwrap().audio_bytes, 0);
            }
            let source = online.source(Some(service.gate.clone()));
            if pinned {
                let wave = source.saved_waveform(EntryId(9)).expect("promotion saved the waveform before playback");
                assert_eq!(wave.rms.len(), 1024);
                assert!(wave.rms.iter().all(|&v| v > 0.01));
            }
            let mut reader = if buffered {
                let buffer = source.open_buffer(Arc::default()).unwrap().unwrap();
                assert!(buffer.is_complete());
                buffer.check_seek(96000).unwrap();
                buffer.reader().unwrap()
            } else {
                source.open().unwrap()
            };
            assert!(source.metadata().is_none(), "no provider resolution");
            assert!(!source.item.offline_only());
            assert_eq!(source.item.like_action(), Some("unlike"));
            assert_eq!(source.item.station_id.as_deref(), Some("radio"));
            assert_eq!(source.item.event_context.as_deref(), Some("playing"));
            let mut header = [0; 4];
            reader.read_exact(&mut header).unwrap();
            assert_eq!(&header, b"RIFF");
            check_waveform(&source, false);
            assert_eq!(reader.stream_position().unwrap(), 4);
            assert!(source.saved_expired_at(grant.rights().expires));
            let saved = Arc::new(offline.clone()).source(Some(service.gate.clone()));
            assert!(saved.saved_waveform(EntryId(7)).is_some());
            if !buffered {
                let preload = online.source(service.gate.clone().for_preload());
                assert!(preload.preload(Arc::default(), Some(EntryId(7))).is_some());
                assert!(preload.metadata().is_none());
                assert!(preload.live.lock().unwrap().saved.is_none(), "no speculative audio read");
            }
        }
    }
}

#[test]
fn online_replay_rechecks_access_and_cannot_reuse_a_revoked_buffer() {
    let service = Service::new(true, true);
    let grant = service.grant(true).unwrap();
    service.cache_track(&grant);
    service.pin_cached(&grant);
    let track = Arc::new(service.track.clone());
    let source = track.source(Some(service.gate.clone()));
    let buffer = source.open_buffer(Arc::default()).unwrap().unwrap();
    let mut reader = buffer.clone().reader().unwrap();
    source.check_access().unwrap();
    service.gate.switch.set(false);
    assert!(source.check_access().is_err());
    service.gate.switch.set(true);
    assert!(buffer.reader().is_err());
    assert!(reader.read(&mut [0]).is_err());
    let active = track.source(Some(service.gate.clone()));
    let queued = active.open_buffer(Arc::default()).unwrap().unwrap();
    active.check_access().unwrap();
    let denied = service.cache.authorize_offline(
        &service.registry,
        "music",
        service.track.digest,
        grant.session(),
        "test-listener",
        Rights::default(),
    );
    assert!(matches!(denied, Err(Error::Denied)));
    assert!(active.saved_expired());
    assert!(active.check_access().is_err());
    assert!(queued.reader().is_err());
    let next = track.source(Some(service.gate.clone()));
    next.open().unwrap();
    assert!(next.metadata().is_some(), "a fresh online play resolves a new stream");
    assert!(!next.session_revoked());
}

#[test]
fn online_playback_falls_back_when_the_saved_recording_does_not_match() {
    let mut service = Service::new(true, true);
    service.track.album_id = Some("blue".into());
    service.track.bitrate_kbps = Some(192);
    let grant = service.grant(true).unwrap();
    service.cache_track(&grant);
    service.pin_cached(&grant);
    for change in [
        |t: &mut Remote| t.album_id = Some("other".into()),
        |t: &mut Remote| t.bitrate_kbps = Some(320),
        |t: &mut Remote| t.duration_ms += 1000,
    ] {
        let mut track = service.track.clone();
        change(&mut track);
        let source = Arc::new(track).source(Some(service.gate.clone()));
        source.open().unwrap();
        assert!(source.metadata().is_some());
        assert!(!source.saved_expired_at(u64::MAX));
    }
    let mut changed = service.track.clone();
    changed.extension = "flac".into();
    let source = Arc::new(changed).source(Some(service.gate.clone()));
    assert!(source.open().is_err(), "neither the pin nor the resolver offers FLAC");
    let mut stale = service.track.clone();
    stale.session = Some(grant.session() + 1);
    let source = Arc::new(stale).source(Some(service.gate.clone()));
    assert!(source.open().is_err());
    assert!(source.session_revoked());
}

#[test]
fn offline_waveform_reads_the_whole_copy_once_without_moving_playback() {
    for buffered in [false, true] {
        let service = Service::new(buffered, true);
        let grant = service.grant(true).unwrap();
        let track = Arc::new(service.cache_track(&grant));
        service.gate.switch.set(false);
        let source = track.source(Some(service.gate.clone()));
        let mut reader = source.open().unwrap();
        reader.seek(SeekFrom::Start(4)).unwrap();
        check_waveform(&source, false);
        assert_eq!(reader.stream_position().unwrap(), 4);
        let mut bytes = [0; 4];
        reader.rewind().unwrap();
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"RIFF");
        // Clearing just the metadata must not remove the recording. Restoring
        // a paused session on a miss must not trigger another decode.
        service.cache.clear(CacheKind::Metadata).unwrap();
        assert!(source.saved_waveform(EntryId(7)).is_none());
        assert_eq!(service.available(&grant).len(), 1);
    }
}

#[test]
fn offline_waveform_stops_after_decoder_cancellation_or_sign_out() {
    let mut service = Service::new(false, true);
    let grant = service.grant(true).unwrap();
    let track = Arc::new(service.cache_track(&grant));
    let source = track.source(Some(service.gate.clone()));
    let no_result = || {
        let (input, updates) = mpsc::channel();
        assert!(source.waveform(EntryId(1), true, &input).is_none());
        drop(input);
        assert!(matches!(updates.recv_timeout(Duration::from_secs(8)), Err(mpsc::RecvTimeoutError::Disconnected)));
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let _first = source.open_cancellable(cancelled.clone()).unwrap();
    cancelled.store(true, Ordering::Release);
    no_result();
    assert!(!source.session_revoked());
    let _second = source.open().unwrap();
    service.registry.sign_out("music", service.track.digest).unwrap();
    no_result();
    assert!(source.session_revoked());
}

#[test]
fn offline_download_uses_the_resolver_without_an_ordinary_cache_and_stops_at_logout() {
    for buffered in [false, true] {
        let mut service = Service::new(buffered, true);
        service.cache.set_limit(0);
        let grant = service.grant(false).unwrap();
        let path = service.root.path().join("plugins.sqlite");
        let job = service
            .cache
            .offline(&service.registry, &grant, |store| {
                store.pin(Kind::Album, "blue", "Blue", std::slice::from_ref(&service.track))?;
                Ok(store.pending()?.pop().unwrap())
            })
            .unwrap();
        let cache = &service.cache;
        let offline = cache.download_from(&path, &grant, &job, || false, Arc::default());
        assert!(matches!(offline, Err(Error::Transfer(e)) if e.kind() == ErrorKind::PermissionDenied));
        let cancelled = Arc::new(AtomicBool::new(true));
        assert!(matches!(cache.download_from(&path, &grant, &job, || true, cancelled), Err(Error::Stale)));
        assert!(service.available(&grant).is_empty());
        cache.download_from(&path, &grant, &job, || true, Arc::default()).unwrap();
        assert_eq!(cache.usage().unwrap().audio_bytes, 0);
        assert_eq!(cache.usage().unwrap().pinned_bytes, 960044);
        let online = Arc::new(service.track.clone()).source(Some(service.gate.clone()));
        let wave = online.saved_waveform(EntryId(9)).expect("download saved the waveform before playback");
        assert_eq!(wave.rms.len(), 1024);
        assert!(wave.rms.iter().all(|&v| v > 0.01));
        let _reader = online.open().unwrap();
        assert!(online.metadata().is_none(), "Keep offline works with the ordinary cache disabled");
        service.gate.switch.set(false);
        let restored = cache.resume_offline(&service.registry, "music", service.track.digest).unwrap();
        let saved = service.available(&restored).pop().unwrap();
        let row: Remote = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(row.offline_only());
        let source = Arc::new(row).source(Some(service.gate.clone()));
        let mut reader = source.open().unwrap();
        let mut bytes = [0; 4];
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"RIFF");
        assert_eq!(reader.seek(SeekFrom::End(-2)).unwrap(), 960042);
        source.check_access().unwrap();
        check_waveform(&source, true);
        assert_eq!(cache.usage().unwrap().audio_bytes, 0);
        service.registry.sign_out("music", service.track.digest).unwrap();
        assert!(source.saved_waveform(EntryId(7)).is_none());
        assert!(source.check_access().is_err());
        assert!(source.session_revoked());
        assert!(reader.rewind().is_err() && reader.read(&mut bytes).is_err());
        cache.logout_offline(&grant, false).unwrap();
        assert_eq!(cache.usage().unwrap().pinned_bytes, 0);
    }
}

#[test]
fn offline_cache_requires_a_grant_and_preserves_a_complete_copy_through_promotion() {
    for buffered in [false, true] {
        let service = Service::new(buffered, true);
        let cache = &service.cache;
        service.play();
        assert_eq!(cache.usage().unwrap().audio_bytes, 0);
        let grant = service.grant(true).unwrap();
        let saved = Arc::new(service.track.clone().for_offline());
        // No network fallback, even when the ordinary resolver would work.
        assert!(saved.source(Some(service.gate.clone())).open().is_err());
        service.cache_track(&grant);
        service.gate.switch.set(false);
        let path = service.root.path().join("plugins.sqlite");
        let restored = MediaCache::new(service.root.path(), 5);
        let resumed = restored.resume_offline(&service.registry, "music", service.track.digest).unwrap();
        let mut gate = service.gate.clone();
        gate.media_cache = Some(restored.clone());
        let mut bytes = vec![];
        saved.source(Some(gate.clone())).open().unwrap().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes.len(), 960044);
        let job = restored
            .offline(&service.registry, &resumed, |store| {
                store.pin(Kind::Track, "a", "Day", std::slice::from_ref(&service.track))?;
                Ok(store.pending()?.pop().unwrap())
            })
            .unwrap();
        restored
            .download_from(&path, &resumed, &job, || panic!("promotion contacted the service"), Arc::default())
            .unwrap();
        assert_eq!(restored.usage().unwrap().audio_bytes, 0);
        assert_eq!(restored.usage().unwrap().pinned_bytes, 960044);
        restored.clear(CacheKind::All).unwrap();
        assert_eq!(restored.usage().unwrap().pinned_bytes, 960044);
        restored.offline(&service.registry, &resumed, |store| store.clear()).unwrap();
        assert!(saved.source(Some(gate)).open().is_err());
    }
}

#[test]
fn unavailable_copies_suspend_retries_before_the_first_read() {
    let service = Service::new(false, true);
    let grant = service.grant(true).unwrap();
    service.play();
    let track = Arc::new(service.available(&grant).pop().unwrap());
    let open = || track.source(Some(service.gate.clone()));

    // The listener presses Play again before access returns. A failed
    // opening must preserve the queue entry just like a revoked reader.
    let denied = service.cache.authorize_offline(
        &service.registry,
        "music",
        service.track.digest,
        grant.session(),
        "test-listener",
        Rights::default(),
    );
    assert!(matches!(denied, Err(Error::Denied)));
    let retry = open();
    assert!(matches!(retry.open(), Err(e) if e.kind() == ErrorKind::PermissionDenied));
    assert!(retry.session_revoked());

    // The grant is back but the ordinary cache no longer holds the song.
    service.grant(true).unwrap();
    let missing = open();
    assert!(matches!(missing.open(), Err(e) if e.kind() == ErrorKind::NotFound));
    assert!(missing.session_revoked());

    // Cancelling an obsolete decoder must not retire an otherwise valid source.
    service.play();
    let ready = open();
    assert!(ready.open_cancellable(Arc::new(AtomicBool::new(true))).is_err());
    assert!(!ready.session_revoked());
    ready.open().unwrap();
    assert!(!ready.session_revoked());
}

#[test]
fn decoded_copies_stop_on_denial_even_without_another_read() {
    let service = Service::new(false, true);
    let grant = service.grant(true).unwrap();
    service.play();
    let track = Arc::new(service.available(&grant).pop().unwrap());
    let open = || {
        let source = track.source(Some(service.gate.clone()));
        let _reader = source.open().unwrap();
        source.check_access().unwrap();
        source
    };
    let current = open();
    let queued = open();
    let now = unix_now();
    assert!(!current.saved_expired_at(now));
    assert!(current.saved_expired_at(grant.rights().expires));
    // A renewal without any change of rights must keep both readers.
    service.grant(true).unwrap();
    assert!(!current.saved_expired_at(now));
    assert!(!queued.saved_expired_at(now));

    let deny = || {
        service.cache.authorize_offline(
            &service.registry,
            "music",
            service.track.digest,
            grant.session(),
            "test-listener",
            Rights::default(),
        )
    };
    assert!(matches!(deny(), Err(Error::Denied)));
    assert!(current.saved_expired_at(now));
    assert!(queued.saved_expired_at(now));
    assert!(current.check_access().is_err());
    // Reapproval must not restart a previously decoded copy.
    service.grant(true).unwrap();
    assert!(current.saved_expired_at(now));
}

#[test]
fn cancelled_changes_leave_active_readers_alone_until_logout() {
    let service = Service::new(false, true);
    let grant = service.grant(true).unwrap();
    service.play();
    let track = Arc::new(service.available(&grant).pop().unwrap());
    let current = track.source(Some(service.gate.clone()));
    let _reader = current.open().unwrap();
    let stale = service.cache.authorize_offline_if(
        &service.registry,
        ("music", service.track.digest),
        grant.session(),
        "test-listener",
        Rights::default(),
        || false,
    );
    assert!(matches!(stale, Err(Error::Stale)));
    assert!(!current.saved_expired_at(unix_now()));
    service.cache.clone().logout_offline(&grant, true).unwrap();
    assert!(current.saved_expired_at(unix_now()));
}

#[test]
fn offline_is_opt_in_for_providers_with_an_existing_online_cache() {
    let service = Service::new(false, false);
    service.play();
    assert!(service.cache.usage().unwrap().audio_bytes > 0);
    assert!(service.grant(true).is_err());
    let track = Arc::new(service.track.for_offline());
    assert!(track.source(Some(service.gate)).open().is_err());
}

#[test]
fn saved_tracks_use_the_stream_lyric_cache_without_resolving_or_streaming_again() {
    use crate::{
        command::{Command, LyricsChoice},
        config::Config,
        net::{NetworkPermissions, lyrics::LyricsCache},
        player::{OutputChoice, Player, PlayerOptions, Request, StreamGrant, Update},
    };
    let service = Service::new(false, true);
    let grant = service.grant(true).unwrap();
    let saved = service.cache_track(&grant);
    assert_eq!(saved.key(), service.track.key());
    let root = service.root.path();
    let cache = LyricsCache::new(root);
    let http = Arc::new(Fixtures::default());
    http.answer("https://lrclib.net/api/get?", 200, r#"{"syncedLyrics":"[00:02] Test line"}"#);
    let grants = NetworkPermissions::new(false, false);
    let start = |online| {
        let mut config = Config::default();
        config.library.roots.clear();
        config.network.enabled = online;
        let mut options = PlayerOptions::with_paths(config, root.into(), root.join("user.sqlite"));
        options.http = Some(http.clone());
        options.permissions = Some(grants.clone());
        options.test_registry = Some(root.join("plugins.sqlite"));
        options.output = OutputChoice::Null;
        options.watch = false;
        options.search_threads = Some(1);
        options.restore_session = false;
        let (player, updates) = Player::with_channel(options).unwrap();
        player.send(Request::StreamGrants(vec![("music".into(), StreamGrant::new(saved.digest, grant.session()))]));
        player.send(Request::Stream(Arc::new(saved.clone()), None));
        (player, updates)
    };
    let wait = |updates: &mpsc::Receiver<Update>, ready: fn(&Update) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !ready(&updates.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap()) {}
    };
    let has_lyrics = |u: &Update| matches!(u, Update::Lyrics(Some(lyrics)) if lyrics.is_synced() && lyrics.lines.iter().any(|l| l.text == "Test line"));
    let (player, updates) = start(true);
    wait(&updates, |u| matches!(u, Update::Position { position, .. } if !position.is_zero()));
    let no_jobs = |_: usize, _: usize| panic!("unexpected lookup");
    let worker = player.offline_lyrics();
    worker.save([&saved].into_iter(), false, Arc::default(), || true, no_jobs);
    grants.set(true, false);
    worker.save([&saved].into_iter(), false, Arc::new(AtomicBool::new(true)), || true, no_jobs);
    worker.save([&saved].into_iter(), false, Arc::default(), || false, no_jobs);
    player.command(Command::LyricsSource(LyricsChoice::Local)).unwrap();
    worker.save([&saved].into_iter(), false, Arc::default(), || true, no_jobs);
    player.command(Command::LyricsSource(LyricsChoice::Auto)).unwrap();
    player.command(Command::ForceInstrumental).unwrap();
    worker.save([&saved].into_iter(), false, Arc::default(), || true, no_jobs);
    player.command(Command::ForceInstrumental).unwrap();
    assert!(http.asked().is_empty());
    assert!(cache.read(&saved.key()).is_none());
    let mut unsafe_track = saved.clone();
    unsafe_track.id = "b".into();
    unsafe_track.title = "https://example.invalid".into();
    worker.save(
        [&service.track, &unsafe_track, &saved].into_iter(),
        true,
        Arc::default(),
        || true,
        |done, total| assert_eq!((done, total), (0, 1)),
    );
    assert!(cache.read(&service.track.key()).unwrap().found.synced());
    wait(&updates, has_lyrics);
    worker.save([&saved].into_iter(), false, Arc::default(), || true, no_jobs);
    assert_eq!(http.asked().len(), 1);
    player.shutdown();

    grants.set(false, false);
    let (player, updates) = start(false);
    wait(&updates, has_lyrics);
    assert_eq!(http.asked().len(), 1);
    player.shutdown();
}

#[test]
fn a_lyric_outage_pauses_bulk_requests_but_does_not_cache_a_miss_or_block_manual_retry() {
    use crate::{
        config::Config,
        net::lyrics::LyricsCache,
        player::{OutputChoice, Player, PlayerOptions},
    };
    let service = Service::new(false, true);
    let root = service.root.path();
    let mut config = Config::default();
    config.network.enabled = true;
    config.library.roots.clear();
    let mut options = PlayerOptions::with_paths(config, root.into(), root.join("user.sqlite"));
    let http = Arc::new(Fixtures::default());
    http.answer("https://lrclib.net/api/get?", 503, "busy");
    options.http = Some(http.clone());
    options.output = OutputChoice::Null;
    options.watch = false;
    options.search_threads = Some(1);
    let (player, _updates) = Player::with_channel(options).unwrap();
    let tracks: Vec<_> = (0..5)
        .map(|id| {
            let mut track = service.track.clone().for_offline();
            track.id = id.to_string();
            track
        })
        .collect();
    let worker = player.offline_lyrics();
    worker.save(tracks.iter(), true, Arc::default(), || true, |_, _| {});
    assert_eq!(http.asked().len(), 3);
    assert!(tracks.iter().all(|t| LyricsCache::new(root).read(&t.key()).is_none()));
    worker.save(tracks[..3].iter(), true, Arc::default(), || true, |_, _| panic!("retry too soon"));
    assert_eq!(http.asked().len(), 3);
    worker.save(tracks[..1].iter(), false, Arc::default(), || true, |_, _| {});
    assert_eq!(http.asked().len(), 4);
    player.shutdown();
}

#[test]
fn offline_queue_plays_and_resumes_with_network_off_until_the_registry_session_changes() {
    resume_saved_track(false);
}

#[test]
fn online_queue_restores_a_pinned_waveform_on_pause_and_rechecks_access_on_resume() {
    resume_saved_track(true);
}

fn resume_saved_track(online: bool) {
    use crate::{
        config::Config,
        player::{
            OutputChoice, Playback, Player, PlayerEvent, PlayerOptions, Request, StreamGrant, StreamPhase, Update,
        },
    };

    #[track_caller]
    fn wait(updates: &std::sync::mpsc::Receiver<Update>, mut ready: impl FnMut(&Update) -> bool) {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            let update = updates.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap();
            if matches!(update, Update::Event(PlayerEvent::Error(_) | PlayerEvent::TrackFailed { .. }))
                || matches!(&update, Update::Event(PlayerEvent::Stream(event)) if event.item.offline_only())
            {
                panic!("{update:?}");
            }
            if ready(&update) {
                return;
            }
        }
    }

    let mut service = Service::new(online, true);
    let grant = service.grant(true).unwrap();
    let cached = service.cache_track(&grant);
    let saved = if online {
        service.pin_cached(&grant);
        service.track.clone()
    } else {
        cached
    };
    let root = service.root.path();
    // Complete first-run migrations before timing playback and session restore.
    let store = root.join("user.sqlite");
    crate::store::UserStore::open(&store).unwrap();
    honeyamp_library::LibraryStore::open(root.join("library")).unwrap();
    let start = || {
        let mut config = Config::default();
        config.library.roots.clear();
        config.network.enabled = online;
        config.network.data_saver = true;
        config.network.stream_analysis = false;
        let mut options = PlayerOptions::with_paths(config, root.into(), store.clone());
        options.http = Some(Arc::new(Fixtures::default()));
        options.test_registry = Some(root.join("plugins.sqlite"));
        options.output = OutputChoice::Null;
        options.watch = false;
        options.search_threads = Some(1);
        let (player, updates) = Player::with_channel(options).unwrap();
        player.send(Request::StreamGrants(vec![("music".into(), StreamGrant::new(saved.digest, grant.session()))]));
        (player, updates)
    };
    let (player, updates) = start();
    wait(&updates, |update| matches!(update, Update::View(_)));
    player.send(Request::Stream(Arc::new(saved.clone()), None));
    let mut started = false;
    let mut full = false;
    wait(&updates, |update| {
        started |= matches!(update, Update::Event(PlayerEvent::Stream(event)) if event.kind == StreamPhase::Started);
        full |=
            matches!(update, Update::Waveform(wave) if wave.rms.len() == 1024 && wave.rms.iter().all(|v| *v > 0.01));
        full && (!online || started)
    });
    wait(&updates, |update| matches!(update, Update::Position { position, .. } if !position.is_zero()));
    player.shutdown();

    let (player, updates) = start();
    wait(&updates, |update| {
        matches!(update, Update::State(state)
            if state.playback == Playback::Paused && !state.position.is_zero() && state.queue.track_count == 1)
    });
    // The paused session should show the last complete waveform before resuming.
    wait(
        &updates,
        |update| matches!(update, Update::Waveform(wave) if wave.rms.len() == 1024 && wave.rms.iter().all(|v| *v > 0.01)),
    );
    player.send(Request::ResumeLibrary(Some("music".into())));
    wait(&updates, |update| matches!(update, Update::Position { position, .. } if !position.is_zero()));
    // Changing the lifetime retires the reader, even though a fresh open still
    // has access. A paused reader must also be replaced before resuming.
    let shorten = |seconds| {
        player
            .media_cache()
            .authorize_offline(
                &service.registry,
                "music",
                saved.digest,
                grant.session(),
                "test-listener",
                Rights { expires: grant.rights().expires - seconds, ..grant.rights() },
            )
            .unwrap();
    };
    let paused = |update: &Update| {
        matches!(update, Update::State(state)
        if state.playback == Playback::Paused && !state.position.is_zero() && state.queue.track_count == 1)
    };
    let playing = |update: &Update| {
        matches!(update, Update::State(state)
        if state.playback == Playback::Playing && state.queue.track_count == 1)
    };
    shorten(5);
    wait(&updates, paused);
    player.command(crate::command::Command::Play).unwrap();
    wait(&updates, playing);
    wait(&updates, |update| matches!(update, Update::Position { position, .. } if !position.is_zero()));
    player.command(crate::command::Command::Pause).unwrap();
    wait(&updates, paused);
    shorten(10);
    player.command(crate::command::Command::PlayPause).unwrap();
    wait(&updates, playing);
    wait(&updates, |update| matches!(update, Update::Position { position, .. } if !position.is_zero()));

    service.registry.sign_out("music", saved.digest).unwrap();
    player.send(Request::StreamGrants(Vec::new()));
    wait(
        &updates,
        |update| matches!(update, Update::State(state) if state.playback == Playback::Paused && state.queue.track_count == 1),
    );
    player.shutdown();
}
