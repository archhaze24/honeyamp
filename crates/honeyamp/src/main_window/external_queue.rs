//! Device reports use the same queue grouping, formatting and artwork as decoded tracks.
use super::MainWindow;
use crate::{
    api::{
        self, SourceId,
        external::{self, DeviceQueue, Selection},
    },
    backend,
};
use gpui::{App, Context, RenderImage};
use honeyamp_core::{command::Command, net::playback::Remote, player::QueueView};
use honeyamp_plugins::source::{Kind, StreamMetadata};
use honeyamp_ui::queue::QueueEvent;
use std::{sync::Arc, time::Duration};

fn device_track(source: &SourceId, id: &str, metadata: StreamMetadata) -> Remote {
    Remote::from_metadata(source.0.clone(), source.1, id.to_owned(), metadata)
}

fn report_rows(source: &SourceId, state: &external::Snapshot) -> Vec<Remote> {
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
                source,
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
                    extension: String::new(),
                },
            )
        })
        .collect()
}

// Keep the played prefix and original occurrences until the device changes order.
fn reconcile(queue: &mut DeviceQueue, source: &SourceId, state: &external::Snapshot) -> bool {
    let report = report_rows(source, state);
    let matches =
        |list: &Selection| list.source == *source && list.rows.get(list.index).is_some_and(|r| r.id == report[0].id);
    if queue.pending.as_ref().is_some_and(matches) {
        queue.selection = queue.pending.take();
    }
    if let Some(list) = queue.selection.as_mut().filter(|s| s.source == *source) {
        let index = list
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.id == report[0].id)
            .filter(|(i, _)| list.rows[*i..].iter().zip(&report).all(|(item, track)| item.id == track.id))
            .min_by_key(|(i, _)| i.abs_diff(list.index))
            .map(|(i, _)| i);
        if let Some(index) = index
            && list.rows.len() - index >= report.len()
        {
            list.index = index;
            let context = list.context.clone().map(Arc::new);
            let tracks = list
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
                        if context.is_some() {
                            remote.artist = item.subtitle.clone().unwrap_or_default();
                            remote.album.clear();
                            remote.artwork = None;
                            remote.album_id = None;
                            remote.year = None;
                        }
                        super::source::apply_row(&mut remote, item.clone());
                        remote
                    };
                    remote.collection = list.collection;
                    remote.queue_context = context.clone();
                    remote.event_context = item.event_context.clone();
                    remote.explicit = item.explicit;
                    Arc::new(remote)
                })
                .collect();
            queue.view = QueueView::for_device(tracks, index, context.map(|c| c.name.clone()));
            return true;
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
        let queue = cx.default_global::<DeviceQueue>();
        let complete = reconcile(queue, source, state);
        let (mut albums, playing, time) = backend::device_queue(&queue.view);
        if let Some((id, _)) = playing
            && let Some(album) = albums.iter_mut().find(|a| a.id == id && !a.playlist)
        {
            album.cover = cover;
        }
        self.queue.update(cx, |queue, cx| {
            queue.clear_visual(cx);
            queue.set_reorder(false, cx);
            queue.set_mode("", cx);
        });
        self.external_time = complete.then_some(time);
        let remaining = self
            .external_time
            .as_ref()
            .map(|time| time.remaining(Duration::from_millis(state.position_ms)))
            .unwrap_or_default();
        self.set_queue(albums, playing, remaining, cx);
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
        if external::snapshot(cx).is_none() {
            return false;
        }
        if let QueueEvent::TrackActivated { entry, track } = *event
            && let Some(queue) = cx.try_global::<DeviceQueue>()
            && let Some(block) = queue.view.albums.iter().find(|b| b.id.0 == entry)
            && let Some(row) = block.tracks.get(track)
            && let Some(remote) = row.remote.clone()
        {
            let source = (remote.provider.clone(), remote.digest);
            let selection = queue.selection.as_ref().map(|s| {
                let mut selection = s.clone();
                selection.index = queue
                    .view
                    .albums
                    .iter()
                    .flat_map(|b| &b.tracks)
                    .position(|r| r.entry == row.entry)
                    .unwrap_or(s.index);
                selection
            });
            cx.defer(move |cx| {
                if external::provider(cx).is_some_and(|(active, _)| *active == source) {
                    api::external_selection(
                        &source,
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
