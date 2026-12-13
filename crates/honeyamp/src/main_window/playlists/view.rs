//! A playlist occupies one slot in the album grid. Its tracks share the grid's scroll position.
use super::*;
use crate::backend::keys::grid_key;
use crate::main_window::mouse::shortcut_hint;
use honeyamp_core::{
    command::Command,
    keymap::Context as Keys,
    library::{Album, Track},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    album_grid::{AlbumKey, GridLayout, GridMetrics, PanelSlot, cursor},
    controls::{Kbd, button_surface, hover_surface},
    format::duration,
    icon::{Icon, icon},
    motion::{Clock, Motion, Spring, Tween},
    sized::sized,
    theme::{Frame, radius, tabular, text},
    tint::mix,
};
use std::collections::HashMap;
use std::sync::Arc;

const ROW: f32 = 44.0;
const ORDER: f32 = 32.0;
const BAR: f32 = 42.0;
const GAP: f32 = 12.0;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Focus {
    tile: usize,
    row: Option<usize>,
    control: Option<Control>,
    cols: usize,
    height: usize,
}

#[derive(Default)]
pub(in crate::main_window) struct Layout {
    focus: Option<Focus>,
    morph: Option<(cursor::Shape, Tween)>,
    panel: Option<(i64, Tween)>,
    order: ScrollHandle,
    order_cursor: Option<usize>,
    press: Option<Press>,
    duration: Option<Total>,
}

struct Total {
    catalog: std::sync::Weak<Catalog>,
    playlist: i64,
    revision: i64,
    ms: Option<u64>,
}

impl Layout {
    // A scroll or a spring animation must not walk an entire playlist.
    fn total(&mut self, board: &Board, list: &Playlist) -> Option<u64> {
        let catalog = Arc::downgrade(board.catalog.as_ref()?);
        let playlist = list.summary.id;
        let revision = list.summary.revision;
        if let Some(total) = &self.duration
            && total.playlist == playlist
            && total.revision == revision
            && total.catalog.ptr_eq(&catalog)
        {
            return total.ms;
        }
        let ms = list.entries.iter().try_fold(0_u64, |sum, entry| {
            sum.checked_add(match &entry.track {
                PlaylistTrack::Stream(remote) => remote.duration_ms,
                _ => u64::from(board.metadata(&entry.track)?.0.duration_ms),
            })
        });
        self.duration = Some(Total { catalog, playlist, revision, ms });
        ms
    }
}

struct Press {
    from: usize,
    start: Point<Pixels>,
    dragging: bool,
}

struct View {
    control: Option<Control>,
    mark: cursor::Mark,
    owner: Entity<MainWindow>,
    frame: Frame,
    width: f32,
    images: HashMap<AlbumKey, Arc<RenderImage>>,
    playing: Option<(AlbumKey, usize)>,
}

fn count(n: usize) -> String {
    honeyamp_i18n::format("ui-tracks", &[("count", n.into())])
}

fn label(name: &str) -> String {
    name.replace(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'], " ")
}

fn line() -> Div {
    div().flex().items_center().min_w_0()
}

fn run(owner: &Entity<MainWindow>, action: Action, window: &mut Window, cx: &mut App) {
    owner.update(cx, |this, cx| {
        this.focus_grid(window, cx);
        this.playlist_action(action, window, cx);
    });
}

fn reveal(scroll: &ScrollHandle, top: f32, bottom: f32, height: f32, max: f32) {
    let current = -f32::from(scroll.offset().y);
    let next = current.max(bottom - height).min(top).clamp(0.0, max);
    scroll.set_offset(point(px(0.0), px(-next)));
}

fn visible(offset: f32, height: f32, row: f32, len: usize) -> std::ops::Range<usize> {
    let start = (offset / row).floor() as usize;
    let end = ((offset + height) / row).ceil() as usize;
    start.min(len)..end.min(len)
}

// Key by occurrence, so duplicates travel independently while reordering.
pub(in crate::main_window) fn glide(id: ElementId, target: f32, window: &mut Window, cx: &mut App) -> f32 {
    let spring = window.use_keyed_state(id, cx, |_, _| Spring::rest(target));
    spring.update(cx, |spring, cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        if spring.target() != target {
            clock.spring_to_at(now, spring, target, Spring::RING);
        }
        if spring.settle(now) {
            honeyamp_ui::debug::animate(window, cx, "list movement");
        }
        spring.value(now)
    })
}

