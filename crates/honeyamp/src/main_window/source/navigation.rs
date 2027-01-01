use super::*;
use honeyamp_ui::controls::{Button, ButtonStyle, HoverTint};

impl Browser {
    pub(super) fn retry_label(&self, cx: &App) -> String {
        if self.failure == PageFailure::SignIn
            && let Some(source) = &self.selected
            && let Some((_, label)) = api::source_login(source, cx)
        {
            return label;
        }
        tr("playlist-retry").to_owned()
    }
}

enum Control {
    Artist(String),
    Destination(usize),
    Play { shuffle: bool },
    Track(Command),
    Offline(offline::Save),
    Action(String),
}

impl Browser {
    fn controls(&self, cx: &App) -> Vec<(String, Control)> {
        let Some(loc) = &self.current else { return Vec::new() };
        let mut controls = Vec::new();
        if loc.native.filter.is_some() {
            return controls;
        }
        controls
            .extend(loc.page.categories.iter().enumerate().map(|(i, c)| (c.title.clone(), Control::Destination(i))));
        for (i, link) in loc.page.links.iter().enumerate() {
            if !loc.page.sections.iter().any(|section| section.title == link.title) {
                controls.push((link.title.clone(), Control::Destination(loc.page.categories.len() + i)));
            }
        }
        if let Some((name, id)) = loc.track_artist() {
            controls.push((name.to_owned(), Control::Artist(id.to_owned())));
        }
        let playback = self.playback_options(cx);
        if let Some(track) = loc.page.subject.as_deref().filter(|i| i.kind == Kind::Track) {
            for (label, cmd) in [
                ("ui-play", Command::PlayAlbum),
                ("app-play-next", Command::PlayNext),
                ("app-enqueue", Command::QueueAdd),
            ] {
                if playback.supports(track, &cmd) {
                    controls.push((tr(label).into(), Control::Track(cmd)));
                }
            }
        } else if loc.page.heading.is_some()
            && loc.page.items.iter().any(|i| i.kind == Kind::Track && playback.supports(i, &Command::PlayAlbum))
        {
            controls.push((tr("ui-play").into(), Control::Play { shuffle: false }));
            controls.push((tr("platform-shuffle").into(), Control::Play { shuffle: true }));
        }
        if let Some(save) = self.save_heading() {
            controls.push((tr(save.label()).into(), Control::Offline(save)));
        }
        if let Some(item) = loc.page.subject.as_deref()
            && let Some(provider) = &self.selected
        {
            for id in item.actions.iter().flatten().take(1) {
                if let Some((_, label)) = api::item_actions(provider, cx).into_iter().find(|(key, _)| key == id) {
                    let label = loc.page.action_labels.get(id).cloned().unwrap_or(label);
                    controls.push((label, Control::Action(id.clone())));
                }
            }
        }
        controls
    }
}

impl Location {
    pub(super) fn header_track(&self) -> Option<&Item> {
        self.native.navigation?;
        self.page.subject.as_deref().filter(|s| s.kind == Kind::Track)
    }

    fn track_artist(&self) -> Option<(&str, &str)> {
        let track = self.page.subject.as_deref().filter(|s| s.kind == Kind::Track)?;
        Some((self.page.heading.as_ref()?.subtitle.as_deref()?, track.artist_id.as_deref()?))
    }

    pub(super) fn section_link(&self, index: usize) -> Option<&str> {
        let section = self.page.sections.get(index)?;
        let history = self.native.recent_count > 0 && index == 1;
        self.page
            .links
            .iter()
            .find(|link| link.title == section.title && (link.id == history::ALL) == history)
            .map(|link| link.id.as_str())
    }

    fn selected_category(&self) -> Option<usize> {
        let selected = self.page.selected_category.as_ref()?;
        self.page.categories.iter().position(|c| &c.prefix == selected)
    }

    fn destination(&self, index: usize) -> Result<Option<Request>, ()> {
        if let Some(category) = self.page.categories.get(index) {
            if self.selected_category() == Some(index) {
                return Ok(None);
            }
            // Both the term and prefix are valid separately. The source limits their combined length.
            let request = Request::Search { query: format!("{}{}", category.prefix, self.query()), cursor: None };
            request.params().map_err(|_| ())?;
            return Ok(Some(request));
        }
        Ok(self
            .page
            .links
            .get(index - self.page.categories.len())
            .map(|link| Request::Detail { id: link.id.clone(), cursor: None }))
    }

