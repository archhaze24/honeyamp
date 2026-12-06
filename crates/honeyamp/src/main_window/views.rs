//! The views in the regions of the main window that are not components of the UI
//! crate on their own: the title strip, the centre with the grid, the letter index and
//! the command line, and the left panel.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyView, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, RenderImage, Rgba, SharedString,
    StyleRefinement, Task, Window, div, prelude::*, px,
};
use honeyamp_core::command::Command;
use honeyamp_ui::album_grid::{AlbumGrid, MetaPart};
use honeyamp_ui::command_line::{CommandLine, SearchField, Suggestion, Suggestions};
use honeyamp_ui::controls::Tabs;
use honeyamp_ui::images::ImageStore;
use honeyamp_ui::letter_index::LetterIndex;
use honeyamp_ui::lyrics::LyricsView;
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};
use honeyamp_ui::now_playing::{NowPlaying, PanelTrack};
use honeyamp_ui::shell::drag_area;
use honeyamp_ui::sized::sized;
use honeyamp_ui::text_input::TextInput;
use honeyamp_ui::theme::{self, Frame, Theme, text};
use honeyamp_ui::tint::{CoverColors, Palette, Rgb};

use crate::dispatch::{self, Action, Origin};

/// How long a notice stays.
const NOTICE_TIME: Duration = Duration::from_secs(5);
/// The colour of error messages.
const ERROR_TEXT: Rgba = Rgba { r: 1.0, g: 0.56, b: 0.52, a: 1.0 };

// ---- title strip ------------------------------------------------------------------

/// The view tabs on the left, the filter field on the right.
pub(crate) struct TitleView {
    filter: Entity<TextInput>,
    views: Vec<SharedString>,
    current: usize,
    /// Whether the menu of the tabs that do not fit is open.
    more_open: bool,
    /// How many tiles the filter matches, and the spelling it corrected the text to.
    count: Option<usize>,
    correction: Option<SharedString>,
}

impl TitleView {
    pub(crate) fn new(filter: Entity<TextInput>, views: Vec<SharedString>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        // The key hint of the field depends on whether it is focused and empty.
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        Self { filter, views, current: 0, more_open: false, count: None, correction: None }
    }

    /// Replaces the names of the views; the current one keeps its place if it can.
    pub(crate) fn set_views(&mut self, views: Vec<SharedString>, cx: &mut Context<Self>) {
        self.current = self.current.min(views.len().saturating_sub(1));
        self.views = views;
        cx.notify();
    }

    pub(crate) fn set_current(&mut self, current: usize, cx: &mut Context<Self>) {
        if self.current != current {
            self.current = current;
            cx.notify();
        }
    }

    /// Shows how many tiles the filter matches (`None` without a filter) and the
    /// spelling it corrected the text to.
    pub(crate) fn set_filter_info(&mut self, count: Option<usize>, correction: Option<String>, cx: &mut Context<Self>) {
        let correction = correction.map(SharedString::from);
        if self.count != count || self.correction != correction {
            self.count = count;
            self.correction = correction;
            cx.notify();
        }
    }
}

impl Render for TitleView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter.clone();
        let views = self.views.clone();
        let current = self.current;
        let more_open = self.more_open;
        let count = self.count.map(|count| SharedString::from(count.to_string()));
        let correction = self.correction.clone();
        let entity = cx.entity();
        sized(move |bounds, _, _| {
            let width = f32::from(bounds.size.width);
            // The filter field gives way when the window narrows, and the tabs fit the rest.
            let field = if width >= 640.0 {
                Some(200.0)
            } else if width >= 520.0 {
                Some(140.0)
            } else {
                None
            };
            let tabs_room = width - field.map_or(0.0, |field| field + 18.0 + 8.0);
            let names = views.clone();
            let picked = entity.clone();
            let toggled = entity.clone();
            let tabs = Tabs::new(views, current)
                .on_select(move |index, _, cx| {
                    picked.update(cx, |this, cx| {
                        this.more_open = false;
                        cx.notify();
                    });
                    if let Some(name) = names.get(index) {
                        dispatch::post(Action::Command(Command::View(name.to_string())), Origin::Window, cx);
                    }
                })
                .fit(tabs_room, more_open, move |_, cx| {
                    toggled.update(cx, |this, cx| {
                        this.more_open = !this.more_open;
                        cx.notify();
                    })
                });
            let mut row = div()
                .w(bounds.size.width)
                .h(bounds.size.height)
                .flex()
                .items_center()
                .gap(px(18.0))
                .child(tabs)
                .child(drag_area().flex_1().min_w(px(8.0)));
            if let Some(field) = field {
                row = row.child(
                    SearchField::new(filter.clone())
                        .key_hint("/")
                        .width(field)
                        .count(count.clone())
                        .correction(correction.clone().filter(|_| width >= 900.0)),
                );
            }
            row.child(div().w(px(0.0))).into_any_element()
        })
    }
}

