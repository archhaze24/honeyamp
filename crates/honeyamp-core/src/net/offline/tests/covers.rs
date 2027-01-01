use super::*;
use std::collections::HashSet;

fn counts(db: &Connection) -> (i64, i64) {
    db.query_row("SELECT (SELECT count(*) FROM offline_covers),(SELECT count(*) FROM offline_images)", [], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })
    .unwrap()
}

#[test]
fn older_libraries_gain_covers_without_downloading_saved_audio_again() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "One", &tracks).unwrap();
    let job = f.open().pending().unwrap().remove(0);
    f.open().save(&job, b"recording", 9, rights().expires).unwrap();
    let mut db = Connection::open(f.db.path().unwrap()).unwrap();
    let grant = Grant::resume(&db, &f.registry, "music", f.grant.digest).unwrap();
    let mut legacy = grant.open(&mut db, &f.registry, &f.cache.audio, &|| true);
    assert_eq!(legacy.cover("a").unwrap(), None);
    assert!(legacy.cover_ids().unwrap().is_empty());
    assert!(!db.table_exists(None, "offline_covers").unwrap());
    grant.open(&mut db, &f.registry, &f.cache.audio, &|| true).save_cover("a", b"picture", u64::MAX).unwrap();
    let expires = db.query_row("SELECT expires FROM offline_covers", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
    assert_eq!(expires, grant.rights.expires);

    let mut db = Connection::open(f.db.path().unwrap()).unwrap();
    let grant = Grant::resume(&db, &f.registry, "music", f.grant.digest).unwrap();
    let mut store = grant.open(&mut db, &f.registry, &f.cache.audio, &|| true);
    assert_eq!(store.cover("a").unwrap().unwrap(), b"picture");
    assert_eq!(store.cover_ids().unwrap(), HashSet::from(["a".into()]));
    store.save_cover("a", b"replacement", expires).unwrap();
    assert_eq!(counts(&db), (1, 1));
    db.execute("UPDATE offline_images SET data=zeroblob(size)", []).unwrap();
    let mut store = grant.open(&mut db, &f.registry, &f.cache.audio, &|| true);
    assert!(store.cover_ids().unwrap().is_empty());
    store.save_cover("a", b"replacement", expires).unwrap();
    assert_eq!(store.cover("a").unwrap().unwrap(), b"replacement");
    assert!(store.pending().unwrap().is_empty());
    assert_eq!(store.load(&tracks[0]).unwrap().unwrap(), b"recording");
    assert_eq!(counts(&db), (1, 1));
    f.open().clear().unwrap();
    assert_eq!(counts(&db), (0, 0));
}

#[test]
fn shared_images_follow_per_track_expiry_and_the_last_pin() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b", "a"]);
    let list = f.open().pin(Kind::Playlist, "mix", "Mix", &tracks).unwrap();
    let single = f.open().pin(Kind::Track, "a", "One", &tracks[..1]).unwrap();
    for id in ["a", "b", "a"] {
        f.open().save_cover(id, b"shared", rights().expires).unwrap();
    }
    assert_eq!(counts(&f.db), (2, 1));
    f.db.execute("UPDATE offline_covers SET expires=?1 WHERE id='b'", [unix_now() as i64]).unwrap();
    assert_eq!(f.open().cover("b").unwrap(), None);
    assert_eq!(f.open().cover_ids().unwrap(), HashSet::from(["a".into()]));
    f.open().save_cover("a", b"shared", rights().expires).unwrap();
    assert_eq!(counts(&f.db), (1, 1));
    f.open().save_cover("b", b"shared", rights().expires).unwrap();
    let refreshed = f.open().refresh(&list, "Mix", &tracks[1..2]).unwrap();
    assert_eq!(counts(&f.db), (2, 1));
    f.open().unpin(&single).unwrap();
    assert_eq!(f.open().cover("a").unwrap(), None);
    assert_eq!(f.open().cover("b").unwrap().unwrap(), b"shared");
    assert_eq!(counts(&f.db), (1, 1));
    f.open().unpin(&refreshed).unwrap();
    assert_eq!(counts(&f.db), (0, 0));
    assert!(matches!(f.open().save_cover("a", b"late", rights().expires), Err(Error::Stale)));
}

