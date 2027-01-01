use super::{Gate, Registry, Remote, StreamSource, tests};
use crate::{
    media_cache::{CacheKind, MediaCache},
    net::{
        NetworkSwitch,
        fixture::Fixtures,
        offline::{Error, Grant, Rights},
        unix_now,
    },
};
use honeyamp_plugins::source::Kind;
use serde_json::json;
use std::{
    io::{ErrorKind, Read, Seek, SeekFrom},
    sync::{Arc, atomic::AtomicBool},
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
                store.pin(Kind::Track, "a", "Day", std::slice::from_ref(&service.track))?;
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
        service.registry.sign_out("music", service.track.digest).unwrap();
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
        service.play();
        let end = Instant::now() + Duration::from_secs(8);
        while service.available(&grant).is_empty() {
            assert!(Instant::now() < end, "completed response never reached the offline index");
            std::thread::sleep(Duration::from_millis(5));
        }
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
fn offline_queue_plays_and_resumes_with_network_off_until_the_registry_session_changes() {
    use crate::{
        config::Config,
        player::{OutputChoice, Playback, Player, PlayerEvent, PlayerOptions, Request, StreamGrant, Update},
    };

    #[track_caller]
    fn wait(updates: &std::sync::mpsc::Receiver<Update>, ready: impl Fn(&Update) -> bool) {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            let update = updates.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap();
            if matches!(
                update,
                Update::Event(PlayerEvent::Error(_) | PlayerEvent::TrackFailed { .. } | PlayerEvent::Stream(_))
            ) {
                panic!("{update:?}");
            }
            if ready(&update) {
                return;
            }
        }
    }

    let mut service = Service::new(false, true);
    let grant = service.grant(true).unwrap();
    service.play();
    let saved = service.available(&grant).pop().unwrap();
    let root = service.root.path();
    // Complete first-run migrations before timing playback and session restore.
    let store = root.join("user.sqlite");
    crate::store::UserStore::open(&store).unwrap();
    honeyamp_library::LibraryStore::open(root.join("library")).unwrap();
    let start = || {
        let mut config = Config::default();
        config.library.roots.clear();
        config.network.enabled = false;
        config.network.data_saver = true;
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
    wait(&updates, |update| matches!(update, Update::Position { position, .. } if !position.is_zero()));
    player.shutdown();

    let (player, updates) = start();
    wait(&updates, |update| {
        matches!(update, Update::State(state)
            if state.playback == Playback::Paused && !state.position.is_zero() && state.queue.track_count == 1)
    });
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