// ---- centre -----------------------------------------------------------------------

/// A line shown above the command line while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Hint {
    /// Help for what is being typed.
    Info(SharedString),
    /// Why the command cannot run.
    Error(SharedString),
}

/// What the user did in the centre, besides the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CenterEvent {
    /// An entry of the letter index was clicked: the place of its first tile.
    LetterPicked(usize),
    /// A suggestion of the command line was clicked.
    SuggestionPicked(usize),
}

/// How long a clicked letter stays marked while the grid has not yet scrolled to it
/// (a jump the wheel interrupted, say), in seconds of the animation clock.
const PICK_HOLD: f32 = 1.5;

/// Which entry of the letter index is marked: the letter of the first tile of the
/// row at the top of the grid, or, right after a click, the letter clicked. That
/// letter's first tile may sit in the middle of the row at the top, after tiles of
/// the letter before, and the index would otherwise mark that one. The click's letter
/// stays until the row at the top no longer holds its first tile.
#[derive(Clone, Debug, Default, PartialEq)]
struct LetterMark {
    /// The places of the tiles of the row at the top.
    top: std::ops::Range<usize>,
    picked: Option<Picked>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Picked {
    entry: usize,
    /// When it was clicked.
    at: Time,
    /// Whether the row at the top has held the entry's first tile yet.
    arrived: bool,
}

impl LetterMark {
    /// The marked entry, given the place of each entry's first tile.
    fn current(&self, starts: &[usize]) -> Option<usize> {
        if let Some(picked) = self.picked.filter(|picked| picked.entry < starts.len()) {
            return Some(picked.entry);
        }
        starts.iter().rposition(|start| *start <= self.top.start)
    }

    /// An entry was clicked.
    fn pick(&mut self, entry: usize, now: Time) {
        self.picked = Some(Picked { entry, at: now, arrived: false });
    }

    /// The row at the top changed to the tiles at `top`.
    fn follow(&mut self, top: std::ops::Range<usize>, starts: &[usize], now: Time) {
        if let Some(picked) = &mut self.picked {
            match starts.get(picked.entry) {
                Some(start) if top.contains(start) => picked.arrived = true,
                Some(_) if !picked.arrived && now.since(picked.at) < PICK_HOLD => {}
                _ => self.picked = None,
            }
        }
        self.top = top;
    }

    /// Forgets the click, as when the entries change.
    fn forget(&mut self) {
        self.picked = None;
    }
}

/// The album grid with the letter index beside it, a message while there is no
/// library, the command line floating at the bottom with its suggestions, and notices
/// above it.
pub(crate) struct CenterView {
    grid: Entity<AlbumGrid>,
    command: Entity<TextInput>,
    command_shown: Tween,
    hint: Option<Hint>,
    suggestions: Vec<Suggestion>,
    suggestion: Option<usize>,
    notice: Option<SharedString>,
    /// The notice fading in or out.
    notice_shown: Tween,
    /// Clears the notice; replaced by every new notice.
    notice_timer: Option<Task<()>>,
    /// Whether the letter index shows, and its fade.
    index_visible: bool,
    index_shown: Tween,
    /// Where the config file is, for the message of an empty library.
    config_path: SharedString,
    /// How many library folders the config lists.
    folders: usize,
    /// The letter index: each entry with the place of its first tile.
    letters: Vec<(SharedString, usize)>,
    /// Which of its entries is marked.
    mark: LetterMark,
}

impl EventEmitter<CenterEvent> for CenterView {}

impl CenterView {
    pub(crate) fn new(
        grid: Entity<AlbumGrid>,
        command: Entity<TextInput>,
        config_path: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            grid,
            command,
            command_shown: Tween::fixed(0.0),
            hint: None,
            suggestions: Vec::new(),
            suggestion: None,
            notice: None,
            notice_shown: Tween::fixed(0.0),
            notice_timer: None,
            index_visible: false,
            index_shown: Tween::fixed(0.0),
            config_path,
            folders: 0,
            letters: Vec::new(),
            mark: LetterMark::default(),
        }
    }

