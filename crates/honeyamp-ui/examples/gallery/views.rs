//! The views the gallery puts into the regions of the window. Each composes
//! components of the crate; none holds logic beyond what it shows.

use std::sync::Arc;

use gpui::{
    AnyView, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, ObjectFit, RenderImage,
    SharedString, StyleRefinement, WeakEntity, Window, div, img, prelude::*, px,
};
use honeyamp_ui::{
    album_grid::AlbumGrid,
    command_line::{CommandLine, SearchField},
    controls::{Kbd, Tabs},
    letter_index::LetterIndex,
    lyrics::LyricsView,
    motion::{Clock, Motion, Tween},
    now_playing::NowPlaying,
    player_bar::{PlayerBarEvent, transport_row},
    search_popup::SearchPopup,
    shell::{Shell, drag_area},
    sized::sized,
    text_input::TextInput,
    theme::{self, Frame, Theme, tabular, text},
    tint::{CoverColors, placeholder},
    waveform::Waveform,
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
        let motion = if open { Motion::POP } else { Motion::FADE };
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
                center.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(14.0))
                        .flex()
                        .justify_center()
                        .child(CommandLine::new(self.command.clone()).shown(command_shown)),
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
        NowPlaying::new(self.title.clone(), self.artist.clone(), self.album.clone(), self.colors)
            .cover(self.cover.clone())
            .format(self.format.clone())
            // A real player opens the user's link templates here.
            .link("artist on rateyourmusic", |_, _| {})
            .link("lyrics on genius", |_, _| {})
            .lyrics(has_lyrics.then(|| AnyView::from(self.lyrics.clone())))
    }
}

// ---- full-screen lyrics -----------------------------------------------------------

/// The cover on the left, the song as a column of large lines on the right, and a
/// thin transport row.
pub struct LyricsScreen {
    focus: FocusHandle,
    pub title: SharedString,
    pub artist: SharedString,
    pub album: SharedString,
    pub format: SharedString,
    pub colors: CoverColors,
    pub cover: Option<Arc<RenderImage>>,
    pub lyrics: Entity<LyricsView>,
    pub waveform: Entity<Waveform>,
    pub playing: bool,
    pub elapsed: SharedString,
    pub total: SharedString,
}

impl EventEmitter<PlayerBarEvent> for LyricsScreen {}

impl Focusable for LyricsScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl LyricsScreen {
    pub const KEY_CONTEXT: &'static str = "LyricsScreen";

    pub fn new(
        lyrics: Entity<LyricsView>,
        waveform: Entity<Waveform>,
        colors: CoverColors,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            focus: cx.focus_handle(),
            title: SharedString::default(),
            artist: SharedString::default(),
            album: SharedString::default(),
            format: SharedString::default(),
            colors,
            cover: None,
            lyrics,
            waveform,
            playing: false,
            elapsed: SharedString::default(),
            total: SharedString::default(),
        }
    }
}

impl Render for LyricsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let width = f32::from(window.viewport_size().width);
        // The cover column gives way when the window is narrow.
        let with_side = width >= 980.0;
        let pad = if width >= 1200.0 { 96.0 } else { 40.0 };
        let entity = cx.entity();

        let mut cover = div()
            .size(px(380.0))
            .flex_none()
            .rounded(px(18.0))
            .bg(placeholder(self.colors.primary))
            .shadow(theme::drop_shadow(40.0, 90.0, -30.0, 0.9));
        if let Some(image) = &self.cover {
            cover = cover.child(img(image.clone()).size(px(380.0)).rounded(px(18.0)).object_fit(ObjectFit::Cover));
        }
        let side = div()
            .w(px(464.0 + pad))
            .flex_none()
            .h_full()
            .pl(px(pad))
            .flex()
            .flex_col()
            .justify_center()
            .child(cover)
            .child(
                div()
                    .mt(px(30.0))
                    .font_family(frame.display_font.clone())
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(32.0))
                    .line_height(px(38.0))
                    .line_clamp(2)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .mt(px(8.0))
                    .text_size(px(16.0))
                    .line_height(px(22.0))
                    .text_color(palette.text_2)
                    .truncate()
                    .child(self.artist.clone()),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .text_size(px(16.0))
                    .line_height(px(22.0))
                    .text_color(palette.text_3)
                    .truncate()
                    .child(self.album.clone()),
            );

        let time = |label: SharedString, color: gpui::Rgba| {
            div()
                .flex_none()
                .text_size(px(text::SMALL.size))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular())
                .text_color(color)
                .child(label)
        };
        let row = div()
            .h(px(84.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(16.0))
            .pl(px(pad))
            .pr(px(40.0))
            .pb(px(6.0))
            .child(transport_row(
                self.playing,
                move |event, _, cx| entity.update(cx, |_, cx| cx.emit(event)),
                window,
                cx,
            ))
            .child(time(self.elapsed.clone(), palette.text))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(40.0))
                    .child(self.waveform.clone().cached(StyleRefinement::default().size_full())),
            )
            .child(time(self.total.clone(), palette.text_3))
            .when(width >= 900.0, |row| {
                row.child(
                    div()
                        .flex_none()
                        .ml(px(14.0))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_3)
                        .child(SharedString::from(self.format.to_uppercase())),
                )
            });

        div()
            .key_context(Self::KEY_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .font_family(frame.font.clone())
            .text_color(palette.text)
            // A veil over the ground, darker to the right where the text is.
            .bg(gpui::linear_gradient(
                100.0,
                gpui::linear_color_stop(palette.black(0.0), 0.0),
                gpui::linear_color_stop(palette.black(0.3), 1.0),
            ))
            .child(
                div().flex_1().min_h_0().flex().when(with_side, |stage| stage.child(side)).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .pr(px(if with_side { 110.0 } else { 20.0 }))
                        .child(self.lyrics.clone().cached(StyleRefinement::default().size_full())),
                ),
            )
            .child(row)
            .child(
                div()
                    .absolute()
                    .right(px(40.0))
                    .top(px(30.0))
                    .flex()
                    .items_center()
                    .gap(px(18.0))
                    .text_size(px(text::SMALL.size))
                    .text_color(palette.text_3)
                    .child("offset 0 ms")
                    .child(div().flex().items_center().gap(px(6.0)).child(Kbd::new("esc")).child("back")),
            )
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
        let palette = Frame::begin(window, cx).palette;
        let viewport = window.viewport_size();
        let margin = 24.0;
        let height = self.popup.read(cx).content_height().min(f32::from(viewport.height) - 2.0 * margin);
        div().size_full().bg(palette.ground).flex().justify_center().pt(px(margin)).child(
            div().w(px((f32::from(viewport.width) - 2.0 * margin).min(720.0))).h(px(height)).child(self.popup.clone()),
        )
    }
}
