//! The status of long-running work (a rescan, building the caches): a small chip that
//! says what runs and how far it is, with a thin progress line along its bottom.
//!
//! The chip lives in the player bar, at the left of its right-hand group. It opens its
//! room and fades in when work starts, and closes and fades out when the work is over:
//! nothing in the bar jumps aside. With reduced motion the room opens at once and only
//! the fade remains. A chip whose work can be stopped stops it on a click; its tooltip
//! says so.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, FontWeight, Pixels, Rgba, SharedString, Window, canvas, div, fill, prelude::*, px,
};

use crate::{
    controls::Tooltip,
    fades::Reveal,
    motion::{Clock, Time},
    theme::{tabular, text},
    tint::Palette,
};

/// The width of the chip when shown: fixed, so that changing numbers never move it.
pub const CHIP_WIDTH: f32 = 156.0;
/// The space between the chip and what follows it.
const CHIP_GAP: f32 = 14.0;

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
}

impl Default for ChipSlot {
    fn default() -> Self {
        Self { chip: None, reveal: Reveal::new(false) }
    }
}

impl ChipSlot {
    /// Shows `chip`, or takes the chip away. A chip that comes opens its room and then
    /// fades in; one that goes fades out and then closes its room.
    pub fn set(&mut self, chip: Option<TaskChip>, clock: &Clock) {
        self.reveal.set(chip.is_some(), clock);
        if chip.is_some() {
            self.chip = chip;
        }
    }

    /// Whether the chip is appearing or going at `now`.
    pub fn is_animating(&self, now: Time) -> bool {
        self.reveal.is_animating(now)
    }

    /// The chip at `now`, or `None` once it has gone; it takes `CHIP_WIDTH` and the gap
    /// after it, scaled by its room.
    pub fn element(&mut self, now: Time, palette: &Palette) -> Option<AnyElement> {
        if self.reveal.is_closed(now) {
            self.chip = None;
        }
        let chip = self.chip.as_ref()?;
        let (room, opacity) = (self.reveal.room(now), self.reveal.opacity(now));
        Some(
            div()
                .flex_none()
                .overflow_hidden()
                .w(px((CHIP_WIDTH + CHIP_GAP) * room))
                .child(chip_element(chip, opacity, palette))
                .into_any_element(),
        )
    }
}

/// The chip itself at `opacity`.
fn chip_element(chip: &TaskChip, opacity: f32, palette: &Palette) -> AnyElement {
    let fraction = chip.fraction.filter(|fraction| fraction.is_finite()).map(|fraction| fraction.clamp(0.0, 1.0));
    let (track, filled) = (palette.white(0.12), palette.accent_soft);
    let line = canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            window.paint_quad(fill(bounds, track).corner_radii(px(1.0)));
            if let Some(fraction) = fraction {
                let mut done = bounds;
                done.size.width = bounds.size.width * fraction;
                window.paint_quad(fill(done, filled).corner_radii(px(1.0)));
            }
        },
    )
    .absolute()
    .left(px(10.0))
    .right(px(10.0))
    .bottom(px(4.0))
    .h(px(2.0));
    let hover: Rgba = palette.black(0.46);
    let tooltip = chip.tooltip.clone();
    let mut element = div()
        .id(("task-chip", chip.key))
        .relative()
        .w(px(CHIP_WIDTH))
        .h(px(40.0))
        .px(px(10.0))
        .pt(px(5.0))
        .rounded(px(10.0))
        .bg(palette.black(0.3))
        .opacity(opacity)
        .flex()
        .flex_col()
        .child(
            div()
                .truncate()
                .text_size(px(11.0))
                .line_height(px(text::SMALL.line - 2.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_2)
                .child(chip.label.clone()),
        )
        .child(
            div()
                .truncate()
                .text_size(px(10.5))
                .line_height(px(14.0))
                .font_features(tabular())
                .text_color(palette.text_3)
                .child(chip.detail.clone()),
        )
        .child(line)
        .tooltip(move |_, cx| Tooltip::view(tooltip.clone(), cx));
    if let Some(action) = chip.on_click.clone() {
        element = element
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(move |_, window, cx| action(window, cx));
    }
    element.into_any_element()
}
