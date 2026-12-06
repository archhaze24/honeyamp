//! The views in the regions of the main window that are not components of the UI
//! crate on their own: the title strip, the centre with the grid, the letter index and
//! the command line, and the left panel.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyView, Context, Entity, EventEmitter, FontWeight, RenderImage, Rgba, SharedString, StyleRefinement, Task, Window,
    div, prelude::*, px,
};
use honeyamp_core::command::Command;
use honeyamp_ui::album_grid::AlbumGrid;
use honeyamp_ui::command_line::{CommandLine, SearchField, Suggestion, Suggestions};
use honeyamp_ui::controls::Tabs;
use honeyamp_ui::images::ImageStore;
use honeyamp_ui::letter_index::LetterIndex;
use honeyamp_ui::lyrics::LyricsView;
use honeyamp_ui::motion::{Clock, Motion, Tween};
use honeyamp_ui::now_playing::NowPlaying;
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
    /// Clears the notice; replaced by every new notice.
    notice_timer: Option<Task<()>>,
    /// Where the config file is, for the message of an empty library.
    config_path: SharedString,
    /// How many library folders the config lists.
    folders: usize,
    /// The letter index: each entry with the place of its first tile.
    letters: Vec<(SharedString, usize)>,
    /// The place of the first tile on screen.
    first_visible: usize,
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
            notice_timer: None,
            config_path,
            folders: 0,
            letters: Vec::new(),
            first_visible: 0,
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
            cx.notify();
        }
    }

    /// Follows the first tile on screen, which marks the current letter.
    pub(crate) fn set_first_visible(&mut self, first: usize, cx: &mut Context<Self>) {
        let letter = |first| self.letters.iter().rposition(|(_, start)| *start <= first);
        if letter(first) != letter(self.first_visible) {
            cx.notify();
        }
        self.first_visible = first;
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
    pub(crate) fn show_notice(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.notice = Some(text);
        self.notice_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(NOTICE_TIME).await;
            this.update(cx, |this, cx| {
                this.notice = None;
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
        let notice = self.notice.clone().map(|text| Self::chip(text, palette.text_2, &palette));
        let entity = cx.entity();
        let suggestions = (command_shown > 0.0 && !self.suggestions.is_empty()).then(|| {
            Suggestions::new(self.suggestions.clone(), self.suggestion)
                .shown(command_shown)
                .on_pick(move |index, _, cx| entity.update(cx, |_, cx| cx.emit(CenterEvent::SuggestionPicked(index))))
        });

        let letter = self.letters.iter().rposition(|(_, start)| *start <= self.first_visible);
        let starts: Vec<usize> = self.letters.iter().map(|(_, start)| *start).collect();
        let entity = cx.entity();
        let index = (self.letters.len() > 1 && !empty).then(|| {
            div().flex_none().pt(px(4.0)).pb(px(theme::size::GAP)).child(
                LetterIndex::new(self.letters.iter().map(|(letter, _)| letter.clone()))
                    .current(letter)
                    .height(f32::from(window.viewport_size().height) - 200.0)
                    .on_select(move |entry, _, cx| {
                        if let Some(start) = starts.get(entry).copied() {
                            entity.update(cx, |_, cx| cx.emit(CenterEvent::LetterPicked(start)));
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
    pub artist: SharedString,
    pub album: SharedString,
    pub format: SharedString,
    pub colors: CoverColors,
    pub hero: Option<Arc<RenderImage>>,
    /// The cover itself, shown whole while there are no lyrics.
    pub cover: Option<Arc<RenderImage>>,
}

/// The playing track with its cover, and its lyrics below.
pub(crate) struct NowPlayingView {
    shown: Option<Shown>,
    lyrics: Entity<LyricsView>,
    /// Whether the format chip is shown; hidden at first.
    format_shown: bool,
}

impl NowPlayingView {
    pub(crate) fn new(lyrics: Entity<LyricsView>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self { shown: None, lyrics, format_shown: false }
    }

    /// Shows or hides the chip with the format of the track.
    pub(crate) fn set_format_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.format_shown != shown {
            self.format_shown = shown;
            cx.notify();
        }
    }

    pub(crate) fn set_shown(&mut self, shown: Option<Shown>, cx: &mut Context<Self>) {
        if let Some(shown) = &shown {
            ImageStore::track_option(cx, shown.hero.as_ref());
            ImageStore::track_option(cx, shown.cover.as_ref());
        }
        self.shown = shown;
        cx.notify();
    }
}

impl Render for NowPlayingView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = self.shown.clone() else {
            return NowPlaying::new("Nothing playing", "", "", NOTHING_PLAYING);
        };
        let has_lyrics = !self.lyrics.read(cx).is_empty();
        let panel = NowPlaying::new(shown.title, shown.artist, shown.album, shown.colors)
            .cover(shown.hero)
            .full_cover(shown.cover)
            .lyrics(has_lyrics.then(|| AnyView::from(self.lyrics.clone())));
        if self.format_shown { panel.format(shown.format) } else { panel }
    }
}
