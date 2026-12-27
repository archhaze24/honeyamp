//! Compact track lists keep one cursor and one playback order, regardless of width.
use super::*;
use honeyamp_ui::context_menu::{ContextMenu, MenuItem};
use honeyamp_ui::motion::Time;
use std::ops::Range;

const MIN_WIDTH: f32 = 352.;
const LIMIT: usize = 3;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum TrackView {
    #[default]
    Plugin,
    List,
    Columns,
}

impl TrackView {
    pub(super) fn parse(value: &str) -> Self {
        match value {
            "list" => Self::List,
            "columns" => Self::Columns,
            _ => Self::Plugin,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::List => "list",
            Self::Columns => "columns",
        }
    }

    fn label(self) -> &'static str {
        tr(match self {
            Self::Plugin => "source-view-plugin",
            Self::List => "source-list",
            Self::Columns => "source-view-columns",
        })
    }

    fn columns(self, recommended: bool, width: f32) -> usize {
        if self == Self::List || (self == Self::Plugin && !recommended) {
            return 1;
        }
        ((width / MIN_WIDTH) as usize).clamp(1, LIMIT)
    }
}

/// Restrict the choice to complete, unsectioned track lists. A service may
/// identify an album only by the album ID of the tracks on the detail page.
pub(super) fn standalone(page: &Page, request: &Request, origin: Option<Kind>) -> bool {
    page.layout == Layout::Rows
        && page.sections.is_empty()
        && page.form.is_none()
        && !page.items.is_empty()
        && !matches!(origin, Some(Kind::Album | Kind::Track))
        && page.subject.as_ref().is_none_or(|s| !matches!(s.kind, Kind::Album | Kind::Track))
        && page.items.iter().all(|item| item.kind == Kind::Track)
        && !matches!(request, Request::Detail { id, .. } if page.items.iter().any(|t| t.album_id.as_ref() == Some(id)))
}

impl Browser {
    fn view(&self) -> TrackView {
        self.selected.as_ref().and_then(|id| self.track_views.get(&id.0)).copied().unwrap_or_default()
    }

    fn track_list(&self) -> bool {
        self.active && self.preview.is_none() && self.current.as_ref().is_some_and(|loc| loc.native.track_rows)
    }

    pub(super) fn arrange_tracks(&mut self, width: f32, clock: &Clock, now: Time) {
        let view = self.view();
        if let Some(loc) = self.preview.as_mut().or(self.current.as_mut()) {
            loc.arrange_tracks(view, width, clock, now);
        }
    }
}

impl MainWindow {
    pub(in crate::main_window) fn track_view_item(
        &self,
        position: impl Into<MenuAnchor>,
        cx: &Context<Self>,
    ) -> Option<MenuItem> {
        if !self.source.track_list() {
            return None;
        }
        let source = self.source.selected.clone()?;
        let owner = cx.weak_entity();
        let position = position.into();
        let hint = format!("{}  ›", self.source.view().label());
        Some(MenuItem::new(tr("source-track-view"), Some(hint.into()), move |_, cx| {
            let _ = owner.update(cx, |main, cx| {
                if main.source.selected.as_ref() == Some(&source) && main.source.track_list() {
                    main.track_view_menu(&source, position, cx);
                }
            });
        }))
    }

    fn track_view_menu(&mut self, source: &api::SourceId, position: MenuAnchor, cx: &mut Context<Self>) {
        let current = self.source.view();
        let items = [TrackView::Plugin, TrackView::List, TrackView::Columns]
            .into_iter()
            .map(|view| {
                let owner = cx.weak_entity();
                let source = source.clone();
                let mark = (current == view).then(|| SharedString::from("✓"));
                MenuItem::new(view.label(), mark, move |_, cx| {
                    let _ = owner.update(cx, |main, cx| {
                        if main.source.selected.as_ref() != Some(&source)
                            || !main.source.track_list()
                            || main.source.view() == view
                        {
                            return;
                        }
                        main.source.track_views.insert(source.0.clone(), view);
                        player::with(cx, |p, _| {
                            p.source_request(PlayerRequest::SaveTrackView {
                                provider: source.0.clone(),
                                view: view.key(),
                            })
                        });
                        main.center.update(cx, |_, cx| cx.notify());
                        main.schedule_save(cx);
                        cx.notify();
                    });
                })
            })
            .collect();
        let name = self.source.descriptor.as_ref().map_or_else(|| source.0.clone(), |d| d.name.clone());
        ContextMenu::new(position, items).with_title(name, tr("source-track-view")).present(&mut self.context_menu, cx);
        cx.notify();
    }
}

impl Location {
    pub(super) fn columns(&self) -> usize {
        self.native.track_columns.max(1)
    }

