// Modified for honeyamp to repaint independent canvases in the main window.
use super::*;

type Draw = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

#[derive(Clone)]
pub(super) struct AnimationPaint {
    pub(super) view: EntityId,
    pub(super) owner: EntityId,
    at: usize,
    order: u32,
    images: Range<usize>,
    // When the parent already has an open paint layer we must draw inline.
    // Keep the signal so a later tick still invalidates its owning view.
    canvas: Option<Rc<Scene>>,
    mask: ContentMask<Pixels>,
    opacity: f32,
    draw: Draw,
    moves_layout: bool,
}

fn recycle_canvas(mut canvas: Rc<Scene>) -> Option<Rc<Scene>> {
    // Replayed views can still be using this canvas in the new frame.
    Rc::get_mut(&mut canvas)?.clear();
    Some(canvas)
}

impl Window {
    // After the frame swap, keep at most one spare per active canvas.
    // Replayed views haven't used their spare and still share the old scene.
    pub(super) fn recycle_animation_canvases(&mut self) {
        self.spare_canvases
            .resize_with(self.rendered_frame.animation_paints.len(), || None);
        for (spare, old) in self
            .spare_canvases
            .iter_mut()
            .zip(&mut self.next_frame.animation_paints)
        {
            if spare.is_none() {
                *spare = old.canvas.take().and_then(recycle_canvas);
            }
        }
    }

