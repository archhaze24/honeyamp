//! Playlist prompts keep the displayed revision and the order in which tracks were picked.
use std::ops::Range;

use gpui::{prelude::*, *};
use honeyamp_core::{
    catalog::Catalog,
    keys::Key,
    library::{TrackKey, ids::fold_name},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    motion::{Clock, Motion, Tween},
    text_input::{SelectAll, TextInput, TextInputEvent},
    theme::Frame,
    tint::Palette,
};

use super::{Change, MainWindow, PlaylistSummary, PlaylistTrack};
use crate::{keyseq, main_window::popup_motion::PopupMotion};

pub(super) enum Kind {
    New(Vec<PlaylistTrack>),
    Rename(PlaylistSummary),
    Delete(PlaylistSummary),
    AddTo(Vec<PlaylistTrack>),
    AddTracks(PlaylistSummary),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Input,
    Row(usize),
    Cancel,
    Confirm,
}

struct Song {
    key: TrackKey,
    title: String,
    search: String,
}

fn songs(catalog: &Catalog) -> Vec<Song> {
    let library = catalog.library();
    let mut songs = Vec::new();
    for album in catalog.albums().iter().filter_map(|&id| library.album(id)) {
        for id in album.track_ids() {
            let Some(track) = library.track(id) else { continue };
            if catalog.track(track.key) != Some(id) {
                continue;
            }
            songs.push(Song {
                key: track.key,
                title: format!("{} · {} · {}", track.title, track.artist, album.title).replace(['\n', '\r'], " "),
                search: fold_name(&format!("{} {} {} {}", track.title, track.artist, album.title, album.artist)),
            });
        }
    }
    songs
}

pub(in crate::main_window) struct Dialog {
    kind: Kind,
    prior: Option<FocusHandle>,
    handle: FocusHandle,
    input: Entity<TextInput>,
    focus: Focus,
    // Keep the count visible while the save already owns the tracks and the card fades out.
    pick_count: usize,
    destinations: Vec<PlaylistSummary>,
    loading: Option<Task<()>>,
    songs: Vec<Song>,
    visible: Vec<usize>,
    selected: Vec<usize>,
    scroll: UniformListScrollHandle,
    motion: PopupMotion,
    shown: Tween,
    closing: bool,
}

