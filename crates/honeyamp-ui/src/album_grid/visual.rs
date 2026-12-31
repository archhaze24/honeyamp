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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Scope {
    Hidden(AlbumKey),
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

type Row = (Scope, usize);

/// Remember the track IDs and titles even after the panel closes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TrackList {
    album: Row,
    tracks: Arc<Vec<(u128, SharedString)>>,
}

impl TrackList {
    fn new(album: Row, details: &AlbumDetails) -> Self {
        Self { album, tracks: Arc::new(details.tracks.iter().map(|t| (t.id, t.title.clone())).collect()) }
    }
}

/// Keep playback order and a sorted index for membership and range counts.
/// A partial album's cover points at its first pick in playback order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Marks {
    order: Vec<Row>,
    sorted: Vec<(Row, usize)>,
    tracks: usize,
}

impl Marks {
    fn rank(&self, row: Row) -> Option<usize> {
        self.sorted.binary_search_by_key(&row, |&(item, _)| item).ok().map(|i| self.sorted[i].1)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Selection {
    scope: Scope,
    marks: Arc<Marks>,
    lists: std::collections::BTreeMap<AlbumKey, TrackList>,
    range: Option<Span>,
}

impl Selection {
    fn new(scope: Scope) -> Self {
        Self { scope, marks: Arc::default(), lists: Default::default(), range: None }
    }

    fn set_order(&mut self, order: Vec<Row>) {
        let mut sorted = Vec::with_capacity(order.len());
        let mut tracks = 0;
        let mut seen = std::collections::BTreeSet::new();
        for (i, &row) in order.iter().enumerate() {
            sorted.push((row, i + 1));
            if let Scope::Tracks(key) = row.0 {
                tracks += 1;
                if seen.insert(key)
                    && let Some(list) = self.lists.get(&key)
                {
                    sorted.push((list.album, i + 1));
                }
            }
        }
        sorted.sort_unstable();
        self.marks = Arc::new(Marks { order, sorted, tracks });
    }

    fn prune_lists(&mut self) {
        self.lists.retain(|&key, list| {
            let scope = Scope::Tracks(key);
            self.marks.rank(list.album).is_some_and(|rank| self.marks.order[rank - 1].0 == scope)
                || self.range.is_some_and(|span| span.scope == scope)
        });
    }

    fn whole(&self, album: Row) -> bool {
        match self.marks.rank(album) {
            Some(rank) => self.marks.order[rank - 1] == album,
            None => self.range.is_some_and(|span| span.includes(album.0, album.1)),
        }
    }

    fn includes(&self, scope: Scope, at: usize) -> bool {
        self.rank(scope, at).is_some()
    }

    fn active_range(&self) -> Option<Span> {
        let range = self.range?;
        if let Scope::Tracks(key) = range.scope
            && self.lists.get(&key).is_some_and(|list| self.whole(list.album))
        {
            return None;
        }
        Some(range)
    }

    fn rank(&self, scope: Scope, at: usize) -> Option<usize> {
        if let Some(rank) = self.marks.rank((scope, at)) {
            return Some(rank);
        }
        let span = self.active_range()?;
        if let Scope::Tracks(key) = span.scope
            && self.lists.get(&key).is_some_and(|list| list.album == (scope, at))
        {
            return Some(self.marks.order.len() + 1);
        }
        if !span.includes(scope, at) {
            return None;
        }
        Some(self.marks.order.len() + self.extra_count(span, at) + 1)
    }

    fn extra_count(&self, span: Span, end: usize) -> usize {
        let start = span.indices().start;
        let before = |at| self.marks.sorted.partition_point(|&(row, _)| row < (span.scope, at));
        end - start - (before(end) - before(start))
    }

    fn count(&self) -> usize {
        self.marks.order.len() + self.active_range().map_or(0, |span| self.extra_count(span, span.indices().end))
    }

    fn rows(&self) -> impl Iterator<Item = Row> + '_ {
        let extra = self.active_range().into_iter().flat_map(|span| span.indices().map(move |i| (span.scope, i)));
        self.marks.order.iter().copied().chain(extra.filter(|&row| self.marks.rank(row).is_none()))
    }

    #[cfg(test)]
    fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows().map(|(_, i)| i)
    }

    fn commit(&mut self) {
        if self.range.is_some() {
            self.set_order(self.rows().collect());
            self.range = None;
        }
    }

    fn edit_order(&mut self, at: usize, destination: Option<usize>) -> bool {
        if at >= self.count() || destination.is_some_and(|to| at == to || to >= self.count()) {
            return false;
        }
        let mut order: Vec<_> = self.rows().collect();
        let item = order.remove(at);
        if let Some(to) = destination {
            order.insert(to, item);
        }
        self.range = None;
        self.set_order(order);
        true
    }

