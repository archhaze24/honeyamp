//! Handle the mouse's back and forward buttons once per native window.
use std::time::Duration;

use gpui::{
    App, Context, DispatchPhase, MouseButton, MouseDownEvent, MouseExitEvent, MouseUpEvent, NavigationDirection,
    Styled, Task, Window, canvas,
};
use honeyamp_core::command::{Change, Command};

use crate::api::external;
use crate::dispatch::{self, Action, Origin};
use crate::palette::LiveState;

const HOLD_DELAY: Duration = Duration::from_millis(350);
const REPEAT: Duration = Duration::from_millis(40);

#[derive(Default)]
struct Buttons {
    // Dropping the task cancels a hold, including when its window closes.
    held: Option<(NavigationDirection, Task<()>)>,
}

/// A tap changes the volume by five points. Only a hold uses single steps.
struct Hold {
    step: i64,
    device_target: Option<i64>,
}

impl Hold {
    fn new(direction: NavigationDirection, device_volume: Option<u8>) -> Self {
        let step = match direction {
            NavigationDirection::Back => -1,
            NavigationDirection::Forward => 1,
        };
        Self { step, device_target: device_volume.map(i64::from) }
    }

    fn tap(&mut self) -> Change {
        let change = Change::By(5 * self.step);
        self.device_target = self.device_target.map(|v| change.apply(v));
        change
    }

    fn next(&mut self, current: u8) -> Option<Change> {
        // Slow devices coalesce absolute volume commands, just like slider drags.
        let target = self.device_target.unwrap_or(i64::from(current)) + self.step;
        if !(0..=100).contains(&target) {
            return None;
        }
        if self.device_target.is_some() {
            self.device_target = Some(target);
            Some(Change::To(target))
        } else {
            Some(Change::By(self.step))
        }
    }
}

fn post(change: Change, cx: &mut App) {
    dispatch::post(Action::Command(Command::Volume(change)), Origin::Gesture, cx);
}

impl Buttons {
    fn press(&mut self, direction: NavigationDirection, window: &mut Window, cx: &mut Context<Self>) {
        if self.held.as_ref().is_some_and(|(active, _)| *active == direction) {
            return;
        }
        let owner = external::device_owner(cx).cloned();
        let mut hold = Hold::new(direction, external::snapshot(cx).and_then(|s| s.volume));
        post(hold.tap(), cx);
        if owner.is_some() && hold.device_target.is_none() {
            self.held = None;
            return;
        }
        let task = cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(HOLD_DELAY).await;
            loop {
                let again = cx.update(|window, cx| {
                    let bounds = gpui::Bounds::new(gpui::Point::default(), window.viewport_size());
                    if !window.is_window_active()
                        || !bounds.contains(&window.mouse_position())
                        || external::device_owner(cx) != owner.as_ref()
                    {
                        return false;
                    }
                    let volume = match external::snapshot(cx) {
                        Some(device) => device.volume,
                        None => cx.try_global::<LiveState>().and_then(|s| s.0.as_ref()).map(|s| s.volume),
                    };
                    let Some(change) = volume.and_then(|v| hold.next(v)) else { return false };
                    post(change, cx);
                    true
                });
                if !matches!(again, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(REPEAT).await;
            }
        });
        self.held = Some((direction, task));
    }

    fn release(&mut self, direction: NavigationDirection) {
        if self.held.as_ref().is_some_and(|(active, _)| *active == direction) {
            self.held = None;
        }
    }
}

/// Register before click handlers so a volume change cannot dismiss a dialog or move focus.
pub(crate) fn listen(window: &mut Window, cx: &mut App) -> gpui::Canvas<()> {
    let buttons = window.use_keyed_state("volume-buttons", cx, |window, cx: &mut Context<Buttons>| {
        cx.observe_window_activation(window, |this, window, _| {
            if !window.is_window_active() {
                this.held = None;
            }
        })
        .detach();
        Buttons::default()
    });
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let press = buttons.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && let MouseButton::Navigate(direction) = event.button
                {
                    press.update(cx, |this, cx| this.press(direction, window, cx));
                    cx.stop_propagation();
                }
            });
            let release = buttons.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && let MouseButton::Navigate(direction) = event.button
                {
                    release.update(cx, |this, _| this.release(direction));
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    buttons.update(cx, |this, _| this.held = None);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;
    use NavigationDirection::{Back, Forward};

    #[test]
    fn tap_once_then_follow_local_changes_to_either_limit() {
        for (dir, delta, limit) in [(Forward, 1, 100), (Back, -1, 0)] {
            let mut hold = Hold::new(dir, None);
            assert_eq!(hold.tap(), Change::By(delta * 5));
            assert_eq!(hold.next(50), Some(Change::By(delta)));
            assert_eq!(hold.next(limit), None);
        }
    }

    #[test]
    fn slow_reports_do_not_repeat_or_overshoot_a_device_setting() {
        for (dir, start, delta) in [(Forward, 93, 1), (Back, 7, -1)] {
            let mut hold = Hold::new(dir, Some(start));
            let tapped = hold.tap().apply(i64::from(start));
            assert_eq!(hold.next(start), Some(Change::To(tapped + delta)));
            assert_eq!(hold.next(start), Some(Change::To(tapped + 2 * delta)));
            assert_eq!(hold.next(start), None);
        }
    }
}
