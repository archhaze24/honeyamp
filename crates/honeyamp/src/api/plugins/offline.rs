//! Offline access is tied to the selected package and sign-in. All database
//! and provider calls run on a worker, with no network fallback on local reads.

use super::{BrowseHost, Directory, PlayerHost, Remote, SourceId, batch_metadata, open_registry};
use gpui::App;
use honeyamp_core::{
    media_cache::{MediaCache, SourceCache},
    net::offline::{Error, Grant, Pin, Refresh, Restriction, Result},
};
use honeyamp_plugins::{
    Registry,
    source::{ArtworkUrl, Item, Kind, Playback, Reply, Request, TrackMetadata},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

mod artwork;

const METADATA_BATCH: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Progress {
    Tracks { ready: usize, total: usize },
    Covers { done: usize, total: usize },
    Lyrics { done: usize, total: usize },
}

pub(crate) struct LogoutChoice {
    pub(crate) can_keep: bool,
    pub(crate) reply: std::sync::mpsc::Sender<bool>,
}

/// Wake both search windows when a download, cache trim or access check finishes.
pub(crate) struct Changed(pub(crate) SourceId);

impl gpui::Global for Changed {}

/// Offline reads never contact the provider, even if the network is available.
pub(crate) fn cover(media: &MediaCache, source: &SourceId, session: u64, id: &str) -> Option<Vec<u8>> {
    covers(media, source, session, &[id])?.pop().flatten()
}

/// Album rows often repeat one image. Decode it once in each visible batch,
/// after releasing the audio store.
pub(crate) fn thumbnails(
    media: &MediaCache,
    source: &SourceId,
    session: u64,
    ids: &[&str],
    side: u32,
) -> Option<Vec<Option<Arc<gpui::RenderImage>>>> {
    let mut decoded = HashMap::new();
    let images = covers(media, source, session, ids)?.into_iter().map(|bytes| {
        decoded.entry(bytes?).or_insert_with_key(|data| crate::backend::playlist_image(data, side)).clone()
    });
    Some(images.collect())
}

fn covers(media: &MediaCache, source: &SourceId, session: u64, ids: &[&str]) -> Option<Vec<Option<Vec<u8>>>> {
    let db = open_registry().ok()?;
    let grant = media.resume_offline(&db, &source.0, source.1).ok()?;
    if grant.session() != session {
        return None;
    }
    let cache = SourceCache::new(&db, &source.0, source.1, media, honeyamp_i18n::locale());
    media
        .offline(&db, &grant, |store| {
            ids.iter()
                .map(|id| {
                    if let Some(bytes) = store.cover(id)? {
                        return Ok(Some(bytes));
                    }
                    let Some(cache) = &cache else { return Ok(None) };
                    Ok(store.cached_cover(cache, id)?.map(|(bytes, _)| bytes))
                })
                .collect()
        })
        .ok()
}

pub(crate) struct Library {
    pub(crate) covers: HashSet<String>,
    pub(crate) lists: Vec<(Pin, Vec<Remote>)>,
    pub(crate) available: Vec<Remote>,
    pub(crate) can_pin: bool,
    pub(crate) cover_lookup: bool,
    pub(crate) pending: HashSet<String>,
    pub(crate) restrictions: HashMap<String, Restriction>,
    pub(crate) valid_until: u64,
}

impl Library {
    /// Only recordings the listener chose to keep may trigger a background
    /// lyric lookup. The regular cache also contains recent listening history.
    fn kept_tracks(&self, only: Option<&HashSet<String>>) -> impl Iterator<Item = &Remote> {
        let kept: HashSet<_> = self.lists.iter().flat_map(|(_, tracks)| tracks.iter().map(|t| &t.id)).collect();
        self.available.iter().filter(move |t| kept.contains(&t.id) && only.is_none_or(|ids| ids.contains(&t.id)))
    }
}

pub(crate) enum Change {
    Keep(Box<Item>),
    Remove(Pin),
    Update,
    Reconnect,
    Resume,
    // Resume optional work after more urgent changes, without refreshing the
    // playlist or starting a second audio transfer.
    Metadata { only: Option<HashSet<String>>, automatic: bool },
}

impl Change {
    pub(crate) fn automatic(&self) -> bool {
        matches!(self, Self::Reconnect | Self::Resume | Self::Metadata { automatic: true, .. })
    }
}

pub(crate) struct Outcome {
    pub(crate) library: Library,
    pub(crate) offer: bool,
    pub(crate) failed: bool,
    pub(crate) restricted: bool,
    pub(crate) deferred: Option<Change>,
}

impl Directory {
    fn offline_session(&self, source: &SourceId) -> Option<(u64, Arc<AtomicBool>)> {
        if !self.offline_provider || self.source.as_ref() != Some(source) {
            return None;
        }
        let session = self.session(&source.0, source.1)?;
        Some((session, self.source_scope.clone()))
    }
}

fn session(source: &SourceId, cx: &App) -> Option<(u64, Arc<AtomicBool>)> {
    if crate::main_window::setup::plugin_network(cx).server(&source.0).is_some() {
        return None;
    }
    cx.try_global::<Directory>()?.offline_session(source)
}

pub(crate) fn supported(source: &SourceId, cx: &App) -> bool {
    session(source, cx).is_some()
}

#[test]
fn loading_the_local_library_during_sign_in_does_not_cancel_offline_access() {
    let source = ("music".to_owned(), [1; 32]);
    let mut directory = Directory { offline_provider: true, source: Some(source.clone()), ..Default::default() };
    assert!(directory.offline_session(&source).is_none());
    directory.approved.insert(source.0.clone(), (source.1, 7));
    let (session, scope) = directory.offline_session(&source).unwrap();
    assert_eq!(session, 7);
    directory.changes.invalidate();
    assert!(!scope.load(Ordering::Acquire));
    directory.invalidate_source();
    assert!(scope.load(Ordering::Acquire));
    directory.source = None;
    assert!(directory.offline_session(&source).is_none());
}

pub(crate) fn read(source: &SourceId, cx: &mut App) -> impl FnOnce() -> Option<Library> + Send + 'static {
    let worker = Worker::new(source, cx);
    move || {
        let job = worker?;
        let db = open_registry().ok()?;
        let grant = job.resume(&db).ok()?;
        job.snapshot(&db, &grant).ok()
    }
}

