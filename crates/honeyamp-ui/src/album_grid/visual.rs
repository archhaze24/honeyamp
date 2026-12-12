//! Marks keep insertion order. Only an uncommitted range follows the cursor.
use super::*;

// A modifier released before the button must not turn a mark into playback.
pub(crate) fn mark_modifiers(event: &ClickEvent) -> gpui::Modifiers {
    match event {
        ClickEvent::Mouse(click) => click.down.modifiers,
        _ => gpui::Modifiers::default(),
    }
}

pub(crate) fn toggle_modifier(modifiers: gpui::Modifiers) -> bool {
    if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control }
}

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

/// Keep marks in playback order and a sorted index for membership and range
/// counts. Moving a large range shares both lists with the previous frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Marks {
    order: Vec<usize>,
    // (display index, one-based playback position)
    sorted: Vec<(usize, usize)>,
}

impl Marks {
    fn from_order(order: Vec<usize>) -> Self {
        let mut sorted: Vec<_> = order.iter().enumerate().map(|(rank, &i)| (i, rank + 1)).collect();
        sorted.sort_unstable();
        Self { order, sorted }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Selection {
    scope: Scope,
    marks: Arc<Marks>,
    range: Option<Span>,
}

impl Selection {
    fn new(scope: Scope) -> Self {
        Self { scope, marks: Arc::default(), range: None }
    }

    fn includes(&self, scope: Scope, at: usize) -> bool {
        self.scope == scope
            && (self.range.is_some_and(|span| span.includes(scope, at))
                || self.marks.sorted.binary_search_by_key(&at, |&(i, _)| i).is_ok())
    }

    fn rank(&self, scope: Scope, at: usize) -> Option<usize> {
        if scope != self.scope {
            return None;
        }
        let sorted = &self.marks.sorted;
        match sorted.binary_search_by_key(&at, |&(i, _)| i) {
            Ok(pos) => Some(sorted[pos].1),
            Err(pos) => {
                let range = self.range?.indices();
                if !range.contains(&at) {
                    return None;
                }
                let earlier = pos - sorted.partition_point(|&(i, _)| i < range.start);
                Some(sorted.len() + (at - range.start) - earlier + 1)
            }
        }
    }

    fn count(&self) -> usize {
        let sorted = &self.marks.sorted;
        let Some(range) = self.range.map(Span::indices) else { return sorted.len() };
        let overlap =
            sorted.partition_point(|&(i, _)| i < range.end) - sorted.partition_point(|&(i, _)| i < range.start);
        sorted.len() + range.len() - overlap
    }

    fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        let extra = self.range.map(Span::indices).unwrap_or_default();
        self.marks
            .order
            .iter()
            .copied()
            .chain(extra.filter(|i| self.marks.sorted.binary_search_by_key(i, |&(i, _)| i).is_err()))
    }

    fn commit(&mut self) {
        if self.range.is_none() {
            return;
        }
        self.marks = Arc::new(Marks::from_order(self.indices().collect()));
        self.range = None;
    }

    fn toggle(&mut self, at: usize) {
        self.commit();
        let marks = Arc::make_mut(&mut self.marks);
        match marks.sorted.binary_search_by_key(&at, |&(i, _)| i) {
            Ok(i) => {
                let (_, removed) = marks.sorted.remove(i);
                for (_, rank) in &mut marks.sorted {
                    if *rank > removed {
                        *rank -= 1;
                    }
                }
                marks.order.retain(|&item| item != at);
            }
            Err(i) => {
                marks.sorted.insert(i, (at, marks.order.len() + 1));
                marks.order.push(at);
            }
        }
    }
}

/// The number and kind of items in a Visual selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisualCount {
    /// Tracks of one album, rather than albums in the grid or group.
    pub tracks: bool,
    /// Whether moving the cursor extends a range.
    pub extending: bool,
    /// Unique marked items.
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

/// Mark order, with each range in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VisualSelection {
    /// Albums of the view or of a single group.
    Albums(Vec<AlbumKey>),
    /// Track indices in one album.
    Tracks(AlbumKey, Vec<usize>),
}

#[derive(Default)]
pub(super) struct Visual {
    pub groups: bool,
    selection: Option<Selection>,
    // A few weighted ranges, independent of the number of selected albums.
    previous: Vec<(Selection, f32)>,
    fade: Option<Tween>,
}

