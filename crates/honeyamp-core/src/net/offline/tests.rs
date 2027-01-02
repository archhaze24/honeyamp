mod covers;

use super::audio::Cached;
use super::*;
use crate::media_cache::{CacheKind, MediaCache};
use honeyamp_plugins::{
    Manifest, Package,
    source::{StreamMetadata, offline::Access},
};
use serde_json::json;
use std::cell::Cell;

struct Fixture {
    registry: Registry,
    db: Connection,
    grant: Grant,
    cache: MediaCache,
    root: tempfile::TempDir,
}

fn rights() -> Rights {
    Rights { expires: unix_now() + 3600, cache: true, pin: true, retain_on_logout: true }
}

fn access(allowed: bool) -> Access {
    Access {
        account: "listener-one".into(),
        expires: if allowed { rights().expires } else { 0 },
        cache: allowed,
        pin: allowed,
        retain_on_logout: allowed,
    }
}

impl Offline<'_> {
    fn promote(&mut self, job: &Download, cached: Cached<'_>, expires: u64, current: impl Fn() -> bool) -> Result<()> {
        self.promote_checked(job, cached, expires, current, |bytes| Ok((bytes.into(), Default::default())))
    }

    fn save(&mut self, job: &Download, data: &[u8], expected: usize, expires: u64) -> Result<()> {
        self.save_if(job, data, expected, expires, || true).map(|_| ())
    }

    fn load(&mut self, track: &Remote) -> Result<Option<Vec<u8>>> {
        self.recording(track).map(|audio| audio.map(|a| a.data))
    }
}

fn install(registry: &mut Registry, provider: &str) -> [u8; 32] {
    let manifest = json!({
        "api":1, "id":provider, "version":"1.0.0", "runtime":"wasm", "name":"Music",
        "provides":{"honeyamp.music-source":"1.3.0","honeyamp.playback":"1.0.0","honeyamp.offline":"1.0.0"},
        "permissions":[{"network":"music.example.org"}],
        "account":{"authorization":"https://music.example.org/authorize","token_url":"https://music.example.org/token",
            "api_host":"music.example.org","scope":""},
        "actions":{
            "login":{"mode":"login","label":"Connect","description":"Sign in"},
            "logout":{"mode":"logout","label":"Disconnect","description":"Sign out"}
        }
    });
    let manifest = Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    let package = Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap();
    registry.install_reviewed(&package, "local", None, true).unwrap();
    package.digest()
}

fn authorize(db: &mut Connection, registry: &Registry, provider: &str, account: &str, rights: Rights) -> Result<Grant> {
    let digest = registry.get(provider).unwrap().digest;
    let session = registry.session_epoch(provider, digest).unwrap();
    Grant::authorize(db, registry, (provider, digest), session, account, rights, || true)
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(&root.path().join("plugins.sqlite")).unwrap();
        install(&mut registry, "music");
        let cache = MediaCache::new(root.path(), 5);
        let grant = cache
            .authorize_offline(
                &registry,
                "music",
                registry.get("music").unwrap().digest,
                registry.get("music").unwrap().session.unwrap(),
                "listener-one",
                rights(),
            )
            .unwrap();
        let db = Connection::open(root.path().join("media/audio-v1.sqlite")).unwrap();
        assert_eq!(pinned_bytes(&db).unwrap(), 0);
        Self { registry, db, grant, cache, root }
    }

    fn open(&mut self) -> Offline<'_> {
        self.grant.open(&mut self.db, &self.registry, &self.cache, &|| true)
    }

    fn verify(
        &self,
        current: impl Fn() -> bool,
        request: impl FnOnce() -> std::result::Result<Access, String>,
    ) -> Result<Grant> {
        self.cache.verify_offline(&self.registry, "music", self.grant.digest, self.grant.session, current, request)
    }

    fn ordinary(&self, track: &Remote) -> Store {
        self.cache.audio.for_offline(CacheRecord::new(self.grant.clone(), track, &self.cache.metadata).unwrap())
    }

    fn tracks(&self, ids: &[&str]) -> Vec<Remote> {
        ids.iter()
            .map(|id| {
                let details: StreamMetadata = serde_json::from_value(json!({
                    "title":id, "artist":"Sky", "album":"Blue", "duration_ms":1000, "extension":"mp3",
                    "liked":true, "actions":["unlike"], "artwork":"https://music.example.org/private-url"
                }))
                .unwrap();
                let mut item = Remote::from_metadata("music".into(), self.grant.digest, (*id).into(), details)
                    .in_session(self.grant.session);
                item.radio_cursor = Some("private-cursor".into());
                item.event_context = Some("private-context".into());
                item
            })
            .collect()
    }
}

#[test]
fn overlapping_pins_preserve_occurrences_and_own_each_recording_once() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b", "a", "c"]);
    let mut offline = f.open();
    let list = offline.pin(Kind::Playlist, "same", "Mix", &tracks).unwrap();
    let album = offline.pin(Kind::Album, "same", "Blue", &tracks[..2]).unwrap();
    let single = offline.pin(Kind::Track, "b", "Song", &tracks[1..2]).unwrap();
    let jobs = offline.pending().unwrap();
    assert_eq!(jobs.len(), 3);
    assert!(offline.playable(&tracks).unwrap().is_empty());
    offline.save(&jobs[0], b"abc", 3, rights().expires).unwrap();
    assert_eq!(offline.playable(&tracks).unwrap(), [0, 2]);
    offline.save(&jobs[1], b"def", 3, rights().expires).unwrap();
    assert_eq!(offline.playable(&tracks).unwrap(), [0, 1, 2]);
    assert_eq!(offline.available().unwrap().len(), 2);
    offline.unpin(&album).unwrap();
    assert_eq!(pinned_bytes(&f.db).unwrap(), 6);
    assert!(f.cache.audio.put(&[1; 32], b"other"));
    assert_eq!(f.cache.usage().unwrap().audio_bytes, 5);
    f.cache.clear(CacheKind::All).unwrap();
    assert_eq!(f.cache.usage().unwrap().audio_bytes, 0);
    let rows = f.open().tracks(&list).unwrap();
    assert_eq!(rows.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a", "b", "a", "c"]);
    assert_eq!(f.open().load(&rows[0]).unwrap().unwrap(), b"abc");
    f.open().unpin(&list).unwrap();
    assert_eq!(pinned_bytes(&f.db).unwrap(), 3);
    f.open().unpin(&single).unwrap();
    assert_eq!(pinned_bytes(&f.db).unwrap(), 0);
}

