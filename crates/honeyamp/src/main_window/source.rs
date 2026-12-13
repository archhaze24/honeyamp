//! Provider pages live outside the local grid. Only a current, explicit play
//! request can replace the queue, even if an old guest replies after a switch.
use super::{CenterView, MainWindow};
use crate::{api, app, player};
use gpui::{prelude::*, *};
use honeyamp_core::command::{Command, Direction, Vertical};
use honeyamp_core::{
    net::playback::Remote,
    player::{Request as PlayerRequest, Target},
    queue::Placement,
};
use honeyamp_i18n::tr;
use honeyamp_plugins::source::{Descriptor, Page, Playback, Reply, Request};
use honeyamp_ui::{
    controls::button_surface,
    format::duration_seconds,
    icon::{Icon, icon},
    motion::{Clock, Motion, Tween},
    theme::{Frame, text},
};

#[derive(Default)]
pub(super) struct Browser {
    pub(super) active: bool,
    selected: Option<api::SourceId>,
    descriptor: Option<Descriptor>,
    tab: usize,
    current: Option<Location>,
    history: Vec<Location>,
    scroll: ScrollHandle,
    generation: u64,
    busy: bool,
    pending: Option<Request>,
}

struct Location {
    request: Request,
    page: Page,
    cursor: usize,
}

impl Location {
    fn next(&self) -> Option<Request> {
        let mut request = self.request.clone();
        let token = self.page.next_cursor.clone()?;
        match &mut request {
            Request::Search { cursor, .. } | Request::Browse { cursor, .. } | Request::Detail { cursor, .. } => {
                *cursor = Some(token)
            }
            _ => return None,
        }
        Some(request)
    }
    fn query(&self) -> &str {
        if let Request::Search { query, .. } = &self.request { query } else { "" }
    }
}

