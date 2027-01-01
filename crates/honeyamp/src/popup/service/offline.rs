//! Search a local snapshot. Activation checks the selected copy again before
//! queuing it, even when the network is available.

use super::*;
use honeyamp_core::{net::playback::Remote, player::Request as PlayerRequest, store::PlaylistTrack};
use std::collections::HashMap;

pub(in crate::popup) fn offline_shortcut(stroke: KeyStroke, keys: &Keymap) -> bool {
    let modifiers = stroke.modifiers;
    stroke.key == Key::Tab
        && !modifiers.ctrl
        && !modifiers.cmd
        && !modifiers.alt
        && keys.allows_fallback(KeyContext::Search, stroke)
}

impl PopupWindow {
    pub(in crate::popup) fn offline_filter(&self, cx: &App) -> Option<search_popup::OfflineFilter> {
        let service = self.current_service(cx)?;
        api::offline::supported(&service.source, cx).then(|| search_popup::OfflineFilter {
            active: service.offline,
            tab: offline_shortcut(KeyStroke::plain(Key::Tab), &app::state(cx).config.keymap),
        })
    }

    pub(in crate::popup) fn refresh_offline(&mut self, cx: &mut Context<Self>) {
        if self.is_hiding() {
            return;
        }
        let source = &cx.global::<api::offline::Changed>().0;
        let Some(service) = self.current_service(cx).filter(|s| s.offline && &s.source == source) else {
            return;
        };
        // Replacing the task cancels a read that began before this change.
        // Leave the query, scroll position and current results intact until it finishes.
        let job = load(service.source.clone(), service.session, cx);
        if let Some(service) = &mut self.service {
            service.indexing = true;
            service.index_job = Some(job);
        }
    }

    pub(super) fn offline_covers(&mut self, ids: &[u64], cx: &mut Context<Self>) {
        let Some(service) = self.service.as_mut() else { return };
        let Some(session) = service.session else { return };
        let source = service.source.clone();
        let wanted: Vec<_> = ids
            .iter()
            .filter_map(|&id| {
                let item = service.hit(id)?;
                if !service.saved_art.contains(&item.id)
                    || service.attempted.contains(&id)
                    || self.popup.read(cx).result(id).is_some_and(|row| !row.covers.is_empty())
                {
                    return None;
                }
                Some((id, item.id.clone()))
            })
            .collect();
        let Some(media) = player::with(cx, |p, _| p.media_cache()) else { return };
        service.covers = Some(cx.spawn(async move |this, cx| {
            for group in wanted.chunks(8) {
                let (media, provider, group) = (media.clone(), source.clone(), group.to_vec());
                let images = cx
                    .background_spawn(async move {
                        let keys: Vec<_> = group.iter().map(|(_, key)| key.as_str()).collect();
                        let images = api::offline::thumbnails(&media, &provider, session, &keys, 64)?;
                        Some(group.into_iter().zip(images).collect::<Vec<_>>())
                    })
                    .await;
                let Some(images) = images else { break };
                let _ = this.update(cx, |this, cx| {
                    if !this
                        .current_service(cx)
                        .is_some_and(|s| s.offline && s.source == source && s.session == Some(session))
                    {
                        return;
                    }
                    let Some(service) = this.service.as_mut() else { return };
                    for ((id, key), image) in images {
                        if !service.hit(id).is_some_and(|row| row.id == key) {
                            continue;
                        }
                        service.attempted.insert(id);
                        if let Some(image) = image {
                            this.popup.update(cx, |popup, cx| popup.service_cover(id, image, cx));
                        }
                    }
                });
            }
        }));
    }

    pub(in crate::popup) fn toggle_offline_filter(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_hiding() || self.palette.is_some() {
            return false;
        }
        let Some(service) = self.current_service(cx).filter(|s| api::offline::supported(&s.source, cx)) else {
            return false;
        };
        let source = service.source.clone();
        let offline = !service.offline;
        self.dismiss_context_menu(cx);
        self.reset_service(source.clone(), offline, cx);
        self.service_search(source, cx);
        true
    }
}

fn belongs(track: &Remote, source: &SourceId, session: Option<u64>) -> bool {
    track.offline_only()
        && track.provider == source.0
        && track.digest == source.1
        && session.is_some()
        && track.session == session
}

fn index(tracks: Vec<Remote>, source: &SourceId, session: Option<u64>) -> Vec<Indexed> {
    tracks
        .into_iter()
        .filter(|track| belongs(track, source, session))
        .map(|track| {
            let mut row = Indexed::new(api::offline::item(&track));
            let extra = [track.album_artist, track.genre, track.year.map(|year| year.to_string())];
            for value in extra.into_iter().flatten() {
                row.text.push(' ');
                row.text.push_str(&fold(&value));
            }
            row
        })
        .collect()
}