#[test]
fn disabling_the_cache_at_startup_preserves_downloads_and_retired_cache_entries_stay_gone() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "A", &tracks).unwrap();
    let job = f.open().pending().unwrap().pop().unwrap();
    f.open().save(&job, b"recording", 9, rights().expires).unwrap();
    assert!(f.cache.audio.put(&[1; 32], b"ordinary"));
    let disabled = MediaCache::new(f.root.path(), 0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while disabled.usage().unwrap().audio_bytes != 0 {
        assert!(std::time::Instant::now() < deadline, "the zero-limit trim did not finish");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    disabled.set_limit(5);
    assert!(disabled.audio.get(&[1; 32], 8).is_none());
    assert_eq!(pinned_bytes(&f.db).unwrap(), 9);
    assert_eq!(f.open().load(&tracks[0]).unwrap().unwrap(), b"recording");
}

#[test]
fn unavailable_rows_keep_their_position_and_never_erase_a_shared_recording() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b", "c"]);
    let mut mixed = tracks.clone();
    mixed[0].extension.clear();
    mixed[0].title = "Incomplete title".into();
    let row = serde_json::from_value(json!({"id":"b","kind":"track","title":"Hidden song"})).unwrap();
    mixed[1] = Remote::unavailable_offline("music".into(), f.grant.digest, row).in_session(f.grant.session);
    let mut offline = f.open();
    offline.pin(Kind::Track, "a", "A", &tracks[..1]).unwrap();
    let job = offline.pending().unwrap().remove(0);
    offline.save(&job, b"saved", 5, rights().expires).unwrap();
    let list = offline.pin(Kind::Playlist, "mix", "Mix", &mixed).unwrap();
    let rows = offline.tracks(&list).unwrap();
    assert_eq!(rows.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["a", "Hidden song", "c"]);
    assert_eq!(offline.playable(&rows).unwrap(), [0]);
    let jobs = offline.pending().unwrap();
    assert_eq!(jobs.len(), 2);
    assert!(jobs[0].needs_metadata());
    assert!(!jobs[1].needs_metadata());
    assert!(matches!(offline.supply_metadata(&jobs[0], tracks[2].clone()), Err(Error::Invalid)));
    let updated = offline.supply_metadata(&jobs[0], tracks[1].clone()).unwrap();
    assert!(!updated.needs_metadata());
    offline.save(&updated, b"second", 6, rights().expires).unwrap();
    assert_eq!(offline.playable(&rows).unwrap(), [0, 1]);
    offline.unpin(&list).unwrap();
    offline.pin(Kind::Album, "new", "New", &mixed).unwrap();
    assert!(matches!(offline.supply_metadata(&jobs[0], tracks[1].clone()), Err(Error::Stale)));
    assert_eq!(offline.load(&rows[0]).unwrap().unwrap(), b"saved");
}

#[test]
fn damaged_cache_metadata_hides_only_that_copy() {
    let mut f = Fixture::new();
    let cache_only = Rights { pin: false, retain_on_logout: false, ..rights() };
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", cache_only).unwrap();
    let tracks = f.tracks(&["a", "b", "absent", "b"]);
    for (index, track) in tracks[..2].iter().enumerate() {
        let version = [index as u8; 32];
        let part = Part { version, size: 3, block: 3, expires: cache_only.expires - 120 + index as u64 };
        assert!(f.ordinary(track).put_audio(&key(&[&version, &0u64.to_le_bytes()]), b"abc", part, || true));
    }
    let mut damaged: serde_json::Value = serde_json::from_slice(&f.grant.metadata(&tracks[0]).unwrap()).unwrap();
    damaged.as_object_mut().unwrap().remove("extension");
    f.db.execute("UPDATE offline_cache SET metadata=?1 WHERE id='a'", [serde_json::to_vec(&damaged).unwrap()]).unwrap();
    f.grant = Grant::resume(&f.db, &f.registry, "music", f.grant.digest).unwrap();
    let (available, until) = f.open().available_until().unwrap();
    assert_eq!(until, cache_only.expires - 119);
    assert_eq!(available.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["b"]);
    assert!(available[0].offline_only());
    assert_eq!(f.open().playable(&tracks).unwrap(), [1, 3]);
    assert_eq!(f.open().load(&tracks[0]).unwrap(), None);
    assert_eq!(f.open().load(&tracks[2]).unwrap(), None);
    assert_eq!(f.open().load(&available[0]).unwrap().unwrap(), b"abc");
    assert!(f.open().pending().unwrap().is_empty());
    assert!(matches!(f.open().pin(Kind::Album, "blue", "Blue", &tracks), Err(Error::Denied)));
    let part = Part { version: [2; 32], size: 3, block: 3, expires: cache_only.expires };
    let entry = key(&[&part.version, &0u64.to_le_bytes()]);
    assert!(f.ordinary(&tracks[0]).put_audio(&entry, b"new", part, || true));
    assert_eq!(f.open().load(&tracks[0]).unwrap().unwrap(), b"new");
    f.registry.revoke("music").unwrap();
    assert!(matches!(f.open().available(), Err(Error::Denied)));
    assert!(matches!(f.open().load(&available[0]), Err(Error::Denied)));
}

#[test]
fn damaged_pin_metadata_preserves_positions_but_cannot_open_saved_audio() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b", "a", "c", "b"]);
    let list = f.open().pin(Kind::Playlist, "mix", "Mix", &tracks).unwrap();
    let jobs = f.open().pending().unwrap();
    for job in &jobs {
        f.open().save(job, job.track.id.as_bytes(), 1, rights().expires).unwrap();
    }
    // The metadata is well formed, but it belongs to a different song.
    f.db.execute("UPDATE offline_tracks SET metadata=?1 WHERE id='b'", [f.grant.metadata(&tracks[0]).unwrap()])
        .unwrap();
    let rows = f.open().tracks(&list).unwrap();
    assert_eq!(rows.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a", "b", "a", "c", "b"]);
    assert!(rows[1].offline_only() && rows[1].extension.is_empty());
    assert_eq!(rows[1], rows[4]);
    assert_eq!(f.open().playable(&rows).unwrap(), [0, 2, 3]);
    assert_eq!(f.open().available().unwrap().len(), 2);
    assert_eq!(f.open().load(&tracks[1]).unwrap(), None);
    assert_eq!(f.open().load(&rows[3]).unwrap().unwrap(), b"c");
    let refreshed = f.open().refresh(&list, "Mix", &tracks).unwrap();
    let rows = f.open().tracks(&refreshed).unwrap();
    assert_eq!(f.open().playable(&rows).unwrap(), [0, 1, 2, 3, 4]);
    assert_eq!(f.open().load(&rows[1]).unwrap().unwrap(), b"b");
}

