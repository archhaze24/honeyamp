// Modified for honeyamp to repaint independent canvases in the main window.
use super::*;

type Draw = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub(super) struct AnimationPaint {
    pub(super) view: EntityId,
    pub(super) owner: EntityId,
    at: usize,
    order: u32,
    // When the parent already has an open paint layer we must draw inline.
    // Keep the signal so a later tick still invalidates its owning view.
    canvas: Option<Rc<Scene>>,
    mask: ContentMask<Pixels>,
    opacity: f32,
    draw: Draw,
}

impl Window {
    /// Enable paint-only frames for this window. The hook runs before and after each.
    pub fn set_animation_paint_hook(&mut self, hook: Option<fn(&mut Window, &mut App, bool)>) {
        // Cached views must register their callbacks again after an overlay
        // leaves, and stop scheduling separate ticks when it opens.
        if self.animation_hook.is_some() != hook.is_some() {
            self.refreshing = true;
        }
        self.animation_hook = hook;
    }

    /// Register a leaf view whose notifications only change what its canvas paints.
    /// The repaint must use the same bounds, inputs, and resources as the initial
    /// draw. It cannot change the layout, install handlers, or register other views.
    pub fn paint_animation(
        &mut self,
        cx: &mut App,
        first: impl FnOnce(&mut Window, &mut App),
        repaint: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        self.paint_animation_for(None, cx, first, repaint);
    }

    /// Whether this window accepts paint-only animations.
    pub fn animation_paint_enabled(&self) -> bool {
        !cfg!(feature = "profiler") && self.animation_hook.is_some()
    }

    /// Schedule callbacks for a canvas without notifying the view's observers.
    pub fn with_animation_signal<R>(
        &mut self,
        signal: &Entity<()>,
        f: impl FnOnce(&mut Window) -> R,
    ) -> R {
        self.with_rendered_view(signal.entity_id(), f)
    }

    /// Use a separate notification for a small animation in an interactive view.
    /// Other changes to the view still go through layout, including input handling.
    pub fn paint_animation_for(
        &mut self,
        signal: Option<&Entity<()>>,
        cx: &mut App,
        first: impl FnOnce(&mut Window, &mut App),
        repaint: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        if !self.animation_paint_enabled() {
            first(self, cx);
            return;
        }
        let owner = self.current_view();
        let view = signal.map_or(owner, |signal| {
            signal.read(cx);
            signal.entity_id()
        });
        let at = self.next_frame.scene.len();
        let mut order = 0;
        let mut canvas = None;
        if self.next_frame.scene.accepts_canvas() {
            let frame = std::mem::take(&mut self.next_frame.scene);
            self.with_rendered_view(view, |window| first(window, cx));
            let mut painted = std::mem::replace(&mut self.next_frame.scene, frame);
            if painted.is_canvas() {
                painted.finish();
                order = self.next_frame.scene.append_canvas(&painted);
                canvas = Some(Rc::new(painted));
            } else {
                self.next_frame.scene.replay(0..painted.len(), &painted);
            }
        } else {
            self.with_rendered_view(view, |window| first(window, cx));
        }
        self.next_frame.animation_paints.push(AnimationPaint {
            view,
            owner,
            at,
            order,
            canvas,
            mask: self.content_mask(),
            opacity: self.element_opacity,
            draw: Rc::new(repaint),
        });
    }

    // Only the scene commands are retained. GPUI still tracks the view's
    // resources, input handlers and invalidations through the usual paint range.
    pub(crate) fn paint_retained(&mut self, enabled: bool, draw: impl FnOnce(&mut Window)) {
        if !enabled || !self.animation_paint_enabled() || !self.next_frame.scene.accepts_canvas() {
            return draw(self);
        }
        let spare = self.next_frame.spare_group.take().unwrap_or_default();
        let parent = std::mem::replace(&mut self.next_frame.scene, spare);
        let first = self.next_frame.animation_paints.len();
        draw(self);
        let frame = &mut self.next_frame;
        let mut group = std::mem::replace(&mut frame.scene, parent);
        let layers = &mut frame.animation_paints[first..];
        if layers.is_empty() && group.is_canvas() {
            group.finish();
            frame.scene.insert_group(Rc::new(group));
        } else {
            // Animated descendants must stay individually addressable.
            Self::replay_layers(&mut frame.scene, &group, 0..group.len(), layers);
        }
    }

