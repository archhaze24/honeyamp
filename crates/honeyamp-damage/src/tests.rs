use super::*;
use gpui::{point, rgb, size};

fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
    Rect { x, y, right: x + width, bottom: y + height }
}

fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<ScaledPixels> {
    Bounds::new(point(ScaledPixels(x), ScaledPixels(y)), size(ScaledPixels(w), ScaledPixels(h)))
}

fn sample(x: f32, y: f32, color: u32) -> Quad {
    Quad {
        bounds: bounds(x, y, 16., 24.),
        content_mask: ContentMask { bounds: bounds(0., 0., 800., 600.) },
        background: rgb(color).into(),
        ..Quad::default()
    }
}

fn player() -> Tracker {
    let tracker = Tracker::default();
    WindowPolicy::claim().enable(true);
    tracker
}

fn pulsing_button() -> (Damage, Scene) {
    let mut dirty = Damage::new(Rect::screen(800, 600));
    dirty.changed.push(rect(96, 95, 220, 184));
    let mut scene = Scene::default();
    scene.quads.push(sample(110., 130., 0x332200));
    scene.shadows.push(Shadow {
        order: 2,
        blur_radius: ScaledPixels(24.),
        bounds: bounds(100., 100., 200., 166.),
        corner_radii: Default::default(),
        content_mask: ContentMask { bounds: bounds(0., 0., 800., 600.) },
        color: rgb(0x55ccff).into(),
        shape_bounds: bounds(150., 150., 34., 34.),
        shape_corner_radii: Default::default(),
        inset: false.into(),
        pad: 0,
    });
    scene.quads.push(Quad { order: 3, ..sample(155., 155., 0xffffff) });
    (dirty, scene)
}

fn single_patch<T: Clone>(patches: Backdrops<T>) -> Backdrop<T> {
    let mut list = patches.iter();
    let first = list.next().unwrap();
    assert!(list.next().is_none());
    first.clone()
}

fn add_crossfade(scene: &mut Scene, area: Bounds<ScaledPixels>) {
    for (order, opacity) in [(4, 1.), (5, 0.65)] {
        let mut tile = tile(4, (order as i32 - 4) * 16, 0);
        tile.texture_id.kind = gpui::AtlasTextureKind::Polychrome;
        scene.polychrome_sprites.push(PolychromeSprite {
            order,
            pad: 0,
            tile,
            grayscale: false.into(),
            opacity,
            bounds: area,
            content_mask: ContentMask { bounds: area },
            corner_radii: Default::default(),
        });
    }
}

#[test]
fn the_button_and_banner_reuse_their_backgrounds_independently() {
    let (mut dirty, mut scene) = pulsing_button();
    let button = dirty.changed[0];
    let banner = rect(10, 340, 700, 144);
    let corner = rect(755, 4, 36, 36);
    dirty.changed.extend([banner, corner]);
    add_crossfade(&mut scene, bounds(11., 341., 698., 142.));
    let mut atlas = AtlasChanges::default();
    let mut cache = BackdropCache::default();
    let mut step = |f: &mut Scene, a: &AtlasChanges| {
        f.shadows[0].color.a -= 0.05;
        f.polychrome_sprites[1].opacity -= 0.05;
        let patches = cache.prepare(f, &dirty, a, Some);
        let mut captures = Vec::new();
        for pass in BackdropPass::for_frame(patches.as_ref()) {
            match pass {
                BackdropPass::Save(_) => {
                    for &area in &dirty.changed {
                        if let Some(region) = pass.region(area) {
                            assert!(region.clears_color());
                            captures.push(area);
                        }
                    }
                }
                BackdropPass::Main(p) => {
                    assert!(pass.region(corner).unwrap().clears_color());
                    for area in [button, banner] {
                        assert_eq!(pass.region(area).unwrap().clears_color(), p.is_none());
                    }
                    if let Some(p) = p {
                        assert_eq!(p.iter().map(|b| b.order).collect::<Vec<_>>(), [2, 5]);
                    }
                }
            }
        }
        captures
    };
    assert!(step(&mut scene, &atlas).is_empty());
    assert_eq!(step(&mut scene, &atlas), [button, banner]);
    assert!(step(&mut scene, &atlas).is_empty());
    scene.quads[0].background = rgb(0x224466).into();
    assert_eq!(step(&mut scene, &atlas), [button]);
    atlas.tile_changed(scene.polychrome_sprites[1].tile);
    assert!(step(&mut scene, &atlas).is_empty());
    atlas.tile_changed(scene.polychrome_sprites[0].tile);
    assert_eq!(step(&mut scene, &atlas), [banner]);
    scene.polychrome_sprites[0].tile.texture_id.index += 1;
    assert_eq!(step(&mut scene, &atlas), [banner]);
    assert!(step(&mut scene, &atlas).is_empty());
}

#[test]
fn two_animations_in_one_scissor_cannot_mark_an_unsaved_patch_as_ready() {
    let (mut dirty, mut scene) = pulsing_button();
    dirty.screen = Rect::screen(1200, 900);
    dirty.changed[0] = rect(96, 95, 398, 266);
    scene.shadows[0].bounds = bounds(100., 100., 365., 220.);
    add_crossfade(&mut scene, bounds(102., 102., 358., 200.));
    let mut cache = BackdropCache::default();
    let atlas = AtlasChanges::default();
    let mut step = |frame: &mut Scene| {
        frame.polychrome_sprites[1].opacity -= 0.05;
        cache.prepare(frame, &dirty, &atlas, Some).map(single_patch)
    };
    assert!(step(&mut scene).is_none());
    scene.shadows[0].color.a -= 0.1;
    let button = step(&mut scene).unwrap();
    assert_eq!(button.order, 2);
    assert!(button.capture);
    let banner = step(&mut scene).unwrap();
    assert_eq!(banner.order, 5);
    assert!(banner.capture);
    assert!(!step(&mut scene).unwrap().capture);
}

#[test]
fn a_failed_banner_allocation_keeps_the_button_and_retries_the_banner() {
    let (mut dirty, mut scene) = pulsing_button();
    dirty.changed.push(rect(10, 340, 700, 144));
    add_crossfade(&mut scene, bounds(11., 341., 698., 142.));
    let mut cache = BackdropCache::default();
    let atlas = AtlasChanges::default();
    let mut step = |fail: bool| {
        scene.shadows[0].color.a -= 0.05;
        scene.polychrome_sprites[1].opacity -= 0.05;
        cache
            .prepare(&scene, &dirty, &atlas, |r| (!fail || r.width() < 500).then_some(r))
            .map(|p| p.iter().map(|r| (r.order, r.capture)).collect::<Vec<_>>())
    };
    assert_eq!(step(true), None);
    assert_eq!(step(true), Some(vec![(2, true)]));
    assert_eq!(step(false), Some(vec![(2, false), (5, true)]));
    assert_eq!(step(false), Some(vec![(2, false), (5, false)]));
}