#[test]
fn damaged_pending_metadata_allows_other_downloads_and_a_manual_retry() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b"]);
    let pin = f.open().pin(Kind::Album, "blue", "Blue", &tracks).unwrap();
    f.db.execute("UPDATE offline_tracks SET metadata=x'ff' WHERE id='a'", []).unwrap();
    let jobs = f.open().pending().unwrap();
    assert_eq!(jobs.len(), 2);
    assert!(jobs[0].needs_metadata());
    assert_eq!(jobs[0].track.id, "a");
    assert!(!jobs[1].needs_metadata());
    f.open().save(&jobs[1], b"second", 6, rights().expires).unwrap();
    assert_eq!(f.open().playable(&tracks).unwrap(), [1]);
    let foreign = tracks[0].clone().in_session(f.grant.session + 1);
    assert!(matches!(f.open().supply_metadata(&jobs[0], foreign), Err(Error::Invalid)));
    let repaired = f.open().supply_metadata(&jobs[0], tracks[0].clone()).unwrap();
    f.open().save(&repaired, b"first", 5, rights().expires).unwrap();
    let rows = f.open().tracks(&pin).unwrap();
    assert_eq!(f.open().playable(&rows).unwrap(), [0, 1]);
    assert_eq!(f.open().load(&rows[0]).unwrap().unwrap(), b"first");
    assert!(f.open().pending().unwrap().is_empty());
}

#[test]
fn a_placeholder_uses_the_cached_decoder_until_the_cache_is_cleared() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    let part = Part { version: [1; 32], size: 3, block: 3, expires: f.grant.rights.expires };
    let entry = key(&[&part.version, &0u64.to_le_bytes()]);
    assert!(f.ordinary(&tracks[0]).put_audio(&entry, b"abc", part, || true));
    let missing = f.grant.unavailable("a");
    let list = f.open().pin(Kind::Album, "mix", "Mix", std::slice::from_ref(&missing)).unwrap();
    let rows = f.open().tracks(&list).unwrap();
    assert_eq!(rows, f.open().available().unwrap());
    assert_eq!(rows[0].extension, tracks[0].extension);
    assert_eq!(f.open().load(&rows[0]).unwrap().unwrap(), b"abc");
    f.cache.clear(CacheKind::Audio).unwrap();
    assert_eq!(f.open().tracks(&list).unwrap(), [missing]);
    assert!(f.open().playable(&rows).unwrap().is_empty());
}

#[test]
fn damaged_pin_metadata_does_not_shadow_a_valid_cached_copy() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    let pin = f.open().pin(Kind::Track, "a", "A", &tracks).unwrap();
    let job = f.open().pending().unwrap().pop().unwrap();
    let expires = f.grant.rights.expires - 120;
    f.open().save(&job, b"pinned", 6, expires).unwrap();
    let part = Part { version: [1; 32], size: 3, block: 3, expires: f.grant.rights.expires - 60 };
    let entry = key(&[&part.version, &0u64.to_le_bytes()]);
    assert!(f.ordinary(&tracks[0]).put_audio(&entry, b"abc", part, || true));
    f.db.execute("UPDATE offline_tracks SET metadata=x'ff'", []).unwrap();
    let (available, until) = f.open().available_until().unwrap();
    assert_eq!(until, part.expires);
    assert_eq!(available.len(), 1);
    assert_eq!(f.open().tracks(&pin).unwrap(), available);
    assert_eq!(f.open().load(&available[0]).unwrap().unwrap(), b"abc");
    f.cache.clear(CacheKind::Audio).unwrap();
    assert!(f.open().available().unwrap().is_empty());
    assert_eq!(f.open().load(&available[0]).unwrap(), None);

    // Update offline music asks for metadata before trying to download the recording.
    let retry = f.open().pending().unwrap().pop().unwrap();
    assert!(retry.needs_metadata());
    let repaired = f.open().supply_metadata(&retry, tracks[0].clone()).unwrap();
    let path = f.root.path().join("plugins.sqlite");
    f.cache.download_from(&path, &f.grant, &repaired, || panic!("audio is still saved"), Default::default()).unwrap();
    assert!(f.open().pending().unwrap().is_empty());
    assert_eq!(f.open().available_until().unwrap().1, expires);
    assert_eq!(f.open().load(&available[0]).unwrap().unwrap(), b"pinned");
    f.open().unpin(&pin).unwrap();
    assert!(matches!(f.open().promote_cached(&repaired, &Default::default()), Err(Error::Stale)));
}

#[test]
fn truncated_pinned_audio_can_be_replaced_before_expiry() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b"]);
    let pin = f.open().pin(Kind::Album, "blue", "Blue", &tracks).unwrap();
    let jobs = f.open().pending().unwrap();
    for job in &jobs {
        f.open().save(job, b"saved", 5, rights().expires).unwrap();
    }
    for (size, checksum) in [(7, 32), (5, 16)] {
        f.db.execute(
            "INSERT OR REPLACE INTO offline_audio SELECT ticket,expires,?1,zeroblob(?2),data
             FROM offline_audio WHERE ticket=?3",
            params![size, checksum, jobs[0].ticket],
        )
        .unwrap();
        let rows = f.open().tracks(&pin).unwrap();
        assert_eq!(f.open().playable(&rows).unwrap(), [1]);
        assert_eq!(f.open().load(&rows[0]).unwrap(), None);
        let retry = f.open().pending().unwrap().pop().unwrap();
        assert!(!f.open().promote_cached(&retry, &Default::default()).unwrap());
        f.open().save(&retry, b"fixed", 5, rights().expires).unwrap();
        assert_eq!(f.open().load(&rows[0]).unwrap().unwrap(), b"fixed");
        assert_eq!(f.open().load(&rows[1]).unwrap().unwrap(), b"saved");
    }
}

#[test]
fn damaged_track_ids_stay_out_of_metadata_requests() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b"]);
    let pin = f.open().pin(Kind::Album, "blue", "Blue", &tracks).unwrap();
    f.db.execute("UPDATE offline_tracks SET id='bad?query' WHERE id='a'", []).unwrap();
    let rows = f.open().tracks(&pin).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].offline_only() && rows[0].id.is_empty() && rows[0].extension.is_empty());
    let jobs = f.open().pending().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].track.id, "b");
}

#[test]
fn metadata_recovery_does_not_hide_sqlite_errors() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b"]);
    let pin = f.open().pin(Kind::Album, "blue", "Blue", &tracks).unwrap();
    let job = f.open().pending().unwrap().remove(0);
    f.open().save(&job, b"abc", 3, rights().expires).unwrap();
    f.db.execute("UPDATE offline_tracks SET metadata=42", []).unwrap();
    assert!(matches!(f.open().available(), Err(Error::Database(_))));
    assert!(matches!(f.open().tracks(&pin), Err(Error::Database(_))));
    assert!(matches!(f.open().pending(), Err(Error::Database(_))));
    assert!(matches!(f.open().playable(&tracks), Err(Error::Database(_))));
    assert!(matches!(f.open().load(&tracks[0]), Err(Error::Database(_))));
}

