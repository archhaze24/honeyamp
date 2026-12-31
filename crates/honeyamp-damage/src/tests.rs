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

#[test]
fn only_the_claimed_player_can_keep_frames() {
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
    assert_eq!(identical.unchanged, [screen]);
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
        let all: Vec<_> = damage.changed.iter().chain(&damage.unchanged).copied().collect();
        assert_eq!(all.iter().map(|r| r.area()).sum::<u64>(), screen.area());
        for (i, &r) in all.iter().enumerate() {
            assert!(r.area() > 0 && screen.union(r) == screen);
            assert!(all[..i].iter().all(|other| !r.overlaps(*other)));
        }
        for r in expected {
            assert!(damage.changed.iter().any(|&clip| clip.union(r) == clip));
        }
    }
}

#[test]
fn meters_and_paths_leave_the_grid_out_of_the_redraw() {
    use gpui::{PaintedPath, PathBuilder, px};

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
    let string = |height| {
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
    };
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
    assert!(!tracker.diff(screen, &scene, Some(&[]), None).unwrap().changed.is_empty());
    scene.paths.clear();
    assert!(!tracker.diff(screen, &scene, Some(&[]), None).unwrap().changed.is_empty());
    assert!(tracker.diff(screen, &scene, Some(&[]), None).unwrap().changed.is_empty());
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
    assert!(history.plan(&frame, screen, &atlas, || Some(1)).unwrap().damage().is_none());
    assert!(history.plan(&frame, screen, &atlas, unexpected).unwrap().damage().is_some());
    atlas.invalidate();
    assert!(history.plan(&frame, screen, &atlas, unexpected).is_none());
    assert!(history.plan(&frame, screen, &atlas, unexpected).unwrap().damage().is_none());
    let larger = Rect::screen(1600, 1200);
    assert!(history.plan(&frame, larger, &atlas, unexpected).is_none());
    let seed = history.plan(&frame, larger, &atlas, || Some(2)).unwrap();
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
        for r in d.unchanged {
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
    atlas.inserted(tile(0, 16, 0));
    assert!(plan(&atlas).unwrap().damage().unwrap().changed.is_empty());
    atlas.inserted(tile(0, 8, 8));
    atlas.inserted(tile(0, 0, 24));
    let frame = plan(&atlas).unwrap();
    let changed = &frame.damage().unwrap().changed;
    assert_eq!(changed.len(), 2);
    assert!(changed.contains(&rect(24, 99, 10, 10)));
    assert!(changed.contains(&rect(149, 99, 10, 10)));
    atlas.inserted(tile(1, 0, 0));
    assert_eq!(plan(&atlas).unwrap().damage().unwrap().changed, [rect(399, 99, 10, 10)]);
    atlas.invalidate();
    atlas.inserted(tile(1, 40, 40));
    assert!(plan(&atlas).is_none());
}

#[test]
fn windows_that_miss_atlas_updates_rebuild_their_own_baseline() {
    let mut atlas = AtlasChanges::default();
    let old = atlas.revision;
    atlas.inserted(tile(0, 10, 10));
    let recent = atlas.revision;
    for i in 0..atlas::UPLOADS as i32 {
        atlas.inserted(tile(0, 20 * i, 50));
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
        atlas.inserted(tile(1, i, 0));
    }
    let paused = atlas.clone();
    for i in 4..(atlas::UPLOADS as i32 * 4 + 5) {
        let start = atlas.revision.wrapping_sub((i as usize).min(atlas::UPLOADS - 1) as u64);
        atlas.inserted(tile(1, i, 0));
        let updates = atlas.since(start).unwrap();
        assert_eq!(updates.len(), (i as usize + 1).min(atlas::UPLOADS));
        for (j, item) in updates.iter().rev().enumerate() {
            assert_eq!(item.bounds, tile(1, i - j as i32, 0).bounds);
        }
    }
    let loaded = atlas.revision;
    atlas.invalidate();
    atlas.inserted(tile(2, 0, 0));
    assert!(atlas.since(loaded).is_none());
    assert_eq!(paused.since(original).unwrap().len(), 4);
    assert_eq!(paused.since(original).unwrap()[3].bounds, tile(1, 3, 0).bounds);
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