    /// Says how many library folders the config lists, for the message shown while
    /// the grid is empty.
    pub(crate) fn set_folders(&mut self, folders: usize, cx: &mut Context<Self>) {
        if self.folders != folders {
            self.folders = folders;
            cx.notify();
        }
    }

    /// Sets the entries of the letter index, each with the place of its first tile.
    pub(crate) fn set_letters(&mut self, letters: Vec<(SharedString, usize)>, cx: &mut Context<Self>) {
        if self.letters != letters {
            self.letters = letters;
            self.mark.forget();
            cx.notify();
        }
    }

    fn starts(&self) -> Vec<usize> {
        self.letters.iter().map(|(_, start)| *start).collect()
    }

    /// Follows the row at the top of the grid (the places of its tiles), which marks
    /// the current letter.
    pub(crate) fn set_top_row(&mut self, top: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let starts = self.starts();
        let before = self.mark.current(&starts);
        self.mark.follow(top, &starts, Clock::global(cx).now());
        if self.mark.current(&starts) != before {
            cx.notify();
        }
    }

    /// Shows or hides the command line; it pops up and fades away.
    pub(crate) fn set_command_open(&mut self, open: bool, cx: &mut Context<Self>) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let (target, motion) = if open { (1.0, Motion::POP) } else { (0.0, Motion::FADE) };
        self.command_shown = clock.tween_at(now, self.command_shown.value(now), target, motion);
        if !open {
            self.hint = None;
        }
        cx.notify();
    }

    pub(crate) fn set_hint(&mut self, hint: Option<Hint>, cx: &mut Context<Self>) {
        if self.hint != hint {
            self.hint = hint;
            cx.notify();
        }
    }

    /// Shows the suggestions of the command line, one of them selected.
    pub(crate) fn set_suggestions(&mut self, items: Vec<Suggestion>, selected: Option<usize>, cx: &mut Context<Self>) {
        if self.suggestions != items || self.suggestion != selected {
            self.suggestions = items;
            self.suggestion = selected;
            cx.notify();
        }
    }

    /// Shows a message for a few seconds.
    /// It fades in, and out at the end; a new message takes the place of the one shown.
    pub(crate) fn show_notice(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let clock = Clock::global(cx);
        let now = clock.now();
        self.notice = Some(text);
        self.notice_shown = clock.tween_at(now, self.notice_shown.value(now), 1.0, Motion::FADE);
        self.notice_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(NOTICE_TIME).await;
            this.update(cx, |this, cx| {
                let clock = Clock::global(cx);
                let now = clock.now();
                this.notice_shown = clock.tween_at(now, this.notice_shown.value(now), 0.0, Motion::FADE);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn chip(text: SharedString, color: Rgba, palette: &Palette) -> gpui::Div {
        div()
            .max_w(px(560.0))
            .px(px(14.0))
            .py(px(6.0))
            .rounded(px(12.0))
            .bg(Rgba { a: 0.94, ..palette.overlay })
            .border_1()
            .border_color(palette.white(0.12))
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .text_color(color)
            .child(text)
    }
}

impl Render for CenterView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let command_shown = self.command_shown.value(frame.now);
        if !self.command_shown.done(frame.now) {
            window.request_animation_frame();
        }
        let empty = self.grid.read(cx).is_empty();
        let (heading, detail): (SharedString, SharedString) = match self.folders {
            0 => (
                "No library yet".into(),
                format!(
                    "Type :library-add and a music folder, or list folders under [library] roots in {}",
                    self.config_path
                )
                .into(),
            ),
            1 => ("Reading the library".into(), format!("One music folder is listed in {}", self.config_path).into()),
            folders => (
                "Reading the library".into(),
                format!("{folders} music folders are listed in {}", self.config_path).into(),
            ),
        };

        let hint = self.hint.clone().filter(|_| command_shown > 0.0).map(|hint| match hint {
            Hint::Info(text) => Self::chip(text, palette.text_2, &palette),
            Hint::Error(text) => Self::chip(text, ERROR_TEXT, &palette),
        });
        let notice_shown = self.notice_shown.value(frame.now);
        if !self.notice_shown.done(frame.now) {
            window.request_animation_frame();
        } else if notice_shown == 0.0 {
            self.notice = None;
        }
        let notice = self
            .notice
            .clone()
            .filter(|_| notice_shown > 0.0)
            .map(|text| Self::chip(text, palette.text_2, &palette).opacity(notice_shown));
        let entity = cx.entity();
        let suggestions = (command_shown > 0.0 && !self.suggestions.is_empty()).then(|| {
            Suggestions::new(self.suggestions.clone(), self.suggestion)
                .shown(command_shown)
                .on_pick(move |index, _, cx| entity.update(cx, |_, cx| cx.emit(CenterEvent::SuggestionPicked(index))))
        });

        let starts = self.starts();
        let letter = self.mark.current(&starts);
        let entity = cx.entity();
        // The index fades in when it appears (its entries are gone when it goes).
        let index_visible = self.letters.len() > 1 && !empty;
        if index_visible != self.index_visible {
            self.index_visible = index_visible;
            let clock = Clock::global(cx);
            self.index_shown =
                if index_visible { clock.tween_at(frame.now, 0.0, 1.0, Motion::FADE) } else { Tween::fixed(0.0) };
        }
        let index_shown = self.index_shown.value(frame.now);
        if !self.index_shown.done(frame.now) {
            window.request_animation_frame();
        }
        let index = index_visible.then(|| {
            div().flex_none().pt(px(4.0)).pb(px(theme::size::GAP)).opacity(index_shown).child(
                LetterIndex::new(self.letters.iter().map(|(letter, _)| letter.clone()))
                    .current(letter)
                    .height(f32::from(window.viewport_size().height) - 200.0)
                    .on_select(move |entry, _, cx| {
                        if let Some(start) = starts.get(entry).copied() {
                            entity.update(cx, |this, cx| {
                                this.mark.pick(entry, Clock::global(cx).now());
                                cx.emit(CenterEvent::LetterPicked(start));
                                cx.notify();
                            });
                        }
                    }),
            )
        });

        div()
            .size_full()
            .relative()
            .flex()
            // The grid stays in the tree when it is empty: it holds the keyboard focus.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.grid.clone().cached(StyleRefinement::default().size_full())),
            )
            .children(index)
            .when(empty, |center| {
                center.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .font_family(frame.display_font.clone())
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(theme::text::HEADING.size))
                                .line_height(px(theme::text::HEADING.line))
                                .text_color(palette.text_2)
                                .child(heading),
                        )
                        .child(div().text_color(palette.text_3).child(detail))
                        .child(div().text_color(palette.text_4).child("Type : for commands, ? for help")),
                )
            })
            .when(command_shown > 0.0 || notice.is_some() || hint.is_some(), |center| {
                center.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(14.0))
                        .px(px(16.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .children(notice)
                        .children(suggestions)
                        .children(hint)
                        .when(command_shown > 0.0, |column| {
                            column.child(CommandLine::new(self.command.clone()).shown(command_shown))
                        }),
                )
            })
    }
}