    pub(super) fn row(&self, index: usize) -> usize {
        index / self.columns()
    }

    pub(super) fn rows(&self) -> usize {
        self.page.items.len().div_ceil(self.columns())
    }

    pub(super) fn row_items(&self, rows: Range<usize>) -> Range<usize> {
        rows.start * self.columns()..(rows.end * self.columns()).min(self.page.items.len())
    }

    pub(super) fn step_track(&self, command: &Command) -> Option<usize> {
        step(command, self.cursor, self.columns(), self.page.items.len())
    }

    fn arrange_tracks(&mut self, view: TrackView, width: f32, clock: &Clock, now: Time) {
        let columns = if self.native.track_rows { view.columns(self.page.track_columns, width) } else { 1 };
        let old = std::mem::replace(&mut self.native.track_columns, columns);
        let scroll = &self.native.scroll;
        let height = f32::from(scroll.bounds().size.height);
        let anchor = if let Some(saved) = self.native.track_anchor.take() {
            saved
        } else if old != 0 && old != columns {
            let y = self.native.restore_offset.get().unwrap_or_else(|| -f32::from(scroll.offset().y));
            self.native.reveal.get_or_insert(Tween::fixed(1.)).reveal_view(clock, now);
            Anchor::capture(y, height, self.cursor, old)
        } else {
            return;
        };
        let target = anchor.offset(self.cursor, self.page.items.len(), columns, height);
        self.native.glide.set(None);
        self.native.row_ring.set(None);
        self.native.restore_offset.set(Some(target));
    }
}

fn step(command: &Command, index: usize, columns: usize, count: usize) -> Option<usize> {
    let last = count.saturating_sub(1);
    let row = index / columns;
    let col = index % columns;
    let delta = match command {
        Command::Top => return Some(0),
        Command::Bottom => return Some(last),
        Command::Move(Direction::Left) if columns > 1 => return Some(index - usize::from(col > 0)),
        Command::Move(Direction::Right) if columns > 1 => {
            return Some((index + usize::from(col + 1 < columns)).min(last));
        }
        Command::Move(Direction::Up) => -1,
        Command::Move(Direction::Down) => 1,
        Command::Page(Vertical::Up) => -10,
        Command::HalfPage(Vertical::Up) => -5,
        Command::Page(Vertical::Down) => 10,
        Command::HalfPage(Vertical::Down) => 5,
        _ => return None,
    };
    let next = row.saturating_add_signed(delta).min(last / columns);
    Some((next * columns + col).min(last))
}

/// Keep a visible selection at the same height through a resize or restart.
/// After a wheel scroll the cursor can be far away, so follow the first visible item.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct Anchor {
    first: Option<usize>,
    top: f32,
}

impl Anchor {
    pub(super) fn capture(y: f32, height: f32, cursor: usize, columns: usize) -> Self {
        let pitch = artwork::ROW_HEIGHT;
        let y = y.max(0.);
        let top = (cursor / columns) as f32 * pitch - y;
        if top >= 0. && top + pitch <= height {
            Self { first: None, top }
        } else {
            let row = (y / pitch).floor();
            Self { first: Some((row as usize).saturating_mul(columns)), top: row * pitch - y }
        }
    }

    fn offset(self, cursor: usize, count: usize, columns: usize, height: f32) -> f32 {
        let pitch = artwork::ROW_HEIGHT;
        let next = (self.first.unwrap_or(cursor) / columns) as f32 * pitch - self.top;
        next.clamp(0., (count.div_ceil(columns) as f32 * pitch - height).max(0.))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Anchor, Command, Direction, Kind, Layout, Location, Reply, Request, TrackView, Vertical, standalone, step,
    };
    use serde_json::json;

    fn tracks(count: usize) -> Location {
        let request = Request::Browse { tab: "tracks".into(), cursor: None };
        let row = json!({"kind":"track","id":"echo","album_id":"record","title":"Echo","open":true,"play":true});
        let Reply::Page(page) = request.reply(json!({"items":vec![row; count]})).unwrap() else { unreachable!() };
        let mut loc = Location { request, page: *page, cursor: 0, native: Default::default() };
        loc.native.track_rows = standalone(&loc.page, &loc.request, None);
        loc
    }