#[test]
fn a_saved_background_covers_smaller_pulses_and_ignores_the_button_in_front() {
    let (mut dirty, mut scene) = pulsing_button();
    let mut cache = BackdropCache::default();
    let atlas = AtlasChanges::default();
    let prepare = |cache: &mut BackdropCache<Rect>, frame: &mut Scene, d: &Damage| {
        frame.shadows[0].color.a -= 0.05;
        cache.prepare(frame, d, &atlas, Some).map(single_patch)
    };
    assert!(prepare(&mut cache, &mut scene, &dirty).is_none());
    let saved = prepare(&mut cache, &mut scene, &dirty).unwrap();
    assert!(saved.capture);
    scene.quads[1].background = rgb(0x222222).into();
    dirty.changed[0] = rect(98, 97, 210, 170);
    let restored = prepare(&mut cache, &mut scene, &dirty).unwrap();
    assert!(!restored.capture);
    assert_eq!(restored.texture, saved.texture);
    assert_eq!(restored.bounds, saved.region);
    assert_eq!(restored.region, dirty.changed[0]);
    assert!(cache.prepare(&scene, &dirty, &atlas, |_| unreachable!()).is_none());

    dirty.changed[0] = rect(91, 94, 227, 190);
    assert!(prepare(&mut cache, &mut scene, &dirty).unwrap().capture);
    cache.clear();
    assert!(prepare(&mut cache, &mut scene, &dirty).is_none());
}

#[test]
fn changed_pixels_behind_the_shadow_must_not_come_from_the_saved_texture() {
    let (mut dirty, mut scene) = pulsing_button();
    let mut cache = BackdropCache::default();
    let mut atlas = AtlasChanges::default();
    let mut prepare = |frame: &mut Scene, d: &Damage, atlas: &AtlasChanges| {
        frame.shadows[0].color.a -= 0.05;
        cache.prepare(frame, d, atlas, |_| Some(())).map(single_patch).map(|p| p.capture)
    };
    assert_eq!(prepare(&mut scene, &dirty, &atlas), None);
    assert_eq!(prepare(&mut scene, &dirty, &atlas), Some(true));
    assert_eq!(prepare(&mut scene, &dirty, &atlas), Some(false));
    scene.quads[0].background = rgb(0x345678).into();
    assert_eq!(prepare(&mut scene, &dirty, &atlas), Some(true));
    scene.quads[0].content_mask.bounds = bounds(0., 0., 114., 150.);
    assert_eq!(prepare(&mut scene, &dirty, &atlas), Some(true));
    scene.quads.insert(0, sample(280., 114., 0xaaffff));
    assert_eq!(prepare(&mut scene, &dirty, &atlas), Some(true));
    scene.quads.remove(0);
    assert_eq!(prepare(&mut scene, &dirty, &atlas), Some(true));
    scene.quads[0].order = 3;
    assert_eq!(prepare(&mut scene, &dirty, &atlas), Some(true));
    atlas.invalidate();
    assert_eq!(prepare(&mut scene, &dirty, &atlas), Some(true));
    dirty.changed[0] = rect(0, 0, 800, 600);
    assert_eq!(prepare(&mut scene, &dirty, &atlas), None);
}

#[test]
fn atlas_changes_outside_a_smaller_pulse_cannot_leak_into_the_next_larger_one() {
    let (mut dirty, mut scene) = pulsing_button();
    let mut atlas = AtlasChanges::default();
    let mut cache = BackdropCache::default();
    scene.monochrome_sprites.push(MonochromeSprite {
        order: 1,
        animation: Default::default(),
        bounds: bounds(311., 110., 8., 8.),
        content_mask: ContentMask { bounds: bounds(0., 0., 800., 600.) },
        color: rgb(0xffffff).into(),
        transformation: TransformationMatrix::unit(),
        tile: tile(1, 0, 0),
    });
    let large = dirty.changed[0];
    let mut pulse = |d: &Damage, a: &AtlasChanges| {
        scene.shadows[0].color.a -= 0.05;
        cache.prepare(&scene, d, a, |_| Some(())).map(single_patch).map(|p| p.capture)
    };
    assert_eq!(pulse(&dirty, &atlas), None);
    assert_eq!(pulse(&dirty, &atlas), Some(true));
    dirty.changed[0] = rect(98, 97, 210, 170);
    atlas.tile_changed(tile(1, 64, 0));
    assert_eq!(pulse(&dirty, &atlas), Some(false));
    atlas.tile_changed(tile(1, 8, 0));
    assert_eq!(pulse(&dirty, &atlas), Some(true));
    dirty.changed[0] = large;
    assert_eq!(pulse(&dirty, &atlas), Some(true));
    assert_eq!(pulse(&dirty, &atlas), Some(false));
    atlas.texture_changed(tile(1, 0, 0).texture_id);
    assert_eq!(pulse(&dirty, &atlas), Some(true));
}

#[test]
fn a_failed_allocation_does_not_leave_an_older_patch_available_for_reuse() {
    let (mut dirty, mut scene) = pulsing_button();
    let mut cache = BackdropCache::default();
    let atlas = AtlasChanges::default();
    let mut pulse = |frame: &mut Scene, dirty: &Damage, texture: Option<u32>| {
        frame.shadows[0].color.a -= 0.05;
        cache.prepare(frame, dirty, &atlas, |_| texture).map(single_patch).map(|p| (p.texture, p.capture))
    };
    assert_eq!(pulse(&mut scene, &dirty, Some(1)), None);
    assert_eq!(pulse(&mut scene, &dirty, Some(2)), Some((2, true)));
    let first = dirty.changed[0];
    dirty.changed[0] = rect(91, 94, 227, 190);
    assert_eq!(pulse(&mut scene, &dirty, None), None);
    dirty.changed[0] = first;
    assert_eq!(pulse(&mut scene, &dirty, Some(4)), Some((4, true)));
    assert_eq!(pulse(&mut scene, &dirty, None), Some((4, false)));
}

#[test]
fn splitting_a_draw_range_preserves_the_original_depth_and_path_offsets() {
    use gpui::PrimitiveBatch;
    let (dirty, scene) = pulsing_button();
    let behind = Region::before(dirty.changed[0], 2);
    let above = Region::from_order(dirty.changed[0], 2);
    assert_eq!(behind.opaque_instances(&scene), 1..2);
    assert_eq!(above.opaque_instances(&scene), 0..1);
    for (part, expected) in [(behind, 0..1), (above, 1..2)] {
        let mut batch = PrimitiveBatch::Quads(0..2);
        let mut depth = 0;
        assert!(part.trim_batch(&scene, &mut batch, &mut depth, &mut 0));
        assert!(matches!(batch, PrimitiveBatch::Quads(range) if range == expected));
        assert_eq!(depth, 1);
    }

    let mut scene = Scene::default();
    scene.insert_primitive(string(310.));
    scene.insert_primitive(sample(96., 310., 0xffaa44));
    scene.insert_primitive(string(315.));
    scene.finish();
    let cut = scene.paths[1].draw_order();
    assert!(cut > scene.paths[0].draw_order());
    let mut tiles = 0;
    let mut paths = PrimitiveBatch::Paths(0..2);
    let above = Region::from_order(Rect::screen(800, 600), cut);
    assert!(above.trim_batch(&scene, &mut paths, &mut 0, &mut tiles));
    assert!(matches!(paths, PrimitiveBatch::Paths(range) if range == (1..2)));
    assert_eq!(tiles, scene.paths[0].tile_count());
    assert!(tiles > 0);
}

