//! Full-screen lyrics: the cover with the track on the left, the song as a column of
//! large lines on the right, and a slim transport row with the waveform below.
//!
//! The view is laid over the whole window ([`crate::shell::Shell::set_overlay`]). It is
//! told the track, the position and the waveform like the player bar, shows a
//! [`LyricsView`] the owner feeds, and reports what the user asks for as
//! [`PlayerBarEvent`]s.

use std::sync::Arc;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, ObjectFit, RenderImage, SharedString,
    StyleRefinement, Window, div, img, linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::{
    controls::Kbd,
    format,
    images::ImageStore,
    lyrics::LyricsView,
    player_bar::{PlayerBarEvent, seek_position, transport_row},
    theme::{self, Frame, Theme, tabular, text},
    tint::{CoverColors, placeholder},
    waveform::{Waveform, WaveformEvent},
};

/// Side of the cover.
const COVER: f32 = 380.0;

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

/// The full-screen lyrics view.
pub struct LyricsScreen {
    focus: FocusHandle,
    track: Option<ScreenTrack>,
    lyrics: Entity<LyricsView>,
    waveform: Entity<Waveform>,
    playing: bool,
    position: f32,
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
            lyrics,
            waveform,
            playing: false,
            position: 0.0,
            note: SharedString::default(),
        }
    }

    /// Shows another track, or nothing. The waveform is cleared until
    /// [`LyricsScreen::set_peaks`].
    pub fn set_track(&mut self, track: Option<ScreenTrack>, cx: &mut Context<Self>) {
        ImageStore::track_option(cx, track.as_ref().and_then(|track| track.cover.as_ref()));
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
            track.cover = cover;
            track.colors = colors;
            cx.notify();
        }
    }

    /// Changes the format line of the shown track; empty hides it.
    pub fn set_format(&mut self, format: impl Into<SharedString>, cx: &mut Context<Self>) {
        if let Some(track) = &mut self.track {
            track.format = format.into();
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
        let track = self.track.clone();
        let duration = track.as_ref().map_or(0.0, |track| track.duration);

        let side = track.as_ref().filter(|_| with_side).map(|track| {
            let mut cover = div()
                .size(px(COVER))
                .flex_none()
                .rounded(px(18.0))
                .bg(placeholder(track.colors.primary))
                .shadow(theme::drop_shadow(40.0, 90.0, -30.0, 0.9));
            if let Some(image) = &track.cover {
                cover = cover.child(img(image.clone()).size(px(COVER)).rounded(px(18.0)).object_fit(ObjectFit::Cover));
            }
            div()
                .w(px(COVER + 84.0 + pad))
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
                        .w(px(COVER))
                        .font_family(frame.display_font.clone())
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(32.0))
                        .line_height(px(38.0))
                        .line_clamp(2)
                        .child(track.title.clone()),
                )
                .child(
                    div()
                        .mt(px(8.0))
                        .w(px(COVER))
                        .text_size(px(16.0))
                        .line_height(px(22.0))
                        .text_color(palette.text_2)
                        .truncate()
                        .child(track.artist.clone()),
                )
                .child(
                    div()
                        .mt(px(2.0))
                        .w(px(COVER))
                        .text_size(px(16.0))
                        .line_height(px(22.0))
                        .text_color(palette.text_3)
                        .truncate()
                        .child(track.album.clone()),
                )
        });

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
        let format_line =
            track.as_ref().map(|track| track.format.clone()).filter(|format| width >= 900.0 && !format.is_empty());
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
            .child(
                div().flex_1().min_h_0().flex().children(side).child(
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
                    .when(!self.note.is_empty(), |notes| notes.child(self.note.clone()))
                    .child(div().flex().items_center().gap(px(6.0)).child(Kbd::new("esc")).child("back")),
            )
    }
}