impl MainWindow {
    pub(crate) fn sync_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = api::selected_source(cx);
        if self.source.selected == selected {
            return;
        }
        self.source.descriptor = None;
        self.leave_source(window, cx);
        self.source.selected = selected;
        if self.source.selected.is_some() {
            self.fetch_source(Request::Describe, cx);
        }
    }

    pub(super) fn leave_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.source;
        s.generation += 1;
        s.pending = None;
        s.history.clear();
        s.current = None;
        if s.active {
            self.filter.update(cx, |field, cx| field.set_text(&self.filter_shown, window, cx));
            s.active = false;
        }
        self.title.update(cx, |t, cx| {
            t.close_more(cx);
            t.source_tabs = None;
            t.source_return = s.descriptor.as_ref().map(|d| d.name.clone().into());
            cx.notify();
        });
        self.center.update(cx, |center, cx| {
            center.source = None;
            cx.notify()
        });
    }

    fn fetch_source(&mut self, req: Request, cx: &mut Context<Self>) {
        self.fetch_source_at(req, None, cx)
    }

    fn fetch_source_at(&mut self, req: Request, action: Option<Command>, cx: &mut Context<Self>) {
        let Some(id) = self.source.selected.clone() else { return };
        self.source.generation += 1;
        if self.source.busy {
            self.source.pending = Some(req);
            return;
        }
        let generation = self.source.generation;
        self.source.busy = true;
        let job = api::source_job(id.clone(), req.clone(), cx);
        let handle = self.window_handle;
        let (tx, rx) = async_channel::bounded(1);
        if let Err(e) = std::thread::Builder::new().name("music-source".into()).spawn(move || {
            let _ = tx.try_send(job());
        }) {
            self.source.busy = false;
            self.notify_error(e.to_string(), cx);
            return;
        }
        self.center.update(cx, |_, cx| cx.notify());
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.source.busy = false;
                    if let Some(next) = this.source.pending.take() {
                        this.fetch_source(next, cx);
                        return;
                    }
                    if this.source.generation != generation || api::selected_source(cx).as_ref() != Some(&id) {
                        return;
                    }
                    match result {
                        Ok(Reply::Descriptor(d)) => {
                            this.source.descriptor = Some(d);
                            this.source_tab(0, window, cx);
                        }
                        Ok(Reply::Page(page)) => {
                            let s = &mut this.source;
                            if let Some(old) = s.current.take() {
                                if s.history.len() >= 32 {
                                    s.history.remove(0);
                                }
                                s.history.push(old);
                            }
                            s.current = Some(Location { request: req, page, cursor: 0 });
                            s.scroll = ScrollHandle::new();
                        }
                        Ok(Reply::Playback(playback)) => {
                            let placement = match action {
                                Some(Command::QueueAdd) => Some(Placement::End),
                                Some(Command::PlayNext) => Some(Placement::Next),
                                _ => None,
                            };
                            let add = matches!(action, Some(Command::AddToPlaylist));
                            let request = match playback {
                                Playback::Local { track_key } => {
                                    let Ok(key) = track_key.parse() else { return };
                                    if !player::with(cx, |p, _| p.snapshot()).is_some_and(|s| {
                                        s.catalog
                                            .track(key)
                                            .and_then(|i| s.catalog.queue_track(i))
                                            .is_some_and(|t| s.catalog.is_reachable(&t.path))
                                    }) {
                                        this.notify_error(tr("playlist-missing").to_owned(), cx);
                                        return;
                                    }
                                    if add {
                                        this.add_source_to_playlist(
                                            honeyamp_core::store::PlaylistTrack::Local(key),
                                            cx,
                                        );
                                        return;
                                    }
                                    PlayerRequest::Selection(vec![Target::Track(key)], placement)
                                }
                                Playback::Remote { stream } => {
                                    let Request::Resolve { id: track } = req else { return };
                                    let item = std::sync::Arc::new(Remote::new(id.0, id.1, track, &stream));
                                    if add {
                                        this.add_source_to_playlist(
                                            honeyamp_core::store::PlaylistTrack::Stream(item),
                                            cx,
                                        );
                                        return;
                                    }
                                    PlayerRequest::Stream(item, placement)
                                }
                            };
                            if placement.is_none() {
                                api::interrupt_playlists(true, cx);
                            }
                            player::with(cx, |p, _| p.source_request(request));
                            if let Some(place) = placement {
                                this.show_feedback(super::feedback::queued(place, None), cx);
                            }
                        }
                        Err(e) => {
                            if this.source.current.is_none() {
                                this.leave_source(window, cx);
                            }
                            this.notify_error(e, cx);
                        }
                    }
                    this.center.update(cx, |_, cx| cx.notify());
                });
            });
        })
        .detach();
    }

    pub(super) fn source_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.source.descriptor.as_ref() else { return };
        let Some(tab) = d.tabs.get(index) else {
            self.leave_source(window, cx);
            return;
        };
        let request = Request::Browse { tab: tab.id.clone(), cursor: None };
        let mut names: Vec<SharedString> = d.tabs.iter().map(|t| t.title.clone().into()).collect();
        names.push(tr("source-local").into());
        self.title.update(cx, |t, cx| {
            t.close_more(cx);
            t.source_return = None;
            t.source_tabs = Some((names, index));
            cx.notify()
        });
        self.source.active = true;
        self.source.tab = index;
        self.source.current = None;
        self.source.history.clear();
        self.filter.update(cx, |field, cx| field.set_text("", window, cx));
        let owner = cx.weak_entity();
        self.center.update(cx, |center, cx| {
            center.source = Some(owner);
            cx.notify()
        });
        self.fetch_source(request, cx);
    }

    /// Numbered gt addresses the visible tab bar, including its return tab.
    pub(crate) fn source_number(
        &mut self,
        position: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let d = self.source.descriptor.as_ref()?;
        if self.source.active {
            if position > d.tabs.len() {
                return Some(false);
            }
            self.source_tab(position, window, cx);
        } else if position == app::state(cx).config.tab_names().len() {
            self.source_tab(0, window, cx);
        } else {
            return None;
        }
        Some(true)
    }

    pub(crate) fn source_view(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = &self.source.descriptor else { return false };
        if !self.source.active {
            let config = &app::state(cx).config;
            let position = config.resolve_tab(&self.view_name);
            let edge = match command {
                Command::NextView => position.is_some_and(|i| i + 1 == config.tab_names().len()),
                Command::PreviousView => position == Some(0),
                _ => false,
            };
            if edge {
                self.source_tab(0, window, cx);
            }
            return edge;
        }
        let n = d.tabs.len() + 1;
        let index = match command {
            Command::NextView => (self.source.tab + 1) % n,
            Command::PreviousView => (self.source.tab + n - 1) % n,
            Command::View(name) => {
                if let Some(index) =
                    d.tabs.iter().position(|t| t.id.eq_ignore_ascii_case(name) || t.title.eq_ignore_ascii_case(name))
                {
                    index
                } else {
                    if app::state(cx).config.resolve_tab(name).is_some() {
                        self.leave_source(window, cx);
                    }
                    return false;
                }
            }
            _ => return false,
        };
        self.source_tab(index, window, cx);
        true
    }

    pub(super) fn can_clear_filter(&self, cx: &App) -> bool {
        if self.source.active {
            !self.filter.read(cx).text().is_empty()
                || self.source.current.as_ref().is_some_and(|p| !p.query().is_empty())
        } else {
            self.filtered
        }
    }

    pub(super) fn source_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).text().trim().to_owned();
        if query.is_empty() {
            self.source_tab(self.source.tab, window, cx);
        } else if self.source.descriptor.as_ref().is_some_and(|d| d.search) {
            self.fetch_source(Request::Search { query, cursor: None }, cx);
        }
        self.focus_grid(window, cx);
    }

    fn source_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.source.generation += 1;
        self.source.pending = None;
        if let Some(old) = self.source.history.pop() {
            self.filter.update(cx, |field, cx| field.set_text(old.query(), window, cx));
            self.source.scroll = ScrollHandle::new();
            self.source.scroll.scroll_to_item(old.cursor + 1);
            self.source.current = Some(old);
            self.center.update(cx, |_, cx| cx.notify());
        } else {
            self.leave_source(window, cx);
        }
    }

    fn source_pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.busy {
            return;
        }
        let Some(loc) = &mut self.source.current else { return };
        loc.cursor = index;
        let request = match loc.page.items.get(index) {
            Some(i) if i.open => Request::Detail { id: i.id.clone(), cursor: None },
            Some(i) if i.play => Request::Resolve { id: i.id.clone() },
            None if let Some(next) = loc.next() => next,
            _ => return,
        };
        self.focus_grid(window, cx);
        self.fetch_source(request, cx);
    }

    pub(super) fn source_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match cmd {
            Command::Back | Command::Close => self.source_back(window, cx),
            Command::PlayNext | Command::QueueAdd | Command::AddToPlaylist => {
                if matches!(cmd, Command::AddToPlaylist) && !app::state(cx).config.library.playlists {
                    return true;
                }
                if !self.source.busy
                    && let Some(item) = self
                        .source
                        .current
                        .as_ref()
                        .and_then(|loc| loc.page.items.get(loc.cursor))
                        .filter(|item| item.play)
                {
                    self.fetch_source_at(Request::Resolve { id: item.id.clone() }, Some(cmd.clone()), cx);
                }
            }
            Command::Open | Command::Activate => {
                if let Some(current) = &self.source.current {
                    self.source_pick(current.cursor, window, cx)
                }
            }
            Command::Move(Direction::Left | Direction::Right) => {
                self.source_view(
                    if matches!(cmd, Command::Move(Direction::Left)) {
                        &Command::PreviousView
                    } else {
                        &Command::NextView
                    },
                    window,
                    cx,
                );
            }
            Command::Move(_) | Command::Top | Command::Bottom | Command::Page(_) | Command::HalfPage(_) => {
                if let Some(loc) = &mut self.source.current {
                    let delta = match cmd {
                        Command::Top => -isize::MAX,
                        Command::Bottom => isize::MAX,
                        Command::Move(Direction::Up) => -1,
                        Command::Move(_) => 1,
                        Command::Page(Vertical::Up) => -10,
                        Command::HalfPage(Vertical::Up) => -5,
                        Command::Page(_) => 10,
                        _ => 5,
                    };
                    let count = loc.page.items.len() + usize::from(loc.page.next_cursor.is_some());
                    loc.cursor = loc.cursor.saturating_add_signed(delta).min(count.saturating_sub(1));
                    self.source.scroll.scroll_to_item(loc.cursor + 1);
                    self.center.update(cx, |_, cx| cx.notify());
                }
            }
            Command::TagNotes | Command::GotoCursor(_) | Command::RevealCursor | Command::SelectionOrder => {}
            _ => return super::grid_cursor_action(cmd),
        }
        true
    }
}

