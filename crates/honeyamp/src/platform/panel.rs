//! The panel that a left click on the menu bar icon (macOS) or the tray icon (Linux)
//! opens: the cover, the track, play/pause, previous and next, the seek bar (the
//! track's waveform with the played part lit, as in the main window; a click or a drag
//! on it seeks) and the track that comes next, on a dark rounded panel tinted by the
//! cover.
//!
//! Like the search popup it is a window of its own, created when shown and removed
//! when hidden: a frameless panel under the menu bar icon on macOS and above the tray
//! icon on Windows, a layer-shell overlay in the top-right corner on Wayland, an
//! undecorated window there on X11.
//! It goes away on Escape, when it loses the keyboard, or with another click on the
//! icon. What it shows comes from [`media`]; what it does goes to the dispatcher.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, DisplayId, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent, ObjectFit, Pixels, Rgba,
    SharedString, Task, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions, div, img, linear_color_stop, linear_gradient, point, prelude::*, px, size,
};
use honeyamp_core::command::{Change, Command};
use honeyamp_i18n::tr;
use honeyamp_ui::context_menu::ContextMenu;
use honeyamp_ui::fades::{self, ChangingLabel, CoverPicture, Layers};
use honeyamp_ui::format;
use honeyamp_ui::icon::{Icon, icon};
use honeyamp_ui::motion::{Clock, Motion, Tween};
use honeyamp_ui::now_playing::{LINK_PAD, LinkHandler, TrackLink, link_row};
use honeyamp_ui::player_bar::{PlayerBarEvent, elapsed_width, transport_row};
use honeyamp_ui::spectrum;
use honeyamp_ui::theme::{self, Frame, radius, tabular, text};
use honeyamp_ui::tint::{CoverGlide, PanelColors, Rgb, mix};
use honeyamp_ui::waveform::{Waveform, WaveformEvent};

use crate::app::APP_ID;
use crate::dispatch::{self, Action, Origin};
use crate::log;
use crate::platform::media::{self, Media, NowShowing};
use crate::platform::remote::Status;

/// The panel's size in logical pixels.
const PANEL_WIDTH: f32 = 320.0;
const PANEL_HEIGHT: f32 = 262.0;
/// The panel's padding left and right.
const PADDING_X: f32 = 18.0;
/// The gap between the menu bar icon and the panel, and between the panel and the
/// edges of the screen.
const GAP: f32 = 6.0;
const SCREEN_EDGE: f32 = 8.0;
/// The gap between the taskbar and the panel on Windows, as between the taskbar and
/// the system's own flyouts.
const FLYOUT_GAP: f32 = 12.0;
/// The panel's drop shadow: how far down it falls, its blur, how far its shape is
/// inset from the panel's edges, and its opacity. GPUI's blur radius is the standard
/// deviation of the Gaussian (half the CSS blur): the shadow fades over three blur
/// radii past its shape.
const SHADOW_Y: f32 = 16.0;
const SHADOW_BLUR: f32 = 14.0;
const SHADOW_INSET: f32 = 13.0;
const SHADOW_ALPHA: f32 = 0.5;
/// How far past the panel's edges the shadow still shows: at two and a half blur
/// radii past its shape it is below one 255th.
const SHADOW_REACH: f32 = 2.5 * SHADOW_BLUR - SHADOW_INSET;
/// Transparent room around the panel inside its window, for all of its shadow: left
/// and right, above, below. Cut short by the window's edges, a soft shadow ends in a
/// visible rectangle with square corners. Above, the window ends at the menu bar.
const MARGIN_X: f32 = SHADOW_REACH;
const MARGIN_TOP: f32 = GAP;
const MARGIN_BOTTOM: f32 = SHADOW_REACH + SHADOW_Y;
const _: () = assert!(SHADOW_REACH - SHADOW_Y <= MARGIN_TOP, "the shadow must not reach above the window");
/// The height of the seek bar: its tallest bar.
const SEEK_BAR: f32 = 28.0;
/// The cover's side.
const COVER: f32 = 64.0;
/// The size of the spectrum beside the transport.
const SPECTRUM_WIDTH: f32 = 44.0;
const SPECTRUM_HEIGHT: f32 = 18.0;
/// Minimum interval between pixel updates, apart from whole-second boundaries.
const TICK_MIN: Duration = Duration::from_millis(250);

/// Keep both time readings on the same second. For long tracks the next
/// second arrives before a whole pixel of the waveform has played.
fn tick_delay(now: &NowShowing) -> Option<Duration> {
    // External devices report their own time. The Media observer handles each change.
    let tempo = now.running_tempo?;
    let position = now.position;
    let duration = now.track.as_ref()?.duration.unwrap_or_default();
    // The local estimate can reach the end before the decoder. Check for clock
    // corrections without repeatedly waiting for an unreachable second boundary.
    if !duration.is_zero() && position >= duration {
        return Some(Duration::from_secs(1));
    }
    let remaining = Duration::from_secs(1) - Duration::from_nanos(u64::from(position.subsec_nanos()));
    let second = remaining.div_f64(tempo);
    let step =
        if duration.is_zero() { second } else { duration.div_f64(f64::from(seek_bar_width()) * tempo).max(TICK_MIN) };
    Some(second.min(step).max(Duration::from_millis(8)))
}