#[test]
fn extending_access_keeps_live_readers_but_shortening_it_retires_them() {
    let mut f = Fixture::new();
    let before = f.grant.rights();
    let later = Rights { expires: before.expires + 600, ..before };
    let renewed = authorize(&mut f.db, &f.registry, "music", "listener-one", later).unwrap();
    assert_eq!(renewed.rights().expires, later.expires);
    f.grant.check(&f.db, &f.registry).unwrap();
    let reduced = authorize(&mut f.db, &f.registry, "music", "listener-one", before).unwrap();
    assert!(matches!(renewed.check(&f.db, &f.registry), Err(Error::Denied)));
    reduced.check(&f.db, &f.registry).unwrap();
}

#[test]
fn a_stopped_access_request_cannot_replace_the_next_allow_or_denial() {
    for allowed in [false, true] {
        let mut f = Fixture::new();
        let tracks = f.tracks(&["a"]);
        f.open().pin(Kind::Track, "a", "One", &tracks).unwrap();
        let job = f.open().pending().unwrap().pop().unwrap();
        let expires = if allowed { f.grant.rights.expires + 600 } else { 0 };
        let stopped = Cell::new(false);
        let old = f.verify(
            || !stopped.get(),
            || {
                // Stop and finish a manual update before releasing the first response.
                stopped.set(true);
                let fresh = f.verify(|| true, || Ok(Access { expires, ..access(allowed) }));
                if allowed {
                    fresh.unwrap();
                } else {
                    assert!(matches!(fresh, Err(Error::Denied)));
                }
                Ok(access(!allowed))
            },
        );
        assert!(matches!(old, Err(Error::Stale)));
        let stored = Grant::stored(&f.db, "music", f.grant.digest).unwrap().unwrap();
        assert_eq!(stored.rights.expires, expires);
        assert_eq!((stored.rights.pin, stored.rights.cache), (allowed, allowed));
        assert_eq!(f.cache.resume_offline(&f.registry, "music", f.grant.digest).is_ok(), allowed);
        assert_eq!(f.open().save(&job, b"abc", 3, rights().expires).is_ok(), allowed);
    }
}

#[test]
fn a_cancelled_reply_waiting_for_the_sqlite_writer_cannot_revoke_access() {
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };

    let mut f = Fixture::new();
    let registry = Registry::open(&f.root.path().join("plugins.sqlite")).unwrap();
    let cache = f.cache.clone();
    let (digest, session) = (f.grant.digest, f.grant.session);
    let tx = f.db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
    let (checked, ready) = mpsc::channel();
    let stopped = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stop = &stopped;
        let pending = scope.spawn(move || {
            let replied = Cell::new(false);
            cache.verify_offline(
                &registry,
                "music",
                digest,
                session,
                || {
                    let active = !stop.load(Ordering::Acquire);
                    if replied.replace(false) {
                        checked.send(()).unwrap();
                    }
                    active
                },
                || {
                    replied.set(true);
                    Ok(access(false))
                },
            )
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        stopped.store(true, Ordering::Release);
        tx.commit().unwrap();
        assert!(matches!(pending.join().unwrap(), Err(Error::Stale)));
    });
    f.grant.check(&f.db, &f.registry).unwrap();
}

#[test]
fn cancelling_before_commit_rolls_back_denial_and_account_change() {
    let f = Fixture::new();
    let slot = f.ordinary(&f.tracks(&["a"])[0]);
    let part = Part { version: [1; 32], size: 3, block: 3, expires: rights().expires };
    let entry = key(&[&part.version, &0u64.to_le_bytes()]);
    assert!(slot.put_audio(&entry, b"abc", part, || true));
    for account in ["listener-one", "listener-two"] {
        let active = Cell::new(true);
        let stale = f.cache.authorize_offline_if(
            &f.registry,
            ("music", f.grant.digest),
            f.grant.session,
            account,
            Rights::default(),
            || active.replace(false),
        );
        assert!(matches!(stale, Err(Error::Stale)));
        f.grant.check(&f.db, &f.registry).unwrap();
        assert_eq!(slot.get_audio(&entry, 3).as_deref(), Some(&b"abc"[..]));
    }
}

#[test]
fn transport_errors_only_reuse_unexpired_access_for_a_current_request() {
    let f = Fixture::new();
    let failed = || Err("connection lost".into());
    assert_eq!(f.verify(|| true, failed).unwrap().revision, f.grant.revision);
    let other = f.cache.verify_offline(&f.registry, "music", f.grant.digest, f.grant.session + 1, || true, failed);
    assert!(matches!(other, Err(Error::Denied)));
    assert!(matches!(f.verify(|| false, || panic!("cancelled before access")), Err(Error::Stale)));
    let active = Cell::new(true);
    assert!(matches!(f.verify(|| active.replace(false), failed), Err(Error::Stale)));
    let expired = Access { expires: unix_now(), ..access(true) };
    assert!(matches!(f.verify(|| true, || Ok(expired)), Err(Error::Denied)));
    assert!(matches!(f.verify(|| true, failed), Err(Error::Denied)));
}

#[test]
fn an_interrupted_edit_preserves_the_previous_playlist_and_downloads() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b", "c"]);
    let pin = f.open().pin(Kind::Playlist, "mix", "Mix", &tracks[..2]).unwrap();
    let check = |edit: &mut dyn FnMut(&mut Offline<'_>) -> Result<()>| {
        let active = Cell::new(true);
        assert!(matches!(f.cache.offline_if(&f.registry, &f.grant, || active.replace(false), edit), Err(Error::Stale)));
    };
    check(&mut |store| store.pin(Kind::Album, "album", "Album", &tracks).map(drop));
    check(&mut |store| store.refresh(&pin, "Changed", &tracks[1..]).map(drop));
    check(&mut |store| store.unpin(&pin));
    assert_eq!(f.open().pins().unwrap(), std::slice::from_ref(&pin));
    assert_eq!(f.open().tracks(&pin).unwrap().iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(f.open().pending().unwrap().len(), 2);
}