fn source_icon(kind: honeyamp_plugins::source::Icon, color: Rgba) -> Svg {
    use honeyamp_plugins::source::Icon::*;
    let path = match kind {
        Music => "M9 17V5l11-2v12M9 17a3 3 0 1 1-6 0 3 3 0 1 1 6 0M20 15a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
        Disc => {
            "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0M6 11a6 6 0 0 1 5-5m7 7a6 6 0 0 1-5 5"
        }
        Radio => {
            "M5 5a10 10 0 0 0 0 14M19 5a10 10 0 0 1 0 14M8 8a6 6 0 0 0 0 8M16 8a6 6 0 0 1 0 8M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0"
        }
        Cloud => "M7 19a5 5 0 1 1 0-10 6 6 0 0 1 12 1 4.5 4.5 0 0 1-1 9Z",
        Folder => "M2 5h8l2 3h10v12H2Z",
    };
    let data = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></svg>"#
    );
    svg().data(data.as_bytes()).size(px(19.)).flex_none().text_color(color)
}

pub(super) fn render(owner: Entity<MainWindow>, window: &mut Window, cx: &mut Context<CenterView>) -> AnyElement {
    let frame = Frame::begin(window, cx);
    let p = frame.palette;
    owner.update(cx, |main, cx| {
        let s = &main.source;
        let Some(d) = &s.descriptor else { return div().into_any_element() };
        let mut header = div().flex().items_center().gap_3().h(px(48.)).flex_none();
        let back = owner.clone();
        header = header.child(
            button_surface("source-back", p.white(0.04), p.white(0.10), window, cx)
                .px_3()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .child(tr("source-back"))
                .on_click(move |_, w, cx| back.update(cx, |m, cx| m.source_back(w, cx))),
        );
        if let Some(kind) = d.icon {
            header = header.child(source_icon(kind, p.accent));
        }
        header = header.child(
            div().truncate().min_w_0().text_color(p.accent).text_size(px(text::TITLE.size)).child(d.name.clone()),
        );
        if s.busy {
            header = header.child(div().text_color(p.text_2).child(tr("source-loading")));
        }
        let mut root = div().size_full().flex().flex_col().px_3().text_color(p.text).child(header);
        if let Some(loc) = &s.current {
            let transition = window.use_keyed_state("source-reveal", cx, |_, _| (None, Tween::fixed(1.)));
            let amount = transition.update(cx, |(prev, tween), cx| {
                let clock = Clock::global(cx);
                let now = clock.now();
                if !s.busy && *prev != Some(s.generation) {
                    *prev = Some(s.generation);
                    *tween = clock.tween_at(now, 0., 1., Motion::REFLOW);
                }
                if !tween.done(now) {
                    honeyamp_ui::debug::animate(window, cx, "source page");
                }
                tween.value(now)
            });
            let mut list = div()
                .relative()
                .top(px((1. - amount) * 9.))
                .opacity(0.65 + 0.35 * amount)
                .id("source-items")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&s.scroll);
            let count = loc.page.items.len() + usize::from(loc.page.next_cursor.is_some());
            if count == 0 {
                list = list.child(div().pt_6().text_center().text_color(p.text_2).child(tr("source-empty")));
            }
            if count > 0 {
                let y = super::playlists::glide("source-ring".into(), loc.cursor as f32 * 48., window, cx);
                list = list.child(
                    div()
                        .absolute()
                        .top(px(y))
                        .left_0()
                        .right_0()
                        .h(px(48.))
                        .rounded_lg()
                        .bg(p.white(0.08))
                        .border_1()
                        .border_color(p.text_2),
                );
            }
            for i in 0..count {
                let item = loc.page.items.get(i);
                let pick = owner.clone();
                let mut row = button_surface(("source-row", i), p.white(0.), p.white(0.06), window, cx)
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(48.))
                    .px_3()
                    .rounded_lg()
                    .cursor_pointer();
                if let Some(item) = item {
                    let mut labels = div().flex_1().min_w_0().child(div().truncate().child(item.title.clone()));
                    if let Some(sub) = &item.subtitle {
                        labels = labels.child(
                            div().truncate().text_size(px(text::SMALL.size)).text_color(p.text_2).child(sub.clone()),
                        );
                    }
                    row = row.child(labels);
                    if let Some(ms) = item.duration_ms {
                        row = row.child(
                            div()
                                .text_size(px(text::SMALL.size))
                                .text_color(p.text_2)
                                .child(duration_seconds(ms / 1000)),
                        );
                    }
                    if item.play {
                        row = row.child(icon(Icon::Play, 12., p.accent));
                    }
                } else {
                    row = row.child(div().text_color(p.accent).child(tr("source-next")));
                }
                list = list
                    .child(row.on_click(move |_, window, cx| pick.update(cx, |m, cx| m.source_pick(i, window, cx))));
            }
            root = root.child(list);
        }
        root.into_any_element()
    })
}
