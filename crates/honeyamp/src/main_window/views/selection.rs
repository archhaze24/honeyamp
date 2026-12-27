//! The action bar below a visual selection. Its height comes out of the grid's
//! viewport so even the last track can scroll clear of the buttons.

use gpui::{
    Div, Entity, Focusable, FontWeight, MouseButton, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point,
    SharedString, Window, div, img, prelude::*, px,
};
use honeyamp_core::{command::Command, keymap::Context};
use honeyamp_ui::album_grid::{AlbumGrid, GridMenuTarget, VisualCount};
use honeyamp_ui::controls::{Kbd, Tooltip, button_surface};
use honeyamp_ui::icon::{Icon, icon};
use honeyamp_ui::menu_scroll::MenuScroll;
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};
use honeyamp_ui::sized::sized;
use honeyamp_ui::theme::{Frame, radius, tabular, text};
use honeyamp_ui::tint::Palette;

use super::super::mouse::shortcut_hint;
use super::CenterView;
use crate::dispatch::{self, Action, Origin};

const HEIGHT: f32 = 40.0;
const ROW: f32 = 32.0;
const MAX_ROWS: usize = 5;

struct Press {
    index: usize,
    start: Point<Pixels>,
    dragging: bool,
    last_frame: Option<Time>,
}

// A gap is numbered before removing the source. Its two adjacent gaps
// both put the source back where it started.
fn insertion(from: usize, y: f32, count: usize) -> Option<(usize, usize)> {
    let gap = ((y / ROW).round() as usize).min(count);
    let to = gap - usize::from(gap > from);
    (from < count && from != to).then_some((gap, to))
}

impl CenterView {
    pub(in crate::main_window) fn order_open(&self) -> bool {
        self.selection.cursor.is_some()
    }

    pub(in crate::main_window) fn cancel_order_drag(&mut self, cx: &mut gpui::Context<Self>) -> bool {
        let dragging = self.selection.press.take().is_some_and(|p| p.dragging);
        if dragging {
            cx.notify();
        }
        dragging
    }

    fn drag_order(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut gpui::Context<Self>) {
        let Some(press) = &mut self.selection.press else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.cancel_order_drag(cx);
            return;
        }
        let d = event.position - press.start;
        if press.dragging || f32::from(d.x).hypot(f32::from(d.y)) >= 5.0 {
            press.dragging = true;
            cx.notify();
        }
    }

    fn release_order(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut gpui::Context<Self>) {
        let Some(press) = self.selection.press.take() else { return };
        cx.notify();
        let grid = self.active_grid(cx);
        let bar = &mut self.selection;
        let Some(selection) = grid.read(cx).visual_count() else { return };
        let Some(cursor) = bar.cursor else { return };
        if !bar.scroll.handle.bounds().contains(&event.position) {
            return;
        }
        let from = press.index;
        let y = f32::from(event.position.y - bar.scroll.handle.bounds().origin.y - bar.scroll.handle.offset().y);
        if !press.dragging {
            if (y / ROW) as usize == from {
                bar.move_cursor(from as isize - cursor as isize, selection.count, cx);
            }
        } else if let Some((_, to)) = insertion(from, y, selection.count) {
            bar.cursor = Some(from);
            bar.apply_edit(&grid, from, Some(to), selection.count, cx);
        }
    }
}
const COUNT_FADE: Motion = Motion { seconds: 0.09, ..Motion::FADE };

pub(super) struct SelectionBar {
    /// Keep the last label in place while the bar slides out.
    last: Option<VisualCount>,
    outgoing: Option<(VisualCount, Tween)>,
    shown: Tween,
    /// The open list has its own cursor so browsing never extends a grid range.
    cursor: Option<usize>,
    list_height: Tween,
    shift: Option<(usize, Option<usize>, Tween)>,
    press: Option<Press>,
    scroll: MenuScroll,
}

impl SelectionBar {
    pub(super) fn new() -> Self {
        Self {
            last: None,
            outgoing: None,
            shown: Tween::fixed(0.0),
            cursor: None,
            list_height: Tween::fixed(0.0),
            shift: None,
            press: None,
            scroll: MenuScroll::default(),
        }
    }

