//! How often what moves may draw, by what the machine runs on.
//!
//! Everything that moves asks for its next frame through [`request_frame`] (the
//! [`crate::debug::animate`] of every animation does), with a [`Pace`]: what it is.
//! While the [`Tier`] allows it a frame on every refresh of the display, the next
//! frame is asked for as usual; when the tier holds it to fewer frames a second (a
//! small marker on battery, anything in a window in the background), the view is told
//! to draw again only once that much time has passed. Nothing is drawn in between, so
//! the saving is real: no frame is drawn and thrown away.
//!
//! The tier comes from the setting ([`PowerSetting`]), where the power comes from
//! ([`Source`], told by the application, which watches the system) and the system's
//! Low Power Mode (read from GPUI). Every request reads them afresh, so a change takes
//! effect with the next frame.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
    sync::OnceLock,
    time::{Duration, Instant},
};

use gpui::{App, Context, EntityId, Global, PowerMode, Window, WindowId};
use honeyamp_i18n::tr;

/// What the user chose: `appearance.power` and the `power` command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PowerSetting {
    /// Full rate on mains power, less on battery, least in Low Power Mode.
    #[default]
    Auto,
    /// Full rate always.
    Full,
    /// The least always.
    Saver,
}

/// Where the power comes from, as the system reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// Not known, or a machine without a battery: treated as mains power.
    #[default]
    Unknown,
    /// Mains power.
    Ac,
    /// The battery.
    Battery,
}

impl Source {
    /// The name the debug overlay shows.
    pub fn name(self) -> &'static str {
        match self {
            Source::Unknown => tr("ui-power-unknown"),
            Source::Ac => tr("ui-power-ac"),
            Source::Battery => tr("ui-power-battery"),
        }
    }
}

/// How sparing the app is with frames now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// Every refresh of the display.
    Full,
    /// On battery: the small markers at half rate.
    Battery,
    /// Low Power Mode, or the `saver` setting: what moves with the music stands still
    /// ([`Tier::draws_continuously`]).
    Saver,
}

impl Tier {
    /// The name the debug overlay shows.
    pub fn name(self) -> &'static str {
        match self {
            Tier::Full => tr("ui-power-full"),
            Tier::Battery => tr("ui-power-battery"),
            Tier::Saver => tr("ui-power-saver"),
        }
    }

    /// Whether what would draw on every frame for as long as music plays does so: the
    /// spectra, the playing markers, the popup's equalizer, the menu bar panel's
    /// spectrum, the visual behind the full-screen lyrics, the About card's ambience,
    /// titles that scroll while they are looked at. Not in the saver tier: there they
    /// settle into their resting shapes and stand still (the visual is not drawn, the
    /// titles end in an ellipsis), so that a window that shows them costs next to
    /// nothing. What moves once, on an event (a panel opening, the lyrics moving to the
    /// next line), still moves.
    ///
    /// The one rule for it: everything that draws continuously asks [`still`].
    pub fn draws_continuously(self) -> bool {
        self != Tier::Saver
    }

    /// Whether the two spectra that have a place of their own, the player bar's and
    /// the menu bar panel's, are on screen. Not in the saver tier: there they fade out
    /// (the player bar's gives its room back) instead of standing as a row of dots, and
    /// fade in again when the tier changes. Asked through [`shows_spectrum`].
    pub fn shows_spectrum(self) -> bool {
        self.draws_continuously()
    }
}

/// What asks for frames: a tier may hold some of them to fewer frames a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// A transition: a panel opening, a cover fading in. Never held back while the
    /// window is in front: it is short, and a choppy transition shows.
    Motion,
    /// The player bar's spectrum.
    Spectrum,
    /// Spectrum shown with full-screen lyrics.
    LyricsBars,
    /// Word fill follows the display independently of the spectrum setting.
    LyricsWords,
    /// The small markers that move with the music: the playing track's bars in the
    /// grid and the queue, the popup's equalizer, the menu bar panel's spectrum.
    Marker,
    /// The playing row and Play glow share the marker setting, with a hard ceiling.
    Playing,
    /// The visualization behind the full-screen lyrics.
    Visual,
    /// Aurora shares the visual setting but uses a lower default on battery.
    Aurora,
    /// A title too long for its place, scrolling while it is looked at.
    Marquee,
    /// The dots of an instrumental gap in the lyrics, which light up over seconds.
    Gap,
}

/// The frame rate set for a [`Pace`] with the `fps` command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rate {
    /// honeyamp's own ([`default_fps`]).
    #[default]
    Default,
    /// Every refresh of the display.
    Vsync,
    /// One frame per this many display refreshes.
    VsyncDivided(u32),
    /// At most this many frames a second.
    Fps(u32),
}

/// The rates set for each pace that continues while music plays; transitions
/// ([`Pace::Motion`]) have none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rates {
    /// [`Pace::Spectrum`].
    pub spectrum: Rate,
    /// [`Pace::Visual`].
    pub visual: Rate,
    /// [`Pace::Marquee`].
    pub marquee: Rate,
    /// [`Pace::Marker`].
    pub markers: Rate,
    /// [`Pace::Gap`].
    pub gap: Rate,
}

impl Rates {
    /// The rate set for `pace`.
    pub fn of(&self, pace: Pace) -> Rate {
        match pace {
            Pace::Motion => Rate::Vsync,
            Pace::LyricsWords => Rate::Default,
            Pace::Spectrum | Pace::LyricsBars => self.spectrum,
            Pace::Visual | Pace::Aurora => self.visual,
            Pace::Marquee => self.marquee,
            Pace::Marker | Pace::Playing => self.markers,
            Pace::Gap => self.gap,
        }
    }
}

/// The frame rate of a window in the background: `appearance.inactive_fps`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InactiveRate {
    /// The full rate on mains power, [`BACKGROUND_FPS`] otherwise.
    #[default]
    Auto,
    /// At most this many frames a second, always.
    Fps(u32),
}

