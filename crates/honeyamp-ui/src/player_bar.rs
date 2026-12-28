//! The player bar: what plays, the transport, the waveform seek bar, the status of
//! long-running work ([`crate::task_chip`]), a small spectrum, the format and the
//! volume.
//!
//! The bar is told the track, the position and the spectrum levels, and reports
//! what the user asks for. It drops its less important parts as the window narrows.

mod modes;
mod transport;
pub use modes::{RepeatMode, ShuffleMode};
pub use transport::TransportAvailability;
pub(crate) use transport::{Compact, PlayMotion, RowLayout};

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FontWeight, Pixels, RenderImage, Rgba, SharedString,
    StyleRefinement, Window, canvas, div, fill, prelude::*, px,
};
use honeyamp_i18n::tr;

use crate::{
    album_grid::MetaPart,
    controls::Tooltip,
    fades::{self, ChangingLabel, CoverPicture, Layers, Swap, cover_layer},
    format,
    icon::{Icon, icon},
    images::ImageStore,
    motion::{Clock, Motion, SwipeFeedback, Time, Tween},
    now_playing::{LinkHandler, TrackLink, link_row},
    pointer::{self, Pointer},
    power,
    shell::{CoverFlight, Obscured},
    sized::sized,
    spectrum::Spectrum,
    task_chip::{CHIP_WIDTH, ChipSlot, TaskChip, chip_surface},
    theme::{self, Frame, Theme, radius, tabular, text},
    tint::{CoverColors, Palette},
    waveform::{SeekMode, Waveform, WaveformEvent},
};

/// Bars of the spectrum: one per band of the shared spectrum.
pub const SPECTRUM_BARS: usize = crate::spectrum::BANDS;
/// The spectrum's size in the bar.
const SPECTRUM_WIDTH: f32 = 70.0;
const SPECTRUM_HEIGHT: f32 = 34.0;
/// Keep the seek bar still across track changes. The longest codec label,
/// `MONKEY'S AUDIO · 24 BIT`, takes 130 px in the bundled font.
const FORMAT_WIDTH: f32 = 136.0;
/// The space between the items of the bar's right-hand group.
const AUX_GAP: f32 = 14.0;

/// The track shown in the player bar.
#[derive(Clone)]
pub struct PlayerTrack {
    /// Whether the bar can seek and when to show the new position.
    pub seek_mode: SeekMode,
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
    /// Sample rate, optional bit depth and bitrate, such as `44.1 kHz 16 bit 912 kbps`.
    pub detail: SharedString,
    /// The duration in seconds.
    pub duration: f32,
    /// Whether the track has no loudness (ReplayGain) tags and plays as it is: a
    /// small mark beside the title says so.
    pub no_gain: bool,
    /// Whether the service marks the track as explicit.
    pub explicit: bool,
    /// The line under the title as text and links: the artists, then the album.
    /// Empty shows the artist and the album as plain text.
    pub line: Vec<MetaPart>,
}

/// What the user asked for in the player bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayerBarEvent {
    /// End control of the external playback device.
    StopExternal,
    /// Open the full-screen lyrics.
    ShowScreen,
    /// Reveal the current track in its album.
    ShowTrack,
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
    /// Cycle through shuffle modes.
    Shuffle,
    /// Cycle through repeat modes.
    Repeat,
    /// Toggle mute without changing the saved volume.
    ToggleMute,
}

#[derive(Clone, PartialEq)]
struct BarTitle {
    text: SharedString,
    no_gain: bool,
    explicit: bool,
}

/// The controls supported by a connected device alongside transport.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DeviceControls {
    /// Shuffle individual tracks.
    pub shuffle: bool,
    /// Repeat all or one.
    pub repeat: bool,
    /// Adjust the device volume.
    pub volume: bool,
}

/// The player bar view.
pub struct PlayerBar {
    track: Option<PlayerTrack>,
    swipe: SwipeFeedback,
    /// The cover: a new one fades in over the old one; the same cover of the next
    /// track of the album stays as it is.
    cover: Layers<CoverPicture>,
    pub(crate) flight: CoverFlight,
    /// The title with the mark of a track without loudness tags, and the line under
    /// it: each changes in two steps (out, then in), and only when it differs.
    title: Swap<Option<BarTitle>>,
    line: Swap<Vec<MetaPart>>,
    codec: ChangingLabel,
    detail: ChangingLabel,
    playing: bool,
    restoring: bool,
    available: TransportAvailability,
    position: f32,
    time_width: Option<Tween>,
    volume: VolumeSlider,
    modes: modes::Modes,
    muted: Tween,
    waveform: Entity<Waveform>,
    spectrum: Entity<Spectrum>,
    meter_bounds: Option<Rc<Cell<Option<Bounds<Pixels>>>>>,
    spectrum_enabled: bool,
    external: Option<DeviceControls>,
    /// Whether the last frame had room for the spectrum.
    spectrum_shown: bool,
    like: Option<bool>,
    /// Whether the codec and the sample rate are shown.
    format_shown: bool,
    spectrum_reveal: Option<fades::Reveal>,
    format_reveal: Option<fades::Reveal>,
    /// The status of long-running work, while there is some.
    task: ChipSlot,
    obscured: Obscured,
}

struct VolumeSlider {
    level: Tween,
    // Keep the latest backend level while the pointer controls the display.
    reported: f32,
    drag: Option<f32>,
}

impl VolumeSlider {
    fn new() -> Self {
        Self { level: Tween::fixed(1.0), reported: 1.0, drag: None }
    }

    fn report(&mut self, volume: f32, clock: &Clock) -> bool {
        self.reported = volume;
        if self.drag.is_some() || self.level.target() == volume {
            return false;
        }
        let now = clock.now();
        self.level = if (self.level.target() - volume).abs() <= 0.005 {
            Tween::fixed(volume)
        } else {
            clock.tween_at(now, self.level.value(now), volume, Motion { seconds: 0.1, moves: true, ..Motion::FADE })
        };
        true
    }