    pub(super) fn height(&self, now: Time) -> f32 {
        HEIGHT * self.shown.value(now) + self.list_height.value(now)
    }

    pub(super) fn toggle(&mut self, cx: &mut gpui::Context<CenterView>) {
        if !self.collapse(cx) {
            self.cursor = Some(0);
            self.scroll = MenuScroll::default();
            cx.notify();
        }
    }

    pub(super) fn collapse(&mut self, cx: &mut gpui::Context<CenterView>) -> bool {
        self.press = None;
        self.scroll.stop();
        if self.cursor.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    pub(super) fn move_cursor(&mut self, delta: isize, count: usize, cx: &mut gpui::Context<CenterView>) -> bool {
        let Some(cursor) = self.cursor else { return false };
        let (next, offset) = move_in_list(cursor, delta, count, self.scroll.target());
        self.cursor = Some(next);
        if delta == 0 || self.shift.is_some() {
            // Edits move the row itself. A hidden row must be visible before the next edit.
            self.scroll.stop();
            self.scroll.handle.set_offset(gpui::point(px(0.0), px(-offset)));
        } else {
            let clock = Clock::global(cx);
            self.scroll.follow(cursor as f32 * ROW, next as f32 * ROW, offset, clock, clock.now());
        }
        cx.notify();
        true
    }

    pub(super) fn edit(
        &mut self,
        grid: &Entity<AlbumGrid>,
        delta: Option<isize>,
        cx: &mut gpui::Context<CenterView>,
    ) -> bool {
        let Some(at) = self.cursor else { return false };
        let Some(selection) = grid.read(cx).visual_count() else { return false };
        let count = selection.count;
        // A wheel scroll can leave the keyboard cursor outside the viewport.
        // Show the target before allowing a destructive edit.
        let offset = -f32::from(self.scroll.handle.offset().y);
        if (move_in_list(at, 0, count, offset).1 - offset).abs() > 0.5 {
            return self.move_cursor(0, count, cx);
        }
        let to = delta.map(|d| at.saturating_add_signed(d).min(count - 1));
        if to == Some(at) || at >= count {
            return true;
        }
        self.apply_edit(grid, at, to, count, cx);
        true
    }

    fn apply_edit(
        &mut self,
        grid: &Entity<AlbumGrid>,
        at: usize,
        to: Option<usize>,
        count: usize,
        cx: &mut gpui::Context<CenterView>,
    ) {
        grid.update(cx, |grid, cx| grid.edit_visual_order(at, to, cx));
        let remaining = count - usize::from(to.is_none());
        if remaining == 0 {
            self.collapse(cx);
        } else {
            let clock = Clock::global(cx);
            self.shift =
                Some((at, to, clock.tween(1.0, 0.0, Motion { seconds: 0.13, moves: true, ..Motion::POPUP_SHOW })));
            self.cursor = Some(to.unwrap_or(at));
            self.move_cursor(0, remaining, cx);
        }
    }

    fn drag_line(&mut self, count: usize, now: Time, window: &Window, cx: &gpui::App) -> Option<f32> {
        let press = self.press.as_mut().filter(|p| p.dragging)?;
        let previous = press.last_frame.take();
        let pointer = window.mouse_position();
        let bounds = self.scroll.handle.bounds();
        if !bounds.contains(&pointer) {
            return None;
        }
        let y = f32::from(pointer.y - bounds.origin.y);
        let height = f32::from(bounds.size.height);
        let max = (count as f32 * ROW - height).max(0.0);
        let mut offset = -f32::from(self.scroll.handle.offset().y);
        let speed = ((y - height + ROW).max(0.0) - (ROW - y).max(0.0)) * 12.0;
        if (speed < 0.0 && offset > 0.0) || (speed > 0.0 && offset < max) {
            let elapsed = previous.map_or(0.0, |time| now.since(time).min(0.05));
            offset = (offset + speed * elapsed).clamp(0.0, max);
            self.scroll.handle.set_offset(gpui::point(px(0.0), px(-offset)));
            press.last_frame = Some(now);
            honeyamp_ui::debug::animate(window, cx, "selection drag");
        }
        let (gap, _) = insertion(press.index, offset + y, count)?;
        Some((gap as f32 * ROW).clamp(offset + 2.0, offset + (height - 2.0).max(2.0)))
    }

    fn change_count(&mut self, next: VisualCount, now: Time, clock: &Clock) -> Option<(VisualCount, f32)> {
        let last = self.last.replace(next);
        if clock.reduce_motion() {
            self.outgoing = None;
            return None;
        }
        if self.outgoing.is_some_and(|(_, fade)| fade.done(now)) {
            self.outgoing = None;
        }
        if let Some(last) = last.filter(|last| *last != next) {
            // A reversal starts from the opacity already on screen. During key
            // repeat keep at most two labels and never queue intermediate counts.
            let opacity = self.outgoing.map_or(1.0, |(_, fade)| 1.0 - fade.value(now));
            self.outgoing = (opacity > 0.0).then(|| (last, clock.tween_at(now, opacity, 0.0, COUNT_FADE)));
        }
        self.outgoing.map(|(count, fade)| (count, fade.value(now)))
    }

    pub(super) fn visible_order_rows(&self, grid: &AlbumGrid) -> std::ops::Range<usize> {
        if self.cursor.is_none() && self.list_height.target() == 0.0 {
            return 0..0;
        }
        let count = grid.visual_count().map_or(0, |selection| selection.count);
        let first = first_visible(count, -f32::from(self.scroll.handle.offset().y));
        first..(first + MAX_ROWS + 1).min(count)
    }

    pub(super) fn render(
        &mut self,
        grid: &Entity<AlbumGrid>,
        frame: &Frame,
        window: &Window,
        cx: &gpui::Context<CenterView>,
    ) -> Option<Div> {
        let current = grid.read(cx).visual_count();
        let target = if current.is_some() { 1.0 } else { 0.0 };
        let now = frame.now;
        if self.shown.target() != target {
            let motion = if current.is_some() { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
            self.shown =
                Clock::global(cx).tween_at(now, self.shown.value(now), target, Motion { moves: true, ..motion });
        }
        self.cursor = self.cursor.zip(current).map(|(i, count)| i.min(count.count.saturating_sub(1)));
        let cursor = self.cursor;
        let expanded = cursor.is_some();
        let rows = current.filter(|_| expanded).map_or(0, |count| count.count.min(MAX_ROWS));
        let height = ROW * (rows + usize::from(rows > 0)) as f32;
        if self.shift.is_some_and(|(_, _, animation)| animation.done(now)) || !expanded {
            self.shift = None;
        }
        let shift = self.shift.map(|(at, to, animation)| (at, to, animation.value(now)));
        if self.list_height.target() != height {
            let motion = if rows > 0 { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
            self.list_height =
                Clock::global(cx).tween_at(now, self.list_height.value(now), height, Motion { moves: true, ..motion });
        }
        if self.shown.done(now) && current.is_none() {
            self.last = None;
            self.outgoing = None;
        }
        let selection = current.or(self.last)?;
        let line = self.drag_line(selection.count, now, window, cx);
        let dragging = self.press.as_ref().filter(|p| p.dragging).map(|p| p.index);
        if !expanded || dragging.is_some() || shift.is_some() {
            self.scroll.stop();
        }
        let slide = self
            .scroll
            .sample(Clock::global(cx), now, window.scale_factor())
            .zip(cursor)
            .map(|(dy, i)| i as f32 * ROW + dy);
        let outgoing = self.change_count(selection, now, Clock::global(cx));
        if !self.shown.done(now)
            || !self.list_height.done(now)
            || outgoing.is_some()
            || shift.is_some()
            || slide.is_some()
        {
            honeyamp_ui::debug::animate(window, cx, "selection bar");
        }
        let shown = self.shown.value(now);
        let grid = grid.clone();
        let center = cx.entity();
        let list_height = self.list_height.value(now);
        let scroll = self.scroll.handle.clone();
        let wheel = self.scroll.clone();
        let palette = frame.palette;
        let font = gpui::font(frame.font.clone());
        let bar = sized(move |bounds, window, cx| {
            let width = f32::from(bounds.size.width);
            let model = grid.read(cx);
            let context = if model.in_tracks() { Context::Album } else { Context::Grid };
            let play = if model.in_tracks() { Command::PlayAlbum } else { Command::PlaySelection };
            let playlists = crate::app::state(cx).config.library.playlists;
            let actions: Vec<_> = [
                ("selection-play", honeyamp_i18n::tr("app-play"), play, Icon::Play),
                ("selection-next", honeyamp_i18n::tr("app-play-next"), Command::PlayNext, Icon::Next),
                ("selection-add", honeyamp_i18n::tr("app-enqueue"), Command::QueueAdd, Icon::Add),
                ("selection-playlist", honeyamp_i18n::tr("playlist-add"), Command::AddToPlaylist, Icon::Playing),
                ("selection-cancel", honeyamp_i18n::tr("app-cancel"), Command::Close, Icon::Close),
            ]
            .into_iter()
            .filter(|(_, _, command, _)| playlists || *command != Command::AddToPlaylist)
            .map(|(id, label, command, glyph)| {
                let hint = if command == Command::Close { None } else { shortcut_hint(cx, context, &command) };
                (id, label, command, glyph, hint)
            })
            .collect();
            // Reserve room for all shortcuts together. Long custom sequences
            // remain available in the tooltips at every width.
            let measure = |label: SharedString, size| {
                let run = gpui::TextRun {
                    len: label.len(),
                    font: font.clone(),
                    color: palette.text_3.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                f32::from(window.text_system().shape_line(label, px(size), &[run], None).width).ceil()
            };
            let hint_room: f32 = actions
                .iter()
                .filter_map(|(_, _, _, _, hint)| hint.as_ref())
                .map(|hint| 6.0 + measure(hint.clone(), text::TINY.size))
                .sum();
            let labeled = actions.len() - 1;
            let buttons: f32 = actions
                .iter()
                .take(labeled)
                .map(|(_, label, ..)| 22.0 + measure((*label).into(), text::SMALL.size))
                .sum();
            let back = if expanded {
                Some(honeyamp_i18n::tr("app-close-list"))
            } else if model.in_tracks() && center.read(cx).playlist_grid.is_none() {
                Some(honeyamp_i18n::tr("app-close-album"))
            } else {
                None
            };
            let back = back
                .and_then(|action| shortcut_hint(cx, context, &Command::Close).map(|key| format!("{key}  {action}")));
            // Preserve the count first. Translated action labels and the range
            // prefix can be considerably wider than their English equivalents.
            let count_room = measure(summary_text(selection, false).into(), text::SMALL.size) + 18.0;
            let order_key = shortcut_hint(cx, context, &Command::SelectionOrder).filter(|_| !expanded);
            let order_room = order_key.as_ref().map_or(0.0, |key| measure(key.clone(), text::SMALL.size) + 24.0);
            let back_room = back.as_ref().map_or(0.0, |hint| measure(hint.clone().into(), text::SMALL.size) + 12.0);
            let mut reserved = 77.0 + count_room;
            let compact = width < reserved + buttons + order_room + back_room;
            reserved += if compact { 32.0 * labeled as f32 } else { buttons };
            let order_key = order_key.filter(|_| width >= reserved + order_room);
            if order_key.is_some() {
                reserved += order_room;
            }
            let back = back.filter(|_| width >= reserved + back_room);
            if back.is_some() {
                reserved += back_room;
            }
            let hints = !compact && width >= reserved + hint_room + 80.0;
            if hints {
                reserved += hint_room;
            }
            let extra = (measure(summary_text(selection, true).into(), text::SMALL.size) + 18.0 - count_room).max(0.0);
            let wide = width >= reserved + extra;
            if wide {
                reserved += extra;
            }
            let covers = (((width - reserved) / 28.0) as usize).min(6);
            let first = first_visible(selection.count, -f32::from(scroll.offset().y));
            let end = if list_height > 0.0 { first + MAX_ROWS + 1 } else { 0 };
            let preview = model.visual_preview(0..covers);
            let rows = model.visual_preview(first..end);
            let disclosure = if expanded { Icon::ChevronDown } else { Icon::ChevronRight };
            let hint = if expanded {
                None
            } else if model.in_tracks() {
                let selected = model
                    .track_cursor()
                    .is_some_and(|(album, track)| model.visual_contains(GridMenuTarget::Track { album, track }));
                let action = if selected { honeyamp_i18n::tr("app-exclude") } else { honeyamp_i18n::tr("app-include") };
                shortcut_hint(cx, context, &Command::Visual).map(|key| format!("{key}  {action}"))
            } else {
                let action = honeyamp_i18n::tr(if model.on_group_tile() { "app-open-group" } else { "app-open-album" });
                shortcut_hint(cx, context, &Command::Open).map(|key| format!("{key}  {action}"))
            };
            let mut tooltip =
                if expanded { honeyamp_i18n::tr("app-hide-order") } else { honeyamp_i18n::tr("app-show-order") }
                    .to_owned();
            if let Some(key) = shortcut_hint(cx, context, &Command::SelectionOrder) {
                tooltip.push_str(&format!("  {key}"));
            }
            if let Some(hint) = &hint {
                tooltip.push_str(&format!("  ·  {hint}"));
            }
            let owner = center.read(cx).playlists.as_ref().and_then(|owner| owner.upgrade());
            let images = if owner.is_some() {
                Default::default()
            } else {
                let keys: Vec<_> = preview.iter().chain(&rows).map(|row| row.0).collect();
                crate::covers::with(cx, |provider, _| provider.visual_covers(&keys))
            };
            let artwork = |key, track, cx: &gpui::App| {
                let image = if let Some(owner) = &owner {
                    let board = &owner.read(cx).playlists;
                    let art = match track {
                        Some(index) => board.track_art(index),
                        None => Some(key),
                    };
                    art.and_then(|key| {
                        grid.read(cx).visual_cover(key).or_else(|| board.images.borrow().get(&key).cloned())
                    })
                } else {
                    images.get(&key).cloned().or_else(|| grid.read(cx).visual_cover(key))
                };
                cover(image, &palette)
            };
            let toggle_center = center.clone();
            let strip = button_surface("selection-order", palette.white(0.0), palette.white(0.08), window, cx)
                .flex_1()
                .min_w_0()
                .h(px(30.0))
                .rounded(px(radius::ROW))
                .flex()
                .items_center()
                .gap(px(4.0))
                .overflow_hidden()
                .text_color(palette.accent_soft)
                .tooltip(move |_, cx| Tooltip::view(tooltip.clone(), cx))
                .on_click(move |_, window, cx| {
                    if current.is_some() {
                        toggle_center.update(cx, |view, cx| {
                            if view.toggle_selection_order(cx) {
                                window.focus(&view.grid.read(cx).focus_handle(cx), cx);
                            }
                        });
                    }
                })
                .child(icon(disclosure, 14.0, palette.accent_soft))
                .when_some(order_key, |strip, key| {
                    strip.child(div().flex_none().max_w(px(112.0)).overflow_hidden().child(Kbd::new(key)))
                })
                .children(preview.iter().map(|(key, track, _)| artwork(*key, *track, cx)))
                .child(summary(selection, outgoing, wide))
                .when_some(back, |strip, hint| strip.child(div().flex_none().text_color(palette.text_2).child(hint)))
                .when_some(hint.filter(|_| width >= reserved + 350.0), |strip, hint| {
                    strip.child(div().text_color(palette.text_2).truncate().child(hint))
                });
            let mut row = div()
                .w_full()
                .h(px(HEIGHT - 2.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .pl(px(if compact { 8.0 } else { 12.0 }))
                .pr(px(5.0))
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line))
                .child(strip);
            for (id, label, command, glyph, hint) in actions {
                let tooltip =
                    SharedString::from(hint.as_ref().map_or_else(|| label.to_owned(), |key| format!("{label}  {key}")));
                let grid = grid.clone();
                let close = command == Command::Close;
                let rest = if glyph == Icon::Play { 0.12 } else { 0.0 };
                let color = if close { palette.text_2 } else { palette.text };
                let button = button_surface(id, palette.white(rest), palette.white(rest + 0.1), window, cx)
                    .h(px(28.0))
                    .min_w(px(28.0))
                    .px(px(if compact || close { 6.0 } else { 9.0 }))
                    .flex_none()
                    .flex()
                    .gap(px(6.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(radius::ROW))
                    .text_color(color)
                    .tooltip(move |_, cx| Tooltip::view(tooltip.clone(), cx))
                    .on_click(move |_, _, cx| {
                        // The fading bar must never act on the ordinary grid cursor.
                        if current.is_some() && grid.read(cx).visual_count() == Some(selection) {
                            if close {
                                grid.update(cx, |grid, cx| grid.clear_visual(cx));
                            } else {
                                dispatch::post(Action::Command(command.clone()), Origin::Window, cx);
                            }
                        }
                    });
                let button =
                    if compact || close { button.child(icon(glyph, 14.0, color)) } else { button.child(label) };
                row = row
                    .child(button.when_some(hint.filter(|_| hints), |button, key| button.child(Kbd::new(key).bare())));
            }
            let mut panel = div()
                .w(bounds.size.width)
                .flex()
                .flex_col()
                .rounded(px(radius::COVER))
                .border_1()
                .border_color(palette.line)
                .bg(palette.glass_dense)
                .overflow_hidden()
                .child(row.flex_none());
            if list_height > 0.0 {
                let mut visible = (first..).zip(rows).collect::<Vec<_>>();
                if let Some((_, Some(to), _)) = shift {
                    visible.sort_by_key(|(i, _)| *i == to);
                }
                let list = div()
                    .id("selection-list")
                    .on_mouse_move(window.listener_for(&center, CenterView::drag_order))
                    .on_mouse_up(MouseButton::Left, window.listener_for(&center, CenterView::release_order))
                    .on_mouse_up_out(MouseButton::Left, window.listener_for(&center, CenterView::release_order));
                let rows = visible.into_iter().map(|(i, (key, track, title))| {
                    let mut opacity = if dragging == Some(i) { 0.4 } else { 1.0 };
                    let displacement = match shift {
                        Some((at, Some(to), amount)) if i == to && at.abs_diff(to) > 1 => {
                            opacity *= 1.0 - amount;
                            0.0
                        }
                        Some((at, Some(to), amount)) if i == to => (at as f32 - to as f32) * amount,
                        Some((at, Some(to), amount)) if (at..to).contains(&i) => amount,
                        Some((at, Some(to), amount)) if to < i && i <= at => -amount,
                        Some((at, None, amount)) if i >= at => amount,
                        _ => 0.0,
                    };
                    let center = center.clone();
                    let (entry, hover) =
                        honeyamp_ui::controls::hover_surface(("order-entry", i), window, cx, |_, _, _| {});
                    entry
                        .absolute()
                        .top(px((i as f32 + displacement) * ROW + 1.0))
                        .h(px(ROW - 2.0))
                        .left(px(5.0))
                        .right(px(5.0))
                        .rounded(px(radius::ROW))
                        .cursor_pointer()
                        .bg(palette.white(0.08 * hover))
                        .opacity(opacity)
                        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                            center.update(cx, |view, _| {
                                if view.selection.cursor.is_some() {
                                    view.selection.scroll.stop();
                                    view.selection.press = Some(Press {
                                        index: i,
                                        start: event.position,
                                        dragging: false,
                                        last_frame: None,
                                    });
                                }
                            });
                        })
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when(dragging.or(cursor) == Some(i), |row| {
                            let fill = honeyamp_ui::tint::over(palette.accent_wash(0.18), palette.ground);
                            row.text_color(palette.accent_soft).when(slide.is_none(), |row| row.bg(fill))
                        })
                        .child(div().min_w(px(18.0)).font_features(tabular()).child((i + 1).to_string()))
                        .child(artwork(key, track, cx))
                        .child(div().text_color(palette.text).flex_1().min_w_0().truncate().child(title))
                        .child(if track.is_some() {
                            honeyamp_i18n::tr("app-track")
                        } else {
                            honeyamp_i18n::tr("app-album")
                        })
                });
                panel = panel.child(
                    list.overflow_y_scroll()
                        .track_scroll(&scroll)
                        .on_scroll(move |_, _, _| wheel.stop())
                        .h(px((list_height - ROW).max(0.0)))
                        .flex_none()
                        .w_full()
                        .text_size(px(text::SMALL.size))
                        .text_color(palette.text_2)
                        .child(
                            div()
                                .relative()
                                .h(px(selection.count as f32 * ROW))
                                .w_full()
                                .when_some(slide, |list, slide| {
                                    list.child(
                                        div()
                                            .absolute()
                                            .left(px(5.))
                                            .right(px(5.))
                                            .top(px(slide + 1.))
                                            .h(px(ROW - 2.))
                                            .rounded(px(radius::ROW))
                                            .bg(honeyamp_ui::tint::over(palette.accent_wash(0.18), palette.ground)),
                                    )
                                })
                                .children(rows)
                                .when_some(line, |list, y| {
                                    list.child(
                                        div()
                                            .absolute()
                                            .left(px(6.0))
                                            .right(px(6.0))
                                            .top(px(y - 1.0))
                                            .h(px(2.0))
                                            .rounded(px(1.0))
                                            .bg(palette.accent),
                                    )
                                }),
                        ),
                );
                let mut footer = div()
                    .flex()
                    .flex_none()
                    .h(px(ROW))
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .text_size(px(text::TINY.size))
                    .text_color(palette.text_2);
                for (id, label, key, delta) in [
                    (
                        "order-up",
                        honeyamp_i18n::tr("app-up"),
                        if cfg!(target_os = "macos") { "⇧↑" } else { "Shift+↑" },
                        Some(-1),
                    ),
                    (
                        "order-down",
                        honeyamp_i18n::tr("app-down"),
                        if cfg!(target_os = "macos") { "⇧↓" } else { "Shift+↓" },
                        Some(1),
                    ),
                    ("order-remove", honeyamp_i18n::tr("app-delete"), "x", None),
                ] {
                    let center = center.clone();
                    let enabled = cursor.is_some_and(|at| match delta {
                        Some(-1) => at > 0,
                        Some(_) => at + 1 < selection.count,
                        None => true,
                    });
                    let label = if width < 360.0 {
                        match delta {
                            Some(-1) => honeyamp_i18n::tr("app-higher"),
                            Some(_) => honeyamp_i18n::tr("app-lower"),
                            None => honeyamp_i18n::tr("app-delete"),
                        }
                    } else {
                        label
                    };
                    let content = div().flex().items_center().gap(px(5.0)).child(label).child(Kbd::new(key).bare());
                    let surface = div()
                        .flex_none()
                        .px(px(5.0))
                        .h(px(25.0))
                        .flex()
                        .items_center()
                        .rounded(px(radius::ROW))
                        .child(content);
                    footer = if enabled {
                        footer.child(
                            button_surface(id, palette.white(0.0), palette.white(0.09), window, cx)
                                .rounded(px(radius::ROW))
                                .child(surface)
                                .on_click(move |_, _, cx| {
                                    center.update(cx, |view, cx| {
                                        view.edit_selection_order(delta, cx);
                                    });
                                }),
                        )
                    } else {
                        footer.child(surface.opacity(0.42))
                    };
                }
                panel = panel.child(footer.opacity((list_height / ROW).min(1.0)));
            }
            panel.into_any_element()
        });
        Some(div().flex_none().w_full().h(px(self.height(now))).overflow_hidden().opacity(shown).child(bar))
    }
}

fn move_in_list(cursor: usize, delta: isize, count: usize, offset: f32) -> (usize, f32) {
    let next = cursor.saturating_add_signed(delta).min(count.saturating_sub(1));
    let min = next.saturating_sub(MAX_ROWS - 1);
    let max = next.min(count.saturating_sub(MAX_ROWS));
    (next, offset.clamp(min as f32 * ROW, max as f32 * ROW))
}

fn first_visible(count: usize, offset: f32) -> usize {
    ((offset / ROW) as usize).min(count.saturating_sub(MAX_ROWS))
}

fn cover(image: Option<std::sync::Arc<gpui::RenderImage>>, palette: &Palette) -> Div {
    let tile = div().size(px(24.0)).flex_none().rounded(px(radius::KEY)).overflow_hidden().bg(palette.white(0.1));
    match image {
        Some(image) => tile.child(img(image).size_full().rounded(px(radius::KEY)).object_fit(ObjectFit::Cover)),
        None => tile.flex().items_center().justify_center().text_color(palette.text_3).child("♪"),
    }
}

fn summary_text(selection: VisualCount, wide: bool) -> String {
    let items = selection.label();
    if selection.extending || wide {
        let id = if selection.extending { "ui-range" } else { "ui-selected" };
        honeyamp_i18n::format(id, &[("items", items.into())])
    } else {
        items
    }
}

fn summary(current: VisualCount, outgoing: Option<(VisualCount, f32)>, wide: bool) -> Div {
    let label =
        |selection: VisualCount, opacity: f32| div().truncate().opacity(opacity).child(summary_text(selection, wide));
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(tabular())
        .when_some(outgoing, |row, (old, alpha)| row.child(label(old, alpha).absolute().inset_0()))
        .child(label(current, outgoing.map_or(1.0, |(_, alpha)| 1.0 - alpha)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_drop_uses_row_midpoints_and_accounts_for_the_removed_item() {
        assert_eq!(insertion(2, 0.0, 6), Some((0, 0)));
        assert_eq!(insertion(2, 1.49 * ROW, 6), Some((1, 1)));
        assert_eq!(insertion(2, 1.51 * ROW, 6), None);
        assert_eq!(insertion(2, 3.49 * ROW, 6), None);
        assert_eq!(insertion(2, 3.51 * ROW, 6), Some((4, 3)));
        assert_eq!(insertion(0, 5.99 * ROW, 6), Some((6, 5)));
        assert_eq!(insertion(0, ROW, 1), None);
    }

    #[test]
    fn order_cursor_reveals_whole_rows_and_stops_at_both_ends() {
        assert_eq!(move_in_list(0, -1, 7, 0.0), (0, 0.0));
        assert_eq!(move_in_list(0, 1, 3, 0.0), (1, 0.0));
        assert_eq!(move_in_list(3, 1, 7, 0.0), (4, 0.0));
        assert_eq!(move_in_list(4, 1, 7, 0.5 * ROW), (5, ROW));
        assert_eq!(move_in_list(2, -1, 7, 1.5 * ROW), (1, ROW));
        assert_eq!(move_in_list(2, isize::MAX, 7, 0.0), (6, 2.0 * ROW));
        assert_eq!(move_in_list(6, isize::MIN, 7, 2.0 * ROW), (0, 0.0));
    }

    #[test]
    fn preview_scroll_stays_on_the_last_page_when_marks_are_removed() {
        assert_eq!(first_visible(200, 19.5 * ROW), 19);
        assert_eq!(first_visible(7, 19.5 * ROW), 2);
        assert_eq!(first_visible(1, 19.5 * ROW), 0);
    }

    #[test]
    fn count_reversal_preserves_opacity_and_reduced_motion_settles_at_once() {
        let mut clock = Clock::new();
        let mut bar = SelectionBar::new();
        let one = VisualCount { extending: false, tracks: false, count: 1, track_count: 0 };
        let two = VisualCount { count: 2, ..one };
        let start = Time(0.0);
        assert_eq!(bar.change_count(one, start, &clock), None);
        assert_eq!(bar.change_count(two, start, &clock), Some((one, 1.0)));
        let now = start.after(0.02);
        let (_, opacity) = bar.change_count(two, now, &clock).unwrap();
        assert!(opacity > 0.0 && opacity < 1.0);
        assert_eq!(bar.change_count(one, now, &clock), Some((two, 1.0 - opacity)));
        assert_eq!(bar.change_count(one, now.after(COUNT_FADE.seconds), &clock), None);
        clock.set_reduce_motion(true);
        assert_eq!(bar.change_count(two, now.after(1.0), &clock), None);
    }
}