fn remaining_time(position: Duration, duration: Duration) -> String {
    let total = duration.as_secs_f32().round();
    let elapsed = if position >= duration { total } else { position.as_secs() as f32 };
    format!("-{}", format::duration((total - elapsed).max(0.0)))
}

/// Where the icon that opened the panel is: its rectangle and the display it is on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Anchor {
    /// The display the icon is on.
    pub display: DisplayId,
    /// The icon's rectangle in the coordinates windows are placed in: relative to the
    /// top-left corner of its display on macOS, of the whole desktop on Windows.
    pub bounds: Bounds<Pixels>,
}

/// The root view of the panel window.
pub(crate) struct TrayPanel {
    focus: FocusHandle,
    gnome_overlay: bool,
    /// Whether the window has had the keyboard yet: it only hides on losing it once it
    /// has had it.
    was_active: bool,
    cancelled_seek: bool,
    /// Moves the played part of the seek bar on, while playing.
    tick: Option<Task<()>>,
    /// The seek bar.
    seek_bar: Entity<Waveform>,
    seek: PanelSeek,
    /// The cover: a new one fades in over the old one, the same one stays.
    cover: Layers<CoverPicture>,
    glow: Option<CoverGlide>,
    title: ChangingLabel,
    next: ChangingLabel,
    task: ChangingLabel,
    metadata: Option<(SharedString, SharedString, media::TrackLinks)>,
    artist_menu: Option<ContextMenu>,
    metadata_fade: Tween,
    presence: Tween,
    closing: Option<Task<()>>,
    _subscriptions: [gpui::Subscription; 3],
}

/// The waveform and time labels follow the same queue entry throughout a drag.
#[derive(Default)]
struct PanelSeek {
    entry: Option<u64>,
    preview: Option<f32>,
}

impl PanelSeek {
    /// Whether the waveform must discard its pointer state too.
    fn change_entry(&mut self, entry: Option<u64>) -> bool {
        if self.entry == entry {
            return false;
        }
        self.entry = entry;
        self.preview = None;
        true
    }
}

impl TrayPanel {
    fn new(gnome_overlay: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title("honeyamp");
        super::make_frameless(window, cx);
        honeyamp_ui::debug::name_window(window, cx, "panel");
        let seek_bar = cx.new(Waveform::new);
        let mut seek = PanelSeek::default();
        sync_seek_bar(&seek_bar, &mut seek, cx);
        // The spectrum beside the transport starts or settles with the music.
        spectrum::observe(cx);
        let subscriptions = [
            cx.observe_global::<Media>(|this, cx| {
                // A new state: the seek bar is timed anew.
                this.tick = None;
                sync_seek_bar(&this.seek_bar, &mut this.seek, cx);
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                crate::api::plugin_focus(window.is_window_active(), cx);
                if window.is_window_active() {
                    this.was_active = true;
                } else if this.was_active {
                    this.hide(window, cx);
                }
            }),
            cx.subscribe(&seek_bar, |this, _, event: &WaveformEvent, cx| this.on_seek_bar(*event, cx)),
        ];
        Self {
            focus: cx.focus_handle(),
            gnome_overlay,
            was_active: window.is_window_active(),
            cancelled_seek: false,
            tick: None,
            seek_bar,
            seek,
            cover: Layers::new(),
            glow: None,
            title: ChangingLabel::default(),
            next: ChangingLabel::default(),
            task: ChangingLabel::default(),
            metadata: None,
            artist_menu: None,
            metadata_fade: Tween::fixed(1.0),
            presence: Tween::window_fade(window, cx, Motion::POPUP_SHOW, |this| &mut this.presence),
            closing: None,
            _subscriptions: subscriptions,
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let native_close = crate::keyseq::pass_native_close(event, cx);
        if native_close && (event.is_held || self.closing.is_some()) {
            return;
        }
        if self.closing.is_some() {
            cx.stop_propagation();
            return;
        }
        if let Some(menu) = self.artist_menu.as_mut().filter(|menu| menu.is_open()) {
            let context = honeyamp_core::keymap::Context::Global;
            if crate::main_window::mouse::menu_key(menu, &event.keystroke, context, window, cx) {
                cx.stop_propagation();
            }
            cx.notify();
            return;
        }
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" if self.cancelled_seek => {}
            "escape" if self.seek_bar.update(cx, Waveform::cancel_drag) => {
                self.seek.preview = None;
                self.cancelled_seek = true;
                cx.notify();
            }
            "escape" => self.hide(window, cx),
            "space" => post(Command::PlayPause, cx),
            "left" => post(Command::Previous, cx),
            "right" => post(Command::Next, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(crate) fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            return;
        }
        // A maximized fallback must release the rest of the desktop immediately.
        if self.gnome_overlay {
            window.remove_window();
            return;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        self.presence = clock.tween_at(now, self.presence.value(now), 0.0, Motion::POPUP_HIDE);
        let delay = Duration::from_secs_f32(Motion::POPUP_HIDE.seconds * clock.time_scale());
        self.tick = None;
        self.seek_bar.update(cx, |bar, cx| bar.cancel_pointer(cx));
        self.closing = Some(cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(delay).await;
            cx.update(|window, _| window.remove_window()).ok();
        }));
        cx.notify();
    }