    fn finish(&mut self, clock: &Clock) -> bool {
        if self.drag.take().is_none() {
            return false;
        }
        self.report(self.reported, clock);
        true
    }

    fn pointer(&mut self, pointer: Pointer, muted: bool, clock: &Clock) -> Option<f32> {
        let at = match pointer {
            Pointer::Down(at) => {
                self.drag = Some(at);
                if self.level.target() == at && !muted {
                    return None;
                }
                at
            }
            Pointer::Move { at, .. } | Pointer::Up { at, .. } => {
                let previous = self.drag?;
                if matches!(pointer, Pointer::Up { .. }) {
                    self.finish(clock);
                } else {
                    self.drag = Some(at);
                }
                if previous == at {
                    return None;
                }
                at
            }
        };
        // A new pointer position supersedes any earlier volume reports.
        self.reported = at;
        self.level = Tween::fixed(at);
        Some(at)
    }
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

/// Reserve space for the longest elapsed time so crossing 10:00 or 1:00:00
/// cannot shift the waveform under the pointer. The labels use tabular digits.
pub fn elapsed_width(
    total: &SharedString,
    family: &SharedString,
    size: f32,
    weight: FontWeight,
    window: &Window,
) -> Pixels {
    if total.len() <= "0:00".len() {
        return px(0.0);
    }
    time_text_width(total, family, size, weight, window)
}

fn time_text_width(
    total: &SharedString,
    family: &SharedString,
    size: f32,
    weight: FontWeight,
    window: &Window,
) -> Pixels {
    let mut run = window.text_style().to_run(total.len());
    run.font = gpui::Font { weight, features: tabular(), ..gpui::font(family.clone()) };
    window.text_system().shape_line(total.clone(), px(size), &[run], None).width.ceil()
}

/// The user clicked the heart for the playing source track.
pub struct LikePlaying;

pub(crate) fn playing_like_button<V: EventEmitter<LikePlaying> + 'static>(
    id: &'static str,
    liked: bool,
    window: &mut Window,
    cx: &mut Context<V>,
) -> gpui::Stateful<gpui::Div> {
    crate::controls::like_button(id, liked, window, cx).on_click(cx.listener(|_, _, _, cx| {
        cx.stop_propagation();
        cx.emit(LikePlaying);
    }))
}

impl EventEmitter<LikePlaying> for PlayerBar {}
impl EventEmitter<PlayerBarEvent> for PlayerBar {}
impl EventEmitter<TrackLink> for PlayerBar {}

impl PlayerBar {
    /// A connected device reports which controls it can handle.
    pub fn set_external(&mut self, external: Option<DeviceControls>, cx: &mut Context<Self>) {
        if self.external != external {
            self.external = external;
            self.cancel_pointer(cx);
            cx.notify();
        }
    }

