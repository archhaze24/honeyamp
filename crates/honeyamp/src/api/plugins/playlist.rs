//! Resolve playlist references off the UI thread, independently of the active source tab.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use gpui::App;
use honeyamp_core::store::PlaylistTrack;
use honeyamp_plugins::{Registry, source};

use super::{BrowseHost, Directory, PlayerHost, open_registry};

// A short service response leaves less Wasm fuel for building the playlist
// than a full catalog response. Keep each lookup within that smaller budget.
const METADATA_BATCH: usize = 24;

// Each directory snapshot owns its own cache. Updates and changes to grants
// detach outstanding lookups, so they cannot populate the next snapshot.
pub(super) type MetadataCache = std::sync::Arc<std::sync::Mutex<BTreeMap<(String, String), PlaylistTrack>>>;

struct Lookup {
    host: BrowseHost,
    enabled: super::Approved,
    batched: BTreeSet<String>,
    cache: MetadataCache,
}

#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    Collection,
    Preview,
    Play,
    Api,
}

impl Lookup {
    fn new(cx: &App) -> Self {
        let directory = cx.try_global::<Directory>();
        Self {
            host: BrowseHost(PlayerHost::new(cx)),
            enabled: directory.map(|d| d.approved.clone()).unwrap_or_default(),
            batched: directory.map(|d| d.batched.clone()).unwrap_or_default(),
            cache: directory.map(|d| d.metadata.clone()).unwrap_or_default(),
        }
    }

    fn key(&self, track: &PlaylistTrack) -> Option<(String, String)> {
        match track {
            PlaylistTrack::Local(_) => None,
            PlaylistTrack::Stream(t)
                if self
                    .enabled
                    .get(&t.provider)
                    .is_some_and(|(digest, session)| *digest == t.digest && Some(*session) == t.session) =>
            {
                None
            }
            PlaylistTrack::Stream(t) => Some((t.provider.clone(), t.id.clone())),
            PlaylistTrack::Provider { provider, id } => Some((provider.clone(), id.clone())),
        }
    }

    fn resolve(
        &mut self,
        tracks: &mut [PlaylistTrack],
        purpose: Purpose,
        open: impl FnOnce() -> Result<Registry, String>,
        cancelled: impl Fn() -> bool,
    ) -> bool {
        let mut missing = BTreeMap::<String, BTreeMap<String, Vec<usize>>>::new();
        {
            let cache = self.cache.lock().expect("playlist metadata");
            for (index, track) in tracks.iter_mut().enumerate() {
                let Some(key) = self.key(track) else { continue };
                if let Some(resolved) = cache.get(&key) {
                    *track = resolved.clone();
                } else {
                    missing.entry(key.0).or_default().entry(key.1).or_default().push(index);
                }
            }
        }
        if missing.is_empty() {
            return true;
        }
        let Ok(db) = open() else { return false };
        let mut complete = true;
        for (provider, indexes) in missing {
            let Some(&(digest, session)) = self.enabled.get(&provider) else {
                complete = false;
                continue;
            };
            let ids: Vec<_> = indexes.keys().cloned().collect();
            let batched = self.batched.contains(&provider);
            for batch in ids.chunks(if batched { METADATA_BATCH } else { 1 }) {
                if cancelled() || (!complete && purpose != Purpose::Preview) {
                    return false;
                }
                // Socket calls share the caller's deadline. In the player each
                // provider request has a fresh budget, even for legacy sources.
                if purpose != Purpose::Api {
                    self.host.0.started = Instant::now();
                } else if self.host.0.started.elapsed() >= Duration::from_secs(6) {
                    return false;
                }
                let result = if batched {
                    db.batch_metadata_at(
                        &provider,
                        digest,
                        session,
                        batch,
                        purpose == Purpose::Collection,
                        &mut self.host,
                    )
                } else {
                    db.resolve_queued_at(&provider, digest, session, &batch[0], &mut self.host).map(|reply| {
                        vec![Some(match reply {
                            source::Playback::Unavailable { .. } => return vec![None],
                            source::Playback::Local { track_key } => source::TrackMetadata::Local { track_key },
                            source::Playback::Remote { stream } => {
                                source::TrackMetadata::Remote { stream: Box::new(stream.as_ref().into()) }
                            }
                        })]
                    })
                };
                let Ok(items) = result else {
                    if purpose != Purpose::Preview {
                        return false;
                    }
                    complete = false;
                    continue;
                };
                let mut cache = self.cache.lock().expect("playlist metadata");
                for (id, reply) in batch.iter().zip(items) {
                    let track = match reply {
                        Some(source::TrackMetadata::Local { track_key }) => {
                            let Ok(key) = track_key.parse() else { return false };
                            PlaylistTrack::Local(key)
                        }
                        Some(source::TrackMetadata::Remote { stream }) => {
                            let remote = honeyamp_core::net::playback::Remote::from_metadata(
                                provider.clone(),
                                digest,
                                id.clone(),
                                *stream,
                            );
                            PlaylistTrack::Stream(remote.in_session(session).into())
                        }
                        None => {
                            if purpose != Purpose::Collection {
                                complete = false;
                            }
                            continue;
                        }
                    };
                    for &index in &indexes[id] {
                        tracks[index] = track.clone();
                    }
                    if cache.len() >= 8192 {
                        cache.pop_first();
                    }
                    cache.insert((provider.clone(), id.clone()), track);
                }
            }
        }
        complete
    }
}

