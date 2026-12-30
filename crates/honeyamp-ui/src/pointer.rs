//! Pointer tracking for things that are dragged along one axis: the seek bar, the
//! volume slider.

use std::rc::Rc;

use gpui::{
    App, Bounds, DispatchPhase, Hitbox, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Window,
};

/// What the pointer did, with its horizontal position inside the tracked bounds as
/// a fraction from 0 (left edge) to 1 (right edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Pointer {
    /// The left button went down over the bounds.
    Down(f32),
    /// The pointer moved, anywhere in the window.
    Move {
        /// Whether it is over the bounds, and nothing else lies over them there.
        inside: bool,
        /// The position, clamped to the bounds.
        at: f32,
    },
    /// The left button was released, anywhere in the window.
    Up { inside: bool, at: f32 },
}

/// The same physical press must not move the playhead or unmute audio
/// when resizing the window puts another part of the track under the pointer.
#[derive(Clone, Copy)]
pub(crate) struct Drag {
    pub at: f32,
    left: Pixels,
    width: Pixels,
}

impl Drag {
    pub fn new(at: f32, bounds: Bounds<Pixels>) -> Self {
        Self { at, left: bounds.left(), width: bounds.size.width }
    }

    pub fn displaced(self, bounds: Bounds<Pixels>) -> bool {
        self.left != bounds.left() || self.width != bounds.size.width
    }
}

/// The horizontal position of a point inside bounds, from 0 to 1.
pub(crate) fn fraction(bounds: Bounds<Pixels>, position: Point<Pixels>) -> f32 {
    let width = f32::from(bounds.size.width);
    if width <= 0.0 {
        return 0.0;
    }
    (f32::from(position.x - bounds.origin.x) / width).clamp(0.0, 1.0)
}

/// The hitbox [`track`] needs. Insert it while prepainting the tracked element.
pub(crate) fn hitbox(bounds: Bounds<Pixels>, window: &mut Window) -> Hitbox {
    window.insert_hitbox(bounds, HitboxBehavior::Normal)
}

/// Reports pointer activity for the hitbox until the next frame. Call it while
/// painting. A press counts only where the hitbox is the topmost thing under the
/// pointer, so a view laid over the tracked element takes its clicks. Moves and
/// releases are reported wherever they happen, so that a drag that leaves the bounds
/// continues.
pub(crate) fn track(hitbox: &Hitbox, window: &mut Window, handler: impl Fn(Pointer, &mut Window, &mut App) + 'static) {
    let handler = Rc::new(handler);
    let bounds = hitbox.bounds;
    let on_down = handler.clone();
    let down_hitbox = hitbox.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && down_hitbox.is_hovered_at(event.position, window)
        {
            on_down(Pointer::Down(fraction(bounds, event.position)), window, cx);
        }
    });
    let on_move = handler.clone();
    let move_hitbox = hitbox.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            let inside = move_hitbox.is_hovered_at(event.position, window);
            on_move(Pointer::Move { inside, at: fraction(bounds, event.position) }, window, cx);
        }
    });
    let up_hitbox = hitbox.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
            let inside = up_hitbox.is_hovered_at(event.position, window);
            handler(Pointer::Up { inside, at: fraction(bounds, event.position) }, window, cx);
        }
    });
}
