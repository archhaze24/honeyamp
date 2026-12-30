//! Playlist prompts keep the displayed revision and the order in which tracks were picked.
use std::ops::Range;

use gpui::{prelude::*, *};
use honeyamp_core::keys::Key;
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::hover_surface,
    keyboard_cursor,
    motion::{Clock, Motion, Tween},
    text_input::{TextInput, TextInputEvent},
    theme::{Frame, radius},
    tint::Palette,
};

use super::{Board, Change, MainWindow, PlaylistSummary, PlaylistTrack};
use crate::keyseq;
use crate::main_window::{PopupMotion, moves_focus};

#[path = "rules.rs"]
mod rules;
#[path = "service.rs"]
mod service;
use rules::{Cell, Rules};

const ROW: f32 = 36.0;
const MAX_ROWS: usize = 8;

fn reveal_choice(key: Key, index: usize, offset: f32, height: f32) -> bool {
    let top = index as f32 * ROW + offset;
    (moves_focus(key) || key == Key::Enter) && height > 0.0 && (top < -0.5 || top + ROW > height + 0.5)
}

pub(super) enum Kind {
    New(Vec<PlaylistTrack>),
    Rename(PlaylistSummary),
    Delete(PlaylistSummary),
    AddTo { tracks: Vec<PlaylistTrack>, destinations: Vec<PlaylistSummary> },
    Service(Box<service::Prompt>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Input,
    StartRules,
    Rule(Cell),
    Row(usize),
    Cancel,
    Confirm,
}

pub(in crate::main_window) struct Dialog {
    kind: Kind,
    prior: Option<FocusHandle>,
    handle: FocusHandle,
    input: Entity<TextInput>,
    focus: Focus,
    rules: Option<Rules>,
    // Keep the count visible while the save already owns the tracks and the card fades out.
    pick_count: usize,
    scroll: UniformListScrollHandle,
    motion: PopupMotion,
    shown: Tween,
    closing: bool,
}

impl Board {
    pub(in crate::main_window) fn editing_text(&self) -> bool {
        self.dialog.as_ref().is_some_and(|dialog| !dialog.closing && dialog.focused_input().is_some())
    }

    fn visible_dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref().or(self.fading_picker.as_deref())
    }
}

impl Dialog {
    pub(super) fn close(&mut self, cx: &App) {
        if let Some(rules) = &mut self.rules {
            rules.cancel();
        }
        let clock = Clock::global(cx);
        self.closing = true;
        self.shown = clock.tween(self.shown.value(clock.now()), 0.0, Motion::CARD_HIDE);
    }

    fn has_input(&self) -> bool {
        matches!(self.kind, Kind::New(_) | Kind::Rename(_))
    }

    fn ready(&self, cx: &App) -> bool {
        if let Some(rules) = &self.rules {
            return rules.ready(cx) && !self.input.read(cx).text().trim().is_empty();
        }
        match self.kind {
            Kind::New(_) | Kind::Rename(_) => {
                let name = self.input.read(cx).text().trim();
                !name.is_empty() && !name.contains('\0')
            }
            Kind::AddTo { .. } => false,
            Kind::Service(ref prompt) => prompt.removing(),
            Kind::Delete(_) => true,
        }
    }

    fn rows(&self) -> usize {
        match self.kind {
            Kind::AddTo { ref destinations, .. } => destinations.len() + 1,
            Kind::Service(ref prompt) => prompt.rows(),
            _ => 0,
        }
    }

    fn hidden_destination(&self, key: Key) -> bool {
        let Focus::Row(index) = self.focus else { return false };
        let state = self.scroll.0.borrow();
        // A second key can arrive before GPUI lays out the previous keyboard move.
        if state.deferred_scroll_to_item.as_ref().is_some_and(|pending| pending.item_index == index) {
            return false;
        }
        let scroll = &state.base_handle;
        reveal_choice(key, index, scroll.offset().y.into(), scroll.bounds().size.height.into())
    }