/// The frame rate of a window in the background on battery, in Low Power Mode and in
/// the `saver` setting with `inactive_fps = "auto"`.
pub const BACKGROUND_FPS: u32 = 30;
/// The default rate of the spectrum and the visual: smooth to the eye,
/// and a third of the frames of a 180 Hz display. On a Mac (Apple Silicon) the processor
/// time hardly drops with the rate, as the window then runs on the efficiency cores at
/// a lower clock, but the power does: about 1.3 W against 4.5 W with every animation
/// on every refresh (M4, 180 Hz, CPU and GPU together).
pub const AMBIENT_FPS: u32 = 60;
/// The default rate of the small markers: they are a few pixels tall, and more frames
/// than this would cost without showing.
pub const MARKER_FPS: u32 = 30;
/// The default rate of the dots of an instrumental gap.
pub const GAP_FPS: u32 = 15;
/// The most the small markers draw on battery, whatever is set.
pub const BATTERY_MARKER_FPS: u32 = 30;
/// The rates in the saver tier: the markers, and the rest.
pub const SAVER_MARKER_FPS: u32 = 20;
/// See [`SAVER_MARKER_FPS`].
pub const SAVER_FPS: u32 = 30;
/// How much earlier than the held rate's interval a view is told to draw again: the
/// frame then lands on the display's next refresh at about the interval.
const EARLY: Duration = Duration::from_millis(4);

/// honeyamp's own rate of `pace`; `None` is every refresh. The marquee rate can also
/// follow every other refresh on a high-refresh display.
pub fn default_fps(pace: Pace) -> Option<u32> {
    match pace {
        Pace::Motion => None,
        Pace::Marquee | Pace::LyricsWords => Some(60),
        Pace::Spectrum | Pace::LyricsBars | Pace::Visual | Pace::Aurora => Some(AMBIENT_FPS),
        Pace::Marker | Pace::Playing => Some(MARKER_FPS),
        Pace::Gap => Some(GAP_FPS),
    }
}

/// The rate of `pace` as set, before a tier holds it back; `None` is every refresh.
pub fn chosen_fps(pace: Pace, rates: &Rates) -> Option<u32> {
    match rates.of(pace) {
        Rate::Default => default_fps(pace),
        Rate::Vsync | Rate::VsyncDivided(_) => None,
        Rate::Fps(fps) => Some(fps.max(1)),
    }
}

/// The most frames a second `pace` draws in a tier with these rates set: the rate set,
/// or less where the tier holds it back. `None` is every refresh.
pub fn max_fps(tier: Tier, pace: Pace, rates: &Rates) -> Option<u32> {
    if tier == Tier::Battery && pace == Pace::Aurora && rates.visual == Rate::Default {
        return Some(30);
    }
    match (chosen_fps(pace, rates), tier_limit(tier, pace)) {
        (Some(chosen), Some(held)) => Some(chosen.min(held)),
        (chosen, held) => chosen.or(held),
    }
}

fn tier_limit(tier: Tier, pace: Pace) -> Option<u32> {
    match (tier, pace) {
        (Tier::Saver, Pace::Playing) => Some(SAVER_MARKER_FPS),
        (_, Pace::Playing) => Some(MARKER_FPS),
        (_, Pace::Motion | Pace::Gap) | (Tier::Full, _) => None,
        (Tier::Battery, Pace::Marker) => Some(BATTERY_MARKER_FPS),
        (Tier::Battery, _) => None,
        (Tier::Saver, Pace::Marker) => Some(SAVER_MARKER_FPS),
        (Tier::Saver, _) => Some(SAVER_FPS),
    }
}

/// The tier of a setting, given where the power comes from and whether the system is
/// in Low Power Mode.
pub fn tier_of(setting: PowerSetting, source: Source, low_power: bool) -> Tier {
    match setting {
        PowerSetting::Full => Tier::Full,
        PowerSetting::Saver => Tier::Saver,
        PowerSetting::Auto if low_power => Tier::Saver,
        PowerSetting::Auto if source == Source::Battery => Tier::Battery,
        PowerSetting::Auto => Tier::Full,
    }
}

/// The most frames a second of a window in the background; `None` is every refresh.
pub fn background_fps(rate: InactiveRate, tier: Tier) -> Option<u32> {
    match (rate, tier) {
        (InactiveRate::Fps(fps), _) => Some(fps.max(1)),
        (InactiveRate::Auto, Tier::Full) => None,
        (InactiveRate::Auto, Tier::Battery | Tier::Saver) => Some(BACKGROUND_FPS),
    }
}

/// The interval of a frame rate.
pub fn interval(fps: u32) -> Duration {
    Duration::from_secs_f64(1.0 / f64::from(fps.max(1)))
}

/// The moment every rate counts its frames from: the first time anything asked.
fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// Another animation can repaint the same view at display rate. Reuse the
/// last value until the next point on the grid used by `until_tick_at`.
#[derive(Debug, Default)]
pub(crate) struct PlayingTick(Cell<Option<(u32, u64)>>);

impl PlayingTick {
    fn advance(&self, elapsed: Duration, fps: u32) -> bool {
        let tick = (elapsed.as_secs_f64() * f64::from(fps)).round() as u64;
        self.0.replace(Some((fps, tick))) != Some((fps, tick))
    }

    pub(crate) fn due(&self, window: &Window, cx: &App) -> bool {
        self.due_at(window, cx, Pace::Playing)
    }

    pub(crate) fn due_at(&self, window: &Window, cx: &App, pace: Pace) -> bool {
        rate(window, cx, pace).is_none_or(|fps| self.advance(epoch().elapsed(), fps))
    }
}

/// How long to wait before asking for the next frame at `fps`, so that it lands on the
/// next point of that rate's grid. Every rate counts from the same moment, so 30 frames
/// a second land on every other frame of 60 and 15 on every fourth: views held to
/// different rates share their frames instead of each costing frames of its own.
pub fn until_tick(fps: u32) -> Duration {
    until_tick_at(Instant::now().saturating_duration_since(epoch()), interval(fps))
}

