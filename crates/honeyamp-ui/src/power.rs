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

use std::{cell::RefCell, collections::HashSet, time::Duration};

use gpui::{App, EntityId, Global, PowerMode, Window};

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
            Source::Unknown => "unknown",
            Source::Ac => "AC",
            Source::Battery => "battery",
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
            Tier::Full => "full",
            Tier::Battery => "battery",
            Tier::Saver => "saver",
        }
    }

    /// Whether what would draw on every frame for as long as music plays does so: the
    /// spectra, the playing markers, the popup's equalizer, the menu bar panel's
    /// spectrum, the visual behind the full-screen lyrics, the About card's ambience,
    /// titles that scroll because they do not fit. Not in the saver tier: there they
    /// settle into their resting shapes and stand still (the visual is not drawn, the
    /// titles end in an ellipsis), so that a window that shows them costs next to
    /// nothing. What moves once, on an event (a panel opening, the lyrics moving to the
    /// next line), still moves.
    ///
    /// The one rule for it: everything that draws continuously asks [`still`].
    pub fn draws_continuously(self) -> bool {
        self != Tier::Saver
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
    /// The small markers that move with the music: the playing track's bars in the
    /// grid and the queue, the popup's equalizer, the menu bar panel's spectrum.
    Marker,
    /// The visualization behind the full-screen lyrics.
    Visual,
    /// Something that changes slowly, over seconds, such as the dots of an instrumental
    /// gap lighting up: at most [`SLOW_FPS`] frames a second in every tier.
    Slow,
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
/// The rate of the small markers outside the saver tier: they are a few pixels tall, and
/// more frames than this would cost without showing.
pub const MARKER_FPS: u32 = 30;
/// The rates in the saver tier: the markers, and the spectrum and the visual.
pub const SAVER_MARKER_FPS: u32 = 20;
/// See [`SAVER_MARKER_FPS`].
pub const SAVER_FPS: u32 = 30;
/// The rate of what changes slowly ([`Pace::Slow`]), in every tier.
pub const SLOW_FPS: u32 = 15;
/// How much earlier than the held rate's interval a view is told to draw again: the
/// frame then lands on the display's next refresh at about the interval.
const EARLY: Duration = Duration::from_millis(4);

/// The most frames a second a tier allows `pace`; `None` is every refresh.
pub fn max_fps(tier: Tier, pace: Pace) -> Option<u32> {
    match (tier, pace) {
        (_, Pace::Slow) => Some(SLOW_FPS),
        (Tier::Full | Tier::Battery, Pace::Marker) => Some(MARKER_FPS),
        (_, Pace::Motion) | (Tier::Full | Tier::Battery, Pace::Spectrum | Pace::Visual) => None,
        (Tier::Saver, Pace::Marker) => Some(SAVER_MARKER_FPS),
        (Tier::Saver, Pace::Spectrum | Pace::Visual) => Some(SAVER_FPS),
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

/// What the application told about the power, a GPUI global.
#[derive(Default)]
pub struct Power {
    setting: PowerSetting,
    source: Source,
    inactive: InactiveRate,
    /// The views told to draw again later, which need no second reminder.
    pending: RefCell<HashSet<EntityId>>,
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

/// The most frames a second `pace` may draw in `window` now; `None` is every refresh.
pub fn rate(window: &Window, cx: &App, pace: Pace) -> Option<u32> {
    let tier = tier(cx);
    let own = max_fps(tier, pace);
    let background = if window.is_window_active() { None } else { background_rate(cx) };
    match (own, background) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Asks for the next frame of the view that draws, for something of `pace`: on the
/// display's next refresh, or later where the tier holds `pace` back.
pub fn request_frame(window: &Window, cx: &App, pace: Pace) {
    let Some(fps) = rate(window, cx, pace) else {
        window.request_animation_frame();
        return;
    };
    let Some(power) = cx.try_global::<Power>() else {
        window.request_animation_frame();
        return;
    };
    let view = window.current_view();
    if !power.pending.borrow_mut().insert(view) {
        return;
    }
    let delay = interval(fps).saturating_sub(EARLY);
    let timer = cx.background_executor().timer(delay);
    let async_cx = cx.to_async();
    cx.foreground_executor()
        .spawn(async move {
            timer.await;
            async_cx.update(|cx| {
                if let Some(power) = cx.try_global::<Power>() {
                    power.pending.borrow_mut().remove(&view);
                }
                cx.notify(view);
            });
        })
        .detach();
}

/// Two lines for the debug overlay: the setting, the source and the tier; the rates it
/// holds things to.
pub fn describe(cx: &App) -> String {
    let (setting, source) = cx.try_global::<Power>().map_or_default(|power| (power.setting, power.source));
    let tier = tier(cx);
    let setting = match setting {
        PowerSetting::Auto => "auto",
        PowerSetting::Full => "full",
        PowerSetting::Saver => "saver",
    };
    let rate = |fps: Option<u32>| match fps {
        _ if !tier.draws_continuously() => "still".to_string(),
        None => "full".to_string(),
        Some(fps) => format!("{fps}"),
    };
    format!(
        "{setting} · {}{} → {}\nfps: markers {} · spectrum {} · background {}",
        source.name(),
        if low_power(cx) { " · Low Power Mode" } else { "" },
        tier.name(),
        rate(max_fps(tier, Pace::Marker)),
        rate(max_fps(tier, Pace::Spectrum)),
        rate(background_rate(cx)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for pace in [Pace::Motion, Pace::Spectrum, Pace::Visual] {
            assert_eq!(max_fps(Tier::Full, pace), None);
        }
        assert_eq!(max_fps(Tier::Full, Pace::Marker), Some(30), "the markers are too small for more");
        assert_eq!(max_fps(Tier::Battery, Pace::Marker), Some(30));
        assert_eq!(max_fps(Tier::Battery, Pace::Spectrum), None);
        assert_eq!(max_fps(Tier::Saver, Pace::Marker), Some(20));
        assert_eq!(max_fps(Tier::Saver, Pace::Visual), Some(30));
        assert_eq!(max_fps(Tier::Saver, Pace::Motion), None, "transitions stay smooth");
    }

    #[test]
    fn only_the_saver_tier_keeps_what_moves_still() {
        assert!(Tier::Full.draws_continuously());
        assert!(Tier::Battery.draws_continuously(), "battery keeps today's reduced rates");
        assert!(!Tier::Saver.draws_continuously());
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