    fn focus(&mut self, focus: Focus, window: &mut Window, cx: &mut Context<MainWindow>) {
        self.focus = focus;
        if let Focus::Row(index) = focus {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        if let Focus::Rule(cell) = focus
            && let Some(index) = cell.index()
        {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        if let Some(input) = self.focused_input() {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&self.handle, cx);
        }
        cx.notify();
    }

    fn step(&self, backward: bool, tab: bool, cx: &App) -> Focus {
        if self.rules.is_some() || self.offer_rules(cx) {
            return self.rule_step(backward, cx);
        }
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
            (Focus::Row(i), false) if !tab && i + 1 < rows => Focus::Row(i + 1),
            (Focus::Row(i), true) if !tab && i > 0 => Focus::Row(i - 1),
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
        if self.dialog_open() || super::super::setup::loading(cx) {
            return;
        }
        let prior = window.focused(cx);
        let input = cx.new(|cx| TextInput::new(tr("playlist-name"), window, cx));
        cx.subscribe_in(&input, window, |this, input, event: &TextInputEvent, _, cx| {
            if *event == TextInputEvent::Changed
                && let Some(dialog) = &this.playlists.dialog
                && &dialog.input == input
            {
                if dialog.rules.is_some() {
                    this.preview_rules(cx);
                }
                cx.notify();
            }
        })
        .detach();
        let clock = Clock::global(cx);
        let now = clock.now();
        let shown = self
            .playlists
            .fading_picker
            .take()
            .filter(|_| matches!(kind, Kind::AddTo { .. }))
            .map_or(0.0, |picker| picker.shown.value(now));
        let mut dialog = Dialog {
            pick_count: match &kind {
                Kind::New(tracks) | Kind::AddTo { tracks, .. } => tracks.len(),
                _ => 0,
            },
            kind,
            prior,
            handle: cx.focus_handle(),
            input,
            focus: Focus::Cancel,
            rules: None,
            scroll: UniformListScrollHandle::new(),
            motion: PopupMotion::default(),
            shown: clock.tween_at(now, shown, 1.0, Motion::CARD_SHOW),
            closing: false,
        };
        if let Kind::Rename(list) = &dialog.kind {
            dialog.input.update(cx, |input, cx| input.set_selected_text(&list.name, window, cx));
        }
        let first = match dialog.kind {
            Kind::Delete(_) | Kind::Service(_) => Focus::Cancel,
            Kind::AddTo { .. } => Focus::Row(0),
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
        if matches!(dialog.kind, Kind::Service(_)) && focus != Focus::Cancel {
            return self.service_prompt_action(focus, window, cx);
        }
        let change = match focus {
            Focus::Cancel => None,
            Focus::StartRules => return self.start_rules(window, cx),
            Focus::Rule(cell) => return self.edit_rule(cell, window, cx),
            Focus::Confirm if dialog.rules.is_some() => {
                if dialog.ready(cx) {
                    self.request_rules(rules::Operation::Save, cx);
                }
                return;
            }
            Focus::Input => {
                dialog.focus(Focus::Input, window, cx);
                return;
            }
            Focus::Row(index) => match &mut dialog.kind {
                Kind::AddTo { tracks, .. } if index == 0 => {
                    dialog.kind = Kind::New(std::mem::take(tracks));
                    dialog.motion.layer(1);
                    dialog.focus(Focus::Input, window, cx);
                    return;
                }
                Kind::AddTo { tracks, destinations } => {
                    let Some(list) = destinations.get(index - 1) else { return };
                    Some(Change::Append(list.clone(), std::mem::take(tracks)))
                }
                _ => return,
            },
            Focus::Confirm if dialog.ready(cx) => {
                let name = dialog.input.read(cx).text().trim().to_owned();
                Some(match &mut dialog.kind {
                    Kind::New(tracks) => Change::Create(name, std::mem::take(tracks)),
                    Kind::Rename(list) => Change::Rename(list.clone(), name),
                    Kind::Delete(list) => Change::Delete(list.clone()),
                    Kind::AddTo { .. } | Kind::Service(_) => return,
                })
            }
            Focus::Confirm => return,
        };
        dialog.close(cx);
        if let Some(change) = change {
            self.save_playlist(change, cx);
        }
        cx.notify();
    }

    pub(in crate::main_window) fn playlist_dialog_key(
        &mut self,
        key: &Keystroke,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.playlists.dialog else { return };
        if dialog.closing {
            cx.stop_propagation();
            return;
        }
        let typing = dialog.focused_input().is_some();
        let Some((stroke, _)) = keyseq::read(key, keyseq::layout(cx), typing) else { return };
        let mods = stroke.modifiers;
        let mut focus = None;
        let mut action = None;
        match stroke.key {
            Key::Escape => action = Some(Focus::Cancel),
            _ if mods.ctrl || mods.cmd || mods.alt => return,
            Key::Enter if typing => action = Some(Focus::Confirm),
            // A wheel gesture can hide the row. Wait for a new press before moving or appending.
            _ if dialog.hidden_destination(stroke.key) => {
                cx.default_global::<keyseq::ShortcutPress>().capture(&key.key);
                focus = Some(dialog.focus);
            }
            Key::Enter => action = Some(dialog.focus),
            Key::Tab => focus = Some(dialog.step(mods.shift, true, cx)),
            Key::Up => focus = Some(dialog.rule_vertical(true, cx)),
            Key::Down => focus = Some(dialog.rule_vertical(false, cx)),
            _ if typing => return,
            Key::Space if dialog.rules.is_some() || dialog.focus == Focus::StartRules => action = Some(dialog.focus),
            Key::Space => return,
            Key::Char('k') => focus = Some(dialog.rule_vertical(true, cx)),
            Key::Char('j') => focus = Some(dialog.rule_vertical(false, cx)),
            Key::Char('h') | Key::Left => focus = Some(dialog.step(true, false, cx)),
            Key::Char('l') | Key::Right => focus = Some(dialog.step(false, false, cx)),
            Key::Char('/') if dialog.has_input() => focus = Some(Focus::Input),
            Key::Home if dialog.rows() > 0 => focus = Some(Focus::Row(0)),
            Key::End if dialog.rows() > 0 => focus = Some(Focus::Row(dialog.rows() - 1)),
            _ => {}
        }
        if let Some(focus) = focus {
            if keyboard_cursor::show(window, cx) {
                dialog.motion.jump();
            } else if held {
                dialog.motion.follow();
            }
            dialog.focus(focus, window, cx);
        }
        if let Some(action) = action
            && !held
        {
            self.playlist_dialog_action(action, window, cx);
        }
        cx.stop_propagation();
    }

    pub(in crate::main_window) fn finish_playlist_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut dialog) = self.playlists.dialog.take_if(|dialog| dialog.closing) {
            let prior = dialog.prior.take();
            // The picker reads its destinations off the UI thread. Keep painting
            // the old list until the new one arrives or the fade ends.
            if matches!(dialog.kind, Kind::AddTo { .. }) && !dialog.shown.done(Clock::global(cx).now()) {
                self.playlists.fading_picker = Some(Box::new(dialog));
            }
            if let Some(prior) = prior {
                window.focus(&prior, cx);
            } else {
                self.restore_focus(window, cx);
            }
            cx.notify();
        }
    }