#[test]
fn playlist_refresh_is_atomic_and_never_resurrects_a_removed_pin() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b", "c"]);
    let mut offline = f.open();
    let list = offline.pin(Kind::Playlist, "mix", "Mix", &tracks[..2]).unwrap();
    offline.pin(Kind::Track, "a", "A", &tracks[..1]).unwrap();
    let jobs = offline.pending().unwrap();
    offline.save(&jobs[0], b"a", 1, rights().expires).unwrap();
    offline.save(&jobs[1], b"b", 1, rights().expires).unwrap();
    assert_eq!(offline.reconnect(false, false).unwrap(), Refresh::None);
    assert_eq!(offline.reconnect(true, true).unwrap(), Refresh::Offer(vec![list.clone()]));
    assert_eq!(offline.reconnect(true, false).unwrap(), Refresh::Automatic(vec![list.clone()]));
    let mut broken = tracks.clone();
    broken[2].id = "https://music.example.org/link".into();
    assert!(matches!(offline.refresh(&list, "New", &broken), Err(Error::Invalid)));
    assert_eq!(offline.tracks(&list).unwrap().len(), 2);
    let fresh = offline.refresh(&list, "Changed", &tracks[2..]).unwrap();
    assert_eq!(offline.pending().unwrap()[0].track.id, "c");
    assert!(matches!(offline.refresh(&list, "Old", &tracks), Err(Error::Stale)));
    offline.unpin(&fresh).unwrap();
    assert!(matches!(offline.refresh(&fresh, "Late", &tracks), Err(Error::Stale)));
    assert_eq!(offline.reconnect(true, false).unwrap(), Refresh::None);
    offline.pin(Kind::Track, "b", "B", &tracks[1..2]).unwrap();
    assert!(matches!(offline.save(&jobs[1], b"b", 1, rights().expires), Err(Error::Stale)));
    assert_eq!(pinned_bytes(&f.db).unwrap(), 1);
}

#[test]
fn a_cold_read_only_session_restores_display_fields_without_service_actions_or_links() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b"]);
    let pin = f.open().pin(Kind::Album, "blue", "Blue", &tracks).unwrap();
    let jobs = f.open().pending().unwrap();
    f.open().save(&jobs[0], b"abc", 3, rights().expires).unwrap();
    let metadata: Vec<u8> = f.db.query_row("SELECT metadata FROM offline_tracks LIMIT 1", [], |r| r.get(0)).unwrap();
    let text = std::str::from_utf8(&metadata).unwrap();
    for transient in ["private", "://", "unlike", "listener-one"] {
        assert!(!text.contains(transient));
    }
    let mut db = Connection::open(f.root.path().join("media/audio-v1.sqlite")).unwrap();
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let grant = Grant::resume(&db, &f.registry, "music", f.grant.digest).unwrap();
    let mut offline = grant.open(&mut db, &f.registry, &f.cache, &|| true);
    assert_eq!(offline.pins().unwrap(), std::slice::from_ref(&pin));
    let rows = offline.tracks(&pin).unwrap();
    assert_eq!(rows[0].session, Some(f.grant.session));
    assert!(rows[0].like_action().is_none() && rows[0].radio_cursor.is_none());
    assert_eq!(rows[0].actions.as_deref(), Some([].as_slice()));
    assert_eq!(offline.playable(&rows).unwrap(), [0]);
    assert!(rows.iter().all(Remote::offline_only));
    assert_eq!(offline.load(&rows[0]).unwrap().unwrap(), b"abc");
    assert_eq!(offline.pending().unwrap().len(), 1);
}

#[test]
fn the_next_library_change_follows_the_earliest_live_copy_or_grant() {
    let mut f = Fixture::new();
    let deadline = f.grant.rights().expires;
    assert_eq!(f.open().available_until().unwrap().1, deadline);
    let tracks = f.tracks(&["a", "b", "c"]);
    f.open().pin(Kind::Album, "disc", "Blue", &tracks).unwrap();
    let jobs = f.open().pending().unwrap();
    for (job, until) in jobs.iter().zip([deadline, deadline - 120, deadline - 60]) {
        f.open().save(job, b"abc", 3, until).unwrap();
    }
    for (remaining, expires) in [(3, deadline - 120), (2, deadline - 60), (1, deadline)] {
        let (rows, at) = f.open().available_until().unwrap();
        assert_eq!((rows.len(), at), (remaining, expires));
        f.db.execute("UPDATE offline_audio SET expires=0 WHERE expires=?1", [at as i64]).unwrap();
    }
    let slot = f.ordinary(&tracks[0]);
    let part = Part { version: [1; 32], size: 3, block: 3, expires: deadline - 30 };
    let entry = key(&[&part.version, &0u64.to_le_bytes()]);
    assert!(slot.put_audio(&entry, b"abc", part, || true));
    assert_eq!(f.open().available_until().unwrap().1, part.expires);
    f.cache.clear(CacheKind::Audio).unwrap();
    assert_eq!(f.open().available_until().unwrap().1, deadline);
}

#[test]
fn the_session_change_is_the_deadline_for_keep_copies() {
    for before_expiry in [true, false] {
        let mut f = Fixture::new();
        let tracks = f.tracks(&["a"]);
        f.open().pin(Kind::Track, "a", "One", &tracks).unwrap();
        let job = f.open().pending().unwrap().pop().unwrap();
        let deadline = f.grant.rights().expires;
        f.open().save(&job, b"abc", 3, deadline).unwrap();
        let at = deadline - u64::from(before_expiry);
        assert_eq!(f.grant.rights().can_retain_at(at), before_expiry);
        f.registry.sign_out("music", f.grant.digest).unwrap();
        f.cache.logout_offline_at(&f.grant, true, at).unwrap();
        assert_eq!(f.cache.usage().unwrap().pinned_bytes, if before_expiry { 3 } else { 0 });
        assert!(f.cache.resume_offline(&f.registry, "music", f.grant.digest).is_err());
    }
}

