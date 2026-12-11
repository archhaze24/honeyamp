//! A range has a fixed anchor. The grid's normal cursor is the moving end.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Tiles,
    Strip(AlbumKey),
    Tracks(AlbumKey),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    scope: Scope,
    anchor: usize,
    end: usize,
}

impl Span {
    fn indices(self) -> Range<usize> {
        self.anchor.min(self.end)..self.anchor.max(self.end) + 1
    }

    fn includes(self, scope: Scope, index: usize) -> bool {
        self.scope == scope && self.indices().contains(&index)
    }
}

/// The number and kind of items in a Visual selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisualCount {
    /// Tracks of one album, rather than albums in the grid or group.
    pub tracks: bool,
    /// Includes both the anchor and the cursor.
    pub count: usize,
}

impl VisualCount {
    /// Item count with the appropriate singular or plural noun.
    pub fn label(self) -> String {
        let item = if self.tracks { "track" } else { "album" };
        let plural = if self.count == 1 { "" } else { "s" };
        format!("{} {item}{plural}", self.count)
    }
}

/// The range changed or was dismissed.
pub struct VisualChanged;
impl EventEmitter<VisualChanged> for AlbumGrid {}

/// Display order, independent of which way the selection grew.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VisualSelection {
    /// Albums of the view or of a single group.
    Albums(Vec<AlbumKey>),
    /// Track indices in one album.
    Tracks(AlbumKey, Range<usize>),
}

#[derive(Default)]
pub(super) struct Visual {
    pub groups: bool,
    pub generation: Option<u64>,
    span: Option<Span>,
    // A few weighted ranges, independent of the number of selected albums.
    previous: Vec<(Span, f32)>,
    fade: Option<Tween>,
}

impl Visual {
    fn change(&mut self, span: Option<Span>, cx: &mut Context<AlbumGrid>) {
        if self.span == span {
            return;
        }
        let clock = Clock::global(cx);
        self.retarget(span, clock, clock.now());
        cx.emit(VisualChanged);
        cx.notify();
    }

    fn retarget(&mut self, span: Option<Span>, clock: &Clock, now: Time) {
        let amount = self.fade.map_or(1.0, |fade| fade.value(now));
        for (_, weight) in &mut self.previous {
            *weight *= 1.0 - amount;
        }
        self.previous.retain(|(_, weight)| *weight > 0.001);
        if let Some(old) = self.span
            && amount > 0.001
        {
            self.previous.push((old, amount));
        }
        self.span = span;
        self.fade =
            (!clock.reduce_motion()).then(|| clock.tween_at(now, 0.0, 1.0, Motion { seconds: 0.11, ..Motion::FADE }));
    }

    pub fn tick(&mut self, now: Time) -> bool {
        if self.fade.is_some_and(|fade| !fade.done(now)) {
            return true;
        }
        self.previous.clear();
        self.fade = None;
        false
    }

    pub fn alpha(&self, scope: Scope, index: usize, now: Time) -> f32 {
        let to = f32::from(self.span.is_some_and(|s| s.includes(scope, index)));
        self.fade.map_or(to, |fade| {
            let from: f32 =
                self.previous.iter().filter(|(s, _)| s.includes(scope, index)).map(|(_, weight)| weight).sum();
            to + (from - to) * (1.0 - fade.value(now))
        })
    }

    pub fn cover(&self, scope: Scope, index: usize, side: f32, frame: &Frame) -> Option<Div> {
        let alpha = self.alpha(scope, index, frame.now);
        if alpha <= 0.0 {
            return None;
        }
        let palette = &frame.palette;
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size(px(side))
                .rounded(px(radius::COVER))
                .opacity(alpha)
                .bg(palette.white(0.13))
                .border_1()
                .border_color(palette.white(0.58))
                .child(
                    div()
                        .absolute()
                        .bottom(px(7.0))
                        .right(px(7.0))
                        .size(px(19.0))
                        .rounded_full()
                        .bg(palette.white(0.96))
                        .shadow(theme::drop_shadow(1.0, 4.0, 0.0, 0.35))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(palette.ink)
                        .text_size(px(12.0))
                        .line_height(px(14.0))
                        .font_weight(FontWeight::BOLD)
                        .child("✓"),
                ),
        )
    }
}

impl AlbumGrid {
    /// Group tiles themselves have no single album to select.
    pub fn set_group_tiles(&mut self, groups: bool) {
        self.visual.groups = groups;
    }

    fn visual_cursor(&self) -> Option<(Scope, usize)> {
        let model = &self.model;
        match model.focus() {
            GridFocus::Tiles if !self.visual.groups && !model.albums.is_empty() => Some((Scope::Tiles, model.selected)),
            GridFocus::Strip => {
                let panel = model.open_panel()?;
                Some((Scope::Strip(panel.key), panel.group()?.selected))
            }
            GridFocus::Tracks => model.track_cursor().map(|(key, index)| (Scope::Tracks(key), index)),
            _ => None,
        }
    }

    pub(super) fn sync_visual(&mut self, cx: &mut Context<Self>) {
        let Some(span) = self.visual.span else { return };
        let next = self.visual_cursor().filter(|(scope, _)| *scope == span.scope).map(|(_, end)| Span { end, ..span });
        self.visual.change(next, cx);
    }

    /// The range in the current view, without allocating its contents.
    pub fn visual_count(&self) -> Option<VisualCount> {
        self.visual
            .span
            .map(|span| VisualCount { tracks: matches!(span.scope, Scope::Tracks(_)), count: span.indices().len() })
    }

