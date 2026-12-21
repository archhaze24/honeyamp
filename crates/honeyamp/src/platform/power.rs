//! Where the power comes from, and the frame rates that follow from it.
//!
//! [`install`] tells [`honeyamp_ui::power`] whether the machine runs on mains power or
//! on its battery, and again whenever that changes: macOS reports it through IOKit's
//! power source notifications, Linux through `/sys/class/power_supply` and Windows
//! through `GetSystemPowerStatus`, both read every few seconds. The system's Low Power
//! Mode GPUI reads itself.
//!
//! The frame rates of what moves follow at once ([`honeyamp_ui::power`] reads the
//! state with every frame it asks for). GPUI's own limits of a window, which also
//! hold back what is not an animation, are fixed when the window opens
//! ([`limit_frames`]): a change of `appearance.inactive_fps` reaches the main window
//! when it next opens, the search popup and the menu bar panel each time they open.

use std::time::Duration;

use gpui::{App, AsyncApp, WindowOptions};
use honeyamp_core::command::{Animation, FrameRate, FrameRates, PowerSetting as CoreSetting};
use honeyamp_core::config::InactiveFps;
use honeyamp_ui::power::{self, InactiveRate, PowerSetting, Rate, Rates, Source};

/// GPUI's limit under serious thermal pressure: its own default.
const THERMAL_INTERVAL: Duration = Duration::from_micros(16_667);

/// Tells the frame rates where the power comes from now, and keeps telling them.
pub(crate) fn install(cx: &mut App) {
    power::set_source(cx, current());
    watch(cx);
}

/// Follows the player's `power` setting.
pub(crate) fn apply_setting(setting: CoreSetting, cx: &mut App) {
    let setting = match setting {
        CoreSetting::Auto => PowerSetting::Auto,
        CoreSetting::Full => PowerSetting::Full,
        CoreSetting::Saver => PowerSetting::Saver,
    };
    if cx.try_global::<power::Power>().is_none_or(|power| power.setting() != setting) {
        power::set_setting(cx, setting);
    }
}

/// Follows the frame rates the player keeps for the `fps` command.
pub(crate) fn apply_rates(fps: FrameRates, cx: &mut App) {
    let rate = |animation| match fps.get(animation) {
        FrameRate::Default => Rate::Default,
        FrameRate::Vsync => Rate::Vsync,
        FrameRate::VsyncDivided(divisor) => Rate::VsyncDivided(u32::from(divisor)),
        FrameRate::Fps(fps) => Rate::Fps(u32::from(fps)),
    };
    let rates = Rates {
        spectrum: rate(Animation::Spectrum),
        visual: rate(Animation::Visual),
        marquee: rate(Animation::Marquee),
        markers: rate(Animation::Markers),
        gap: rate(Animation::Gap),
    };
    if cx.try_global::<power::Power>().is_none_or(|power| power.rates() != rates) {
        power::set_rates(cx, rates);
    }
}

/// The rates set with the `fps` command, as the `fps` note says them:
/// `spectrum 60 · visual vsync · …`, honeyamp's own rate where none is set.
pub(crate) fn rates_text(fps: FrameRates) -> String {
    let text = |animation: Animation| {
        let pace = match animation {
            Animation::Spectrum => power::Pace::Spectrum,
            Animation::Visual => power::Pace::Visual,
            Animation::Marquee => power::Pace::Marquee,
            Animation::Markers => power::Pace::Marker,
            Animation::Gap => power::Pace::Gap,
        };
        let rate = fps.get(animation);
        let name = match rate {
            FrameRate::Default if matches!(animation, Animation::Marquee | Animation::Visual) => rate.name(),
            FrameRate::Default => power::default_fps(pace).map_or_else(|| "vsync".to_string(), |fps| fps.to_string()),
            rate => rate.name(),
        };
        format!("{} {name}", animation.name())
    };
    Animation::ALL.into_iter().map(text).collect::<Vec<_>>().join(" · ")
}

/// Follows the config's `appearance.inactive_fps`. (Its `power` reaches
/// [`apply_setting`] through the player, which keeps the setting.)
pub(crate) fn apply_inactive_fps(fps: InactiveFps, cx: &mut App) {
    power::set_inactive(cx, inactive_rate(fps));
}

fn inactive_rate(fps: InactiveFps) -> InactiveRate {
    match fps {
        InactiveFps::Auto => InactiveRate::Auto,
        InactiveFps::Fps(fps) => InactiveRate::Fps(fps),
    }
}