    /// Keep the seek bar and clocks current without a continuous redraw.
    fn schedule_tick(&mut self, now: &NowShowing, cx: &mut Context<Self>) {
        if self.tick.is_some() || self.closing.is_some() {
            return;
        }
        let Some(delay) = tick_delay(now) else { return };
        self.tick = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                this.tick = None;
                sync_seek_bar(&this.seek_bar, &mut this.seek, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Follows the seek bar: while it is dragged the times show where the seek goes,
    /// and a click or the end of a drag seeks there.
    fn on_seek_bar(&mut self, event: WaveformEvent, cx: &mut Context<Self>) {
        match event {
            WaveformEvent::Scrub(at) => self.seek.preview = Some(at),
            WaveformEvent::Seek(at) => {
                self.seek.preview = None;
                let duration = media::now_showing(cx)
                    .and_then(|now| now.track)
                    .filter(|track| Some(track.id) == self.seek.entry)
                    .and_then(|track| track.duration);
                if let Some(duration) = duration.filter(|duration| !duration.is_zero()) {
                    let millis = (duration.as_secs_f64() * f64::from(at) * 1000.0).round() as i64;
                    post(Command::Seek(Change::To(millis)), cx);
                }
            }
            WaveformEvent::Hover(_) => {}
        }
        cx.notify();
    }
}

/// The width of the seek bar: the panel's, inside its padding.
fn seek_bar_width() -> f32 {
    PANEL_WIDTH - 2.0 * PADDING_X
}

/// Shows what plays now on the seek bar: the waveform (or a row of dots until it is
/// known, or while waveforms are turned off) and the played part.
fn sync_seek_bar(seek_bar: &Entity<Waveform>, seek: &mut PanelSeek, cx: &mut App) {
    let now = media::now_showing(cx);
    let entry = now.as_ref().and_then(|now| now.track.as_ref()).map(|track| track.id);
    let peaks = now.as_ref().and_then(|now| now.peaks.clone()).unwrap_or_else(|| Arc::from(Vec::new()));
    let shape = now.as_ref().is_none_or(|now| now.waveform_shown);
    let external = crate::api::external::snapshot(cx).is_some();
    let progress = now.as_ref().map_or(0.0, played_share);
    seek_bar.update(cx, |seek_bar, cx| {
        if seek.change_entry(entry) {
            seek_bar.cancel_pointer(cx);
        }
        let duration = now
            .as_ref()
            .and_then(|now| now.track.as_ref())
            .filter(|track| !track.sequential)
            .and_then(|track| track.duration);
        let buffered = now.as_ref().and_then(|now| now.track.as_ref()).is_some_and(|track| track.buffered);
        seek_bar.set_seek_mode(
            honeyamp_ui::waveform::SeekMode::for_track(duration.is_some_and(|length| !length.is_zero()), buffered),
            cx,
        );
        seek_bar.set_peaks(peaks, cx);
        seek_bar.set_style(honeyamp_ui::waveform::SeekStyle::for_playback(external, shape), cx);
        seek_bar.set_progress(progress, cx);
    });
}

/// How much of the current track has played, from 0 to 1; 0 without a length.
fn played_share(now: &NowShowing) -> f32 {
    match now.track.as_ref().and_then(|track| track.duration).filter(|duration| !duration.is_zero()) {
        Some(duration) => (now.position.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0),
        None => 0.0,
    }
}

impl Focusable for TrayPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TrayPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let now = media::now_showing(cx);
        if let Some(now) = &now {
            self.schedule_tick(now, cx);
        }
        let surface = Rgba { a: 1.0, ..palette.overlay };
        let playing = now.as_ref().is_some_and(|now| now.status == Status::Playing);
        let track = now.as_ref().and_then(|now| now.track.clone());

        // The glow of the cover's colours at the top, fading into the panel.
        let clock = Clock::global(cx);
        let glow = now.as_ref().and_then(|now| now.colors).map(|colors| {
            let glide = self.glow.get_or_insert_with(|| CoverGlide::new(colors));
            glide.head_for(colors, clock, frame.now);
            if glide.moving(frame.now) {
                honeyamp_ui::debug::animate(window, cx, "panel tint");
            }
            let colors = PanelColors::of(glide.at(frame.now));
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(150.0))
                .rounded_t(px(radius::CARD))
                .bg(linear_gradient(
                    90.0,
                    linear_color_stop(Rgba { a: 0.5, ..colors.start }, 0.0),
                    linear_color_stop(Rgba { a: 0.42, ..colors.end }, 1.0),
                ))
                .child(div().size_full().bg(linear_gradient(
                    180.0,
                    linear_color_stop(Rgba { a: 0.0, ..surface }, 0.0),
                    linear_color_stop(surface, 1.0),
                )))
        });