    /// Begin at the cursor, or leave it at the active end of the range.
    pub fn toggle_visual(&mut self, cx: &mut Context<Self>) -> bool {
        if self.clear_visual(cx) {
            return true;
        }
        let Some((scope, anchor)) = self.visual_cursor() else { return false };
        self.visual.change(Some(Span { scope, anchor, end: anchor }), cx);
        true
    }

    /// Leave Visual mode without moving the cursor.
    pub fn clear_visual(&mut self, cx: &mut Context<Self>) -> bool {
        let active = self.visual.span.is_some();
        self.visual.change(None, cx);
        active
    }

    /// Resolve only when an action needs the items.
    pub fn visual_selection(&self) -> Option<VisualSelection> {
        let span = self.visual.span?;
        let range = span.indices();
        Some(match span.scope {
            Scope::Tiles => VisualSelection::Albums(self.model.albums.get(range)?.iter().map(|a| a.key).collect()),
            Scope::Strip(_) => VisualSelection::Albums(
                self.model.open_panel()?.group()?.details.albums.get(range)?.iter().map(|a| a.key).collect(),
            ),
            Scope::Tracks(album) => VisualSelection::Tracks(album, range),
        })
    }

    /// Menu actions apply to the range only when the pointer is inside it.
    pub fn visual_contains(&self, target: GridMenuTarget) -> bool {
        let Some(span) = self.visual.span else { return false };
        match target {
            GridMenuTarget::Tile(key) if span.scope == Scope::Tiles => {
                self.model.index_of(key).is_some_and(|i| span.indices().contains(&i))
            }
            GridMenuTarget::AlbumStrip(key) if matches!(span.scope, Scope::Strip(_)) => self
                .model
                .open_panel()
                .and_then(Panel::group)
                .and_then(|g| g.details.albums.get(span.indices()))
                .is_some_and(|items| items.iter().any(|a| a.key == key)),
            GridMenuTarget::Track { album, track } => span.includes(Scope::Tracks(album), track),
            _ => false,
        }
    }

    pub(super) fn visual_click(
        &mut self,
        event: &ClickEvent,
        scope: Scope,
        index: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(event, ClickEvent::Mouse(click) if click.up.modifiers.shift) {
            self.clear_visual(cx);
            return false;
        }
        if scope == Scope::Tiles && self.visual.groups {
            self.clear_visual(cx);
            return false;
        }
        let cursor = self.visual_cursor().filter(|(current, _)| *current == scope).map_or(index, |(_, at)| at);
        let anchor = self.visual.span.filter(|span| span.scope == scope).map_or(cursor, |span| span.anchor);
        self.visual.change(Some(Span { scope, anchor, end: cursor }), cx);
        self.apply(cx, |model, clock| match scope {
            Scope::Tiles => model.focus_tile(index, clock, clock.now()),
            Scope::Strip(_) => model.select_in_group(index, clock, clock.now()),
            Scope::Tracks(_) => model.put_track_cursor(index, clock, clock.now()),
        });
        true
    }

    /// Jumps and pages stay within the current strip or list.
    pub fn visual_jump(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(span) = self.visual.span else { return };
        self.apply(cx, |model, clock| {
            let now = clock.now();
            match span.scope {
                Scope::Tracks(_) => model.move_track_cursor(delta, clock, now),
                Scope::Tiles => model.select(span.end.saturating_add_signed(delta), clock, now),
                Scope::Strip(_) => {
                    let Some((layout, at)) = model.group_cursor() else { return false };
                    model.select_in_group(at.saturating_add_signed(delta).min(layout.count - 1), clock, now)
                }
            }
        });
    }

    pub(super) fn visual_rows(&mut self, rows: isize, cx: &mut Context<Self>) {
        let Some(span) = self.visual.span else { return };
        match span.scope {
            Scope::Tracks(_) => self.move_track(rows, cx),
            Scope::Tiles => self.apply(cx, |model, clock| model.move_by_rows(rows, clock, clock.now())),
            Scope::Strip(_) => {
                if let Some((layout, at)) = self.model.group_cursor()
                    && let Some(next) = layout.step_rows(at, rows)
                {
                    self.apply(cx, |model, clock| model.select_in_group(next, clock, clock.now()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rapid_reversal_keeps_the_current_opacity() {
        let mut visual = Visual::default();
        let clock = Clock::new();
        let span = Span { scope: Scope::Tiles, anchor: 1, end: 100_000 };
        visual.retarget(Some(span), &clock, Time(0.0));
        let turn = Time(0.03);
        let alpha = visual.alpha(Scope::Tiles, 42, turn);
        assert!(alpha > 0.0 && alpha < 1.0);
        visual.retarget(Some(Span { end: 5, ..span }), &clock, turn);
        assert!((visual.alpha(Scope::Tiles, 42, turn) - alpha).abs() < 0.001);
        assert!(!visual.tick(Time(1.0)));
        assert_eq!(visual.alpha(Scope::Tiles, 42, Time(1.0)), 0.0);
    }

    #[test]
    fn ranges_keep_display_order_and_never_cross_containers() {
        let span = Span { scope: Scope::Tracks(AlbumKey(3)), anchor: 6, end: 2 };
        assert_eq!(span.indices(), 2..7);
        assert!(span.includes(span.scope, 6));
        assert!(!span.includes(Scope::Tracks(AlbumKey(4)), 6));
        assert!(!span.includes(Scope::Tiles, 3));
        assert_eq!(Span { end: 6, ..span }.indices(), 6..7);
    }
}