// ---- left panel -------------------------------------------------------------------

/// The colours of the left panel while nothing plays.
const NOTHING_PLAYING: CoverColors = CoverColors { primary: Rgb::hex(0x2a2a33), secondary: Rgb::hex(0x1c1c24) };

/// What the left panel shows of the playing track.
#[derive(Clone)]
pub(crate) struct Shown {
    pub title: SharedString,
    /// The artists as text and links.
    pub artists: Vec<MetaPart>,
    /// The album and year as text and links.
    pub album: Vec<MetaPart>,
    pub format: SharedString,
    pub colors: CoverColors,
    pub hero: Option<Arc<RenderImage>>,
    /// The cover as it is, for the panel as the main screen of a narrow window.
    pub cover: Option<Arc<RenderImage>>,
}

/// What the user did in the left panel besides the lyrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NowPlayingEvent {
    /// A link of the playing track (an artist, the album, the year) was followed.
    Link(u64),
}

/// The playing track with its cover, its artists and album as links, and its lyrics
/// below. A new track cross-fades with the one before. With the keyboard, the cursor
/// walks the links.
pub(crate) struct NowPlayingView {
    shown: Option<Shown>,
    /// The track shown before, fading out.
    previous: Option<Shown>,
    change: Tween,
    lyrics: Entity<LyricsView>,
    /// Whether the format chip is shown; hidden at first.
    format_shown: bool,
    /// Whether the track turned out to have no lyrics: a quiet line says so.
    no_lyrics: bool,
    focus: FocusHandle,
    /// The link under the keyboard cursor while the panel has the keyboard.
    link_cursor: usize,
}