    /// Full text of the track shown by the bar.
    pub fn track(&self) -> Option<&PlayerTrack> {
        self.track.as_ref()
    }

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
                    if this.track.as_ref().is_some_and(|track| track.seek_mode == SeekMode::Immediate) {
                        this.position = position;
                    }
                    cx.emit(PlayerBarEvent::Seek(position));
                }
                cx.notify();
            }
        })
        .detach();
        Self {
            track: None,
            swipe: SwipeFeedback::default(),
            cover: Layers::new(),
            flight: CoverFlight::default(),
            title: Swap::new(None),
            line: Swap::new(Vec::new()),
            codec: ChangingLabel::default(),
            detail: ChangingLabel::default(),
            playing: false,
            restoring: false,
            available: TransportAvailability::ALL,
            position: 0.0,
            time_width: None,
            volume: VolumeSlider::new(),
            modes: modes::Modes::default(),
            muted: Tween::fixed(0.0),
            waveform,
            spectrum: cx.new(|cx| Spectrum::new(SPECTRUM_BARS, cx)),
            meter_bounds: None,
            spectrum_enabled: true,
            external: None,
            spectrum_shown: false,
            like: None,
            format_shown: false,
            spectrum_reveal: None,
            format_reveal: None,
            task: ChipSlot::default(),
            obscured: Obscured::default(),
        }
    }

    /// Window bounds of the last rendered cover and metadata block.
    pub fn swipe_bounds(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.swipe.bounds()
    }

    /// Follows a signed horizontal drag, or settles back after release.
    pub fn set_swipe_progress(&mut self, progress: Option<f32>, cx: &mut Context<Self>) {
        if self.swipe.set_progress(progress, Clock::global(cx)) {
            cx.notify();
        }
    }

    /// Shows the status of long-running work, or takes it away; it fades in and out.
    pub fn set_task(&mut self, task: Option<TaskChip>, cx: &mut Context<Self>) {
        self.task.set(task, Clock::global(cx));
        cx.notify();
    }

    /// Show the action offered by the source of the playing track.
    pub fn set_like(&mut self, like: Option<bool>, cx: &mut Context<Self>) {
        if self.like != like {
            self.like = like;
            cx.notify();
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
        self.show_track(track, true, cx);
    }

    /// A reopened window already has a current song. Show it without a transition from idle.
    pub fn finish_track_change(&mut self, cx: &mut Context<Self>) {
        self.cover.finish();
        self.title.finish();
        self.line.finish();
        self.restoring = true;
        cx.notify();
    }

    /// Keep the playhead and any pointer interaction while tags or artwork change.
    pub fn refresh_track(&mut self, track: PlayerTrack, cx: &mut Context<Self>) {
        self.show_track(Some(track), false, cx);
    }

    fn show_track(&mut self, track: Option<PlayerTrack>, reset: bool, cx: &mut Context<Self>) {
        self.track = track.map(|track| PlayerTrack { duration: sanitize_duration(track.duration), ..track });
        if self.track.is_none() {
            self.swipe.clear();
            self.flight.bar.set(None);
        }
        let clock = Clock::global(cx);
        match &self.track {
            Some(track) => {
                let (codec, detail) = format_labels(&track.codec, &track.detail);
                self.codec.set(codec.into(), clock);
                self.detail.set(detail.into(), clock);
                ImageStore::track_option(cx, track.cover.as_ref());
                fades::show_cover(&mut self.cover, CoverPicture::new(track.cover.clone(), track.colors.primary), clock);
            }
            None => {
                self.codec = ChangingLabel::default();
                self.detail = ChangingLabel::default();
                self.cover.clear(clock.now(), Motion::TRACK_CHANGE, clock);
            }
        }
        let title = self.track.as_ref().map(|track| BarTitle {
            text: track.title.clone(),
            no_gain: track.no_gain,
            explicit: track.explicit,
        });
        self.title.set(title, |a, b| a == b, clock);
        let line = self.track.as_ref().map(line_of).unwrap_or_default();
        self.line.set(line, |a, b| !reset || same_text(a, b), clock);
        if reset {
            self.position = 0.0;
        }
        self.waveform.update(cx, |waveform, cx| {
            if reset {
                waveform.cancel_pointer(cx);
                waveform.set_peaks(Arc::from(Vec::new()), cx);
                waveform.set_progress(0.0, cx);
            }
            waveform.set_seek_mode(
                self.track.as_ref().map_or(SeekMode::Disabled, |track| track.seek_mode.with_duration(track.duration)),
                cx,
            );
        });
        cx.notify();
    }

    /// Sets the cover of the shown track.
    pub fn set_cover(&mut self, cover: Option<Arc<RenderImage>>, colors: CoverColors, cx: &mut Context<Self>) {
        if let Some(track) = &mut self.track {
            ImageStore::track_option(cx, cover.as_ref());
            track.cover = cover.clone();
            track.colors = colors;
            let picture = CoverPicture::new(cover, colors.primary);
            fades::show_cover(&mut self.cover, picture, Clock::global(cx));
            cx.notify();
        }
    }

    /// Sets the waveform peaks of the shown track, each from 0 to 1.
    pub fn set_peaks(&mut self, peaks: Arc<[f32]>, cx: &mut Context<Self>) {
        self.waveform.update(cx, |waveform, cx| waveform.set_peaks(peaks, cx));
    }

    /// Keep unavailable buttons in place without offering a click.
    pub fn set_available(&mut self, available: TransportAvailability, cx: &mut Context<Self>) {
        if self.available != available {
            self.available = available;
            cx.notify();
        }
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
        let progress = if duration > 0.0 { position / duration } else { 0.0 };
        if !self.waveform.update(cx, |waveform, cx| waveform.set_progress(progress, cx)) {
            return;
        }
        let second_changed = position.floor() != self.position.floor();
        self.position = position;
        if second_changed {
            crate::power::notify_playback(cx);
        }
    }

    /// Sets the shown volume, from 0 to 1.
    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        let volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
        if self.volume.report(volume, Clock::global(cx)) {
            cx.notify();
        }
    }

    /// Keep the slider at the saved level while the output is muted.
    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        if self.muted.target() != f32::from(muted) {
            let clock = Clock::global(cx);
            let now = clock.now();
            let from = self.muted.value(now);
            let target = f32::from(muted);
            self.muted = transport::transition(from, target, clock, now);
            cx.notify();
        }
    }

    /// Whether the output is muted.
    pub fn muted(&self) -> bool {
        self.muted.target() > 0.0
    }

    /// Shows the loudness of the track in the seek bar, dots or external playback progress.
    pub fn set_seek_style(&mut self, style: crate::waveform::SeekStyle, cx: &mut Context<Self>) {
        self.waveform.update(cx, |waveform, cx| waveform.set_style(style, cx));
    }

    /// Switches the spectrum on or off.
    pub fn set_spectrum_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.spectrum_enabled != enabled {
            self.spectrum_enabled = enabled;
            cx.notify();
        }
    }

    /// Paint the bass response beneath the cached controls.
    pub fn play_glow(&self) -> impl Fn() -> AnyElement + use<> {
        let glow = self.flight.play.clone();
        move || glow.layer().into_any_element()
    }

    /// Mount the meter beside the cached bar so a spectrum tick doesn't
    /// invalidate the title, buttons, volume and seek layout.
    pub fn spectrum_overlay(&mut self) -> impl Fn() -> AnyElement + use<> {
        let slot = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        self.meter_bounds = Some(slot.clone());
        let spectrum = self.spectrum.clone();
        move || {
            let slot = slot.clone();
            let spectrum = spectrum.clone();
            canvas(
                move |_, window, cx| {
                    let bounds = slot.get()?;
                    let mut view = spectrum.cached(StyleRefinement::default().size_full()).into_any_element();
                    view.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                    Some(view)
                },
                |_, view, window, cx| {
                    if let Some(mut view) = view {
                        view.paint(window, cx);
                    }
                },
            )
            .absolute()
            .size_full()
            .into_any_element()
        }
    }

    /// Whether the spectrum is on screen: switched on, with room for it in the bar,
    /// not hidden by the power saver (while it fades out it still is), and not hidden
    /// under a view laid over the window. It follows the shared
    /// [spectrum](crate::spectrum) only while it is.
    pub fn spectrum_visible(&self) -> bool {
        self.spectrum_enabled && self.spectrum_shown && !self.obscured.get()
    }

    /// The title of a track at `opacity`, with the mark of a track without loudness
    /// tags. Only the current title takes clicks while the previous title fades.
    fn title_text(
        title: &BarTitle,
        key: usize,
        current: bool,
        opacity: f32,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let on_link = current.then(|| {
            Rc::new(move |_: TrackLink, _: &mut Window, cx: &mut App| {
                entity.update(cx, |_, cx| cx.emit(PlayerBarEvent::ShowTrack));
            }) as LinkHandler
        });
        let parts = [MetaPart::link(title.text.clone(), 0)];
        div()
            .id(("bar-title", key))
            .absolute()
            .inset_0()
            .opacity(opacity)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                link_row("title-link", crate::now_playing::LinkLine::Bar, &parts, 0, None, on_link, palette)
                    .when(!title.explicit, |link| link.flex_1())
                    .min_w_0()
                    .h(px(text::TITLE.line))
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(text::TITLE.size))
                    .line_height(px(text::TITLE.line)),
            )
            .when(title.explicit, |row| row.child(crate::controls::explicit_badge(palette.text_2)))
            .when(title.no_gain, |row| row.child(no_gain_mark(palette.text_3)))
            .into_any_element()
    }

    /// The line under the title at `opacity`: the artists and the album as links,
    /// which only the line that stays (`current`) takes clicks on.
    fn line_text(
        line: &[MetaPart],
        current: bool,
        opacity: f32,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let on_link: Option<LinkHandler> = current.then(|| {
            Rc::new(move |link: TrackLink, _: &mut Window, cx: &mut App| {
                entity.update(cx, |_, cx| cx.emit(link));
            }) as LinkHandler
        });
        let id = if current { "bar-link" } else { "bar-old-link" };
        div()
            .absolute()
            .inset_0()
            .opacity(opacity)
            .child(
                link_row(id, crate::now_playing::LinkLine::Bar, line, 0, None, on_link, palette)
                    .text_size(px(text::SMALL.size))
                    .line_height(px(text::SMALL.line))
                    .text_color(palette.text_2),
            )
            .into_any_element()
    }

    /// Escape abandons a pending seek. Volume changes are already audible,
    /// so stop following the pointer at the current level.
    pub fn cancel_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if self.volume.finish(Clock::global(cx)) {
            cx.notify();
            return true;
        }
        self.waveform.update(cx, Waveform::cancel_drag)
    }

    /// Discards previews and unfinished drags when switching screens. A release
    /// over the other screen may never reach these controls.
    pub fn cancel_pointer(&mut self, cx: &mut Context<Self>) {
        self.volume.finish(Clock::global(cx));
        self.waveform.update(cx, Waveform::cancel_pointer);
        cx.notify();
    }

    fn volume_pointer(&mut self, pointer: Pointer, cx: &mut Context<Self>) {
        let before = self.volume.level;
        if let Some(at) = self.volume.pointer(pointer, self.muted(), Clock::global(cx)) {
            self.set_muted(false, cx);
            cx.emit(PlayerBarEvent::Volume(at));
        }
        if before != self.volume.level {
            cx.notify();
        }
    }

    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let controls = self.external.unwrap_or(DeviceControls { shuffle: true, repeat: true, volume: true });
        let stop_room = if self.external.is_some() && controls.volume { 31. } else { 0. };
        let width = f32::from(bounds.size.width) - stop_room;
        let entity: Entity<Self> = cx.entity();

        let now = frame.now;

        let clock = Clock::global(cx);
        let spectrum_on = self.spectrum_enabled && power::shows_spectrum(cx);
        let format_on = self.format_shown && self.track.is_some();
        let spectrum = self.spectrum_reveal.get_or_insert_with(|| fades::Reveal::new(spectrum_on));
        let format = self.format_reveal.get_or_insert_with(|| fades::Reveal::new(format_on));
        spectrum.set(spectrum_on, clock);
        format.set(format_on, clock);
        let spectrum_room = span(width, 1110.0, 1180.0) * spectrum.room(now);
        let spectrum_alpha = spectrum_opacity(width, spectrum.opacity(now));
        let (format_width, format_alpha) = format_layout(width);
        let format_room = format_width * format.room(now);
        let format_alpha = format_alpha * format.opacity(now);
        if spectrum.is_animating(now) || format.is_animating(now) {
            crate::debug::animate(window, cx, "player bar extras");
        }
        self.spectrum_shown = spectrum_alpha.is_some();
        let slider_room = span(width, 780.0, 860.0);
        let slider_alpha = span(width, 824.0, 860.0);
        let show_slider = controls.volume && slider_alpha > 0.0;
        if !show_slider {
            self.volume.finish(clock);
        }
        let metadata_gap = 13.0;
        let heart_room = if self.like.is_some() { metadata_gap + crate::controls::LIKE_SIZE } else { 0.0 };
        let now_playing_width = metadata_width(width).max(78.0 + heart_room);
        let title_opacity = span(now_playing_width, 142.0, 194.0);
        let show_title = title_opacity > 0.0;
        let (skip_room, skip_alpha) = skip_layout(width - heart_room);

        let duration = self.track.as_ref().map_or(0.0, |track| track.duration);
        let pointer_at = self.waveform.read(cx).pointer_position();
        let (elapsed, elapsed_color) = match pointer_at {
            Some(at) => (format::position(at * duration), palette.accent_soft),
            None => (format::position(self.position), palette.text),
        };
        let elapsed = SharedString::from(elapsed);
        let total = SharedString::from(format::track_duration(duration));
        let time_size = 11.5;
        // Restore spacing gradually after the title reappears.
        let task_room = self.task.room(now);
        let room = span(width, 620.0, 700.0) * (1.0 - task_room * (1.0 - span(width, 800.0, 950.0)));
        let time_pad = px(6.0 + 3.0 * room);
        // Changing the waveform width resamples its bars and interrupts their height
        // animation. Let each chip grow inside a fixed slot instead.
        let measure =
            |label: &SharedString| time_text_width(label, &frame.font, time_size, FontWeight::SEMIBOLD, window);
        let slot = measure(&"1:00:00".into()) + time_pad * 2.0 + px(2.0 + 10.0 * room);
        // With no reported end time the clock can outgrow the placeholder.
        let mut target = f32::from(measure(&total));
        if duration == 0.0 {
            target = target.max(f32::from(measure(&elapsed)));
        }
        let time_width = self.time_width.get_or_insert_with(|| Tween::fixed(target));
        resize_time(time_width, target, clock, now);
        if !time_width.done(now) {
            crate::debug::animate(window, cx, "player bar time");
        }
        let chip_width = (px(time_width.value(now)) + time_pad * 2.0).min(slot);
        let time_chip = |label: SharedString, color: Rgba| {
            // A jump straight from minutes to hours may need more than the old padding.
            let opacity = if label.len() == total.len() && !time_width.done(now) {
                span(f32::from(chip_width) - target, 4.0, 12.0)
            } else {
                1.0
            };
            let chip = chip_surface(&palette)
                .h(px(22.0))
                .w(chip_width)
                .justify_center()
                .whitespace_nowrap()
                .flex()
                .flex_none()
                .items_center()
                .rounded_full()
                .text_size(px(time_size))
                .line_height(px(text::SMALL.line))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular())
                .text_color(color)
                .child(div().flex_none().opacity(opacity).child(label));
            div().w(slot).flex_none().flex().justify_center().child(chip)
        };

        // ---- what plays --------------------------------------------------------
        // A new track: a new cover fades in over the old one, the texts that differ
        // fade out and then in. The same cover stays as it is.
        if self.cover.is_animating(now) || self.title.is_animating(now) || self.line.is_animating(now) {
            crate::debug::animate(window, cx, "player bar track change");
        }
        let (swipe, settling) = self.swipe.sample(now, Clock::global(cx));
        if settling {
            crate::debug::animate(window, cx, "player bar swipe");
        }
        let metadata_inset = px(14.0);
        // Allow the marquee to give space to long time labels or the task chip.
        let mut now_playing = div()
            .id("playing-info")
            .w(px(now_playing_width))
            .relative()
            .min_w(px(if show_title { (91.0 + heart_room).max(120.0) } else { 78.0 + heart_room }))
            .flex_shrink(1.0)
            .flex()
            .items_center()
            .gap(px(metadata_gap))
            .pl(metadata_inset);
        if self.track.is_some() {
            now_playing = now_playing.child(self.swipe.measure().left(metadata_inset).right_0().top_0().bottom_0());
        }
        let presence = self.cover.presence(now);
        let pictures = self.cover.frame(now);
        if !pictures.is_empty() {
            // The shadow is drawn once around the pictures, so that it does not darken
            // while one cover fades in over another.
            let flying = self.flight.progress.get().is_some();
            let (cover, hover) = crate::controls::hover_surface("bar-cover", window, cx, |_, _, _| {});
            let mut covers =
                cover.size(px(64.0)).flex_none().relative().left(swipe).rounded(px(radius::COVER)).opacity(presence);
            if self.track.is_some() {
                let bar = self.flight.bar.clone();
                covers = covers
                    .cursor_pointer()
                    .tooltip(|_, cx| Tooltip::view(tr("command-toggle-lyrics-fullscreen"), cx))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PlayerBarEvent::ShowScreen)))
                    .child(canvas(move |bounds, _, _| bar.set(Some(bounds)), |_, (), _, _| {}).absolute().inset_0());
            }
            if !flying {
                covers = covers.shadow(theme::drop_shadow(8.0, 20.0, -8.0, 0.8));
                for (picture, opacity) in pictures {
                    covers = covers.child(cover_layer(picture, 64.0, px(radius::COVER), opacity / presence.max(1e-3)));
                }
                if self.track.is_some() && hover > 0.0 {
                    covers = covers.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(radius::COVER))
                            .bg(palette.black(0.16 * hover))
                            .border_1()
                            .border_color(palette.white(0.6 * hover)),
                    );
                }
            }
            now_playing = now_playing.child(covers);
        }
        if show_title {
            let mut titles = div().h(px(text::TITLE.line)).relative();
            for title in self.title.frame(now) {
                if let Some(text) = title.value {
                    titles =
                        titles.child(Self::title_text(text, title.key, title.current, title.opacity, &palette, cx));
                }
            }
            let mut lines = div().h(px(text::SMALL.line)).relative();
            let shown: Vec<(Vec<MetaPart>, bool, f32)> =
                self.line.frame(now).into_iter().map(|line| (line.value.clone(), line.current, line.opacity)).collect();
            for (line, current, opacity) in shown {
                lines = lines.child(Self::line_text(&line, current, opacity, &palette, cx));
            }
            now_playing = now_playing.child(
                div().relative().left(swipe).flex_1().min_w_0().opacity(title_opacity).child(titles).child(lines),
            );
        }

        if let Some(liked) = self.like {
            // Keep the heart at the same edge when the flexible title disappears.
            now_playing = now_playing.child(playing_like_button("playing-like", liked, window, cx).ml_auto());
        }

        // ---- transport and seek bar --------------------------------------------
        let restoring = std::mem::take(&mut self.restoring);
        let control = |id, glyph, event, window: &mut Window, cx: &mut Context<Self>| {
            let enabled = self.available.allows(glyph);
            let style = transport::Style { motion: &self.flight.play, layout: RowLayout::BAR, restoring };
            transport::button(id, glyph, style, enabled, &palette, window, cx)
                .when(enabled, |button| button.on_click(cx.listener(move |_, _, _, cx| cx.emit(event))))
        };
        let glyph = if self.playing { Icon::Pause } else { Icon::Play };
        let skip = |id, glyph, event, window: &mut Window, cx: &mut Context<Self>| {
            div()
                .w(px(skip_room))
                .flex_none()
                .flex()
                .opacity(skip_alpha)
                .when(skip_alpha > 0.0, |slot| slot.child(control(id, glyph, event, window, cx)))
        };
        let transport = div().flex().flex_none().items_center().mr(px(8.0));
        let transport = if self.flight.controls.get().is_some_and(|t| t.moving) {
            let origin = self.flight.transport.clone();
            transport
                .w(px(2.0 * skip_room + RowLayout::BAR_PLAY))
                .h(px(RowLayout::BAR_PLAY))
                .relative()
                .child(canvas(move |bounds, _, _| origin.set(Some(bounds)), |_, (), _, _| {}).absolute().inset_0())
        } else {
            transport
                .child(skip("previous", Icon::Previous, PlayerBarEvent::Previous, window, cx))
                .child(control("play-pause", glyph, PlayerBarEvent::PlayPause, window, cx))
                .child(skip("next", Icon::Next, PlayerBarEvent::Next, window, cx).justify_end())
        };
        let task_width = 44.0 + (CHIP_WIDTH - 44.0) * span(width, 840.0, 1000.0);
        let reserved = task_room * (task_width + 4.0 + (AUX_GAP - 4.0) * span(width, 760.0, 960.0));
        let waveform = div()
            .flex_1()
            .min_w(px(40.0))
            .h(px(56.0))
            .child(self.waveform.clone().cached(StyleRefinement::default().size_full()));

        // ---- work in the background, spectrum, format, volume --------------------
        let mut aux = div().flex().flex_none().items_center().pl(px(14.0)).pr(px(18.0));
        if self.task.is_animating(now) {
            crate::debug::animate(window, cx, "task chip");
        }
        // Let metadata give way before either time or the task button overlaps the waveform.
        let mut seek = div().flex_1().min_w(slot * 2.0 + px(40.0 + reserved)).relative().h(px(76.0)).child(
            div()
                .absolute()
                .left_0()
                .right(px(reserved))
                .top(px(10.0))
                .flex()
                .items_center()
                .child(time_chip(elapsed, elapsed_color))
                .child(waveform)
                .child(time_chip(total.clone(), palette.text_2)),
        );
        if let Some(chip) = self.task.element(now, &palette, task_width) {
            seek = seek.child(div().absolute().right_0().top_0().bottom_0().flex().items_center().child(chip));
        }
        if let Some(slot) = &self.meter_bounds {
            slot.set(None);
        }
        if spectrum_room > 0.0 {
            // Reserve space without scheduling spectrum frames until the meter is visible.
            let mut slot = div()
                .w(px((SPECTRUM_WIDTH + AUX_GAP) * spectrum_room))
                .h(px(SPECTRUM_HEIGHT))
                .overflow_hidden()
                .flex_none();
            if let Some(alpha) = spectrum_alpha {
                let overlay = self.meter_bounds.clone().filter(|_| spectrum_room == 1.0 && alpha == 1.0);
                let meter = if let Some(bounds) = overlay {
                    canvas(move |rect, _, _| bounds.set(Some(rect)), |_, _, _, _| {}).size_full().into_any_element()
                } else {
                    self.spectrum.clone().cached(StyleRefinement::default().size_full()).into_any_element()
                };
                slot = slot.opacity(alpha).child(div().w(px(SPECTRUM_WIDTH)).h_full().child(meter));
            }
            aux = aux.child(slot);
        }
        if format_room > 0.0 {
            if self.codec.is_animating(now) || self.detail.is_animating(now) {
                crate::debug::animate(window, cx, "player bar format");
            }
            aux = aux.child(
                div().flex_none().w(px(format_room)).overflow_hidden().opacity(format_alpha).child(
                    div()
                        .w(px(FORMAT_WIDTH))
                        .text_size(px(10.0))
                        .line_height(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(tabular())
                        .child(div().truncate().text_color(palette.text_2).child(self.codec.element(now)))
                        .child(div().truncate().text_color(palette.text_3).child(self.detail.element(now))),
                ),
            );
        }
        let stop = self.external.map(|_| {
            div()
                .id("stop-external")
                .size(px(30.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(palette.white(0.1)))
                .tooltip(|_, cx| Tooltip::view(tr("command-stop"), cx))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PlayerBarEvent::StopExternal)))
                .child(icon(Icon::Close, 16., palette.text_2))
        });
        let mut volume_control = div().flex().flex_none().items_center().gap(px(1.0)).ml(px(-6.0));
        // Make room for the buttons before revealing them.
        let modes_room = span(width, 460.0, 520.0);
        let count = u8::from(controls.shuffle) + u8::from(controls.repeat);
        if modes_room > 0.0 && count > 0 {
            volume_control = volume_control.child(
                div()
                    .w(px(29.0 * f32::from(count) * modes_room))
                    .opacity(span(width, 520.0, 550.0))
                    .when(width > 520.0, |row| row.child(self.modes.row(controls, now, &palette, window, cx))),
            );
        }
        if controls.volume {
            if !self.muted.done(now) || (show_slider && !self.volume.level.done(now)) {
                crate::debug::animate(window, cx, "volume");
            }
            let mute = self.muted.value(now);
            let speaker = crate::controls::button_surface("mute", palette.white(0.0), palette.white(0.1), window, cx)
                .size(px(28.0))
                .rounded(px(radius::ROW))
                .flex()
                .items_center()
                .justify_center()
                .tooltip({
                    let bar = entity.clone();
                    move |_, cx| {
                        Tooltip::observing(
                            &bar,
                            |bar| if bar.muted() { tr("ui-unmute") } else { tr("ui-mute") }.into(),
                            cx,
                        )
                    }
                })
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PlayerBarEvent::ToggleMute)))
                .child(speaker_icon(mute, palette.text_2));
            volume_control = volume_control.child(speaker);
            if show_slider {
                let (volume, filled, empty) = (self.volume.level.value(now), palette.text, palette.white(0.2));
                let slider = canvas(
                    |bounds, window, _| pointer::hitbox(bounds, window),
                    move |bounds: Bounds<Pixels>, hitbox, window: &mut Window, _| {
                        // A 4 px line in a taller area that is easier to hit.
                        let line = Bounds {
                            origin: gpui::point(
                                bounds.origin.x,
                                bounds.origin.y + (bounds.size.height - px(4.0)) / 2.0,
                            ),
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
                .w(px(59.0 * slider_room - 1.0))
                .h(px(20.0));
                volume_control = volume_control
                    .child(div().cursor_pointer().opacity((1.0 - 0.6 * mute) * slider_alpha).child(slider));
            } else {
                volume_control = volume_control.pr(px(59.0 * slider_room));
            }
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
            .child(transport.ml(px(18.0)))
            .child(seek)
            .child(aux.child(volume_control.children(stop)))
            .into_any_element()
    }
}

impl Render for PlayerBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity: Entity<Self> = cx.entity();
        sized(move |bounds, window, cx| entity.update(cx, |this, cx| this.build(bounds, window, cx)))
    }
}

