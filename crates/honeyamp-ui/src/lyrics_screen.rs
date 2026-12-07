//! Full-screen lyrics: the cover with the track on the left, the song as a column of
//! large lines in the middle, what plays next on the right where there is room, a
//! visual behind it all, and a slim transport row with the waveform below.
//!
//! The view is laid over the whole window ([`crate::shell::Shell::set_overlay`]). It is
//! told the track, the position and the waveform like the player bar, shows a
//! [`LyricsView`] the owner feeds, and reports what the user asks for as
//! [`PlayerBarEvent`]s. A new track does not end it: a new cover fades in over the old
//! one, the texts that differ fade out and then in,
//! and a track without lyrics says so quietly.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Pixels, RenderImage,
    SharedString, StyleRefinement, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::{
    controls::Kbd,
    fades::{self, CoverPicture, Layers, Swap, cover_layer},
    format,
    images::ImageStore,
    lyrics::{LyricsStyle, LyricsView, lyrics_note},
    lyrics_visual::{LyricsVisual, LyricsVisualView},
    marquee::marquee,
    motion::{Clock, Motion, Time},
    player_bar::{PlayerBarEvent, seek_position, transport_row},
    theme::{self, Frame, Theme, tabular, text},
    tint::CoverColors,
    waveform::{Waveform, WaveformEvent},
};

/// Side of the cover.
const COVER: f32 = 380.0;
/// Height of the column under the cover: the title, the artist and the album line
/// with the space between them.
const UNDER_COVER: f32 = 30.0 + 40.0 + 8.0 + 22.0 + 2.0 + 22.0;
/// The narrowest window that shows the cover column.
const SIDE_MIN_WIDTH: f32 = 980.0;
/// Height of the transport row at the bottom.
pub const ROW_HEIGHT: f32 = 84.0;

/// Space from the window's left edge to the cover column and the transport row.
fn edge_pad(width: f32) -> f32 {
    if width >= 1200.0 { 96.0 } else { 40.0 }
}

/// Where the cover stands on a screen of `size`, or `None` when the window is too
/// narrow to show it: for what is drawn around it.
pub fn cover_bounds(size: gpui::Size<Pixels>) -> Option<Bounds<Pixels>> {
    let (width, height) = (f32::from(size.width), f32::from(size.height));
    if width < SIDE_MIN_WIDTH {
        return None;
    }
    // The column is centred in the height above the transport row.
    let top = (height - ROW_HEIGHT - (COVER + UNDER_COVER)) / 2.0;
    Some(Bounds::new(gpui::point(px(edge_pad(width)), px(top)), gpui::size(px(COVER), px(COVER))))
}
/// Width of the column of what plays next.
const UP_NEXT_WIDTH: f32 = 290.0;
/// How many of the next tracks it lists at most.
const UP_NEXT_ROWS: usize = 8;

/// The track shown on the screen.
#[derive(Clone)]
pub struct ScreenTrack {
    /// The track title.
    pub title: SharedString,
    /// The artist.
    pub artist: SharedString,
    /// The line under the artist, such as `Album · 1990`.
    pub album: SharedString,
    /// The format, such as `Opus 48 kHz 156 kbps`; empty hides it.
    pub format: SharedString,
    /// The cover's colours, shown until the cover arrives.
    pub colors: CoverColors,
    /// The cover.
    pub cover: Option<Arc<RenderImage>>,
    /// The duration in seconds; zero when unknown.
    pub duration: f32,
}

/// A track that plays after the current one.
#[derive(Clone, Debug, PartialEq)]
pub struct UpNextTrack {
    /// The title.
    pub title: SharedString,
    /// The artist, or the album.
    pub detail: SharedString,
    /// The duration as shown.
    pub duration: SharedString,
}

/// The full-screen lyrics view.
pub struct LyricsScreen {
    focus: FocusHandle,
    track: Option<ScreenTrack>,
    /// The cover: a new one fades in over the old one, the same one stays.
    cover: Layers<CoverPicture>,
    /// The title, the artist and the album line: each that differs fades out, then in.
    title: Swap<SharedString>,
    artist: Swap<SharedString>,
    album: Swap<SharedString>,
    lyrics: Entity<LyricsView>,
    visual: Entity<LyricsVisualView>,
    waveform: Entity<Waveform>,
    playing: bool,
    position: f32,
    format_shown: bool,
    up_next: Vec<UpNextTrack>,
    /// The quiet line shown where the lyrics would be, such as `No lyrics`.
    lyrics_note: Option<SharedString>,
    /// When that line appeared: it fades in from then.
    note_since: Time,
    /// A note at the top right, such as the lyrics offset.
    note: SharedString,
}

