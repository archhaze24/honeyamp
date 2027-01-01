//! Filter one list without changing its playback order or the provider's page cursors.
//! The live, unfiltered location stays just below the results in navigation history.
use super::*;

pub(super) type Prefetch = (Request, async_channel::Receiver<Result<Reply, String>>);

// A query can filter tracks in a panel or playlist titles in the grid.
// The two positions have different row numbers, especially after paging.
#[derive(Clone)]
pub(super) struct SavedFilter {
    pub panel: bool,
    pub row: usize,
    query: String,
    selection: Box<position::Position>,
}

impl SavedFilter {
    fn can_restore(&self, original: &Location) -> bool {
        self.panel == original.native.panel.is_some()
    }
}

#[derive(Default)]
pub(super) struct Matches {
    pub query: String,
    rows: Vec<usize>,
    panel: bool,
    scanned: usize,
    folded: Vec<String>,
    failed: Option<PageFailure>,
    playlist_changed: bool,
    scanning: std::sync::Weak<()>,
}

impl Matches {
    // The scan belongs to the list. Editing only changes which loaded rows match.
    fn edited(query: String, previous: Option<&mut Self>) -> Self {
        let Some(previous) = previous else { return Self { query, ..Default::default() } };
        Self {
            query,
            failed: previous.failed,
            playlist_changed: previous.playlist_changed,
            scanning: previous.scanning.clone(),
            folded: std::mem::take(&mut previous.folded),
            ..Default::default()
        }
    }

    fn can_scan(&self) -> bool {
        self.failed.is_none() && self.scanning.upgrade().is_none()
    }

    fn playlist_changed(&mut self) -> bool {
        // A write to another playlist can also retire this account's scan.
        // Keep one reader and let its current page finish before retrying.
        self.playlist_changed = self.scanning.upgrade().is_some();
        self.failed == Some(PageFailure::SourceChanged)
    }

    fn retry_retired_page(&mut self, result: &Result<Reply, String>) -> bool {
        let changed = std::mem::take(&mut self.playlist_changed);
        if matches!(result, Err(e) if e == api::SOURCE_CHANGED) {
            if changed {
                return true;
            }
            self.failed = Some(PageFailure::SourceChanged);
        }
        false
    }

    // Keep Enter available for any matches that arrived before the failure.
    pub(super) fn retry_on_activate(&self) -> bool {
        self.failed.is_some() && self.rows.is_empty()
    }

    fn page<'a>(&self, original: &'a Location) -> Option<&'a Page> {
        if self.panel { Some(&original.native.panel.as_ref()?.1) } else { Some(&original.page) }
    }

    fn next(&self, original: &Location) -> Option<Request> {
        if self.panel { original.more_tracks() } else { original.next() }
    }

    // The local list can change its last action even when the query hides it.
    pub(super) fn invalidate_last_row(&mut self) {
        self.folded.truncate(self.scanned.saturating_sub(1));
    }

    pub(super) fn rebuild(&mut self, page: &Page) -> Vec<Item> {
        *self = Self { query: std::mem::take(&mut self.query), ..Default::default() };
        let mut results = Vec::new();
        self.extend(page, &mut results);
        results
    }

    fn extend(&mut self, page: &Page, output: &mut Vec<Item>) {
        let readings = honeyamp_search::list_readings(&self.query);
        let words: Vec<Vec<_>> = readings.iter().map(|text| text.split_whitespace().collect()).collect();
        for (index, item) in page.items.iter().enumerate().skip(self.scanned) {
            if index == self.folded.len() {
                let mut text = honeyamp_search::fold(&item.title);
                if let Some(subtitle) = &item.subtitle {
                    text.push(' ');
                    text.push_str(&honeyamp_search::fold(subtitle));
                }
                self.folded.push(text);
            }
            if words.iter().any(|reading| reading.iter().all(|word| self.folded[index].contains(word))) {
                self.rows.push(index);
                output.push(item.clone());
            }
        }
        self.scanned = page.items.len();
    }
}

impl Location {
    // Filtering reuses the page revision. Track the original occurrence as well.
    pub(super) fn row_key(&self, index: usize) -> (u64, Option<usize>) {
        (self.native.revision, self.native.filter.as_ref().and_then(|hit| hit.rows.get(index).copied()))
    }
}

impl Browser {
    pub(super) fn take_filter_prefetch(&mut self) -> Option<Prefetch> {
        if self.pending.is_some() {
            return None;
        }
        let loc = self.current.as_ref()?;
        let next = if loc.native.panel.is_some() { loc.more_tracks() } else { loc.next() }?;
        self.prefetch_page.take().filter(|(req, _)| *req == next)
    }

    pub(super) fn matches(&self) -> Option<&Matches> {
        self.current.as_ref()?.native.filter.as_deref()
    }

