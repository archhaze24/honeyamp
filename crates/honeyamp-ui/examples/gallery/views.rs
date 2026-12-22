//! The views the gallery puts into the regions of the window. Each composes
//! components of the crate; none holds logic beyond what it shows.

use std::sync::Arc;

use gpui::{
    AnyView, Context, Entity, EventEmitter, RenderImage, SharedString, StyleRefinement, WeakEntity, Window, div,
    prelude::*, px,
};
use honeyamp_ui::{
    album_grid::{AlbumGrid, MetaPart},
    command_line::SearchField,
    command_palette::{self, CommandPalette, PaletteCard, PaletteContent},
    controls::Tabs,
    letter_index::LetterIndex,
    lyrics::{InstrumentalStyle, LyricsNote, LyricsView},
    motion::{Clock, Motion, Tween},
    now_playing::{NowPlaying, PanelTrack},
    search_popup::{self, SearchPopup},
    shell::{Shell, drag_area},
    sized::sized,
    text_input::TextInput,
    theme::{Frame, Theme, text},
    tint::CoverColors,
};

// ---- title strip ------------------------------------------------------------------

/// Tabs on the left, sort order and search field on the right.
pub struct TitleView {
    pub search: Entity<TextInput>,
    pub tab: usize,
}

impl TitleView {
    pub fn new(search: Entity<TextInput>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        // The key hint of the field depends on what is focused and typed.
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self { search, tab: 0 }
    }
}

impl Render for TitleView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let search = self.search.clone();
        let tab = self.tab;
        sized(move |bounds, window, cx| {
            let palette = Frame::begin(window, cx).palette;
            let width = f32::from(bounds.size.width);
            let select = entity.clone();
            let mut row = div()
                .w(bounds.size.width)
                .h(bounds.size.height)
                .flex()
                .items_center()
                .gap(px(18.0))
                .overflow_hidden()
                .child(Tabs::new(["Albums", "Artists", "Tracks", "Genres", "Years"], tab).on_select(
                    move |index, _, cx| {
                        select.update(cx, |this, cx| {
                            this.tab = index;
                            cx.notify();
                        })
                    },
                ))
                .child(drag_area().flex_1().min_w(px(8.0)));
            // The less important things go first when the window narrows.
            if width >= 700.0 {
                row = row.child(
                    div().flex_none().text_size(px(text::SMALL.size)).text_color(palette.text_3).child("by title"),
                );
            }
            if width >= 560.0 {
                row =
                    row.child(SearchField::new(search).key_hint("/").width(if width >= 640.0 { 200.0 } else { 140.0 }));
            }
            row.child(div().w(px(0.0))).into_any_element()
        })
    }
}

// ---- centre -----------------------------------------------------------------------

/// Height of the strip at the bottom of the grid that fades into the ground.
pub const GRID_FADE: f32 = 92.0;

/// The album grid with the letter index beside it, the ground showing through at
/// the bottom, and the command line floating over it.
pub struct CenterView {
    pub grid: Entity<AlbumGrid>,
    pub shell: WeakEntity<Shell>,
    pub command: Entity<TextInput>,
    command_shown: Tween,
    pub letters: Vec<SharedString>,
    pub letter: Option<usize>,
}

/// A letter of the index was clicked.
pub struct LetterPicked(pub usize);

impl EventEmitter<LetterPicked> for CenterView {}

impl CenterView {
    pub fn new(
        grid: Entity<AlbumGrid>,
        command: Entity<TextInput>,
        letters: Vec<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            grid,
            shell: WeakEntity::new_invalid(),
            command,
            command_shown: Tween::fixed(0.0),
            letters,
            letter: None,
        }
    }

    pub fn set_command_open(&mut self, open: bool, cx: &mut Context<Self>) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let motion = if open { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
        self.command_shown = clock.tween_at(now, self.command_shown.value(now), if open { 1.0 } else { 0.0 }, motion);
        cx.notify();
    }

    pub fn set_letter(&mut self, letter: Option<usize>, cx: &mut Context<Self>) {
        if self.letter != letter {
            self.letter = letter;
            cx.notify();
        }
    }
}