#[test]
fn viewports_only_change_when_depth_changes() {
    let quads = gpui::PrimitiveBatch::Quads(0..2);
    let paths = gpui::PrimitiveBatch::Paths(0..1);
    let shadows = gpui::PrimitiveBatch::Shadows(0..1);
    let scale = gpui::quad_depth_scale(8);
    let mut depth = BatchDepth::new(scale, &(0..4));
    assert_eq!(depth.change(&quads, 0), None);
    let d = gpui::quad_depth(2, scale);
    assert_eq!(depth.change(&paths, 2), Some((d, d)));
    assert_eq!(depth.change(&shadows, 2), None);
    // A clipped quad still advances the cursor between visible batches.
    let d = gpui::quad_depth(6, scale);
    assert_eq!(depth.change(&shadows, 6), Some((d, d)));
    assert_eq!(depth.change(&quads, 6), Some((0., 1.)));

    let mut cleared = BatchDepth::new(scale, &(0..0));
    assert_eq!(cleared.change(&paths, 0), Some((1., 1.)));
    assert_eq!(cleared.change(&quads, 0), None);
    assert_eq!(cleared.change(&shadows, 2), None);
}

#[test]
fn only_claimed_windows_can_keep_frames() {
    let mut other = Tracker::default();
    let mut tracker = Tracker::default();
    let policy = WindowPolicy::claim();
    assert!(!WindowPolicy::claim().enabled());
    let screen = Rect::screen(200, 200);
    let frame = Scene::default();
    policy.enable(true);
    assert!(other.diff(screen, &frame, Some(&[]), None).is_err());
    assert!(other.diff(screen, &frame, Some(&[]), None).is_err());
    assert!(tracker.diff(screen, &frame, Some(&[]), None).is_err());
    let identical = tracker.diff(screen, &frame, Some(&[]), None).unwrap();
    assert!(identical.changed.is_empty());
    assert_eq!(identical.unchanged(), [screen]);
    policy.enable(false);
    assert!(tracker.diff(screen, &frame, Some(&[]), None).is_err());
    policy.enable(true);
    assert!(tracker.diff(screen, &frame, Some(&[]), None).is_err());
    assert!(tracker.diff(screen, &frame, Some(&[]), None).is_ok());
    assert!(tracker.diff(screen, &frame, None, None).is_err());
    assert!(tracker.diff(Rect::screen(201, 200), &frame, Some(&[]), None).is_err());
    tracker.reset();
    assert!(tracker.diff(Rect::screen(201, 200), &frame, Some(&[]), None).is_err());
}

#[test]
fn moved_deleted_and_recoloured_pixels_include_the_background_under_them() {
    let mut tracker = player();
    let mut frame = Scene::default();
    let screen = Rect::screen(800, 600);
    let mut bg = sample(0., 0., 1);
    bg.bounds = bounds(0., 0., 800., 600.);
    frame.quads.extend([bg, sample(24., 65., 2), sample(400., 400., 3), sample(615., 122., 4)]);
    assert!(tracker.diff(screen, &frame, Some(&[]), None).is_err());
    frame.quads[1].bounds.origin.x = ScaledPixels(148.25);
    let damage = tracker.diff(screen, &frame, Some(&[]), None).unwrap();
    assert_eq!(damage.changed, [rect(23, 64, 18, 26), rect(147, 64, 19, 26)]);
    assert_eq!(damage.visible(&frame).quads.len(), 2);
    frame.quads.remove(1);
    let damage = tracker.diff(screen, &frame, Some(&[]), None).unwrap();
    assert_eq!(damage.changed, [rect(147, 64, 19, 26)]);
    assert_eq!(damage.visible(&frame).quads.len(), 1);
    frame.quads[1].background = rgb(0x121314).into();
    let damage = tracker.diff(screen, &frame, Some(&[]), None).unwrap();
    assert_eq!(damage.changed, [rect(399, 399, 18, 26)]);
    frame.quads[1].content_mask.bounds = bounds(405., 406., 1., 1.);
    let damage = tracker.diff(screen, &frame, Some(&[]), None).unwrap();
    assert_eq!(damage.changed, [rect(399, 399, 18, 26)]);
}

#[test]
fn copies_cover_each_pixel_once_in_the_correct_direction() {
    let mut history = History::default();
    let policy = WindowPolicy::claim();
    policy.enable(true);
    let screen = Rect::screen(320, 180);
    let mut scene = Scene::default();
    scene.quads.push(sample(50., 42., 0xff5566));
    let mut atlas = AtlasChanges::default();
    let plan = |h: &mut History<&'static str>, scene: &Scene, changes: &AtlasChanges| {
        h.plan(scene, screen, changes, || Some("cache"))
    };
    measure::start_trace(std::time::Instant::now() + std::time::Duration::from_secs(30));
    assert!(plan(&mut history, &scene, &atlas).is_none());
    let seed = plan(&mut history, &scene, &atlas).unwrap();
    let mut copies = Vec::new();
    seed.copy_regions(&"output", |r, from, to| copies.push((r, *from, *to)));
    assert_eq!(copies, [(screen, "output", "cache")]);
    let still = plan(&mut history, &scene, &atlas).unwrap();
    copies.clear();
    still.copy_regions(&"output", |r, from, to| copies.push((r, *from, *to)));
    assert_eq!(copies, [(screen, "cache", "output")]);
    scene.quads[0] = sample(276., 147., 0xffffff);
    let repaint = plan(&mut history, &scene, &atlas).unwrap();
    let mut seen = vec![0; screen.area() as usize];
    repaint.copy_regions(&"output", |rect, from, to| {
        let moving = repaint.damage().unwrap().changed.contains(&rect);
        let direction = if moving { ("output", "cache") } else { ("cache", "output") };
        assert_eq!((*from, *to), direction);
        for y in rect.y..rect.bottom {
            for x in rect.x..rect.right {
                seen[(y * screen.width() + x) as usize] += 1;
            }
        }
    });
    assert!(seen.iter().all(|n| *n == 1));
    let stats = measure::finish_trace().unwrap();
    assert_eq!((stats.full_frames, stats.partial_frames, stats.copied_frames), (2, 1, 1));
    assert_eq!(stats.window_pixels, 4 * screen.area());
    assert_eq!(stats.redrawn_pixels, 2 * screen.area() + 2 * 18 * 26);
    atlas.invalidate();
    assert!(plan(&mut history, &scene, &atlas).is_none(), "atlas changed");
    assert!(plan(&mut history, &scene, &atlas).unwrap().damage().is_none());
    policy.enable(false);
    assert!(plan(&mut history, &scene, &atlas).is_none());
    policy.enable(true);
    assert!(plan(&mut history, &scene, &atlas).is_none());
    assert!(history.plan(&scene, screen, &atlas, || None).is_none(), "out of device memory");
    assert!(plan(&mut history, &scene, &atlas).unwrap().damage().is_none());
    assert!(plan(&mut history, &scene, &atlas).unwrap().damage().is_some());
    history.clear();
    assert!(plan(&mut history, &scene, &atlas).is_none());
}

