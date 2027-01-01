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

#[derive(Default)]
struct Requests {
    groups: HashMap<ArtworkUrl, Vec<String>>,
    missing: Vec<String>,
}

impl Requests {
    fn plan<'a>(ids: impl Iterator<Item = &'a String>, known: &mut HashMap<String, ArtworkUrl>, batched: bool) -> Self {
        let mut requests = Self::default();
        let mut seen = HashSet::new();
        for id in ids.filter(|id| seen.insert(*id)) {
            if let Some(url) = known.remove(id) {
                requests.groups.entry(url).or_default().push(id.clone());
            } else if batched {
                requests.missing.push(id.clone());
            }
        }
        requests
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
        let wanted = library.missing_covers().filter(|id| only.is_none_or(|ids| ids.contains(*id)));
        let Requests { mut groups, missing } = Requests::plan(wanted, &mut self.artwork, self.batched);
        let (provider, digest) = &self.source;
        // The limit applies to one provider call. Stopping after the first page
        // strands older recordings behind entries that never have a picture.
        for batch in missing.chunks(super::METADATA_BATCH) {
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

#[test]
fn older_artwork_requests_continue_across_metadata_batches_and_skip_duplicates() {
    let ids: Vec<_> = (0..51).map(|id| id.to_string()).collect();
    let requests = Requests::plan(ids.iter().chain(&ids), &mut HashMap::new(), true);
    let mut batches = requests.missing.chunks(super::METADATA_BATCH);
    assert_eq!(batches.next().unwrap(), &ids[..24]);
    assert_eq!(batches.next().unwrap(), &ids[24..48]);
    assert_eq!(batches.next().unwrap(), &ids[48..]);
    assert!(batches.next().is_none());
    assert!(Requests::plan(ids.iter(), &mut HashMap::new(), false).missing.is_empty());
}