        // A new cover fades in over the old one; the same cover (the next track of the
        // album) stays as it is. The panel opens with the cover already there.
        let picture = CoverPicture::new(
            now.as_ref().and_then(|now| now.cover.clone()),
            now.as_ref().and_then(|now| now.colors).map_or(Rgb::new(0, 0, 0), |colors| colors.primary),
        );
        if self.cover.top().is_none() {
            self.cover.snap(picture);
        } else {
            fades::show_cover(&mut self.cover, picture, Clock::global(cx));
        }
        if self.cover.is_animating(frame.now) {
            honeyamp_ui::debug::animate(window, cx, "panel cover");
        }
        let mut cover = div().size(px(COVER)).relative();
        for (picture, opacity) in self.cover.frame(frame.now) {
            let layer = div().absolute().inset_0().opacity(opacity);
            cover = cover.child(match &picture.image {
                Some(image) => layer
                    .child(img(image.clone()).size(px(COVER)).rounded(px(radius::COVER)).object_fit(ObjectFit::Cover)),
                // On the panel's own colour, so that the cover before does not show
                // through while it fades in.
                None => layer.rounded(px(radius::COVER)).bg(Rgba { a: 1.0, ..surface }).child(
                    div()
                        .size_full()
                        .rounded(px(radius::COVER))
                        .bg(palette.white(0.08))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::Playing, 22.0, palette.text_3)),
                ),
            });
        }
        let (title, subtitle, album): (SharedString, SharedString, SharedString) = match &track {
            Some(track) => (track.title.clone().into(), track.artist.clone().into(), track.album.clone().into()),
            None => (
                tr("ui-nothing-playing").into(),
                tr("platform-pick-an-album-in-honeyamp").into(),
                SharedString::default(),
            ),
        };
        // The track's links, as in the window's player bar: the title and the cover
        // lead to its album with the track under the cursor, each artist to the artist,
        // the album to the album and the year to the year. A click closes the panel
        // and shows the place in the main window.
        let links = now.as_ref().filter(|_| track.is_some()).map(|now| now.links.clone()).unwrap_or_default();
        // Keep links live while their text settles. Tracks on the same
        // album usually share both labels and should not pulse on every skip.
        let changed = self
            .metadata
            .as_ref()
            .is_some_and(|(artist, name, old)| artist != &subtitle || name != &album || old != &links);
        if changed {
            if let Some(menu) = &mut self.artist_menu {
                menu.close(cx);
            }
            let clock = Clock::global(cx);
            self.metadata_fade = clock.tween(self.metadata_fade.value(frame.now).min(0.7), 1.0, Motion::FADE);
        }
        if changed || self.metadata.is_none() {
            self.metadata = Some((subtitle.clone(), album.clone(), links.clone()));
        }
        let album_link = links.album_link();
        let owner = cx.entity().downgrade();
        let on_link: LinkHandler = Rc::new(move |link, window, cx| {
            cx.stop_propagation();
            owner
                .update(cx, |panel, cx| match link {
                    TrackLink::Follow(id) => {
                        dispatch::post(Action::FollowLink(id), Origin::Tray, cx);
                        panel.hide(window, cx);
                    }
                    TrackLink::Artists(menu) => {
                        menu.present(&mut panel.artist_menu, cx);
                        cx.notify();
                    }
                })
                .ok();
        });
        self.title.set(title, Clock::global(cx));
        let (heading, amount) = honeyamp_ui::controls::hover_surface("panel-title", window, cx, |_, _, _| {});
        let title = heading
            .truncate()
            .font_family(frame.display_font.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(text::TITLE.size))
            .line_height(px(text::TITLE.line))
            .child(self.title.element(frame.now))
            .when_some(album_link, |title, link| {
                let on_link = on_link.clone();
                // A pill on hover as the links beside it have, reaching past the text.
                title
                    .px(px(LINK_PAD))
                    .mx(px(-LINK_PAD))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .bg(palette.white(0.12 * amount))
                    .on_click(move |_, window, cx| on_link(TrackLink::Follow(link), window, cx))
            });
        let artists = if links.artists.is_empty() {
            div().truncate().child(subtitle)
        } else {
            link_row(
                "panel-artist",
                honeyamp_ui::now_playing::LinkLine::Artists,
                &links.artists,
                0,
                None,
                Some(on_link.clone()),
                &palette,
            )
        };
        let has_album = !album.is_empty() || !links.album.is_empty();
        let album = if links.album.is_empty() {
            div().truncate().child(album)
        } else {
            link_row(
                "panel-album",
                honeyamp_ui::now_playing::LinkLine::Album,
                &links.album,
                0,
                None,
                Some(on_link.clone()),
                &palette,
            )
        };
        let cover = div()
            .id("panel-cover")
            .flex_none()
            .shadow(theme::drop_shadow(6.0, 16.0, 0.0, 0.4))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                match album_link {
                    Some(link) => dispatch::post(Action::FollowLink(link), Origin::Tray, cx),
                    None => post(Command::ShowWindow, cx),
                }
                this.hide(window, cx);
            }))
            .child(cover);
        let heading = div()
            .id("panel-track")
            .flex()
            .items_center()
            .gap(px(14.0))
            .cursor_pointer()
            // Beside the links, the heading brings the window forward as it is.
            .on_click(cx.listener(|this, _, window, cx| {
                post(Command::ShowWindow, cx);
                this.hide(window, cx);
            }))
            .child(cover)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(title)
                    .child(
                        artists
                            .opacity(self.metadata_fade.value(frame.now))
                            .text_size(px(text::SMALL.size))
                            .line_height(px(text::SMALL.line))
                            .text_color(palette.text_2),
                    )
                    .when(has_album, |column| {
                        column.child(
                            album
                                .opacity(self.metadata_fade.value(frame.now))
                                .text_size(px(text::SMALL.size))
                                .line_height(px(text::SMALL.line))
                                .text_color(palette.text_3),
                        )
                    }),
            );

        let (mut position, duration) = match (&now, &track) {
            (Some(now), Some(track)) => (now.position, track.duration),
            _ => (Duration::ZERO, None),
        };
        let seekable = duration.filter(|duration| !duration.is_zero());
        if seekable.is_none() {
            self.seek.preview = None;
        }
        // As in the player bar, both hovering and scrubbing preview the seek.
        let preview = self.seek.preview.or_else(|| self.seek_bar.read(cx).pointer_position());
        if let (Some(at), Some(duration)) = (preview, seekable) {
            position = duration.mul_f32(at);
        }
        let seek_bar = div().w(px(seek_bar_width())).h(px(SEEK_BAR)).child(self.seek_bar.clone());
        let elapsed = if track.is_some() { format::position(position.as_secs_f32()) } else { String::new() };
        let remaining = duration.map(|duration| remaining_time(position, duration)).unwrap_or_default();
        let total = format::duration(duration.unwrap_or_default().as_secs_f32()).into();
        let width = elapsed_width(&total, &frame.font, text::TINY.size, FontWeight::NORMAL, window);
        let times = div()
            .flex()
            .justify_between()
            .text_size(px(text::TINY.size))
            .line_height(px(text::TINY.line))
            .font_features(tabular())
            .text_color(if preview.is_some() && seekable.is_some() { palette.accent_soft } else { palette.text_3 })
            .child(div().min_w(width).text_right().child(elapsed))
            .child(remaining);

        // The player bar's spectrum, small, at the right of the transport: it moves
        // with the music while the panel is open, and stands as a row of dots paused.
        // The power saver mode takes it away, as it does the player bar's.
        let levels = (track.is_some() && honeyamp_ui::power::shows_spectrum(cx))
            .then(|| spectrum::levels(window, cx, "panel spectrum", spectrum::Pace::Marker));
        let spectrum = levels.map(|levels| {
            let (low, high) = (palette.accent, mix(palette.accent_soft, palette.white(1.0), 0.35));
            div()
                .absolute()
                .right_0()
                .top(px((44.0 - SPECTRUM_HEIGHT) / 2.0))
                .w(px(SPECTRUM_WIDTH))
                .h(px(SPECTRUM_HEIGHT))
                .child(spectrum::bars(&levels, spectrum::BANDS, low, high))
        });
        let controls = div().relative().flex().justify_center().children(spectrum).child(transport_row(
            playing,
            now.as_ref().map(|now| now.available).unwrap_or_default(),
            |event, _, cx| match event {
                PlayerBarEvent::ToggleMute => post(Command::ToggleMute, cx),
                PlayerBarEvent::Shuffle => post(Command::Shuffle(None), cx),
                PlayerBarEvent::Repeat => post(Command::Repeat(None), cx),
                PlayerBarEvent::PlayPause => post(Command::PlayPause, cx),
                PlayerBarEvent::StopExternal => post(Command::Stop, cx),
                PlayerBarEvent::Previous => post(Command::Previous, cx),
                PlayerBarEvent::Next => post(Command::Next, cx),
                PlayerBarEvent::Seek(_)
                | PlayerBarEvent::Volume(_)
                | PlayerBarEvent::ShowTrack
                | PlayerBarEvent::TrackMenu(_)
                | PlayerBarEvent::ShowScreen => {}
            },
            window,
            cx,
        ));

        let next = now.as_ref().and_then(|now| now.next.clone());
        // Work running in the background, the same as the main window's chip says, at
        // the right of the heading.
        let task = now.as_ref().and_then(|now| now.task.clone());
        let clock = Clock::global(cx);
        self.task.set(task.unwrap_or_default(), clock);
        self.next.set(
            match &next {
                Some(next) if next.artist.is_empty() => next.title.clone(),
                Some(next) => format!("{} · {}", next.title, next.artist).into(),
                None => SharedString::from(tr("platform-nothing-after-this-track")),
            },
            clock,
        );
        if !self.presence.done(frame.now)
            || !self.metadata_fade.done(frame.now)
            || [&self.title, &self.task, &self.next].iter().any(|label| label.is_animating(frame.now))
        {
            honeyamp_ui::debug::animate(window, cx, "tray panel");
        }
        let up_next = div()
            .flex()
            .flex_col()
            .pt(px(10.0))
            .border_t_1()
            .border_color(palette.white(0.09))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(10.0))
                    .text_size(px(text::TINY.size))
                    .line_height(px(text::TINY.line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_3)
                    .child(div().flex_none().child(tr("ui-up-next")))
                    .child(div().min_w_0().truncate().font_features(tabular()).child(self.task.element(frame.now))),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(text::BODY.size))
                    .line_height(px(text::BODY.line))
                    .text_color(if next.is_some() { palette.text_2 } else { palette.text_3 })
                    .child(self.next.element(frame.now)),
            );

        let backing = honeyamp_ui::shell::popup_backing(window, cx);
        let panel = div()
            .id("tray-panel")
            .opacity(self.presence.value(frame.now))
            .occlude()
            .relative()
            .w(px(PANEL_WIDTH))
            .h(px(PANEL_HEIGHT))
            .flex()
            .flex_col()
            .px(px(PADDING_X))
            .pt(px(16.0))
            .pb(px(14.0))
            .rounded(px(radius::CARD))
            .bg(surface)
            .border_1()
            .border_color(palette.white(0.12))
            .overflow_hidden()
            .shadow(theme::drop_shadow(SHADOW_Y, SHADOW_BLUR, -SHADOW_INSET, SHADOW_ALPHA))
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .children(glow)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(heading)
                    .child(div().flex().flex_col().mt(px(10.0)).gap(px(4.0)).child(seek_bar).child(times))
                    .child(div().mt(px(8.0)).child(controls))
                    .child(div().mt_auto().child(up_next)),
            );

        let menu = ContextMenu::frame(&mut self.artist_menu, frame.now).map(|menu| {
            menu.on_dismiss(cx.listener(|this, (), _, cx| {
                if let Some(menu) = &mut this.artist_menu {
                    menu.close(cx);
                    cx.notify();
                }
            }))
        });
        div()
            .id("tray-panel-window")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _, _| {
                if event.keystroke.key == "escape" {
                    this.cancelled_seek = false;
                }
            }))
            // A click beside the panel closes it, as one outside the window would.
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, cx| this.hide(window, cx)))
            .size_full()
            .when_some(backing, |root, tint| root.bg(tint))
            .pt(px(if backing.is_some() { MARGIN_X } else { MARGIN_TOP }))
            .px(px(MARGIN_X))
            .when(self.gnome_overlay, |root| root.flex().flex_col().items_end())
            .child(crate::volume_buttons::listen(window, cx))
            .child(panel)
            .children(menu)
            .when(self.closing.is_some(), |root| root.child(div().absolute().inset_0().occlude()))
    }
}