#[test]
fn scissors_and_their_complement_partition_the_window() {
    let screen = Rect::screen(957, 511);
    for seed in 0u32..2048 {
        let mut value = seed;
        let mut next = |limit: u32| {
            value = value.wrapping_mul(1664525).wrapping_add(1013904223);
            (value >> 8) % limit
        };
        let mut dirty = Damage::new(screen);
        let mut expected = Vec::new();
        for _ in 0..next(16) {
            let b = bounds(next(1030) as f32 - 40.25, next(570) as f32 - 36.5, next(120) as f32, next(150) as f32);
            if let Some(clip) = screen.clip(b) {
                expected.push(clip);
            }
            dirty.add(b);
        }
        let Ok(damage) = dirty.finish() else { continue };
        let rest = damage.unchanged();
        let all: Vec<_> = damage.changed.iter().chain(&rest).copied().collect();
        assert_eq!(all.iter().map(|r| r.area()).sum::<u64>(), screen.area());
        for (i, &r) in all.iter().enumerate() {
            assert!(r.area() > 0 && screen.union(r) == screen);
            assert!(all[..i].iter().all(|other| !r.overlaps(*other)));
        }
        // A primitive can straddle two scissors. The partition above must
        // put every pixel of its footprint on the changed side.
        assert!(damage.changed.len() <= MAX_REGIONS);
        for r in expected {
            assert!(rest.iter().all(|&clip| !clip.overlaps(r)));
        }
    }
}

fn string(height: f32) -> PaintedPath {
    use gpui::{PathBuilder, px};

    let mut path = PathBuilder::fill();
    path.move_to(point(px(10.), px(320.)));
    path.line_to(point(px(80.), px(height)));
    path.line_to(point(px(170.), px(320.)));
    path.line_to(point(px(80.), px(329.)));
    path.close();
    PaintedPath::new(
        path.build().unwrap(),
        1.,
        ContentMask { bounds: Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.))) },
        rgb(0xffffff).into(),
    )
}

#[test]
fn path_uploads_restart_tile_and_curve_indices_each_frame() {
    let mut scene = Scene::default();
    for count in [3, 1, 0, 4, 2] {
        scene.paths = (0..count).map(|i| string(310. + i as f32 * 2.)).collect();
        let mut paints = Vec::new();
        let mut curves = Vec::new();
        let mut tiles = Vec::new();
        for path in &scene.paths {
            path.append_to(&mut paints, &mut curves, &mut tiles);
        }
        scene.with_path_data(|p, c, t| {
            assert_eq!(p, paints);
            assert_eq!(c, curves);
            assert_eq!(t, tiles);
        });
    }
}

#[test]
fn meters_and_paths_leave_the_grid_out_of_the_redraw() {
    let mut tracker = player();
    let mut scene = Scene::default();
    let screen = Rect::screen(800, 600);
    // One static window background underneath the entire library and both meters.
    let mut background = sample(0., 0., 0x121212);
    background.bounds = bounds(0., 0., 800., 600.);
    scene.quads.push(background);
    for row in 0..15 {
        for col in 0..22 {
            scene.quads.push(sample(210. + 24. * col as f32, 60. + 30. * row as f32, 0x626262));
        }
    }
    let bars = scene.quads.len();
    for col in 0..12 {
        scene.quads.push(sample(550. + 18. * col as f32, 550., 0xcccccc));
    }
    scene.paths.push(string(315.));
    assert!(tracker.diff(screen, &scene, Some(&[]), None).is_err());
    scene.paths[0] = string(324.);
    for bar in &mut scene.quads[bars..] {
        bar.bounds.origin.y = ScaledPixels(542.);
    }
    let dirty = tracker.diff(screen, &scene, Some(&[]), None).unwrap();
    let visible = dirty.visible(&scene);
    assert_eq!(dirty.changed.len(), 2);
    assert_eq!(visible.quads.len(), 13);
    assert_eq!(visible.paths.len(), 1);
    assert!(dirty.changed.iter().map(|r| r.area()).sum::<u64>() < screen.area() / 20);
    assert!(tracker.diff(screen, &scene, Some(&[]), None).unwrap().changed.is_empty());
    scene.paths[0] = string(324.);
    assert!(tracker.diff(screen, &scene, Some(&[]), None).unwrap().changed.is_empty());
    scene.paths.clear();
    assert!(!tracker.diff(screen, &scene, Some(&[]), None).unwrap().changed.is_empty());
    assert!(tracker.diff(screen, &scene, Some(&[]), None).unwrap().changed.is_empty());
}

#[test]
fn path_damage_tracks_geometry_fill_mask_and_order() {
    use gpui::{PaintedPath, PathBuilder, px};
    let mut tracker = player();
    let mut scene = Scene::default();
    let screen = Rect::screen(800, 600);
    let triangle = |peak: f32, color: u32, right: f32| {
        let mut path = PathBuilder::fill();
        path.move_to(point(px(10.), px(170.)));
        path.line_to(point(px(peak), px(120.)));
        path.line_to(point(px(160.), px(170.)));
        path.close();
        PaintedPath::new(
            path.build().unwrap(),
            1.,
            ContentMask { bounds: Bounds::new(point(px(0.), px(0.)), size(px(right), px(600.))) },
            rgb(color).into(),
        )
    };
    scene.paths.push(triangle(60., 0xffffff, 800.));
    assert!(tracker.diff(screen, &scene, Some(&[]), None).is_err());
    let moved = triangle(75., 0xffffff, 800.);
    assert_eq!(scene.paths[0].clipped_bounds(), moved.clipped_bounds());
    for path in [moved, triangle(75., 0xcacaca, 800.), triangle(75., 0xcacaca, 90.)] {
        scene.paths[0] = path;
        let dirty = tracker.diff(screen, &scene, Some(&[]), None).unwrap();
        assert_eq!(dirty.changed.len(), 1);
        assert!(dirty.changed[0].overlaps(rect(145, 165, 1, 1)));
        assert!(tracker.diff(screen, &scene, Some(&[]), None).unwrap().changed.is_empty());
    }
    scene.paths.clear();
    let removed = tracker.diff(screen, &scene, Some(&[]), None).unwrap();
    assert_eq!(removed.changed.len(), 1);
    assert!(!removed.changed[0].overlaps(rect(145, 165, 1, 1)));

    // The same triangle on opposite sides of a quad paints different pixels.
    let mut stack = Scene::default();
    let path = triangle(60., 0xffffff, 800.);
    stack.insert_primitive(path.clone());
    stack.insert_primitive(sample(55., 145., 0x121212));
    stack.insert_primitive(path);
    stack.finish();
    assert_ne!(stack.paths[0].draw_order(), stack.paths[1].draw_order());
    assert!(!stack.paths[0].same_paint(&stack.paths[1]));
}