/// Global search can reuse local artwork without invoking a plugin.
pub(crate) fn cached_playlist_tracks(cx: &App) -> impl Fn(&mut [honeyamp_core::store::PlaylistEntry]) + Send + use<> {
    let cache = cx.try_global::<Directory>().map(|d| d.metadata.clone());
    move |entries| {
        let Some(cache) = &cache else { return };
        let cache = cache.lock().expect("playlist metadata");
        for entry in entries {
            let (provider, id) = match &entry.track {
                PlaylistTrack::Provider { provider, id } => (provider, id),
                PlaylistTrack::Stream(item) => (&item.provider, &item.id),
                PlaylistTrack::Local(_) => continue,
            };
            if let Some(track) = cache.get(&(provider.clone(), id.clone())) {
                entry.track = track.clone();
            }
        }
    }
}

/// Skip unavailable tracks when extending a liked collection.
pub(crate) fn collection_resolver(
    cx: &App,
    task: std::sync::Weak<()>,
) -> impl FnOnce(Vec<PlaylistTrack>) -> Option<Vec<PlaylistTrack>> + Send + use<> {
    let mut lookup = Lookup::new(cx);
    move |mut tracks| {
        lookup.resolve(&mut tracks, Purpose::Collection, open_registry, || task.strong_count() == 0).then_some(tracks)
    }
}

/// Keep unknown rows intact for display. Only explicit playback requires all rows.
pub(crate) fn playlist_preview(
    cx: &App,
    task: std::sync::Weak<()>,
) -> impl FnOnce(Vec<PlaylistTrack>) -> Vec<PlaylistTrack> + Send + use<> {
    let mut lookup = Lookup::new(cx);
    move |mut tracks| {
        lookup.resolve(&mut tracks, Purpose::Preview, open_registry, || task.strong_count() == 0);
        tracks
    }
}

// Keep the grants behind local results too. Once resolved, those rows have
// no provider field to check when an earlier queue command finishes.
pub(crate) struct PlaylistGrants(super::Approved);

impl PlaylistGrants {
    pub(crate) fn valid(&self, cx: &App) -> bool {
        self.matches(cx.try_global::<Directory>())
    }

    fn matches(&self, current: Option<&Directory>) -> bool {
        self.0.iter().all(|(id, grant)| current.and_then(|d| d.approved.get(id)) == Some(grant))
    }
}