    pub(super) fn focus_navigation(&mut self, index: Option<usize>, cx: &mut Context<MainWindow>) {
        self.native.navigation = index;
        if let Some(grid) = &self.native.grid {
            grid.update(cx, |grid, cx| grid.set_cursor_enabled(index.is_none(), cx));
        }
    }
}

impl MainWindow {
    pub(super) fn subject_menu(&mut self, position: impl Into<MenuAnchor>, cx: &mut Context<Self>) {
        use honeyamp_ui::context_menu::{ContextMenu, MenuItem};
        let Some(loc) = &self.source.current else { return };
        let heading = loc.offline_heading();
        let Some(subject) = loc.page.subject.as_deref().or(heading.as_ref()) else { return };
        let Some(source) = &self.source.selected else { return };
        let mut items = Vec::new();
        if !self.source.showing_offline()
            && let Some(station) = api::TrackStation::for_item(source, subject, cx)
        {
            items.push(crate::main_window::mouse::station_menu_item(station, None, cx));
        }
        for (action, label) in api::item_actions(source, cx) {
            if !subject.allows_action(&action)
                || matches!(action.as_str(), "like" | "unlike") && likes::action(subject) != Some(action.as_str())
            {
                continue;
            }
            let label = loc.page.action_labels.get(&action).cloned().unwrap_or(label);
            let source = source.clone();
            let subject = subject.clone();
            let owner = cx.weak_entity();
            items.push(MenuItem::new(label, None, move |_, cx| {
                if let Err(error) = api::subject_action(&source, subject.clone(), &action, cx) {
                    let _ = owner.update(cx, |m, cx| m.notify_error(error, cx));
                }
            }));
        }
        items.extend(Self::service_playlist_menu(
            api::ServiceTrack::selected(source, subject, cx),
            honeyamp_core::keymap::Context::Album,
            cx,
        ));
        if loc.page.subject.is_some() {
            items.extend(shortcuts::export_menu(source, subject, cx));
        }
        let offline =
            self.offline_menu(heading.as_ref().unwrap_or(subject), loc.offline_hint(heading.is_some(), cx), cx);
        let tracks_offline = !offline.is_empty();
        items.extend(offline);
        if !items.is_empty() {
            let menu = ContextMenu::new(position, items);
            if tracks_offline {
                self.source.offline.menu = menu.handle();
            }
            menu.present(&mut self.context_menu, cx);
            cx.notify();
        }
    }

    pub(super) fn show_section(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(loc) = &mut self.source.current else { return };
        let Some(id) = loc.section_link(index).map(str::to_owned) else { return };
        if let Some(provider) = self.source.selected.clone() {
            loc.focus_navigation(None, cx);
            self.open_source_detail(&provider, id, window, cx);
        }
    }

    pub(crate) fn open_source_release(
        &mut self,
        provider: &api::SourceId,
        album: String,
        artist: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.source.selected.as_ref() != Some(provider) {
            if !api::approved_source(provider, cx) || !api::music_sources(cx).contains_key(&provider.0) {
                self.notify_error(tr("app-unavailable").into(), cx);
                return;
            }
            let previous =
                SourceReturn { selected: self.source.selected.clone(), local: !self.source.active, depth: 0 };
            let provider = provider.clone();
            let Some(handle) = app::main_window(cx) else { return };
            api::select_source_then(Some(provider.0.clone()), cx, move |cx| {
                if api::selected_source(cx).as_ref() == Some(&provider) {
                    let _ = handle.update(cx, |main, window, cx| {
                        main.source.return_source = Some(previous);
                        main.open_source_release(&provider, album, artist, window, cx);
                    });
                }
            });
            return;
        }
        if self.source.descriptor.is_none() && self.source.in_flight.is_some() {
            self.source.destination = Some(Destination::Detail(album, artist));
            return;
        }
        let returning = !self.source.active;
        if returning {
            self.enter_source_tab(self.source.tab, TabEntry::Direct, window, cx);
            self.source.return_source = Some(SourceReturn { selected: Some(provider.clone()), local: true, depth: 0 });
        }
        if let Some(back) = &mut self.source.return_source {
            back.depth = (self.source.history.len() + usize::from(self.source.current.is_some())).min(32);
        }
        if let Some(artist) = artist
            && let Some(id) = self.source.descriptor.as_ref().and_then(|d| d.release_id(&artist, &album))
        {
            if self.open_source_detail(provider, id, window, cx) {
                self.source.release = Some((artist, album));
            }
        } else {
            self.open_source_detail(provider, album, window, cx);
        }
        if returning {
            self.source.opening_destination = self.source.in_flight.is_some();
        }
    }