#[test]
fn streamed_covers_wait_for_complete_audio_and_work_in_either_arrival_order() {
    use crate::media_cache::SourceCache;
    use honeyamp_plugins::source::{Reply, Request, SOURCE};
    use std::time::Duration;

    let mut f = Fixture::new();
    f.registry.select(SOURCE, Some("music")).unwrap();
    let cache = SourceCache::new(&f.registry, "music", f.grant.digest, &f.cache, "en").unwrap();
    let Reply::Page(page) = (Request::Browse { tab: "songs".into(), cursor: None })
        .reply(json!({
            "items":[{"kind":"track","title":"One","id":"a","artwork":"https://music.example.org/cover"}]
        }))
        .unwrap()
    else {
        panic!()
    };
    let art = page.items[0].artwork.as_ref().unwrap();
    let reference = cache.cover_reference(art).unwrap();
    let tracks = f.tracks(&["a", "b"]);
    for (n, track) in tracks.iter().enumerate() {
        let record = CacheRecord::new(f.grant.clone(), track).unwrap().with_cover(Some(reference));
        let ordinary = f.cache.audio.for_offline(record);
        let part = Part { version: [n as u8; 32], size: 6, block: 3, expires: rights().expires };
        let entry = |start: u64| key(&[&part.version, &start.to_le_bytes()]);
        assert!(ordinary.put_audio(&entry(0), b"abc", part, || true));
        let mut library = f.grant.open(&mut f.db, &f.registry, &f.cache.audio, &|| true);
        assert!(library.cached_cover_ids(&cache).unwrap().is_empty());
        assert!(ordinary.put_audio(&entry(3), b"def", part, || true));
        if n == 0 {
            assert!(library.cached_cover(&cache, &track.id).unwrap().is_none());
            cache.save_cover(art, b"art", Duration::from_secs(60));
        }
        let expected = cache.cover_with_expiry(art, 3).unwrap();
        assert_eq!(library.cached_cover_ids(&cache).unwrap(), HashSet::from([track.id.clone()]));
        assert_eq!(library.cached_cover(&cache, &track.id).unwrap(), Some(expected));
        library.db.execute("DELETE FROM entries WHERE id=?1", [entry(0)]).unwrap();
        assert!(library.cached_cover(&cache, &track.id).unwrap().is_none());
        library.db.execute("DELETE FROM entries WHERE id=?1", [entry(3)]).unwrap();
        assert_eq!(f.db.query_row("SELECT count(*) FROM offline_cache_art", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
}

#[test]
fn cache_only_grants_can_store_art_between_the_first_range_and_last_eviction() {
    let mut f = Fixture::new();
    let cache_only = Rights { pin: false, retain_on_logout: false, ..rights() };
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", cache_only).unwrap();
    let tracks = f.tracks(&["a"]);
    let ordinary = f.ordinary(&tracks[0]);
    let part = Part { version: [1; 32], size: 6, block: 3, expires: cache_only.expires };
    let entry = |start: u64| key(&[&part.version, &start.to_le_bytes()]);
    assert!(matches!(f.open().save_cover("a", b"early", part.expires), Err(Error::Stale)));
    assert!(ordinary.put_audio(&entry(0), b"abc", part, || true));
    f.open().save_cover("a", b"art", part.expires).unwrap();
    assert!(f.open().available().unwrap().is_empty());
    assert!(ordinary.put_audio(&entry(3), b"def", part, || true));
    f.grant = Grant::resume(&f.db, &f.registry, "music", f.grant.digest).unwrap();
    assert_eq!(f.open().cover_ids().unwrap(), HashSet::from(["a".into()]));
    assert_eq!(f.open().load(&tracks[0]).unwrap().unwrap(), b"abcdef");
    f.db.execute("DELETE FROM entries WHERE id=?1", [entry(0)]).unwrap();
    assert_eq!(f.open().cover("a").unwrap().unwrap(), b"art");
    f.cache.clear(CacheKind::Audio).unwrap();
    assert_eq!(counts(&f.db), (0, 0));
    assert!(ordinary.put_audio(&entry(0), b"abc", part, || true));
    assert_eq!(f.open().cover("a").unwrap(), None);
    f.open().save_cover("a", b"new", part.expires).unwrap();
    f.db.execute("UPDATE offline_parts SET expires=0", []).unwrap();
    assert_eq!(f.open().cover("a").unwrap(), None);
    assert!(f.open().cover_ids().unwrap().is_empty());
    assert!(matches!(f.open().save_cover("a", b"late", part.expires), Err(Error::Stale)));
    f.grant.logout_at(&mut f.db, true, unix_now()).unwrap();
    assert_eq!(counts(&f.db), (0, 0));
}

#[test]
fn replacing_cached_audio_preserves_a_fresh_cover_for_the_same_track() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    let ordinary = f.ordinary(&tracks[0]);
    let part = Part { version: [1; 32], size: 3, block: 3, expires: rights().expires };
    let next = Part { version: [2; 32], ..part };
    let first = key(&[&part.version, &0u64.to_le_bytes()]);
    let second = key(&[&next.version, &0u64.to_le_bytes()]);
    assert!(ordinary.put_audio(&first, b"old", part, || true));
    f.open().save_cover("a", b"picture", part.expires).unwrap();
    assert!(ordinary.put_audio(&second, b"new", next, || true));
    assert_eq!(f.cache.audio.get(&first, 3), None);
    assert_eq!(f.open().load(&tracks[0]).unwrap().unwrap(), b"new");
    assert_eq!(f.open().cover("a").unwrap().unwrap(), b"picture");
    f.cache.clear(CacheKind::Audio).unwrap();
    assert_eq!(counts(&f.db), (0, 0));
}

#[test]
fn either_a_pin_or_an_ordinary_copy_keeps_the_cover() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b"]);
    let until = rights().expires;
    for (index, track) in tracks.iter().enumerate() {
        let part = Part { version: [index as u8; 32], size: 3, block: 3, expires: until };
        let entry = key(&[&part.version, &0u64.to_le_bytes()]);
        assert!(f.ordinary(track).put_audio(&entry, b"abc", part, || true));
        f.open().save_cover(&track.id, b"album", until).unwrap();
    }
    let album = f.open().pin(Kind::Album, "blue", "Blue", &tracks).unwrap();
    let single = f.open().pin(Kind::Track, "b", "Two", &tracks[1..]).unwrap();
    f.open().unpin(&album).unwrap();
    assert_eq!(f.open().cover("a").unwrap().unwrap(), b"album");
    let job = f.open().pending().unwrap().remove(0);
    let ranges = Cached::Ranges { track: &tracks[1], version: [1; 32], size: 3, block: 3 };
    f.open().promote(&job, ranges, until, || true).unwrap();
    assert_eq!(counts(&f.db), (2, 1));
    f.cache.clear(CacheKind::All).unwrap();
    assert_eq!(f.open().cover_ids().unwrap(), HashSet::from(["b".into()]));
    assert_eq!(f.open().cover("b").unwrap().unwrap(), b"album");
    f.open().unpin(&single).unwrap();
    assert_eq!(counts(&f.db), (0, 0));
}

#[test]
fn covers_require_the_right_grant_session_and_account_even_for_the_same_track() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "One", &tracks).unwrap();
    f.open().save_cover("a", b"one", rights().expires).unwrap();
    let old = f.grant.clone();
    let cache_only = Rights { pin: false, retain_on_logout: false, ..rights() };
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", cache_only).unwrap();
    assert!(matches!(old.open(&mut f.db, &f.registry, &f.cache.audio, &|| true).cover("a"), Err(Error::Denied)));
    assert_eq!(f.open().cover("a").unwrap(), None);
    assert!(f.open().cover_ids().unwrap().is_empty());
    assert!(matches!(f.open().save_cover("a", b"hidden", rights().expires), Err(Error::Stale)));
    let pin_only = Rights { cache: false, ..rights() };
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", pin_only).unwrap();
    assert_eq!(f.open().cover("a").unwrap().unwrap(), b"one");
    f.registry.sign_out("music", f.grant.digest).unwrap();
    assert!(matches!(f.open().cover("a"), Err(Error::Denied)));
    assert!(matches!(f.open().cover_ids(), Err(Error::Denied)));
    assert!(matches!(f.open().save_cover("a", b"late", rights().expires), Err(Error::Denied)));
    f.grant.logout_at(&mut f.db, true, unix_now()).unwrap();
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-two", rights()).unwrap();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "One", &tracks).unwrap();
    assert_eq!(f.open().cover("a").unwrap(), None);
    f.open().save_cover("a", b"one", rights().expires).unwrap();
    assert_eq!(counts(&f.db), (2, 2));
    f.open().save_cover("a", b"two", rights().expires).unwrap();
    f.registry.sign_out("music", f.grant.digest).unwrap();
    f.grant.logout_at(&mut f.db, false, unix_now()).unwrap();
    assert_eq!(counts(&f.db), (1, 1));
    f.grant = authorize(&mut f.db, &f.registry, "music", "listener-one", rights()).unwrap();
    assert_eq!(f.open().cover("a").unwrap().unwrap(), b"one");
}