    // Expand groups into ordinary album rows. Overlapping groups share a single
    // slot per album, and completing a partial album preserves its first rank.
    fn mark_group(&mut self, rows: &[Row], toggle: bool) {
        self.commit();
        let remove = toggle && rows.iter().all(|&row| self.whole(row));
        let members: std::collections::BTreeSet<_> = rows.iter().copied().collect();
        let mut seen = std::collections::BTreeSet::new();
        let mut order = Vec::new();
        for &row in &self.marks.order {
            let album = match row.0 {
                Scope::Tracks(key) => self.lists[&key].album,
                _ => row,
            };
            if !members.contains(&album) {
                order.push(row);
            } else if !remove && seen.insert(album) {
                order.push(album);
            }
        }
        if !remove {
            order.extend(rows.iter().copied().filter(|row| seen.insert(*row)));
        }
        self.set_order(order);
    }

    fn toggle(&mut self, at: usize) {
        self.commit();
        let row = (self.scope, at);
        let mut order = self.marks.order.clone();
        if let Scope::Tracks(key) = self.scope
            && let Some(list) = self.lists.get(&key)
            && self.whole(list.album)
        {
            let rank = self.marks.rank(list.album).unwrap();
            let rest = (0..list.tracks.len()).filter(|&i| i != at).map(|i| (self.scope, i));
            order.splice(rank - 1..rank, rest);
        } else if let Some(rank) = self.marks.rank(row) {
            let removed = order.remove(rank - 1);
            if removed != row {
                // A partial album becomes whole in the first track's place.
                order.retain(|&(scope, _)| scope != removed.0);
                order.insert(rank - 1, row);
            }
        } else {
            order.push(row);
        }
        self.set_order(order);
    }
}

/// The number and kind of items in a Visual selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisualCount {
    /// All selected items are individual tracks.
    pub tracks: bool,
    /// Number of individual tracks within the total.
    pub track_count: usize,
    /// Whether moving the cursor extends a range.
    pub extending: bool,
    /// Unique marked items.
    pub count: usize,
}

impl VisualCount {
    /// Item count with the appropriate singular or plural noun.
    pub fn label(self) -> String {
        if self.track_count > 0 && self.track_count < self.count {
            let albums = crate::format::albums(self.count - self.track_count);
            let tracks = crate::format::tracks(self.track_count);
            return format!("{albums} + {tracks}");
        }
        if self.tracks { crate::format::tracks(self.count) } else { crate::format::albums(self.count) }
    }
}

/// The range changed or was dismissed.
pub struct VisualChanged;
impl EventEmitter<VisualChanged> for AlbumGrid {}

/// The group positions of one view, shared by the grid and the library.
/// Resolve album labels only for groups touched by a selection.
#[derive(Clone, Default)]
pub struct GroupMembers(Option<Rc<Groups>>);

type Members = Vec<(AlbumKey, SharedString)>;

struct Groups {
    tiles: std::collections::HashMap<AlbumKey, (usize, std::cell::OnceCell<Members>)>,
    albums: Box<dyn Fn(usize) -> Members>,
}

impl GroupMembers {
    /// Keys and album lists use the unfiltered playback order.
    pub fn new(keys: impl Iterator<Item = AlbumKey>, albums: impl Fn(usize) -> Members + 'static) -> Self {
        let tiles = keys.enumerate().map(|(i, key)| (key, (i, std::cell::OnceCell::new()))).collect();
        Self(Some(Rc::new(Groups { tiles, albums: Box::new(albums) })))
    }

    /// The group's position in the full view.
    pub fn index(&self, key: AlbumKey) -> Option<usize> {
        Some(self.0.as_ref()?.tiles.get(&key)?.0)
    }

    /// Whether this view has any group tiles.
    pub fn is_empty(&self) -> bool {
        self.0.as_ref().is_none_or(|groups| groups.tiles.is_empty())
    }

    fn get(&self, key: &AlbumKey) -> Option<&[(AlbumKey, SharedString)]> {
        let groups = self.0.as_ref()?;
        let (index, cache) = groups.tiles.get(key)?;
        Some(cache.get_or_init(|| (groups.albums)(*index)))
    }
}

#[derive(Default)]
pub(super) struct Visual {
    members: GroupMembers,
    group_range: Option<(Span, Selection)>,
    visible: std::collections::HashMap<AlbumKey, Row>,
    pub groups: bool,
    pub albums_changed: bool,
    // Snapshot the keys and labels while marks are active. A group can
    // disappear before the next cursor event reaches the selection.
    container: Option<Scope>,
    albums: Vec<(AlbumKey, SharedString)>,
    hidden: std::collections::HashMap<AlbumKey, SharedString>,
    selection: Option<Selection>,
    // A few weighted ranges, independent of the number of selected albums.
    previous: Vec<(Selection, f32)>,
    fade: Option<Tween>,
}