impl EventEmitter<NowPlayingEvent> for NowPlayingView {}

impl Focusable for NowPlayingView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NowPlayingView {
    pub(crate) fn new(lyrics: Entity<LyricsView>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            shown: None,
            previous: None,
            change: Tween::fixed(1.0),
            lyrics,
            format_shown: false,
            no_lyrics: false,
            focus: cx.focus_handle(),
            link_cursor: 0,
        }
    }

    /// Shows or hides the chip with the format of the track.
    pub(crate) fn set_format_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.format_shown != shown {
            self.format_shown = shown;
            cx.notify();
        }
    }

    /// Says whether the playing track has no lyrics.
    pub(crate) fn set_no_lyrics(&mut self, no_lyrics: bool, cx: &mut Context<Self>) {
        if self.no_lyrics != no_lyrics {
            self.no_lyrics = no_lyrics;
            cx.notify();
        }
    }

    /// Shows another track, or nothing; the one before fades out.
    pub(crate) fn set_shown(&mut self, shown: Option<Shown>, cx: &mut Context<Self>) {
        if let Some(shown) = &shown {
            ImageStore::track_option(cx, shown.hero.as_ref());
            ImageStore::track_option(cx, shown.cover.as_ref());
        }
        self.previous = self.shown.take();
        self.change = Clock::global(cx).tween(0.0, 1.0, Motion::TRACK_CHANGE);
        self.shown = shown;
        self.link_cursor = 0;
        cx.notify();
    }

    /// Brings the shown track up to date (its cover arrived) without a cross-fade.
    pub(crate) fn update_shown(&mut self, shown: Shown, cx: &mut Context<Self>) {
        ImageStore::track_option(cx, shown.hero.as_ref());
        ImageStore::track_option(cx, shown.cover.as_ref());
        self.shown = Some(shown);
        cx.notify();
    }

    /// The ids of the links of the shown track, in the order the cursor walks them.
    fn links(&self) -> Vec<u64> {
        self.shown
            .as_ref()
            .map(|shown| shown.artists.iter().chain(&shown.album).filter_map(|part| part.link).collect())
            .unwrap_or_default()
    }

    /// Whether the shown track has links for the cursor.
    pub(crate) fn has_links(&self) -> bool {
        !self.links().is_empty()
    }

    /// Moves the cursor over the links by `delta`, stopping at the ends.
    pub(crate) fn move_link(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(last) = self.links().len().checked_sub(1) else { return };
        let target = (self.link_cursor as isize).saturating_add(delta).clamp(0, last as isize) as usize;
        if target != self.link_cursor {
            self.link_cursor = target;
            cx.notify();
        }
    }

    /// Puts the cursor on the first link.
    pub(crate) fn reset_link_cursor(&mut self, cx: &mut Context<Self>) {
        self.link_cursor = 0;
        cx.notify();
    }

    /// Follows the link under the cursor.
    pub(crate) fn activate_link(&mut self, cx: &mut Context<Self>) {
        if let Some(link) = self.links().get(self.link_cursor).copied() {
            cx.emit(NowPlayingEvent::Link(link));
        }
    }

    fn panel_track(&self, shown: &Shown) -> PanelTrack {
        PanelTrack {
            title: shown.title.clone(),
            artists: shown.artists.clone(),
            album: shown.album.clone(),
            colors: shown.colors,
            cover: shown.hero.clone(),
            full: shown.cover.clone(),
            format: self.format_shown.then(|| shown.format.clone()),
        }
    }
}