/// [`until_tick`], `elapsed` after the start of the grid. A frame drawn a little before
/// its point (the wait ends [`EARLY`]) or after it counts as that point's: the wait is
/// for the point after.
fn until_tick_at(elapsed: Duration, interval: Duration) -> Duration {
    // Fixed rates are whole Hz. Rounding each period to nanoseconds before
    // multiplying makes 30 and 60 Hz drift apart over a long session.
    let hz = interval.as_secs_f64().recip().round().max(1.0);
    let next = ((elapsed.as_secs_f64() * hz).round() + 1.0) / hz;
    Duration::from_secs_f64(next).saturating_sub(elapsed).saturating_sub(EARLY)
}

/// What the application told about the power, a GPUI global.
#[derive(Default)]
pub struct Power {
    setting: PowerSetting,
    source: Source,
    inactive: InactiveRate,
    rates: Rates,
    /// The earliest requested frame for each view.
    pending: Rc<RefCell<HashMap<EntityId, Instant>>>,
    timers: FrameTimers,
    refreshes: RefCell<HashMap<WindowId, Weak<RefreshBatch>>>,
    shared_refresh: Cell<Option<(WindowId, u64, Duration)>>,
    playback: RefCell<Option<PlaybackFrame>>,
}

impl Global for Power {}

impl Power {
    /// The setting.
    pub fn setting(&self) -> PowerSetting {
        self.setting
    }

    /// Where the power comes from.
    pub fn source(&self) -> Source {
        self.source
    }

    /// The rate of windows in the background.
    pub fn inactive(&self) -> InactiveRate {
        self.inactive
    }

    /// The rates set with the `fps` command.
    pub fn rates(&self) -> Rates {
        self.rates
    }
}

/// Uses another setting.
pub fn set_setting(cx: &mut App, setting: PowerSetting) {
    let before = tier(cx);
    cx.default_global::<Power>().setting = setting;
    tier_changed(cx, before);
}

/// Says where the power comes from now.
pub fn set_source(cx: &mut App, source: Source) {
    let before = tier(cx);
    cx.default_global::<Power>().source = source;
    tier_changed(cx, before);
}

/// After a change that may have moved the tier: what stood still starts moving again,
/// or what moves settles, with the next frame of every window.
fn tier_changed(cx: &mut App, before: Tier) {
    if tier(cx).draws_continuously() != before.draws_continuously() {
        crate::spectrum::wake(cx);
        cx.refresh_windows();
    }
}

/// Whether what draws continuously stands still now ([`Tier::draws_continuously`]).
pub fn still(cx: &App) -> bool {
    !tier(cx).draws_continuously()
}

/// Whether the player bar's spectrum and the menu bar panel's are on screen now
/// ([`Tier::shows_spectrum`]).
pub fn shows_spectrum(cx: &App) -> bool {
    tier(cx).shows_spectrum()
}

/// Uses the rates set with the `fps` command; the next frame of each animation follows.
pub fn set_rates(cx: &mut App, rates: Rates) {
    cx.default_global::<Power>().rates = rates;
}

/// Uses another rate for windows in the background.
pub fn set_inactive(cx: &mut App, rate: InactiveRate) {
    cx.default_global::<Power>().inactive = rate;
}

/// Whether the system is in Low Power Mode.
pub fn low_power(cx: &App) -> bool {
    cx.power_mode() == PowerMode::LowPower
}

/// The tier now.
pub fn tier(cx: &App) -> Tier {
    let (setting, source) = cx.try_global::<Power>().map_or_default(|power| (power.setting, power.source));
    tier_of(setting, source, low_power(cx))
}

/// The most frames a second of a window in the background now.
pub fn background_rate(cx: &App) -> Option<u32> {
    let rate = cx.try_global::<Power>().map_or_default(|power| power.inactive);
    background_fps(rate, tier(cx))
}

fn lyrics_divisor(period: Duration) -> u32 {
    if period <= Duration::from_secs_f64(1.0 / 119.5) { 2 } else { 1 }
}

fn frame_pacing(window: &Window, cx: &App, pace: Pace, rates: &Rates) -> (Option<Duration>, Option<u32>) {
    let tier = tier(cx);
    let active = window.is_window_active();
    let refresh = window.refresh_interval(cx).filter(|refresh| !refresh.is_zero());
    let divisor = match rates.of(pace) {
        Rate::VsyncDivided(n) => Some(n.max(1)),
        Rate::Default if pace == Pace::LyricsBars && active && tier == Tier::Full => refresh.map(lyrics_divisor),
        Rate::Default if pace == Pace::LyricsWords && active && tier != Tier::Saver => refresh.map(lyrics_divisor),
        Rate::Default
            if pace == Pace::Marquee
                && active
                && tier != Tier::Saver
                && refresh.is_some_and(|refresh| refresh <= Duration::from_secs_f64(1.0 / 143.5)) =>
        {
            Some(2)
        }
        _ => None,
    };
    let own = if divisor.is_some() { tier_limit(tier, pace) } else { max_fps(tier, pace, rates) };
    let background = (!active).then(|| background_rate(cx)).flatten();
    let cap = match (own, background) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
    .map(interval);
    if let Some(n) = divisor {
        let period = refresh.unwrap_or_else(|| interval(60)) * n;
        if cap.is_none_or(|cap| period >= cap) {
            return (Some(period), refresh.map(|_| n));
        }
    }
    // At display rate, waking a separate timer for every canvas can miss
    // a refresh. Share the next display callback instead.
    if active
        && window.animation_paint_enabled()
        && matches!(pace, Pace::Spectrum | Pace::Visual | Pace::Marquee)
        && let (Some(period), Some(target)) = (refresh, cap)
        && period.as_secs_f64() >= target.as_secs_f64() * 0.99
    {
        return (cap, Some(1));
    }
    (cap, None)
}