impl Board {
    fn title(&self, source: &PlaylistTrack) -> String {
        match source {
            PlaylistTrack::Stream(remote) => label(&remote.title),
            _ => self
                .metadata(source)
                .map_or_else(|| tr("playlist-unavailable").to_string(), |(t, _, _)| label(&t.title)),
        }
    }

    fn metadata(&self, source: &PlaylistTrack) -> Option<(&Track, &Album, usize)> {
        let PlaylistTrack::Local(key) = source else { return None };
        let catalog = self.catalog.as_ref()?;
        let (at, track) = catalog.track_in_album(*key)?;
        Some((track, catalog.library().album(track.album)?, at))
    }

    fn key(&self, source: &PlaylistTrack) -> Option<AlbumKey> {
        self.metadata(source).map(|(_, album, _)| grid_key(&album.key))
    }

    fn artwork(&self, playlist: &Playlist) -> Vec<AlbumKey> {
        let n = if playlist.entries.len() >= 4 { 4 } else { 1 };
        playlist.entries.iter().take(n).filter_map(|entry| self.key(&entry.track)).collect()
    }

    pub(in crate::main_window) fn render(
        owner: Entity<MainWindow>,
        window: &mut Window,
        cx: &mut Context<CenterView>,
    ) -> AnyElement {
        let frame = Frame::begin(window, cx);
        sized(move |bounds, window, cx| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            owner.update(cx, |this, cx| {
                let playing = this.shown_track.as_ref().map(|(key, index, _)| (*key, *index));
                let view = View {
                    owner: owner.clone(),
                    frame,
                    width,
                    images: HashMap::new(),
                    playing,
                    control: this.playlists.control(),
                    mark: this.playlists.mark.clone(),
                };
                view.draw(&this.playlists, height, window, cx)
            })
        })
        .into_any_element()
    }
}