    pub(super) fn saved_filter(&self, cx: &App) -> Option<SavedFilter> {
        let loc = self.current.as_ref()?;
        let hit = self.matches()?;
        let mut selection = position::Position::capture(loc, cx);
        if let Request::Browse { tab, .. } = &loc.request {
            selection.tab.clone_from(tab);
        }
        Some(SavedFilter {
            panel: hit.panel,
            row: hit.rows.get(loc.cursor).copied().unwrap_or_default(),
            query: hit.query.clone(),
            selection: Box::new(selection),
        })
    }

    // A scan can still be fetching later pages. Only a result already on screen
    // and backed by the same occurrence in the original list can play.
    pub(in crate::main_window) fn filter_match(&self, input: &str) -> Option<&Item> {
        let query = input.trim();
        if query.is_empty() || self.catalog_search || !self.searchable_list() || self.blocks_input() {
            return None;
        }
        let loc = self.current.as_ref()?;
        let original = self.history.last()?;
        let hit = self.matches()?;
        if hit.query != query
            || loc.request != original.request
            || loc.native.revision != original.native.revision
            || self.waiting_for_destination()
        {
            return None;
        }
        let item = loc.page.items.get(loc.cursor)?;
        let row = hit.page(original)?.items.get(*hit.rows.get(loc.cursor)?)?;
        (row.kind == item.kind && row.id == item.id).then_some(item)
    }

    pub(in crate::main_window) fn searchable_list(&self) -> bool {
        if !self.active || self.preview.is_some() {
            return false;
        }
        let Some(loc) = &self.current else { return false };
        if loc.native.filter.is_some() || loc.native.panel.is_some() {
            return true;
        }
        // Mixed landing pages and catalog results keep their own search and categories.
        loc.page.form.is_none()
            && (loc.page.sections.is_empty() || loc.grouped_playlists())
            && !loc.page.items.is_empty()
            && (matches!(&loc.request, Request::Browse {tab, ..} if self.descriptor.as_ref().and_then(|d| d.roles.get("home")) != Some(tab))
                || matches!(loc.request, Request::Detail { .. }))
    }

    pub(super) fn scan_failed(&self) -> bool {
        self.matches().is_some_and(|hit| hit.failed.is_some())
    }

    pub(super) fn scanning(&self) -> bool {
        self.matches()
            .is_some_and(|hit| hit.failed.is_none() && self.history.last().and_then(|loc| hit.next(loc)).is_some())
    }

    pub(super) fn scan_status(&self) -> Option<String> {
        let hit = self.matches()?;
        let original = self.history.last()?;
        let matches = honeyamp_i18n::format("app-matches", &[("count", hit.rows.len().into())]);
        if hit.failed.is_some() || hit.next(original).is_none() {
            return Some(matches);
        }
        let total = hit.page(original)?.queue_ids.len();
        let progress = if total > 0 { format!("{}/{total}", hit.scanned) } else { hit.scanned.to_string() };
        Some(format!("{matches} · {progress}…"))
    }
}

impl MainWindow {
    pub(super) fn restore_filter(&mut self, saved: SavedFilter, window: &mut Window, cx: &mut Context<Self>) {
        let same_query = self.filter.read(cx).text().trim() == saved.query;
        if same_query && self.source.current.as_ref().is_none_or(|loc| !saved.can_restore(loc)) {
            // Removing the last track closed the panel. Keep its cover selected
            // instead of applying the track title to the playlist grid.
            self.filter.update(cx, |input, cx| input.set_text("", window, cx));
            return;
        }
        if self.filter_source_list(window, cx) && same_query && self.source.matches().is_some() {
            self.source.position = Some(*saved.selection);
            if let Some(next) = self.source.restore_position(cx) {
                self.fetch_source(next, cx);
            }
        }
    }

