//! Elapsed time and time left. Let the usual text element decide layout.
//! Between layouts only replace digits that fit the same line.

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Element, ElementId, Entity, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, SharedString, TextLayout, Window,
};

#[derive(Default)]
pub(crate) struct ClockTick(Option<Entity<()>>);

impl ClockTick {
    pub fn notify<V: 'static>(&self, cx: &mut Context<V>) {
        if let Some(tick) = &self.0 {
            crate::power::notify_playback_view(tick.entity_id(), cx);
        } else {
            crate::power::notify_playback(cx);
        }
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    pub fn element<V: 'static>(
        &mut self,
        label: SharedString,
        read: fn(&V) -> SharedString,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let signal = self.0.get_or_insert_with(|| cx.new(|_| ())).clone();
        ClockText { label, signal, owner: cx.entity(), read }.into_any_element()
    }
}

struct ClockText<V: 'static> {
    label: SharedString,
    signal: Entity<()>,
    owner: Entity<V>,
    read: fn(&V) -> SharedString,
}

impl<V> Element for ClockText<V> {
    type RequestLayoutState = TextLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, TextLayout) {
        self.label.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut TextLayout,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.label.prepaint(id, inspector, bounds, layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut TextLayout,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let owner = self.owner.clone();
        let read = self.read;
        let style = window.text_style();
        let height = layout.line_height();
        let lines = layout.line_layouts();
        window.paint_moving_layout(
            &self.signal,
            cx,
            |window, cx| self.label.paint(id, inspector, bounds, layout, state, window, cx),
            move |window, cx| {
                let [previous] = lines.as_slice() else { return false };
                let value = read(owner.read(cx));
                // A wrap, another digit, or a wider glyph in a fallback
                // font needs a fresh layout before the frame can be shown.
                if !previous.wrap_boundaries.is_empty() || previous.len() != value.len() {
                    return false;
                }
                let run = style.to_run(value.len());
                let size = style.font_size.to_pixels(window.rem_size());
                let Ok(next) = window.text_system().shape_text(value, size, &[run], previous.wrap_width, None) else {
                    return false;
                };
                let [line] = next.as_slice() else { return false };
                if !line.wrap_boundaries.is_empty() || previous.unwrapped_layout.width != line.unwrapped_layout.width {
                    return false;
                }
                line.paint(bounds.origin, height, style.text_align, Some(bounds), window, cx).is_ok()
            },
        );
    }
}