    pub(crate) fn open_source_detail(
        &mut self,
        provider: &api::SourceId,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.source.selected.as_ref() != Some(provider) || api::selected_source(cx).as_ref() != Some(provider) {
            return false;
        }
        if self.source.descriptor.is_none() {
            if self.source.in_flight.is_some() {
                self.source.destination = Some(Destination::Detail(id, None));
            }
            return self.source.in_flight.is_some();
        }
        if !self.source.active {
            self.source_tab(self.source.tab, window, cx);
        }
        self.focus_grid(window, cx);
        self.source.cancel_requests();
        self.source.position = None;
        self.fetch_source(Request::Detail { id, cursor: None }, cx);
        true
    }

    fn run_heading_track(&mut self, cmd: Command, cx: &mut Context<Self>) {
        let Some(loc) = self.source.current.as_ref() else { return };
        let Some(track) = loc.page.subject.as_deref().filter(|item| item.kind == Kind::Track) else { return };
        if !self.source.playback_options(cx).supports(track, &cmd) {
            return;
        }
        if matches!(cmd, Command::PlayAlbum)
            && let Some(index) = loc.subject_row()
            && let Some(range) = loc.track_list(index)
        {
            return self.play_source_list(range, index, cx);
        }
        let track = track.clone();
        let placement = match cmd {
            Command::PlayNext => Some(Placement::Next),
            Command::QueueAdd => Some(Placement::End),
            _ => None,
        };
        self.source.show_loading(None, true, cx);
        self.play_source_tracks(vec![(track, 0)], 0, cmd, placement, (None, None), cx);
    }

