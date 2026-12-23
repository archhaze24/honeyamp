//! Resolve a small window of liked tracks as the queue runs low.
use super::*;
use honeyamp_core::{
    net::playback::{QueueContext, QueueList},
    player::{Playback as Status, PlayerState},
    queue::{EntryId, Shuffle},
    store::PlaylistTrack,
};
use std::collections::VecDeque;

const BATCH: usize = 20;
const LOW_WATER: usize = 12;

#[derive(Default)]
struct Pending(Option<Fill>);
impl Global for Pending {}

struct Fill {
    group: Arc<QueueContext>,
    ids: VecDeque<PendingTrack>,
    shuffled: bool,
    request: Option<(u64, Arc<()>)>,
    failed_entry: Option<u64>,
}

#[derive(Debug, PartialEq)]
pub(super) struct PendingTrack {
    position: usize,
    id: String,
    occurrence: usize,
}

pub(crate) fn detail_list(id: &str, session: u64) -> QueueList {
    QueueList { session, id: id.into(), tab: false, section: None, collection: None }
}

// Number rows in source order before shuffling, rotating or batching them.
pub(crate) fn occurrences<'a>(ids: impl Iterator<Item = &'a str>) -> impl Iterator<Item = usize> {
    let mut counts = HashMap::new();
    ids.map(move |id| {
        let next = counts.entry(id).or_insert(0);
        let n = *next;
        *next += 1;
        n
    })
}

pub(super) fn remaining(ids: &[String], rows: &[Item]) -> Vec<PendingTrack> {
    // Unavailable rows may be absent from the playable list. Match each occurrence
    // in sequence so a repeated ID cannot rewind the queue.
    if rows.is_empty() {
        return Vec::new();
    }
    let mut rest = ids.iter();
    for row in rows {
        if !rest.any(|id| id == &row.id) {
            return Vec::new();
        }
    }
    let suffix = rest.as_slice();
    let numbers = occurrences(rows.iter().map(|row| row.id.as_str()).chain(suffix.iter().map(String::as_str)));
    suffix
        .iter()
        .zip(numbers.skip(rows.len()))
        .enumerate()
        .map(|(position, (id, occurrence))| PendingTrack { position, id: id.clone(), occurrence })
        .collect()
}

pub(super) fn queued_entry(
    source: &api::SourceId,
    list: &QueueList,
    rows: &[Item],
    index: usize,
    cx: &mut App,
) -> Option<EntryId> {
    let snapshot = player::with(cx, |p, _| p.snapshot())?;
    if snapshot.state.playing_library.as_ref() != Some(&source.0) {
        return None;
    }
    let tracks = snapshot.state.queue.albums.iter().flat_map(|block| &block.tracks);
    entry(source, list, rows, index, tracks.filter_map(|row| Some((row.entry, row.remote.as_deref()?))))
}

fn entry<'a>(
    source: &api::SourceId,
    list: &QueueList,
    rows: &[Item],
    index: usize,
    mut tracks: impl Iterator<Item = (EntryId, &'a Remote)>,
) -> Option<EntryId> {
    let id = &rows.get(index).filter(|row| row.play && row.kind == Kind::Track)?.id;
    let occurrence = rows[..index].iter().filter(|row| row.play && row.kind == Kind::Track && row.id == *id).count();
    tracks.find_map(|(entry, track)| {
        let (origin, n) = track.queue_origin.as_ref()?;
        (track.provider == source.0
            && track.digest == source.1
            && track.id == *id
            && *n == occurrence
            && **origin == *list)
            .then_some(entry)
    })
}

pub(super) fn schedule(group: Arc<QueueContext>, ids: Vec<PendingTrack>, cx: &mut App) {
    cx.default_global::<Pending>().0 =
        Some(Fill { group, ids: ids.into(), shuffled: false, request: None, failed_entry: None });
}

impl Fill {
    fn finish(&mut self, seed: &Remote, entry: u64, rows: Option<Vec<PlaylistTrack>>) -> Option<Vec<Arc<Remote>>> {
        self.request = None;
        let tracks = rows.and_then(|rows| self.resolve(seed, rows));
        // Retry the same window on the next track, never on every volume change.
        self.failed_entry = tracks.is_none().then_some(entry);
        tracks
    }