    pub(super) fn replay_paint_range(&mut self, range: &Range<PaintIndex>) {
        let from = &self.rendered_frame;
        let to = &mut self.next_frame;
        let first = to.animation_paints.len();
        to.animation_paints.extend_from_slice(
            &from.animation_paints[range.start.animation_index..range.end.animation_index],
        );
        Self::replay_layers(
            &mut to.scene,
            &from.scene,
            range.start.scene_index..range.end.scene_index,
            &mut to.animation_paints[first..],
        );
    }

    fn replay_layers(
        to: &mut Scene,
        from: &Scene,
        range: Range<usize>,
        layers: &mut [AnimationPaint],
    ) {
        let mut cursor = range.start;
        for layer in layers {
            to.replay(cursor..layer.at, from);
            cursor = layer.at;
            layer.at = to.len();
            if let Some(canvas) = &layer.canvas {
                if to.accepts_canvas() {
                    layer.order = to.append_canvas(canvas);
                } else {
                    to.replay(0..canvas.len(), canvas);
                    layer.canvas = None;
                }
            }
        }
        to.replay(cursor..range.end, from);
    }

    #[cfg(not(feature = "profiler"))]
    pub(super) fn repaint_animations(&mut self, cx: &mut App) -> bool {
        let Some(hook) = self.animation_hook else {
            return false;
        };
        if self.refreshing
            || cx.mode.skip_drawing()
            || self.is_inspector_picking(cx)
            || !self.dirty_views.is_empty()
            || self.rendered_frame.window_active != self.active.get()
            || self.last_atlas_scale_factor != self.scale_factor
            || self.scene_animation_interval.get().is_some()
            || self.rendered_frame.animation_paints.is_empty()
            || self
                .rendered_frame
                .animation_paints
                .iter()
                .any(|layer| layer.canvas.is_none())
        {
            return false;
        }
        {
            let state = self.invalidator.inner.borrow();
            if !state.dirty
                || state.dirty_views.is_empty()
                || state.dirty_views.iter().any(|id| {
                    !self
                        .rendered_frame
                        .animation_paints
                        .iter()
                        .any(|layer| &layer.view == id)
                })
            {
                return false;
            }
        }
        if self.sprite_atlas.take_glyphs_invalidated() {
            self.glyph_cache.clear();
            self.refresh();
            return false;
        }
        cx.entities.clear_accessed();
        let mut dirty = self.invalidator.take_views();
        self.invalidator.set_dirty(false);
        self.invalidator.set_phase(DrawPhase::Paint);
        hook(self, cx, true);
        self.rendered_frame.scene.begin_canvas_edits();
        let mut layers = std::mem::take(&mut self.rendered_frame.animation_paints);
        for layer in &mut layers {
            if !dirty.contains(&layer.view) {
                continue;
            }
            let opacity = std::mem::replace(&mut self.element_opacity, layer.opacity);
            self.content_mask_stack.push(layer.mask);
            self.with_rendered_view(layer.view, |window| (layer.draw)(window, cx));
            self.content_mask_stack.pop();
            self.element_opacity = opacity;
            let canvas = &mut self.next_frame.scene;
            if !canvas.is_canvas() {
                canvas.clear();
                self.refreshing = true;
                break;
            }
            canvas.finish();
            let cached = layer.canvas.as_mut().expect("checked above");
            self.rendered_frame
                .scene
                .update_canvas(layer.order, Some(cached), canvas);
            if let Some(previous) = Rc::get_mut(cached) {
                std::mem::swap(previous, canvas);
                canvas.clear();
            } else {
                *cached = Rc::new(std::mem::take(canvas));
            }
        }
        self.rendered_frame.animation_paints = layers;
        hook(self, cx, false);
        cx.entities.clear_accessed();
        if self.refreshing {
            dirty.extend(self.invalidator.take_views());
            self.invalidator.replace_views(dirty);
            self.invalidator.set_phase(DrawPhase::None);
            return false;
        }
        dirty.clear();
        if self.invalidator.inner.borrow().dirty_views.is_empty() {
            self.invalidator.replace_views(dirty);
        }
        self.invalidator.set_phase(DrawPhase::None);
        self.needs_present.set(true);
        true
    }
}