impl Visual {
    /// A rescan or a new play can reorder the same view. Keep the chosen
    /// items in playback order. Freeze a range before newly inserted rows
    /// can become part of it. Explicit view and filter changes clear it first.
    pub fn prepare_rows<T, K: Copy + Eq + std::hash::Hash>(
        &mut self,
        scope: Scope,
        old: &[T],
        new: &[T],
        key: impl Fn(&T) -> K,
    ) -> bool {
        if self.selection.as_ref().is_none_or(|s| s.scope != scope)
            && !self.previous.iter().any(|(s, _)| s.scope == scope)
        {
            return false;
        }
        if old.iter().map(&key).eq(new.iter().map(&key)) {
            return false;
        }
        self.previous.retain(|(s, _)| s.scope != scope);
        let Some(selection) = self.selection.as_ref().filter(|s| s.scope == scope) else { return false };
        let mut positions = std::collections::HashMap::with_capacity(new.len());
        for (index, item) in new.iter().enumerate() {
            positions.entry(key(item)).and_modify(|slot| *slot = None).or_insert(Some(index));
        }
        // A duplicate key cannot distinguish the copies after a reorder.
        let mut seen = std::collections::HashSet::with_capacity(old.len());
        for item in old {
            if !seen.insert(key(item)) {
                positions.remove(&key(item));
            }
        }
        let order: Vec<_> =
            selection.indices().filter_map(|index| positions.get(&key(old.get(index)?)).copied().flatten()).collect();
        self.selection =
            (!order.is_empty()).then(|| Selection { scope, marks: Arc::new(Marks::from_order(order)), range: None });
        self.previous.clear();
        self.fade = None;
        true
    }

    fn change(&mut self, selection: Option<Selection>, cx: &mut Context<AlbumGrid>) {
        if self.selection == selection {
            return;
        }
        let clock = Clock::global(cx);
        self.retarget(selection, clock, clock.now());
        cx.emit(VisualChanged);
        cx.notify();
    }