impl Visual {
    fn project(&mut self, container: Option<Scope>, albums: Vec<(AlbumKey, SharedString)>) -> bool {
        self.albums_changed = false;
        let old_scope = std::mem::replace(&mut self.container, container);
        let old = std::mem::replace(&mut self.albums, albums);
        if old_scope == container && old.iter().map(|a| a.0).eq(self.albums.iter().map(|a| a.0)) {
            return false;
        }
        self.previous.clear();
        self.fade = None;
        let Some(selection) = &mut self.selection else { return false };
        selection.commit();
        let mut positions = std::collections::HashMap::new();
        if let Some(scope) = container {
            for (i, (key, _)) in self.albums.iter().enumerate() {
                positions.entry(*key).or_insert((scope, i));
            }
        }
        self.visible = positions;
        let lookup = |key| self.visible.get(&key).copied().unwrap_or((Scope::Hidden(key), 0));
        for (&key, list) in &mut selection.lists {
            list.album = lookup(key);
        }
        let mut hidden = std::collections::HashMap::new();
        let order = selection
            .rows()
            .map(|row| {
                let (key, title) = match row.0 {
                    Scope::Tracks(_) => return row,
                    Scope::Hidden(key) => (key, &self.hidden[&key]),
                    _ => (old[row.1].0, &old[row.1].1),
                };
                let next = lookup(key);
                if matches!(next.0, Scope::Hidden(_)) {
                    hidden.insert(key, title.clone());
                }
                next
            })
            .collect();
        self.hidden = hidden;
        selection.set_order(order);
        true
    }

    /// Keep surviving track IDs in playback order after a rescan.
    fn refresh_tracks(&mut self, scope: Scope, old: &[(u128, SharedString)], new: &[(u128, SharedString)]) {
        let Some(selection) = &mut self.selection else { return };
        let key = |track: &(u128, SharedString)| track.0;
        if old.iter().map(key).eq(new.iter().map(key)) {
            return;
        }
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
        selection.commit();
        let remap = |row: Row| {
            if row.0 != scope {
                return Some(row);
            }
            positions.get(&key(old.get(row.1)?)).copied().flatten().map(|index| (scope, index))
        };
        let order = selection.rows().filter_map(remap).collect();
        selection.set_order(order);
        selection.prune_lists();
        if selection.count() == 0 {
            self.selection = None;
        }
        self.previous.clear();
        self.fade = None;
    }