/// A transition that accompanies word fill can share its high-refresh callback.
/// Keep regular motion on other displays and when a power cap uses a slower timer.
pub(crate) fn lyric_transition(window: &Window, cx: &App) -> Pace {
    let rates = cx.try_global::<Power>().map_or_default(|power| power.rates);
    match frame_pacing(window, cx, Pace::LyricsWords, &rates).1 {
        Some(2) => Pace::LyricsWords,
        _ => Pace::Motion,
    }
}

/// The most frames a second `pace` may draw in `window` now; `None` is every refresh.
pub fn rate(window: &Window, cx: &App, pace: Pace) -> Option<u32> {
    let rates = cx.try_global::<Power>().map_or_default(|power| power.rates);
    frame_pacing(window, cx, pace, &rates).0.map(|interval| (1.0 / interval.as_secs_f64()).round().max(1.0) as u32)
}

// The display callback owns this batch. The registry must not keep it alive
// when GPUI drops the callback, for example when closing a window.
struct RefreshBatch {
    period: Duration,
    started: Instant,
    views: RefCell<Vec<EntityId>>,
}

fn nearest_refresh(at: Instant, period: Duration, deadline: Instant) -> bool {
    deadline + EARLY <= at + period / 2
}

impl RefreshBatch {
    // Choose the closest display frame to the nominal tick. Waiting for
    // the timer first can skip a tick when both clocks run at 60 Hz.
    fn covers(&self, deadline: Instant) -> bool {
        nearest_refresh(self.started + self.period, self.period, deadline)
    }

    fn add(&self, view: EntityId) {
        let mut views = self.views.borrow_mut();
        if !views.contains(&view) {
            views.push(view);
        }
    }

    fn flush(&self, cx: &mut App) {
        for view in self.views.take() {
            cx.notify(view);
        }
    }
}

fn fast_enough(period: Duration, target: Duration) -> bool {
    // A 119.88 Hz display reports a slightly longer period than 120 Hz.
    period <= target + target / 200
}

impl Power {
    // A follower can paint before the view that requested this refresh.
    // Keep that request through the paint it triggered.
    fn shared_period(&self, id: WindowId, draw: u64, refresh: Duration, target: Duration) -> Option<Duration> {
        let (window, frame, period) = self.shared_refresh.get()?;
        (window == id
            && draw.wrapping_sub(frame) <= 1
            && fast_enough(period, target)
            && (period == refresh || period == refresh * 2))
            .then_some(period)
    }

    fn upcoming(&self, id: WindowId, period: Duration, now: Instant) -> Option<Rc<RefreshBatch>> {
        let batch = self.refreshes.borrow().get(&id)?.upgrade()?;
        (fast_enough(batch.period, period) && now.duration_since(batch.started) <= batch.period).then_some(batch)
    }

    // A view starting one refresh later must join the existing phase too.
    // Otherwise two views running at half rate can draw every refresh.
    fn begin_refresh(&self, id: WindowId, period: Duration, now: Instant, view: EntityId) -> Option<Rc<RefreshBatch>> {
        if let Some(batch) = self.upcoming(id, period, now) {
            batch.add(view);
            return None;
        }
        let batch = Rc::new(RefreshBatch { period, started: now, views: RefCell::default() });
        let mut refreshes = self.refreshes.borrow_mut();
        refreshes.retain(|_, batch| batch.strong_count() > 0);
        refreshes.insert(id, Rc::downgrade(&batch));
        Some(batch)
    }
}

enum PlaybackFrame {
    Refresh(Rc<RefreshBatch>),
    Timer(Instant),
}

/// Apply clock updates immediately. Only their repaint may wait for a frame
/// already requested by this window, never input or a change of track.
pub fn playback_update<T: 'static>(
    id: WindowId,
    share_meter: bool,
    cx: &mut Context<T>,
    update: impl FnOnce(&mut Context<T>),
) {
    let Some(power) = cx.try_global::<Power>() else { return update(cx) };
    let now = Instant::now();
    let batch = if let Some(refresh) = power.upcoming(id, interval(30), now) {
        Some(PlaybackFrame::Refresh(refresh))
    } else if share_meter {
        power.timers.next_meter(id, now).map(PlaybackFrame::Timer)
    } else {
        None
    };
    let previous = power.playback.replace(batch);
    update(cx);
    cx.global::<Power>().playback.replace(previous);
}

/// Notify only once if several position updates fall in the same display frame.
pub fn notify_playback<T: 'static>(cx: &mut Context<T>) {
    notify_playback_view(cx.entity_id(), cx);
}

pub(crate) fn notify_playback_view(view: EntityId, cx: &mut App) {
    if let Some(power) = cx.try_global::<Power>()
        && let Some(batch) = power.playback.borrow().as_ref()
    {
        match batch {
            PlaybackFrame::Refresh(refresh) => {
                refresh.add(view);
                return;
            }
            PlaybackFrame::Timer(at) if power.timers.follow(*at, view) => return,
            _ => {}
        }
    }
    cx.notify(view);
}

/// One wakeup per tick, even when several views requested that frame.
#[derive(Clone, Default)]
struct FrameTimers(Rc<RefCell<HashMap<Instant, TimedFrame>>>);

#[derive(Default)]
struct TimedFrame {
    reminders: Vec<FrameReminder>,
    playback: Vec<EntityId>,
}

impl FrameTimers {
    fn schedule(&self, reminder: FrameReminder) -> bool {
        let mut timers = self.0.borrow_mut();
        let batch = timers.entry(reminder.deadline).or_default();
        batch.reminders.push(reminder);
        batch.reminders.len() == 1
    }

    // The clock is independent of the meter. Wait at most one 60 Hz
    // frame, and keep the position even if a faster reminder takes over.
    fn next_meter(&self, id: WindowId, now: Instant) -> Option<Instant> {
        let latest = now + interval(60);
        self.0
            .borrow()
            .iter()
            .filter_map(|(&deadline, frame)| {
                (deadline <= latest
                    && frame.reminders.iter().any(|r| {
                        r.timer.is_some_and(|(window, period)| window == id && period <= interval(30)) && r.is_current()
                    }))
                .then_some(deadline)
            })
            .min()
    }