    pub(in crate::main_window) fn render_playlist_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.playlists.fading_picker.is_some() {
            let now = Clock::global(cx).now();
            let replace = !self.panel_available();
            self.playlists.fading_picker.take_if(|picker| replace || picker.shown.done(now));
        }
        let dialog = self.playlists.visible_dialog()?;
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let amount = dialog.shown.value(frame.now);
        if !dialog.shown.done(frame.now) {
            honeyamp_ui::debug::animate(window, cx, "playlist-dialog");
        } else if dialog.closing {
            let entity = cx.entity();
            window.defer(cx, move |window, cx| {
                entity.update(cx, |this, cx| this.finish_playlist_close(window, cx));
            });
        }
        let motion = &dialog.motion;
        motion.begin(window, cx);
        motion.opacity(amount);
        let (heading, label) = match &dialog.kind {
            _ if dialog.rules.is_some() => ("playlist-rules", "playlist-save"),
            Kind::New(_) => ("playlist-new", "playlist-create"),
            Kind::Rename(_) => ("playlist-rename", "playlist-save"),
            Kind::Delete(_) => ("playlist-delete", "playlist-delete"),
            Kind::AddTo { .. } => ("playlist-add", ""),
            Kind::Service(prompt) if prompt.removing() => ("playlist-service-remove", "app-delete"),
            Kind::Service(_) => ("playlist-add", ""),
        };
        let viewport = window.viewport_size();
        let max_width = if dialog.rules.is_some() { 620.0 } else { 460.0 };
        let width = (f32::from(viewport.width) - 24.0).clamp(1.0, max_width);
        let fade = honeyamp_ui::fades::CardFade::new(amount);
        let surface = div()
            .relative()
            .opacity(fade.surface)
            .w(px(width))
            .p(px(20.0))
            .rounded(px(16.0))
            .border_1()
            .border_color(palette.line)
            .bg(honeyamp_ui::tint::over(palette.overlay, palette.ground))
            .shadow_lg()
            .occlude()
            .track_focus(&dialog.handle);
        let mut card = div().flex().flex_col().gap(px(14.0)).opacity(fade.content).child(
            div()
                .text_size(px(20.0))
                .line_height(px(25.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr(heading).trim_end_matches('…')),
        );
        let target = match &dialog.kind {
            Kind::Delete(list) => Some(list.name.clone()),
            Kind::Service(prompt) => Some(prompt.target()),
            Kind::AddTo { .. } | Kind::New(_) if dialog.pick_count > 0 => Some(count(dialog.pick_count)),
            _ => None,
        };
        if let Some(target) = target {
            card = card.child(div().truncate().text_color(palette.text_2).child(target));
        }
        if matches!(dialog.kind, Kind::Delete(_)) {
            card = card.child(div().child(tr("playlist-confirm")));
        }
        if let Kind::Service(prompt) = &dialog.kind {
            card = card.child(div().truncate().child(prompt.track_label()));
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
        let rows = dialog.rows();
        let list = |height, cx: &mut Context<Self>| {
            uniform_list(
                "playlist-dialog-choices",
                rows,
                cx.processor(move |this, range: Range<usize>, window, cx| {
                    let Some(dialog) = this.playlists.visible_dialog() else { return Vec::new() };
                    range.filter_map(|index| dialog.row(index, palette, window, cx)).collect()
                }),
            )
            .track_scroll(&dialog.scroll)
            .w_full()
            .h(px(height))
        };
        let available = (f32::from(viewport.height) - 250.).max(ROW);
        let height = available.min(ROW * rows.min(MAX_ROWS) as f32);
        if let Kind::Service(prompt) = &dialog.kind
            && !prompt.removing()
        {
            // Reserve one row while the request runs. Grow the card in place
            // when the first or next batch arrives, including after a retry.
            let error = prompt.failed();
            let status = if error { if width < 380. { 70. } else { 50. } } else { 0. };
            let target = height.max(ROW).min((available - status).max(ROW));
            let height = motion.dimension("picker-rows".into(), target).min(available);
            let extra = motion.dimension("picker-error".into(), status);
            let visible = motion.visibility("picker-results", rows > 0);
            let mut panel = div().relative().flex().flex_col().h(px(height + extra)).overflow_hidden();
            if rows > 0 {
                panel = panel.child(div().h(px(height)).flex_none().opacity(visible).child(list(height, cx)));
            }
            if let Some(message) = prompt.message() {
                let alpha = if error { (extra / status).min(1.) } else { 1. - visible };
                panel = panel.child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .text_color(palette.text_2)
                        .line_height(px(19.))
                        .opacity(alpha)
                        .child(div().min_w_0().flex_1().child(message)),
                );
            }
            card = card.child(panel);
        } else if rows > 0 {
            card = card.child(list(height, cx));
        }
        let mut actions = div().flex().gap(px(8.0)).justify_end().flex_wrap();
        if let Some(rules) = &dialog.rules {
            card = card.child(dialog.rule_panel(rules, palette, viewport, cx));
        } else if dialog.offer_rules(cx) {
            actions = actions.child(dialog.button(Focus::StartRules, tr("playlist-rules").to_owned(), palette, cx));
        }
        actions = actions.child(dialog.button(Focus::Cancel, tr("ui-cancel").to_owned(), palette, cx));
        if !label.is_empty() {
            let text = tr(label).trim_end_matches('…').to_owned();
            actions = actions.child(dialog.button(Focus::Confirm, text, palette, cx));
        }
        Some(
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
                .child(div().absolute().inset_0().bg(Rgba { a: 0.56 * amount, ..rgb(0) }).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.playlist_dialog_action(Focus::Cancel, window, cx);
                    }),
                ))
                .child(surface.child(card.child(actions)))
                .child(motion.overlay())
                .when(dialog.closing, |card| card.child(div().absolute().inset_0().occlude())),
        )
    }
}