#[test]
fn flip_presentation_rebuilds_every_dirty_pixel_even_when_buffers_rotate() {
    let mut history = History::<u8>::default();
    WindowPolicy::claim().enable(true);
    let mut atlas = AtlasChanges::default();
    let screen = Rect::screen(120, 64);
    let mut scene = Scene::default();
    let mut displayed = vec![0; screen.area() as usize];
    let pixels = |area: Rect| {
        (area.y..area.bottom).flat_map(move |y| (area.x..area.right).map(move |x| (y * screen.width() + x) as usize))
    };
    for (i, x) in [5, 6, 74, 74, 8, 24, 36, 28, 29, 95].into_iter().enumerate() {
        if i == 4 {
            atlas.invalidate();
        }
        if i == 7 {
            history.clear();
        }
        scene.quads.clear();
        scene.quads.push(sample(x as f32, 4., 0xffffff));
        let mut frame = vec![0; displayed.len()];
        for pixel in pixels(rect(x, 4, 16, 24)) {
            frame[pixel] = 1;
        }
        let damage = history.present_regions(&scene, screen, &atlas);
        assert_eq!(damage.is_none(), matches!(i, 0 | 4 | 7));
        if let Some(damage) = damage {
            // Previous buffer contents are undefined. Only completely
            // repainted rectangles can replace the displayed pixels.
            assert_eq!(damage.changed.is_empty(), i == 3);
            let mut back = vec![2; displayed.len()];
            for r in damage.changed {
                for pixel in pixels(r) {
                    assert_eq!(back[pixel], 2);
                    back[pixel] = frame[pixel];
                    displayed[pixel] = back[pixel];
                }
            }
        } else {
            displayed.clone_from(&frame);
        }
        assert_eq!(displayed, frame);
    }
    let seed = history.plan(&scene, screen, &atlas, || Some(1)).unwrap();
    assert!(seed.damage().is_none());
    assert!(history.present_regions(&scene, screen, &atlas).unwrap().changed.is_empty());
    assert!(history.plan(&scene, screen, &atlas, || Some(2)).unwrap().damage().is_none());
    assert!(history.present_regions(&scene, Rect::screen(240, 128), &atlas).is_none());
}

#[test]
fn reuse_allocations_but_never_pixels_after_a_full_draw_or_resize() {
    let mut history = History::default();
    let policy = WindowPolicy::claim();
    policy.enable(true);
    let frame = Scene::default();
    let screen = Rect::screen(800, 600);
    let mut atlas = AtlasChanges::default();
    let unexpected = || -> Option<u32> { panic!("unexpected allocation") };
    assert!(history.plan(&frame, screen, &atlas, unexpected).is_none());
    let first = history.plan(&frame, screen, &atlas, || Some(1)).unwrap();
    assert!(first.damage().is_none());
    let partial = history.plan(&frame, screen, &atlas, unexpected).unwrap();
    assert!(partial.damage().is_some());
    assert_eq!(partial.retained(), first.retained());
    atlas.invalidate();
    assert!(history.plan(&frame, screen, &atlas, unexpected).is_none());
    let reseed = history.plan(&frame, screen, &atlas, unexpected).unwrap();
    assert!(reseed.damage().is_none());
    assert_eq!(reseed.retained(), first.retained());
    let larger = Rect::screen(1600, 1200);
    assert!(history.plan(&frame, larger, &atlas, unexpected).is_none());
    let seed = history.plan(&frame, larger, &atlas, || Some(2)).unwrap();
    assert!(seed.damage().is_none());
    assert_ne!(seed.retained(), first.retained());
    seed.copy_regions(&0, |rect, from, to| assert_eq!((rect, *from, *to), (larger, 0, 2)));
    for size in [Rect::screen(0, 600), Rect::screen(8192, 4096)] {
        assert!(history.plan(&frame, size, &atlas, unexpected).is_none());
        assert!(history.plan(&frame, size, &atlas, unexpected).is_none());
    }
}

#[test]
fn traces_ignore_auxiliary_windows_and_count_fullscreen_as_full_draws() {
    use std::time::{Duration, Instant};
    let mut history = History::default();
    let policy = WindowPolicy::claim();
    policy.enable(false);
    let mut auxiliary = History::default();
    let scene = Scene::default();
    let screen = Rect::screen(320, 180);
    let atlas = AtlasChanges::default();
    let stop = Instant::now() + Duration::from_secs(30);
    measure::start_trace(stop);
    assert!(auxiliary.plan(&scene, screen, &atlas, || Some(1)).is_none());
    WindowPolicy::claim_auxiliary();
    assert!(auxiliary.enabled());
    assert!(!history.enabled());
    assert!(!WindowPolicy::claim().enabled());
    assert!(auxiliary.plan(&scene, screen, &atlas, || Some(1)).is_none());
    assert!(auxiliary.plan(&scene, screen, &atlas, || Some(1)).unwrap().damage().is_none());
    let retained = auxiliary.plan(&scene, screen, &atlas, || panic!("already allocated")).unwrap();
    assert!(retained.damage().unwrap().changed.is_empty());
    auxiliary.full_draw(screen);
    assert!(measure::finish_trace().is_none());
    measure::start_trace(stop);
    assert!(history.plan(&scene, screen, &atlas, || Some(1)).is_none());
    let stats = measure::finish_trace().unwrap();
    assert_eq!((stats.full_frames, stats.window_pixels, stats.redrawn_pixels), (1, screen.area(), screen.area()));
    measure::start_trace(Instant::now());
    assert!(history.plan(&scene, screen, &atlas, || Some(1)).is_none());
    assert!(measure::finish_trace().is_none());
}

#[test]
fn large_or_fragmented_updates_use_the_full_scene() {
    let screen = Rect::screen(1280, 720);
    let mut middle = Damage::new(screen);
    middle.add(bounds(134., 40., 1012., 582.));
    let Ok(d) = middle.finish() else { panic!("scrolling more than half the window redrew the side panels") };
    assert_eq!(d.changed, [rect(133, 39, 1014, 584)]);
    let mut big = Damage::new(screen);
    big.add(bounds(-20., 0., 1300., 590.));
    assert_eq!(big.finish().err(), Some("area_limit"));
    let mut tiny = Damage::new(screen);
    for n in 0..13 {
        tiny.add(bounds(20. + 320. * (n % 4) as f32, 10. + 180. * (n / 4) as f32, 105., 70.));
    }
    assert_eq!(tiny.finish().err(), Some("region_limit"));
    assert_eq!(screen.clip(bounds(f32::NAN, 0., 20., 20.)), Some(screen));
    assert_eq!(screen.clip(bounds(1279.9, 719.9, 20., 20.)), Some(rect(1278, 718, 2, 2)));
}

#[test]
fn the_glow_can_overlap_the_scrolling_grid_without_redrawing_the_whole_bar() {
    let screen = Rect::screen(1800, 1000);
    let grid = rect(259, 43, 1266, 842);
    let glow = rect(237, 809, 266, 191);
    for order in [[grid, glow], [glow, grid]] {
        let mut dirty = Damage::new(screen);
        for region in order {
            dirty.include(region);
        }
        let d = dirty.finish().unwrap();
        assert_eq!(d.changed.len(), 2);
        assert!(d.changed.contains(&rect(237, 885, 266, 115)));
        assert!(d.changed.contains(&rect(237, 43, 1288, 842)));
        assert!(d.changed.iter().all(|r| !r.overlaps(rect(520, 890, 1200, 110))));
        assert!(d.unchanged().iter().all(|r| !r.overlaps(grid) && !r.overlaps(glow)));
    }
}