    // Keep a cleared scene at each paint index so large canvases don't
    // repeatedly grow the buffers of neighboring labels or the root scene.
    // Order can change on layout. Only capacity survives, never commands.
    fn draw_animation_canvas(
        &mut self,
        index: usize,
        view: EntityId,
        draw: impl FnOnce(&mut Window) -> bool,
    ) -> (Rc<Scene>, bool) {
        let mut canvas = self
            .spare_canvases
            .get_mut(index)
            .and_then(Option::take)
            .unwrap_or_default();
        let scene = Rc::get_mut(&mut canvas).expect("only unshared canvases are recycled");
        std::mem::swap(scene, &mut self.next_frame.scene);
        let ready = self.with_rendered_view(view, draw);
        std::mem::swap(scene, &mut self.next_frame.scene);
        if ready && scene.is_canvas() {
            scene.finish();
        }
        (canvas, ready)
    }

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
    /// The repaint must use the same bounds and inputs as the initial draw. It
    /// can replace image tiles, but not change layout or register handlers or views.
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
        self.register_animation(signal, cx, first, false, move |window, cx| {
            repaint(window, cx);
            true
        });
    }

    /// Keep a snapshot of a moving list's input targets. The cached paint
    /// range can be replayed at a different index, so identify them by id.
    pub fn capture_animation_hitboxes(
        &mut self,
        expected: &[Bounds<Pixels>],
        layout: impl FnOnce(&mut Window),
    ) -> Option<Vec<HitboxId>> {
        let start = self.next_frame.hitboxes.len();
        layout(self);
        let rows = &self.next_frame.hitboxes[start..];
        rows.iter()
            .map(|row| row.bounds)
            .eq(expected.iter().copied())
            .then(|| rows.iter().map(|row| row.id).collect())
    }

    /// Move an existing run without changing its handlers, clipping or
    /// stacking. A change of membership requires a regular layout instead.
    pub fn move_animation_hitboxes(
        &mut self,
        before: &[HitboxId],
        bounds: &[Bounds<Pixels>],
    ) -> bool {
        let Some(first) = before.first() else {
            return bounds.is_empty();
        };
        let targets = &mut self.rendered_frame.hitboxes;
        let Some(start) = targets.iter().position(|h| h.id == *first) else {
            return false;
        };
        let Some(rows) = targets.get_mut(start..start + before.len()) else {
            return false;
        };
        if rows.len() != bounds.len() || !rows.iter().zip(before).all(|(row, id)| row.id == *id) {
            return false;
        }
        for (row, &bounds) in rows.iter_mut().zip(bounds) {
            row.bounds = bounds;
        }
        true
    }

    /// Repaint moving elements and their ancestor overlays on the same
    /// frame as regular layout. Return false to rebuild before presentation
    /// if the set of elements or their event handlers changes.
    pub fn paint_moving_layout(
        &mut self,
        signal: &Entity<()>,
        cx: &mut App,
        first: impl FnOnce(&mut Window, &mut App),
        repaint: impl Fn(&mut Window, &mut App) -> bool + 'static,
    ) {
        self.register_animation(Some(signal), cx, first, true, repaint);
    }

    /// Paint an overlay outside a cached view. On a layout change, revisit
    /// the view that placed it, even when the overlay belongs to an ancestor.
    pub fn paint_moving_overlay(
        &mut self,
        owner: EntityId,
        signal: &Entity<()>,
        cx: &mut App,
        first: impl FnOnce(&mut Window, &mut App),
        repaint: impl Fn(&mut Window, &mut App) -> bool + 'static,
    ) {
        self.with_rendered_view(owner, |window| {
            window.paint_moving_layout(signal, cx, first, repaint);
        });
    }

    fn register_animation(
        &mut self,
        signal: Option<&Entity<()>>,
        cx: &mut App,
        first: impl FnOnce(&mut Window, &mut App),
        moves_layout: bool,
        repaint: impl Fn(&mut Window, &mut App) -> bool + 'static,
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
        let image_start = self.next_frame.painted_images.len();
        let mut order = 0;
        let mut canvas = None;
        if self.next_frame.scene.accepts_canvas() {
            let index = self.next_frame.animation_paints.len();
            let (painted, _) = self.draw_animation_canvas(index, view, |window| {
                first(window, cx);
                true
            });
            if painted.is_canvas() {
                order = self.next_frame.scene.append_canvas(&painted);
                canvas = Some(painted);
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
            images: image_start..self.next_frame.painted_images.len(),
            canvas,
            mask: self.content_mask(),
            opacity: self.element_opacity,
            draw: Rc::new(repaint),
            moves_layout,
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
        // Cached views can move in the list of images just as in the scene.
        let start = range.start.painted_images_index;
        let base = to.painted_images.len();
        for layer in &mut to.animation_paints[first..] {
            layer.images = base + (layer.images.start - start)..base + (layer.images.end - start);
        }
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
        // A regular layout also advances overlays outside the cached
        // children of each ancestor. Keep that cadence for moving lists.
        for layer in &layers {
            if layer.moves_layout && dirty.contains(&layer.view) {
                self.mark_view_dirty(layer.owner);
            }
        }
        let mut layout = false;
        for (index, layer) in layers.iter_mut().enumerate() {
            if !dirty.contains(&layer.view) && !self.dirty_views.contains(&layer.owner) {
                continue;
            }
            let opacity = std::mem::replace(&mut self.element_opacity, layer.opacity);
            self.content_mask_stack.push(layer.mask);
            let (canvas, ready) =
                self.draw_animation_canvas(index, layer.view, |window| (layer.draw)(window, cx));
            self.content_mask_stack.pop();
            self.element_opacity = opacity;
            // Keep the frame's atlas references in step with the displayed sprites.
            // Changing the number of images would invalidate cached paint indices.
            let images = &mut self.next_frame.painted_images;
            if !ready || images.len() != layer.images.len() {
                images.clear();
                layout = true;
                break;
            }
            if !images.is_empty() {
                self.rendered_frame.painted_images[layer.images.clone()].copy_from_slice(images);
                images.clear();
            }
            if !canvas.is_canvas() {
                self.refreshing = true;
                break;
            }
            let cached = layer.canvas.as_mut().expect("checked above");
            self.rendered_frame
                .scene
                .update_canvas(layer.order, Some(cached), &canvas);
            self.spare_canvases[index] = recycle_canvas(std::mem::replace(cached, canvas));
        }
        self.dirty_views.clear();
        self.rendered_frame.animation_paints = layers;
        cx.entities.clear_accessed();
        if layout || self.refreshing {
            dirty.extend(self.invalidator.take_views());
            self.invalidator.replace_views(dirty);
            self.invalidator.set_phase(DrawPhase::None);
            return false;
        }
        // A fallback ends at the ordinary root's paint hook instead.
        hook(self, cx, false);
        dirty.clear();
        if self.invalidator.inner.borrow().dirty_views.is_empty() {
            self.invalidator.replace_views(dirty);
        }
        self.invalidator.set_phase(DrawPhase::None);
        self.needs_present.set(true);
        true
    }
}
