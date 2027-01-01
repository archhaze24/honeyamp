//! The selection and the open collection are independent of what's playing.
use super::{App, Browser, Change, Command, Context, Item, Kind, MainWindow, Pin, Request, State, folder, local};
use crate::main_window::{mouse, source::Location};
use gpui::SharedString;
use honeyamp_core::keymap::Context as Keys;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::main_window::source) enum Save {
    Keep,
    Working,
    Saved,
    Incomplete { ready: usize, total: usize },
}

impl Save {
    pub(in crate::main_window::source) fn label(self) -> &'static str {
        match self {
            Self::Keep => "offline-keep",
            Self::Working => "offline-working",
            Self::Saved => "offline-saved",
            Self::Incomplete { .. } => "offline-resume",
        }
    }

    pub(in crate::main_window::source) fn can_start(self) -> bool {
        matches!(self, Self::Keep | Self::Incomplete { .. })
    }
}

impl State {
    pub(super) fn pin(&self, item: &Item, local: bool) -> Option<&Pin> {
        self.library.as_ref()?.lists.iter().map(|(pin, _)| pin).find(|pin| {
            pin.kind == item.kind
                && if local && pin.kind != Kind::Track { super::key(pin) == item.id } else { pin.id == item.id }
        })
    }

    pub(super) fn saving(&self, item: &Item) -> bool {
        self.saving.as_ref().is_some_and(|(kind, id)| *kind == item.kind && *id == item.id)
            || self.queued.iter().any(|change| {
                matches!(change, Change::Keep(row)
                if row.kind == item.kind && row.id == item.id)
            })
    }

    pub(super) fn state(&self, item: &Item, local: bool) -> Option<Save> {
        let library = self.library.as_ref()?;
        if !library.can_pin
            || !match item.kind {
                Kind::Track => item.play,
                Kind::Album | Kind::Playlist => item.open && !local,
                _ => false,
            }
        {
            return None;
        }
        if self.saving(item) {
            return Some(Save::Working);
        }
        let Some(pin) = self.pin(item, local) else { return Some(Save::Keep) };
        if let Some(&(ready, total)) = self.incomplete.get(&super::key(pin)) {
            return Some(Save::Incomplete { ready, total });
        }
        Some(Save::Saved)
    }
}

impl Location {
    /// An album opened via a track's album link can have a heading but no
    /// subject or parent tile. Only accept a link back to this exact detail.
    pub(in crate::main_window::source) fn offline_heading(&self) -> Option<Item> {
        let Request::Detail { id, .. } = &self.request else { return None };
        if local(&self.request) || self.page.form.is_some() {
            return None;
        }
        let heading = self.page.heading.as_ref()?;
        let kind = if let Some(subject) = &self.page.subject {
            if subject.id != *id {
                return None;
            }
            subject.kind
        } else {
            self.native.origin.or_else(|| {
                self.page
                    .items
                    .first()
                    .filter(|row| row.kind == Kind::Track && row.album_id.as_ref() == Some(id))
                    .map(|_| Kind::Album)
            })?
        };
        if !matches!(kind, Kind::Album | Kind::Playlist) {
            return None;
        }
        let mut item = folder(id.clone(), kind, heading.title.clone(), heading.subtitle.clone());
        item.artwork = heading.artwork.clone();
        Some(item)
    }

    pub(in crate::main_window::source) fn offline_hint(&self, list: bool, cx: &App) -> Option<SharedString> {
        let context = if self.track_context(cx) { Keys::Album } else { Keys::Grid };
        let command = if list { Command::KeepListOffline } else { Command::KeepOffline };
        mouse::shortcut_hint(cx, context, &command)
    }
}

impl Browser {
    pub(in crate::main_window::source) fn save_heading(&self) -> Option<Save> {
        let loc = self.current.as_ref()?;
        self.offline.state(&loc.offline_heading()?, false)
    }

    // Only the matching page can replace the generic retry message with an
    // inline count and Resume download. A transfer can outlive that page.
    pub(super) fn showing_resume(&self, target: Option<(Kind, String)>) -> bool {
        let Some((kind, id)) = target else { return false };
        let Some(loc) = self.current.as_ref() else { return false };
        self.active
            && self.preview.is_none()
            && loc.native.filter.is_none()
            && loc.offline_heading().is_some_and(|item| {
                item.kind == kind
                    && item.id == id
                    && matches!(self.offline.state(&item, false), Some(Save::Incomplete { .. }))
            })
    }

    fn keep_target(&self, whole: bool, cx: &App) -> Option<(Item, Save)> {
        if !self.active || self.preview.is_some() || self.waiting_for_destination() || self.blocks_input() {
            return None;
        }
        let loc = self.current.as_ref()?;
        let item = if loc.native.navigation.is_some() {
            if !whole && let Some(track) = loc.header_track() { track.clone() } else { loc.offline_heading()? }
        } else if whole {
            if let Some((key, _)) = &loc.native.panel
                && key.0 as usize == loc.cursor
            {
                loc.page.items.get(loc.cursor)?.clone()
            } else {
                loc.offline_heading()?
            }
        } else {
            let item = loc.focused_item(cx)?;
            if loc.native.grid.as_ref().is_some_and(|g| g.read(cx).in_tracks()) && item.kind != Kind::Track {
                return None;
            }
            item.clone()
        };
        let state = self.offline.state(&item, self.showing_offline())?;
        Some((item, state))
    }

    pub(in crate::main_window::source) fn can_keep(&self, whole: bool, cx: &App) -> bool {
        self.keep_target(whole, cx).is_some_and(|(_, state)| state.can_start())
    }
}

impl MainWindow {
    pub(in crate::main_window::source) fn keep_offline(&mut self, whole: bool, cx: &mut Context<Self>) {
        if let Some((item, state)) = self.source.keep_target(whole, cx)
            && state.can_start()
        {
            self.change_offline(Change::Keep(Box::new(item)), cx);
        }
    }
}