impl Render for NowPlayingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Clock::global(cx).now();
        let change = self.change.value(now);
        if self.change.done(now) {
            self.previous = None;
        } else {
            window.request_animation_frame();
        }
        let track = match &self.shown {
            Some(shown) => self.panel_track(shown),
            None => PanelTrack::plain("Nothing playing", NOTHING_PLAYING),
        };
        let previous = self.previous.as_ref().map(|previous| (self.panel_track(previous), change));
        let has_lyrics = !self.lyrics.read(cx).is_empty();
        let focused = self.focus.is_focused(window);
        let entity = cx.entity();
        div().track_focus(&self.focus).size_full().child(
            NowPlaying::new(track)
                .previous(previous)
                .lyrics(has_lyrics.then(|| AnyView::from(self.lyrics.clone())))
                .note((self.no_lyrics && self.shown.is_some()).then(|| "No lyrics".into()))
                .link_cursor(focused.then_some(self.link_cursor))
                .on_link(move |link, _, cx| entity.update(cx, |_, cx| cx.emit(NowPlayingEvent::Link(link)))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Entries `#`, A, B, I, K, L whose first tiles are at these places, in rows of 9.
    /// Letters without albums (C to H, J) have no entry at all.
    const STARTS: [usize; 6] = [0, 3, 12, 20, 22, 31];
    const K: usize = 4;

    #[test]
    fn the_letter_of_the_first_tile_of_the_top_row_is_marked() {
        let mut mark = LetterMark::default();
        assert_eq!(mark.current(&STARTS), Some(0));
        mark.follow(9..18, &STARTS, Time(1.0));
        assert_eq!(mark.current(&STARTS), Some(1), "A: tile 9 comes after A's first tile at 3");
        mark.follow(18..27, &STARTS, Time(2.0));
        assert_eq!(mark.current(&STARTS), Some(2), "B: the row starts with B, then I and K");
        mark.follow(27..36, &STARTS, Time(3.0));
        assert_eq!(mark.current(&STARTS), Some(K));
    }

    #[test]
    fn a_clicked_letter_stays_marked_while_its_first_tile_is_in_the_top_row() {
        let mut mark = LetterMark::default();
        mark.pick(K, Time(1.0));
        assert_eq!(mark.current(&STARTS), Some(K), "at once, while the grid scrolls there");
        // On the way there.
        mark.follow(9..18, &STARTS, Time(1.1));
        assert_eq!(mark.current(&STARTS), Some(K));
        // K's first tile (22) is in the middle of the row at the top, after B and I.
        mark.follow(18..27, &STARTS, Time(1.3));
        assert_eq!(mark.current(&STARTS), Some(K), "not I, nor B");
        // Scrolled on by the user: the row at the top decides again.
        mark.follow(27..36, &STARTS, Time(5.0));
        assert_eq!(mark.current(&STARTS), Some(K));
        mark.follow(18..27, &STARTS, Time(6.0));
        assert_eq!(mark.current(&STARTS), Some(2));
    }

    #[test]
    fn a_click_the_grid_never_reached_is_forgotten() {
        let mut mark = LetterMark::default();
        mark.pick(K, Time(1.0));
        mark.follow(9..18, &STARTS, Time(1.0).after(PICK_HOLD + 0.1));
        assert_eq!(mark.current(&STARTS), Some(1));
        mark.pick(5, Time(10.0));
        mark.forget();
        assert_eq!(mark.current(&STARTS), Some(1));
        // An entry that is gone is not marked.
        mark.pick(40, Time(11.0));
        assert_eq!(mark.current(&STARTS), Some(1));
    }
}