#[test]
fn widening_a_row_rechecks_an_earlier_change_in_the_margin() {
    let mut dirty = Damage::new(Rect::screen(1800, 1000));
    dirty.include(rect(242, 510, 8, 18));
    dirty.include(rect(259, 115, 1266, 842));
    dirty.include(rect(237, 0, 266, 191));
    let d = dirty.finish().unwrap();
    assert_eq!(d.changed.len(), 2);
    assert!(d.changed.contains(&rect(237, 0, 266, 115)));
    assert!(d.changed.contains(&rect(237, 115, 1288, 842)));
}

#[test]
fn scrolling_many_dense_rows_preserves_both_stationary_panels() {
    let screen = Rect::screen(4096, 2244);
    let mut dirty = Damage::new(screen);
    let mut cells = Vec::new();
    for row in 0..6 {
        for column in 0..12 {
            let b = bounds(672. + column as f32 * 232., 100. + row as f32 * 305., 192., 216.);
            cells.push(screen.clip(b).unwrap());
            dirty.add(b);
        }
    }
    let Ok(d) = dirty.finish() else { panic!("moving covers redrew the side panels") };
    assert!(d.changed.len() <= MAX_REGIONS);
    assert!(d.changed.iter().all(|r| r.x >= 600 && r.right <= 3500));
    for cell in cells {
        assert!(d.changed.iter().any(|r| r.union(cell) == *r));
    }
}

#[test]
fn scattered_letters_on_a_dense_display_stay_in_their_line() {
    let screen = Rect::screen(4096, 2244);
    let mut dirty = Damage::new(screen);
    let mut glyphs = Vec::new();
    for i in 0..28 {
        let b = bounds(924. + i as f32 * 52., 106. + (i % 3) as f32 * 5., 12., 32.);
        glyphs.push(screen.clip(b).unwrap());
        dirty.add(b);
    }
    let Ok(d) = dirty.finish() else { panic!("a moving title redrew the window") };
    assert!(d.changed.len() <= MAX_REGIONS);
    assert!(d.changed.iter().map(|r| r.area()).sum::<u64>() < screen.area() / 100);
    for clipped in glyphs {
        assert!(d.changed.iter().any(|r| r.union(clipped) == *r));
    }
}

#[test]
fn an_inserted_glyph_and_a_second_animation_leave_the_grid_untouched() {
    let screen = Rect::screen(4096, 2244);
    let sprite = |x: f32, y: f32| gpui::MonochromeSprite {
        bounds: bounds(x, y, 16., 28.),
        content_mask: ContentMask { bounds: bounds(0., 0., 4096., 2244.) },
        transformation: TransformationMatrix::unit(),
        order: 0,
        animation: Default::default(),
        color: rgb(0xffffff).into(),
        tile: tile(0, 0, 0),
    };
    let mut old = vec![sprite(24., 65.)];
    for i in 0..96 {
        old.push(sprite(180. + (i % 12) as f32 * 320., 200. + (i / 12) as f32 * 212.));
    }
    old.push(sprite(3000., 2060.));
    let mut new = old.clone();
    new[0] = sprite(22., 65.);
    new.insert(1, sprite(39., 65.));
    *new.last_mut().unwrap() = sprite(3005., 2060.);
    let mut shifted = new.clone();
    shifted.pop();
    for (before, after) in [(&old, &new), (&new, &old), (&old, &shifted), (&shifted, &old)] {
        let mut previous = before.clone();
        let mut dirty = Damage::new(screen);
        update(&mut previous, after, &mut dirty);
        assert!(previous.iter().zip(after).all(|(p, q)| p.same(q)));
        assert_eq!(previous.len(), after.len());
        let Ok(d) = dirty.finish() else { panic!("static grid was repainted") };
        assert_eq!(d.changed.len(), 2);
        assert!(d.changed.iter().all(|r| r.bottom < 150 || r.y > 2000));
    }
}

#[test]
fn the_opaque_pass_skips_quads_that_only_draw_in_the_color_pass() {
    let square = sample(10., 100., 1);
    let mut translucent = square;
    translucent.background = gpui::rgba(0xff0000fe).into();
    let mut rounded = square;
    rounded.corner_radii.bottom_left = ScaledPixels(1.);
    let mut border = square;
    border.border_widths.right = ScaledPixels(1.);
    let mut pattern = square;
    pattern.background = gpui::checkerboard(rgb(1), 2.);
    let region = Region::all(rect(10, 104, 8, 8));
    let mut scene = Scene::default();
    scene.quads.extend([translucent, rounded, border, pattern]);
    assert!(region.opaque_instances(&scene).is_empty());

    scene.quads.insert(1, square);
    scene.quads.insert(3, square);
    assert_eq!(region.opaque_instances(&scene), 2..5);
    scene.quads[1].content_mask.bounds = bounds(100., 200., 20., 20.);
    assert_eq!(region.opaque_instances(&scene), 2..3);
}

#[test]
fn clipping_disjoint_batches_preserves_depth_and_reverse_opaque_indices() {
    use gpui::PrimitiveBatch;
    let mut scene = Scene::default();
    scene.quads.extend([10., 50., 110., 300., 600., 710.].map(|x| sample(x, 100., 1)));
    let middle = Region::all(rect(110, 108, 12, 12));
    let mut quads = 0;
    let mut tiles = 0;
    let mut batch = PrimitiveBatch::Quads(0..5);
    assert!(middle.trim_batch(&scene, &mut batch, &mut quads, &mut tiles));
    let PrimitiveBatch::Quads(draw) = batch else { panic!() };
    assert_eq!(draw, 2..3);
    quads += draw.len() as u32;
    assert_eq!(quads, 5);
    assert_eq!(middle.opaque_instances(&scene), 3..4);
    let mut later = PrimitiveBatch::Quads(5..6);
    assert!(!middle.trim_batch(&scene, &mut later, &mut quads, &mut tiles));
    assert_eq!(quads, 6);
    assert_eq!(tiles, 0);
    assert!(Region::all(rect(30, 12, 5, 6)).opaque_instances(&scene).is_empty());
}

#[test]
fn scissor_filter_keeps_the_same_antialiased_edge_as_damage() {
    let screen = Rect::screen(800, 600);
    let r = rect(130, 120, 21, 33);
    for i in -160..440 {
        for j in -120..530 {
            let b = bounds(100. + i as f32 * 0.125, 100. + j as f32 * 0.125, 16., 12.);
            assert_eq!(r.touches(b), r.overlaps(screen.clip(b).unwrap()));
        }
    }
}

impl Damage {
    fn unchanged(&self) -> Vec<Rect> {
        let mut rest = Vec::new();
        self.screen.outside(&self.changed, &mut |r| rest.push(r));
        rest
    }

    fn visible(&self, scene: &Scene) -> Scene {
        let mut visible = Scene::default();
        self.select(scene, &mut visible);
        visible
    }
}