    fn retarget(&mut self, selection: Option<Selection>, clock: &Clock, now: Time) {
        let amount = self.fade.map_or(1.0, |fade| fade.value(now));
        for (_, weight) in &mut self.previous {
            *weight *= 1.0 - amount;
        }
        self.previous.retain(|(_, weight)| *weight > 0.001);
        if let Some(old) = self.selection.take()
            && amount > 0.001
        {
            self.previous.push((old, amount));
        }
        self.selection = selection;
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
        let to = f32::from(self.selection.as_ref().is_some_and(|s| s.includes(scope, index)));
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
        let rank = self.selection.as_ref().and_then(|s| s.rank(scope, index));
        let old = self.previous.iter().rev().find_map(|(s, _)| s.rank(scope, index));
        let number = rank.or(old)?;
        let changed = rank.is_some() && old.is_some() && rank != old;
        let digits = number.ilog10() as f32 + 1.0;
        let diameter = (side * 0.21).clamp(22.0, 29.0);
        let inset = (side * 0.055).clamp(4.0, 9.0);
        let opacity = if changed { self.fade.map_or(1.0, |f| 0.65 + 0.35 * f.value(frame.now)) } else { 1.0 };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size(px(side))
                .rounded(px(radius::COVER))
                .opacity(alpha)
                .bg(palette.black(0.28))
                .border_2()
                .border_color(palette.white(0.95))
                .child(
                    div()
                        .absolute()
                        .right(px(inset))
                        .bottom(px(inset))
                        .h(px(diameter))
                        .min_w(px(diameter))
                        .px(px(6.0))
                        .flex()
                        .justify_center()
                        .items_center()
                        .rounded_full()
                        .bg(palette.white(1.0))
                        .shadow(theme::drop_shadow(2.0, 7.0, 0.0, 0.5))
                        .font_features(tabular())
                        .font_weight(FontWeight::BOLD)
                        .text_size(px((diameter * 0.51).min((side - 2.0 * inset - 16.0) / digits)))
                        .line_height(px(diameter))
                        .text_color(palette.black(0.95 * opacity))
                        .child(number.to_string()),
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
        let Some(selection) = self.visual.selection.as_ref() else { return };
        let Some((_, end)) = self.visual_cursor().filter(|(scope, _)| *scope == selection.scope) else {
            self.clear_visual(cx);
            return;
        };
        if let Some(span) = selection.range
            && span.end != end
        {
            let mut next = selection.clone();
            next.range = Some(Span { end, ..span });
            self.visual.change(Some(next), cx);
        }
    }

    /// The number of unique marked items, including an active range.
    pub fn visual_count(&self) -> Option<VisualCount> {
        self.visual.selection.as_ref().map(|s| VisualCount {
            extending: s.range.is_some(),
            tracks: matches!(s.scope, Scope::Tracks(_)),
            count: s.count(),
        })
    }

    fn marks_in(&self, scope: Scope) -> Selection {
        self.visual.selection.as_ref().filter(|s| s.scope == scope).cloned().unwrap_or_else(|| Selection::new(scope))
    }

    /// Toggle a single mark, or start/finish an additive range.
    pub fn toggle_visual(&mut self, range: bool, cx: &mut Context<Self>) -> bool {
        let Some((scope, at)) = self.visual_cursor() else { return false };
        let mut next = self.marks_in(scope);
        if !range {
            next.toggle(at);
        } else if next.range.is_some() {
            next.commit();
        } else {
            next.range = Some(Span { scope, anchor: at, end: at });
        }
        self.visual.change((next.count() > 0).then_some(next), cx);
        true
    }

    /// Leave Visual mode without moving the cursor.
    pub fn clear_visual(&mut self, cx: &mut Context<Self>) -> bool {
        let active = self.visual.selection.is_some();
        self.visual.change(None, cx);
        active
    }

    /// Resolve only when an action needs the items.
    pub fn visual_selection(&self) -> Option<VisualSelection> {
        let selected = self.visual.selection.as_ref()?;
        let key_at = |i: usize| match selected.scope {
            Scope::Tiles => self.model.albums.get(i).map(|a| a.key),
            Scope::Strip(_) => self.model.open_panel()?.group()?.details.albums.get(i).map(|a| a.key),
            Scope::Tracks(_) => None,
        };
        match selected.scope {
            Scope::Tracks(album) => Some(VisualSelection::Tracks(album, selected.indices().collect())),
            _ => Some(VisualSelection::Albums(selected.indices().map(key_at).collect::<Option<_>>()?)),
        }
    }

    /// Menu actions apply to the selection only when the pointer is inside it.
    pub fn visual_contains(&self, target: GridMenuTarget) -> bool {
        let Some(s) = &self.visual.selection else { return false };
        match target {
            GridMenuTarget::Tile(key) if s.scope == Scope::Tiles => {
                self.model.index_of(key).is_some_and(|i| s.includes(s.scope, i))
            }
            GridMenuTarget::AlbumStrip(key) if matches!(s.scope, Scope::Strip(_)) => self
                .model
                .open_panel()
                .and_then(Panel::group)
                .and_then(|g| g.details.albums.iter().position(|a| a.key == key))
                .is_some_and(|i| s.includes(s.scope, i)),
            GridMenuTarget::Track { album, track } => s.includes(Scope::Tracks(album), track),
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
        let modifiers = mark_modifiers(event);
        let range = modifiers.shift;
        if (!toggle_modifier(modifiers) && !range) || (scope == Scope::Tiles && self.visual.groups) {
            self.clear_visual(cx);
            return false;
        }
        let mut next = self.marks_in(scope);
        if range {
            next.commit();
            let anchor =
                self.visual_cursor().filter(|(current, _)| *current == scope).map(|(_, at)| at).unwrap_or(index);
            next.range = Some(Span { scope, anchor, end: index });
            next.commit();
        } else {
            next.toggle(index);
        }
        // Keep the clicked row under the pointer. The keyboard scroll margin
        // would otherwise shift the next target after a click near an edge.
        let scroll = self.model.scroll;
        self.clear_visual(cx);
        self.apply(cx, |model, clock| match scope {
            Scope::Tiles => model.focus_tile(index, clock, clock.now()),
            Scope::Strip(_) => model.select_in_group(index, clock, clock.now()),
            Scope::Tracks(_) => model.put_track_cursor(index, clock, clock.now()),
        });
        self.model.scroll = scroll;
        self.visual.change((next.count() > 0).then_some(next), cx);
        true
    }

    /// Jumps and pages stay within the current strip or list.
    pub fn visual_jump(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some((scope, cursor)) = self.visual_cursor() else { return };
        self.apply(cx, |model, clock| {
            let now = clock.now();
            match scope {
                Scope::Tracks(_) => model.move_track_cursor(delta, clock, now),
                Scope::Tiles => model.select(cursor.saturating_add_signed(delta), clock, now),
                Scope::Strip(_) => {
                    let Some((layout, at)) = model.group_cursor() else { return false };
                    model.select_in_group(at.saturating_add_signed(delta).min(layout.count - 1), clock, now)
                }
            }
        });
    }

    pub(super) fn visual_rows(&mut self, rows: isize, cx: &mut Context<Self>) {
        let Some((scope, _)) = self.visual_cursor() else { return };
        match scope {
            Scope::Tracks(_) => self.move_track(rows, cx),
            Scope::Tiles => self.apply(cx, |model, clock| {
                let step = if rows < 0 { GridStep::Up } else { GridStep::Down };
                model.counted_tiles(step, rows.unsigned_abs(), clock)
            }),
            Scope::Strip(_) => {
                if let Some((layout, at)) = self.model.group_cursor()
                    && let Some(next) = layout.clamped_step_rows(at, rows)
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
    fn visual_marks_follow_the_modifiers_at_mouse_down() {
        let mut click = gpui::MouseClickEvent::default();
        click.down.modifiers.shift = true;
        assert!(mark_modifiers(&ClickEvent::Mouse(click.clone())).shift);
        click.down.modifiers = gpui::Modifiers {
            platform: cfg!(target_os = "macos"),
            control: !cfg!(target_os = "macos"),
            ..Default::default()
        };
        assert!(toggle_modifier(mark_modifiers(&ClickEvent::Mouse(click))));
    }

    #[test]
    fn visual_marks_survive_a_repaint_but_never_move_to_another_album() {
        let tile = |id| GridAlbum {
            missing_cover: false,
            key: AlbumKey(id),
            title: SharedString::default(),
            artist: SharedString::default(),
            colors: fallback_colors(0),
            collage: Vec::new(),
            notes: Vec::new(),
        };
        let old = [tile(1), tile(2)];
        let mut new = old.clone();
        new[0].colors = fallback_colors(1);
        let mut selection = Selection::new(Scope::Tiles);
        selection.toggle(0);
        let mut visual = Visual { selection: Some(selection.clone()), ..Default::default() };
        assert!(!visual.prepare_rows(Scope::Tiles, &old, &new, |album| album.key));
        assert_eq!(visual.selection, Some(selection));
        new.swap(0, 1);
        assert!(visual.prepare_rows(Scope::Tiles, &old, &new, |album| album.key));
        assert_eq!(visual.alpha(Scope::Tiles, 0, Time(0.0)), 0.0);
        assert_eq!(visual.alpha(Scope::Tiles, 1, Time(0.0)), 1.0);
        assert!(visual.prepare_rows(Scope::Tiles, &new, &new[..1], |album| album.key));
        assert!(visual.selection.is_none());
    }

    #[test]
    fn inserted_rows_never_join_a_live_range_on_refresh() {
        for scope in [Scope::Tiles, Scope::Strip(AlbumKey(2)), Scope::Tracks(AlbumKey(3))] {
            let mut marks = Selection::new(scope);
            marks.toggle(3);
            marks.range = Some(Span { scope, anchor: 2, end: 0 });
            let mut visual = Visual { selection: Some(marks), ..Default::default() };
            assert!(visual.prepare_rows(scope, &[10, 20, 30, 40], &[40, 30, 15, 20, 10], |&id| id));
            let selection = visual.selection.as_ref().unwrap();
            assert!(selection.range.is_none());
            assert_eq!(selection.indices().collect::<Vec<_>>(), [0, 4, 3, 1]);
            assert!(visual.prepare_rows(scope, &[40, 30, 15, 20, 10], &[20, 30, 20], |&id| id));
            assert_eq!(visual.selection.as_ref().unwrap().indices().collect::<Vec<_>>(), [1]);
        }
    }

    #[test]
    fn rapid_reversal_keeps_the_current_opacity() {
        let mut visual = Visual::default();
        let clock = Clock::new();
        let span = Span { scope: Scope::Tiles, anchor: 1, end: 100_000 };
        let mut selection = Selection::new(span.scope);
        selection.range = Some(span);
        visual.retarget(Some(selection.clone()), &clock, Time(0.0));
        let turn = Time(0.03);
        let alpha = visual.alpha(Scope::Tiles, 42, turn);
        assert!(alpha > 0.0 && alpha < 1.0);
        selection.range = Some(Span { end: 5, ..span });
        visual.retarget(Some(selection), &clock, turn);
        assert!((visual.alpha(Scope::Tiles, 42, turn) - alpha).abs() < 0.001);
        assert!(!visual.tick(Time(1.0)));
        assert_eq!(visual.alpha(Scope::Tiles, 42, Time(1.0)), 0.0);
    }

    #[test]
    fn marks_preserve_choice_order_and_reverse_ranges_skip_duplicates() {
        let scope = Scope::Tiles;
        let mut selection = Selection::new(scope);
        for at in [8, 3, 5, 3, 4] {
            selection.toggle(at);
        }
        selection.range = Some(Span { scope, anchor: 6, end: 2 });
        assert_eq!(selection.count(), 6);
        assert_eq!(selection.indices().collect::<Vec<_>>(), [8, 5, 4, 2, 3, 6]);
        let check = |selection: &Selection| {
            for (i, at) in selection.indices().enumerate() {
                assert_eq!(selection.rank(scope, at), Some(i + 1));
            }
            assert_eq!(selection.rank(scope, 7), None);
        };
        check(&selection);
        selection.commit();
        check(&selection);
        selection.toggle(5);
        check(&selection);
        assert_eq!(selection.indices().collect::<Vec<_>>(), [8, 4, 2, 3, 6]);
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