fn resize_time(width: &mut Tween, target: f32, clock: &Clock, now: Time) {
    if clock.reduce_motion() {
        *width = Tween::fixed(target);
    } else if width.target() != target {
        *width = clock.tween_at(now, width.value(now), target, Motion::REORDER);
    }
}

fn span(width: f32, start: f32, end: f32) -> f32 {
    ((width - start) / (end - start)).clamp(0.0, 1.0)
}

/// Local tracks put the depth after the sample rate. Streams put it first
/// and separate fields with dots. Keep both rates together in the bar.
fn format_labels(codec: &str, detail: &str) -> (String, String) {
    let detail = detail.strip_prefix("· ").unwrap_or(detail);
    let mut fields = detail.split_whitespace().filter(|&word| word != "·");
    let mut name = codec.to_uppercase();
    let mut rates = String::new();
    while let Some(value) = fields.next() {
        let (line, unit) = match fields.next() {
            Some("bit") if value.parse::<u32>().is_ok() => (&mut name, " BIT"),
            Some("kHz") => (&mut rates, " KHZ"),
            Some("kbps") => (&mut rates, " KBPS"),
            _ => return (codec.to_uppercase(), detail.to_uppercase()),
        };
        if !line.is_empty() {
            line.push_str(" · ");
        }
        line.push_str(value);
        line.push_str(unit);
    }
    (name, rates)
}