    fn follow_navigation(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, control)) = self.source.controls(cx).into_iter().nth(index) else { return };
        let Some(loc) = self.source.current.as_mut() else { return };
        let destination = if let Control::Destination(i) = control {
            let Ok(request) = loc.destination(i) else {
                self.notify_error(tr("source-category-query-too-long").into(), cx);
                return;
            };
            request
        } else {
            None
        };
        if let Control::Offline(save) = control {
            loc.focus_navigation(Some(index), cx);
            let anchor = loc.menu_anchor(cx);
            self.focus_grid(window, cx);
            self.center.update(cx, |_, cx| cx.notify());
            if save.can_start() {
                self.keep_offline(true, cx);
            } else {
                self.subject_menu(anchor, cx);
            }
            return;
        }
        loc.focus_navigation(None, cx);
        self.center.update(cx, |_, cx| cx.notify());
        match control {
            Control::Artist(id) => {
                if let Some(provider) = self.source.selected.clone() {
                    self.open_source_detail(&provider, id, window, cx);
                }
                return;
            }
            Control::Track(cmd) => {
                self.focus_grid(window, cx);
                return self.run_heading_track(cmd, cx);
            }
            Control::Play { shuffle } => {
                if super::offline::local(&loc.request) {
                    self.focus_grid(window, cx);
                    return self.play_offline_heading(shuffle, cx);
                }
                let (mut tracks, _) = super::native::playable_rows(&loc.page.items, 0);
                let list = loc.queue_list(self.source.listened.session, 0);
                if shuffle {
                    fastrand::shuffle(&mut tracks);
                }
                self.focus_grid(window, cx);
                self.source.show_loading(None, true, cx);
                let context = self.source.list_context(0);
                return self.play_source_tracks(tracks, 0, Command::PlayAlbum, None, (context, list), cx);
            }
            Control::Action(action) => {
                if let Some(subject) = loc.page.subject.as_deref()
                    && let Some(provider) = &self.source.selected
                    && let Err(error) = api::subject_action(provider, subject.clone(), &action, cx)
                {
                    self.notify_error(error, cx);
                }
                self.focus_grid(window, cx);
                return;
            }
            Control::Destination(_) | Control::Offline(_) => {}
        }
        if let Some(Request::Detail { id, .. }) = destination {
            if let Some(provider) = self.source.selected.clone() {
                self.open_source_detail(&provider, id, window, cx);
            }
        } else {
            if let Some(request) = destination {
                self.filter.update(cx, |f, cx| f.set_text(loc.query(), window, cx));
                self.fetch_source(request, cx);
            }
            self.focus_grid(window, cx);
        }
        self.center.update(cx, |_, cx| cx.notify());
    }

    pub(super) fn navigation_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(loc) = self.source.current.as_ref() else { return false };
        if loc.native.navigation.is_none()
            && (!matches!(cmd, Command::Move(Direction::Up))
                || (loc.native.grid.is_none() && loc.row(loc.cursor) != 0)
                || (!loc.page.sections.is_empty() && loc.scroll_index() != 0))
        {
            return false;
        }
        if matches!(cmd, Command::PlayNext | Command::QueueAdd | Command::PlayAlbum) && loc.header_track().is_some() {
            self.run_heading_track(cmd.clone(), cx);
            return true;
        }
        let controls = self.source.controls(cx);
        let count = controls.len();
        let split = controls.iter().position(|(_, control)| {
            matches!(control, Control::Play { .. } | Control::Track(_) | Control::Action(_) | Control::Offline(_))
        });
        let Some(loc) = self.source.current.as_mut() else { return false };
        if count == 0 {
            return false;
        }
        let next = match (loc.native.navigation, cmd) {
            (None, Command::Move(Direction::Up)) => {
                if let Some(grid) = &loc.native.grid
                    && grid.update(cx, |g, cx| g.step(super::super::grid_step(Direction::Up), cx))
                {
                    if !loc.page.sections.is_empty() {
                        loc.reveal_selection(cx);
                        self.center.update(cx, |_, cx| cx.notify());
                    }
                    return true;
                }
                Some(split.unwrap_or(loc.selected_category().unwrap_or(0).min(count - 1)))
            }
            (Some(i), Command::Move(Direction::Up)) if split.is_some_and(|s| i >= s && s > 0) => {
                let artist = controls.iter().position(|(_, c)| matches!(c, Control::Artist(_)));
                Some(artist.unwrap_or(0))
            }
            (Some(i), Command::Move(Direction::Down)) if split.is_some_and(|s| i < s) => split,
            (Some(i), Command::Move(Direction::Left)) => Some(i.saturating_sub(1)),
            (Some(i), Command::Move(Direction::Right)) => Some((i + 1).min(count - 1)),
            (Some(i), Command::Open | Command::Activate) => {
                self.follow_navigation(i, window, cx);
                return true;
            }
            (Some(_), Command::Move(Direction::Down) | Command::Back | Command::Close) => None,
            (Some(_), Command::Move(Direction::Up)) => return true,
            // A heading without a subject has no item menu. Don't open the
            // first row's menu while focus is still on a header button.
            (Some(_), Command::ContextMenu) => {
                let position = loc.menu_anchor(cx);
                self.subject_menu(position, cx);
                return true;
            }
            (
                Some(_),
                Command::Top
                | Command::Bottom
                | Command::Page(_)
                | Command::HalfPage(_)
                | Command::PlayNext
                | Command::QueueAdd
                | Command::PlayAlbum
                | Command::AddToPlaylist,
            ) => {
                loc.focus_navigation(None, cx);
                self.center.update(cx, |_, cx| cx.notify());
                return false;
            }
            _ => return false,
        };
        if next == loc.native.navigation {
            return true;
        }
        if loc.scrolling_intro() {
            loc.native.restore_offset.set(None);
            loc.native.glide.set(None);
            loc.native.reveal_after_layout.set(false);
            if next.is_some() {
                loc.native.scroll.scroll_to_top_of_item(0);
            } else {
                loc.reveal_selection(cx);
            }
        } else if next.is_some()
            && loc.page.subject.as_deref().is_some_and(|item| matches!(item.kind, Kind::Artist | Kind::Track))
        {
            loc.native.scroll.scroll_to_top_of_item(0);
        }
        loc.focus_navigation(next, cx);
        self.center.update(cx, |_, cx| cx.notify());
        true
    }
}

pub(super) struct Header<'a> {
    previous: Option<&'a Location>,
    controls: Vec<(String, Control)>,
}

impl Browser {
    pub(super) fn page_header(&self, cx: &App) -> Header<'_> {
        Header { previous: self.history.last(), controls: self.controls(cx) }
    }
}