    fn resolve(&mut self, seed: &Remote, rows: Vec<PlaylistTrack>) -> Option<Vec<Arc<Remote>>> {
        let count = rows.len();
        let mut tracks = Vec::new();
        for (row, pending) in rows.into_iter().zip(&self.ids) {
            let PlaylistTrack::Stream(mut track) = row else { continue };
            if track.provider != seed.provider || track.digest != seed.digest {
                return None;
            }
            let item = Arc::make_mut(&mut track);
            item.queue_context = Some(self.group.clone());
            item.collection = seed.collection;
            item.queue_origin = seed.queue_origin.as_ref().map(|(list, _)| (list.clone(), pending.occurrence));
            item.liked = Some(true);
            tracks.push(track);
        }
        self.ids.drain(..count);
        Some(tracks)
    }

    fn prepare(&mut self, tail: u64, entry: u64, shuffled: bool) -> bool {
        if self.shuffled != shuffled {
            self.request = None;
            self.shuffled = shuffled;
            if shuffled {
                fastrand::shuffle(self.ids.make_contiguous());
            } else {
                self.ids.make_contiguous().sort_unstable_by_key(|i| i.position);
            }
        }
        if self.request.as_ref().is_some_and(|(id, _)| *id == tail) {
            return false;
        }
        self.request = None;
        !self.ids.is_empty() && self.failed_entry != Some(entry)
    }
}

pub(crate) fn observe(state: &PlayerState, cx: &mut App) {
    let Some(fill) = cx.try_global::<Pending>().and_then(|pending| pending.0.as_ref()) else { return };
    if fill.ids.is_empty() {
        return;
    }
    let end = state.queue.albums.last().and_then(|album| album.tracks.last());
    let target = end.and_then(|row| Some((row.entry.0, row.remote.as_ref()?))).filter(|(_, seed)| {
        seed.queue_context.as_ref().is_some_and(|group| Arc::ptr_eq(group, &fill.group))
            && state.playing_library.as_ref() == Some(&seed.provider)
            && api::stream_available(seed, cx)
    });
    let Some(fill) = cx.default_global::<Pending>().0.as_mut() else { return };
    let (Some((tail, seed)), Some(now)) = (target, &state.now_playing) else {
        fill.request = None;
        return;
    };
    let entry = now.entry.0;
    if fill.prepare(tail, entry, state.shuffle == Shuffle::Tracks)
        && state.playback == Status::Playing
        && state.upcoming_count <= LOW_WATER
    {
        fetch(seed.clone(), tail, entry, 2, cx);
    }
}

