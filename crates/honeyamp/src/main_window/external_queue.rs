//! Device reports use the same queue grouping, formatting and artwork as decoded tracks.
use super::MainWindow;
use crate::{
    api::{
        self, SourceId,
        external::{self, DeviceOwner, DeviceQueue},
    },
    backend,
};
use gpui::{App, Context, RenderImage};
use honeyamp_core::{command::Command, net::playback::Remote, player::QueueView};
use honeyamp_plugins::source::{Kind, StreamMetadata};
use honeyamp_ui::queue::QueueEvent;
use std::{sync::Arc, time::Duration};

fn device_track(owner: &DeviceOwner, id: &str, metadata: StreamMetadata) -> Remote {
    Remote::from_metadata(owner.source.0.clone(), owner.source.1, id.to_owned(), metadata).in_session(owner.session)
}

fn report_rows(owner: &DeviceOwner, state: &external::Snapshot) -> Vec<Remote> {
    let current = external::Upcoming {
        id: state.id.clone().unwrap_or_default(),
        title: state.title.clone(),
        artist: state.artist.clone(),
        album: state.album.clone(),
        artwork_url: state.artwork_url.clone(),
        duration_ms: state.duration_ms.unwrap_or_default(),
        album_id: state.album_id.clone(),
        number: state.number,
        disc: state.disc,
        year: state.year,
    };
    std::iter::once(&current)
        .chain(&state.upcoming)
        .map(|row| {
            device_track(
                owner,
                &row.id,
                StreamMetadata {
                    artist: row.artist.clone(),
                    album: row.album.clone(),
                    title: row.title.clone(),
                    album_id: row.album_id.clone(),
                    artwork: row.artwork_url.clone(),
                    number: row.number,
                    disc: row.disc,
                    year: row.year,
                    duration_ms: row.duration_ms,
                    artist_id: None,
                    album_artist: None,
                    genre: None,
                    bitrate_kbps: None,
                    liked: None,
                    actions: None,
                    sequential: false,
                    buffered: false,
                    extension: String::new(),
                },
            )
        })
        .collect()
}

// Keep the played prefix and original occurrences until the device changes order.
fn reconcile(queue: &mut DeviceQueue, owner: &DeviceOwner, state: &external::Snapshot) -> bool {
    let mut report = report_rows(owner, state);
    queue.follow(owner, &report[0].id);
    if let Some(list) = queue.selection.as_mut() {
        let index = list
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.id == report[0].id)
            .filter(|(i, _)| list.rows[*i..].iter().zip(&report).all(|(item, track)| item.id == track.id))
            .min_by_key(|(i, _)| i.abs_diff(list.index))
            .map(|(i, _)| i);
        if let Some(index) = index {
            list.index = index;
            let context = list.context.clone().map(Arc::new);
            let mut tracks: Vec<_> = list
                .rows
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let mut remote = if let Some(row) = i.checked_sub(index).and_then(|i| report.get(i)) {
                        row.clone()
                    } else {
                        let mut remote = report[0].clone();
                        remote.id = item.id.clone();
                        remote.title = item.title.clone();
                        remote.number = None;
                        remote.disc = None;
                        if context.is_some() {
                            remote.artist = item.subtitle.clone().unwrap_or_default();
                            remote.album.clear();
                            remote.artwork = None;
                            remote.album_id = None;
                            remote.year = None;
                        }
                        remote
                    };
                    // Devices can omit release numbers even for the current and upcoming tracks.
                    super::source::apply_row(&mut remote, item.clone());
                    remote.collection = list.collection;
                    remote.queue_context = context.clone();
                    remote.event_context = item.event_context.clone();
                    remote.explicit = item.explicit;
                    Arc::new(remote)
                })
                .collect();
            // A device can append recommendations after the last album track.
            // Keep the played rows and their release numbers in that case.
            let extra = report.into_iter().skip(list.rows.len() - index);
            let complete = extra.len() == 0;
            tracks.extend(extra.map(Arc::new));
            let name = context.filter(|_| complete).map(|c| c.name.clone());
            queue.view = QueueView::for_device(tracks, index, name);
            return complete;
        }
    }
    // Shuffle can invalidate the order while the tracks still belong to the same release.
    let previous = queue.view.albums.iter().flat_map(|album| &album.tracks).filter_map(|track| track.remote.as_ref());
    for row in &mut report {
        if row.id.is_empty() || (row.number.is_some() && row.disc.is_some()) {
            continue;
        }
        if let Some(track) = previous.clone().find(|old| {
            old.id == row.id
                && old.provider == row.provider
                && old.digest == row.digest
                && match old.album_id.as_ref().zip(row.album_id.as_ref()) {
                    Some((a, b)) => a == b,
                    None => old.album == row.album,
                }
        }) {
            row.number = row.number.or(track.number);
            row.disc = row.disc.or(track.disc);
        }
    }
    queue.selection = None;
    queue.view = QueueView::for_device(report.into_iter().map(Arc::new).collect(), 0, None);
    false
}

