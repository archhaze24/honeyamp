//! Playback order controls. Both buttons use the same markers for a group of
//! tracks and the same transition as the speaker slash.

use gpui::{Context, SharedString, Window, div, prelude::*, px, svg};
use honeyamp_i18n::tr;

use super::{PlayerBar, PlayerBarEvent, transport::transition};
use crate::{
    controls::{Tooltip, button_surface},
    motion::{Clock, Time, Tween},
    theme::radius,
    tint::{Palette, mix},
};

/// Which units are shuffled in the queue.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ShuffleMode {
    /// Keep queue order.
    #[default]
    Off,
    /// Shuffle individual tracks.
    Tracks,
    /// Shuffle whole albums and playlists.
    Albums,
}

/// What to play again on reaching its end.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RepeatMode {
    /// No repeat.
    #[default]
    Off,
    /// The whole queue.
    All,
    /// The current album or playlist.
    Block,
    /// The current track.
    One,
}

#[derive(Default)]
pub(super) struct Modes {
    shuffle: ShuffleMode,
    repeat: RepeatMode,
    shuffle_icon: Indicator,
    repeat_icon: Indicator,
}

impl PlayerBar {
    /// Show the shuffle and repeat modes currently applied to the queue.
    pub fn set_modes(&mut self, shuffle: ShuffleMode, repeat: RepeatMode, cx: &mut Context<Self>) {
        let modes = &mut self.modes;
        if (modes.shuffle, modes.repeat) == (shuffle, repeat) {
            return;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        modes.shuffle = shuffle;
        modes.repeat = repeat;
        modes.shuffle_icon.set([shuffle != ShuffleMode::Off, shuffle == ShuffleMode::Albums, false], clock, now);
        modes.repeat_icon.set(
            [repeat != RepeatMode::Off, repeat == RepeatMode::Block, repeat == RepeatMode::One],
            clock,
            now,
        );
        cx.notify();
    }

    fn shuffle_label(&self) -> SharedString {
        tr(match self.modes.shuffle {
            ShuffleMode::Off => "ui-shuffle-off",
            ShuffleMode::Tracks => "app-shuffle-tracks",
            ShuffleMode::Albums => "app-shuffle-albums",
        })
        .into()
    }

    fn repeat_label(&self) -> SharedString {
        tr(match self.modes.repeat {
            RepeatMode::Off => "ui-repeat-off",
            RepeatMode::All => "ui-repeat-all",
            RepeatMode::Block => "ui-repeat-block",
            RepeatMode::One => "ui-repeat-one",
        })
        .into()
    }
}

impl Modes {
    pub(super) fn row(
        &self,
        controls: super::DeviceControls,
        now: Time,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<PlayerBar>,
    ) -> impl IntoElement {
        let mut button = |id, event, label: fn(&PlayerBar) -> SharedString, icon: &Indicator, glyph: &'static [u8]| {
            let bar = cx.entity();
            if icon.0.iter().any(|tween| !tween.done(now)) {
                crate::debug::animate(window, cx, "playback modes");
            }
            button_surface(id, palette.white(0.0), palette.white(0.1), window, cx)
                .size(px(28.0))
                .flex_none()
                .relative()
                .rounded(px(radius::ROW))
                .tooltip(move |_, cx| Tooltip::observing(&bar, label, cx))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event)))
                .child(icon.draw(glyph, palette, now))
        };
        div()
            .flex()
            .gap(px(2.0))
            .children(controls.shuffle.then(|| {
                button(
                    "shuffle",
                    PlayerBarEvent::Shuffle,
                    PlayerBar::shuffle_label,
                    &self.shuffle_icon,
                    include_bytes!("shuffle.svg"),
                )
            }))
            .children(controls.repeat.then(|| {
                button(
                    "repeat",
                    PlayerBarEvent::Repeat,
                    PlayerBar::repeat_label,
                    &self.repeat_icon,
                    include_bytes!("repeat.svg"),
                )
            }))
    }
}

// Animate activation and the two badges independently. Reversing mid-cycle
// keeps the current shape even when the new target skips a mode.
struct Indicator([Tween; 3]);

impl Default for Indicator {
    fn default() -> Self {
        Self([Tween::fixed(0.0); 3])
    }
}

impl Indicator {
    fn set(&mut self, targets: [bool; 3], clock: &Clock, now: Time) {
        for (tween, target) in self.0.iter_mut().zip(targets.map(f32::from)) {
            if tween.target() != target {
                *tween = transition(tween.value(now), target, clock, now);
            }
        }
    }

    fn draw(&self, glyph: &'static [u8], palette: &Palette, now: Time) -> impl IntoElement {
        let [active, group, one] = self.0.map(|tween| tween.value(now));
        let color = mix(palette.text_2, palette.accent_soft, active);
        let badge = (group + one).min(1.0);
        let dot = 3.0 * active;
        // Move each SVG at a fixed size so the renderer can reuse its raster.
        let symbol = |data: &'static [u8], x, y, size| {
            svg().data(data).absolute().left(px(x)).top(px(y)).size(px(size)).text_color(color)
        };
        div()
            .absolute()
            .inset_0()
            // Match the speaker's 12 px of visible ink. Only the badge moves vertically.
            .child(symbol(glyph, 7.0 - 2.0 * badge, 7.0, 14.0))
            .when(dot > 0.0, |icon| {
                icon.child(
                    div()
                        .absolute()
                        .left(px(14.0 - dot / 2.0))
                        .top(px(24.0 - dot / 2.0))
                        .size(px(dot))
                        .rounded_full()
                        .bg(color),
                )
            })
            .when(group > 0.0, |icon| {
                icon.child(symbol(include_bytes!("group.svg"), 18.0, 16.0 - 5.0 * (1.0 - group), 8.0).opacity(group))
            })
            .when(one > 0.0, |icon| {
                icon.child(symbol(include_bytes!("one.svg"), 18.0, 16.0 + 5.0 * (1.0 - one), 8.0).opacity(one))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling_through_badges_keeps_the_current_position_and_settles() {
        let clock = Clock::new();
        let start = Time(0.0);
        let mut icon = Indicator::default();
        icon.set([true, true, false], &clock, start);
        let mid = start.after(0.09);
        let before = icon.0.map(|tween| tween.value(mid));
        icon.set([true, false, true], &clock, mid);
        assert_eq!(icon.0.map(|tween| tween.value(mid)), before);
        let end = mid.after(0.2);
        assert_eq!(icon.0.map(|tween| tween.value(end)), [1.0, 0.0, 1.0]);
        assert!(icon.0.iter().all(|tween| tween.done(end)));
    }

    #[test]
    fn reduced_motion_changes_the_badge_immediately() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let now = Time(0.0);
        let mut icon = Indicator::default();
        icon.set([true, false, true], &clock, now);
        icon.set([true, true, false], &clock, now);
        assert_eq!(icon.0.map(|tween| tween.value(now)), [1.0, 1.0, 0.0]);
        assert!(icon.0.iter().all(|tween| tween.done(now)));
    }
}