pub(crate) fn playlist_resolver(
    cx: &App,
    origin: crate::dispatch::Origin,
    cancelled: impl Fn() -> bool + Send + 'static,
) -> impl FnOnce(Vec<PlaylistTrack>) -> Option<(Vec<PlaylistTrack>, PlaylistGrants)> + Send + 'static {
    let mut lookup = Lookup::new(cx);
    let purpose = if origin == crate::dispatch::Origin::Remote { Purpose::Api } else { Purpose::Play };
    move |mut tracks| {
        let mut grants = BTreeMap::new();
        for track in &tracks {
            if let PlaylistTrack::Stream(stream) = track {
                grants.insert(stream.provider.clone(), *lookup.enabled.get(&stream.provider)?);
            } else if let Some((id, _)) = lookup.key(track) {
                let grant = *lookup.enabled.get(&id)?;
                grants.insert(id, grant);
            }
        }
        lookup.resolve(&mut tracks, purpose, open_registry, cancelled).then_some((tracks, PlaylistGrants(grants)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{host, music_package};
    use super::*;
    use serde_json::{Value, json};

    fn provider(id: &str) -> PlaylistTrack {
        PlaylistTrack::Provider { provider: "music".into(), id: id.into() }
    }

    fn setup(version: &str, reply: Value) -> (Lookup, Registry) {
        let mut db = Registry::open(":memory:".as_ref()).unwrap();
        let package = music_package(version, reply);
        db.install(&package, "local").unwrap();
        db.approve("music", package.digest()).unwrap();
        let mut lookup = Lookup {
            host: BrowseHost(host()),
            enabled: BTreeMap::from([(
                "music".into(),
                (package.digest(), db.session_epoch("music", package.digest()).unwrap()),
            )]),
            batched: BTreeSet::new(),
            cache: MetadataCache::default(),
        };
        if version == "1.1.0" {
            lookup.batched.insert("music".into());
        }
        (lookup, db)
    }

    #[test]
    fn cold_playlist_resolves_in_windows_and_reuses_all_rows() {
        let row = json!({"stream":{"title":"Night","artist":"Sky","album":"Sea","duration_ms":1000,"extension":"wav"}});
        let (mut lookup, db) = setup("1.1.0", Value::Array(vec![row; 24]));
        let input: Vec<_> = (0..48).rev().map(|n| provider(&format!("song:{n}"))).collect();
        let mut tracks = input.clone();
        assert!(lookup.resolve(&mut tracks, Purpose::Play, || Ok(db), || false));
        for (i, track) in tracks.iter().enumerate() {
            let PlaylistTrack::Stream(remote) = track else { panic!() };
            assert_eq!(remote.id, format!("song:{}", 47 - i));
        }
        let mut again = input;
        assert!(lookup.resolve(&mut again, Purpose::Play, || panic!(), || false));
        assert_eq!(again, tracks);
    }

    #[test]
    fn versions_with_the_same_title_keep_the_requested_ids_and_order() {
        let version =
            |album| json!({"stream":{"title":"Day","artist":"Sky","album":album,"duration_ms":1000,"extension":"wav"}});
        // Metadata requests are sorted and deduplicated by ID.
        let (mut lookup, db) = setup("1.1.0", json!([version("Live"), version("Studio")]));
        let mut tracks = [provider("studio"), provider("live"), provider("studio")];
        assert!(lookup.resolve(&mut tracks, Purpose::Play, || Ok(db), || false));
        let versions = tracks.each_ref().map(|track| {
            let PlaylistTrack::Stream(remote) = track else { panic!() };
            (remote.id.as_str(), remote.album.as_str())
        });
        assert_eq!(versions, [("studio", "Studio"), ("live", "Live"), ("studio", "Studio")]);
    }

    #[test]
    fn a_partial_preview_keeps_occurrences_and_playback_requires_every_row() {
        let stream =
            json!({"stream":{"title":"Day","artist":"Sky","album":"Blue","duration_ms":1000,"extension":"wav"}});
        let (mut lookup, db) = setup("1.1.0", json!([null, stream]));
        let mut tracks = [provider("b"), provider("a"), provider("b")];
        assert!(!lookup.resolve(&mut tracks, Purpose::Preview, || Ok(db), || false));
        assert_eq!(tracks[1], provider("a"));
        assert_eq!(tracks[2], tracks[0]);
        let PlaylistTrack::Stream(remote) = &tracks[0] else { panic!() };
        assert_eq!(remote.id, "b");
        assert_eq!(remote.title, "Day");
        let mut cached = [provider("b")];
        assert!(lookup.resolve(&mut cached, Purpose::Play, || panic!(), || false));
        assert_eq!(cached[0], tracks[0]);
        assert!(!lookup.resolve(&mut tracks, Purpose::Play, || Err("offline".into()), || false));
    }

    #[test]
    fn pending_local_results_require_the_same_provider_grant() {
        let mut current = Directory::default();
        let grants = PlaylistGrants(BTreeMap::from([("music".into(), ([1; 32], 8))]));
        assert!(PlaylistGrants(BTreeMap::new()).matches(None));
        assert!(!grants.matches(Some(&current)));
        current.approved.insert("music".into(), ([1; 32], 8));
        assert!(grants.matches(Some(&current)));
        current.approved.insert("music".into(), ([1; 32], 9));
        assert!(!grants.matches(Some(&current)));
        current.approved.insert("music".into(), ([2; 32], 8));
        assert!(!grants.matches(Some(&current)));
    }

    #[test]
    fn saved_streams_refresh_in_the_new_session_and_then_reuse_the_result() {
        let reply =
            json!([{"stream":{"title":"Current","artist":"Sky","album":"Blue","duration_ms":1000,"extension":"wav"}}]);
        let (mut lookup, db) = setup("1.1.0", reply);
        let (digest, session) = lookup.enabled["music"];
        let mut old = honeyamp_core::net::playback::Remote::from_metadata(
            "music".into(),
            digest,
            "song".into(),
            serde_json::from_value(
                json!({"title":"Previous","artist":"Sky","album":"Blue","duration_ms":1000,"extension":"wav"}),
            )
            .unwrap(),
        );
        old.liked = Some(true);
        old.radio_cursor = Some("old".into());
        let mut tracks = [
            PlaylistTrack::Stream(old.clone().into()),
            PlaylistTrack::Stream(old.in_session(session.wrapping_add(1)).into()),
        ];
        assert!(lookup.resolve(&mut tracks, Purpose::Play, || Ok(db), || false));
        assert_eq!(tracks[0], tracks[1]);
        let PlaylistTrack::Stream(fresh) = &tracks[0] else { panic!() };
        assert_eq!(fresh.session, Some(session));
        assert_eq!(fresh.title, "Current");
        assert_eq!(fresh.liked, None);
        assert!(fresh.radio_cursor.is_none());
        lookup.cache.lock().unwrap().clear();
        assert!(lookup.resolve(&mut tracks, Purpose::Play, || panic!("already current"), || false));
    }

    #[test]
    fn legacy_tracks_have_individual_budgets_and_obey_cancellation() {
        let reply = json!({"track_key":"h:abcdef1234567890abcdef1234567890"});
        let (mut lookup, db) = setup("1.0.0", reply.clone());
        lookup.host.0.started -= Duration::from_secs(8);
        let mut tracks = [provider("a"), provider("b")];
        assert!(lookup.resolve(&mut tracks, Purpose::Preview, || Ok(db), || false));
        assert!(matches!(tracks, [PlaylistTrack::Local(_), PlaylistTrack::Local(_)]));
        for purpose in [Purpose::Api, Purpose::Play, Purpose::Preview] {
            let (mut lookup, db) = setup("1.0.0", reply.clone());
            lookup.host.0.started -= Duration::from_secs(8);
            let mut tracks = [provider("a")];
            assert!(!lookup.resolve(&mut tracks, purpose, || Ok(db), || purpose != Purpose::Api));
            assert_eq!(tracks, [provider("a")]);
        }
    }
}