#[test]
fn locked_copies_require_a_new_grant_for_the_same_listener_and_service() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b"]);
    let pin = f.open().pin(Kind::Playlist, "mix", "Mix", &tracks).unwrap();
    let jobs = f.open().pending().unwrap();
    f.open().save(&jobs[0], b"abc", 3, rights().expires).unwrap();
    let old = f.grant.clone();
    f.registry.sign_out("music", old.digest).unwrap();
    assert!(old.check(&f.db, &f.registry).is_err());
    old.logout_at(&mut f.db, true, unix_now()).unwrap();
    assert!(Grant::resume(&f.db, &f.registry, "music", old.digest).is_err());
    assert!(
        Grant::authorize(&mut f.db, &f.registry, ("music", old.digest), old.session, "listener-one", rights(), || true)
            .is_err()
    );
    install(&mut f.registry, "other");
    let other = authorize(&mut f.db, &f.registry, "other", "listener-one", rights()).unwrap();
    assert!(other.open(&mut f.db, &f.registry, &f.cache, &|| true).pins().unwrap().is_empty());
    let second = authorize(&mut f.db, &f.registry, "music", "listener-two", rights()).unwrap();
    assert!(second.open(&mut f.db, &f.registry, &f.cache, &|| true).pins().unwrap().is_empty());
    f.registry.sign_out("music", old.digest).unwrap();
    second.logout_at(&mut f.db, false, unix_now()).unwrap();
    let no_retention = Rights { retain_on_logout: false, ..rights() };
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", no_retention).unwrap();
    assert!(matches!(old.logout_at(&mut f.db, false, unix_now()), Err(Error::Stale)));
    assert!(matches!(f.open().save(&jobs[1], b"def", 3, rights().expires), Err(Error::Stale)));
    assert!(matches!(f.open().refresh(&pin, "Late", &tracks), Err(Error::Stale)));
    let restored = f.open().pins().unwrap().pop().unwrap();
    let rows = f.open().tracks(&restored).unwrap();
    assert_ne!(rows[0].session, tracks[0].session);
    assert!(matches!(f.open().load(&tracks[0]), Err(Error::Denied)));
    assert_eq!(f.open().load(&rows[0]).unwrap().unwrap(), b"abc");
    f.grant.logout_at(&mut f.db, true, unix_now()).unwrap();
    assert_eq!(pinned_bytes(&f.db).unwrap(), 0);
}

#[test]
fn a_listener_change_needs_a_new_session_and_finishes_interrupted_cleanup() {
    let mut f = Fixture::new();
    let no_retention = Rights { retain_on_logout: false, ..rights() };
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", no_retention).unwrap();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "A", &tracks).unwrap();
    let job = f.open().pending().unwrap().pop().unwrap();
    f.open().save(&job, b"abc", 3, rights().expires).unwrap();
    assert!(matches!(authorize(&mut f.db, &f.registry, "music", "listener-two", rights()), Err(Error::Denied)));
    f.registry.sign_out("music", f.grant.digest).unwrap();
    // The player exits before the offline cleanup can run.
    let next = authorize(&mut f.db, &f.registry, "music", "listener-two", rights()).unwrap();
    assert_eq!(pinned_bytes(&f.db).unwrap(), 0);
    assert!(next.open(&mut f.db, &f.registry, &f.cache, &|| true).playable(&tracks).is_err());
}

#[test]
fn renewed_permissions_and_revoked_sessions_reject_old_replies_even_during_reads() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    let old = f.grant.clone();
    let cache_only = Rights { pin: false, retain_on_logout: false, ..rights() };
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", cache_only).unwrap();
    assert!(old.check(&f.db, &f.registry).is_err());
    assert!(matches!(f.open().pin(Kind::Track, "a", "A", &tracks), Err(Error::Denied)));
    let version = [2; 32];
    let entry = key(&[&version, &0u64.to_le_bytes()]);
    let part = Part { version, block: 3, size: 3, expires: rights().expires };
    assert!(f.ordinary(&tracks[0]).put_audio(&entry, b"abc", part, || true));
    assert_eq!(f.open().playable(&tracks).unwrap(), [0]);
    assert_eq!(f.open().load(&tracks[0]).unwrap().unwrap(), b"abc");
    let pin_only = Rights { cache: false, ..rights() };
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", pin_only).unwrap();
    assert!(f.open().playable(&tracks).unwrap().is_empty());
    assert!(f.open().load(&tracks[0]).unwrap().is_none());
    assert!(authorize(&mut f.db, &f.registry, "music", "listener-one", Rights::default()).is_err());
    assert!(f.open().pins().is_err());
    let expired = Rights { expires: unix_now(), ..rights() };
    assert!(authorize(&mut f.db, &f.registry, "music", "listener-one", expired).is_err());
    assert!(Grant::resume(&f.db, &f.registry, "music", old.digest).is_err());
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", rights()).unwrap();
    let mut registry = Registry::open(&f.root.path().join("plugins.sqlite")).unwrap();
    assert!(matches!(
        f.open().run(false, |_, _| {
            registry.revoke("music").unwrap();
            Ok(())
        }),
        Err(Error::Denied)
    ));
    registry.approve("music", old.digest).unwrap();
    assert!(f.open().pins().is_err());
    assert!(Grant::resume(&f.db, &f.registry, "music", old.digest).is_err());
}

#[test]
fn restrictions_follow_the_recording_across_restarts_but_not_replacements() {
    let mut f = Fixture::new();
    let mut tracks = f.tracks(&["a", "b", "c"]);
    let list = f.open().pin(Kind::Playlist, "mix", "Mix", &tracks).unwrap();
    let single = f.open().pin(Kind::Track, "b", "B", &tracks[1..2]).unwrap();
    let jobs = f.open().pending().unwrap();
    assert!(jobs.iter().all(|job| job.restriction.is_none()));
    f.open().record_restriction(&jobs[0], Restriction::TooLarge).unwrap();
    f.open().record_restriction(&jobs[1], Restriction::NotCacheable).unwrap();
    f.open().record_restriction(&jobs[2], Restriction::NotCacheable).unwrap();

    let mut fresh = Connection::open(f.db.path().unwrap()).unwrap();
    let grant = Grant::resume(&fresh, &f.registry, "music", f.grant.digest).unwrap();
    let pending = grant.open(&mut fresh, &f.registry, &f.cache, &|| true).pending().unwrap();
    assert_eq!(pending[0].restriction, Some(Restriction::TooLarge));
    assert_eq!(pending[1].restriction, Some(Restriction::NotCacheable));
    f.open().unpin(&single).unwrap();
    tracks[0].title = "New edition".into();
    let updated = f.open().refresh(&list, "Mix", &tracks).unwrap();
    let pending = f.open().pending().unwrap();
    assert_eq!(pending[0].restriction, None);
    assert_eq!(pending[1].restriction, Some(Restriction::NotCacheable));
    assert!(matches!(f.open().record_restriction(&jobs[0], Restriction::TooLarge), Err(Error::Stale)));

    f.open().save(&pending[1], b"abc", 3, unix_now() + 60).unwrap();
    assert!(matches!(f.open().record_restriction(&jobs[1], Restriction::TooLarge), Err(Error::Stale)));
    f.db.execute("UPDATE offline_audio SET expires=0", []).unwrap();
    assert_eq!(f.open().pending().unwrap()[1].restriction, None);
    f.open().unpin(&updated).unwrap();
    f.open().pin(Kind::Playlist, "mix", "Mix", &tracks).unwrap();
    assert!(matches!(f.open().record_restriction(&jobs[2], Restriction::TooLarge), Err(Error::Stale)));
    assert_eq!(f.db.query_row("SELECT count(*) FROM offline_restrictions", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn a_cancelled_or_stale_response_cannot_block_a_future_download() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "A", &tracks).unwrap();
    let job = f.open().pending().unwrap().remove(0);
    let cancel = Cell::new(false);
    let record = f.cache.offline_if(
        &f.registry,
        &f.grant,
        || !cancel.replace(true),
        |store| store.record_restriction(&job, Restriction::TooLarge),
    );
    assert!(matches!(record, Err(Error::Stale)));
    assert_eq!(f.open().pending().unwrap()[0].restriction, None);
    let changed = Rights { cache: false, ..rights() };
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", changed).unwrap();
    assert!(matches!(f.open().record_restriction(&job, Restriction::NotCacheable), Err(Error::Stale)));
    assert_eq!(f.open().pending().unwrap()[0].restriction, None);
}

#[test]
fn damaged_expired_or_interrupted_downloads_remain_retryable() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "Song", &tracks).unwrap();
    let job = f.open().pending().unwrap().pop().unwrap();
    assert!(matches!(f.open().save(&job, b"aa", 3, rights().expires), Err(Error::Incomplete)));
    assert!(matches!(f.open().save(&job, b"abc", 3, unix_now()), Err(Error::Incomplete)));
    f.db.execute_batch("CREATE TRIGGER full BEFORE INSERT ON offline_audio BEGIN SELECT raise(ABORT,'full'); END;")
        .unwrap();
    assert!(matches!(f.open().save(&job, b"abc", 3, rights().expires), Err(Error::Database(_))));
    f.db.execute_batch("DROP TRIGGER full;").unwrap();
    for damage in ["data=x'000000'", "size=2", "expires=0"] {
        assert_eq!(f.open().pending().unwrap().len(), 1);
        f.open().save(&job, b"abc", 3, rights().expires).unwrap();
        assert_eq!(f.open().playable(&tracks).unwrap(), [0]);
        f.db.execute(&format!("UPDATE offline_audio SET {damage}"), []).unwrap();
        assert!(f.open().playable(&tracks).unwrap().is_empty());
        assert_eq!(f.open().load(&tracks[0]).unwrap(), None);
    }
}