    fn change(&mut self, mut selection: Option<Selection>, cx: &mut Context<AlbumGrid>) {
        if let Some(s) = &mut selection {
            s.prune_lists();
        }
        if self.selection == selection {
            return;
        }
        let clock = Clock::global(cx);
        if selection.is_none() {
            self.group_range = None;
            self.visible.clear();
            self.hidden.clear();
            self.albums = Vec::new();
            self.albums_changed = true;
        }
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

    #[cfg(test)]
    pub fn alpha(&self, scope: Scope, index: usize, now: Time) -> f32 {
        self.opacity(now, |s| s.includes(scope, index))
    }

    fn opacity(&self, now: Time, includes: impl Fn(&Selection) -> bool) -> f32 {
        let to = f32::from(self.selection.as_ref().is_some_and(&includes));
        self.fade.map_or(to, |fade| {
            let from: f32 = self.previous.iter().filter(|(s, _)| includes(s)).map(|(_, weight)| weight).sum();
            to + (from - to) * (1.0 - fade.value(now))
        })
    }

    fn group_rank(&self, key: AlbumKey, selection: &Selection) -> Option<usize> {
        let members = self.members.get(&key)?;
        let mut first = None;
        for (album, _) in members {
            let row = self.visible.get(album).copied().unwrap_or((Scope::Hidden(*album), 0));
            if !selection.whole(row) {
                return None;
            }
            let rank = selection.rank(row.0, row.1)?;
            first = Some(first.unwrap_or(rank).min(rank));
        }
        first
    }

    pub fn cover(&self, scope: Scope, index: usize, key: AlbumKey, side: f32, frame: &Frame) -> Option<Div> {
        let rank_of = |s: &Selection| {
            if self.groups && scope == Scope::Tiles { self.group_rank(key, s) } else { s.rank(scope, index) }
        };
        let alpha = self.opacity(frame.now, |s| rank_of(s).is_some());
        if alpha <= 0.0 {
            return None;
        }
        let palette = &frame.palette;
        let rank = self.selection.as_ref().and_then(rank_of);
        let old = self.previous.iter().rev().find_map(|(s, _)| rank_of(s));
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
    /// Set membership once per view, independently of live filtering.
    pub fn set_visual_groups(&mut self, members: GroupMembers) {
        self.visual.group_range = None;
        self.visual.members = members;
    }

    /// Group tiles expand to their albums when marked.
    pub fn set_group_tiles(&mut self, groups: bool) {
        self.visual.groups = groups;
    }

    /// Whether Open at the cursor reveals a group rather than an album.
    pub fn on_group_tile(&self) -> bool {
        self.visual.groups && self.model.focus() == GridFocus::Tiles
    }

    pub(super) fn navigating_visual(&self) -> bool {
        self.visual.selection.is_some() && self.visual_cursor().is_some()
    }

    fn visual_cursor(&self) -> Option<(Scope, usize)> {
        let model = &self.model;
        match model.focus() {
            GridFocus::Tiles if !model.albums.is_empty() => Some((Scope::Tiles, model.selected)),
            GridFocus::Strip => {
                let panel = model.open_panel()?;
                Some((Scope::Strip(panel.key), panel.group()?.selected))
            }
            GridFocus::Tracks => model.track_cursor().map(|(key, index)| (Scope::Tracks(key), index)),
            _ => None,
        }
    }

    fn album_row(&self, key: AlbumKey) -> Option<Row> {
        if self.visual.groups {
            let panel = self.model.open_panel()?;
            let at = panel.group()?.details.albums.iter().position(|a| a.key == key)?;
            Some((Scope::Strip(panel.key), at))
        } else {
            self.model.index_of(key).map(|at| (Scope::Tiles, at))
        }
    }

    fn sync_albums(&mut self, cx: &mut Context<Self>) {
        let group = self.model.open_panel().and_then(|p| p.group().map(|g| (p.key, g)));
        let scope = if self.visual.groups { group.map(|(key, _)| Scope::Strip(key)) } else { Some(Scope::Tiles) };
        if !self.visual.albums_changed && scope == self.visual.container {
            return;
        }
        let albums = match (self.visual.groups, group) {
            (false, _) => self.model.albums.iter().map(|a| (a.key, a.title.clone())).collect(),
            (true, Some((_, group))) => group.details.albums.iter().map(|a| (a.key, a.title.clone())).collect(),
            (true, None) => Vec::new(),
        };
        if self.visual.project(scope, albums) {
            cx.emit(VisualChanged);
        }
    }

    /// Finish an active range before a navigation command moves the cursor.
    pub fn commit_visual_range(&mut self, cx: &mut Context<Self>) {
        if self.visual.group_range.take().is_some() {
            cx.emit(VisualChanged);
        }
        if let Some(mut selection) = self.visual.selection.as_ref().filter(|s| s.range.is_some()).cloned() {
            selection.commit();
            self.visual.change(Some(selection), cx);
        }
    }

    /// Discard marks only for albums that disappeared from the library.
    pub fn retain_visual_albums(&mut self, present: impl Fn(AlbumKey) -> bool, cx: &mut Context<Self>) {
        let Some(mut selection) = self.visual.selection.clone() else { return };
        let order = selection
            .rows()
            .filter(|&(scope, i)| {
                let key = match scope {
                    Scope::Hidden(key) | Scope::Tracks(key) => key,
                    _ => self.visual.albums[i].0,
                };
                present(key)
            })
            .collect();
        selection.range = None;
        selection.set_order(order);
        self.visual.change((selection.count() > 0).then_some(selection), cx);
    }

    pub(super) fn sync_visual(&mut self, cx: &mut Context<Self>) {
        if self.visual.selection.is_none() {
            if self.visual.albums_changed || self.visual.groups {
                self.visual.previous.clear();
                self.visual.fade = None;
            }
            return;
        }
        self.sync_albums(cx);
        if let Some((span, base)) = self.visual.group_range.clone() {
            if let Some((Scope::Tiles, end)) = self.visual_cursor() {
                if end != span.end {
                    self.mark_groups(Span { end, ..span }, base, false, true, cx);
                }
            } else {
                self.commit_visual_range(cx);
            }
            return;
        }
        let Some(selection) = self.visual.selection.as_ref() else { return };
        let Some(span) = selection.range else { return };
        let mut next = selection.clone();
        if let Some((_, end)) = self.visual_cursor().filter(|(scope, _)| *scope == span.scope) {
            if span.end == end {
                return;
            }
            next.range = Some(Span { end, ..span });
        } else {
            next.commit();
        }
        self.visual.change(Some(next), cx);
    }

    /// The number of unique marked items, including an active range.
    pub fn visual_count(&self) -> Option<VisualCount> {
        let s = self.visual.selection.as_ref()?;
        let count = s.count();
        let mut track_count = s.marks.tracks;
        if s.range.is_some_and(|span| matches!(span.scope, Scope::Tracks(_))) {
            track_count += count - s.marks.order.len();
        }
        Some(VisualCount {
            extending: s.range.is_some() || self.visual.group_range.is_some(),
            tracks: count == track_count,
            count,
            track_count,
        })
    }

    fn marks_in(&self, scope: Scope) -> Option<Selection> {
        let mut next = self.visual.selection.clone().unwrap_or_else(|| Selection::new(scope));
        if next.scope != scope {
            next.commit();
            next.scope = scope;
        }
        if let Scope::Tracks(key) = scope {
            let body = self.model.open_panel()?.album_body().filter(|body| body.key == key)?;
            let album = self.album_row(key)?;
            next.lists.entry(key).or_insert_with(|| TrackList::new(album, &body.details));
        }
        Some(next)
    }

    fn mark_groups(
        &mut self,
        span: Span,
        mut base: Selection,
        toggle: bool,
        extending: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut rows = Vec::new();
        for index in span.indices() {
            let Some(tile) = self.model.albums.get(index) else { return false };
            let Some(members) = self.visual.members.get(&tile.key) else { return false };
            for (key, title) in members {
                rows.push(self.visual.visible.get(key).copied().unwrap_or_else(|| {
                    self.visual.hidden.insert(*key, title.clone());
                    (Scope::Hidden(*key), 0)
                }));
            }
        }
        if rows.is_empty() {
            return false;
        }
        self.visual.group_range = extending.then(|| (span, base.clone()));
        base.mark_group(&rows, toggle);
        self.visual.change((base.count() > 0).then_some(base), cx);
        cx.emit(VisualChanged);
        true
    }

    /// Toggle a single mark, or start/finish an additive range.
    pub fn toggle_visual(&mut self, range: bool, cx: &mut Context<Self>) -> bool {
        let Some((scope, at)) = self.visual_cursor() else { return false };
        self.sync_albums(cx);
        let Some(mut next) = self.marks_in(scope) else { return false };
        if scope == Scope::Tiles && self.visual.groups {
            if range && self.visual.group_range.is_some() {
                self.commit_visual_range(cx);
                return true;
            }
            return self.mark_groups(Span { scope, anchor: at, end: at }, next, !range, range, cx);
        }
        self.visual.group_range = None;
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

    /// Move one marked item to its final index, or unmark it with `None`.
    pub fn edit_visual_order(&mut self, at: usize, destination: Option<usize>, cx: &mut Context<Self>) {
        self.visual.group_range = None;
        if let Some(mut selection) = self.visual.selection.clone()
            && selection.edit_order(at, destination)
        {
            self.visual.change((selection.count() > 0).then_some(selection), cx);
        }
    }

    /// Leave Visual mode without moving the cursor.
    pub fn clear_visual(&mut self, cx: &mut Context<Self>) -> bool {
        let active = self.visual.selection.is_some();
        self.visual.change(None, cx);
        active
    }

    fn visual_row(&self, (scope, i): Row) -> Option<(AlbumKey, Option<usize>, &SharedString)> {
        match scope {
            Scope::Hidden(key) => Some((key, None, self.visual.hidden.get(&key)?)),
            Scope::Tiles => {
                let album = self.model.albums.get(i)?;
                Some((album.key, None, &album.title))
            }
            Scope::Strip(group) => {
                let panel = self.model.open_panel().filter(|p| p.key == group)?;
                let album = panel.group()?.details.albums.get(i)?;
                Some((album.key, None, &album.title))
            }
            Scope::Tracks(key) => {
                let list = self.visual.selection.as_ref()?.lists.get(&key)?;
                Some((key, Some(i), &list.tracks.get(i)?.1))
            }
        }
    }

    /// Chosen items in playback order. A missing track index means a whole album.
    pub fn visual_items(&self) -> Vec<(AlbumKey, Option<usize>)> {
        let Some(s) = &self.visual.selection else { return Vec::new() };
        s.rows().filter_map(|row| self.visual_row(row).map(|(key, track, _)| (key, track))).collect()
    }

    /// Marked items in the visible slice, with their display titles.
    pub fn visual_preview(&self, range: Range<usize>) -> Vec<(AlbumKey, Option<usize>, SharedString)> {
        let Some(s) = &self.visual.selection else { return Vec::new() };
        s.rows()
            .skip(range.start)
            .take(range.len())
            .filter_map(|row| self.visual_row(row).map(|(key, track, title)| (key, track, title.clone())))
            .collect()
    }

    /// Artwork already loaded for the grid.
    pub fn visual_cover(&self, key: AlbumKey) -> Option<Arc<RenderImage>> {
        self.model.covers.get(&key).map(|cover| cover.image.clone())
    }

    /// Closed albums whose selected tracks need remapping after a rescan.
    pub fn visual_track_albums(&self) -> Vec<AlbumKey> {
        let Some(s) = &self.visual.selection else { return Vec::new() };
        let open = self.model.open_panel().and_then(Panel::album_body).map(|body| body.key);
        s.lists.keys().copied().filter(|&key| Some(key) != open).collect()
    }

    pub(super) fn append_visual_tracks(&mut self, key: AlbumKey) {
        let Some(list) = self.visual.selection.as_mut().and_then(|s| s.lists.get_mut(&key)) else { return };
        let Some(body) = self.model.open_panel().and_then(Panel::album_body) else { return };
        let added = body.details.tracks.iter().skip(list.tracks.len());
        Arc::make_mut(&mut list.tracks).extend(added.map(|t| (t.id, t.title.clone())));
    }

    /// Refresh the saved IDs and labels of individually selected tracks.
    pub fn refresh_visual_tracks(&mut self, album: AlbumKey, details: Option<&AlbumDetails>, cx: &mut Context<Self>) {
        let Some(old) = self.visual.selection.as_ref().and_then(|s| s.lists.get(&album)) else { return };
        let new = details.map(|details| TrackList::new(old.album, details));
        if new.as_ref() == Some(old) {
            return;
        }
        let old = old.tracks.clone();
        let tracks = new.as_ref().map_or(&[][..], |list| &*list.tracks);
        self.visual.refresh_tracks(Scope::Tracks(album), &old, tracks);
        if let Some(list) = new
            && let Some(old) = self.visual.selection.as_mut().and_then(|s| s.lists.get_mut(&album))
        {
            *old = list;
        }
        cx.emit(VisualChanged);
        cx.notify();
    }

    pub(super) fn visual_track_alpha(&self, key: AlbumKey, track: usize, now: Time) -> f32 {
        if self.visual.selection.is_none() && self.visual.previous.is_empty() {
            return 0.0;
        }
        let album = self.album_row(key);
        self.visual.opacity(now, |s| s.includes(Scope::Tracks(key), track) || album.is_some_and(|row| s.whole(row)))
    }

    /// Menu actions apply to the selection only when the pointer is inside it.
    pub fn visual_contains(&self, target: GridMenuTarget) -> bool {
        let Some(s) = &self.visual.selection else { return false };
        match target {
            GridMenuTarget::Tile(key) if self.visual.groups => self.visual.group_rank(key, s).is_some(),
            GridMenuTarget::Tile(key) => self.model.index_of(key).is_some_and(|i| s.includes(Scope::Tiles, i)),
            GridMenuTarget::AlbumStrip(key) | GridMenuTarget::Album(key) => {
                self.album_row(key).is_some_and(|(scope, i)| s.includes(scope, i))
            }
            GridMenuTarget::Track { album, track } => {
                s.includes(Scope::Tracks(album), track) || self.album_row(album).is_some_and(|row| s.whole(row))
            }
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
        if !toggle_modifier(modifiers) && !range {
            if matches!(scope, Scope::Tracks(_)) || event.click_count() >= 2 {
                self.clear_visual(cx);
            }
            return false;
        }
        self.sync_albums(cx);
        let Some(mut next) = self.marks_in(scope) else { return false };
        self.visual.group_range = None;
        if scope == Scope::Tiles && self.visual.groups {
            let anchor = self.visual_cursor().filter(|(s, _)| range && *s == scope).map_or(index, |(_, i)| i);
            if !self.mark_groups(Span { scope, anchor, end: index }, next, !range, false, cx) {
                return false;
            }
        } else {
            if range {
                next.commit();
                let anchor =
                    self.visual_cursor().filter(|(current, _)| *current == scope).map(|(_, at)| at).unwrap_or(index);
                next.range = Some(Span { scope, anchor, end: index });
                next.commit();
            } else {
                next.toggle(index);
            }
            self.visual.change((next.count() > 0).then_some(next), cx);
        }
        // Keep the clicked row under the pointer. The keyboard scroll margin
        // would otherwise shift the next target after a click near an edge.
        let scroll = self.model.scroll;
        self.apply(cx, |model, clock| match scope {
            Scope::Hidden(_) => false,
            Scope::Tiles => model.focus_tile(index, clock, clock.now()),
            Scope::Strip(_) => model.select_in_group(index, clock, clock.now()),
            Scope::Tracks(_) => model.put_track_cursor(index, clock, clock.now()),
        });
        self.model.scroll = scroll;
        true
    }

    /// Jumps and pages stay within the current strip or list.
    pub fn visual_jump(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some((scope, cursor)) = self.visual_cursor() else {
            self.select(if delta < 0 { 0 } else { usize::MAX }, cx);
            return;
        };
        self.apply(cx, |model, clock| {
            let now = clock.now();
            match scope {
                Scope::Hidden(_) => false,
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
            Scope::Hidden(_) => (),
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
    fn only_a_marked_group_needs_its_albums_and_titles() {
        let loaded = Rc::new(Cell::new(0));
        let calls = loaded.clone();
        let sets = GroupMembers::new([AlbumKey(9), AlbumKey(4)].into_iter(), move |index| {
            assert_eq!(index, 1);
            calls.set(calls.get() + 1);
            vec![(AlbumKey(3), "Hidden".into())]
        });
        assert!(!sets.is_empty());
        assert_eq!(sets.index(AlbumKey(9)), Some(0));
        assert_eq!(sets.index(AlbumKey(4)), Some(1));
        assert!(sets.get(&AlbumKey(2)).is_none());
        assert_eq!(loaded.get(), 0);
        let grid = sets.clone();
        assert_eq!(grid.get(&AlbumKey(4)).unwrap()[0].0, AlbumKey(3));
        assert_eq!(sets.get(&AlbumKey(4)).unwrap()[0].1.as_ref(), "Hidden");
        assert_eq!(loaded.get(), 1);
    }

    #[test]
    fn group_badge_follows_the_earliest_pick_after_reordering() {
        let group = AlbumKey(10);
        let visual = Visual {
            members: GroupMembers::new(std::iter::once(group), |_| {
                vec![(AlbumKey(1), "A".into()), (AlbumKey(2), "B".into())]
            }),
            ..Visual::default()
        };
        let mut s = Selection::new(Scope::Tiles);
        s.set_order(vec![(Scope::Hidden(AlbumKey(1)), 0), (Scope::Hidden(AlbumKey(2)), 0)]);
        assert!(s.edit_order(1, Some(0)));
        assert_eq!(visual.group_rank(group, &s), Some(1));
        assert!(s.edit_order(0, None));
        assert_eq!(visual.group_rank(group, &s), None);
    }

    #[test]
    fn overlapping_groups_are_ordered_and_partial_picks_become_whole() {
        let a = (Scope::Hidden(AlbumKey(1)), 0);
        let b = (Scope::Hidden(AlbumKey(2)), 0);
        let c = (Scope::Hidden(AlbumKey(3)), 0);
        let mut s = Selection::new(Scope::Tiles);
        s.lists.insert(AlbumKey(1), TrackList { album: a, tracks: tracks(&[1, 2]).into() });
        s.set_order(vec![(Scope::Tracks(AlbumKey(1)), 1), b]);
        s.mark_group(&[a, b], true);
        assert_eq!(s.marks.order, [a, b]);
        s.mark_group(&[b, c, c], true);
        assert_eq!(s.marks.order, [a, b, c]);
        s.mark_group(&[a, b], true);
        assert_eq!(s.marks.order, [c]);
        s.mark_group(&[c, a], false);
        assert_eq!(s.marks.order, [c, a]);
    }

    #[test]
    fn editing_play_order_freezes_a_range_and_updates_ranks() {
        let mut s = Selection::new(Scope::Tiles);
        s.toggle(5);
        s.range = Some(Span { scope: Scope::Tiles, anchor: 3, end: 1 });
        assert!(!s.edit_order(0, Some(0)));
        assert!(s.range.is_some());
        assert!(s.edit_order(1, Some(0)));
        assert!(s.range.is_none());
        assert_eq!(s.indices().collect::<Vec<_>>(), [1, 5, 2, 3]);
        assert!(s.edit_order(1, None));
        assert_eq!(s.marks.rank((Scope::Tiles, 2)), Some(2));
        assert_eq!(s.marks.rank((Scope::Tiles, 5)), None);
        assert!(!s.edit_order(3, None));
        for _ in 0..3 {
            assert!(s.edit_order(0, None));
        }
        assert_eq!(s.count(), 0);
    }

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

    fn albums(ids: &[u64]) -> Vec<(AlbumKey, SharedString)> {
        ids.iter().map(|&id| (AlbumKey(id), format!("Album {id}").into())).collect()
    }

    fn tracks(ids: &[u128]) -> Vec<(u128, SharedString)> {
        ids.iter().map(|&id| (id, SharedString::default())).collect()
    }

    #[test]
    fn filters_and_groups_keep_hidden_picks_and_freeze_the_original_range() {
        let mut visual = Visual::default();
        let tiles = Scope::Tiles;
        visual.project(Some(tiles), albums(&[10, 20, 30, 40]));
        let mut s = Selection::new(tiles);
        s.toggle(3);
        s.range = Some(Span { scope: tiles, anchor: 2, end: 0 });
        visual.selection = Some(s);
        assert!(!visual.project(Some(tiles), albums(&[10, 20, 30, 40])));
        assert!(visual.project(Some(tiles), albums(&[40, 30, 15, 20])));
        let s = visual.selection.as_ref().unwrap();
        assert!(s.range.is_none());
        assert_eq!(s.rank(tiles, 0), Some(1));
        assert_eq!(s.rank(tiles, 1), Some(4));
        assert_eq!(s.rank(tiles, 2), None);
        assert_eq!(visual.hidden[&AlbumKey(10)].as_ref(), "Album 10");
        assert!(visual.project(None, Vec::new()));
        assert_eq!(visual.hidden.len(), 4);
        let group = Scope::Strip(AlbumKey(10));
        assert!(visual.project(Some(group), albums(&[50, 20])));
        let s = visual.selection.as_mut().unwrap();
        assert_eq!(s.rank(group, 1), Some(3));
        s.scope = group;
        s.toggle(0);
        assert!(visual.project(Some(tiles), albums(&[10, 20, 30, 40, 50])));
        assert_eq!(visual.selection.unwrap().indices().collect::<Vec<_>>(), [3, 0, 1, 2, 4]);
    }

    #[test]
    fn inserted_and_ambiguous_tracks_never_join_a_live_range_on_refresh() {
        let scope = Scope::Tracks(AlbumKey(3));
        let mut marks = Selection::new(scope);
        marks.toggle(3);
        marks.range = Some(Span { scope, anchor: 2, end: 0 });
        let mut visual = Visual { selection: Some(marks), ..Default::default() };
        visual.refresh_tracks(scope, &tracks(&[10, 20, 30, 40]), &tracks(&[40, 30, 15, 20, 10]));
        let selection = visual.selection.as_ref().unwrap();
        assert!(selection.range.is_none());
        assert_eq!(selection.indices().collect::<Vec<_>>(), [0, 4, 3, 1]);
        visual.refresh_tracks(scope, &tracks(&[40, 30, 15, 20, 10]), &tracks(&[20, 30, 20]));
        assert_eq!(visual.selection.as_ref().unwrap().indices().collect::<Vec<_>>(), [1]);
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
    fn excluding_one_track_expands_the_album_in_place_and_ranges_skip_partial_albums() {
        for root in [Scope::Tiles, Scope::Strip(AlbumKey(9))] {
            let mut s = Selection::new(root);
            s.toggle(2);
            s.toggle(0);
            let key = AlbumKey(12);
            let tracks = Scope::Tracks(key);
            s.scope = tracks;
            s.lists.insert(key, TrackList { album: (root, 2), tracks: self::tracks(&[0, 1, 2]).into() });
            s.range = Some(Span { scope: tracks, anchor: 0, end: 2 });
            assert_eq!(s.count(), 2);
            s.toggle(1);
            assert_eq!(s.rows().collect::<Vec<_>>(), [(tracks, 0), (tracks, 2), (root, 0)]);
            assert_eq!(s.rank(root, 2), Some(1));
            assert!(!s.whole((root, 2)));
            assert!(!s.includes(tracks, 1));
            s.scope = root;
            s.range = Some(Span { scope: root, anchor: 3, end: 0 });
            assert_eq!(s.count(), 5);
            assert!(!s.whole((root, 2)));
            assert_eq!(s.rank(root, 3), Some(5));
            assert_eq!(s.rows().collect::<Vec<_>>(), [(tracks, 0), (tracks, 2), (root, 0), (root, 1), (root, 3)]);
            s.toggle(2);
            assert_eq!(s.rows().collect::<Vec<_>>(), [(root, 2), (root, 0), (root, 1), (root, 3)]);
            s.prune_lists();
            assert!(s.lists.is_empty());
        }
    }

    #[test]
    fn excluding_a_track_in_another_view_keeps_the_rest_in_place() {
        let mut visual = Visual::default();
        visual.project(Some(Scope::Tiles), albums(&[1, 2]));
        let mut s = Selection::new(Scope::Tiles);
        s.toggle(1);
        s.toggle(0);
        visual.selection = Some(s);
        let group = Scope::Strip(AlbumKey(9));
        visual.project(Some(group), albums(&[2]));
        let s = visual.selection.as_mut().unwrap();
        let key = AlbumKey(2);
        let scope = Scope::Tracks(key);
        assert!(s.whole((group, 0)));
        s.scope = scope;
        s.lists.insert(key, TrackList { album: (group, 0), tracks: tracks(&[10, 11, 12]).into() });
        s.toggle(1);
        visual.project(None, Vec::new());
        visual.project(Some(Scope::Tiles), albums(&[1, 2]));
        let s = visual.selection.unwrap();
        assert_eq!(s.rows().collect::<Vec<_>>(), [(scope, 0), (scope, 2), (Scope::Tiles, 0)]);
        assert_eq!(s.rank(Scope::Tiles, 1), Some(1));
        assert!(!s.whole((Scope::Tiles, 1)));
    }

    #[test]
    fn mixed_picks_keep_their_order_across_track_and_album_refreshes() {
        let root = Scope::Strip(AlbumKey(8));
        let a = Scope::Tracks(AlbumKey(1));
        let b = Scope::Tracks(AlbumKey(2));
        let mut s = Selection::new(a);
        for i in 0..2 {
            s.lists.insert(AlbumKey(i + 1), TrackList { album: (root, i as usize), tracks: tracks(&[0, 1, 2]).into() });
        }
        s.toggle(1);
        s.scope = root;
        s.toggle(2);
        s.scope = b;
        s.toggle(2);
        s.scope = a;
        s.range = Some(Span { scope: a, anchor: 1, end: 0 });
        assert_eq!(s.count(), 4);
        assert_eq!(s.rank(root, 1), Some(3));
        assert_eq!(s.rows().collect::<Vec<_>>(), [(a, 1), (root, 2), (b, 2), (a, 0)]);
        let mut visual = Visual::default();
        visual.project(Some(root), albums(&[1, 2, 3]));
        visual.selection = Some(s);
        visual.refresh_tracks(a, &tracks(&[0, 1, 2]), &tracks(&[1, 2, 0]));
        assert!(visual.project(Some(root), albums(&[2, 3, 1])));
        let s = visual.selection.as_ref().unwrap();
        assert_eq!(s.rows().collect::<Vec<_>>(), [(a, 0), (root, 1), (b, 2), (a, 2)]);
        assert_eq!(s.rank(root, 2), Some(1));
        assert!(visual.project(Some(root), albums(&[2, 3])));
        let s = visual.selection.as_ref().unwrap();
        assert_eq!(s.rank(root, 0), Some(3));
        assert!(visual.project(Some(Scope::Tiles), albums(&[3, 1, 2])));
        let s = visual.selection.as_ref().unwrap();
        assert_eq!(s.rank(Scope::Tiles, 1), Some(1));
        assert_eq!(s.rank(Scope::Tiles, 2), Some(3));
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
