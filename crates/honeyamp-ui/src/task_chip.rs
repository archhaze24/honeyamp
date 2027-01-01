//! The status of long-running work (a rescan, building the caches): a small chip that
//! says what runs and how far it is, with a thin progress line along its bottom.
//!
//! The chip lives beside the seek bar and folds down to a percentage. It opens its
//! room and fades in when work starts, and closes and fades out when the work is over:
//! nothing in the bar jumps aside. With reduced motion the room opens at once and only
//! the fade remains. A chip whose work can be stopped stops it on a click; its tooltip
//! says so.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, FontWeight, Pixels, Rgba, SharedString, Window, canvas, div, fill, linear_color_stop,
    linear_gradient, prelude::*, px,
};

use crate::{
    controls::Tooltip,
    fades::{ChangingLabel, Reveal},
    motion::{Clock, Motion, Time, Tween},
    theme::{tabular, text},
    tint::Palette,
};

/// The full width of the chip, independent of the changing numbers.
pub const CHIP_WIDTH: f32 = 156.0;
const PROGRESS: Motion = Motion { moves: true, ..Motion::FADE };

/// What to do when the chip is clicked.
pub type ChipAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the chip shows.
#[derive(Clone)]
pub struct TaskChip {
    /// Which work it is: another key is another task.
    pub key: u64,
    /// What runs: `Building caches`.
    pub label: SharedString,
    /// How far it is: `42% · 12 min left`.
    pub detail: SharedString,
    /// How much is done, 0 to 1; `None` while it is not known (the line stays empty).
    pub fraction: Option<f32>,
    /// The tooltip: the whole story, and how to stop the work.
    pub tooltip: SharedString,
    /// What a click does: stops the work. `None` for work that cannot be stopped.
    pub on_click: Option<ChipAction>,
}

impl std::fmt::Debug for TaskChip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskChip")
            .field("key", &self.key)
            .field("label", &self.label)
            .field("detail", &self.detail)
            .field("fraction", &self.fraction)
            .finish_non_exhaustive()
    }
}

/// The chip as the player bar keeps it: what it shows, and how far it has appeared.
#[derive(Debug)]
pub struct ChipSlot {
    /// What it shows, kept while it fades out.
    chip: Option<TaskChip>,
    /// How far it has appeared: the width it takes in the bar, and its opacity.
    reveal: Reveal,
    progress: Tween,
    progress_tick: Option<gpui::Entity<()>>,
    label: ChangingLabel,
    detail: ChangingLabel,
}

impl Default for ChipSlot {
    fn default() -> Self {
        Self {
            chip: None,
            reveal: Reveal::new(false),
            progress: Tween::fixed(0.0),
            progress_tick: None,
            label: ChangingLabel::default(),
            detail: ChangingLabel::default(),
        }
    }
}

impl ChipSlot {
    /// Shows `chip`, or takes the chip away. A chip that comes opens its room and then
    /// fades in; one that goes fades out and then closes its room.
    pub fn set(&mut self, chip: Option<TaskChip>, clock: &Clock) {
        let now = clock.now();
        let continuing = self.reveal.wanted();
        self.reveal.set(chip.is_some(), clock);
        let Some(chip) = chip else {
            if let Some(old) = &mut self.chip {
                old.on_click = None;
            }
            return;
        };
        let fraction = chip.fraction.filter(|v| v.is_finite()).unwrap_or_default().clamp(0.0, 1.0);
        // A new task has its own scale. Never rewind through the previous task's progress.
        if !continuing || self.chip.as_ref().is_none_or(|old| old.key != chip.key) || clock.reduce_motion() {
            self.progress = Tween::fixed(fraction);
        } else if fraction != self.progress.target() {
            self.progress = clock.tween_at(now, self.progress.value(now), fraction, PROGRESS);
        }
        self.label.set(chip.label.clone(), clock);
        self.detail.set(chip.detail.clone(), clock);
        self.chip = Some(chip);
    }