impl View {
    fn draw(mut self, board: &Board, height: f32, window: &mut Window, cx: &mut App) -> AnyElement {
        let p = self.frame.palette;
        let mut layout = board.layout.borrow_mut();
        let editor = board.editor.as_ref();
        let selected = editor.filter(|ed| !ed.marks().is_empty());
        let marks = selected.map_or(&[][..], Editor::marks);
        let order_height = if board.order.is_some() {
            (marks.len().min(5) as f32 * ORDER).min((height * 0.4).max(ORDER))
        } else {
            0.0
        };
        let available = (height - order_height - if selected.is_some() { BAR } else { 0.0 }).max(0.0);
        let header = if self.width < 540.0 { 103.0 } else { 70.0 };
        let metrics = GridMetrics { pad_top: 52.0, ..GridMetrics::default() };
        let cols = metrics.columns_for(self.width);
        board.columns.set(cols);
        let row = board.cursor / cols;
        let tracks = editor.map_or(0, |ed| ed.playlist.entries.len());
        let panel_height = header + tracks.max(1) as f32 * ROW + GAP;
        let slots = editor.map(|_| PanelSlot {
            panel: 0,
            row,
            height_now: panel_height + GAP,
            height_rest: panel_height + GAP,
        });
        let grid =
            GridLayout::new(metrics, board.visible.len(), cols, self.width, available, slots.into_iter().collect());
        let panel_top = grid.panel_top(row, false);
        let first = panel_top + header;
        let focus = Focus {
            tile: board.cursor,
            row: editor.map(|ed| ed.cursor),
            control: self.control,
            cols,
            height: available as usize,
        };
        let previous = layout.focus.replace(focus);
        let from = self.mark.take();
        if previous != Some(focus) {
            if previous.is_some_and(|old| old.row.is_some() != editor.is_some() || old.control != self.control) {
                layout.morph = from.map(|shape| (shape, Clock::global(cx).tween(0.0, 1.0, Motion::REFLOW)));
            }
            let (top, bottom) = if self.control == Some(Control::New) {
                (0.0, metrics.pad_top)
            } else if let Some(ed) = editor {
                let y = first + ed.cursor as f32 * ROW;
                (if ed.cursor == 0 { panel_top } else { y - GAP }, y + ROW + GAP)
            } else {
                let y = grid.row_top(row, false);
                (if row == 0 { 0.0 } else { y - GAP }, y + grid.cell_height() + GAP)
            };
            reveal(&board.scroll, top, bottom, available, grid.max_scroll(false));
        }
        let offset = (-f32::from(board.scroll.offset().y)).min(grid.max_scroll(false));
        let tiles = grid.albums_in(grid.visible_rows(offset));
        let rows = visible(offset - first, available, ROW, tracks);
        if board.order != layout.order_cursor {
            layout.order_cursor = board.order;
            let y = board.order.unwrap_or_default() as f32 * ORDER;
            reveal(&layout.order, y, y + ORDER, order_height, (marks.len() as f32 * ORDER - order_height).max(0.0));
        }
        let order_rows = visible(-f32::from(layout.order.offset().y), order_height, ORDER, marks.len());
        let mut keys = Vec::new();
        for index in tiles.clone() {
            keys.extend(board.artwork(&board.lists[board.visible[index]]));
        }
        if let Some(ed) = editor {
            keys.extend(rows.clone().filter_map(|i| board.key(&ed.playlist.entries[i].track)));
            keys.extend(
                order_rows
                    .clone()
                    .chain(0..marks.len().min(3))
                    .filter_map(|i| board.key(&ed.playlist.entries[ed.entry_index(marks[i])?].track)),
            );
        }
        self.images = crate::covers::with(cx, |provider, _| provider.visual_covers(&keys));

        let mut body = div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(grid.total_height(false).max(available)))
            .child(self.heading(window, cx));
        if board.visible.is_empty() && !board.lists.is_empty() {
            body = body.child(div().pt(px(80.0)).text_center().text_color(p.text_2).child(tr("playlist-nothing")));
        }
        for index in tiles {
            body = body.child(self.tile(board, index, &grid, window, cx));
        }
        if editor.is_none() && self.control.is_none() {
            let x = glide("playlist-x".into(), grid.column_left(board.cursor % cols), window, cx);
            let y = glide("playlist-y".into(), grid.row_top(row, false), window, cx);
            body = body.child(div().absolute().left(px(x - 5.0)).top(px(y - 5.0)).size(px(grid.cover + 10.0)).child(
                cursor::marker(&self.mark, cursor::Shape::ring(Bounds::default(), radius::COVER + 5.0, 2.0, 1.0, 0.3)),
            ));
        }
        if let Some(ed) = editor {
            if layout.panel.is_none_or(|(id, _)| id != ed.playlist.summary.id) {
                layout.panel = Some((ed.playlist.summary.id, Clock::global(cx).tween(0.0, 1.0, Motion::SIDEBAR)));
                layout.press = None;
            }
            let (_, fade) = layout.panel.unwrap();
            let shown = fade.value(self.frame.now);
            if !fade.done(self.frame.now) {
                honeyamp_ui::debug::animate(window, cx, "playlist open");
            }
            let mut panel = div()
                .absolute()
                .left(px(metrics.pad_x))
                .right(px(metrics.pad_x))
                .top(px(panel_top - 8.0 * (1.0 - shown)))
                .h(px(panel_height))
                .rounded(px(radius::COVER))
                .bg(p.glass_dense)
                .overflow_hidden()
                .opacity(0.7 + 0.3 * shown)
                .child(self.header(layout.total(board, &ed.playlist), ed, header, window, cx));
            if tracks == 0 {
                panel = panel.child(
                    line()
                        .justify_center()
                        .h(px(panel_height - header))
                        .p(px(GAP))
                        .text_color(p.text_2)
                        .child(tr("playlist-empty")),
                );
            }
            for i in rows {
                let id = ed.playlist.entries[i].id;
                let top = glide(("playlist-row-y", id as u64).into(), i as f32 * ROW, window, cx);
                panel = panel.child(self.track(board, ed, i, window, cx).top(px(header + top)));
            }
            if self.control.is_none() && board.order.is_none() {
                let top = glide("playlist-cursor".into(), ed.cursor as f32 * ROW, window, cx);
                panel =
                    panel.child(div().absolute().left(px(5.0)).right(px(5.0)).top(px(header + top)).h(px(ROW)).child(
                        cursor::marker(&self.mark, cursor::Shape::ring(Bounds::default(), radius::ROW, 1.0, 0.72, 0.0)),
                    ));
            }
            if let Some(press) = layout.press.as_ref().filter(|press| press.dragging)
                && let Some(gap) = insertion(board, first, tracks, window.mouse_position())
                && gap != press.from
                && gap != press.from + 1
            {
                panel = panel.child(
                    div()
                        .absolute()
                        .left(px(GAP))
                        .right(px(GAP))
                        .top(px(header + gap as f32 * ROW - 1.0))
                        .h(px(2.0))
                        .bg(p.accent),
                );
            }
            body = body.child(panel);
        } else {
            layout.panel = None;
            layout.press = None;
        }
        let now = self.frame.now;
        let morph = layout.morph.filter(|(_, tween)| !tween.done(now));
        if morph.is_some() {
            honeyamp_ui::debug::animate(window, cx, "playlist cursor");
        }
        let mark = self.mark.clone();
        body = body.child(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    if let Some(to) = mark.get() {
                        let shape = morph.map_or(to, |(from, tween)| from.towards(&to, tween.value(now)));
                        mark.set(Some(shape));
                        shape.paint(window);
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
        let release =
            move |this: &mut MainWindow, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<MainWindow>| {
                let board = &this.playlists;
                let press = board.layout.borrow_mut().press.take();
                if let Some(press) = press.filter(|press| press.dragging) {
                    cx.stop_propagation();
                    this.center.update(cx, |_, cx| cx.notify());
                    if let Some(gap) = insertion(board, first, tracks, event.position) {
                        this.playlist_action(Action::Drag(press.from, gap), window, cx);
                    }
                }
            };
        let scroll = div()
            .id("playlists")
            .w_full()
            .h(px(available))
            .flex_none()
            .overflow_y_scroll()
            .track_scroll(&board.scroll)
            .on_mouse_move(window.listener_for(&self.owner, drag))
            .on_mouse_up(MouseButton::Left, window.listener_for(&self.owner, release))
            .on_mouse_up_out(MouseButton::Left, window.listener_for(&self.owner, release))
            .child(body);
        let mut root = div().size_full().flex().flex_col().overflow_hidden().text_color(p.text).child(scroll);
        if let Some(ed) = selected {
            root = root.child(self.selection(board, ed, window, cx));
            if order_height > 0.0 {
                let mut list = div().relative().w_full().h(px(ORDER * marks.len() as f32));
                for i in order_rows {
                    if let Some(index) = ed.entry_index(marks[i]) {
                        let top = glide(("order-y", marks[i] as u64).into(), i as f32 * ORDER, window, cx);
                        list = list.child(self.order_row(board, ed, i, index, window, cx).top(px(top)));
                    }
                }
                root = root.child(
                    div()
                        .id("playlist-order")
                        .overflow_y_scroll()
                        .track_scroll(&layout.order)
                        .w_full()
                        .h(px(order_height))
                        .flex_none()
                        .child(list),
                );
            }
        }
        root.into_any_element()
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        action: Action,
        primary: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let p = self.frame.palette;
        let owner = self.owner.clone();
        let (bg, hover, text) =
            if primary { (p.accent, p.accent_soft, p.ink) } else { (p.white(0.06), p.white(0.13), p.text) };
        button_surface(id, bg, hover, window, cx)
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .rounded(px(radius::ROW))
            .h(px(30.0))
            .px(px(8.0))
            .min_w_0()
            .overflow_hidden()
            .text_size(px(text::SMALL.size))
            .text_color(text)
            .whitespace_nowrap()
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                run(&owner, action.clone(), window, cx);
            })
    }

    fn button_marker(&self, control: Control) -> Option<Canvas<()>> {
        (self.control == Some(control))
            .then(|| cursor::marker(&self.mark, cursor::Shape::ring(Bounds::default(), radius::ROW, 2.0, 1.0, 0.18)))
    }

    fn heading(&self, window: &mut Window, cx: &mut App) -> Div {
        let p = self.frame.palette;
        let hint = shortcut_hint(cx, Keys::Grid, &Command::NewPlaylist).filter(|_| self.width >= 460.0);
        line().absolute().left(px(8.0)).right(px(8.0)).top(px(6.0)).justify_end().child(
            self.button("new-playlist", Action::New, false, window, cx)
                .children(self.button_marker(Control::New))
                .child(icon(Icon::Add, 14.0, p.text))
                .child(tr("playlist-new"))
                .children(hint.map(Kbd::new)),
        )
    }

    fn art(&self, key: Option<AlbumKey>, side: f32, radius: f32) -> Div {
        let p = self.frame.palette;
        let tile = div().size(px(side)).flex_none().rounded(px(radius)).overflow_hidden().bg(p.white(0.07));
        match key.and_then(|key| self.images.get(&key)) {
            Some(image) => tile.child(img(image.clone()).size_full().rounded(px(radius)).object_fit(ObjectFit::Cover)),
            None => tile
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.text_3)
                .text_size(px((side * 0.3).clamp(12.0, 32.0)))
                .child("♪"),
        }
    }

    fn tile(&self, board: &Board, index: usize, grid: &GridLayout, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let p = self.frame.palette;
        let list = &board.lists[board.visible[index]];
        let keys = board.artwork(list);
        let side = grid.cover;
        let image = if keys.len() == 4 {
            div().size(px(side)).flex_none().rounded(px(radius::COVER)).overflow_hidden().children(
                keys.chunks(2)
                    .map(|pair| line().children(pair.iter().map(|&key| self.art(Some(key), side / 2.0, 0.0)))),
            )
        } else {
            self.art(keys.first().copied(), side, radius::COVER)
        };
        let open = board.editor.is_some() && index == board.cursor;
        let owner = self.owner.clone();
        let menu = owner.clone();
        let (cell, hover) = hover_surface(("playlist", list.summary.id as u64), window, cx, |_, _, _| {});
        cell.cursor_pointer()
            .absolute()
            .left(px(grid.column_left(index % grid.cols)))
            .top(px(grid.row_top(index / grid.cols, false)))
            .w(px(side))
            .h(px(grid.cell_height()))
            .child(
                image.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(radius::COVER))
                        .border_1()
                        .border_color(p.white(0.07 + hover * 0.26)),
                ),
            )
            .child(
                div()
                    .mt(px(9.0))
                    .w_full()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(text::BODY.size))
                    .line_height(px(text::BODY.line))
                    .text_color(if open { p.accent_soft } else { p.text })
                    .child(label(&list.summary.name)),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(text::SMALL.size))
                    .line_height(px(text::SMALL.line))
                    .text_color(mix(p.text_3, p.text, hover * 0.48))
                    .child(count(list.entries.len())),
            )
            .on_click(move |event, window, cx| {
                let action = if event.click_count() >= 2 {
                    Action::PlayTile(index)
                } else if open {
                    Action::Close
                } else {
                    Action::Open(index)
                };
                run(&owner, action, window, cx);
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                run(&menu, Action::TileMenu(index, event.position), window, cx);
            })
    }

    fn header(&self, total: Option<u64>, ed: &Editor, height: f32, window: &mut Window, cx: &mut App) -> Div {
        let p = self.frame.palette;
        let list = &ed.playlist;
        let mut summary = count(list.entries.len());
        if !list.entries.is_empty()
            && let Some(ms) = total
        {
            summary.push_str(&format!("  ·  {}", duration(ms as f32 / 1000.0)));
        }
        let menu = self.owner.clone();
        let more = menu.clone();
        let actions = line()
            .gap(px(6.0))
            .when(!list.entries.is_empty(), |actions| {
                actions.child(
                    self.button("playlist-play", Action::PlayAll, true, window, cx)
                        .children(self.button_marker(Control::Play))
                        .child(icon(Icon::Play, 12.0, p.ink))
                        .child(tr("ui-play")),
                )
            })
            .child(
                self.button("playlist-add", Action::AddTracks, false, window, cx)
                    .children(self.button_marker(Control::Add))
                    .child(icon(Icon::Add, 12.0, p.text))
                    .child(tr("playlist-add-tracks")),
            )
            .child(
                button_surface("playlist-more", p.white(0.06), p.white(0.13), window, cx)
                    .children(self.button_marker(Control::Menu))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .w(px(32.0))
                    .h(px(30.0))
                    .rounded(px(radius::ROW))
                    .child("•••")
                    .on_click(move |_, window, cx| run(&more, Action::Menu(None, window.mouse_position()), window, cx)),
            );
        div()
            .flex()
            .gap(px(6.0))
            .justify_center()
            .h(px(height))
            .px(px(GAP))
            .border_b_1()
            .border_color(p.line)
            .when(self.width < 540.0, |row| row.flex_col().py(px(9.0)))
            .when(self.width >= 540.0, |row| row.items_center())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(19.0))
                            .line_height(px(25.0))
                            .child(label(&list.summary.name)),
                    )
                    .child(div().truncate().text_color(p.text_2).text_size(px(text::SMALL.size)).child(summary)),
            )
            .child(actions)
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                run(&menu, Action::Menu(None, event.position), window, cx)
            })
    }

    fn track(&self, board: &Board, ed: &Editor, i: usize, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let p = self.frame.palette;
        let entry = &ed.playlist.entries[i];
        let meta = board.metadata(&entry.track);
        let key = board.key(&entry.track);
        let playing = meta.is_some_and(|(_, album, at)| self.playing == Some((grid_key(&album.key), at)));
        let color = if playing { p.accent_soft } else { p.text };
        let mark = ed.marked(i);
        let focused = i == ed.cursor && board.order.is_none() && self.control.is_none();
        let base = if mark.is_some() { p.accent_wash(0.13) } else { p.white(if focused { 0.065 } else { 0.0 }) };
        let owner = self.owner.clone();
        let menu = owner.clone();
        let press = owner.clone();
        let title = board.title(&entry.track);
        let number = div()
            .flex_none()
            .text_center()
            .min_w(px(23.0))
            .px(px(3.0))
            .font_features(tabular())
            .text_size(px(text::SMALL.size))
            .line_height(px(21.0))
            .text_color(if playing { color } else { p.text_3 });
        let number = if let Some(position) = mark {
            number.rounded_full().bg(p.accent).text_color(p.ink).child((position + 1).to_string())
        } else if playing {
            number.child(icon(Icon::Playing, 13.0, color))
        } else {
            number.child((i + 1).to_string())
        };
        button_surface(("playlist-track", entry.id as u64), base, p.white(0.11), window, cx)
            .absolute()
            .left(px(5.0))
            .right(px(5.0))
            .h(px(ROW))
            .px(px(6.0))
            .rounded(px(radius::ROW))
            .flex()
            .items_center()
            .gap(px(if self.width > 440.0 { 10.0 } else { 5.0 }))
            .text_size(px(text::SMALL.size))
            .text_color(p.text_2)
            .child(number)
            .child(self.art(key, 32.0, radius::KEY))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(text::BODY.size))
                            .line_height(px(text::BODY.line))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(title),
                    )
                    .children(
                        match &entry.track {
                            PlaylistTrack::Stream(remote) => Some(&remote.artist),
                            _ => meta.map(|(track, _, _)| &track.artist),
                        }
                        .map(|artist| div().truncate().line_height(px(text::SMALL.line)).child(label(artist))),
                    ),
            )
            .when_some(
                match &entry.track {
                    PlaylistTrack::Stream(remote) => Some((&remote.album, remote.duration_ms)),
                    _ => meta.map(|(track, album, _)| (&album.title, u64::from(track.duration_ms))),
                },
                |line, (album_title, ms)| {
                    line.when(self.width >= 570.0, |line| {
                        line.child(div().w(px(self.width * 0.26)).truncate().child(label(album_title)))
                    })
                    .child(div().flex_none().font_features(tabular()).child(duration(ms as f32 / 1000.0)))
                },
            )
            .when(ed.marks().is_empty(), |line| {
                line.on_mouse_down(MouseButton::Left, move |event, _, cx| {
                    let board = &press.read(cx).playlists;
                    board.layout.borrow_mut().press = Some(Press { from: i, start: event.position, dragging: false });
                })
            })
            .on_click(move |event, window, cx| {
                let modifiers = match event {
                    ClickEvent::Mouse(click) => click.down.modifiers,
                    _ => gpui::Modifiers::default(),
                };
                let action = if modifiers.shift {
                    Action::Range(i)
                } else if modifiers.control || modifiers.platform {
                    Action::Mark(i)
                } else if event.click_count() >= 2 {
                    Action::Play(i)
                } else {
                    Action::Focus(i)
                };
                run(&owner, action, window, cx);
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                run(&menu, Action::Menu(Some(i), event.position), window, cx)
            })
    }

    fn selection(&self, board: &Board, ed: &Editor, window: &mut Window, cx: &mut App) -> Div {
        let p = self.frame.palette;
        let hint = shortcut_hint(cx, Keys::Album, &Command::SelectionOrder).filter(|_| self.width >= 490.0);
        let mut summary = count(ed.marks().len());
        if ed.ranging() && self.width > 400.0 {
            summary = format!("{} · {summary}", tr("playlist-range"));
        }
        let disclosure = if board.order.is_some() { Icon::ChevronDown } else { Icon::ChevronRight };
        line()
            .h(px(BAR))
            .flex_none()
            .gap(px(5.0))
            .px(px(6.0))
            .bg(p.glass_dense)
            .rounded(px(radius::COVER))
            .child(
                self.button("playlist-order-button", Action::Order, false, window, cx)
                    .flex_1()
                    .child(icon(disclosure, 12.0, p.text))
                    .when(self.width > 625.0, |line| {
                        line.children(ed.marks().iter().take(3).filter_map(|&id| {
                            let entry = &ed.playlist.entries[ed.entry_index(id)?];
                            Some(self.art(board.key(&entry.track), 22.0, radius::KEY))
                        }))
                    })
                    .child(div().truncate().child(summary))
                    .children(hint.map(Kbd::new)),
            )
            .child(
                self.button("playlist-destination", Action::AddTo, true, window, cx)
                    .child(icon(Icon::Add, 13.0, p.ink))
                    .when(self.width >= 330.0, |button| button.child(tr("playlist-add"))),
            )
            .child(self.button("playlist-clear", Action::Clear, false, window, cx).flex_none().child(icon(
                Icon::Close,
                14.0,
                p.text,
            )))
    }

    fn order_row(
        &self,
        board: &Board,
        ed: &Editor,
        i: usize,
        index: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let p = self.frame.palette;
        let entry = &ed.playlist.entries[index];
        let title = board.title(&entry.track);
        let owner = self.owner.clone();
        let bg = if board.order == Some(i) { p.accent_wash(0.16) } else { p.white(0.0) };
        button_surface(("playlist-picked", i), bg, p.white(0.09), window, cx)
            .absolute()
            .left(px(6.0))
            .right(px(6.0))
            .h(px(ORDER))
            .rounded(px(radius::ROW))
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(px(text::SMALL.size))
            .child(div().min_w(px(25.0)).text_center().child((i + 1).to_string()))
            .child(self.art(board.key(&entry.track), 23.0, radius::KEY))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .when(i > 0, |row| {
                row.child(self.button(("mark-up", i), Action::MoveMark(i, i - 1), false, window, cx).child(icon(
                    Icon::ArrowUp,
                    12.0,
                    p.text,
                )))
            })
            .when(i + 1 < ed.marks().len(), |row| {
                row.child(self.button(("mark-down", i), Action::MoveMark(i, i + 2), false, window, cx).child(icon(
                    Icon::ArrowDown,
                    12.0,
                    p.text,
                )))
            })
            .child(self.button(("unmark", i), Action::RemoveMark(i), false, window, cx).child(icon(
                Icon::Close,
                12.0,
                p.text,
            )))
            .on_click(move |_, window, cx| run(&owner, Action::FocusMark(i), window, cx))
    }
}