impl EventEmitter<PlayerBarEvent> for LyricsScreen {}

impl Focusable for LyricsScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl LyricsScreen {
    /// The key context of the screen.
    pub const KEY_CONTEXT: &'static str = "LyricsScreen";

    /// A screen showing `lyrics`, a lyrics view in [`crate::lyrics::LyricsStyle::full_screen`].
    pub fn new(lyrics: Entity<LyricsView>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        let waveform = cx.new(Waveform::new);
        cx.subscribe(&waveform, |this, _, event: &WaveformEvent, cx| match event {
            WaveformEvent::Hover(_) | WaveformEvent::Scrub(_) => cx.notify(),
            WaveformEvent::Seek(at) => {
                let duration = this.track.as_ref().map_or(0.0, |track| track.duration);
                if let Some(position) = seek_position(*at, duration) {
                    this.position = position;
                    cx.emit(PlayerBarEvent::Seek(position));
                }
                cx.notify();
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            track: None,
            cover: Layers::new(),
            title: Swap::new(SharedString::default()),
            artist: Swap::new(SharedString::default()),
            album: Swap::new(SharedString::default()),
            lyrics,
            visual: cx.new(LyricsVisualView::new),
            waveform,
            playing: false,
            position: 0.0,
            format_shown: false,
            up_next: Vec::new(),
            lyrics_note: None,
            note_since: Time(0.0),
            note: SharedString::default(),
        }
    }

    /// Shows another track, or nothing: a new cover fades in over the old one (the
    /// same cover stays), the texts that differ fade out and then in. The waveform is
    /// cleared until [`LyricsScreen::set_peaks`].
    pub fn set_track(&mut self, track: Option<ScreenTrack>, cx: &mut Context<Self>) {
        ImageStore::track_option(cx, track.as_ref().and_then(|track| track.cover.as_ref()));
        let clock = Clock::global(cx);
        match &track {
            Some(track) => {
                fades::show_cover(&mut self.cover, CoverPicture::new(track.cover.clone(), track.colors.primary), clock);
            }
            None => self.cover.clear(clock.now(), Motion::TRACK_CHANGE, clock),
        }
        let text = |pick: fn(&ScreenTrack) -> &SharedString| track.as_ref().map(pick).cloned().unwrap_or_default();
        self.title.set(text(|track| &track.title), |a, b| a == b, clock);
        self.artist.set(text(|track| &track.artist), |a, b| a == b, clock);
        self.album.set(text(|track| &track.album), |a, b| a == b, clock);
        self.track = track;
        self.position = 0.0;
        self.waveform.update(cx, |waveform, cx| {
            waveform.set_peaks(Arc::from(Vec::new()), cx);
            waveform.set_progress(0.0, cx);
        });
        cx.notify();
    }

    /// The cover of the shown track.
    pub fn cover(&self) -> Option<Arc<RenderImage>> {
        self.track.as_ref().and_then(|track| track.cover.clone())
    }

    /// Gives the shown track its cover and the colours measured from it.
    pub fn set_cover(&mut self, cover: Option<Arc<RenderImage>>, colors: CoverColors, cx: &mut Context<Self>) {
        ImageStore::track_option(cx, cover.as_ref());
        if let Some(track) = &mut self.track {
            track.cover = cover.clone();
            track.colors = colors;
            fades::show_cover(&mut self.cover, CoverPicture::new(cover, colors.primary), Clock::global(cx));
            cx.notify();
        }
    }

    /// Shows or hides the format of the track in the transport row.
    pub fn set_format_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.format_shown != shown {
            self.format_shown = shown;
            cx.notify();
        }
    }

    /// Lists the tracks that play next, in order; the screen shows the first few in a
    /// column at the right where the window has room for it.
    pub fn set_up_next(&mut self, tracks: Vec<UpNextTrack>, cx: &mut Context<Self>) {
        if self.up_next != tracks {
            self.up_next = tracks;
            cx.notify();
        }
    }

    /// Shows a quiet line where the lyrics would be, such as `No lyrics`, or none.
    pub fn set_lyrics_note(&mut self, note: Option<SharedString>, cx: &mut Context<Self>) {
        if self.lyrics_note != note {
            if self.lyrics_note.is_none() {
                self.note_since = Clock::global(cx).now();
            }
            self.lyrics_note = note;
            cx.notify();
        }
    }

    /// Sets the waveform peaks of the shown track, each from 0 to 1.
    pub fn set_peaks(&mut self, peaks: Arc<[f32]>, cx: &mut Context<Self>) {
        self.waveform.update(cx, |waveform, cx| waveform.set_peaks(peaks, cx));
    }

    /// Shows the loudness of the track in the waveform, or a plain row of dots.
    pub fn set_waveform_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.waveform.update(cx, |waveform, cx| waveform.set_shape_enabled(enabled, cx));
    }