/// Sets GPUI's frame limits of a window about to open from the power settings:
///
/// - In the background: none with `inactive_fps = "auto"`, where the animations hold
///   themselves to the rate of the moment ([`honeyamp_ui::power`]), so that a window
///   behind another draws at the full rate on mains power; a fixed rate otherwise.
/// - In Low Power Mode: the saver rate, except with `power = "full"`.
/// - Under thermal pressure: GPUI's own 60 frames a second.
pub(crate) fn limit_frames(options: &mut WindowOptions, cx: &App) {
    let (setting, inactive) = cx
        .try_global::<power::Power>()
        .map_or((PowerSetting::Auto, InactiveRate::Auto), |power| (power.setting(), power.inactive()));
    options.inactive_frame_interval = match inactive {
        InactiveRate::Auto => None,
        InactiveRate::Fps(fps) => Some(power::interval(fps)),
    };
    options.low_power_frame_interval = (setting != PowerSetting::Full).then(|| power::interval(power::SAVER_FPS));
    options.thermal_frame_interval = Some(THERMAL_INTERVAL);
}

/// How often Linux and Windows are asked where the power comes from.
#[cfg(any(target_os = "linux", target_os = "windows"))]
const POLL: Duration = Duration::from_secs(10);

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn watch(cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor().timer(POLL).await;
            let source = cx.background_executor().spawn(async { current() }).await;
            cx.update(|cx| {
                if cx.try_global::<power::Power>().is_none_or(|power| power.source() != source) {
                    power::set_source(cx, source);
                }
            });
        }
    })
    .detach();
}

/// Where the power comes from, as `/sys/class/power_supply` says: mains power when a
/// mains supply is online, the battery when one is discharging (or no mains supply
/// is online beside a battery), unknown on a machine with neither.
#[cfg(target_os = "linux")]
fn current() -> Source {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else { return Source::Unknown };
    let supplies = entries.flatten().map(|entry| {
        let path = entry.path();
        let read = |name: &str| std::fs::read_to_string(path.join(name)).unwrap_or_default().trim().to_string();
        (read("type"), read("online"), read("status"))
    });
    source_of(supplies)
}

/// [`current`] from each supply's `type`, `online` and `status`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn source_of(supplies: impl IntoIterator<Item = (String, String, String)>) -> Source {
    let (mut mains, mut mains_online, mut battery, mut discharging) = (false, false, false, false);
    for (kind, online, status) in supplies {
        match kind.as_str() {
            "Mains" | "USB" => {
                mains = true;
                mains_online |= online == "1";
            }
            "Battery" => {
                battery = true;
                discharging |= status == "Discharging";
            }
            _ => {}
        }
    }
    if discharging || (battery && mains && !mains_online) {
        Source::Battery
    } else if mains_online {
        Source::Ac
    } else {
        Source::Unknown
    }
}

#[cfg(target_os = "macos")]
fn watch(cx: &mut App) {
    let Some(changes) = super::macos::power_source::watch() else { return };
    cx.spawn(async move |cx: &mut AsyncApp| {
        while changes.recv().await.is_ok() {
            let source = current();
            cx.update(|cx| power::set_source(cx, source));
        }
    })
    .detach();
}

#[cfg(target_os = "macos")]
fn current() -> Source {
    match super::macos::power_source::providing() {
        Some(super::macos::power_source::Providing::Ac) => Source::Ac,
        Some(super::macos::power_source::Providing::Battery) => Source::Battery,
        None => Source::Unknown,
    }
}

/// Where the power comes from, as `GetSystemPowerStatus` says.
#[cfg(target_os = "windows")]
fn current() -> Source {
    match super::windows::on_mains_power() {
        Some(true) => Source::Ac,
        Some(false) => Source::Battery,
        None => Source::Unknown,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn watch(_: &mut App) {}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn current() -> Source {
    Source::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supply(kind: &str, online: &str, status: &str) -> (String, String, String) {
        (kind.to_string(), online.to_string(), status.to_string())
    }

    #[test]
    fn linux_power_supplies() {
        assert_eq!(source_of([]), Source::Unknown, "a desktop without supplies");
        assert_eq!(source_of([supply("Mains", "1", "")]), Source::Ac);
        let laptop = |online: &str, status: &str| [supply("Mains", online, ""), supply("Battery", "", status)];
        assert_eq!(source_of(laptop("1", "Charging")), Source::Ac);
        assert_eq!(source_of(laptop("1", "Full")), Source::Ac);
        assert_eq!(source_of(laptop("0", "Discharging")), Source::Battery);
        assert_eq!(source_of(laptop("0", "Not charging")), Source::Battery, "mains supply offline");
        assert_eq!(source_of([supply("Battery", "", "Discharging")]), Source::Battery);
        assert_eq!(source_of([supply("Battery", "", "Unknown")]), Source::Unknown);
    }

    #[test]
    fn windows_open_with_the_limits_of_the_settings() {
        assert_eq!(inactive_rate(InactiveFps::Fps(24)), InactiveRate::Fps(24));
        assert_eq!(inactive_rate(InactiveFps::Auto), InactiveRate::Auto);
    }
}