impl MainWindow {
    pub(super) fn set_external_queue(
        &mut self,
        state: &external::Snapshot,
        source: &SourceId,
        cover: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = external::device_owner(cx).filter(|o| &o.source == source).cloned() else { return };
        let queue = cx.default_global::<DeviceQueue>();
        let complete = reconcile(queue, &owner, state);
        let (mut albums, playing, time) = backend::device_queue(&queue.view);
        // A position in this report is a display fallback, never a release number.
        for (index, row) in albums.iter_mut().flat_map(|album| &mut album.tracks).enumerate() {
            if row.number.is_empty() {
                row.number = (index + 1).to_string().into();
            }
        }
        if let Some((id, _)) = playing
            && let Some(album) = albums.iter_mut().find(|a| a.id == id && !a.playlist)
        {
            album.cover = cover;
        }
        let header = queue.selection.as_ref().and_then(|selection| {
            let album = albums.first().filter(|album| album.playlist)?;
            Some((album.id, selection.header.clone()?))
        });
        self.queue.update(cx, |queue, cx| {
            queue.clear_visual(cx);
            queue.set_reorder(false, cx);
        });
        self.external_time = complete.then_some(time);
        let remaining = self
            .external_time
            .as_ref()
            .map(|time| time.remaining(Duration::from_millis(state.position_ms)))
            .unwrap_or_default();
        self.set_queue(albums, playing, remaining, cx);
        self.queue.update(cx, |queue, cx| queue.refresh_device_covers(header, cx));
    }

    pub(super) fn external_queue_unavailable(command: &Command, cx: &App) -> bool {
        external::snapshot(cx).is_some()
            && matches!(
                command,
                Command::Visual
                    | Command::VisualRange
                    | Command::QueueRemove
                    | Command::QueueMoveUp
                    | Command::QueueMoveDown
                    | Command::Like
                    | Command::ContextMenu
                    | Command::CopySelection
                    | Command::CopyFile
                    | Command::Download
                    | Command::CopyOriginal
                    | Command::OpenFolder
            )
    }