    /// The visual behind the lyrics.
    pub fn visual(&self, cx: &App) -> LyricsVisual {
        self.visual.read(cx).visual()
    }

    /// Shows another visual behind the lyrics.
    pub fn set_visual(&mut self, visual: LyricsVisual, cx: &mut Context<Self>) {
        self.visual.update(cx, |view, cx| view.set_visual(visual, cx));
    }

    /// Shows the pause symbol (`true`) or the play symbol.
    pub fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        if self.playing != playing {
            self.playing = playing;
            cx.notify();
        }
    }

    /// Follows the playback position, in seconds. Repaints only when the shown
    /// second or the lit edge of the waveform changes.
    pub fn set_position(&mut self, position: f32, cx: &mut Context<Self>) {
        let position = if position.is_finite() { position.max(0.0) } else { 0.0 };
        let duration = self.track.as_ref().map_or(0.0, |track| track.duration);
        let second_changed = position.floor() != self.position.floor();
        self.position = position;
        let progress = if duration > 0.0 { position / duration } else { 0.0 };
        self.waveform.update(cx, |waveform, cx| waveform.set_progress(progress, cx));
        if second_changed {
            cx.notify();
        }
    }

    /// Sets the note at the top right, such as `offset +200 ms`; empty hides it.
    pub fn set_note(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        let note = note.into();
        if self.note != note {
            self.note = note;
            cx.notify();
        }
    }

    /// The cover and the text of the track in the column at the left, `pad` from the
    /// window's edge. A new cover fades in over the old one; each text that changed
    /// fades out, then in.
    fn side(&mut self, pad: f32, frame: &Frame) -> AnyElement {
        let palette = &frame.palette;
        let now = frame.now;
        let corner = px(18.0);
        // The shadow is drawn once around the pictures, so that it does not darken
        // while one cover fades in over another.
        let presence = self.cover.presence(now);
        let mut cover = div()
            .size(px(COVER))
            .flex_none()
            .relative()
            .rounded(corner)
            .shadow(theme::drop_shadow(40.0, 90.0, -30.0, 0.9))
            .opacity(presence);
        for (picture, opacity) in self.cover.frame(now) {
            cover = cover.child(cover_layer(picture, COVER, corner, opacity / presence.max(1e-3)));
        }
        let line = |swap: &mut Swap<SharedString>, color: gpui::Rgba| {
            let mut row = div().w(px(COVER)).h(px(22.0)).relative().text_color(color);
            for text in swap.frame(now) {
                row = row.child(div().absolute().inset_0().truncate().opacity(text.opacity).child(text.value.clone()));
            }
            row
        };
        let mut title = div()
            .mt(px(30.0))
            .w(px(COVER))
            .h(px(40.0))
            .relative()
            .font_family(frame.display_font.clone())
            .font_weight(FontWeight::BOLD)
            .text_size(px(32.0))
            .line_height(px(40.0));
        for text in self.title.frame(now) {
            title = title.child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(text.opacity)
                    .child(marquee(("screen-title", text.key), text.value.clone())),
            );
        }
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(pad))
            .right_0()
            .flex()
            .flex_col()
            .justify_center()
            .child(cover)
            .child(title)
            .child(
                div()
                    .mt(px(8.0))
                    .text_size(px(16.0))
                    .line_height(px(22.0))
                    .child(line(&mut self.artist, palette.text_2)),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .text_size(px(16.0))
                    .line_height(px(22.0))
                    .child(line(&mut self.album, palette.text_3)),
            )
            .into_any_element()
    }

    /// The column of what plays next.
    fn up_next_column(&self, frame: &Frame) -> AnyElement {
        let palette = &frame.palette;
        div()
            .w(px(UP_NEXT_WIDTH))
            .flex_none()
            .h_full()
            .pr(px(40.0))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(4.0))
            .child(
                div()
                    .pb(px(10.0))
                    .text_size(px(text::TINY.size))
                    .line_height(px(text::TINY.line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_3)
                    .child("UP NEXT"),
            )
            .children(self.up_next.iter().take(UP_NEXT_ROWS).enumerate().map(|(index, track)| {
                // The tracks further down fade a little: the next one matters most.
                let fade = 1.0 - index as f32 * 0.07;
                div()
                    .py(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .opacity(fade)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(text::BODY.size + 1.0))
                                    .line_height(px(19.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if index == 0 { palette.text } else { palette.text_2 })
                                    .truncate()
                                    .child(track.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(text::SMALL.size))
                                    .line_height(px(text::SMALL.line))
                                    .text_color(palette.text_3)
                                    .truncate()
                                    .child(track.detail.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(text::SMALL.size))
                            .font_features(tabular())
                            .text_color(palette.text_4)
                            .child(track.duration.clone()),
                    )
            }))
            .into_any_element()
    }
}