    pub(in crate::main_window) fn step_source_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(loc) = self.source.current.as_mut().filter(|l| l.native.filter.is_some()) else { return };
        let count = loc.page.items.len();
        if count == 0 {
            return;
        }
        let next = if forward { (loc.cursor + 1) % count } else { (loc.cursor + count - 1) % count };
        loc.select_item(next, cx);
        loc.reveal_selection(cx);
        self.center.update(cx, |_, cx| cx.notify());
    }

    pub(super) fn restore_list(&mut self, cx: &mut Context<Self>) {
        if self.source.matches().is_some() {
            self.source.current = self.source.history.pop();
            self.source.artwork.invalidate_rows();
            self.center.update(cx, |_, cx| cx.notify());
        }
    }

    pub(in crate::main_window) fn set_source_scope(
        &mut self,
        catalog: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.source.catalog_search = catalog;
        if catalog {
            self.restore_list(cx);
        } else {
            self.filter_source_list(window, cx);
        }
        self.center.update(cx, |_, cx| cx.notify());
    }

    pub(in crate::main_window) fn filter_source_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.source.catalog_search || !self.source.searchable_list() {
            return false;
        }
        self.source.cancel_catalog();
        let query = self.filter.read(cx).text().trim().to_owned();
        if query.is_empty() {
            self.restore_list(cx);
            self.source.refresh_history();
            self.reload_changed_tab(cx);
            return true;
        }
        if self.source.matches().is_some_and(|m| m.query == query) {
            self.continue_filter(cx);
            return true;
        }
        let previous = self.source.current.as_mut().and_then(|loc| loc.native.filter.as_deref_mut());
        let mut hit = Matches::edited(query, previous);
        self.restore_list(cx);
        let mut prefetch = None;
        if hit.scanning.upgrade().is_none() {
            prefetch = self.source.take_filter_prefetch();
            self.source.cancel_requests();
            self.source.position = None;
        }
        let Some(original) = self.source.current.take() else { return false };
        hit.panel = original.native.panel.is_some();
        let page = hit.page(&original).expect("current list");
        let mut results = Page {
            items: Vec::new(),
            next_cursor: None,
            layout: page.layout,
            sections: Vec::new(),
            components: None,
            heading: None,
            subject: None,
            recent_title: None,
            links: Vec::new(),
            categories: Vec::new(),
            selected_category: None,
            action_labels: page.action_labels.clone(),
            liked_collection: false,
            track_columns: page.track_columns,
            prefetch_albums: false,
            queue_ids: Vec::new(),
            playlist_add_for_queue_ids: false,
            form: None,
        };
        hit.extend(page, &mut results.items);
        let mut native = native::View::default();
        native.revision = original.native.revision;
        native.track_rows = original.native.track_rows && !hit.panel;
        native.filter = Some(Box::new(hit));
        let mut loc = Location { request: original.request.clone(), page: results, cursor: 0, native };
        loc.sync_grids(&self.grid, window, cx);
        self.source.push_history(original);
        self.source.current = Some(loc);
        self.source.artwork.invalidate_rows();
        self.center.update(cx, |_, cx| cx.notify());
        self.scan_filter(prefetch, cx);
        true
    }

    pub(super) fn refresh_filter_scan(&mut self, cx: &mut Context<Self>) {
        let Some(loc) = self.source.current.as_mut() else { return };
        if Browser::page_read(&loc.request) && loc.native.filter.as_deref_mut().is_some_and(Matches::playlist_changed) {
            self.retry_filter(cx);
        }
    }

    pub(super) fn retry_filter(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = self.source.current.as_mut().and_then(|loc| loc.native.filter.as_mut()) else { return };
        if hit.failed.take().is_some() {
            hit.playlist_changed = false;
            self.continue_filter(cx);
            self.center.update(cx, |_, cx| cx.notify());
        }
    }

    // One sequential scan per list. Editing the query reuses all pages and the in-flight request.
    pub(super) fn continue_filter(&mut self, cx: &mut Context<Self>) {
        self.scan_filter(None, cx);
    }

    fn scan_filter(&mut self, mut prefetch: Option<Prefetch>, cx: &mut Context<Self>) {
        let Some(id) = self.source.selected.clone() else { return };
        let Some(original) = self.source.history.last() else { return };
        let Some(hit) = self.source.current.as_mut().and_then(|loc| loc.native.filter.as_mut()) else { return };
        if !hit.can_scan() || hit.next(original).is_none() {
            return;
        }
        let token = Arc::new(());
        hit.scanning = Arc::downgrade(&token);
        let cached = hit
            .next(original)
            .filter(|req| matches!(req, Request::Browse { .. }))
            .map(|req| api::cached_list(id.clone(), req, &original.page, cx));
        let Some(handle) = app::main_window(cx) else { return };
        cx.spawn(async move |this, cx| {
            let mut start = 0;
            let mut save = None;
            if let Some(read) = cached {
                let (pages, writer) = cx.background_spawn(async move { read() }).await;
                save = writer;
                if !pages.is_empty() {
                    let more = handle.update(cx, |main, window, cx| {
                        let s = &mut main.source;
                        if !s.active || s.selected.as_ref() != Some(&id) {
                            return None;
                        }
                        let original = s.history.last_mut()?;
                        let loc = s.current.as_mut()?;
                        let hit = loc.native.filter.as_mut()?;
                        if !Arc::ptr_eq(&hit.scanning.upgrade()?, &token) {
                            return None;
                        }
                        for (req, page) in pages {
                            if hit.next(original).as_ref() != Some(&req) {
                                break;
                            }
                            original.append(*page);
                            start += 1;
                        }
                        let more = hit.next(original).is_some();
                        if !more && let Some(write) = save.take() {
                            let page = original.page.clone();
                            cx.background_spawn(async move { write(page) }).detach();
                        }
                        if start == 128 && more {
                            hit.failed = Some(PageFailure::Retry);
                        }
                        if start > 0 {
                            original.sync_grids(&main.grid, window, cx);
                            let first = loc.page.items.len();
                            hit.extend(&original.page, &mut loc.page.items);
                            loc.native.track_rows = original.native.track_rows;
                            loc.fade_appended_rows(first, Clock::global(cx));
                            loc.sync_grids(&main.grid, window, cx);
                            main.center.update(cx, |_, cx| cx.notify());
                        }
                        Some(more)
                    });
                    if !matches!(more, Ok(Some(true))) {
                        return;
                    }
                }
            }
            for turn in start..128 {
                let wait = if turn == 0 { 350 } else { 200 };
                cx.background_executor().timer(std::time::Duration::from_millis(wait)).await;
                let Ok(Some((req, job))) = this.update(cx, |main, cx| {
                    let s = &main.source;
                    let hit = s.matches()?;
                    if !s.active || s.selected.as_ref() != Some(&id) || !Arc::ptr_eq(&hit.scanning.upgrade()?, &token) {
                        return None;
                    }
                    let req = hit.next(s.history.last()?)?;
                    if let Some((_, receive)) = prefetch.take().filter(|(sent, _)| *sent == req) {
                        return Some((
                            req,
                            cx.background_spawn(
                                async move { receive.recv().await.map_err(|error| error.to_string())? },
                            ),
                        ));
                    }
                    let job = api::source_job(id.clone(), req.clone(), None, cx);
                    Some((req, cx.background_spawn(async move { job() })))
                }) else {
                    break;
                };
                let result = job.await;
                let more = handle.update(cx, |main, window, cx| {
                    let s = &mut main.source;
                    if !s.active || s.selected.as_ref() != Some(&id) {
                        return None;
                    }
                    let original = s.history.last_mut()?;
                    let loc = s.current.as_mut()?;
                    let hit = loc.native.filter.as_mut()?;
                    if !Arc::ptr_eq(&hit.scanning.upgrade()?, &token) || hit.next(original).as_ref() != Some(&req) {
                        return None;
                    }
                    if hit.retry_retired_page(&result) && turn < 127 {
                        return Some(true);
                    }
                    let Ok(Reply::Page(page)) = result else {
                        hit.failed.get_or_insert(PageFailure::Retry);
                        main.center.update(cx, |_, cx| cx.notify());
                        return None;
                    };
                    if hit.panel {
                        let Request::Detail { id, cursor: Some(cursor) } = req else { return None };
                        if !original.append_panel(&id, &cursor, *page, cx) {
                            hit.failed = Some(PageFailure::Retry);
                            main.center.update(cx, |_, cx| cx.notify());
                            return None;
                        }
                    } else {
                        original.append(*page);
                        original.sync_grids(&main.grid, window, cx);
                    }
                    let page = hit.page(original)?;
                    let first = loc.page.items.len();
                    hit.extend(page, &mut loc.page.items);
                    let more = hit.next(original).is_some();
                    if !more && let Some(write) = save.take() {
                        let page = original.page.clone();
                        cx.background_spawn(async move { write(page) }).detach();
                    }
                    if turn == 127 && more {
                        hit.failed = Some(PageFailure::Retry);
                    }
                    loc.native.track_rows = original.native.track_rows && !hit.panel;
                    loc.fade_appended_rows(first, Clock::global(cx));
                    loc.sync_grids(&main.grid, window, cx);
                    main.center.update(cx, |_, cx| cx.notify());
                    Some(more)
                });
                if !matches!(more, Ok(Some(true))) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn play_filtered(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(hit) = self.source.matches() else { return false };
        let Some(&original) = hit.rows.get(index) else { return false };
        let panel = hit.panel;
        self.restore_list(cx);
        self.filter.update(cx, |input, cx| input.set_text("", window, cx));
        self.focus_grid(window, cx);
        let Some(loc) = &mut self.source.current else { return true };
        if panel {
            if let Some(grid) = &loc.native.grid {
                grid.update(cx, |g, cx| g.put_track_cursor(original, cx));
            }
            self.play_source_row(original, Command::Activate, cx);
        } else {
            loc.select_item(original, cx);
            let y = (loc.row(original) as f32 + 0.5) * artwork::ROW_HEIGHT;
            let height = f32::from(loc.native.scroll.bounds().size.height);
            loc.native.glide.set(None);
            loc.native.restore_offset.set(Some((y - height * 0.5).max(0.)));
            self.source_pick(original, window, cx);
        }
        true
    }
}

fn list_name(source: &Browser) -> Option<&str> {
    let loc = if source.matches().is_some() { source.history.last()? } else { source.current.as_ref()? };
    if let Some((key, _)) = &loc.native.panel {
        return Some(&loc.page.items.get(key.0 as usize)?.title);
    }
    if let Some(heading) = &loc.page.heading {
        return Some(&heading.title);
    }
    Some(&source.descriptor.as_ref()?.tabs.get(source.tab)?.title)
}

fn scope_motion(id: &'static str, initial: f32, target: f32, window: &mut Window, cx: &mut App) -> f32 {
    let state = window.use_keyed_state(id, cx, |_, _| Tween::fixed(initial));
    state.update(cx, |motion, cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        if motion.target() != target {
            *motion = clock.tween_at(now, motion.value(now), target, Motion::REORDER);
        }
        if !motion.done(now) {
            honeyamp_ui::debug::animate(window, cx, "search scope");
        }
        motion.value(now)
    })
}

fn pill_bounds(list: Bounds<Pixels>, catalog: Bounds<Pixels>, amount: f32) -> Bounds<Pixels> {
    let mut bounds = list;
    bounds.origin.x += (catalog.origin.x - list.origin.x) * amount;
    bounds.size.width += (catalog.size.width - list.size.width) * amount;
    bounds
}

// Changing scope or retrying a scan can replace the action, its key hint and
// the count together. Keep the two buttons still while the highlight travels.
struct ScopeRoom {
    group: f32,
    spare: f32,
}

impl ScopeRoom {
    fn new(width: f32, action: f32, count: f32) -> Self {
        // Outer padding, two gaps and the action's horizontal padding.
        let room = (width - 16. - 16. - (action + 26.) - count).max(0.);
        Self { group: room, spare: 0. }
    }

    fn fit_group(&mut self, labels: f32, switch: bool, icons: bool) {
        let padding = if icons { 34. } else { 16. };
        let buttons = if switch { 2. } else { 1. };
        let wanted = labels + 6. + buttons * padding;
        self.spare = (self.group - wanted).max(0.);
        self.group = self.group.min(wanted);
    }

    fn reserve(&mut self, width: f32) -> bool {
        if width > self.spare {
            return false;
        }
        self.spare -= width;
        true
    }

    fn shortcut(&self, hint: Option<SharedString>, window: &Window, cx: &App) -> Option<SharedString> {
        hint.filter(|key| {
            let width = honeyamp_ui::controls::label_width(key, FontWeight::NORMAL, 11., window, cx);
            6. + (width + 10.).max(20.) <= self.spare
        })
    }
}

pub(super) fn scope_bar(
    owner: &Entity<MainWindow>,
    main: &MainWindow,
    frame: &Frame,
    window: &mut Window,
    cx: &mut App,
) -> Option<Div> {
    let source = &main.source;
    let editing = main.filter.read(cx).focus_handle(cx).is_focused(window);
    let retry_context = source.scan_failed().then(|| main.key_context(window, cx));
    let visible = editing || source.matches().is_some();
    let reveal = scope_motion("scope-reveal", 0., f32::from(visible), window, cx);
    if !visible && reveal == 0. {
        return None;
    }
    let p = frame.palette;
    let measure = |text| honeyamp_ui::controls::label_width(&text, FontWeight::NORMAL, text::SMALL.size, window, cx);
    let action = measure(tr("playlist-retry").into()).max(measure(tr("ui-search").into()));
    let count = measure(honeyamp_i18n::format("app-matches", &[("count", 99_999.into())]).into());
    let mut room = ScopeRoom::new(main.shell.read(cx).center_width(), action, count);
    let tab = measure("Tab".into()) + 10. + 8.;
    let can_switch = source.descriptor.as_ref().is_some_and(|d| d.search);
    let list_title = list_name(source).unwrap_or(tr("source-filter-list"));
    let catalog_title = tr("source-search-all");
    let compact = can_switch && room.group < 74. + 80. + measure(catalog_title.into());
    let (list, catalog) = if compact { (tr("source-list"), tr("source-catalog")) } else { (list_title, catalog_title) };
    let labels = measure(list.to_owned().into()).min(180.) + if can_switch { measure(catalog.into()) } else { 0. };
    let icons = !compact || room.group >= labels + 74.;
    room.fit_group(labels, can_switch, icons);
    let mut bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_2()
        .text_size(px(text::SMALL.size))
        .text_color(p.text_2)
        // Let the click move focus. On press the grid would take it and
        // remove the key hints before the pointer is released.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default());
    let target = f32::from(can_switch && source.catalog_search);
    let slide = scope_motion("scope-slide", target, target, window, cx);
    // Measure both labels in this layout pass. They can differ in width and truncate independently.
    let pill = std::rc::Rc::new(std::cell::Cell::<Option<Bounds<Pixels>>>::new(None));
    let paint = pill.clone();
    let mut group = div()
        .max_w(px(room.group))
        .relative()
        .flex()
        .min_w_0()
        .items_center()
        .rounded_full()
        .bg(p.white(0.065))
        .p(px(3.))
        .child(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    if let Some(bounds) = paint.get() {
                        window.paint_quad(fill(bounds, p.accent).corner_radii(bounds.size.height * 0.5));
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .on_children_prepainted(move |children, _, _| {
            if let [_, list, rest @ ..] = children.as_slice() {
                pill.set(Some(pill_bounds(*list, *rest.first().unwrap_or(list), slide)));
            }
        });
    for (catalog, label, title) in [(false, list, list_title), (true, catalog, catalog_title)] {
        if catalog && !can_switch {
            continue;
        }
        let main = owner.clone();
        let id = if catalog { "catalog-search" } else { "list-filter" };
        let amount = if catalog { slide } else { 1. - slide };
        let color = honeyamp_ui::tint::mix(p.text_2, p.ink, amount);
        let (button, hover) = hover_surface(id, window, cx, |_, _, _| {});
        let full = SharedString::from(title.to_owned());
        let button = button
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .cursor_pointer()
            .rounded_full()
            .px_2()
            .py_1()
            .text_color(color)
            .when(compact || !catalog, |button| {
                button.tooltip(move |_, cx| honeyamp_ui::controls::Tooltip::view(full.clone(), cx))
            })
            .opacity(1. - 0.14 * hover)
            .on_click(move |_, w, cx| {
                main.update(cx, |main, cx| {
                    main.set_source_scope(catalog, w, cx);
                    w.focus(&main.filter.read(cx).focus_handle(cx), cx);
                })
            })
            .when(icons, |button| button.child(icon(if catalog { Icon::Search } else { Icon::List }, 14., color)))
            .when(catalog, |button| button.flex_none())
            .child(div().min_w_0().max_w(px(180.)).truncate().child(label.to_owned()));
        group = group.child(button);
    }
    bar = bar.child(group);
    if editing
        && can_switch
        && app::state(cx).config.keymap.allows_fallback(
            honeyamp_core::keymap::Context::Filter,
            honeyamp_core::keys::KeyStroke::plain(honeyamp_core::keys::Key::Tab),
        )
        && room.reserve(tab)
    {
        bar = bar.child(div().flex_none().rounded(px(4.)).border_1().border_color(p.line).px_1().child("Tab"));
    }
    if source.catalog_search && editing {
        let main = owner.clone();
        let hint = super::super::mouse::shortcut_hint(
            cx,
            honeyamp_core::keymap::Context::Filter,
            &Command::Focus(honeyamp_core::command::Area::Grid),
        );
        bar = bar.child(
            honeyamp_ui::controls::Button::new("submit-catalog", tr("ui-search"))
                .shortcut(room.shortcut(hint, window, cx))
                .on_click(move |_, w, cx| main.update(cx, |main, cx| main.submit_filter(w, cx))),
        );
    }
    let retry = scope_motion("scope-retry", 0., f32::from(retry_context.is_some()), window, cx);
    if let Some(context) = retry_context
        && let Some(hit) = source.matches()
    {
        use super::super::mouse::shortcut_hint;
        use honeyamp_core::keymap::Context as Keys;
        let main = owner.clone();
        let scan = hit.scanning.clone();
        let hint = match context {
            Keys::Filter => shortcut_hint(cx, context, &Command::Focus(honeyamp_core::command::Area::Grid)),
            Keys::Grid if hit.retry_on_activate() => {
                shortcut_hint(cx, context, &Command::Open).or_else(|| shortcut_hint(cx, context, &Command::Activate))
            }
            _ => None,
        };
        bar = bar.child(
            div().flex_none().opacity(0.65 + 0.35 * retry).child(
                honeyamp_ui::controls::Button::new("retry-list", tr("playlist-retry"))
                    .shortcut(room.shortcut(hint, window, cx))
                    .on_click(move |_, w, cx| {
                        main.update(cx, |main, cx| {
                            if main.source.matches().is_some_and(|hit| hit.scanning.ptr_eq(&scan)) {
                                main.retry_filter(cx);
                                main.focus_grid(w, cx);
                            }
                        })
                    }),
            ),
        );
    }
    let status = source.scan_status();
    let shown = scope_motion("scope-status", 0., f32::from(status.is_some()), window, cx);
    let bar = bar.when_some(status, |bar, status| {
        bar.child(div().flex_1().min_w_0().truncate().text_right().opacity(shown).child(status))
    });
    let height = window.rem_size() * 3.25;
    Some(
        div()
            .relative()
            .flex_none()
            .h(height * reveal)
            .overflow_hidden()
            .child(bar.absolute().bottom_0().w_full().h(height)),
    )
}

#[cfg(test)]
mod tests {
    use super::{Matches, Page};
    use serde_json::json;

    #[test]
    fn a_track_query_cannot_hide_the_cover_when_the_last_track_is_removed() {
        let mut grid = super::Location {
            request: super::Request::Browse { tab: "lists".into(), cursor: None },
            page: serde_json::from_value(json!({"items":[
                {"id":"mix","kind":"playlist","title":"Morning","open":true}
            ]}))
            .unwrap(),
            cursor: 0,
            native: Default::default(),
        };
        let tracks = super::SavedFilter { query: "Rain".into(), panel: true, row: 0, selection: Box::default() };
        let titles = super::SavedFilter { query: "Morning".into(), panel: false, ..tracks.clone() };
        let page: Page = serde_json::from_value(json!({"items":[
            {"id":"a","kind":"track","title":"Rain"}
        ]}))
        .unwrap();
        grid.native.panel = Some((super::AlbumKey(0), page));
        assert!(tracks.can_restore(&grid));
        assert!(!titles.can_restore(&grid));
        grid.native.panel = None;
        assert!(!tracks.can_restore(&grid));
        assert!(titles.can_restore(&grid));
    }

    #[test]
    fn scope_hints_only_spend_space_left_by_the_labels_retry_and_count() {
        for width in [420., 480., 560., 648., 900.] {
            for (action, count) in [(55., 93.), (109., 105.)] {
                let mut room = super::ScopeRoom::new(width, action, count);
                let full = room.group >= 235.;
                let labels = if full { 260. } else { 82. };
                let icons = room.group >= labels + 74. || full;
                room.fit_group(labels, true, icons);
                let before = room.group;
                let tab = if room.reserve(40.) { 40. } else { 0. };
                let enter = if room.reserve(46.) { 46. } else { 0. };
                assert_eq!(before, room.group);
                assert!(room.group + tab + enter + action + count + 58. <= width);
                assert!(room.group >= 120.);
                if width >= 800. {
                    assert_eq!((tab, enter), (40., 46.));
                }
            }
        }
    }

    #[test]
    fn scope_highlight_tracks_both_edges_of_unequal_buttons() {
        use gpui::{Bounds, point, px, size};
        let button = |x, width| Bounds::new(point(px(x), px(6.)), size(px(width), px(28.)));
        let list = button(10., 90.);
        let catalog = button(100., 130.);
        assert_eq!(super::pill_bounds(list, catalog, 0.), list);
        assert_eq!(super::pill_bounds(list, catalog, 1.), catalog);
        assert_eq!(super::pill_bounds(list, catalog, 0.5), button(55., 110.));
        assert_eq!(super::pill_bounds(list, catalog, 0.25), super::pill_bounds(catalog, list, 0.75));
    }

    #[test]
    fn filter_playback_requires_a_loaded_match_in_the_current_list() {
        let mut page: Page = serde_json::from_value(json!({"items":[
            {"id":"a","kind":"track","title":"Sky"},
            {"id":"b","kind":"track","title":"Sea"},
            {"id":"c","kind":"track","title":"Sea breeze"}
        ], "next_cursor":"more"}))
        .unwrap();
        let later = page.items.split_off(1);
        let original = super::Location {
            request: super::Request::Detail { id: "list".into(), cursor: None },
            page,
            cursor: 0,
            native: Default::default(),
        };
        let mut results = super::Location {
            request: original.request.clone(),
            page: original.page.clone(),
            cursor: 0,
            native: Default::default(),
        };
        let mut hit = Matches::edited("sea".into(), None);
        results.page.items = hit.rebuild(&original.page);
        results.native.filter = Some(Box::new(hit));
        let mut browser = super::Browser { active: true, current: Some(results), ..Default::default() };
        assert!(browser.filter_match("sea").is_none());
        browser.history.push(original);
        assert!(browser.scanning());
        assert!(browser.filter_match("sea").is_none());
        browser.history[0].page.items.extend(later);
        let results = browser.current.as_mut().unwrap();
        results.native.filter.as_mut().unwrap().extend(&browser.history[0].page, &mut results.page.items);
        assert_eq!(browser.filter_match(" sea ").unwrap().id, "b");
        browser.current.as_mut().unwrap().cursor = 1;
        assert_eq!(browser.filter_match("sea").unwrap().id, "c");
        assert!(browser.filter_match("sky").is_none());
        assert!(browser.filter_match("").is_none());
        browser.catalog_search = true;
        assert!(browser.filter_match("sea").is_none());
        browser.catalog_search = false;
        browser.in_flight = Some(browser.generation);
        assert!(browser.filter_match("sea").is_none());
        browser.in_flight = None;
        browser.history[0].page.items.swap(0, 2);
        assert!(browser.filter_match("sea").is_none());
    }

    #[test]
    fn enter_retries_only_an_empty_failed_scan() {
        let mut hit = Matches::default();
        assert!(!hit.retry_on_activate());
        hit.failed = Some(super::PageFailure::Retry);
        assert!(hit.retry_on_activate());
        hit.rows.push(4);
        assert!(!hit.retry_on_activate());
        hit.rows.clear();
        hit.failed = None;
        assert!(!hit.retry_on_activate());
    }

    #[test]
    fn a_playlist_edit_retries_only_the_retired_scan_page_in_either_reply_order() {
        let token = std::sync::Arc::new(());
        let mut hit = Matches { scanning: std::sync::Arc::downgrade(&token), ..Default::default() };
        let retired = Err(crate::api::SOURCE_CHANGED.to_owned());
        assert!(!hit.playlist_changed());
        assert!(!hit.can_scan());
        let mut hit = Matches::edited("morning".into(), Some(&mut hit));
        assert!(hit.retry_retired_page(&retired));
        assert!(!hit.retry_retired_page(&retired));
        drop(token);
        assert!(hit.playlist_changed());
        hit.failed = Some(super::PageFailure::Retry);
        assert!(!hit.playlist_changed());
        assert!(!hit.can_scan());
    }

    #[test]
    fn typing_reuses_the_scan_and_never_retries_a_failed_page() {
        let token = std::sync::Arc::new(());
        let mut hit = Matches { scanning: std::sync::Arc::downgrade(&token), ..Default::default() };
        hit = Matches::edited("sea".into(), Some(&mut hit));
        assert!(!hit.can_scan());
        drop(token);
        assert!(hit.can_scan());
        hit.failed = Some(super::PageFailure::Retry);
        let page: Page = serde_json::from_value(json!({"items":[
            {"id":"a","kind":"track","title":"Sky"}
        ]}))
        .unwrap();
        let mut revised = Matches::edited("sky".into(), Some(&mut hit));
        revised.extend(&page, &mut Vec::new());
        assert_eq!(revised.rows, [0]);
        assert!(!revised.can_scan());
        assert!(Matches::edited("sky".into(), None).can_scan());
    }

    #[test]
    fn editing_a_filter_reads_the_new_action_label_even_if_it_was_hidden() {
        let mut page: Page = serde_json::from_value(json!({"items":[
            {"id":"a","kind":"track","title":"Sky"},
            {"id":"b","kind":"collection","title":"Update","subtitle":"Incomplete"}
        ]}))
        .unwrap();
        let mut hit = Matches::edited("sky".into(), None);
        hit.extend(&page, &mut Vec::new());
        assert_eq!(hit.rows, [0]);
        page.items[1].title = "Stop".into();
        page.items[1].subtitle = None;
        hit.invalidate_last_row();
        assert_eq!(hit.folded.len(), 1);
        for (query, expected) in [("stop", vec![1]), ("incomplete", vec![])] {
            hit = Matches::edited(query.into(), Some(&mut hit));
            hit.extend(&page, &mut Vec::new());
            assert_eq!(hit.rows, expected);
        }
    }

    #[test]
    fn list_filter_reuses_folded_titles_and_reads_both_keyboard_layouts() {
        let page: Page = serde_json::from_value(json!({"items":[
            {"id":"a","kind":"track","title":"Jóga","subtitle":"Björk"},
            {"id":"b","kind":"track","title":"Ёлка"},
            {"id":"c","kind":"track","title":"Radiohead"},
            {"id":"d","kind":"track","title":"!!!"}
        ]}))
        .unwrap();
        let mut hit = Matches::default();
        for (query, expected) in [("bjork joga", 0), ("елка", 1), ("tkrf", 1), ("кфвшщруфв", 2), ("!!!", 3)]
        {
            hit = Matches::edited(query.into(), Some(&mut hit));
            hit.extend(&page, &mut Vec::new());
            assert_eq!(hit.rows, [expected], "{query}");
            assert_eq!(hit.folded.len(), page.items.len());
        }
    }

    #[test]
    fn scan_fades_only_new_matching_rows_and_preserves_the_fade_on_a_miss() {
        let clock = super::Clock::new();
        let mut page: Page = serde_json::from_value(json!({"items":[
            {"id":"a","kind":"track","title":"Sky"},
            {"id":"b","kind":"track","title":"Sea"}
        ]}))
        .unwrap();
        let mut hit = Matches::edited("sky".into(), None);
        let mut results = page.clone();
        results.items.clear();
        hit.extend(&page, &mut results.items);
        let mut loc = super::Location {
            request: super::Request::Detail { id: "list".into(), cursor: None },
            page: results,
            cursor: 0,
            native: Default::default(),
        };
        for index in [0, 1] {
            page.items.push(page.items[index].clone());
            let first = loc.page.items.len();
            hit.extend(&page, &mut loc.page.items);
            loc.fade_appended_rows(first, &clock);
            assert_eq!(loc.native.appended.map(|(first, _)| first), Some(1));
        }
        loc.native.appended = None;
        loc.page.layout = super::Layout::Grid;
        loc.fade_appended_rows(1, &clock);
        assert!(loc.native.appended.is_none());
    }

    #[test]
    fn matches_keep_original_occurrences_across_pages_and_query_edits() {
        let mut page: Page = serde_json::from_value(json!({"items":[
            {"id":"a","kind":"track","title":"Море","subtitle":"Свет"},
            {"id":"b","kind":"track","title":"Море","subtitle":"Звук"}
        ]}))
        .unwrap();
        let mut hit = Matches { query: "сВет  МОР".into(), ..Default::default() };
        let mut results = Vec::new();
        hit.extend(&page, &mut results);
        assert_eq!(hit.rows, [0]);
        page.items.push(page.items[0].clone());
        hit.extend(&page, &mut results);
        hit.extend(&page, &mut results);
        assert_eq!(hit.rows, [0, 2]);
        assert_eq!(results.len(), 2);
        let mut revised = Matches { query: "звук".into(), ..Default::default() };
        revised.extend(&page, &mut Vec::new());
        assert_eq!(revised.rows, [1]);
        let mut loc = super::Location {
            request: super::Request::Detail { id: "list".into(), cursor: None },
            page,
            cursor: 0,
            native: Default::default(),
        };
        let original = loc.row_key(0);
        loc.native.filter = Some(Box::new(hit));
        let first = loc.row_key(0);
        assert_ne!(first, original);
        loc.native.filter = Some(Box::new(revised));
        assert_ne!(loc.row_key(0), first);
    }
}