#[test]
fn partial_draws_do_not_leak_instances_into_other_frames_or_windows() {
    let mut scene = Scene::default();
    scene.quads.push(sample(50., 50., 0xeeeeee));
    scene.quads.push(sample(450., 250., 0x111111));
    scene.paths.push(string(315.));
    let screen = Rect::screen(800, 600);
    let mut left = Damage::new(screen);
    left.changed.push(rect(0, 0, 200, 400));
    let mut right = Damage::new(screen);
    right.changed.push(rect(400, 200, 200, 200));
    let other = |visible: &Scene| {
        assert_eq!(visible.quads.len(), 1);
        assert_eq!(visible.quads[0].bounds, scene.quads[1].bounds);
        assert!(visible.paths.is_empty());
    };
    Damage::with_visible(&scene, Some(&left), |visible| {
        Damage::with_visible(&scene, Some(&right), other);
        assert_eq!(visible.quads.len(), 1);
        assert_eq!(visible.quads[0].bounds, scene.quads[0].bounds);
        assert_eq!(visible.paths.len(), 1);
    });
    Damage::with_visible(&scene, Some(&right), other);
    right.changed.clear();
    Damage::with_visible(&scene, Some(&right), |visible| assert!(visible.quads.is_empty()));
    Damage::with_visible(&scene, None, |full| assert!(std::ptr::eq(full, &scene)));
}

#[test]
fn cached_and_direct_visibility_include_the_same_instances() {
    let mut scene = Scene::default();
    let screen = Rect::screen(800, 600);
    let mut coverage = Coverage::default();
    for n in 0..96 {
        scene.quads.push(sample(n as f32 * 17.25 - 250., (n % 4) as f32 * 32., n));
    }
    coverage.rebuild(screen, &scene);
    let stored = Arc::new(coverage);
    for left in 0..64 {
        let mut dirty = Damage::new(screen);
        dirty.include(rect(8 * left, 12, 32, 24));
        dirty.include(rect(780, 80, 16, 48));
        let direct = dirty.visible(&scene);
        dirty.coverage = Some(stored.clone());
        let indexed = dirty.visible(&scene);
        assert_eq!(direct.quads.len(), indexed.quads.len());
        assert!(direct.quads.iter().zip(&indexed.quads).all(|(a, b)| a.same(b)));
    }
}

#[test]
fn inserting_and_removing_items_keeps_later_runs_visible() {
    let screen = Rect::screen(800, 600);
    let mut scene = Scene::default();
    let mut coverage = Arc::new(Coverage::default());
    for (index, (range, n)) in
        [(0..0, 81), (16..32, 0), (15..18, 3), (17..29, 1), (0..0, 10), (64..64, 1), (63..65, 0), (0..63, 0)]
            .into_iter()
            .enumerate()
    {
        let added: Vec<_> = (0..n).map(|i| sample(i as f32 * 8., 50. * index as f32, i)).collect();
        Arc::make_mut(&mut coverage).quads.replace(range.clone(), screen, &added);
        scene.quads.splice(range, added);
        for x in (0..710).step_by(7) {
            let mut dirty = Damage::new(screen);
            dirty.include(rect(x, 0, 3, 500));
            let direct = dirty.visible(&scene);
            dirty.coverage = Some(coverage.clone());
            let cached = dirty.visible(&scene);
            assert_eq!(direct.quads.len(), cached.quads.len());
            assert!(direct.quads.iter().zip(&cached.quads).all(|(a, b)| a.same(b)));
        }
    }
}

#[test]
fn replacing_canvases_keeps_the_rest_of_the_scene_in_order() {
    let at = |order, x| Quad { order, ..sample(x, 100., order) };
    let static_row = [at(20, 200.), at(24, 240.)];
    let mut previous = vec![at(1, 10.), at(11, 55.), static_row[0], static_row[1], at(34, 400.), at(51, 700.)];
    let next = [at(1, 10.), at(12, 72.), at(13, 91.), static_row[0], static_row[1], at(41, 500.), at(51, 700.)];
    let mut dirty = Damage::new(Rect::screen(800, 600));
    let mut bounds = visibility::Areas::default();
    bounds.replace(0..0, dirty.screen, &previous);
    update_canvases(&mut previous, &next, &[10..20, 30..40, 40..50], &mut dirty, Some(&mut bounds));
    assert_eq!(bounds.items, next.map(|q| Coverage::bounds(dirty.screen, &q)));
    assert_eq!(previous.len(), next.len());
    assert!(previous.iter().zip(next).all(|(a, b)| a.same(&b)));
    let damage = dirty.finish().unwrap();
    for x in [55, 72, 91, 400, 500] {
        assert!(damage.changed.iter().any(|r| r.overlaps(rect(x, 100, 16, 24))));
    }
    for x in [10, 200, 240, 700] {
        assert!(!damage.changed.iter().any(|r| r.overlaps(rect(x, 100, 16, 24))));
    }
}

#[test]
fn a_new_lyric_line_and_a_shorter_title_do_not_repaint_static_rows() {
    let line = |order, y, n| (0..n).map(move |i| Quad { order, ..sample(20. + i as f32 * 18., y, i) });
    let screen = Rect::screen(800, 600);
    let old: Vec<_> = line(1, 120., 21).chain(line(1, 260., 30)).chain(line(4, 500., 22)).collect();
    for count in [1, 5, 20, 21] {
        let new: Vec<_> = line(1, 40., 20).chain(old[..51].iter().copied()).chain(line(4, 501., count)).collect();
        for (before, after) in [(&old, &new), (&new, &old)] {
            let mut dirty = Damage::new(screen);
            let mut previous = before.clone();
            update(&mut previous, after, &mut dirty);
            assert!(previous.iter().zip(after).all(|(p, q)| p.same(q)));
            assert_eq!(previous.len(), after.len());
            let damage = dirty.finish().unwrap();
            assert_eq!(damage.changed.len(), 2);
            assert!(damage.changed.iter().all(|r| r.bottom < 100 || r.y > 490));
        }
    }
}

#[test]
fn edits_keep_the_same_draws_in_the_same_order_outside_the_damage() {
    // Include repeated, overlapping draws. Two identical glyphs on either
    // side of an edit are not interchangeable if it changes the layering.
    let screen = Rect::screen(800, 600);
    let mut seed = 539u32;
    let mut next = |limit: usize| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as usize % limit
    };
    let palette: Vec<_> =
        (0..20).map(|i| sample(20. + (i % 5) as f32 * 61., 80. + (i / 10) as f32 * 220., i)).collect();
    let mut checked = 0;
    for _ in 0..500 {
        let before: Vec<_> = (0..48).map(|_| palette[next(palette.len())]).collect();
        let mut after = before.clone();
        for _ in 0..1 + next(9) {
            let at = next(after.len());
            match next(4) {
                0 => after.insert(at, palette[next(palette.len())]),
                1 => {
                    after.remove(at);
                }
                2 => {
                    let to = next(after.len());
                    after.swap(at, to);
                }
                _ => after[at].order += 1,
            }
        }
        let mut previous = before.clone();
        let mut dirty = Damage::new(screen);
        update(&mut previous, &after, &mut dirty);
        assert_eq!(previous.len(), after.len());
        assert!(previous.iter().zip(&after).all(|(a, b)| a.same(b)));
        let Ok(d) = dirty.finish() else { continue };
        assert!(d.changed.len() <= MAX_REGIONS);
        for (i, &r) in d.changed.iter().enumerate() {
            assert!(d.changed[..i].iter().all(|other| !other.overlaps(r)));
        }
        for r in d.unchanged() {
            let visible = |q: &&Quad| r.overlaps(screen.clip(q.footprint()).unwrap());
            let mut original = before.iter().filter(visible);
            for item in after.iter().filter(visible) {
                assert!(original.next().is_some_and(|p| p.same(item)));
            }
            assert!(original.next().is_none());
        }
        checked += 1;
    }
    assert!(checked > 450);
}