pub(crate) struct Worker {
    source: SourceId,
    session: u64,
    media: MediaCache,
    lyrics: Option<honeyamp_core::player::OfflineLyrics>,
    pub(crate) stop_metadata: Arc<AtomicBool>,
    host: BrowseHost,
    batched: bool,
    // These are short-lived provider URLs. Only decoded, cacheable images can be saved.
    artwork: HashMap<String, ArtworkUrl>,
}

impl Worker {
    pub(crate) fn new(source: &SourceId, cx: &mut App) -> Option<Self> {
        let (session, scope) = session(source, cx)?;
        Some(Self {
            source: source.clone(),
            session,
            media: crate::player::with(cx, |p, _| p.media_cache())?,
            lyrics: crate::player::with(cx, |p, _| p.offline_lyrics()),
            stop_metadata: Arc::default(),
            host: BrowseHost(PlayerHost::with_scope(cx, scope)),
            batched: batch_metadata(source, cx),
            artwork: HashMap::new(),
        })
    }

    pub(crate) fn discover(mut self, verify: bool) -> Option<Library> {
        let db = open_registry().ok()?;
        let grant = if verify && self.host.0.online.allowed() {
            self.access(&db, None).ok()?
        } else {
            self.resume(&db).ok()?
        };
        self.snapshot(&db, &grant).ok()
    }

    fn resume(&self, db: &Registry) -> Result<Grant> {
        let grant = self.media.resume_offline(db, &self.source.0, self.source.1)?;
        if grant.session() != self.session {
            return Err(Error::Denied);
        }
        Ok(grant)
    }

    fn snapshot(&self, db: &Registry, grant: &Grant) -> Result<Library> {
        self.media.offline(db, grant, |store| {
            let (available, valid_until) = store.available_until()?;
            let mut lists = Vec::new();
            for pin in store.pins()? {
                let tracks = store.tracks(&pin)?;
                lists.push((pin, tracks));
            }
            let jobs = store.pending()?;
            let pending = jobs.iter().map(|job| job.track.id.clone()).collect();
            let restrictions = jobs.into_iter().filter_map(|job| Some((job.track.id, job.restriction?))).collect();
            let mut covers = store.cover_ids().unwrap_or_default();
            if available.iter().any(|t| !covers.contains(&t.id))
                && let Some(cache) =
                    SourceCache::new(db, &self.source.0, self.source.1, &self.media, honeyamp_i18n::locale())
            {
                covers.extend(store.cached_cover_ids(&cache).unwrap_or_default());
            }
            Ok(Library {
                lists,
                available,
                covers,
                can_pin: grant.rights().pin,
                cover_lookup: self.batched,
                pending,
                restrictions,
                valid_until,
            })
        })
    }