impl Dialog {
    fn filter(&mut self, cx: &App) {
        let query = fold_name(self.input.read(cx).text());
        let words: Vec<_> = query.split_whitespace().collect();
        self.visible = self
            .songs
            .iter()
            .enumerate()
            .filter(|(_, song)| words.iter().all(|word| song.search.contains(word)))
            .map(|(index, _)| index)
            .collect();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn has_input(&self) -> bool {
        matches!(self.kind, Kind::New(_) | Kind::Rename(_) | Kind::AddTracks(_))
    }

    fn ready(&self, cx: &App) -> bool {
        match self.kind {
            Kind::New(_) | Kind::Rename(_) => {
                let name = self.input.read(cx).text().trim();
                !name.is_empty() && !name.contains('\0')
            }
            Kind::AddTo(_) => false,
            Kind::AddTracks(_) => !self.selected.is_empty(),
            Kind::Delete(_) => true,
        }
    }

    fn rows(&self) -> usize {
        match self.kind {
            Kind::AddTo(_) => self.destinations.len() + 1,
            Kind::AddTracks(_) => self.visible.len(),
            _ => 0,
        }
    }

    fn focus(&mut self, focus: Focus, window: &mut Window, cx: &mut Context<MainWindow>) {
        self.focus = focus;
        if let Focus::Row(index) = focus {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        if focus == Focus::Input {
            window.focus(&self.input.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&self.handle, cx);
        }
        cx.notify();
    }

    fn step(&self, backward: bool, tab: bool, cx: &App) -> Focus {
        let rows = self.rows();
        let first = if self.has_input() {
            Focus::Input
        } else if rows > 0 {
            Focus::Row(0)
        } else {
            Focus::Cancel
        };
        let last = if self.ready(cx) { Focus::Confirm } else { Focus::Cancel };
        match (self.focus, backward) {
            (Focus::Input, true) => last,
            (Focus::Input, false) if rows > 0 => Focus::Row(0),
            (Focus::Row(_), false) if tab && self.ready(cx) => Focus::Confirm,
            (Focus::Row(i), false) if !tab && i + 1 < rows => Focus::Row(i + 1),
            (Focus::Row(i), true) if !tab && i > 0 => Focus::Row(i - 1),
            (Focus::Row(_), true) if self.has_input() => Focus::Input,
            (Focus::Row(_), true) => last,
            (Focus::Cancel, true) if rows > 0 => Focus::Row(rows - 1),
            (Focus::Cancel, true) if self.has_input() => Focus::Input,
            (Focus::Cancel, true) => last,
            (Focus::Cancel, false) if last == Focus::Confirm => last,
            (Focus::Cancel | Focus::Confirm, false) => first,
            _ => Focus::Cancel,
        }
    }
}

impl MainWindow {
    pub(super) fn open_playlist_dialog(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let prior = window.focused(cx);
        let search = matches!(kind, Kind::AddTracks(_));
        let placeholder = tr(if search { "playlist-search" } else { "playlist-name" });
        let input = cx.new(|cx| TextInput::new(placeholder, window, cx));
        cx.subscribe_in(&input, window, |this, input, event: &TextInputEvent, _, cx| {
            if *event == TextInputEvent::Changed
                && let Some(dialog) = &mut this.playlists.dialog
                && &dialog.input == input
            {
                if matches!(dialog.kind, Kind::AddTracks(_)) {
                    dialog.filter(cx);
                }
                cx.notify();
            }
        })
        .detach();
        let destinations = if matches!(kind, Kind::AddTo(_)) {
            self.playlists.lists.iter().map(|list| list.summary.clone()).collect()
        } else {
            Vec::new()
        };
        let mut dialog = Dialog {
            pick_count: match &kind {
                Kind::New(tracks) | Kind::AddTo(tracks) => tracks.len(),
                _ => 0,
            },
            kind,
            prior,
            handle: cx.focus_handle(),
            input,
            focus: Focus::Cancel,
            destinations,
            loading: None,
            songs: Vec::new(),
            visible: Vec::new(),
            selected: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            motion: PopupMotion::default(),
            shown: Clock::global(cx).tween(0.0, 1.0, Motion::POPUP_SHOW),
            closing: false,
        };
        if let Kind::Rename(list) = &dialog.kind {
            dialog.input.update(cx, |input, cx| input.set_text(&list.name, window, cx));
            let handle = dialog.input.read(cx).focus_handle(cx);
            window.on_next_frame(move |window, cx| {
                if handle.is_focused(window) {
                    handle.dispatch_action(&SelectAll, window, cx);
                }
            });
        }
        if search && let Some(catalog) = self.playlists.catalog.clone() {
            let job = cx.background_spawn(async move { songs(&catalog) });
            dialog.loading = Some(cx.spawn(async move |view, cx| {
                let songs = job.await;
                view.update(cx, |view, cx| {
                    if let Some(dialog) = &mut view.playlists.dialog {
                        dialog.songs = songs;
                        dialog.filter(cx);
                        dialog.loading = None;
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
        let first = match dialog.kind {
            Kind::Delete(_) => Focus::Cancel,
            Kind::AddTo(_) => Focus::Row(0),
            _ => Focus::Input,
        };
        dialog.focus(first, window, cx);
        self.playlists.dialog = Some(dialog);
    }

    fn playlist_dialog_action(&mut self, focus: Focus, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.playlists.dialog else { return };
        if dialog.closing {
            return;
        }
        let change = match focus {
            Focus::Cancel => None,
            Focus::Input => {
                dialog.focus(Focus::Input, window, cx);
                return;
            }
            Focus::Row(index) => match &mut dialog.kind {
                Kind::AddTo(tracks) if index == 0 => {
                    dialog.kind = Kind::New(std::mem::take(tracks));
                    dialog.motion.layer(1);
                    dialog.focus(Focus::Input, window, cx);
                    return;
                }
                Kind::AddTo(tracks) => {
                    let Some(list) = dialog.destinations.get(index - 1) else { return };
                    Some(Change::Append(list.clone(), std::mem::take(tracks)))
                }
                Kind::AddTracks(_) => {
                    let Some(&song) = dialog.visible.get(index) else { return };
                    if let Some(place) = dialog.selected.iter().position(|&i| i == song) {
                        dialog.selected.remove(place);
                    } else {
                        dialog.selected.push(song);
                    }
                    dialog.focus(focus, window, cx);
                    return;
                }
                _ => return,
            },
            Focus::Confirm if dialog.ready(cx) => {
                let name = dialog.input.read(cx).text().trim().to_owned();
                Some(match &mut dialog.kind {
                    Kind::New(tracks) => Change::Create(name, std::mem::take(tracks)),
                    Kind::Rename(list) => Change::Rename(list.clone(), name),
                    Kind::Delete(list) => Change::Delete(list.clone()),
                    Kind::AddTracks(list) => Change::Append(
                        list.clone(),
                        dialog.selected.iter().map(|&i| PlaylistTrack::Local(dialog.songs[i].key)).collect(),
                    ),
                    Kind::AddTo(_) => return,
                })
            }
            Focus::Confirm => return,
        };
        let clock = Clock::global(cx);
        dialog.closing = true;
        dialog.shown = clock.tween(dialog.shown.value(clock.now()), 0.0, Motion::POPUP_HIDE);
        if let Some(change) = change {
            self.save_playlist(change, cx);
        }
        cx.notify();
    }

    pub(in crate::main_window) fn playlist_dialog_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.playlists.dialog else { return };
        if dialog.closing {
            cx.stop_propagation();
            return;
        }
        let typing = dialog.focus == Focus::Input;
        let Some((stroke, _)) = keyseq::read(key, keyseq::layout(cx), typing) else { return };
        let mods = stroke.modifiers;
        let mut focus = None;
        let mut action = None;
        match stroke.key {
            Key::Escape => action = Some(Focus::Cancel),
            Key::Enter if (mods.ctrl || mods.cmd) && matches!(dialog.kind, Kind::AddTracks(_)) => {
                action = Some(Focus::Confirm);
            }
            _ if mods.ctrl || mods.cmd || mods.alt => return,
            Key::Enter if typing && matches!(dialog.kind, Kind::AddTracks(_)) => action = Some(Focus::Row(0)),
            Key::Enter if typing => action = Some(Focus::Confirm),
            Key::Enter => action = Some(dialog.focus),
            Key::Tab => focus = Some(dialog.step(mods.shift, true, cx)),
            Key::Up => focus = Some(dialog.step(true, false, cx)),
            Key::Down => focus = Some(dialog.step(false, false, cx)),
            _ if typing => return,
            Key::Space => return,
            Key::Char('k' | 'h') | Key::Left => focus = Some(dialog.step(true, false, cx)),
            Key::Char('j' | 'l') | Key::Right => focus = Some(dialog.step(false, false, cx)),
            Key::Char('/') if dialog.has_input() => focus = Some(Focus::Input),
            Key::Home if dialog.rows() > 0 => focus = Some(Focus::Row(0)),
            Key::End if dialog.rows() > 0 => focus = Some(Focus::Row(dialog.rows() - 1)),
            _ => {}
        }
        if let Some(focus) = focus {
            dialog.focus(focus, window, cx);
        }
        if let Some(action) = action {
            self.playlist_dialog_action(action, window, cx);
        }
        cx.stop_propagation();
    }

    pub(in crate::main_window) fn render_playlist_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(dialog) = &self.playlists.dialog else { return div().into_any_element() };
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let amount = dialog.shown.value(frame.now);
        if !dialog.shown.done(frame.now) {
            honeyamp_ui::debug::animate(window, cx, "playlist-dialog");
        } else if dialog.closing {
            let entity = cx.entity();
            window.defer(cx, move |window, cx| {
                entity.update(cx, |this, cx| {
                    if this.playlists.dialog.as_ref().is_some_and(|dialog| dialog.closing) {
                        if let Some(prior) = this.playlists.dialog.take().and_then(|dialog| dialog.prior) {
                            window.focus(&prior, cx);
                        } else {
                            this.restore_focus(window, cx);
                        }
                        cx.notify();
                    }
                });
            });
        }
        let motion = &dialog.motion;
        motion.begin(window, cx);
        motion.opacity(amount);
        let (heading, label) = match &dialog.kind {
            Kind::New(_) => ("playlist-new", "playlist-create"),
            Kind::Rename(_) => ("playlist-rename", "playlist-save"),
            Kind::Delete(_) => ("playlist-delete", "playlist-delete"),
            Kind::AddTo(_) => ("playlist-add", ""),
            Kind::AddTracks(_) => ("playlist-add-tracks", "playlist-add-tracks"),
        };
        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) - 24.0).clamp(1.0, 460.0);
        let mut card = div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .w(px(width))
            .p(px(20.0))
            .rounded(px(16.0))
            .border_1()
            .border_color(palette.line)
            .bg(palette.overlay)
            .shadow_lg()
            .occlude()
            .track_focus(&dialog.handle)
            .child(
                div()
                    .text_size(px(20.0))
                    .line_height(px(25.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(heading).trim_end_matches('…')),
            );
        let target = match &dialog.kind {
            Kind::Delete(list) | Kind::AddTracks(list) => Some(list.name.clone()),
            Kind::AddTo(_) | Kind::New(_) if dialog.pick_count > 0 => Some(count(dialog.pick_count)),
            _ => None,
        };
        if let Some(target) = target {
            card = card.child(div().truncate().text_color(palette.text_2).child(target));
        }
        if matches!(dialog.kind, Kind::Delete(_)) {
            card = card.child(div().child(tr("playlist-confirm")));
        }
        if dialog.has_input() {
            card = card.child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .w_full()
                    .h(px(36.0))
                    .px(px(9.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(palette.line)
                    .bg(white(0.055))
                    .when(dialog.focus == Focus::Input, |field| field.child(motion.marker()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.playlist_dialog_action(Focus::Input, window, cx);
                        }),
                    )
                    .child(dialog.input.clone()),
            );
        }
        if matches!(dialog.kind, Kind::AddTo(_) | Kind::AddTracks(_)) {
            let rows = dialog.rows();
            let height = (f32::from(viewport.height) - 250.0).clamp(36.0, 288.0);
            let height = if dialog.has_input() { height } else { height.min(rows as f32 * 36.0) };
            if rows == 0 {
                let empty = if dialog.loading.is_some() { "app-loading" } else { "app-no-match" };
                card = card.child(div().h(px(height)).text_color(palette.text_3).child(tr(empty)));
            } else {
                card = card.child(
                    uniform_list(
                        "playlist-dialog-choices",
                        rows,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            let Some(dialog) = &this.playlists.dialog else { return Vec::new() };
                            range.filter_map(|index| dialog.row(index, palette, cx)).collect()
                        }),
                    )
                    .track_scroll(&dialog.scroll)
                    .w_full()
                    .h(px(height)),
                );
            }
        }
        let mut actions = div().flex().gap(px(8.0)).justify_end().flex_wrap();
        actions = actions.child(dialog.button(Focus::Cancel, tr("ui-cancel").to_owned(), palette, cx));
        if !label.is_empty() {
            let mut text = tr(label).trim_end_matches('…').to_owned();
            if !dialog.selected.is_empty() {
                text.push_str(&format!(" ({})", dialog.selected.len()));
            }
            actions = actions.child(dialog.button(Focus::Confirm, text, palette, cx));
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .font_family(frame.font)
            .text_size(px(13.0))
            .line_height(px(18.0))
            .text_color(palette.text)
            .opacity(amount)
            .child(div().absolute().inset_0().bg(Rgba { a: 0.56, ..rgb(0) }).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.playlist_dialog_action(Focus::Cancel, window, cx);
                }),
            ))
            .child(card.child(actions))
            .child(motion.overlay())
            .into_any_element()
    }
}

fn count(value: usize) -> String {
    honeyamp_i18n::format("ui-tracks", &[("count", value.into())])
}

fn white(a: f32) -> Rgba {
    Rgba { a, ..rgb(0xffffff) }
}

impl Dialog {
    fn row(&self, index: usize, palette: Palette, cx: &mut Context<MainWindow>) -> Option<Stateful<Div>> {
        let focus = Focus::Row(index);
        let (title, meta, selected) = match self.kind {
            Kind::AddTo(_) if index == 0 => (format!("+  {}", tr("playlist-new")), None, false),
            Kind::AddTo(_) => {
                let list = self.destinations.get(index - 1)?;
                (list.name.clone(), Some(count(list.entry_count)), false)
            }
            Kind::AddTracks(_) => {
                let &id = self.visible.get(index)?;
                let place = self.selected.iter().position(|&i| i == id);
                (self.songs[id].title.clone(), place.map(|n| format!("✓ {}", n + 1)), place.is_some())
            }
            _ => return None,
        };
        let amount = self.motion.value(format!("choice-{index}"), selected || self.focus == focus);
        Some(
            div()
                .id(("playlist-dialog-row", index))
                .relative()
                .flex()
                .items_center()
                .w_full()
                .h(px(36.0))
                .px(px(10.0))
                .gap(px(8.0))
                .rounded(px(8.0))
                .bg(palette.accent_wash(0.12 * amount))
                .cursor_pointer()
                .hover(|row| row.bg(white(0.08)))
                .when(self.focus == focus, |row| row.child(self.motion.marker()))
                .when(selected, |row| row.text_color(palette.accent_soft))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .children(meta.map(|info| div().flex_none().text_size(px(12.0)).child(info)))
                .on_click(cx.listener(move |this, _, window, cx| this.playlist_dialog_action(focus, window, cx))),
        )
    }

    fn button(&self, focus: Focus, label: String, palette: Palette, cx: &mut Context<MainWindow>) -> Stateful<Div> {
        let primary = focus == Focus::Confirm;
        let enabled = !primary || self.ready(cx);
        let danger = primary && matches!(self.kind, Kind::Delete(_));
        let bg = if danger {
            rgb(0xb53842)
        } else if primary {
            palette.accent
        } else {
            white(0.08)
        };
        div()
            .id(if primary { "playlist-confirm" } else { "playlist-cancel" })
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .h(px(34.0))
            .px(px(12.0))
            .rounded(px(8.0))
            .bg(bg)
            .opacity(if enabled { 1.0 } else { 0.45 })
            .when(primary && !danger, |button| button.text_color(palette.ink))
            .when(self.focus == focus, |button| button.child(self.motion.marker()))
            .child(div().truncate().child(label))
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(|button| button.opacity(0.86))
                    .on_click(cx.listener(move |this, _, window, cx| this.playlist_dialog_action(focus, window, cx)))
            })
    }
}