/// Posts a command to the dispatcher, from the panel.
fn post(command: Command, cx: &mut App) {
    dispatch::post(Action::Command(command), Origin::Tray, cx);
}

/// The size of the panel's window, shadow room included.
fn window_size() -> gpui::Size<Pixels> {
    size(px(PANEL_WIDTH + 2.0 * MARGIN_X), px(PANEL_HEIGHT + MARGIN_TOP + MARGIN_BOTTOM))
}

/// Where the panel's window goes for an icon at `icon` on a display of
/// `display_width`: centred under the icon, kept on the display.
fn window_bounds_under(icon: Bounds<Pixels>, display_width: Pixels) -> Bounds<Pixels> {
    let size = window_size();
    let centre = icon.origin.x + icon.size.width / 2.0;
    let highest = display_width - px(PANEL_WIDTH + SCREEN_EDGE);
    let left = (centre - px(PANEL_WIDTH / 2.0)).min(highest).max(px(SCREEN_EDGE));
    let top = icon.origin.y + icon.size.height + px(GAP);
    Bounds { origin: point(left - px(MARGIN_X), top - px(MARGIN_TOP)), size }
}

/// Where the panel's window goes for a notification area icon at `icon` on a display
/// whose usable part is `visible` (Windows, both in desktop coordinates): centred on
/// the icon and kept on the usable part, as the system's own flyouts are. The panel
/// stands above a taskbar at the bottom or at a side, and hangs below one at the top;
/// its shadow may fall over the taskbar.
fn window_bounds_by(icon: Bounds<Pixels>, visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = window_size();
    let centre = icon.origin.x + icon.size.width / 2.0;
    let leftmost = visible.origin.x + px(SCREEN_EDGE);
    let rightmost = visible.origin.x + visible.size.width - px(PANEL_WIDTH + SCREEN_EDGE);
    let left = (centre - px(PANEL_WIDTH / 2.0)).min(rightmost).max(leftmost);
    let visible_bottom = visible.origin.y + visible.size.height;
    let at_the_top = icon.origin.y + icon.size.height / 2.0 < visible.origin.y + visible.size.height / 2.0;
    let top = if at_the_top {
        (icon.origin.y + icon.size.height).max(visible.origin.y) + px(FLYOUT_GAP)
    } else {
        icon.origin.y.min(visible_bottom) - px(FLYOUT_GAP + PANEL_HEIGHT)
    };
    Bounds { origin: point(left - px(MARGIN_X), top - px(MARGIN_TOP)), size }
}