    fn access(&mut self, db: &Registry, cancelled: Option<&AtomicBool>) -> Result<Grant> {
        let (id, digest) = &self.source;
        let scope = self.host.0.scope.clone();
        let network = self.host.0.online.clone();
        let current = || {
            !cancelled.is_some_and(|job| job.load(Ordering::Acquire))
                && !scope.load(Ordering::Acquire)
                && network.allowed()
        };
        self.media.verify_offline(db, id, *digest, self.session, current, || {
            self.host.0.started = Instant::now();
            db.offline_access_at(id, *digest, self.session, &mut self.host)
        })
    }

    // Each playlist commits separately. Keep its revision pair even if a later operation fails.
    pub(crate) fn run(
        &mut self,
        change: Change,
        cancelled: Arc<AtomicBool>,
        refreshed: &mut Vec<(Pin, Pin)>,
        report: impl Fn(Progress),
    ) -> Result<Outcome> {
        let db = open_registry().map_err(|_| Error::Denied)?;
        let automatic = change.automatic();
        let network = self.host.0.online.clone();
        let metadata_only = matches!(change, Change::Metadata { .. });
        let grant = if metadata_only || matches!(change, Change::Remove(_)) || !network.allowed() {
            self.resume(&db)?
        } else if matches!(change, Change::Update | Change::Reconnect) {
            self.access(&db, Some(&cancelled))?
        } else {
            self.resume(&db).or_else(|_| self.access(&db, Some(&cancelled)))?
        };
        let scope = self.host.0.scope.clone();
        let current = scope.clone();
        let available = || !cancelled.load(Ordering::Acquire) && !current.load(Ordering::Acquire);
        let active = {
            let cancel = cancelled.clone();
            move || {
                !cancel.load(Ordering::Acquire)
                    && !scope.load(Ordering::Acquire)
                    && network.allowed()
                    && (!automatic || !network.saving_data())
            }
        };
        let manual = matches!(change, Change::Update);
        let mut promote = false;
        let mut offer = false;
        let mut failed = false;
        let mut restricted = false;
        let mut only = None;
        match change {
            Change::Remove(pin) => {
                self.media.offline_if(&db, &grant, available, |store| store.unpin(&pin))?;
                return Ok(Outcome { library: self.snapshot(&db, &grant)?, offer, failed, restricted, deferred: None });
            }
            Change::Keep(item) => {
                if !grant.rights().pin {
                    return Err(Error::Denied);
                }
                let cached = if item.kind == Kind::Track {
                    self.media
                        .offline(&db, &grant, |store| Ok(store.available()?.into_iter().find(|t| t.id == item.id)))?
                } else {
                    None
                };
                let tracks = if let Some(track) = cached {
                    promote = true;
                    if let Some(url) = item.artwork.as_ref() {
                        self.artwork.insert(item.id.clone(), url.clone());
                    }
                    vec![track]
                } else {
                    self.resolve(&db, item.kind, &item.id, Some(&item), &active)?
                };
                if !available() || !promote && !active() {
                    return Err(Error::Stale);
                }
                self.media.offline_if(
                    &db,
                    &grant,
                    || available() && (promote || active()),
                    |store| store.pin(item.kind, &item.id, &item.title, &tracks),
                )?;
                only = Some(tracks.into_iter().map(|t| t.id).collect::<HashSet<_>>());
            }
            Change::Metadata { only: ids, .. } => only = ids,
            Change::Update | Change::Reconnect | Change::Resume => {
                let online = &self.host.0.online;
                match self.media.offline(&db, &grant, |store| {
                    store.reconnect(online.allowed(), automatic && online.saving_data())
                })? {
                    Refresh::None => {}
                    Refresh::Offer(_) => offer = true,
                    Refresh::Automatic(lists) => {
                        for pin in lists {
                            if !active() {
                                break;
                            }
                            let Ok(tracks) = self.resolve(&db, pin.kind, &pin.id, None, &active) else {
                                failed = true;
                                continue;
                            };
                            if !active() {
                                break;
                            }
                            match self
                                .media
                                .offline_if(&db, &grant, &active, |store| store.refresh(&pin, &pin.title, &tracks))
                            {
                                Ok(updated) => refreshed.push((pin, updated)),
                                Err(Error::Invalid) => failed = true,
                                Err(e) => return Err(e),
                            }
                        }
                    }
                }
            }
        }
        if !metadata_only && (active() || promote) {
            let mut jobs = self.media.offline(&db, &grant, |store| store.pending())?;
            if let Some(ids) = &only {
                jobs.retain(|job| ids.contains(&job.track.id));
            }
            // Count distinct recordings. A repeat in a playlist uses the same local copy.
            let total = only.as_ref().map_or(jobs.len(), HashSet::len);
            let mut ready = total.saturating_sub(jobs.len());
            if total > 0 && (!automatic || jobs.iter().any(|job| job.restriction.is_none())) {
                report(Progress::Tracks { ready, total });
            }
            for mut job in jobs {
                if !available() || !promote && !active() {
                    failed |= !automatic;
                    break;
                }
                if automatic && job.restriction.is_some() {
                    // A later stream may have populated the cache. Use it without
                    // asking for a response the service already declined to store.
                    self.media.offline_if(&db, &grant, &active, |store| store.promote_cached(&job, &cancelled))?;
                    continue;
                }
                if job.needs_metadata() {
                    if !manual {
                        failed = true;
                        continue;
                    }
                    let row = item(&job.track);
                    let Ok(mut tracks) = self.resolve(&db, Kind::Track, &row.id, Some(&row), &active) else {
                        failed = true;
                        continue;
                    };
                    let Some(track) = tracks.pop().filter(|_| active()) else {
                        failed = true;
                        continue;
                    };
                    let Ok(updated) =
                        self.media.offline_if(&db, &grant, &active, |store| store.supply_metadata(&job, track))
                    else {
                        failed = true;
                        continue;
                    };
                    job = updated;
                }
                match self.media.download_offline(&grant, &job, active.clone(), cancelled.clone()) {
                    Ok(()) => {
                        ready += 1;
                        report(Progress::Tracks { ready, total });
                    }
                    Err(Error::Restricted(reason)) => {
                        self.media.offline_if(&db, &grant, &active, |store| store.record_restriction(&job, reason))?;
                        restricted = true;
                    }
                    Err(_) => failed = true,
                }
            }
        }
        let mut library = self.snapshot(&db, &grant)?;
        // A dropped connection can skip the download loop entirely. Never
        // signal completion while one of the requested tracks is still missing.
        if let Some(only) = &only
            && !metadata_only
        {
            failed |= !library.pending.is_disjoint(only) && !restricted;
            self.pin_cached_covers(&db, &grant, only, &library, available);
        } else if manual {
            failed |= !library.pending.is_empty() && !restricted;
        }
        let stop_metadata = self.stop_metadata.clone();
        let idle = || !stop_metadata.load(Ordering::Acquire);
        // Keep the short-lived cover URLs for an explicit save. Background
        // repair can yield between requests and recover URLs from the service.
        let covers = || active() && (!automatic || idle());
        if covers() && (!metadata_only || automatic) {
            self.fill_covers((&db, &grant), &mut library, only.as_ref(), automatic, &covers, &report);
        }
        if active()
            && idle()
            && !library.lists.is_empty()
            && let Some(lyrics) = &self.lyrics
        {
            lyrics.save(
                library.kept_tracks(only.as_ref()),
                automatic,
                // Interrupt even a long provider cooldown when the next
                // recording is requested or the whole batch is stopped.
                stop_metadata.clone(),
                || active() && idle() && self.media.check_offline(&db, &grant).is_ok(),
                |done, total| report(Progress::Lyrics { done, total }),
            );
        }
        offer |= !metadata_only
            && automatic
            && self.host.0.online.saving_data()
            && library.pending.len() > library.restrictions.len();
        let deferred = (active() && !idle()).then_some(Change::Metadata { only, automatic });
        Ok(Outcome { library, offer, failed, restricted, deferred })
    }