fn count(value: usize) -> String {
    honeyamp_i18n::format("ui-tracks", &[("count", value.into())])
}

fn white(a: f32) -> Rgba {
    Rgba { a, ..rgb(0xffffff) }
}

impl Dialog {
    fn row(
        &self,
        index: usize,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<MainWindow>,
    ) -> Option<Stateful<Div>> {
        let focus = Focus::Row(index);
        let service = matches!(self.kind, Kind::Service(_));
        let (title, meta) = if let Kind::Service(prompt) = &self.kind {
            prompt.row(index)?
        } else if index == 0 {
            (format!("+  {}", tr("playlist-new")), None)
        } else {
            let Kind::AddTo { destinations, .. } = &self.kind else { return None };
            let list = destinations.get(index - 1)?;
            (list.name.clone(), Some(count(list.entry_count)))
        };
        let (row, hover) = hover_surface(("playlist-dialog-row", index), window, cx, |_, _, _| {});
        let amount = self.motion.value(format!("choice-{index}"), self.focus == focus);
        let fill = honeyamp_ui::tint::mix(palette.accent_wash(0.12 * amount), white(0.08), hover);
        Some(
            row.relative()
                .flex()
                .items_center()
                .w_full()
                .h(px(ROW))
                .px(px(10.0))
                .gap(px(8.0))
                .border_1()
                .border_color(white(0.0))
                .child(div().absolute().inset_0().rounded(px(radius::ROW - 1.0)).bg(fill))
                .cursor_pointer()
                .when(self.focus == focus, |row| row.child(self.motion.marker()))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .children(
                    meta.map(|info| div().flex_none().max_w(relative(0.45)).truncate().text_size(px(12.0)).child(info)),
                )
                .on_click(cx.listener(move |this, click: &gpui::ClickEvent, window, cx| {
                    // A second click on Load more must not select the
                    // destination that just took its place.
                    if !service || click.click_count() <= 1 {
                        this.playlist_dialog_action(focus, window, cx);
                    }
                })),
        )
    }