#[test]
fn cancelled_or_invalid_artwork_never_replaces_a_saved_cover() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a"]);
    f.open().pin(Kind::Track, "a", "One", &tracks).unwrap();
    let until = rights().expires;
    f.open().save_cover("a", b"original", until).unwrap();
    assert!(matches!(f.open().save_cover("https://example.org", b"bad", until), Err(Error::Invalid)));
    assert!(matches!(f.open().save_cover("a", &[], until), Err(Error::Incomplete)));
    assert!(matches!(f.open().save_cover("a", &vec![0; (2 << 20) + 1], until), Err(Error::Incomplete)));
    assert!(matches!(f.open().save_cover("a", b"expired", unix_now()), Err(Error::Incomplete)));
    let cancel = Cell::new(false);
    let result = f.cache.offline_if(
        &f.registry,
        &f.grant,
        || !cancel.replace(true),
        |store| store.save_cover("a", b"cancelled", until),
    );
    assert!(matches!(result, Err(Error::Stale)));
    cancel.set(false);
    let read = f.cache.offline_if(&f.registry, &f.grant, || !cancel.replace(true), |store| store.cover("a"));
    assert!(matches!(read, Err(Error::Stale)));
    assert_eq!(f.open().cover("a").unwrap().unwrap(), b"original");
    let full = vec![1; 2 << 20];
    f.open().save_cover("a", &full, until).unwrap();
    assert_eq!(f.open().cover("a").unwrap().unwrap(), full);
    assert_eq!(counts(&f.db), (1, 1));
}

#[test]
fn the_artwork_budget_counts_shared_bytes_once_and_never_evicts_audio() {
    let mut f = Fixture::new();
    let tracks = f.tracks(&["a", "b", "c"]);
    f.open().pin(Kind::Album, "blue", "Blue", &tracks).unwrap();
    for job in f.open().pending().unwrap() {
        f.open().save(&job, b"audio", 5, rights().expires).unwrap();
    }
    for id in ["a", "b"] {
        f.open().save_cover(id, b"old", rights().expires).unwrap();
    }
    f.open().save_cover("c", b"new", rights().expires).unwrap();
    artwork::trim(&f.db, 6).unwrap();
    assert_eq!(counts(&f.db), (3, 2));
    artwork::trim(&f.db, 5).unwrap();
    assert_eq!(counts(&f.db), (1, 1));
    assert_eq!(f.open().cover_ids().unwrap(), HashSet::from(["c".into()]));
    assert!(f.open().pending().unwrap().is_empty());
    assert_eq!(f.open().playable(&tracks).unwrap(), [0, 1, 2]);
}
