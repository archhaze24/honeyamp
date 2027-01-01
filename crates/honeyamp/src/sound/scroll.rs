//! Keep the keyboard target in view. Pointer scrolling remains independent
//! until the next navigation key or a change to the layout.

use gpui::{Bounds, Canvas, Pixels, ScrollHandle, canvas, point, prelude::*, px};
use std::cell::Cell;
use std::rc::Rc;

/// On a short page reserve the wheel for vertical movement. A horizontal
/// swipe still moves the band strip without moving the whole page.
pub(super) fn short_window(window: &gpui::Window) -> bool {
    super::view::page_height(window) < 414.
}

#[derive(Default)]
pub(super) struct PageScroll {
    pub handle: ScrollHandle,
    pub pointer: bool,
    pub cursor: honeyamp_ui::controls::Outline<Option<super::pages::Control>>,
    measured: Rc<Cell<Option<Row>>>,
    clipped_band: Rc<Cell<bool>>,
    revealed: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq)]
struct Row {
    top: Pixels,
    height: Pixels,
    viewport: Pixels,
}

impl Row {
    fn new(bounds: Bounds<Pixels>, pane: Bounds<Pixels>, offset: Pixels) -> Self {
        Self { top: bounds.top() - pane.top() - offset, height: bounds.size.height, viewport: pane.size.height }
    }

    // The element and the scroll offset round to different pixel grids at
    // fractional scales. A wheel step alone must never trigger a reveal.
    fn moved(self, previous: Self) -> bool {
        (self.top - previous.top).abs() > px(1.)
            || (self.height - previous.height).abs() > px(1.)
            || self.viewport != previous.viewport
    }

    fn hidden(self, offset: Pixels) -> bool {
        let top = self.top + offset;
        top < px(-0.5) || top + self.height.min(self.viewport) > self.viewport + px(0.5)
    }

    fn reveal(self, offset: Pixels, limit: Pixels) -> Pixels {
        let margin = ((self.viewport - self.height) * 0.5).clamp(px(0.), px(10.));
        let top = self.top + offset;
        let bottom = top + self.height;
        let next = if top < margin || self.height >= self.viewport {
            margin - self.top
        } else if bottom > self.viewport - margin {
            self.viewport - margin - self.height - self.top
        } else {
            offset
        };
        next.clamp(-limit, px(0.))
    }
}

impl PageScroll {
    pub fn use_pointer(&mut self) {
        self.pointer = true;
        self.cursor.reset();
        self.revealed.set(false);
    }

    pub fn reset(&self) {
        self.handle.set_offset(Default::default());
        self.revealed.set(false);
        self.follow();
    }

    pub fn follow(&self) {
        self.measured.set(None);
    }

    pub fn reveal_before_edit(&self, held: bool) -> bool {
        if held && self.revealed.get() {
            return true;
        }
        let hidden =
            self.measured.get().is_some_and(|row| self.clipped_band.get() || row.hidden(self.handle.offset().y));
        self.revealed.set(hidden);
        self.follow();
        hidden
    }

    pub fn follow_band(&self, strip: &ScrollHandle, index: usize) {
        if !self.pointer && self.measured.get().is_none() {
            strip.scroll_to_item(index);
        }
    }

    pub fn marker(&self, band: bool) -> Canvas<()> {
        let clipped = self.clipped_band.clone();
        let scroll = self.handle.clone();
        let measured = self.measured.clone();
        let pointer = self.pointer;
        canvas(
            move |bounds, window, _| {
                let mask = window.content_mask().bounds;
                clipped.set(band && (bounds.left() < mask.left() - px(0.5) || bounds.right() > mask.right() + px(0.5)));
                let at = scroll.offset();
                let row = Row::new(bounds, scroll.bounds(), at.y);
                if measured.replace(Some(row)).is_none_or(|last| row.moved(last)) && !pointer {
                    let y = row.reveal(at.y, scroll.max_offset().y);
                    if (at.y - y).abs() > px(0.5) {
                        scroll.set_offset(point(at.x, y));
                        window.request_animation_frame();
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_moves_only_as_far_as_the_control_needs() {
        let row = Row { top: px(295.), height: px(62.), viewport: px(230.) };
        assert!(row.hidden(px(0.)));
        assert_eq!(row.reveal(px(0.), px(250.)), px(-137.));
        assert!(!row.hidden(px(-137.)));
        assert_eq!(row.reveal(px(-177.), px(250.)), px(-177.));
        assert_eq!(row.reveal(px(0.), px(130.)), px(-130.));
        let top = Row { top: px(3.), ..row };
        assert!(top.hidden(px(-10.)));
        assert_eq!(top.reveal(px(-10.), px(250.)), px(0.));
    }

    #[test]
    fn fractional_wheel_offsets_do_not_move_the_target_in_the_page() {
        let row = Row { top: px(300.4), height: px(62.), viewport: px(218.) };
        assert!(!row.moved(Row { top: px(299.68), ..row }));
        assert!(row.moved(Row { viewport: px(208.), ..row }));
    }

    #[test]
    fn large_controls_align_their_start_without_oscillating() {
        let row = Row { top: px(12.), height: px(202.), viewport: px(180.) };
        let offset = row.reveal(px(-70.), px(180.));
        assert_eq!(offset, px(-12.));
        assert!(!row.hidden(offset));
        assert_eq!(row.reveal(offset, px(180.)), offset);
    }
}