fn tile(texture: u32, x: i32, y: i32) -> gpui::AtlasTile {
    gpui::AtlasTile {
        texture_id: gpui::AtlasTextureId { kind: gpui::AtlasTextureKind::Monochrome, index: texture },
        tile_id: gpui::TileId(0),
        padding: 0,
        bounds: Bounds::new(point(x.into(), y.into()), size(8.into(), 8.into())),
    }
}

#[test]
fn atlas_writes_repaint_the_sampled_texels_and_linear_filter_neighbours() {
    let mut history = History::default();
    WindowPolicy::claim().enable(true);
    let mut scene = Scene::default();
    for (x, tile) in [(25., tile(0, 0, 0)), (150., tile(0, 8, 24)), (400., tile(1, 0, 0))] {
        scene.monochrome_sprites.push(MonochromeSprite {
            order: 0,
            animation: Default::default(),
            bounds: bounds(x, 100., 8., 8.),
            content_mask: ContentMask { bounds: bounds(0., 0., 800., 600.) },
            color: rgb(0xFFFFFF).into(),
            transformation: TransformationMatrix::unit(),
            tile,
        });
    }
    let screen = Rect::screen(800, 600);
    let mut atlas = AtlasChanges::default();
    let mut plan = |atlas: &AtlasChanges| history.plan(&scene, screen, atlas, || Some(0));
    assert!(plan(&atlas).is_none());
    assert!(plan(&atlas).unwrap().damage().is_none());
    atlas.tile_changed(tile(0, 16, 0));
    assert!(plan(&atlas).unwrap().damage().unwrap().changed.is_empty());
    atlas.tile_changed(tile(0, 8, 8));
    atlas.tile_changed(tile(0, 0, 24));
    let frame = plan(&atlas).unwrap();
    let changed = &frame.damage().unwrap().changed;
    assert_eq!(changed.len(), 2);
    assert!(changed.contains(&rect(24, 99, 10, 10)));
    assert!(changed.contains(&rect(149, 99, 10, 10)));
    atlas.tile_changed(tile(1, 0, 0));
    assert_eq!(plan(&atlas).unwrap().damage().unwrap().changed, [rect(399, 99, 10, 10)]);
    // Retiring a different page or a texture of another kind cannot
    // disturb the window, even if the numeric indices match.
    atlas.texture_changed(tile(7, 0, 0).texture_id);
    atlas.texture_changed(gpui::AtlasTextureId { kind: gpui::AtlasTextureKind::Polychrome, index: 0 });
    assert!(plan(&atlas).unwrap().damage().unwrap().changed.is_empty());
    atlas.texture_changed(tile(0, 0, 0).texture_id);
    let frame = plan(&atlas).unwrap();
    let changed = &frame.damage().unwrap().changed;
    assert_eq!(changed.len(), 2);
    assert!(changed.contains(&rect(24, 99, 10, 10)));
    assert!(changed.contains(&rect(149, 99, 10, 10)));
    atlas.invalidate();
    atlas.tile_changed(tile(1, 40, 40));
    assert!(plan(&atlas).is_none());
}

#[test]
fn windows_that_miss_atlas_updates_rebuild_their_own_baseline() {
    let mut atlas = AtlasChanges::default();
    let old = atlas.revision;
    atlas.tile_changed(tile(0, 10, 10));
    let recent = atlas.revision;
    for i in 0..atlas::UPLOADS as i32 {
        atlas.tile_changed(tile(0, 20 * i, 50));
    }
    assert!(atlas.since(old).is_none());
    assert_eq!(atlas.since(recent).unwrap().len(), atlas::UPLOADS);
    assert!(atlas.since(atlas.revision).unwrap().is_empty());
    atlas.invalidate();
    assert!(atlas.since(recent).is_none());
}

#[test]
fn atlas_readers_keep_their_own_snapshot_across_compaction_and_reset() {
    let mut atlas = AtlasChanges::default();
    atlas.revision = u64::MAX - 2;
    let original = atlas.revision;
    for i in 0..4 {
        atlas.tile_changed(tile(1, i, 0));
    }
    let paused = atlas.clone();
    for i in 4..(atlas::UPLOADS as i32 * 4 + 5) {
        let start = atlas.revision.wrapping_sub((i as usize).min(atlas::UPLOADS - 1) as u64);
        atlas.tile_changed(tile(1, i, 0));
        let updates = atlas.since(start).unwrap();
        assert_eq!(updates.len(), (i as usize + 1).min(atlas::UPLOADS));
        for (j, item) in updates.iter().rev().enumerate() {
            assert_eq!(*item, atlas::Edit::Tile(tile(1, i - j as i32, 0)));
        }
    }
    let loaded = atlas.revision;
    atlas.invalidate();
    atlas.tile_changed(tile(2, 0, 0));
    assert!(atlas.since(loaded).is_none());
    assert_eq!(paused.since(original).unwrap().len(), 4);
    assert_eq!(paused.since(original).unwrap()[3], atlas::Edit::Tile(tile(1, 3, 0)));
}

#[test]
fn trace_reports_why_each_full_draw_was_needed() {
    use std::time::{Duration, Instant};
    let mut history = History::default();
    WindowPolicy::claim().enable(true);
    let mut scene = Scene::default();
    let screen = Rect::screen(800, 600);
    let mut atlas = AtlasChanges::default();
    let mut draw = |scene: &Scene, atlas: &AtlasChanges| {
        history.plan(scene, screen, atlas, || Some(0));
    };
    measure::start_trace(Instant::now() + Duration::from_secs(30));
    draw(&scene, &atlas);
    draw(&scene, &atlas);
    draw(&scene, &atlas);
    scene.quads.push(sample(50., 50., 1));
    draw(&scene, &atlas);
    atlas.invalidate();
    draw(&scene, &atlas);
    scene.quads[0].bounds = bounds(0., 0., 800., 600.);
    draw(&scene, &atlas);
    let trace = measure::finish_trace().unwrap();
    let plans: Vec<_> = trace.plans.iter().map(|plan| plan.reason).collect();
    assert_eq!(plans, ["new_frame", "warmup", "copy", "partial", "atlas", "area_limit"]);
    assert_eq!(trace.plans[5].limit_at, Some("quads"));
    assert!(trace.plans[..5].iter().all(|plan| plan.limit_at.is_none()));
    assert_eq!(trace.full_reasons.values().sum::<u64>(), trace.full_frames);
    assert_eq!(trace.plans.iter().map(|plan| plan.pixels).sum::<u64>(), trace.redrawn_pixels);
    assert_eq!(trace.dropped_plans, 0);
}