pub(super) fn subtitle(
    owner: &Entity<MainWindow>,
    loc: &Location,
    header: &Header<'_>,
    frame: &Frame,
) -> Option<AnyElement> {
    let name = loc.page.heading.as_ref()?.subtitle.as_ref();
    for (_, control) in &header.controls {
        if let Control::Offline(offline::Save::Incomplete { ready, total }) = control {
            let count = offline::count(*ready, *total);
            return Some(
                div()
                    .flex()
                    .min_w_0()
                    .text_color(frame.palette.text_2)
                    .children(name.map(|name| div().truncate().child(name.clone())))
                    .child(div().flex_none().child(if name.is_some() { format!(" · {count}") } else { count }))
                    .into_any_element(),
            );
        }
    }
    let label = div().truncate().child(name?.clone());
    let index = header.controls.iter().position(|(_, c)| matches!(c, Control::Artist(_)));
    let Some(index) = index else {
        return Some(label.text_color(frame.palette.text_2).into_any_element());
    };
    let owner = owner.clone();
    let p = frame.palette;
    let link = label
        .id("track-artist")
        .cursor_pointer()
        .relative()
        .min_w_0()
        .when(loc.native.navigation == Some(index), |label| {
            label.child(cursor::marker(
                &loc.native.header_mark,
                cursor::Shape::ring(Default::default(), 5., 1.5, 1., 0.),
            ))
        })
        .on_click(move |_, w, cx| owner.update(cx, |m, cx| m.follow_navigation(index, w, cx)));
    let link = HoverTint::new(link, p.white(0.), p.white(0.)).ink(p.accent, p.text);
    Some(div().flex().child(link).into_any_element())
}

pub(super) fn header(
    owner: &Entity<MainWindow>,
    loc: &Location,
    header: &mut Header<'_>,
    frame: &Frame,
    actions: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<Stateful<Div>> {
    if loc.native.filter.is_some() {
        return None;
    }
    let selected = loc.selected_category();
    let (bar, hover) = hover_surface(if actions { "source-actions" } else { "source-links" }, window, cx, |_, _, _| {});
    let mut bar = bar.flex().flex_wrap().items_center().gap_2().pb_2().when(!actions, |bar| bar.pt_3().flex_none());
    let mut heading = None;
    if let Some(previous) = header.previous.filter(|_| !actions)
        && loc.page.heading.is_none()
        && let Request::Detail { id, .. } = &loc.request
    {
        let title = previous
            .page
            .links
            .iter()
            .find(|l| &l.id == id)
            .map(|l| &l.title)
            .or_else(|| previous.page.items.iter().find(|item| &item.id == id).map(|item| &item.title));
        if let Some(title) = title {
            heading = Some(
                div()
                    .max_w(px(280.))
                    .truncate()
                    .text_size(px(text::HEADING.size))
                    .line_height(px(text::HEADING.line))
                    .font_family(frame.display_font.clone())
                    .font_weight(FontWeight::BOLD)
                    .child(title.clone()),
            );
        }
    }
    let mut populated = heading.is_some();
    bar = bar.children(heading);
    for (i, (title, control)) in header.controls.iter_mut().enumerate() {
        if matches!(control, Control::Artist(_)) {
            continue;
        }
        if matches!(control, Control::Destination(_)) == actions {
            continue;
        }
        populated = true;
        let pick = owner.clone();
        let primary = matches!(control, Control::Destination(index) if selected==Some(*index))
            || matches!(control, Control::Play { shuffle: false } | Control::Track(Command::PlayAlbum));
        let style = if primary { ButtonStyle::Primary } else { ButtonStyle::Secondary };
        let button = if matches!(&control, Control::Action(id) if id == "like" || id == "unlike")
            && let Some(subject) = loc.page.subject.as_deref()
        {
            let liked = subject.liked == Some(true);
            let show = liked || loc.native.navigation == Some(i) && honeyamp_ui::keyboard_cursor::visible(window, cx);
            let amount = focus_fade(("navigation-like", i), show, window, cx).max(hover);
            honeyamp_ui::controls::like_button(("source-navigation", i), liked, window, cx)
                .opacity(amount)
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    pick.update(cx, |m, cx| m.follow_navigation(i, w, cx));
                })
                .into_any_element()
        } else {
            let mut button = Button::new(("source-navigation", i), std::mem::take(title)).style(style);
            if let Control::Offline(save) = control {
                button = if save.can_start() {
                    button.icon(Icon::ArrowDown).shortcut(loc.offline_hint(true, cx))
                } else {
                    button.icon(Icon::ChevronDown)
                };
            }
            button
                .on_click(move |_, w, cx| {
                    pick.update(cx, |m, cx| m.follow_navigation(i, w, cx));
                })
                .into_any_element()
        };
        let selected = loc.native.navigation == Some(i);
        bar = bar.child(div().relative().border_1().border_color(frame.palette.white(0.)).child(button).when(
            selected,
            |button| {
                button.child(cursor::marker(
                    &loc.native.header_mark,
                    cursor::Shape::ring(Default::default(), 16., 2., 1., 0.),
                ))
            },
        ));
    }
    populated.then_some(bar)
}

