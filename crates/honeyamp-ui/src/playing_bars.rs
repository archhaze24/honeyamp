//! The marker of the playing track: three bars that dance to the music.
//!
//! At rest the bars stand as the bars icon does. While music plays they follow the
//! loudness of the bass, the middle and the treble from the shared
//! [spectrum](crate::spectrum); when it pauses they ease back to the icon's shape. With
//! reduced motion they stay still.
//!
//! A view that shows the marker keeps a [`PlayingBars`], takes the heights of each
//! frame from [`PlayingBars::frame`], calls [`PlayingBars::drew`] when the marker is in
//! the frame and draws [`marker`]. The marker follows the music only while it is on
//! screen, so a view that draws it keeps drawing frames only then.

use std::cell::Cell;

use gpui::{App, Div, Rgba, Window, div, prelude::*, px};

use crate::{power::PlayingTick, spectrum};

/// Bars of the marker.
pub const BARS: usize = 3;

/// The heights of the bars at rest, as shares of the tallest: those of the bars icon.
pub const REST: [f32; BARS] = [6.5 / 11.0, 1.0, 8.3 / 11.0];

/// The lowest a bar of the marker goes while music plays: still a short bar, so that a
/// quiet passage never turns the marker into three dots (an ellipsis).
const FLOOR: f32 = 0.3;

/// The state of the marker between frames.
#[derive(Debug)]
pub struct PlayingBars {
    heights: Cell<[f32; BARS]>,
    tick: PlayingTick,
    /// Whether the marker is in the frame being drawn, and whether it was in the last.
    drawn: Cell<bool>,
    was_drawn: bool,
}

impl Default for PlayingBars {
    fn default() -> Self {
        Self { heights: Cell::new(REST), tick: PlayingTick::default(), drawn: Cell::new(false), was_drawn: false }
    }
}

impl PlayingBars {
    /// Clear the row's visibility before placing any markers. An inline
    /// canvas samples the music later, when the row actually paints.
    pub(crate) fn begin_frame(&self) -> bool {
        self.drawn.replace(false)
    }

    /// The heights of the bars for the frame `window` draws, as shares of the tallest.
    /// Call it once per frame of the view, before the marker is drawn. While the
    /// marker was on screen in the last frame it follows the music and keeps the view
    /// drawing; otherwise it stands as it was.
    pub fn frame(&mut self, window: &Window, cx: &App) -> [f32; BARS] {
        self.was_drawn = self.begin_frame();
        if self.was_drawn {
            return self.heights(window, cx);
        }
        self.heights.get()
    }

    pub(crate) fn heights(&self, window: &Window, cx: &App) -> [f32; BARS] {
        if let Some(levels) = spectrum::playing_levels(window, cx, "playing marker", &self.tick) {
            self.heights.set(levels.bars(REST, FLOOR));
        }
        self.heights.get()
    }

    /// Says that the marker is in this frame.
    pub fn drew(&self) {
        self.drawn.set(true);
    }

    /// Whether the marker is in this frame.
    pub fn is_drawn(&self) -> bool {
        self.drawn.get()
    }

    /// Asks for one more frame when the marker came on screen in this frame: from the
    /// next one it follows the music. Call it at the end of the view's frame.
    pub fn finish(&self, window: &Window, cx: &App) {
        if self.drawn.get() && !self.was_drawn {
            crate::debug::animate_at(window, cx, "playing marker", spectrum::Pace::Playing);
        }
    }
}

/// The marker `size` wide and tall in `color`, its bars at `heights` (shares of the
/// tallest): at [`REST`], the bars icon at that size.
pub fn marker(heights: [f32; BARS], size: f32, color: Rgba) -> Div {
    // The icon's geometry on its 16-unit grid: bars 2.6 wide, 1.6 apart, standing on a
    // line 2.5 above the bottom and at most 11 tall, with round corners.
    let unit = size / 16.0;
    let width = 2.6 * unit;
    let tallest = 11.0 * unit;
    let bars = heights.map(|share| {
        div()
            .w(px(width))
            // A quiet bar is a short bar, never shorter than it is wide.
            .h(px((share * tallest).max(width)))
            .flex_none()
            .rounded(px(0.7 * unit))
            .bg(color)
    });
    marker_row(size).children(bars)
}

/// Keep the same flex layout as the static icon. Each tick changes only
/// the top edge of each bar, rounded to the same device pixel as the layout.
pub(crate) fn animated(bars: std::rc::Rc<PlayingBars>, tick: gpui::Entity<()>, size: f32, color: Rgba) -> Div {
    let unit = size / 16.0;
    let width = 2.6 * unit;
    let tallest = 11.0 * unit;
    let items = (0..BARS).map(|i| {
        let bars = bars.clone();
        let tick = tick.clone();
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let paint = move |window: &mut Window, cx: &mut App| {
                    let heights = if i == 0 { bars.heights(window, cx) } else { bars.heights.get() };
                    let scale = window.scale_factor();
                    let height = px(((heights[i] * tallest).max(width) * scale - 0.5).ceil() / scale);
                    let mut shape = bounds;
                    shape.origin.y = bounds.bottom() - height;
                    shape.size.height = height;
                    window.paint_quad(gpui::fill(shape, color).corner_radii(px(0.7 * unit)));
                };
                window.paint_animation_for(Some(&tick), cx, paint.clone(), paint);
            },
        )
        .w(px(width))
        .h(px(tallest))
        .flex_none()
    });
    marker_row(size).children(items)
}

fn marker_row(size: f32) -> Div {
    let unit = size / 16.0;
    div().size(px(size)).flex_none().flex().items_end().justify_center().gap(px(1.6 * unit)).pb(px(2.5 * unit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spectrum::{BANDS, Levels};

    #[test]
    fn the_marker_eases_between_the_icon_and_the_music() {
        assert_eq!(Levels::REST.bars(REST, FLOOR), REST, "at rest, the icon");
        let quiet = Levels { bands: [0.0; BANDS], live: 1.0 }.bars(REST, FLOOR);
        // The marker's quietest bar is taller than it is wide: a bar, not a dot.
        let size = 12.0 / 16.0;
        assert!(quiet.iter().all(|share| share * 11.0 * size > 2.6 * size), "{quiet:?}");
    }
}