    pub(super) fn external_queue_event(&mut self, event: &QueueEvent, cx: &mut Context<Self>) -> bool {
        let Some(owner) = external::device_owner(cx) else { return false };
        if let QueueEvent::TrackActivated { entry, track } = *event
            && let Some(queue) = cx.try_global::<DeviceQueue>()
            && queue.owned_by(owner)
            && let Some(block) = queue.view.albums.iter().find(|b| b.id.0 == entry)
            && let Some(row) = block.tracks.get(track)
            && let Some(remote) = row.remote.clone().filter(|track| !track.id.trim().is_empty())
        {
            let owner = owner.clone();
            let selection = queue.selection.as_ref().and_then(|s| {
                let mut selection = s.clone();
                selection.index = queue
                    .view
                    .albums
                    .iter()
                    .flat_map(|b| &b.tracks)
                    .position(|r| r.entry == row.entry)
                    .unwrap_or(s.index);
                (selection.index < selection.rows.len()).then_some(selection)
            });
            cx.defer(move |cx| {
                if external::device_owner(cx) == Some(&owner) {
                    api::external_selection(
                        &owner.source,
                        Kind::Track,
                        &remote.id,
                        remote.event_context.as_deref(),
                        None,
                        selection,
                        cx,
                    );
                }
            });
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn selected_album(owner: &DeviceOwner) -> external::Selection {
        let rows = serde_json::from_value(json!([
            {"id":"a","kind":"track","title":"A","number":3},
            {"id":"b","kind":"track","title":"B","number":4,"play":true,"event_context":"from-album"},
            {"id":"c","kind":"track","title":"C","number":5},
            {"id":"d","kind":"track","title":"D"}
        ]))
        .unwrap();
        external::Selection {
            source: owner.source.clone(),
            rows,
            index: 1,
            context: None,
            collection: None,
            header: None,
        }
    }

    fn report() -> external::Snapshot {
        serde_json::from_value(json!({
            "playing":true,"id":"b","title":"B","artist":"Band","album":"Album",
            "upcoming":[{"id":"c","title":"C","artist":"Band","album":"Album","duration_ms":1000}]
        }))
        .unwrap()
    }

    #[test]
    fn reconnecting_on_the_same_track_drops_pending_and_confirmed_context() {
        let owner = DeviceOwner { source: ("service".into(), [1; 32]), chip: 2, session: 7 };
        let state = report();
        for next in [
            DeviceOwner { chip: 3, ..owner.clone() },
            DeviceOwner { session: 8, ..owner.clone() },
            DeviceOwner { source: ("service".into(), [2; 32]), ..owner.clone() },
            DeviceOwner { source: ("other".into(), [1; 32]), ..owner.clone() },
        ] {
            for confirmed in [false, true] {
                let mut queue = DeviceQueue::default();
                queue.prepare(owner.clone(), Some(selected_album(&owner)));
                if confirmed {
                    assert!(reconcile(&mut queue, &owner, &state));
                }
                assert!(!reconcile(&mut queue, &next, &state));
                assert!(queue.selection.is_none());
                assert_eq!(queue.view.track_count, 2);
                for track in queue.view.albums.iter().flat_map(|a| &a.tracks) {
                    let remote = track.remote.as_ref().unwrap();
                    assert_eq!(remote.session, Some(next.session));
                    assert!(remote.event_context.is_none());
                    assert!(remote.number.is_none());
                }
            }
        }
    }

    #[test]
    fn device_reports_keep_the_selected_album_numbers_without_copying_the_current_number() {
        let owner = DeviceOwner { source: ("service".into(), [1; 32]), chip: 2, session: 7 };
        let mut queue = DeviceQueue::default();
        queue.prepare(owner.clone(), Some(selected_album(&owner)));
        let mut state = report();
        for number in [None, Some(4)] {
            state.number = number;
            assert!(reconcile(&mut queue, &owner, &state));
            let numbers: Vec<_> = queue.view.albums.iter().flat_map(|a| &a.tracks).map(|t| t.number).collect();
            assert_eq!(numbers, [Some(3), Some(4), Some(5), None]);
            let current = queue.view.albums.iter().flat_map(|a| &a.tracks).find(|t| t.current).unwrap();
            assert_eq!(current.remote.as_ref().unwrap().event_context.as_deref(), Some("from-album"));
        }
        state.upcoming.extend(
            serde_json::from_value::<Vec<external::Upcoming>>(json!([
                {"id":"d","title":"D","artist":"Band","album":"Album","duration_ms":1000},
                {"id":"e","title":"E","artist":"Other","album":"Radio","duration_ms":1000}
            ]))
            .unwrap(),
        );
        assert!(!reconcile(&mut queue, &owner, &state));
        assert_eq!(queue.view.track_count, 5);
        state.id = Some("c".into());
        state.number = None;
        state.upcoming.remove(0);
        assert!(!reconcile(&mut queue, &owner, &state));
        let current = queue.view.albums.iter().flat_map(|a| &a.tracks).find(|t| t.current).unwrap();
        assert_eq!(current.number, Some(5));
        assert_eq!(queue.view.track_count, 5);
        state.upcoming.truncate(1);
        state.upcoming[0].id = "c".into();
        state.number = Some(4);
        state.id = Some("unrelated".into());
        assert!(!reconcile(&mut queue, &owner, &state));
        assert!(queue.selection.is_none());
        assert_eq!(queue.view.track_count, 2);
        let rows: Vec<_> = queue.view.albums.iter().flat_map(|a| &a.tracks).map(|t| t.number).collect();
        assert_eq!(rows, [Some(4), Some(5)]);
    }
}