    /// Whether the chip or its contents are changing at `now`.
    pub fn is_animating(&self, now: Time) -> bool {
        self.chip_animating(now) || !self.progress.done(now)
    }

    fn chip_animating(&self, now: Time) -> bool {
        self.reveal.is_animating(now) || self.label.is_animating(now) || self.detail.is_animating(now)
    }

    /// The chip moves the waveform while it opens and closes. Once it
    /// settles, only the line needs frames between progress reports.
    pub(crate) fn schedule(&mut self, now: Time, window: &Window, cx: &mut App) {
        if self.chip.is_some() && window.animation_paint_enabled() && !self.chip_animating(now) {
            self.progress_tick.get_or_insert_with(|| cx.new(|_| ()));
        } else {
            self.progress_tick = None;
            if self.is_animating(now) {
                crate::debug::animate(window, cx, "task chip");
            }
        }
    }

    /// Room to reserve beside the seek bar.
    pub(crate) fn room(&self, now: Time) -> f32 {
        self.reveal.room(now)
    }

    /// The bar reserves the room before the chip fades in.
    pub fn element(&mut self, now: Time, palette: &Palette, width: f32) -> Option<AnyElement> {
        if self.chip.is_some() && self.reveal.is_closed(now) {
            *self = Self::default();
        }
        let chip = self.chip.as_ref()?;
        let opacity = self.reveal.opacity(now);
        (opacity > 0.0).then(|| chip_element(self, chip, now, opacity, palette, width))
    }
}

/// The task and time chips pick up the same light from the cover.
pub(crate) fn chip_surface(palette: &Palette) -> gpui::Div {
    div().border_1().border_color(palette.white(0.11)).bg(linear_gradient(
        180.0,
        linear_color_stop(Rgba { a: 0.15, ..palette.accent_soft }, 0.0),
        linear_color_stop(palette.white(0.035), 1.0),
    ))
}