fn fetch(seed: Arc<Remote>, tail: u64, entry: u64, skips: usize, cx: &mut App) {
    let Some(fill) = cx.default_global::<Pending>().0.as_mut() else { return };
    let batch: Vec<_> = fill
        .ids
        .iter()
        .take(BATCH)
        .map(|row| PlaylistTrack::Provider { provider: seed.provider.clone(), id: row.id.clone() })
        .collect();
    let token = Arc::new(());
    let task = Arc::downgrade(&token);
    fill.request = Some((tail, token));
    let resolve = api::collection_resolver(cx, task.clone());
    let session = seed.queue_origin.as_ref().map(|(list, _)| ((seed.provider.clone(), seed.digest), list.session));
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                let current =
                    || session.as_ref().is_none_or(|(source, epoch)| api::source_session(source) == Some(*epoch));
                if !current() {
                    return None;
                }
                resolve(batch).filter(|_| current())
            })
            .await;
        cx.update(|cx| {
            if task.upgrade().is_none() {
                return;
            }
            let available = api::stream_available(&seed, cx);
            let Some(fill) = cx.default_global::<Pending>().0.as_mut() else { return };
            let Some(tracks) = fill.finish(&seed, entry, result.filter(|_| available)) else { return };
            if tracks.is_empty() {
                // A whole page may be unavailable. Bound the work even for a broken index.
                if skips > 0 && !fill.ids.is_empty() {
                    fetch(seed, tail, entry, skips - 1, cx);
                } else {
                    fill.failed_entry = Some(entry);
                }
                return;
            }
            player::with(cx, |p, _| {
                p.source_request(PlayerRequest::ContinueLibrary {
                    provider: seed.provider.clone(),
                    digest: seed.digest,
                    tail,
                    tracks,
                })
            });
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{Arc, BATCH, EntryId, Fill, PlaylistTrack, QueueContext, Remote, remaining};
    use serde_json::json;

    fn fill() -> Fill {
        Fill {
            group: Arc::new(QueueContext { name: "Likes".into(), subtitle: None, portrait: None }),
            ids: (0..50)
                .map(|i| super::PendingTrack { position: i, id: format!("track:{i}"), occurrence: 0 })
                .collect(),
            shuffled: false,
            request: None,
            failed_entry: None,
        }
    }

    #[test]
    fn index_skips_unavailable_rows_and_matches_repeated_ids_in_order() {
        let ids = ["a", "missing", "b", "a", "c"].map(String::from);
        let row = |id| serde_json::from_value(json!({"id":id,"kind":"track","title":"Song","play":true})).unwrap();
        assert_eq!(
            remaining(&ids, &[row("a"), row("b"), row("a")]),
            [super::PendingTrack { position: 0, id: "c".into(), occurrence: 0 }]
        );
        assert!(remaining(&ids, &[row("other"), row("a")]).is_empty());
    }

    #[test]
    fn shuffled_continuations_keep_the_original_occurrence_across_batches() {
        let mut fill = fill();
        let ids = ["a", "missing", "a", "a"].map(String::from);
        let row = serde_json::from_value(json!({"id":"a","kind":"track","title":"A","play":true})).unwrap();
        fill.ids = remaining(&ids, &[row]).into();
        fill.ids.make_contiguous().reverse();
        let list = Arc::new(super::detail_list("likes", 7));
        let mut seed = track("a");
        Arc::make_mut(&mut seed).queue_origin = Some((list.clone(), 0));
        for expected in [2, 1] {
            let tracks = fill.resolve(&seed, vec![PlaylistTrack::Stream(seed.clone())]).unwrap();
            assert_eq!(tracks[0].queue_origin, Some((list.clone(), expected)));
        }
    }

    #[test]
    fn queue_edits_and_shuffle_changes_cancel_old_lookups() {
        let mut fill = fill();
        for (tail, shuffled) in [(2, false), (1, true)] {
            let task = Arc::new(());
            let weak = Arc::downgrade(&task);
            fill.request = Some((1, task));
            assert!(!fill.prepare(1, 1, false));
            assert!(fill.prepare(tail, 1, shuffled));
            assert!(weak.upgrade().is_none());
        }
        let removed = fill.ids.drain(..BATCH).map(|row| row.position).collect::<Vec<_>>();
        assert!(fill.prepare(2, 1, false));
        assert_eq!(
            fill.ids.iter().map(|row| row.position).collect::<Vec<_>>(),
            (0..50).filter(|i| !removed.contains(i)).collect::<Vec<_>>()
        );
        fill.failed_entry = Some(1);
        assert!(!fill.prepare(2, 1, false));
        assert!(fill.prepare(2, 2, false));
    }

    #[test]
    fn jump_matches_the_liked_queue_and_the_selected_occurrence() {
        let list =
            Arc::new(super::QueueList { session: 7, id: "album".into(), tab: false, section: None, collection: None });
        let source = ("test".to_owned(), [1; 32]);
        let mut track = Remote::from_metadata(
            source.0.clone(),
            source.1,
            "same".into(),
            serde_json::from_value(json!({
                "artist":"A","album":"B","title":"T","extension":"mp3","duration_ms":1000
            }))
            .unwrap(),
        );
        track.queue_origin = Some((list.clone(), 0));
        let mut other = track.clone();
        other.queue_origin = Some((list.clone(), 1));
        let tracks = [(EntryId(3), &other), (EntryId(2), &track)];
        let row =
            |play| serde_json::from_value(json!({"id":"same","kind":"track","title":"Song","play":play})).unwrap();
        let rows = [row(true), row(false), row(true), row(true)];
        let find = |list: &super::QueueList, index| super::entry(&source, list, &rows, index, tracks.into_iter());
        assert_eq!(find(&list, 0), Some(EntryId(2)));
        assert_eq!(find(&list, 2), Some(EntryId(3)));
        assert_eq!(find(&list, 3), None);
        assert_eq!(find(&super::QueueList { session: 8, ..(*list).clone() }, 0), None);
        assert_eq!(find(&super::QueueList { section: Some("Other".into()), ..(*list).clone() }, 0), None);
        assert_eq!(super::entry(&source, &list, &rows, 0, tracks[..1].iter().copied()), None);
        assert_eq!(super::entry(&("test".into(), [2; 32]), &list, &rows, 0, tracks.into_iter()), None);
    }

    fn track(id: &str) -> Arc<Remote> {
        Arc::new(Remote::from_metadata(
            "test".into(),
            [1; 32],
            id.into(),
            serde_json::from_value(json!({
                "artist":"A","album":"B","title":"T","extension":"mp3","duration_ms":1000
            }))
            .unwrap(),
        ))
    }

    #[test]
    fn stale_digest_rejects_the_whole_window_without_consuming_ids() {
        let mut fill = fill();
        let mut stale = track("track:1");
        Arc::make_mut(&mut stale).digest = [2; 32];
        let rows = vec![PlaylistTrack::Stream(track("track:0")), PlaylistTrack::Stream(stale)];
        assert!(fill.finish(&track("prior"), 7, Some(rows)).is_none());
        assert_eq!(fill.ids, self::fill().ids);
        assert!(!fill.prepare(10, 7, false));
        assert!(fill.prepare(10, 8, false));
    }

    #[test]
    fn large_collections_restore_source_order_after_a_shuffled_batch_and_reach_the_end() {
        let list = Arc::new(super::detail_list("likes", 7));
        let mut seed = track("track:0:1");
        Arc::make_mut(&mut seed).queue_origin = Some((list.clone(), 0));
        for size in [10_000, 50_000] {
            // Repeat each track in two editions, with a gap in each cycle.
            let ids: Vec<_> = (0..size).map(|i| format!("track:{}:{}", i % 101, i % 2 + 1)).collect();
            let first = serde_json::from_value(json!({"id":ids[0],"kind":"track","title":"A","play":true})).unwrap();
            let mut fill = fill();
            fill.ids = remaining(&ids, &[first]).into();
            let mut seen = vec![false; size];
            seen[0] = true;
            let mut last = 0;
            let mut shuffled = true;
            while fill.prepare(1, 1, shuffled) {
                let mut expected = Vec::new();
                let mut rows = Vec::new();
                for pending in fill.ids.iter().take(BATCH) {
                    let index = pending.position + 1;
                    assert!(!seen[index]);
                    seen[index] = true;
                    if !shuffled {
                        assert!(index > last);
                        last = index;
                    }
                    let id = &ids[index];
                    assert_eq!(&pending.id, id);
                    if index % 202 == 1 {
                        rows.push(PlaylistTrack::Provider { provider: seed.provider.clone(), id: id.clone() });
                    } else {
                        let mut item = seed.clone();
                        Arc::make_mut(&mut item).id.clone_from(id);
                        rows.push(PlaylistTrack::Stream(item));
                        expected.push((id, index / 202));
                    }
                }
                let tracks = fill.resolve(&seed, rows).unwrap();
                assert_eq!(tracks.len(), expected.len());
                for (item, (id, occurrence)) in tracks.iter().zip(expected) {
                    assert_eq!(&item.id, id);
                    assert_eq!(item.queue_origin, Some((list.clone(), occurrence)));
                }
                shuffled = false;
            }
            assert!(seen.into_iter().all(|visited| visited));
        }
    }

    #[test]
    fn unavailable_items_do_not_shift_the_next_window_or_lose_the_group() {
        let mut fill = fill();
        let seed = track("prior");
        let tracks = fill
            .resolve(
                &seed,
                vec![
                    PlaylistTrack::Stream(track("track:0")),
                    PlaylistTrack::Provider { provider: "test".into(), id: "track:1".into() },
                    PlaylistTrack::Stream(track("track:2")),
                ],
            )
            .unwrap();
        assert_eq!(tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["track:0", "track:2"]);
        assert!(tracks.iter().all(|t| Arc::ptr_eq(t.queue_context.as_ref().unwrap(), &fill.group)));
        assert_eq!(fill.ids[0].id, "track:3");
    }
}