    #[test]
    fn only_a_standalone_track_list_can_change_view() {
        let mut loc = tracks(7);
        assert!(loc.native.track_rows);
        assert!(!tracks(0).native.track_rows);
        loc.request = Request::Detail { id: "record".into(), cursor: None };
        assert!(!standalone(&loc.page, &loc.request, None));
        loc.request = Request::Detail { id: "playlist".into(), cursor: None };
        assert!(standalone(&loc.page, &loc.request, Some(Kind::Playlist)));
        assert!(!standalone(&loc.page, &loc.request, Some(Kind::Album)));
        assert!(!standalone(&loc.page, &loc.request, Some(Kind::Track)));
        loc.page.subject = Some(Box::new(loc.page.items[0].clone()));
        assert!(!standalone(&loc.page, &loc.request, None));
        loc.page.subject = None;
        loc.page.layout = Layout::Grid;
        assert!(!standalone(&loc.page, &loc.request, None));
        loc.page.layout = Layout::Rows;
        loc.page.items[6].kind = Kind::Album;
        assert!(!standalone(&loc.page, &loc.request, None));
        loc.page.items[6].kind = Kind::Track;
        loc.page.sections.push(serde_json::from_value(json!({"title":"Other","start":0,"layout":"rows"})).unwrap());
        assert!(!standalone(&loc.page, &loc.request, None));
    }

    #[test]
    fn view_follows_the_service_until_the_listener_overrides_it() {
        let mut browser = super::super::tests::browser();
        assert_eq!(browser.view().columns(false, 1180.), 1);
        assert_eq!(browser.view().columns(true, 1180.), 3);
        browser.track_views.insert("one".into(), TrackView::List);
        assert_eq!(browser.view().columns(true, 1180.), 1);
        browser.selected = Some(("two".into(), [1; 32]));
        assert_eq!(browser.view(), TrackView::Plugin);
        browser.track_views.insert("two".into(), TrackView::Columns);
        for (width, columns) in [(0., 1), (420., 1), (703., 1), (704., 2), (1056., 3), (2048., 3)] {
            assert_eq!(browser.view().columns(false, width), columns);
        }
        browser.selected = Some(("one".into(), [3; 32]));
        assert_eq!(browser.view(), TrackView::List);
        assert_eq!(TrackView::parse("unknown"), TrackView::Plugin);
        for view in [TrackView::Plugin, TrackView::List, TrackView::Columns] {
            assert_eq!(TrackView::parse(view.key()), view);
        }
    }

    #[test]
    fn moves_stay_on_the_row_and_can_reach_an_incomplete_last_row() {
        let go = |i, d| step(&Command::Move(d), i, 3, 95);
        assert_eq!(go(3, Direction::Left), Some(3));
        assert_eq!(go(5, Direction::Right), Some(5));
        assert_eq!(go(92, Direction::Down), Some(94));
        assert_eq!(go(94, Direction::Right), Some(94));
        assert_eq!(go(94, Direction::Down), Some(94));
        assert_eq!(go(94, Direction::Up), Some(91));
        assert_eq!(go(2, Direction::Up), Some(2));
        assert_eq!(step(&Command::Page(Vertical::Down), 2, 3, 95), Some(32));
        assert_eq!(step(&Command::HalfPage(Vertical::Up), 32, 3, 95), Some(17));
        assert_eq!(step(&Command::Bottom, 1, 3, 95), Some(94));
        assert_eq!(step(&Command::Top, 94, 3, 95), Some(0));
        assert_eq!(step(&Command::Move(Direction::Left), 1, 1, 95), None);
        assert_eq!(step(&Command::Move(Direction::Right), 1, 1, 95), None);
        assert_eq!(step(&Command::Move(Direction::Down), 1, 1, 95), Some(2));
    }

    #[test]
    fn visible_rows_include_every_occurrence_and_clip_the_final_cell() {
        let mut loc = tracks(47);
        loc.native.track_columns = 3;
        assert_eq!(loc.rows(), 16);
        assert_eq!(loc.row_items(0..1), 0..3);
        assert_eq!(loc.row_items(14..16), 42..47);
        loc.page.items.push(loc.page.items[0].clone());
        assert_eq!(loc.row_items(14..16), 42..48);
        loc.page.items.push(loc.page.items[0].clone());
        assert_eq!(loc.rows(), 17);
        assert_eq!(loc.row_items(14..17), 42..49);
    }

    #[test]
    fn resize_preserves_the_visible_selection_or_the_readers_scroll_position() {
        let reflow = |y, h, i, n, a, b| Anchor::capture(y, h, i, a).offset(i, n, b, h);
        let saved = Anchor::capture(1368., 640., 65, 2);
        // No viewport height yet. A restart can restore the page before its first layout.
        assert_eq!(saved.offset(65, 95, 3, 0.), 840.);
        assert_eq!(reflow(432., 480., 32, 95, 3, 1), 1488.);
        assert_eq!(reflow(1488., 480., 32, 95, 1, 3), 432.);
        assert_eq!(reflow(441.5, 480., 1, 95, 3, 1), 1305.5);
        assert_eq!(reflow(4320., 480., 94, 95, 1, 3), 1056.);
        assert_eq!(reflow(-10., 480., 0, 3, 2, 1), 0.);
    }
}