/// The chip itself at `opacity`.
fn chip_element(
    slot: &ChipSlot,
    chip: &TaskChip,
    now: Time,
    opacity: f32,
    palette: &Palette,
    width: f32,
) -> AnyElement {
    let progress = slot.progress;
    let tick = slot.progress_tick.clone();
    // Resizing can stop at any width. Keep exactly one readable label at rest.
    let compact = width < 124.0;
    let expansion = ((width - 60.0) / 64.0).clamp(0.0, 1.0);
    let (track, filled) = (palette.white(0.16), palette.accent_soft);
    let line = canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window: &mut Window, cx| {
            let independent = tick.is_some();
            let draw = move |now: Time, window: &mut Window, cx: &mut App| {
                window.paint_quad(fill(bounds, track).corner_radii(px(1.0)));
                let fraction = progress.value(now);
                if fraction > 0.0 {
                    let mut done = bounds;
                    done.size.width = bounds.size.width * fraction;
                    window.paint_quad(fill(done, filled).corner_radii(px(1.0)));
                }
                // The tween moves in one direction. Once GPUI rounds the
                // edge to its final pixel, later samples paint the same line.
                let edge = |value| window.pixel_snap(bounds.left() + bounds.size.width * value);
                if independent && !progress.done(now) && edge(fraction) != edge(progress.target()) {
                    crate::debug::animate(window, cx, "task chip");
                }
            };
            if let Some(tick) = tick {
                window.paint_animation_for(
                    Some(&tick),
                    cx,
                    |window, cx| draw(now, window, cx),
                    move |window, cx| draw(Clock::global(cx).now(), window, cx),
                );
            } else {
                draw(now, window, cx);
            }
        },
    )
    .absolute()
    .left(px(10.0))
    .right(px(10.0))
    .bottom(px(4.0))
    .h(px(2.0));
    let mut element = div()
        .id(("task-chip", chip.key))
        .relative()
        .w(px(width))
        .h(px(32.0 + 8.0 * expansion))
        .px(px(10.0))
        .pt(px(5.0))
        .rounded(px(10.0))
        .opacity(opacity)
        .flex()
        .flex_col()
        .child(chip_surface(palette).absolute().inset_0().rounded(px(10.0)))
        .when(compact, |chip_box| {
            let percent = match chip.fraction {
                Some(value) if value.is_finite() => format!("{}%", (value.clamp(0.0, 1.0) * 100.0) as u8),
                _ => "…".into(),
            };
            chip_box.child(
                div()
                    .absolute()
                    .inset_0()
                    .pb(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_features(tabular())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(11.0))
                    .text_color(palette.accent_soft)
                    .child(percent),
            )
        })
        .when(!compact, |chip_box| {
            chip_box
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.0))
                        .line_height(px(text::SMALL.line - 2.0))
                        .font_features(tabular())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text)
                        .child(slot.label.element(now)),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(10.5))
                        .line_height(px(14.0))
                        .font_features(tabular())
                        .text_color(palette.text_2)
                        .child(slot.detail.element(now)),
                )
        })
        .child(line);
    if !slot.reveal.wanted() || opacity <= 0.0 {
        return element.into_any_element();
    }
    let tooltip = chip.tooltip.clone();
    element = element.tooltip(move |_, cx| Tooltip::view(tooltip.clone(), cx));
    if let Some(action) = chip.on_click.clone() {
        let button = element
            .cursor_pointer()
            .active(|style| style.opacity(0.8))
            .on_click(move |_, window, cx| action(window, cx));
        return crate::controls::HoverTint::new(button, palette.white(0.0), palette.white(0.08)).into_any_element();
    }
    element.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(key: u64, fraction: f32) -> TaskChip {
        TaskChip {
            key,
            label: "Scanning".into(),
            detail: format!("{fraction}").into(),
            fraction: Some(fraction),
            tooltip: SharedString::default(),
            on_click: Some(Rc::new(|_, _| {})),
        }
    }

    #[test]
    fn progress_retargets_from_the_visible_value_and_repeated_updates_settle() {
        let clock = Clock::new();
        let mut slot = ChipSlot::default();
        slot.set(Some(task(1, 0.25)), &clock);
        slot.reveal = Reveal::new(true);
        slot.progress = clock.tween_at(Time(-0.09), 0.25, 0.5, PROGRESS);
        let before = slot.progress.value(clock.now());
        slot.set(Some(task(1, 0.75)), &clock);
        let now = clock.now();
        assert!(slot.progress.value(now) >= before && slot.progress.value(now) < 0.75);
        assert!(slot.is_animating(now));
        assert!(!slot.chip_animating(now));
        assert!(!slot.label.is_animating(now));
        assert!(!slot.detail.is_animating(now), "only the progress bar moves");
        let progress = slot.progress;
        slot.set(Some(task(1, 0.75)), &clock);
        assert_eq!(slot.progress, progress);
        assert!(!slot.is_animating(now.after(1.0)));
    }

    #[test]
    fn replacement_starts_at_its_own_progress_and_dismissal_drops_the_action() {
        let mut clock = Clock::new();
        let mut slot = ChipSlot::default();
        slot.set(Some(task(1, 0.9)), &clock);
        slot.set(Some(task(2, 0.1)), &clock);
        assert_eq!(slot.progress, Tween::fixed(0.1));
        slot.set(None, &clock);
        assert!(slot.chip.as_ref().unwrap().on_click.is_none());
        slot.set(Some(task(2, 0.7)), &clock);
        assert_eq!(slot.progress, Tween::fixed(0.7));
        clock.set_reduce_motion(true);
        slot.set(Some(task(2, 1.5)), &clock);
        assert_eq!(slot.progress, Tween::fixed(1.0));
        assert!(!slot.detail.is_animating(clock.now()));
        slot.set(Some(task(2, f32::NAN)), &clock);
        assert_eq!(slot.progress, Tween::fixed(0.0));
    }
}