impl Render for CenterView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let now = frame.now;
        let palette = frame.palette;
        let command_shown = self.command_shown.value(now);
        let fade = self.shell.upgrade().map(|shell| {
            let backdrop = shell.read(cx).backdrop();
            if backdrop.is_animating(now) {
                window.request_animation_frame();
            }
            backdrop.fade(now, palette.ground)
        });
        if !self.command_shown.done(now) {
            window.request_animation_frame();
        }
        let entity = cx.entity();
        let strip_height = f32::from(window.viewport_size().height) - 180.0;

        div()
            .size_full()
            .relative()
            .child(
                div()
                    .size_full()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .relative()
                            .child(self.grid.clone().cached(StyleRefinement::default().size_full()))
                            // The last visible row dissolves into the ground.
                            .children(fade.map(|fade| {
                                div().absolute().left_0().right_0().bottom_0().h(px(GRID_FADE)).child(fade)
                            })),
                    )
                    .child(
                        div().ml(px(8.0)).pt(px(4.0)).pb(px(20.0)).flex_none().child(
                            LetterIndex::new(self.letters.clone())
                                .current(self.letter)
                                .height(strip_height)
                                .on_select(move |index, _, cx| entity.update(cx, |_, cx| cx.emit(LetterPicked(index)))),
                        ),
                    ),
            )
            .when(command_shown > 0.0, |center| {
                let content = PaletteContent { summary: "the palette".into(), ..PaletteContent::default() };
                let card = PaletteCard::new(
                    CommandPalette::new(self.command.clone(), content),
                    command_palette::height(0, false),
                    command_shown,
                );
                center.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(48.0))
                        .px(px(16.0))
                        .flex()
                        .justify_center()
                        .child(div().w(px(command_palette::CARD_WIDTH)).max_w_full().child(card)),
                )
            })
    }
}

// ---- left panel -------------------------------------------------------------------

/// The playing track and its lyrics.
pub struct LeftView {
    pub title: SharedString,
    pub artist: SharedString,
    pub album: SharedString,
    pub format: SharedString,
    pub colors: CoverColors,
    pub cover: Option<Arc<RenderImage>>,
    pub lyrics: Entity<LyricsView>,
}

impl LeftView {
    pub fn new(lyrics: Entity<LyricsView>, colors: CoverColors, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            title: SharedString::default(),
            artist: SharedString::default(),
            album: SharedString::default(),
            format: SharedString::default(),
            colors,
            cover: None,
            lyrics,
        }
    }
}

impl Render for LeftView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_lyrics = !self.lyrics.read(cx).is_empty();
        let track = PanelTrack {
            title: self.title.clone(),
            // A real player makes these links into its views.
            artists: vec![MetaPart::link(self.artist.clone(), 1)],
            album: vec![MetaPart::text(self.album.clone())],
            colors: self.colors,
            cover: self.cover.clone(),
            full: None,
            // An empty format is a hidden one.
            format: (!self.format.is_empty()).then(|| self.format.clone()),
        };
        NowPlaying::new(track)
            .lyrics(has_lyrics.then(|| AnyView::from(self.lyrics.clone())))
            .note(
                (!has_lyrics && !self.title.is_empty())
                    .then(|| LyricsNote::Illustrated("No lyrics".into(), Some(InstrumentalStyle::Strings))),
            )
            .on_link(|_, _, _| {})
    }
}

// ---- search popup window ----------------------------------------------------------

/// The second window: the popup content on a plain ground, as it would float
/// over other applications.
pub struct PopupWindow {
    pub popup: Entity<SearchPopup>,
}

impl Render for PopupWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        search_popup::window_content(&self.popup, false, None, None, window, cx)
    }
}