#[test]
fn revocation_during_promotion_rolls_back_both_stores() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "A", &tracks).unwrap();
    let job = f.open().pending().unwrap().pop().unwrap();
    let version = [7; 32];
    let entry = key(&[&version, &0u64.to_le_bytes()]);
    assert!(f.cache.audio.put(&entry, b"abc"));
    let cached = Cached::Ranges { track: &tracks[0], version, size: 3, block: 3 };
    let registry = std::cell::RefCell::new(Registry::open(&f.root.path().join("plugins.sqlite")).unwrap());
    let started = std::cell::Cell::new(false);
    let result = f.open().promote(&job, cached, rights().expires, || {
        if started.replace(true) {
            registry.borrow_mut().revoke("music").unwrap();
        }
        true
    });
    assert!(matches!(result, Err(Error::Denied)));
    assert_eq!(pinned_bytes(&f.db).unwrap(), 0);
    assert_eq!(f.cache.audio.get(&entry, 3).unwrap(), b"abc");
}

#[test]
fn promotion_consumes_only_complete_current_entries_and_rolls_back_on_a_miss() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b"]);
    f.open().pin(Kind::Album, "blue", "Blue", &tracks).unwrap();
    let jobs = f.open().pending().unwrap();
    let version = [7; 32];
    let range = |start: u64| key(&[&version, &start.to_le_bytes()]);
    let ranges = || Cached::Ranges { track: &tracks[0], version, size: 5, block: 3 };
    let ordinary = f.ordinary(&tracks[0]);
    let until = rights().expires;
    let part = Part { version, size: 5, block: 3, expires: until };
    assert!(ordinary.put_audio(&range(0), b"abc", part, || true));
    assert!(f.open().playable(&tracks).unwrap().is_empty());
    assert!(matches!(f.open().promote(&jobs[0], ranges(), until, || true), Err(Error::Incomplete)));
    assert_eq!(f.cache.audio.get(&range(0), 3).unwrap(), b"abc");
    assert!(ordinary.put_audio(&range(3), b"de", part, || true));
    assert_eq!(f.open().playable(&tracks).unwrap(), [0]);
    assert_eq!(f.open().load(&tracks[0]).unwrap().unwrap(), b"abcde");
    f.db.execute("UPDATE entries SET data=x'0000' WHERE id=?1", [range(3)]).unwrap();
    assert!(f.open().playable(&tracks).unwrap().is_empty());
    assert!(matches!(f.open().promote(&jobs[0], ranges(), until, || true), Err(Error::Incomplete)));
    assert_eq!(f.cache.audio.get(&range(0), 3).unwrap(), b"abc");
    assert!(ordinary.put_audio(&range(3), b"de", part, || true));
    assert!(matches!(f.open().promote(&jobs[1], ranges(), until, || true), Err(Error::Denied)));
    let foreign = tracks[0].clone().in_session(f.grant.session + 1);
    let wrong = Cached::Ranges { track: &foreign, version, size: 5, block: 3 };
    assert!(matches!(f.open().promote(&jobs[0], wrong, until, || true), Err(Error::Denied)));
    let checked = std::cell::Cell::new(false);
    assert!(matches!(f.open().promote(&jobs[0], ranges(), until, || !checked.replace(true)), Err(Error::Stale)));
    assert_eq!(f.cache.usage().unwrap().audio_bytes, 5);
    assert_eq!(pinned_bytes(&f.db).unwrap(), 0);
    f.open().promote(&jobs[0], ranges(), until, || true).unwrap();
    assert_eq!(f.open().load(&tracks[0]).unwrap().unwrap(), b"abcde");
    let entry = [8; 32];
    let buffered = || Cached::Buffered { track: &tracks[1], entry, size: 3 };
    let response = |expiry: u64| [expiry.to_le_bytes().as_slice(), b"xyz"].concat();
    assert!(f.cache.audio.put(&entry, &response(0)));
    assert!(matches!(f.open().promote(&jobs[1], buffered(), until, || true), Err(Error::Incomplete)));
    assert!(f.cache.audio.put(&entry, &response(until)));
    f.open().promote(&jobs[1], buffered(), until, || true).unwrap();
    assert_eq!(f.open().load(&tracks[1]).unwrap().unwrap(), b"xyz");
    assert_eq!(f.cache.usage().unwrap().audio_bytes, 0);
    assert_eq!(pinned_bytes(&f.db).unwrap(), 8);
}