    fn button(&self, focus: Focus, label: String, palette: Palette, cx: &mut Context<MainWindow>) -> Stateful<Div> {
        let primary = focus == Focus::Confirm;
        let enabled = !primary || self.ready(cx);
        let danger = primary
            && (matches!(self.kind, Kind::Delete(_))
                || matches!(&self.kind,Kind::Service(prompt) if prompt.removing()));
        let bg = if danger {
            rgb(0xb53842)
        } else if primary {
            palette.accent
        } else {
            white(0.08)
        };
        div()
            .id(match focus {
                Focus::Confirm => "playlist-confirm",
                Focus::StartRules => "playlist-rules",
                _ => "playlist-cancel",
            })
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

#[cfg(test)]
mod tests {
    use super::{Key, MAX_ROWS, ROW, reveal_choice};

    #[test]
    fn the_picker_reveals_the_same_destination_before_moving_or_appending() {
        let height = MAX_ROWS as f32 * ROW;
        for key in [Key::Up, Key::Down, Key::Left, Key::Right, Key::Tab, Key::Enter]
            .into_iter()
            .chain("hjkl".chars().map(Key::Char))
        {
            assert!(reveal_choice(key, 0, -13.0 * ROW, height));
            assert!(reveal_choice(key, 1, -13.0 * ROW, height));
            assert!(!reveal_choice(key, 13, -13.0 * ROW, height));
            assert!(!reveal_choice(key, 20, -13.0 * ROW, height));
            assert!(reveal_choice(key, 13, -13.0 * ROW - 1.0, height));
            assert!(reveal_choice(key, 20, -13.0 * ROW + 1.0, height));
            assert!(!reveal_choice(key, 0, 0.0, 0.0));
        }
        for key in [Key::Home, Key::End, Key::Escape, Key::Space] {
            assert!(!reveal_choice(key, 1, -13.0 * ROW, height));
        }
    }
}