    fn follow(&self, deadline: Instant, view: EntityId) -> bool {
        let mut timers = self.0.borrow_mut();
        let Some(frame) = timers.get_mut(&deadline) else { return false };
        if !frame.playback.contains(&view) {
            frame.playback.push(view);
        }
        true
    }

    fn take(&self, deadline: Instant) -> TimedFrame {
        self.0.borrow_mut().remove(&deadline).unwrap_or_default()
    }
}

struct FrameReminder {
    view: EntityId,
    deadline: Instant,
    timer: Option<(WindowId, Duration)>,
    pending: Rc<RefCell<HashMap<EntityId, Instant>>>,
}

impl Drop for FrameReminder {
    fn drop(&mut self) {
        let mut pending = self.pending.borrow_mut();
        if pending.get(&self.view) == Some(&self.deadline) {
            pending.remove(&self.view);
        }
    }
}

impl FrameReminder {
    fn reserve(view: EntityId, deadline: Instant, pending: &Rc<RefCell<HashMap<EntityId, Instant>>>) -> Option<Self> {
        let mut requests = pending.borrow_mut();
        if requests.get(&view).is_some_and(|earlier| *earlier <= deadline) {
            return None;
        }
        requests.insert(view, deadline);
        Some(Self { view, deadline, pending: pending.clone(), timer: None })
    }

    fn is_current(&self) -> bool {
        self.pending.borrow().get(&self.view) == Some(&self.deadline)
    }

    fn notify(self, cx: &mut App) {
        if self.is_current() {
            let view = self.view;
            let timer = self.timer;
            drop(self);
            if let Some((id, period)) = timer
                && let Some(batch) = cx.try_global::<Power>().and_then(|p| p.upcoming(id, period, Instant::now()))
            {
                batch.add(view);
                return;
            }
            cx.notify(view);
        }
    }

    // Reuse a live display callback. At half refresh rate, notify() can
    // join the pending batch on the intermediate refresh too.
    fn on_shared_refresh(self, window: &Window, period: Duration) {
        window.on_next_frame(move |window, cx| {
            if nearest_refresh(Instant::now(), period, self.deadline) {
                self.notify(cx);
            } else if self.is_current() {
                self.on_shared_refresh(window, period);
            }
        });
    }

    fn after_refreshes(self, window: &Window, count: u32, batch: Option<Rc<RefreshBatch>>) {
        window.on_next_frame(move |window, cx| {
            // A busy compositor can deliver the first callback after both
            // refreshes have elapsed. Do not skip another refresh then.
            let wait = batch.as_ref().map_or_else(|| self.is_current(), |batch| batch.started.elapsed() < batch.period);
            if count > 1 && wait {
                self.after_refreshes(window, count - 1, batch);
            } else {
                if let Some(batch) = batch {
                    batch.flush(cx);
                }
                self.notify(cx);
            }
        });
    }
}

/// Asks for the next frame of the view that draws, for something of `pace`: on the
/// display's next refresh, or later where the tier holds `pace` back.
pub fn request_frame(window: &Window, cx: &App, pace: Pace) {
    let Some(power) = cx.try_global::<Power>() else {
        window.request_animation_frame();
        return;
    };
    let (interval, refreshes) = frame_pacing(window, cx, pace, &power.rates);
    let Some(interval) = interval else {
        window.request_animation_frame();
        return;
    };
    let start = epoch();
    let now = Instant::now();
    let delay = if refreshes.is_some() { interval } else { until_tick_at(now.duration_since(start), interval) };
    let Some(mut reminder) = FrameReminder::reserve(window.current_view(), now + delay, &power.pending) else { return };
    let id = window.window_handle().window_id();
    if let Some(count) = refreshes {
        // A scrolling title can request every second refresh on a fast
        // display. Its callbacks can drive the meters and markers as well.
        let shared = if count == 2 && interval <= Duration::from_millis(17) {
            Some(interval)
        } else if count == 1 && window.animation_paint_enabled() {
            window
                .refresh_interval(cx)
                .filter(|period| (Duration::from_millis(16)..=Duration::from_millis(17)).contains(period))
        } else {
            None
        };
        let batch = if let Some(period) = shared.filter(|_| window.is_window_active()) {
            if window.animation_paint_enabled() {
                power.shared_refresh.set(Some((id, window.draw_info().0, period)));
            }
            let Some(batch) = power.begin_refresh(id, period, now, reminder.view) else { return };
            Some(batch)
        } else {
            None
        };
        reminder.after_refreshes(window, count, batch);
        return;
    }
    if pace != Pace::Motion {
        if let Some(batch) = power.upcoming(id, interval, now)
            && batch.covers(reminder.deadline)
        {
            batch.add(reminder.view);
            return;
        }
        reminder.timer = Some((id, interval));
        if matches!(pace, Pace::Marker | Pace::Playing | Pace::Visual | Pace::Spectrum)
            && interval <= Duration::from_millis(34)
            && window.animation_paint_enabled()
            && window.is_window_active()
            && let Some(refresh) = window.refresh_interval(cx)
            && let Some(period) = power.shared_period(id, window.draw_info().0, refresh, interval)
        {
            reminder.on_shared_refresh(window, period);
            return;
        }
    }
    let timers = power.timers.clone();
    let deadline = reminder.deadline;
    if !timers.schedule(reminder) {
        return;
    }
    let timer = cx.background_executor().timer(delay);
    let async_cx = cx.to_async();
    cx.foreground_executor()
        .spawn(async move {
            timer.await;
            async_cx.update(|cx| {
                let batch = timers.take(deadline);
                let source = match pace {
                    Pace::Motion => "Pace: motion",
                    Pace::LyricsWords => "Pace: lyrics words",
                    Pace::Spectrum | Pace::LyricsBars => "Pace: spectrum",
                    Pace::Visual | Pace::Aurora => "Pace: visual",
                    Pace::Marquee => "Pace: marquee",
                    Pace::Marker | Pace::Playing => "Pace: marker",
                    Pace::Gap => "Pace: lyrics gap",
                };
                let _work = crate::debug::ui_work(cx, if batch.reminders.len() > 1 { "Pace: shared" } else { source });
                for reminder in batch.reminders {
                    reminder.notify(cx);
                }
                for view in batch.playback {
                    cx.notify(view);
                }
            });
        })
        .detach();
}