/// Where the panel's window goes without an icon to hang under: the top-right corner
/// of the usable part of a display, or on Windows the bottom-right one, above the
/// taskbar's notification area.
fn window_bounds_in_corner(visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = window_size();
    let right = visible.origin.x + visible.size.width;
    let top = if cfg!(windows) { visible.origin.y + visible.size.height - size.height } else { visible.origin.y };
    Bounds { origin: point(right - size.width, top), size }
}

/// Window options for the panel in a window of `kind` with these bounds.
fn options(kind: WindowKind, bounds: Bounds<Pixels>, display: Option<DisplayId>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        // Windows: hidden until activated (`open`), so that the frame the app takes away
        // first is never seen.
        show: !cfg!(windows),
        kind,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: display,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some(APP_ID.to_string()),
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

/// The ways to open the panel's window, best first, with a name for messages.
fn candidates(anchor: Option<Anchor>, cx: &App) -> Vec<(&'static str, WindowOptions)> {
    let display = anchor
        .and_then(|anchor| cx.displays().into_iter().find(|display| display.id() == anchor.display))
        .or_else(|| cx.primary_display());
    let corner = || {
        let visible = display
            .as_ref()
            .map_or(Bounds::new(point(px(0.0), px(0.0)), window_size()), |display| display.visible_bounds());
        window_bounds_in_corner(visible)
    };
    let bounds = match (&anchor, &display) {
        (Some(anchor), Some(display)) if cfg!(windows) => window_bounds_by(anchor.bounds, display.visible_bounds()),
        (Some(anchor), Some(display)) => window_bounds_under(anchor.bounds, display.bounds().size.width),
        _ => corner(),
    };
    let display_id = display.as_ref().map(|display| display.id());
    let mut candidates = Vec::new();
    // A pop-up stays out of the Dock and the taskbar (on Windows a topmost tool window).
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        candidates.push(("pop-up panel", options(WindowKind::PopUp, bounds, display_id)));
        if cfg!(target_os = "macos") {
            return candidates;
        }
    }
    #[cfg(target_os = "linux")]
    if cx.compositor_name() == "Wayland" {
        use gpui::layer_shell::{Anchor as Edge, KeyboardInteractivity, Layer, LayerShellOptions};
        let layer = WindowKind::LayerShell(LayerShellOptions {
            namespace: format!("{APP_ID}.panel"),
            layer: Layer::Overlay,
            // The window's own transparent margins keep the panel off the edges.
            anchor: Edge::TOP | Edge::RIGHT,
            // Like the search popup: a surface that may take the keyboard only on
            // demand loses it again at once on some compositors.
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
            ..Default::default()
        });
        candidates.push(("layer-shell overlay", options(layer, bounds, display_id)));
    }
    if crate::app::state(cx).gnome_overlay {
        let mut overlay = options(WindowKind::Normal, bounds, display_id);
        overlay.window_bounds = Some(WindowBounds::Maximized(bounds));
        candidates.push(("GNOME maximized overlay", overlay));
    }
    candidates.push(("undecorated window", options(WindowKind::Normal, bounds, display_id)));
    candidates
}