#[cfg(test)]
mod tests {
    use super::{Location, Reply, Request};

    #[test]
    fn track_heading_links_only_an_identified_single_artist() {
        let request = Request::Detail { id: "song".into(), cursor: None };
        let Reply::Page(page) = request
            .reply(serde_json::json!({
                "items":[], "heading":{"title":"Song","subtitle":"Sky"},
                "subject":{"kind":"track","id":"song","title":"Song","artist_id":"artist:1","play":true}
            }))
            .unwrap()
        else {
            panic!()
        };
        let mut loc = Location { request, page: *page, cursor: 0, native: Default::default() };
        assert!(loc.header_track().is_none());
        loc.native.navigation = Some(1);
        assert_eq!(loc.header_track().unwrap().id, "song");
        assert_eq!(loc.track_artist(), Some(("Sky", "artist:1")));
        loc.page.subject.as_mut().unwrap().artist_id = None;
        assert_eq!(loc.track_artist(), None);
    }

    fn results(query: String, reply: serde_json::Value) -> Location {
        let request = Request::Search { query, cursor: Some("next".into()) };
        let Reply::Page(page) = request.reply(reply).unwrap() else { panic!() };
        Location { request, page: *page, cursor: 0, native: Default::default() }
    }

    #[test]
    fn category_switch_preserves_query_and_clears_pagination() {
        let loc = results(
            "album:radiohead".into(),
            serde_json::json!({
                "items":[], "selected_category":"album:",
                "categories":[{"prefix":"track:","title":"Tracks"},{"prefix":"album:","title":"Albums"}]
            }),
        );
        assert_eq!(loc.query(), "radiohead");
        assert_eq!(loc.selected_category(), Some(1));
        assert_eq!(loc.destination(0), Ok(Some(Request::Search { query: "track:radiohead".into(), cursor: None })));
        assert_eq!(loc.destination(1), Ok(None));
        assert_eq!(loc.destination(2), Ok(None));
    }

    #[test]
    fn category_switch_checks_the_complete_query_without_truncating_the_term() {
        let mut loc = results(
            "音".repeat(512),
            serde_json::json!({
                "items":[], "selected_category":"track:",
                "categories":[{"prefix":"track:","title":"Tracks"},{"prefix":"album:","title":"Albums"},
                              {"prefix":"artist:","title":"Artists"},{"prefix":"playlist:","title":"Playlists"},
                              {"prefix":"歌手:","title":"歌手"}]
            }),
        );
        assert_eq!(loc.destination(0), Ok(None));
        assert!(loc.destination(1).is_err());
        assert_eq!(loc.query(), "音".repeat(512));

        for (index, prefix) in [(1, "album:"), (2, "artist:"), (3, "playlist:"), (4, "歌手:")] {
            let term = "🎵".repeat(512 - prefix.chars().count());
            loc.request = Request::Search { query: term.clone(), cursor: Some("next".into()) };
            let expected = Request::Search { query: format!("{prefix}{term}"), cursor: None };
            assert_eq!(loc.destination(index), Ok(Some(expected)));
            loc.request = Request::Search { query: format!("{term}é"), cursor: Some("next".into()) };
            assert!(loc.destination(index).is_err());
        }

        let term = format!("{}  ё", "я".repeat(500));
        loc.request = Request::Search { query: format!("track:\u{2003} {term} "), cursor: None };
        assert_eq!(loc.destination(3), Ok(Some(Request::Search { query: format!("playlist:{term}"), cursor: None })));
    }

    #[test]
    fn search_links_use_their_own_ids_even_for_long_queries() {
        let loc = results("音".repeat(512), serde_json::json!({"items":[], "links":[{"id":"more","title":"More"}]}));
        assert_eq!(loc.destination(0), Ok(Some(Request::Detail { id: "more".into(), cursor: None })));
    }
}