/// Three lines for the debug overlay: the setting, the source and the tier; the rates
/// of the animations, named as the `fps` command names them, and of the background.
pub fn describe(cx: &App) -> String {
    let (setting, source, rates) =
        cx.try_global::<Power>().map_or_default(|power| (power.setting, power.source, power.rates));
    let tier = tier(cx);
    let setting = match setting {
        PowerSetting::Auto => "auto",
        PowerSetting::Full => "full",
        PowerSetting::Saver => "saver",
    };
    let rate = |fps: Option<u32>| match fps {
        _ if !tier.draws_continuously() => tr("ui-fps-still").to_string(),
        None => tr("ui-fps-full").to_string(),
        Some(fps) => format!("{fps}"),
    };
    let label = |pace| match rates.of(pace) {
        Rate::VsyncDivided(divisor) if tier.draws_continuously() => format!("vsync/{divisor}"),
        _ => rate(max_fps(tier, pace, &rates)),
    };
    format!(
        "{setting} · {}{} → {}\nfps: spectrum {} · visual {} · marquee {}\nmarkers {} · gap {} · {} {}",
        source.name(),
        if low_power(cx) { format!(" · {}", tr("ui-power-low")) } else { String::new() },
        tier.name(),
        label(Pace::Spectrum),
        if label(Pace::Aurora) == label(Pace::Visual) {
            label(Pace::Visual)
        } else {
            format!("{} · aurora {}", label(Pace::Visual), label(Pace::Aurora))
        },
        label(Pace::Marquee),
        label(Pace::Marker),
        label(Pace::Gap),
        tr("ui-background"),
        rate(background_rate(cx)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staggered_half_rate_views_share_one_display_callback() {
        let power = Power::default();
        let now = Instant::now();
        let id = WindowId::from(1);
        let period = interval(180) * 2;
        let batch = power.begin_refresh(id, period, now, EntityId::from(1)).unwrap();
        let odd = now + interval(180);
        let second = EntityId::from(2);
        assert!(power.begin_refresh(id, period, odd, second).is_none());
        assert!(power.upcoming(id, interval(120), odd).is_none());
        assert!(power.upcoming(WindowId::from(2), interval(30), odd).is_none());
        for fps in [60, 30, 30, 3] {
            let follower = power.upcoming(id, interval(fps), odd).unwrap();
            follower.add(EntityId::from(fps as u64));
        }
        assert_eq!(*batch.views.borrow(), [second, EntityId::from(60), EntityId::from(30), EntityId::from(3)]);
        assert!(power.upcoming(id, interval(30), now + period * 2).is_none());
        drop(batch);
        assert!(power.upcoming(id, interval(30), odd).is_none());
    }

    #[test]
    fn mixed_playback_rates_fit_shared_display_frames_at_every_timer_phase() {
        let power = Power::default();
        let start = Instant::now();
        let window = WindowId::from(1);
        for (hz, divisor) in [(60, 1), (120, 2), (144, 2), (180, 2), (240, 2)] {
            let period = interval(hz) * divisor;
            for fps in [60, 30, 15] {
                for phase in 0..34 {
                    let mut elapsed = Duration::from_millis(phase);
                    let mut updates = 0_u32;
                    let mut timer = start + elapsed + until_tick_at(elapsed, interval(fps));
                    for _ in 0..hz / divisor {
                        let now = start + elapsed;
                        let batch = power.begin_refresh(window, period, now, EntityId::from(1)).unwrap();
                        elapsed += period;
                        if batch.covers(timer) {
                            updates += 1;
                            timer = start + elapsed + until_tick_at(elapsed, interval(fps));
                        }
                    }
                    assert!(updates.abs_diff(fps) <= 1, "{hz} Hz, {fps} fps, phase {phase}: {updates}");
                }
            }
        }
    }

    #[test]
    fn only_a_recent_request_in_this_window_can_drive_other_views() {
        let power = Power::default();
        let id = WindowId::from(1);
        let period = interval(60);
        let for_marker = |window, draw| power.shared_period(window, draw, period, interval(30));
        assert!(for_marker(id, 4).is_none());
        power.shared_refresh.set(Some((id, 4, period)));
        assert_eq!(for_marker(id, 4), Some(period));
        assert_eq!(for_marker(id, 5), Some(period));
        assert!(for_marker(WindowId::from(2), 5).is_none());
        assert!(for_marker(id, 6).is_none());
    }

    #[test]
    fn a_half_rate_title_can_drive_meters_only_while_its_cadence_matches() {
        let power = Power::default();
        let id = WindowId::from(1);
        for hz in [119.88, 120., 144., 180., 240.] {
            let refresh = Duration::from_secs_f64(1.0 / hz);
            let title = refresh * 2;
            power.shared_refresh.set(Some((id, 7, title)));
            assert_eq!(power.shared_period(id, 8, refresh, interval(60)), Some(title));
            assert_eq!(power.shared_period(id, 8, refresh, interval(30)), Some(title));
            assert!(power.shared_period(id, 8, refresh, interval(144)).is_none());
            assert!(power.shared_period(id, 8, interval(75), interval(60)).is_none());
        }
    }

    #[test]
    fn music_markers_keep_their_phase_on_sixty_hertz_displays() {
        let start = Instant::now();
        for hz in [59.94, 60., 60.1] {
            let period = Duration::from_secs_f64(1.0 / hz);
            for phase in 0..34 {
                let mut elapsed = Duration::from_millis(phase);
                let mut tick = start + elapsed + until_tick_at(elapsed, interval(30));
                let mut updates = 0u32;
                for _ in 0..600 {
                    elapsed += period;
                    let now = start + elapsed;
                    if nearest_refresh(now, period, tick) {
                        assert!(now <= tick + EARLY + period / 2 + Duration::from_nanos(1));
                        updates += 1;
                        tick = now + until_tick_at(elapsed, interval(30));
                    }
                }
                assert!(updates.abs_diff(300) <= 1, "{hz} Hz, phase {phase}: {updates}");
            }
        }
        let deadline = start + interval(30) - EARLY;
        assert!(nearest_refresh(start + interval(15), interval(60), deadline));
    }

    #[test]
    fn playback_joins_only_the_next_fast_tick_in_its_own_window() {
        let timers = FrameTimers::default();
        let pending = Rc::new(RefCell::new(HashMap::new()));
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let window = WindowId::from(1);
        let schedule = |id, ms, fps, owner| {
            let mut r = FrameReminder::reserve(EntityId::from(id), at(ms), &pending).unwrap();
            r.timer = Some((owner, interval(fps)));
            timers.schedule(r);
        };
        schedule(1, 1, 60, WindowId::from(2));
        schedule(2, 2, 15, window);
        schedule(3, 17, 30, window);
        assert_eq!(timers.next_meter(window, start), None);
        schedule(4, 12, 30, window);
        schedule(5, 6, 60, window);
        assert_eq!(timers.next_meter(window, start), Some(at(6)));
        let view = EntityId::from(10);
        assert!(timers.follow(at(6), view));
        assert!(timers.follow(at(6), view));
        schedule(5, 3, 15, window);
        assert_eq!(timers.next_meter(window, start), Some(at(12)));
        assert_eq!(timers.take(at(6)).playback, [view]);
        assert!(!timers.follow(at(6), view));
    }

    #[test]
    fn fixed_rates_still_share_a_timer_after_a_day() {
        let timers = FrameTimers::default();
        let pending = Rc::new(RefCell::new(HashMap::new()));
        let start = Instant::now();
        let deadline = |ms, fps| {
            let elapsed = Duration::from_secs(86400) + Duration::from_millis(ms);
            start + elapsed + until_tick_at(elapsed, interval(fps))
        };
        let slow = deadline(0, 30);
        let fast = deadline(17, 60);
        assert_eq!(fast, slow);
        let reserve = |id: u64, when| FrameReminder::reserve(EntityId::from(id), when, &pending).unwrap();
        assert!(timers.schedule(reserve(1, slow)));
        assert!(!timers.schedule(reserve(2, fast)));
        let earlier = deadline(0, 60);
        assert!(timers.schedule(reserve(1, earlier)));
        drop(timers.take(earlier));
        let batch = timers.take(slow).reminders;
        assert_eq!(batch.len(), 2);
        assert!(!batch[0].is_current());
        assert!(batch[1].is_current());
        drop(batch);
        assert!(pending.borrow().is_empty());
        assert!(timers.0.borrow().is_empty());
    }

    #[test]
    fn an_earlier_frame_request_replaces_a_later_one_for_the_same_view() {
        let pending = Rc::new(RefCell::new(HashMap::new()));
        let view = EntityId::from(1);
        let now = Instant::now();
        let slower = now + interval(30);
        let faster = now + interval(60);
        let first = FrameReminder::reserve(view, slower, &pending).expect("first reminder");
        let second = FrameReminder::reserve(view, faster, &pending).expect("earlier reminder");
        assert!(!first.is_current());
        assert!(FrameReminder::reserve(view, slower, &pending).is_none());
        drop(first);
        assert!(second.is_current());
        drop(second);
        assert!(pending.borrow().is_empty());
    }

    #[test]
    fn auto_follows_the_power() {
        assert_eq!(tier_of(PowerSetting::Auto, Source::Ac, false), Tier::Full);
        assert_eq!(tier_of(PowerSetting::Auto, Source::Unknown, false), Tier::Full);
        assert_eq!(tier_of(PowerSetting::Auto, Source::Battery, false), Tier::Battery);
        assert_eq!(tier_of(PowerSetting::Auto, Source::Ac, true), Tier::Saver);
        assert_eq!(tier_of(PowerSetting::Full, Source::Battery, true), Tier::Full);
        assert_eq!(tier_of(PowerSetting::Saver, Source::Ac, false), Tier::Saver);
    }

    #[test]
    fn tiers_hold_back_what_matters_least_first() {
        let rates = Rates::default();
        let fps = |tier, pace| max_fps(tier, pace, &rates);
        for pace in [Pace::Spectrum, Pace::Visual] {
            assert_eq!(fps(Tier::Full, pace), Some(60));
        }
        assert_eq!(fps(Tier::Full, Pace::Motion), None);
        assert_eq!(fps(Tier::Full, Pace::Marquee), Some(60));
        assert_eq!(fps(Tier::Battery, Pace::Marquee), Some(60));
        assert_eq!(fps(Tier::Saver, Pace::Marquee), Some(30), "held back, though titles stand still there");
        assert_eq!(fps(Tier::Full, Pace::Marker), Some(30), "the markers are too small for more");
        assert_eq!(fps(Tier::Full, Pace::Gap), Some(15));
        assert_eq!(fps(Tier::Battery, Pace::Marker), Some(30));
        assert_eq!(fps(Tier::Battery, Pace::Spectrum), Some(60));
        assert_eq!(fps(Tier::Saver, Pace::Marker), Some(20));
        assert_eq!(fps(Tier::Saver, Pace::Visual), Some(30));
        assert_eq!(fps(Tier::Saver, Pace::Motion), None, "transitions stay smooth");
    }

    #[test]
    fn only_auroras_default_rate_changes_on_battery() {
        let mut rates = Rates::default();
        assert_eq!(max_fps(Tier::Full, Pace::Aurora, &rates), Some(60));
        assert_eq!(max_fps(Tier::Battery, Pace::Aurora, &rates), Some(30));
        assert_eq!(max_fps(Tier::Battery, Pace::Visual, &rates), Some(60));
        for rate in [Rate::Fps(45), Rate::Fps(20), Rate::Vsync, Rate::VsyncDivided(2)] {
            rates.visual = rate;
            assert_eq!(max_fps(Tier::Battery, Pace::Aurora, &rates), chosen_fps(Pace::Visual, &rates));
        }
    }

    #[test]
    fn rates_share_one_grid_so_their_frames_coincide() {
        let ms = |ms: f64| Duration::from_secs_f64(ms / 1000.0);
        let at = |elapsed: f64, fps: u32| elapsed + until_tick_at(ms(elapsed), interval(fps)).as_secs_f64() * 1000.0;
        let early = EARLY.as_secs_f64() * 1000.0;
        // Drawn a little before or after a point of the grid: the next point.
        assert!((at(1000.0 - early + 1.0, 60) - (1000.0 + 1000.0 / 60.0 - early)).abs() < 0.01);
        assert!((at(1003.0, 60) - (1000.0 + 1000.0 / 60.0 - early)).abs() < 0.01);
        // 30 and 15 frames a second land on points of 60.
        for fps in [30, 15] {
            let point = at(1003.0, fps) + early;
            let sixtieths = point / (1000.0 / 60.0);
            assert!((sixtieths - sixtieths.round()).abs() < 1e-6, "{fps}: {point}");
        }
    }

    #[test]
    fn word_fill_follows_the_display_even_during_faster_repaints() {
        let rates = Rates { markers: Rate::Fps(12), spectrum: Rate::Vsync, ..Rates::default() };
        assert_eq!(rates.of(Pace::LyricsWords), Rate::Default);
        assert_eq!(max_fps(Tier::Full, Pace::LyricsWords, &rates), Some(60));
        assert_eq!(max_fps(Tier::Saver, Pace::LyricsWords, &rates), Some(30));
        for (hz, expected) in [(60, 60), (90, 90), (120, 60), (144, 72), (180, 90), (240, 120)] {
            let fps = hz / lyrics_divisor(interval(hz));
            let tick = PlayingTick::default();
            assert!(tick.advance(Duration::ZERO, fps));
            let draws =
                (1..=hz).filter(|i| tick.advance(Duration::from_secs_f64(f64::from(*i) / f64::from(hz)), fps)).count();
            assert_eq!(fps, expected);
            assert_eq!(draws, expected as usize);
        }
    }

    #[test]
    fn playing_effects_reuse_their_value_during_faster_window_redraws() {
        for rate in [Rate::Default, Rate::Vsync, Rate::VsyncDivided(2), Rate::Fps(240), Rate::Fps(12)] {
            let rates = Rates { markers: rate, ..Rates::default() };
            let fps = max_fps(Tier::Full, Pace::Playing, &rates).unwrap();
            assert_eq!(fps, if rate == Rate::Fps(12) { 12 } else { 30 });
            for hz in [60, 120, 144, 170, 180, 240] {
                let sample = PlayingTick::default();
                assert!(sample.advance(Duration::ZERO, fps));
                let updates = (1..=hz)
                    .filter(|i| sample.advance(Duration::from_secs_f64(f64::from(*i) / f64::from(hz)), fps))
                    .count();
                assert_eq!(updates, fps as usize);
            }
        }
    }

    #[test]
    fn rates_set_replace_the_defaults_and_tiers_still_hold_them_back() {
        let rates = Rates { spectrum: Rate::Vsync, markers: Rate::Vsync, marquee: Rate::Fps(24), ..Rates::default() };
        assert_eq!(max_fps(Tier::Full, Pace::Spectrum, &rates), None);
        assert_eq!(max_fps(Tier::Full, Pace::Marquee, &rates), Some(24));
        assert_eq!(max_fps(Tier::Full, Pace::Visual, &rates), Some(60), "the rest keep theirs");
        assert_eq!(max_fps(Tier::Battery, Pace::Marker, &rates), Some(30), "battery holds the markers back");
        assert_eq!(max_fps(Tier::Saver, Pace::Spectrum, &rates), Some(30));
        assert_eq!(max_fps(Tier::Saver, Pace::Marquee, &rates), Some(24), "the lower of the two");
        let motion = Rates { gap: Rate::Fps(5), ..Rates::default() };
        assert_eq!(max_fps(Tier::Full, Pace::Gap, &motion), Some(5));
        assert_eq!(max_fps(Tier::Full, Pace::Motion, &motion), None);
    }

    #[test]
    fn only_the_saver_tier_keeps_what_moves_still() {
        assert!(Tier::Full.draws_continuously());
        assert!(Tier::Battery.draws_continuously(), "battery keeps today's reduced rates");
        assert!(!Tier::Saver.draws_continuously());
    }

    #[test]
    fn only_the_saver_tier_hides_the_spectra() {
        assert!(Tier::Full.shows_spectrum());
        assert!(Tier::Battery.shows_spectrum());
        assert!(!Tier::Saver.shows_spectrum());
        // Low Power Mode with `auto`, and the `saver` setting, hide them; `full` never does.
        assert!(!tier_of(PowerSetting::Auto, Source::Ac, true).shows_spectrum());
        assert!(!tier_of(PowerSetting::Saver, Source::Ac, false).shows_spectrum());
        assert!(tier_of(PowerSetting::Full, Source::Battery, true).shows_spectrum());
    }

    #[test]
    fn background_windows() {
        assert_eq!(background_fps(InactiveRate::Auto, Tier::Full), None);
        assert_eq!(background_fps(InactiveRate::Auto, Tier::Battery), Some(30));
        assert_eq!(background_fps(InactiveRate::Fps(60), Tier::Saver), Some(60));
        assert_eq!(background_fps(InactiveRate::Fps(0), Tier::Full), Some(1));
        assert_eq!(interval(30), Duration::from_secs_f64(1.0 / 30.0));
    }
}
