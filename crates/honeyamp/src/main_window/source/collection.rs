//! Resolve a small window of liked tracks as the queue runs low.
use super::*;
use honeyamp_core::{
    net::playback::QueueContext,
    player::{Playback as Status, PlayerState},
    queue::{EntryId, Shuffle},
    store::PlaylistTrack,
};

const BATCH: usize = 20;
const LOW_WATER: usize = 12;

#[derive(Default)]
struct Pending(Option<Fill>);
impl Global for Pending {}

struct Fill {
    group: Arc<QueueContext>,
    ids: Vec<(usize, String)>,
    shuffled: bool,
    request: Option<(u64, Arc<()>)>,
    failed_entry: Option<u64>,
}

pub(super) fn remaining(ids: &[String], rows: &[Item]) -> Vec<String> {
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
    rest.as_slice().to_vec()
}

pub(super) fn queued_entry(source: &api::SourceId, rows: &[Item], index: usize, cx: &mut App) -> Option<EntryId> {
    let snapshot = player::with(cx, |p, _| p.snapshot())?;
    let fill = cx.try_global::<Pending>()?.0.as_ref()?;
    if snapshot.state.playing_library.as_ref() != Some(&source.0) {
        return None;
    }
    let tracks = snapshot.state.queue.albums.iter().flat_map(|block| &block.tracks);
    let tracks = tracks.filter_map(|row| Some((row.entry, row.remote.as_deref()?)));
    fill.entry(source, rows, index, tracks)
}

pub(super) fn schedule(group: Arc<QueueContext>, ids: Vec<String>, cx: &mut App) {
    cx.default_global::<Pending>().0 = Some(Fill {
        group,
        ids: ids.into_iter().enumerate().collect(),
        shuffled: false,
        request: None,
        failed_entry: None,
    });
}

impl Fill {
    fn entry<'a>(
        &self,
        source: &api::SourceId,
        rows: &[Item],
        index: usize,
        tracks: impl Iterator<Item = (EntryId, &'a Remote)>,
    ) -> Option<EntryId> {
        let id = &rows.get(index)?.id;
        let occurrence =
            rows[..index].iter().filter(|row| row.play && row.kind == Kind::Track && row.id == *id).count();
        tracks
            .filter(|(_, track)| {
                track.provider == source.0
                    && track.digest == source.1
                    && track.id == *id
                    && track.queue_context.as_ref().is_some_and(|group| Arc::ptr_eq(group, &self.group))
            })
            .nth(occurrence)
            .map(|(entry, _)| entry)
    }

    fn resolve(&mut self, seed: &Remote, rows: Vec<PlaylistTrack>) -> Option<Vec<Arc<Remote>>> {
        let count = rows.len();
        let mut tracks = Vec::new();
        for row in rows {
            let PlaylistTrack::Stream(mut track) = row else { continue };
            if track.provider != seed.provider || track.digest != seed.digest {
                return None;
            }
            let item = Arc::make_mut(&mut track);
            item.queue_context = Some(self.group.clone());
            item.liked = Some(true);
            tracks.push(track);
        }
        self.ids.drain(..count);
        self.failed_entry = None;
        Some(tracks)
    }

    fn prepare(&mut self, tail: u64, entry: u64, shuffled: bool) -> bool {
        if self.shuffled != shuffled {
            self.request = None;
            self.shuffled = shuffled;
            if shuffled {
                fastrand::shuffle(&mut self.ids);
            } else {
                self.ids.sort_unstable_by_key(|i| i.0);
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
        .map(|(_, id)| PlaylistTrack::Provider { provider: seed.provider.clone(), id: id.clone() })
        .collect();
    let token = Arc::new(());
    let task = Arc::downgrade(&token);
    fill.request = Some((tail, token));
    let resolve = api::collection_resolver(cx, task.clone());
    cx.spawn(async move |cx| {
        let result = cx.background_spawn(async move { resolve(batch) }).await;
        cx.update(|cx| {
            if task.upgrade().is_none() {
                return;
            }
            let available = api::stream_available(&seed, cx);
            let Some(fill) = cx.default_global::<Pending>().0.as_mut() else { return };
            fill.request = None;
            let Some(rows) = result.filter(|_| available) else {
                // Retry the same window on the next track, never on every volume change.
                fill.failed_entry = Some(entry);
                return;
            };
            let Some(tracks) = fill.resolve(&seed, rows) else { return };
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
            ids: (0..50).map(|i| (i, format!("track:{i}"))).collect(),
            shuffled: false,
            request: None,
            failed_entry: None,
        }
    }

    #[test]
    fn index_skips_unavailable_rows_and_matches_repeated_ids_in_order() {
        let ids = ["a", "missing", "b", "a", "c"].map(String::from);
        let row = |id| serde_json::from_value(json!({"id":id,"kind":"track","title":"Song","play":true})).unwrap();
        assert_eq!(remaining(&ids, &[row("a"), row("b"), row("a")]), ["c"]);
        assert!(remaining(&ids, &[row("other"), row("a")]).is_empty());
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
        let removed = fill.ids.drain(..BATCH).map(|(i, _)| i).collect::<Vec<_>>();
        assert!(fill.prepare(2, 1, false));
        assert_eq!(
            fill.ids.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            (0..50).filter(|i| !removed.contains(i)).collect::<Vec<_>>()
        );
        fill.failed_entry = Some(1);
        assert!(!fill.prepare(2, 1, false));
        assert!(fill.prepare(2, 2, false));
    }

    #[test]
    fn jump_matches_the_liked_queue_and_the_selected_occurrence() {
        let mut fill = fill();
        fill.ids.clear();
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
        track.queue_context = Some(fill.group.clone());
        let mut other = track.clone();
        other.queue_context = Some(Arc::new((*fill.group).clone()));
        let tracks = [(EntryId(1), &other), (EntryId(2), &track), (EntryId(3), &track)];
        let row =
            |play| serde_json::from_value(json!({"id":"same","kind":"track","title":"Song","play":play})).unwrap();
        let rows = [row(true), row(false), row(true), row(true)];
        assert_eq!(fill.entry(&source, &rows, 0, tracks.into_iter()), Some(EntryId(2)));
        assert_eq!(fill.entry(&source, &rows, 2, tracks.into_iter()), Some(EntryId(3)));
        assert_eq!(fill.entry(&source, &rows, 3, tracks.into_iter()), None);
        assert_eq!(fill.entry(&("test".into(), [2; 32]), &rows, 0, tracks.into_iter()), None);
    }

    #[test]
    fn unavailable_items_do_not_shift_the_next_window_or_lose_the_group() {
        let mut fill = fill();
        let track = |id: &str| {
            Arc::new(Remote::from_metadata(
                "test".into(),
                [1; 32],
                id.into(),
                serde_json::from_value(json!({
                    "artist":"A","album":"B","title":"T","extension":"mp3","duration_ms":1000
                }))
                .unwrap(),
            ))
        };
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
        assert_eq!(fill.ids[0].1, "track:3");
    }
}
