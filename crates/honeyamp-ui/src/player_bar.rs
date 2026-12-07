//! The player bar: what plays, the transport, the waveform seek bar, a small
//! spectrum, the format and the volume.
//!
//! The bar is told the track, the position and the spectrum levels, and reports
//! what the user asks for. It drops its less important parts as the window narrows.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FontWeight, ObjectFit, Pixels, RenderImage, Rgba,
    SharedString, StyleRefinement, Window, canvas, div, fill, img, prelude::*, px,
};

use crate::{
    album_grid::MetaPart,
    controls::Tooltip,
    format,
    icon::{Icon, icon},
    images::ImageStore,
    marquee::marquee,
    motion::{Clock, Motion, Tween},
    now_playing::{LinkHandler, link_row},
    pointer::{self, Pointer},
    shell::Obscured,
    sized::sized,
    spectrum::Spectrum,
    theme::{self, Frame, Theme, radius, tabular, text},
    tint::{CoverColors, Palette, placeholder},
    waveform::{Waveform, WaveformEvent},
};

/// Bars of the spectrum.
pub const SPECTRUM_BARS: usize = 12;

/// The track shown in the player bar.
#[derive(Clone)]
pub struct PlayerTrack {
    /// The track title.
    pub title: SharedString,
    /// The artist.
    pub artist: SharedString,
    /// The album, shown dimmer after the artist.
    pub album: SharedString,
    /// The cover.
    pub cover: Option<Arc<RenderImage>>,
    /// The cover's colours, shown until the cover arrives.
    pub colors: CoverColors,
    /// The codec, such as `Opus`.
    pub codec: SharedString,
    /// Sample rate and bitrate, such as `48 kHz · 156 kbps`.
    pub detail: SharedString,
    /// The duration in seconds.
    pub duration: f32,
    /// Whether the track has no loudness (ReplayGain) tags and plays as it is: a
    /// small mark beside the title says so.
    pub no_gain: bool,
    /// The line under the title as text and links: the artists, then the album.
    /// Empty shows the artist and the album as plain text.
    pub line: Vec<MetaPart>,
}

/// The tooltip of the mark of a track without loudness tags.
const NO_GAIN_TIP: &str = "No loudness tags: this track plays at its own volume";

/// What the user asked for in the player bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayerBarEvent {
    /// Toggle between playing and paused.
    PlayPause,
    /// Go to the previous track.
    Previous,
    /// Go to the next track.
    Next,
    /// Play from this position, in seconds.
    Seek(f32),
    /// Set the volume, from 0 to 1.
    Volume(f32),
}

/// A link under the title of the player bar was clicked: the owner's id of it
/// ([`MetaPart::link`]). The bar emits it besides its [`PlayerBarEvent`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerBarLink(pub u64);

/// The player bar view.
pub struct PlayerBar {
    track: Option<PlayerTrack>,
    /// The track before, fading out after a change.
    previous: Option<PlayerTrack>,
    change: Tween,
    playing: bool,
    position: f32,
    volume: f32,
    volume_drag: bool,
    waveform: Entity<Waveform>,
    spectrum: Entity<Spectrum>,
    spectrum_enabled: bool,
    /// Whether the last frame had room for the spectrum.
    spectrum_shown: bool,
    /// Whether the codec and the sample rate are shown.
    format_shown: bool,
    obscured: Obscured,
}

/// A duration as the bar keeps it: a positive number of seconds, or zero for
/// unknown.
fn sanitize_duration(duration: f32) -> f32 {
    if duration.is_finite() && duration > 0.0 { duration } else { 0.0 }
}

/// The position a click at `fraction` of the seek bar asks for, or `None` when the
/// duration is unknown and there is nowhere sensible to go.
///
/// ```
/// use honeyamp_ui::player_bar::seek_position;
///
/// assert_eq!(seek_position(0.5, 200.0), Some(100.0));
/// assert_eq!(seek_position(0.5, 0.0), None);
/// ```
pub fn seek_position(fraction: f32, duration: f32) -> Option<f32> {
    let duration = sanitize_duration(duration);
    if duration <= 0.0 {
        return None;
    }
    let fraction = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
    Some(fraction * duration)
}