fn insertion(board: &Board, first: f32, tracks: usize, pointer: Point<Pixels>) -> Option<usize> {
    let bounds = board.scroll.bounds();
    let y = f32::from(pointer.y - bounds.origin.y - board.scroll.offset().y) - first;
    (bounds.contains(&pointer) && (-GAP..=tracks as f32 * ROW + GAP).contains(&y))
        .then(|| ((y / ROW).round() as usize).min(tracks))
}

fn drag(this: &mut MainWindow, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<MainWindow>) {
    let mut layout = this.playlists.layout.borrow_mut();
    let Some(press) = layout.press.as_mut() else { return };
    if event.pressed_button != Some(MouseButton::Left) {
        layout.press = None;
    } else {
        let d = event.position - press.start;
        if !press.dragging && f32::from(d.x).hypot(f32::from(d.y)) < 5.0 {
            return;
        }
        press.dragging = true;
    }
    this.center.update(cx, |_, cx| cx.notify());
}

#[cfg(test)]
mod tests {
    use super::{ROW, ScrollHandle, px, reveal, visible};

    #[test]
    fn virtual_rows_include_partial_edges_and_skip_the_panel_header() {
        assert_eq!(visible(-120.0, 100.0, ROW, 30), 0..0);
        assert_eq!(visible(-12.0, 100.0, ROW, 30), 0..2);
        assert_eq!(visible(ROW - 1.0, 2.0, ROW, 30), 0..2);
        assert_eq!(visible(29.0 * ROW, 200.0, ROW, 30), 29..30);
        assert_eq!(visible(0.0, 200.0, ROW, 0), 0..0);
    }

    #[test]
    fn revealing_a_row_moves_only_to_the_nearest_edge() {
        let scroll = ScrollHandle::default();
        reveal(&scroll, 300.0, 344.0, 180.0, 400.0);
        assert_eq!(scroll.offset().y, px(-164.0));
        reveal(&scroll, 256.0, 300.0, 180.0, 400.0);
        assert_eq!(scroll.offset().y, px(-164.0));
        reveal(&scroll, 100.0, 144.0, 180.0, 400.0);
        assert_eq!(scroll.offset().y, px(-100.0));
        reveal(&scroll, 0.0, 300.0, 180.0, 0.0);
        assert_eq!(scroll.offset().y, px(0.0));
    }
}