#[test]
fn unchanged_authorization_preserves_pending_replies_and_logout_can_clean_expired_pins() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    assert!(!f.open().has_pins().unwrap());
    f.open().pin(Kind::Track, "a", "One", &tracks).unwrap();
    let job = f.open().pending().unwrap().pop().unwrap();
    let digest = f.grant.digest;
    let session = f.grant.session();
    let same = authorize(&mut f.db, &f.registry, "music", "listener-one", f.grant.rights()).unwrap();
    assert_eq!(same.revision, f.grant.revision);
    assert!(f.open().has_pins().unwrap());
    f.open().save(&job, b"abc", 3, rights().expires).unwrap();
    assert!(matches!(f.open().save(&job, b"old", 3, rights().expires), Err(Error::Stale)));
    assert_eq!(f.open().load(&tracks[0]).unwrap().unwrap(), b"abc");
    let expired = Rights { expires: unix_now(), ..rights() };
    assert!(authorize(&mut f.db, &f.registry, "music", "listener-one", expired).is_err());
    assert!(f.cache.resume_offline(&f.registry, "music", digest).is_err());
    assert!(f.cache.logout_grant(&f.registry, "music", digest, session + 1).is_err());
    let (cleanup, has_pins) = f.cache.logout_grant(&f.registry, "music", digest, session).unwrap().unwrap();
    assert!(has_pins);
    assert!(f.cache.offline(&f.registry, &cleanup, |store| store.available()).is_err());
    f.registry.sign_out("music", digest).unwrap();
    assert!(!cleanup.rights().can_retain());
    f.cache.logout_offline(&cleanup, true).unwrap();
    assert_eq!(f.cache.usage().unwrap().pinned_bytes, 0);
    assert!(matches!(f.cache.logout_offline(&cleanup, false), Err(Error::Stale)));
}

#[test]
fn cached_versions_never_mix_and_logout_only_retains_pins() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "a", "b"]);
    let ordinary = f.ordinary(&tracks[0]);
    let first = Part { version: [1; 32], size: 5, block: 3, expires: rights().expires };
    let next = Part { version: [2; 32], ..first };
    let put = |part: Part, start: u64, data: &[u8]| {
        ordinary.put_audio(&key(&[&part.version, &start.to_le_bytes()]), data, part, || true)
    };
    assert!(put(first, 0, b"abc"));
    assert!(put(next, 0, b"123"));
    assert!(!put(first, 3, b"de"));
    assert!(f.open().available().unwrap().is_empty());
    assert!(!put(Part { expires: unix_now(), ..next }, 3, b"45"));
    assert!(put(next, 3, b"45"));
    assert_eq!(f.open().playable(&tracks).unwrap(), [0, 1]);
    assert_eq!(f.open().load(&tracks[0]).unwrap().unwrap(), b"12345");
    assert_eq!(f.cache.usage().unwrap().audio_bytes, 5);
    f.db.execute("UPDATE offline_parts SET expires=0 WHERE entry=?1", [key(&[&next.version, &3u64.to_le_bytes()])])
        .unwrap();
    assert!(f.open().playable(&tracks).unwrap().is_empty());
    assert!(f.open().load(&tracks[0]).unwrap().is_none());
    assert!(put(next, 3, b"45"));
    f.open().pin(Kind::Track, "b", "Blue", &tracks[2..]).unwrap();
    let job = f.open().pending().unwrap().pop().unwrap();
    f.open().save(&job, b"other", 5, rights().expires).unwrap();
    assert_eq!(f.open().available().unwrap().len(), 2);
    f.registry.sign_out("music", f.grant.digest).unwrap();
    f.cache.logout_offline(&f.grant, true).unwrap();
    assert_eq!(f.cache.usage().unwrap().audio_bytes, 0);
    assert_eq!(f.cache.usage().unwrap().pinned_bytes, 5);
    assert!(!put(next, 0, b"old"));
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-two", rights()).unwrap();
    assert!(f.open().available().unwrap().is_empty());
    assert!(!f.open().has_pins().unwrap());
    let (_, has_pins) = f.cache.logout_grant(&f.registry, "music", f.grant.digest, f.grant.session()).unwrap().unwrap();
    assert!(!has_pins);
}

#[test]
fn a_failed_grant_or_pin_cannot_publish_links_private_lookups_or_stale_replies() {
    let mut f = Fixture::new();
    for id in ["https://service.test/track", "//service.test/track", "track?signature=value", "bad\ntrack"] {
        let tracks = f.tracks(&[id]);
        assert!(f.open().pin(Kind::Track, id, "Example", &tracks).is_err());
        assert!(CacheRecord::new(f.grant.clone(), &tracks[0], &f.cache.metadata).is_err());
    }
    let tracks = f.tracks(&["a"]);
    let ordinary = f.ordinary(&tracks[0]);
    let part = Part { version: [1; 32], size: 3, block: 3, expires: rights().expires };
    let entry = key(&[&part.version, &0u64.to_le_bytes()]);
    assert!(ordinary.put_audio(&entry, b"abc", part, || true));
    let metadata: String =
        f.db.query_row("SELECT CAST(metadata AS TEXT) FROM offline_cache", [], |r| r.get(0)).unwrap();
    for private in ["private", "://", "listener-one", "unlike"] {
        assert!(!metadata.contains(private));
    }
    assert!(authorize(&mut f.db, &f.registry, "music", "other-listener", rights()).is_err());
    assert!(f.open().available().is_err());
    assert!(!ordinary.put_audio(&entry, b"abc", part, || true));
    assert_eq!(f.cache.usage().unwrap().audio_bytes, 0);
}

#[test]
fn cached_error_pages_and_changes_during_validation_do_not_publish_a_pin() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "One", &tracks).unwrap();
    let job = f.open().pending().unwrap().pop().unwrap();
    let slot = f.ordinary(&tracks[0]);
    let part = Part { version: [9; 32], size: 5, block: 5, expires: rights().expires };
    let entry = key(&[&part.version, &0u64.to_le_bytes()]);
    assert!(slot.put_audio(&entry, b"error", part, || true));
    let path = f.root.path().join("plugins.sqlite");
    assert!(f.cache.download_from(&path, &f.grant, &job, || false, Default::default()).is_err());
    assert_eq!(f.open().pending().unwrap().len(), 1);
    let input = Cached::from_part(&tracks[0], part);
    let result = f.open().promote_checked(
        &job,
        input,
        part.expires,
        || true,
        |data| {
            assert!(slot.put_audio(&entry, b"other", part, || true));
            Ok((data.into(), Default::default()))
        },
    );
    assert!(matches!(result, Err(Error::Incomplete)));
    assert_eq!(slot.get_audio(&entry, 5).unwrap(), b"other");
    assert_eq!(f.cache.usage().unwrap().pinned_bytes, 0);
    assert_eq!(f.open().pending().unwrap().len(), 1);
}