impl EventEmitter<PlayerBarEvent> for PlayerBar {}
impl EventEmitter<PlayerBarLink> for PlayerBar {}

impl PlayerBar {
    /// An empty player bar.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        let waveform = cx.new(Waveform::new);
        cx.subscribe(&waveform, |this, _, event: &WaveformEvent, cx| match event {
            // The elapsed time shows where the pointer is.
            WaveformEvent::Hover(_) | WaveformEvent::Scrub(_) => cx.notify(),
            WaveformEvent::Seek(at) => {
                let duration = this.track.as_ref().map(|track| track.duration);
                if let Some(position) = duration.and_then(|duration| seek_position(*at, duration)) {
                    this.position = position;
                    cx.emit(PlayerBarEvent::Seek(position));
                }
                cx.notify();
            }
        })
        .detach();
        Self {
            track: None,
            previous: None,
            change: Tween::fixed(1.0),
            playing: false,
            position: 0.0,
            volume: 1.0,
            volume_drag: false,
            waveform,
            spectrum: cx.new(|cx| Spectrum::new(SPECTRUM_BARS, cx)),
            spectrum_enabled: true,
            spectrum_shown: false,
            format_shown: false,
            obscured: Obscured::default(),
        }
    }

    /// Shows or hides the format of the track (codec, sample rate, bitrate) at the
    /// right of the bar. It is hidden at first.
    pub fn set_format_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.format_shown != shown {
            self.format_shown = shown;
            cx.notify();
        }
    }

    /// Connects the bar to the [`crate::shell::Shell`] around it, which says when a
    /// view lies over the whole window and the bar is out of sight.
    pub fn set_obscured(&mut self, obscured: Obscured) {
        self.obscured = obscured;
    }

    /// Shows another track, or nothing. The waveform is cleared until the peaks of
    /// the new track arrive ([`PlayerBar::set_peaks`]). A duration that is not a
    /// positive number counts as unknown: the seek bar then does not seek.
    pub fn set_track(&mut self, track: Option<PlayerTrack>, cx: &mut Context<Self>) {
        self.previous = self.track.take();
        self.change = Clock::global(cx).tween(0.0, 1.0, Motion::TRACK_CHANGE);
        self.track = track.map(|track| PlayerTrack { duration: sanitize_duration(track.duration), ..track });
        if let Some(cover) = self.track.as_ref().and_then(|track| track.cover.as_ref()) {
            ImageStore::track(cx, cover);
        }
        self.position = 0.0;
        self.waveform.update(cx, |waveform, cx| {
            waveform.set_peaks(Arc::from(Vec::new()), cx);
            waveform.set_progress(0.0, cx);
        });
        cx.notify();
    }

    /// Sets the cover of the shown track.
    pub fn set_cover(&mut self, cover: Arc<RenderImage>, cx: &mut Context<Self>) {
        if let Some(track) = &mut self.track {
            ImageStore::track(cx, &cover);
            track.cover = Some(cover);
            cx.notify();
        }
    }

    /// Sets the waveform peaks of the shown track, each from 0 to 1.
    pub fn set_peaks(&mut self, peaks: Arc<[f32]>, cx: &mut Context<Self>) {
        self.waveform.update(cx, |waveform, cx| waveform.set_peaks(peaks, cx));
    }

    /// Shows the pause symbol (`true`) or the play symbol.
    pub fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        if self.playing != playing {
            self.playing = playing;
            cx.notify();
        }
    }

    /// Follows the playback position, in seconds. The bar repaints only when the
    /// shown time or the lit edge of the waveform changes.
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

    /// Sets the shown volume, from 0 to 1.
    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        let volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
        if self.volume != volume {
            self.volume = volume;
            cx.notify();
        }
    }

    /// Shows the loudness of the track in the seek bar, or a plain row of dots.
    pub fn set_waveform_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.waveform.update(cx, |waveform, cx| waveform.set_shape_enabled(enabled, cx));
    }

    /// Switches the spectrum on or off.
    pub fn set_spectrum_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.spectrum_enabled != enabled {
            self.spectrum_enabled = enabled;
            cx.notify();
        }
    }

    /// Whether the spectrum is on screen: switched on, with room for it in the bar,
    /// and not hidden under a view laid over the window. While it is not, there is
    /// no point in analysing audio for it.
    pub fn spectrum_visible(&self) -> bool {
        self.spectrum_enabled && self.spectrum_shown && !self.obscured.get()
    }

    /// Feeds the spectrum: one level per bar from 0 to 1, low frequencies first.
    /// Does nothing while the spectrum is not on screen.
    pub fn set_spectrum(&mut self, levels: &[f32], cx: &mut Context<Self>) {
        if self.spectrum_visible() {
            self.spectrum.update(cx, |spectrum, cx| spectrum.set_levels(levels, cx));
        }
    }

    /// The title and the line under it of a track, at `opacity`: the title scrolls
    /// when it does not fit, the artists and the album are links.
    fn track_text(
        &self,
        track: &PlayerTrack,
        id: &'static str,
        opacity: f32,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        // Only the track that stays takes clicks.
        let on_link: Option<LinkHandler> = (id == "bar-title").then(|| {
            Rc::new(move |link: u64, _: &mut Window, cx: &mut App| {
                entity.update(cx, |_, cx| cx.emit(PlayerBarLink(link)));
            }) as LinkHandler
        });
        let line = if track.line.is_empty() {
            vec![MetaPart::text(track.artist.clone()), MetaPart::text(format!(" · {}", track.album))]
        } else {
            track.line.clone()
        };
        div()
            .absolute()
            .inset_0()
            .opacity(opacity)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(text::TITLE.line))
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(text::TITLE.size))
                            .line_height(px(text::TITLE.line))
                            .child(marquee(id, track.title.clone())),
                    )
                    .when(track.no_gain, |row| row.child(no_gain_mark(palette.text_3))),
            )
            .child(
                link_row(if on_link.is_some() { "bar-link" } else { "bar-old-link" }, &line, 0, None, on_link, palette)
                    .text_size(px(text::SMALL.size))
                    .line_height(px(text::SMALL.line))
                    .text_color(palette.text_2),
            )
            .into_any_element()
    }

    fn volume_pointer(&mut self, pointer: Pointer, cx: &mut Context<Self>) {
        let at = match pointer {
            Pointer::Down(at) => {
                self.volume_drag = true;
                at
            }
            Pointer::Move { at, .. } if self.volume_drag => at,
            Pointer::Up(at) if self.volume_drag => {
                self.volume_drag = false;
                at
            }
            _ => return,
        };
        if self.volume != at {
            self.volume = at;
            cx.emit(PlayerBarEvent::Volume(at));
            cx.notify();
        }
    }

    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let width = f32::from(bounds.size.width);
        let entity: Entity<Self> = cx.entity();

        // What fits: the seek bar keeps at least a third of the width.
        let show_spectrum = self.spectrum_enabled && width >= 1180.0;
        let show_format = self.format_shown && width >= 1040.0;
        let show_volume = width >= 860.0;
        let show_title = width >= 620.0;
        let show_skip = width >= 440.0;
        self.spectrum_shown = show_spectrum;
        let now_playing_width = if width >= 1100.0 {
            272.0
        } else if show_title {
            210.0
        } else {
            78.0
        };

        let duration = self.track.as_ref().map_or(0.0, |track| track.duration);
        let pointer_at = self.waveform.read(cx).pointer_position();
        let (elapsed, elapsed_color) = match pointer_at {
            Some(at) => (format::position(at * duration), palette.accent_soft),
            None => (format::position(self.position), palette.text),
        };
        let time_chip = |label: String, color: Rgba| {
            div()
                .h(px(22.0))
                .px(px(9.0))
                .flex()
                .flex_none()
                .items_center()
                .rounded_full()
                .bg(palette.black(0.36))
                .text_size(px(11.5))
                .line_height(px(text::SMALL.line))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular())
                .text_color(color)
                .child(label)
        };

        // ---- what plays --------------------------------------------------------
        // A new track cross-fades with the one before.
        let change = self.change.value(frame.now);
        if self.change.done(frame.now) {
            self.previous = None;
        } else {
            crate::debug::animate(window, cx, "player bar track change");
        }
        let mut now_playing =
            div().w(px(now_playing_width)).flex_none().flex().items_center().gap(px(13.0)).pl(px(14.0));
        let shown: Vec<(&PlayerTrack, f32, &'static str)> = self
            .previous
            .iter()
            .map(|track| (track, 1.0 - change, "bar-previous-title"))
            .chain(self.track.iter().map(|track| (track, change, "bar-title")))
            .collect();
        if !shown.is_empty() {
            let mut covers = div().size(px(64.0)).flex_none().relative();
            let mut texts = div().flex_1().min_w_0().h(px(text::TITLE.line + text::SMALL.line)).relative();
            for (track, opacity, id) in shown {
                let mut cover = div()
                    .absolute()
                    .inset_0()
                    .rounded(px(radius::COVER))
                    .bg(placeholder(track.colors.primary))
                    .shadow(theme::drop_shadow(8.0, 20.0, -8.0, 0.8))
                    .opacity(opacity);
                if let Some(image) = &track.cover {
                    cover = cover.child(
                        img(image.clone()).size(px(64.0)).rounded(px(radius::COVER)).object_fit(ObjectFit::Cover),
                    );
                }
                covers = covers.child(cover);
                if show_title {
                    texts = texts.child(self.track_text(track, id, opacity, &palette, cx));
                }
            }
            now_playing = now_playing.child(covers);
            if show_title {
                now_playing = now_playing.child(texts);
            }
        }

        // ---- transport and seek bar --------------------------------------------
        let skip = |id: &'static str, glyph: Icon, event: PlayerBarEvent, cx: &mut Context<Self>| {
            let hover = palette.white(0.09);
            div()
                .id(id)
                .size(px(32.0))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(icon(glyph, 19.0, palette.text))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event)))
        };
        let play_hover = palette.white(0.88);
        let play = div()
            .id("play-pause")
            .size(px(54.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(palette.text)
            .shadow(theme::glow(Rgba { a: 0.55, ..palette.accent }, 30.0, -2.0))
            .cursor_pointer()
            .hover(move |style| style.bg(play_hover))
            .active(|style| style.opacity(0.85))
            .child(icon(if self.playing { Icon::Pause } else { Icon::Play }, 20.0, palette.ink))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PlayerBarEvent::PlayPause)));
        let mut transport = div().flex().flex_none().items_center().gap(px(8.0)).mr(px(8.0));
        if show_skip {
            transport = transport.child(skip("previous", Icon::Previous, PlayerBarEvent::Previous, cx));
        }
        transport = transport.child(play);
        if show_skip {
            transport = transport.child(skip("next", Icon::Next, PlayerBarEvent::Next, cx));
        }
        let seek = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.0))
            .pl(px(18.0))
            .pr(px(8.0))
            .child(transport)
            .child(time_chip(elapsed, elapsed_color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(56.0))
                    .child(self.waveform.clone().cached(StyleRefinement::default().size_full())),
            )
            .child(time_chip(format::duration(duration), palette.text_2));

        // ---- spectrum, format, volume ------------------------------------------
        let mut aux = div().flex().flex_none().items_center().gap(px(14.0)).pl(px(14.0)).pr(px(18.0));
        if show_spectrum {
            aux = aux.child(
                div()
                    .w(px(70.0))
                    .h(px(34.0))
                    .flex_none()
                    .child(self.spectrum.clone().cached(StyleRefinement::default().size_full())),
            );
        }
        if show_format && let Some(track) = &self.track {
            aux = aux.child(
                div()
                    .flex_none()
                    .w(px(118.0))
                    .text_size(px(10.0))
                    .line_height(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_features(tabular())
                    .child(
                        div()
                            .truncate()
                            .text_color(palette.text_2)
                            .child(SharedString::from(track.codec.to_uppercase())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(palette.text_3)
                            .child(SharedString::from(track.detail.to_uppercase())),
                    ),
            );
        }
        if show_volume {
            let (volume, filled, empty) = (self.volume, palette.text, palette.white(0.2));
            let slider = canvas(
                |bounds, window, _| pointer::hitbox(bounds, window),
                move |bounds: Bounds<Pixels>, hitbox, window: &mut Window, _| {
                    // A 4 px line in a taller area that is easier to hit.
                    let line = Bounds {
                        origin: gpui::point(bounds.origin.x, bounds.origin.y + (bounds.size.height - px(4.0)) / 2.0),
                        size: gpui::size(bounds.size.width, px(4.0)),
                    };
                    window.paint_quad(fill(line, empty).corner_radii(px(2.0)));
                    let mut played = line;
                    played.size.width = line.size.width * volume;
                    window.paint_quad(fill(played, filled).corner_radii(px(2.0)));
                    pointer::track(&hitbox, window, move |pointer, _, cx| {
                        entity.update(cx, |this, cx| this.volume_pointer(pointer, cx));
                    });
                },
            )
            .w(px(58.0))
            .h(px(20.0));
            aux = aux.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(7.0))
                    .cursor_pointer()
                    .child(icon(Icon::Volume, 16.0, palette.text_2))
                    .child(slider),
            );
        }

        div()
            .w(bounds.size.width)
            .h(bounds.size.height)
            .flex()
            .items_center()
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .child(now_playing)
            .child(seek)
            .child(aux)
            .into_any_element()
    }
}

