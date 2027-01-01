//! Keep artwork separate from the URL-free audio metadata. A missing picture must
//! never prevent playback or turn a successful download into a failed one.
use super::{
    ArtworkUrl, Grant, HashMap, HashSet, Instant, Library, Progress, Registry, SourceCache, TrackMetadata, Worker,
};
use crate::main_window::source::artwork;

impl Library {
    fn missing_covers(&self) -> impl Iterator<Item = &String> {
        self.lists
            .iter()
            .flat_map(|(_, tracks)| tracks)
            .chain(&self.available)
            .filter(|t| !t.offline_placeholder() && !self.covers.contains(&t.id))
            .map(|t| &t.id)
    }

    pub(crate) fn needs_covers(&self) -> bool {
        self.cover_lookup && self.missing_covers().next().is_some()
    }
}

impl Worker {
    // A cached recording can be pinned after disconnecting. Keep its existing
    // picture with it when the ordinary LRU eventually evicts the audio.
    pub(super) fn pin_cached_covers(
        &self,
        db: &Registry,
        grant: &Grant,
        ids: &HashSet<String>,
        library: &Library,
        active: impl Fn() -> bool,
    ) {
        if ids.is_disjoint(&library.covers) {
            return;
        }
        let Some(cache) = SourceCache::new(db, &self.source.0, self.source.1, &self.media, honeyamp_i18n::locale())
        else {
            return;
        };
        let _ = self.media.offline_if(db, grant, &active, |store| {
            let saved = store.cover_ids()?;
            for id in ids.intersection(&library.covers) {
                if !active() {
                    break;
                }
                if !saved.contains(id)
                    && let Ok(Some((bytes, expires))) = store.cached_cover(&cache, id)
                {
                    let _ = store.save_cover(id, &bytes, expires);
                }
            }
            Ok(())
        });
    }

    /// Older libraries have no artwork associations. Use the provider's metadata
    /// endpoint, never a playback request, for already complete recordings.
    pub(super) fn fill_covers(
        &mut self,
        access: (&Registry, &Grant),
        library: &mut Library,
        only: Option<&HashSet<String>>,
        automatic: bool,
        active: &impl Fn() -> bool,
        report: &impl Fn(Progress),
    ) {
        let (db, grant) = access;
        let mut seen = HashSet::new();
        let wanted = library.missing_covers().filter(|id| only.is_none_or(|ids| ids.contains(*id)) && seen.insert(*id));
        let mut missing = Vec::new();
        let mut groups = HashMap::<ArtworkUrl, Vec<String>>::new();
        for id in wanted {
            if let Some(url) = self.artwork.remove(id) {
                groups.entry(url).or_default().push(id.clone());
            } else if self.batched && (!automatic || missing.len() < 24) {
                missing.push(id.clone());
            }
        }
        let (provider, digest) = &self.source;
        for batch in missing.chunks(24) {
            if !active() {
                return;
            }
            self.host.0.started = Instant::now();
            let Ok(reply) = db.batch_metadata_at(provider, *digest, self.session, batch, false, &mut self.host) else {
                break;
            };
            for (id, value) in batch.iter().zip(reply) {
                if let Some(TrackMetadata::Remote { stream }) = value
                    && let Some(url) = stream.artwork
                {
                    groups.entry(url).or_default().push(id.clone());
                }
            }
        }
        let total = groups.len();
        for (done, (url, tracks)) in groups.into_iter().enumerate() {
            if !active() {
                break;
            }
            if !automatic {
                report(Progress::Covers { done, total });
            }
            let image = artwork::for_offline(&self.source, &url, || {
                active() && db.session_epoch(provider, *digest).ok() == Some(self.session)
            });
            let (bytes, expires) = match image {
                Ok(Some(image)) => image,
                Ok(None) => continue,
                Err(_) => break, // Stop this pass on a provider rate limit.
            };
            for id in tracks {
                if !active() {
                    return;
                }
                if self.media.offline_if(db, grant, active, |store| store.save_cover(&id, &bytes, expires)).is_ok() {
                    library.covers.insert(id);
                }
            }
        }
    }
}