/// Finish making room before the text starts to fade in, even during a resize.
fn format_layout(width: f32) -> (f32, f32) {
    ((FORMAT_WIDTH + AUX_GAP) * span(width, 920.0, 1010.0), span(width, 1010.0, 1040.0))
}

fn spectrum_opacity(width: f32, reveal: f32) -> Option<f32> {
    let alpha = span(width, 1150.0, 1180.0) * reveal;
    (alpha > 0.0).then_some(alpha)
}

fn metadata_width(width: f32) -> f32 {
    78.0 + 132.0 * span(width, 530.0, 700.0) + 62.0 * span(width, 1040.0, 1110.0)
}

/// Share each extra pixel equally between the two sides of Play. A skip
/// button only enters the hit tree once its full 32 px target fits.
fn skip_layout(width: f32) -> (f32, f32) {
    let room = ((width - 360.0) * 0.5).clamp(0.0, 40.0);
    (room, span(room, 32.0, 40.0))
}

fn speaker_icon(mute: f32, color: Rgba) -> impl IntoElement {
    // Reveal the slash from the top left. Clip both SVGs at the same edge
    // so the speaker stays visible and the gaps around the stroke follow it.
    let split = px(16.0 * mute);
    div()
        .relative()
        .size(px(16.0))
        .child(div().absolute().top_0().w_full().h(split).overflow_hidden().child(icon(Icon::Muted, 16.0, color)))
        .child(
            div()
                .absolute()
                .top(split)
                .bottom_0()
                .w_full()
                .overflow_hidden()
                .child(icon(Icon::Volume, 16.0, color).absolute().bottom_0()),
        )
}