impl Render for PlayerBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity: Entity<Self> = cx.entity();
        sized(move |bounds, window, cx| entity.update(cx, |this, cx| this.build(bounds, window, cx)))
    }
}

/// The small mark beside the title of a track without loudness tags, with a tooltip
/// that explains it.
fn no_gain_mark(color: Rgba) -> impl IntoElement {
    div()
        .id("no-gain")
        .flex_none()
        .size(px(14.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(color)
        .text_size(px(9.5))
        .line_height(px(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(color)
        .child("!")
        .tooltip(|_, cx| Tooltip::view(NO_GAIN_TIP, cx))
}

/// A slim transport row for views that show little else, such as full-screen
/// lyrics: the three transport buttons at a smaller size.
pub fn transport_row(
    playing: bool,
    on_event: impl Fn(PlayerBarEvent, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &App,
) -> impl IntoElement {
    let palette = crate::controls::palette(window, cx);
    let button = |id: &'static str, glyph: Icon, event: PlayerBarEvent| {
        let on_event = on_event.clone();
        div()
            .id(id)
            .size(px(30.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .child(icon(glyph, 18.0, palette.text_2))
            .on_click(move |_, window, cx| on_event(event, window, cx))
    };
    let toggle = on_event.clone();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.0))
        .child(button("row-previous", Icon::Previous, PlayerBarEvent::Previous))
        .child(
            div()
                .id("row-play-pause")
                .size(px(44.0))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(palette.text)
                .cursor_pointer()
                .child(icon(if playing { Icon::Pause } else { Icon::Play }, 18.0, palette.ink))
                .on_click(move |_, window, cx| toggle(PlayerBarEvent::PlayPause, window, cx)),
        )
        .child(button("row-next", Icon::Next, PlayerBarEvent::Next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeking_needs_a_known_duration() {
        assert_eq!(seek_position(0.25, 200.0), Some(50.0));
        assert_eq!(seek_position(1.0, 200.0), Some(200.0));
        // Out-of-range or broken fractions stay inside the track.
        assert_eq!(seek_position(1.7, 200.0), Some(200.0));
        assert_eq!(seek_position(-0.3, 200.0), Some(0.0));
        assert_eq!(seek_position(f32::NAN, 200.0), Some(0.0));
        // An unknown duration does not restart the track or hand on garbage.
        for duration in [0.0, -5.0, f32::NAN, f32::INFINITY] {
            assert_eq!(seek_position(0.5, duration), None, "{duration}");
        }
    }

    #[test]
    fn durations_are_positive_or_unknown() {
        assert_eq!(sanitize_duration(199.0), 199.0);
        assert_eq!(sanitize_duration(-1.0), 0.0);
        assert_eq!(sanitize_duration(f32::NAN), 0.0);
        assert_eq!(sanitize_duration(f32::NEG_INFINITY), 0.0);
    }
}
