//! Pointer tracking for things that are dragged along one axis: the seek bar, the
//! volume slider.

use std::rc::Rc;

use gpui::{
    App, Bounds, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Window,
};

/// What the pointer did, with its horizontal position inside the tracked bounds as
/// a fraction from 0 (left edge) to 1 (right edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Pointer {
    /// The left button went down inside the bounds.
    Down(f32),
    /// The pointer moved, anywhere in the window.
    Move {
        /// Whether it is over the bounds.
        inside: bool,
        /// The position, clamped to the bounds.
        at: f32,
    },
    /// The left button was released, anywhere in the window.
    Up(f32),
}

/// The horizontal position of a point inside bounds, from 0 to 1.
pub(crate) fn fraction(bounds: Bounds<Pixels>, position: Point<Pixels>) -> f32 {
    let width = f32::from(bounds.size.width);
    if width <= 0.0 {
        return 0.0;
    }
    (f32::from(position.x - bounds.origin.x) / width).clamp(0.0, 1.0)
}

/// Reports pointer activity for `bounds` until the next frame. Call it while
/// painting. Moves and releases are reported wherever they happen, so that a drag
/// that leaves the bounds continues.
pub(crate) fn track(
    bounds: Bounds<Pixels>,
    window: &mut Window,
    handler: impl Fn(Pointer, &mut Window, &mut App) + 'static,
) {
    let handler = Rc::new(handler);
    let on_down = handler.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && bounds.contains(&event.position) {
            on_down(Pointer::Down(fraction(bounds, event.position)), window, cx);
        }
    });
    let on_move = handler.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            let inside = bounds.contains(&event.position);
            on_move(Pointer::Move { inside, at: fraction(bounds, event.position) }, window, cx);
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
            handler(Pointer::Up(fraction(bounds, event.position)), window, cx);
        }
    });
}