impl Render for LyricsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let width = f32::from(window.viewport_size().width);
        // The cover column gives way when the window is narrow, the column of what
        // plays next before it.
        let with_side = width >= SIDE_MIN_WIDTH;
        let with_up_next = !self.up_next.is_empty() && width >= if with_side { 1560.0 } else { 1100.0 };
        let pad = edge_pad(width);
        let entity = cx.entity();
        let track = self.track.clone();
        let duration = track.as_ref().map_or(0.0, |track| track.duration);
        let now = frame.now;
        let changing = self.cover.is_animating(now)
            || self.title.is_animating(now)
            || self.artist.is_animating(now)
            || self.album.is_animating(now);
        if changing {
            crate::debug::animate(window, cx, "full-screen lyrics track change");
        }

        let side = with_side
            .then(|| div().w(px(COVER + 84.0 + pad)).flex_none().h_full().relative().child(self.side(pad, &frame)));

        let pointer = self.waveform.read(cx).pointer_position();
        let elapsed = match pointer {
            Some(at) => format::position(at * duration),
            None => format::position(self.position),
        };
        let time = |label: String, color: gpui::Rgba| {
            div()
                .flex_none()
                .text_size(px(text::SMALL.size))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular())
                .text_color(color)
                .child(label)
        };
        let format_line = track
            .as_ref()
            .map(|track| track.format.clone())
            .filter(|format| self.format_shown && width >= 900.0 && !format.is_empty());
        let row = div()
            .h(px(ROW_HEIGHT))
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
            .child(time(elapsed, if pointer.is_some() { palette.accent_soft } else { palette.text }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(40.0))
                    .child(self.waveform.clone().cached(StyleRefinement::default().size_full())),
            )
            .child(time(format::duration(duration), palette.text_3))
            .when_some(format_line, |row, format| {
                row.child(
                    div()
                        .flex_none()
                        .ml(px(14.0))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_3)
                        .child(SharedString::from(format.to_uppercase())),
                )
            });

        let lyrics_column = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .pr(px(if with_side && !with_up_next { 110.0 } else { 20.0 }))
            .child(self.lyrics.clone().cached(StyleRefinement::default().size_full()))
            // Set like the current line of the lyrics it stands for, in the middle of
            // their column, fading in softly.
            .when_some(self.lyrics_note.clone(), |column, note| {
                let shown = (frame.now.since(self.note_since) / Motion::NOTE.seconds).min(1.0);
                if shown < 1.0 {
                    crate::debug::animate(window, cx, "full-screen lyrics note");
                }
                let fonts = (frame.font.clone(), frame.display_font.clone());
                column.child(
                    lyrics_note(note, LyricsStyle::full_screen(), width, palette.text, fonts)
                        .opacity(Motion::NOTE.easing.apply(shown)),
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
            .bg(linear_gradient(
                100.0,
                linear_color_stop(palette.black(0.0), 0.0),
                linear_color_stop(palette.black(0.3), 1.0),
            ))
            .child(self.visual.clone().cached(StyleRefinement::default().absolute().inset_0()))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .children(side)
                    .child(lyrics_column)
                    .when(with_up_next, |content| content.child(self.up_next_column(&frame))),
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
                    .when(!self.note.is_empty(), |notes| notes.child(self.note.clone()))
                    .child(div().flex().items_center().gap(px(6.0)).child(Kbd::new("esc")).child("back")),
            )
    }
}