// A row can move when another recording is saved or evicted. Retain its ID
// only while the same action still identifies the same recording.
fn row_ids(old: &[Indexed], ids: &[u64], rows: &[Indexed], next: &mut u64) -> Vec<u64> {
    let previous: HashMap<_, _> =
        old.iter().zip(ids).map(|(row, id)| (row.item.id.as_str(), (&row.item, *id))).collect();
    rows.iter()
        .map(|row| {
            if let Some((item, id)) = previous.get(row.item.id.as_str())
                && *item == &row.item
            {
                return *id;
            }
            let id = *next;
            *next += 1;
            id
        })
        .collect()
}

pub(super) fn load(source: SourceId, session: Option<u64>, cx: &mut Context<PopupWindow>) -> Task<()> {
    let scope = SearchScope::current(cx);
    let read = api::offline::read(&source, cx);
    let selected = source.clone();
    let job = cx.background_spawn(async move {
        let library = read()?;
        Some((index(library.available, &selected, session), library.covers))
    });
    cx.spawn(async move |this, cx| {
        let result = job.await;
        let _ = this.update(cx, |this, cx| {
            if this.is_hiding()
                || scope.check(cx).is_err()
                || !api::offline::supported(&source, cx)
                || !this.current_service(cx).is_some_and(|s| s.offline && s.source == source && s.session == session)
            {
                return;
            }
            let Some(service) = &mut this.service else { return };
            service.indexing = false;
            service.searchable = result.is_some();
            let (rows, saved_art) = result.unwrap_or_default();
            if service.saved_art != saved_art {
                service.covers = None;
                service.attempted.clear();
                service.saved_art = saved_art;
            }
            let ids = row_ids(&service.index, &service.ids, &rows, &mut service.next_id);
            let changed = ids != service.ids;
            service.index = rows;
            service.ids = ids;
            service.groups.clear();
            service.scanned = 0;
            if changed {
                this.dismiss_context_menu(cx);
            }
            if let Some(mut palette) = this.palette.take() {
                this.configure_service_palette(&mut palette, cx);
                this.palette = Some(palette);
                this.show_palette(cx);
            } else {
                this.publish_service(Update::Collection, cx);
            }
        });
    })
}

impl Service {
    pub(super) fn collect_offline(&mut self, readings: &[String]) {
        if self.scanned == self.index.len() {
            return;
        }
        let mut rows = Vec::new();
        rank_matches(&self.index, readings, false, 0, &mut rows);
        self.scanned = self.index.len();
        if !rows.is_empty() {
            self.groups.push((Kind::Track, rows));
        }
    }
}

pub(super) fn local_target(target: ServicePlayback) -> ServicePlayback {
    if target.external || target.other_device { ServicePlayback::default() } else { target }
}

fn request(
    tracks: Vec<Remote>,
    source: &SourceId,
    session: u64,
    item: &Item,
    placement: Option<Placement>,
) -> Option<PlayerRequest> {
    let track = tracks.into_iter().find(|track| {
        track.id == item.id && belongs(track, source, Some(session)) && api::offline::item(track) == *item
    })?;
    let tracks = vec![PlaylistTrack::Stream(track.into())];
    Some(PlayerRequest::SourceTracks(source.0.clone(), None, tracks, 0, placement))
}