/// Opens the panel under `anchor` (or in the corner of the screen without one) and
/// gives it the keyboard.
pub(crate) async fn open(
    anchor: Option<Anchor>,
    activation_token: Option<&str>,
    cx: &mut gpui::AsyncApp,
) -> Result<WindowHandle<TrayPanel>, String> {
    let mut failures = Vec::new();
    for (kind, mut options) in cx.update(|cx| candidates(anchor, cx)) {
        cx.update(|cx| super::power::limit_frames(&mut options, cx));
        let gnome_overlay = matches!(options.window_bounds, Some(WindowBounds::Maximized(_)));
        match cx.open_window(options, move |window, cx| cx.new(|cx| TrayPanel::new(gnome_overlay, window, cx))).await {
            Ok(handle) => {
                if !failures.is_empty() {
                    log::info(format_args!("menu bar panel opened as {kind}; {}", failures.join("; ")));
                }
                handle
                    .update(cx, |panel, window, cx| {
                        window.focus(&panel.focus, cx);
                        super::activate_window(window, activation_token);
                    })
                    .ok();
                return Ok(handle);
            }
            Err(error) => failures.push(format!("{kind}: {error:#}")),
        }
    }
    Err(failures.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(width), px(height)) }
    }

    #[test]
    fn long_tracks_tick_each_second_and_both_labels_change_together() {
        let duration = Duration::from_millis(900_600);
        let mut now = showing(10, Some(901));
        assert_eq!(tick_delay(&now), Some(Duration::from_secs(1)));
        now.position = Duration::from_millis(8_750);
        assert_eq!(tick_delay(&now), Some(Duration::from_millis(250)));
        assert_eq!(remaining_time(Duration::from_millis(8_750), duration), "-14:53");
        assert_eq!(remaining_time(Duration::from_secs(9), duration), "-14:52");
        assert_eq!(remaining_time(duration, duration), "-0:00");
        assert_eq!(remaining_time(Duration::from_secs(902), duration), "-0:00");
    }

    #[test]
    fn the_panel_hangs_centred_under_its_icon() {
        let icon = bounds(1000.0, 0.0, 24.0, 24.0);
        let window = window_bounds_under(icon, px(1440.0));
        let panel_left = window.origin.x + px(MARGIN_X);
        assert_eq!(panel_left + px(PANEL_WIDTH / 2.0), px(1012.0), "centred");
        assert_eq!(window.origin.y + px(MARGIN_TOP), px(24.0 + GAP), "just under the menu bar");
        assert_eq!(window.size, window_size());
    }

    #[test]
    fn the_panel_stays_on_the_display() {
        let near_right = window_bounds_under(bounds(1420.0, 0.0, 20.0, 24.0), px(1440.0));
        assert_eq!(near_right.origin.x + px(MARGIN_X + PANEL_WIDTH), px(1440.0 - SCREEN_EDGE));
        let near_left = window_bounds_under(bounds(0.0, 0.0, 20.0, 24.0), px(1440.0));
        assert_eq!(near_left.origin.x + px(MARGIN_X), px(SCREEN_EDGE));
    }

    #[test]
    fn on_windows_the_panel_stands_by_the_tray_icon() {
        // A second display to the right, with the taskbar at the bottom.
        let visible = bounds(1920.0, 0.0, 1920.0, 1032.0);
        let panel = |window: Bounds<Pixels>| (window.origin.x + px(MARGIN_X), window.origin.y + px(MARGIN_TOP));
        let (left, top) = panel(window_bounds_by(bounds(3500.0, 1040.0, 24.0, 40.0), visible));
        assert_eq!(left, px(3512.0 - PANEL_WIDTH / 2.0), "centred on the icon");
        assert_eq!(top + px(PANEL_HEIGHT), px(1032.0 - FLYOUT_GAP), "above the taskbar");
        let (left, _) = panel(window_bounds_by(bounds(3820.0, 1040.0, 24.0, 40.0), visible));
        assert_eq!(left + px(PANEL_WIDTH), px(3840.0 - SCREEN_EDGE), "kept on the display");
        // The taskbar at the top.
        let (_, top) = panel(window_bounds_by(bounds(3500.0, 0.0, 24.0, 40.0), bounds(1920.0, 48.0, 1920.0, 1032.0)));
        assert_eq!(top, px(48.0 + FLYOUT_GAP), "below the taskbar");
    }

    #[test]
    fn the_shadow_fits_in_the_window() {
        // Above, the window ends where the menu bar does.
        let window = window_bounds_under(bounds(1000.0, 0.0, 24.0, 24.0), px(1440.0));
        assert_eq!(window.origin.y, px(24.0));
        let size = window_size();
        assert!(f32::from(size.width) >= PANEL_WIDTH + 2.0 * SHADOW_REACH);
        assert!(f32::from(size.height) >= PANEL_HEIGHT + MARGIN_TOP + SHADOW_REACH + SHADOW_Y);
    }

    #[test]
    fn a_seek_survives_updates_but_cannot_cross_queue_entries() {
        let mut seek = PanelSeek { entry: Some(1), preview: Some(0.75) };
        assert!(!seek.change_entry(Some(1)));
        assert_eq!(seek.preview, Some(0.75));
        assert!(seek.change_entry(Some(2)));
        assert_eq!(seek.preview, None);
        seek.preview = Some(0.5);
        assert!(seek.change_entry(None));
        assert_eq!(seek.preview, None);
    }

    fn showing(position: u64, duration: Option<u64>) -> NowShowing {
        use crate::platform::remote::Track;
        NowShowing {
            available: Default::default(),
            status: Status::Playing,
            track: Some(Track { duration: duration.map(Duration::from_secs), ..Track::default() }),
            position: Duration::from_secs(position),
            running_tempo: Some(1.0),
            next: None,
            cover: None,
            colors: None,
            peaks: None,
            waveform_shown: true,
            links: media::TrackLinks::default(),
            task: None,
        }
    }

    #[test]
    fn only_a_running_clock_needs_ticks_between_reports() {
        let mut now = showing(8, None);
        now.position = Duration::from_millis(8_999);
        assert_eq!(tick_delay(&now), Some(Duration::from_millis(8)));
        now.running_tempo = None;
        assert_eq!(tick_delay(&now), None);
        now.status = Status::Paused;
        assert_eq!(tick_delay(&now), None);
        now.running_tempo = Some(1.0);
        now.status = Status::Playing;
        now.track.as_mut().unwrap().duration = Some(now.position);
        assert_eq!(tick_delay(&now), Some(Duration::from_secs(1)));
        now.track = None;
        assert_eq!(tick_delay(&now), None);
    }

    #[test]
    fn panel_ticks_follow_media_seconds_at_the_current_tempo() {
        let mut now = showing(8, None);
        now.position = Duration::from_millis(8500);
        now.running_tempo = Some(2.0);
        assert_eq!(tick_delay(&now), Some(Duration::from_millis(250)));
        now.running_tempo = Some(0.5);
        assert_eq!(tick_delay(&now), Some(Duration::from_secs(1)));
        now.track.as_mut().unwrap().duration = Some(Duration::from_secs(10));
        assert_eq!(tick_delay(&now), Some(TICK_MIN));
    }

    #[test]
    fn the_seek_bar_shows_the_played_share_of_the_track() {
        assert_eq!(played_share(&showing(30, Some(120))), 0.25);
        assert_eq!(played_share(&showing(500, Some(120))), 1.0, "past the end");
        assert_eq!(played_share(&showing(30, None)), 0.0, "without a length");
        assert_eq!(played_share(&showing(30, Some(0))), 0.0);
    }

    #[test]
    fn without_an_icon_the_panel_takes_the_top_right_corner() {
        let window = window_bounds_in_corner(bounds(0.0, 30.0, 1920.0, 1050.0));
        assert_eq!(window.origin.x + window.size.width, px(1920.0), "at the right edge");
        if cfg!(windows) {
            assert_eq!(window.origin.y + window.size.height, px(1080.0), "above the taskbar");
        } else {
            assert_eq!(window.origin.y, px(30.0), "under the top bar");
        }
    }
}