    // Preserve every occurrence, even if a playlist uses one recording twice. Commit
    // only after the last page. A failed refresh must not truncate an existing pin.
    fn resolve(
        &mut self,
        db: &Registry,
        kind: Kind,
        id: &str,
        single: Option<&Item>,
        active: &impl Fn() -> bool,
    ) -> Result<Vec<Remote>> {
        let (provider, digest) = &self.source;
        let mut rows = Vec::new();
        let mut cover = single.and_then(|item| item.artwork.clone());
        match kind {
            Kind::Track => rows.push(single.ok_or(Error::Invalid)?.clone()),
            Kind::Album | Kind::Playlist => {
                let mut cursors = HashSet::new();
                let mut cursor = None;
                loop {
                    if !active() {
                        return Err(Error::Stale);
                    }
                    let request = Request::Detail { id: id.into(), cursor };
                    self.host.0.started = Instant::now();
                    let Ok(Reply::Page(page)) =
                        db.invoke_source_at(provider, *digest, self.session, &request, &mut self.host)
                    else {
                        return Err(Error::Incomplete);
                    };
                    if page.form.is_some()
                        || page.items.iter().any(|row| row.kind != Kind::Track)
                        || page.subject.as_ref().is_some_and(|s| s.id != id || s.kind != kind)
                        || !page.queue_ids.is_empty() && page.items.len() != page.queue_ids.len()
                    {
                        return Err(Error::Incomplete);
                    }
                    if kind == Kind::Album && cover.is_none() {
                        cover = page.heading.and_then(|heading| heading.artwork);
                    }
                    rows.extend(page.items);
                    let Some(next) = page.next_cursor else { break };
                    if !cursors.insert(next.clone()) || cursors.len() > 4096 || rows.len() > 100_000 {
                        return Err(Error::Incomplete);
                    }
                    cursor = Some(next);
                }
            }
            _ => return Err(Error::Invalid),
        }

        let mut missing = Vec::new();
        let mut seen = HashSet::new();
        let mut tracks = HashMap::new();
        for row in &mut rows {
            if let Some(metadata) = row.queue_metadata.take() {
                tracks.insert(row.id.clone(), *metadata);
            } else if seen.insert(&row.id) {
                missing.push(row.id.clone());
            }
        }
        missing.retain(|id| !tracks.contains_key(id));
        for batch in missing.chunks(if self.batched { METADATA_BATCH } else { 1 }) {
            if !active() {
                return Err(Error::Stale);
            }
            self.host.0.started = Instant::now();
            if self.batched {
                let reply = db
                    .batch_metadata_at(provider, *digest, self.session, batch, false, &mut self.host)
                    .map_err(|_| Error::Incomplete)?;
                for (id, value) in batch.iter().zip(reply) {
                    if let Some(TrackMetadata::Remote { stream }) = value {
                        tracks.insert(id.clone(), *stream);
                    }
                }
            } else {
                let reply = db
                    .resolve_queued_at(provider, *digest, self.session, &batch[0], &mut self.host)
                    .map_err(|_| Error::Incomplete)?;
                if let Playback::Remote { stream } = reply {
                    tracks.insert(batch[0].clone(), stream.as_ref().into());
                }
            }
        }
        rows.into_iter()
            .map(|row| {
                let explicit = row.explicit;
                let image = row.artwork.clone();
                let mut track = if let Some(metadata) = tracks.get(&row.id) {
                    Remote::from_metadata(provider.clone(), *digest, row.id, metadata.clone())
                } else if kind != Kind::Track {
                    Remote::unavailable_offline(provider.clone(), *digest, row)
                } else {
                    return Err(Error::Incomplete);
                };
                track.explicit = explicit;
                if let Some(url) =
                    track.artwork.take().or(image).or_else(|| (kind == Kind::Album).then(|| cover.clone()).flatten())
                {
                    self.artwork.insert(track.id.clone(), url);
                }
                Ok(track.in_session(self.session))
            })
            .collect()
    }
}

/// A local result has no service actions, related links or remote artwork.
pub(crate) fn item(track: &Remote) -> Item {
    Item {
        subtitle: Some(
            [track.artist.as_str(), track.album.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
        ),
        artist_id: None,
        album_id: None,
        liked: None,
        actions: Some(Vec::new()),
        ..crate::main_window::source::stream_item(track)
    }
}