pub(super) fn play(source: SourceId, item: Item, placement: Option<Placement>, cx: &mut App) {
    let Some(session) = api::active_session(&source, cx) else { return };
    let scope = SearchScope::current(cx);
    let read = api::offline::read(&source, cx);
    let selected = source.clone();
    let (choice, mut previous, done) = cx.default_global::<api::PlaylistOrder>().reserve(placement);
    let job = cx.background_spawn(async move { request(read()?.available, &selected, session, &item, placement) });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let request = job.await;
        if placement.is_some()
            && let Some(previous) = previous.take()
        {
            let _ = previous.recv().await;
        }
        let accepted = cx.update(|cx| {
            if choice.superseded()
                || scope.check(cx).is_err()
                || api::active_library(cx).as_ref() != Some(&source)
                || api::active_session(&source, cx) != Some(session)
                || !api::offline::supported(&source, cx)
                || !local_target(api::service_playback(&source, cx)).resolver
            {
                return false;
            }
            let Some(request) = request else {
                app::notify_main_window(tr("offline-unavailable").to_owned(), cx);
                return false;
            };
            choice.accepted();
            player::with(cx, |player, _| player.source_request(request));
            true
        });
        // A failed replacement leaves earlier enqueues in order.
        if !accepted && let Some(previous) = previous {
            let _ = previous.recv().await;
        }
        drop(done);
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn track(id: &str) -> Remote {
        let metadata = serde_json::from_value(json!({
            "title": "Field Lights", "artist": "Alía", "album": "Orbit", "album_artist": "Studio",
            "year": 2024, "genre": "Ambient", "artist_id": "artist", "album_id": "album",
            "duration_ms": 180000, "extension": "mp3", "actions": ["like"], "liked": false
        }))
        .unwrap();
        Remote::from_metadata("music".into(), [1; 32], id.into(), metadata).in_session(3)
    }

    #[test]
    fn local_search_matches_metadata_without_the_online_collection_limit() {
        let source = ("music".into(), [1; 32]);
        let mut tracks: Vec<_> = (0..=COLLECTION_LIMIT).map(|id| track(&id.to_string()).for_offline()).collect();
        tracks.push(track("online"));
        tracks.push(track("stale").for_offline().in_session(4));
        let rows = index(tracks, &source, Some(3));
        let matches = |query| {
            let mut found = Vec::new();
            rank_matches(&rows, &list_readings(query), false, 0, &mut found);
            found.len()
        };
        assert_eq!(matches(""), COLLECTION_LIMIT + 1);
        assert_eq!(matches("alia FIELD orbit studio ambient 2024"), COLLECTION_LIMIT + 1);
        assert_eq!(matches("orbit 2025"), 0);
        let item = &rows[0].item;
        assert!(item.play && !item.open && item.liked.is_none() && item.artwork.is_none());
        assert!(item.album_id.is_none() && item.artist_id.is_none());
        assert!(!item.allows_action("like"));
    }

    #[test]
    fn refresh_tracks_the_same_recording_across_moves_but_never_reuses_a_stale_row() {
        let rows =
            |names: &[&str]| names.iter().map(|id| Indexed::new(api::offline::item(&track(id)))).collect::<Vec<_>>();
        let mut next = 11;
        let first = rows(&["a", "b", "c"]);
        let ids = row_ids(&[], &[], &first, &mut next);
        assert_eq!(ids, [11, 12, 13]);
        let mut updated = rows(&["c", "a", "d"]);
        updated[1].item.title = "Another recording".into();
        let moved = row_ids(&first, &ids, &updated, &mut next);
        assert_eq!(moved, [13, 14, 15]);
        assert_eq!(row_ids(&updated, &moved, &updated, &mut next), moved);
        assert!(row_ids(&updated, &moved, &[], &mut next).is_empty());
        assert_eq!(row_ids(&[], &[], &first, &mut next), [16, 17, 18]);
    }

    #[test]
    fn only_a_current_matching_copy_can_be_played_or_queued() {
        let source = ("music".into(), [1; 32]);
        let saved = track("one").for_offline();
        let item = api::offline::item(&saved);
        for placement in [None, Some(Placement::Next), Some(Placement::End)] {
            let request = request(vec![saved.clone()], &source, 3, &item, placement);
            let Some(PlayerRequest::SourceTracks(provider, None, tracks, 0, target)) = request else {
                panic!("expected local playback")
            };
            assert_eq!(provider, source.0);
            assert_eq!(target, placement);
            assert!(matches!(&tracks[..], [PlaylistTrack::Stream(t)] if t.id == "one" && t.offline_only()));
        }
        let mut replaced = saved.clone();
        replaced.title = "Different".into();
        let mut other_package = saved.clone();
        other_package.digest = [2; 32];
        let mut other_provider = saved.clone();
        other_provider.provider = "different".into();
        for stale in
            [track("one"), track("two").for_offline(), saved.in_session(4), replaced, other_package, other_provider]
        {
            assert!(request(vec![stale], &source, 3, &item, None).is_none());
        }
        assert!(request(Vec::new(), &source, 3, &item, None).is_none());
    }

    #[test]
    fn offline_playback_never_uses_an_external_device() {
        let local = ServicePlayback { resolver: true, ..Default::default() };
        assert!(local_target(local).resolver);
        assert!(!local_target(ServicePlayback { external: true, ..local }).resolver);
        assert!(!local_target(ServicePlayback { other_device: true, ..local }).resolver);
    }

    #[test]
    fn the_filter_respects_search_bindings_and_explicitly_disabled_tab() {
        let tab = KeyStroke::plain(Key::Tab);
        let keys = Keymap::default();
        assert!(offline_shortcut(tab, &keys));
        assert!(offline_shortcut(KeyStroke::new(Modifiers { shift: true, ..Modifiers::NONE }, Key::Tab), &keys));
        assert!(!offline_shortcut(KeyStroke::new(Modifiers { ctrl: true, ..Modifiers::NONE }, Key::Tab), &keys));
        for binding in ["", "activate"] {
            let config = format!("[keymap.search]\n\"<Tab>\" = \"{binding}\"");
            let keys = honeyamp_core::config::Config::from_toml(&config).unwrap().config.keymap;
            assert!(!offline_shortcut(tab, &keys));
        }
    }
}