/// The line under the title of a track: its artists and album as links, or as plain
/// text when it has no links.
fn line_of(track: &PlayerTrack) -> Vec<MetaPart> {
    if track.line.is_empty() {
        let line = match (track.artist.is_empty(), track.album.is_empty()) {
            (true, _) => track.album.clone(),
            (_, true) => track.artist.clone(),
            _ => format!("{} · {}", track.artist, track.album).into(),
        };
        vec![MetaPart::text(line)]
    } else {
        track.line.clone()
    }
}

/// Whether two lines read the same. Their links may lead elsewhere (each track's
/// links get ids of their own); the line that stays takes the new ones in place.
pub(crate) fn same_text(a: &[MetaPart], b: &[MetaPart]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.text == b.text && a.link.is_some() == b.link.is_some())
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
        .tooltip(|_, cx| Tooltip::view(tr("ui-no-gain"), cx))
}

/// A slim transport row for views that show little else, such as full-screen
/// lyrics: the three transport buttons at a smaller size.
pub fn transport_row(
    playing: bool,
    available: TransportAvailability,
    on_event: impl Fn(PlayerBarEvent, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &App,
) -> impl IntoElement {
    Compact {
        layout: RowLayout::COMPACT,
        motion: None,
        playing,
        available,
        palette: crate::controls::palette(window, cx),
        on_event: Rc::new(on_event),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_labels_keep_depth_with_the_codec_for_files_and_streams() {
        for (codec, detail, expected) in [
            ("FLAC", "44.1 kHz 24 bit 441 kbps", ("FLAC · 24 BIT", "44.1 KHZ · 441 KBPS")),
            ("FLAC", "· 24 bit · 44.1 kHz · 441 kbps", ("FLAC · 24 BIT", "44.1 KHZ · 441 KBPS")),
            ("WAV", "352.8 kHz 24 bit 16934 kbps", ("WAV · 24 BIT", "352.8 KHZ · 16934 KBPS")),
            ("Monkey's Audio", "96 kHz 24 bit", ("MONKEY'S AUDIO · 24 BIT", "96 KHZ")),
            ("Opus", "48 kHz 156 kbps", ("OPUS", "48 KHZ · 156 KBPS")),
            ("Opus", "· 48 kHz · 156 kbps", ("OPUS", "48 KHZ · 156 KBPS")),
            ("WAV", "16 bit", ("WAV · 16 BIT", "")),
            ("MP3", "192 kbps", ("MP3", "192 KBPS")),
            ("FLAC", "24 bit · live", ("FLAC", "24 BIT · LIVE")),
            ("Opus", "", ("OPUS", "")),
            ("", "", ("", "")),
        ] {
            let (top, bottom) = format_labels(codec, detail);
            assert_eq!((top.as_str(), bottom.as_str()), expected, "{codec} {detail}");
        }
    }

    #[test]
    fn format_stays_hidden_until_both_lines_fit() {
        assert_eq!(format_layout(920.0), (0.0, 0.0));
        assert_eq!(format_layout(1040.0), (FORMAT_WIDTH + AUX_GAP, 1.0));
        for width in 920..1040 {
            let (room, alpha) = format_layout(width as f32);
            let (next, brighter) = format_layout(width as f32 + 1.0);
            assert!(next >= room && brighter >= alpha);
            assert!(alpha == 0.0 || room == FORMAT_WIDTH + AUX_GAP);
        }
    }

    #[test]
    fn muting_during_a_stationary_press_survives_motion_and_release() {
        let clock = Clock::new();
        let mut slider = VolumeSlider::new();
        assert_eq!(slider.pointer(Pointer::Down(0.5), false, &clock), Some(0.5));
        assert_eq!(slider.pointer(Pointer::Move { inside: false, at: 0.5 }, true, &clock), None);
        assert_eq!(slider.pointer(Pointer::Up { inside: false, at: 0.5 }, true, &clock), None);
        assert_eq!(slider.pointer(Pointer::Down(0.5), true, &clock), Some(0.5));
        assert_eq!(slider.pointer(Pointer::Up { inside: false, at: 0.8 }, true, &clock), Some(0.8));
    }

    #[test]
    fn a_volume_shortcut_is_visible_after_release_or_escape() {
        let clock = Clock::new();
        for escape in [false, true] {
            let mut slider = VolumeSlider::new();
            slider.pointer(Pointer::Down(0.5), false, &clock);
            assert!(!slider.report(0.55, &clock));
            assert_eq!(slider.level.target(), 0.5);
            let release = Pointer::Up { inside: true, at: 0.5 };
            if escape {
                assert!(slider.finish(&clock));
            }
            assert_eq!(slider.pointer(release, false, &clock), None);
            assert_eq!(slider.level.target(), 0.55);
            assert!(slider.drag.is_none());
        }
    }

    #[test]
    fn moving_the_slider_supersedes_an_earlier_volume_report() {
        let clock = Clock::new();
        let mut slider = VolumeSlider::new();
        slider.pointer(Pointer::Down(0.5), false, &clock);
        slider.report(0.55, &clock);
        assert_eq!(slider.pointer(Pointer::Move { inside: true, at: 0.7 }, true, &clock), Some(0.7));
        assert_eq!(slider.pointer(Pointer::Up { inside: true, at: 0.7 }, false, &clock), None);
        assert_eq!(slider.level, Tween::fixed(0.7));
    }

    #[test]
    fn spectrum_stays_unmounted_while_its_slot_is_transparent() {
        assert_eq!(spectrum_opacity(1130.0, 1.0), None);
        assert_eq!(spectrum_opacity(1150.0, 1.0), None);
        assert_eq!(spectrum_opacity(1160.0, 1.0), Some(1.0 / 3.0));
        assert_eq!(spectrum_opacity(1180.0, 0.0), None);
        assert_eq!(spectrum_opacity(1180.0, 0.5), Some(0.5));
        assert_eq!(spectrum_opacity(1180.0, 1.0), Some(1.0));
    }

    #[test]
    fn skip_buttons_share_space_without_jumping_or_stealing_seek_width() {
        assert_eq!(skip_layout(360.0), (0.0, 0.0));
        assert_eq!(skip_layout(424.0), (32.0, 0.0));
        assert_eq!(skip_layout(440.0), (40.0, 1.0));
        for width in 320..500 {
            let (room, alpha) = skip_layout(width as f32);
            let (next, brighter) = skip_layout(width as f32 + 1.0);
            assert!((0.0..=0.5).contains(&(next - room)));
            assert!(alpha <= brighter && (room >= 32.0 || alpha == 0.0));
        }
    }

    #[test]
    fn widening_the_bar_never_pushes_transport_faster_than_the_window_edge() {
        assert_eq!(metadata_width(530.0), 78.0);
        assert_eq!(metadata_width(1200.0), 272.0);
        for width in 500..1250 {
            let width = width as f32;
            assert!((0.0..=1.0).contains(&(metadata_width(width + 1.0) - metadata_width(width))));
        }
    }

    #[test]
    fn time_chips_reverse_in_place_and_stop_on_reduced_motion() {
        let mut clock = Clock::new();
        let start = clock.now();
        let mut width = Tween::fixed(26.0);
        resize_time(&mut width, 44.0, &clock, start);
        let now = start.after(0.08);
        let current = width.value(now);
        assert!(current > 26.0 && current < 44.0);
        resize_time(&mut width, 44.0, &clock, now);
        assert!(width.done(start.after(0.24)));
        resize_time(&mut width, 26.0, &clock, now);
        assert_eq!(width.value(now), current);
        assert!(width.value(now.after(0.04)) < current);
        clock.set_reduce_motion(true);
        resize_time(&mut width, 26.0, &clock, now);
        assert_eq!(width.value(now), 26.0);
    }

    #[test]
    fn mute_reverses_at_the_current_length_and_respects_reduced_motion() {
        let mut clock = Clock::new();
        let start = clock.now();
        let now = start.after(0.095);
        let halfway = transport::transition(0.0, 1.0, &clock, start).value(now);
        assert!((halfway - 0.5).abs() < 0.001);
        let reverse = transport::transition(halfway, 0.0, &clock, now);
        assert_eq!(reverse.value(now), halfway);
        assert_eq!(reverse.value(now.after(0.1)), 0.0);
        clock.set_reduce_motion(true);
        assert_eq!(transport::transition(0.0, 1.0, &clock, now).value(now), 1.0);
    }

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
