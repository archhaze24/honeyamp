//! Service playlists share the local picker's keys and focus. They never
//! share its storage, undo history, or permission to write a destination.
use std::{collections::BTreeSet, sync::Arc};

use gpui::{Context, Window};
use honeyamp_core::{command::Command, keymap::Context as Keys};
use honeyamp_i18n::tr;
use honeyamp_plugins::source::playlist::{Choices, Destination, Failure, Occurrence, Reply, Request};
use honeyamp_ui::context_menu::MenuItem;

use super::{Focus, Kind, MainWindow};
use crate::{api, main_window::mouse::shortcut_hint};

pub(in crate::main_window::playlists) struct Prompt {
    track: api::ServiceTrack,
    name: String,
    remove: Option<Occurrence>,
    picker: Picker,
}

#[derive(Default)]
struct Picker {
    items: Vec<Destination>,
    seen: BTreeSet<String>,
    next: Option<String>,
    pending: Option<Arc<()>>,
    failure: Option<&'static str>,
}

impl Picker {
    // Refuse ambiguous destinations and cursor cycles. Keep the last good
    // page intact so retry is a read of the same cursor.
    fn append(&mut self, choices: Choices) -> bool {
        if choices.next_cursor.as_ref().is_some_and(|c| self.seen.contains(c))
            || choices.items.iter().any(|new| self.items.iter().any(|old| new.id == old.id))
        {
            return false;
        }
        if let Some(cursor) = &choices.next_cursor {
            self.seen.insert(cursor.clone());
        }
        self.next = choices.next_cursor;
        self.items.extend(choices.items);
        true
    }

    fn tail(&self) -> Option<&'static str> {
        if self.pending.is_some() {
            Some(tr("plugins-busy"))
        } else if self.failure.is_some() {
            Some(tr("playlist-retry"))
        } else {
            self.next.as_ref().map(|_| tr("playlist-service-more"))
        }
    }
}

impl Prompt {
    pub(super) fn removing(&self) -> bool {
        self.remove.is_some()
    }

    pub(super) fn target(&self) -> String {
        match &self.remove {
            Some(list) => format!("{} · {}", self.name, list.title),
            None => self.name.clone(),
        }
    }

    pub(super) fn track_label(&self) -> String {
        let item = &self.track.item;
        match &item.subtitle {
            Some(artist) => format!("{} · {artist}", item.title),
            None => item.title.clone(),
        }
    }

    pub(super) fn rows(&self) -> usize {
        let p = &self.picker;
        p.items.len() + usize::from(p.tail().is_some() && (p.pending.is_none() || !p.items.is_empty()))
    }

    pub(super) fn message(&self) -> Option<&'static str> {
        if self.removing() {
            None
        } else if let Some(message) = self.picker.failure {
            Some(tr(message))
        } else if self.rows() == 0 {
            Some(self.picker.tail().unwrap_or_else(|| tr("playlist-service-empty")))
        } else {
            None
        }
    }

    pub(super) fn row(&self, index: usize) -> Option<(String, Option<String>)> {
        if let Some(item) = self.picker.items.get(index) {
            Some((item.title.clone(), item.subtitle.clone()))
        } else if index == self.picker.items.len() {
            Some((self.picker.tail()?.to_owned(), None))
        } else {
            None
        }
    }

    pub(super) fn failed(&self) -> bool {
        self.picker.failure.is_some()
    }
}

impl MainWindow {
    pub(in crate::main_window) fn service_playlist_menu(
        track: Option<api::ServiceTrack>,
        context: Keys,
        cx: &mut Context<Self>,
    ) -> Vec<MenuItem> {
        let Some(track) = track else { return Vec::new() };
        let entry = |label, hint, remove: Option<Occurrence>| {
            let owner = cx.weak_entity();
            let track = track.clone();
            MenuItem::new(tr(label), hint, move |window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.open_service_playlist_picker(track.clone(), remove.clone(), window, cx);
                });
            })
        };
        let mut menu = Vec::new();
        if track.can_add() {
            let hint = shortcut_hint(cx, context, &Command::AddToPlaylist);
            menu.push(entry("playlist-add", hint, None));
        }
        if let Some(occurrence) = track.item.playlist_edit.as_ref().and_then(|e| e.remove.clone()) {
            menu.push(entry("playlist-service-remove", None, Some(occurrence)));
        }
        menu
    }

    pub(in crate::main_window) fn open_service_playlist_picker(
        &mut self,
        track: api::ServiceTrack,
        remove: Option<Occurrence>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.playlists.service_saving {
            self.notify_user(tr("plugins-busy").to_owned(), window, cx);
            return;
        }
        if !track.current(cx) || self.dialog_open() {
            return;
        }
        let adding = remove.is_none();
        let name = api::plugin_name(&track.source.0, cx);
        let prompt = Prompt { track, name, remove, picker: Picker::default() };
        self.open_playlist_dialog(Kind::Service(Box::new(prompt)), window, cx);
        if adding {
            self.load_service_playlists(window, cx);
        }
    }

    fn load_service_playlists(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.playlists.dialog else { return };
        let Kind::Service(prompt) = &mut dialog.kind else { return };
        if prompt.removing() || prompt.picker.pending.is_some() || dialog.closing {
            return;
        }
        let picker = &mut prompt.picker;
        let token = Arc::new(());
        let ticket = Arc::downgrade(&token);
        picker.pending = Some(token);
        picker.failure = None;
        let request = Request::Choices { cursor: picker.next.clone() };
        let handle = self.window_handle;
        let owner = cx.weak_entity();
        let started = prompt.track.request(request, Some(ticket.clone()), cx, move |result, throttled, cx| {
            let Some(token) = ticket.upgrade() else { return };
            let _ = handle.update(cx, |_, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    let Some(dialog) = &mut this.playlists.dialog else { return };
                    let Kind::Service(prompt) = &mut dialog.kind else { return };
                    let picker = &mut prompt.picker;
                    if dialog.closing || !picker.pending.as_ref().is_some_and(|p| Arc::ptr_eq(p, &token)) {
                        return;
                    }
                    if !prompt.track.current(cx) {
                        dialog.close(cx);
                        cx.notify();
                        return;
                    }
                    let first = picker.items.len();
                    picker.pending = None;
                    picker.failure = match result {
                        Ok(Reply::Choices(page)) => (!picker.append(page)).then_some("playlist-service-load-failed"),
                        _ if throttled => Some("playlist-service-throttled"),
                        _ => Some("playlist-service-load-failed"),
                    };
                    if first == 0 || dialog.focus == Focus::Row(first) {
                        let rows = dialog.rows();
                        let focus = if rows == 0 { Focus::Cancel } else { Focus::Row(first.min(rows - 1)) };
                        dialog.focus(focus, window, cx);
                    }
                    cx.notify();
                });
            });
        });
        if started.is_err() {
            picker.pending = None;
            picker.failure = Some("playlist-service-load-failed");
            let retry = picker.items.len();
            dialog.focus(Focus::Row(retry), window, cx);
        }
        cx.notify();
    }

    pub(super) fn service_prompt_action(&mut self, focus: Focus, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.playlists.dialog else { return };
        let Kind::Service(prompt) = &dialog.kind else { return };
        if dialog.closing || self.playlists.service_saving {
            return;
        }
        let (request, playlist) = match (focus, &prompt.remove) {
            (Focus::Confirm, Some(list)) => (Request::Remove, list.playlist.clone()),
            (Focus::Row(index), None) => {
                let Some(list) = prompt.picker.items.get(index) else {
                    if index == prompt.picker.items.len() && prompt.picker.tail().is_some() {
                        self.load_service_playlists(window, cx);
                    }
                    return;
                };
                (Request::Add { playlist: list.id.clone() }, list.id.clone())
            }
            _ => return,
        };
        let remove = prompt.removing();
        let track = prompt.track.clone();
        let handle = self.window_handle;
        let owner = cx.weak_entity();
        let started = prompt.track.request(request, None, cx, move |result, throttled, cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.playlists.service_saving = false;
                    if !track.approved(cx) {
                        return;
                    }
                    this.service_playlist_changed(&track.source, &playlist, cx);
                    if !track.current(cx) {
                        return;
                    }
                    let Some(error) = edit_error(result, throttled) else {
                        let text = if remove { "playlist-service-removed" } else { "playlist-added" };
                        this.notify_user(tr(text).to_owned(), window, cx);
                        return;
                    };
                    this.notify_error(tr(error).to_owned(), cx);
                });
            });
        });
        dialog.close(cx);
        if started.is_ok() {
            self.playlists.service_saving = true;
            self.notify_user(tr("plugins-busy").to_owned(), window, cx);
        } else {
            self.notify_error(tr("playlist-service-failed").to_owned(), cx);
        }
        cx.notify();
    }
}

// A failed verification read can follow a successful write. Only suggest
// retrying if the plugin knows that the service did not apply the change.
fn edit_error(result: Result<Reply, ()>, throttled: bool) -> Option<&'static str> {
    Some(match result {
        Ok(Reply::Edited(Ok(()))) => return None,
        Ok(Reply::Edited(Err(Failure::Changed))) => "playlist-stale",
        Ok(Reply::Edited(Err(Failure::NotAllowed))) => "playlist-service-denied",
        Ok(Reply::Edited(Err(Failure::Unavailable))) if throttled => "playlist-service-throttled",
        Ok(Reply::Edited(Err(Failure::Unavailable))) => "playlist-service-failed",
        _ => "playlist-service-uncertain",
    })
}

#[cfg(test)]
mod tests {
    use super::{Choices, Destination, Failure, Picker, Reply, edit_error};

    #[test]
    fn throttled_verification_must_not_suggest_repeating_a_write() {
        let unavailable = || Ok(Reply::Edited(Err(Failure::Unavailable)));
        assert_eq!(edit_error(unavailable(), true), Some("playlist-service-throttled"));
        assert_eq!(edit_error(unavailable(), false), Some("playlist-service-failed"));
        let unconfirmed = Ok(Reply::Edited(Err(Failure::Uncertain)));
        assert_eq!(edit_error(unconfirmed, true), Some("playlist-service-uncertain"));
        assert_eq!(edit_error(Err(()), true), Some("playlist-service-uncertain"));
        assert_eq!(edit_error(Ok(Reply::Edited(Ok(()))), true), None);
    }

    #[test]
    fn failed_continuation_preserves_the_visible_page_and_retry_cursor() {
        let page = |id: &str, cursor: Option<&str>| Choices {
            items: vec![Destination { id: id.into(), title: "Morning".into(), subtitle: None }],
            next_cursor: cursor.map(str::to_owned),
        };
        let mut picker = Picker::default();
        assert!(picker.append(page("a", Some("1"))));
        assert!(picker.append(page("b", Some("2"))));
        assert!(!picker.append(page("c", Some("1"))));
        assert!(!picker.append(page("a", Some("3"))));
        assert_eq!(picker.next.as_deref(), Some("2"));
        assert_eq!(picker.items.len(), 2);
        assert!(picker.append(page("c", Some("3"))));
        assert!(picker.append(page("d", None)));
        assert_eq!(picker.items.iter().map(|list| list.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d"]);
        assert!(picker.next.is_none());
    }
}
