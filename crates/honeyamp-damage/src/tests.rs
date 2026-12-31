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
    assert!(other.diff(screen, &frame, false).is_none());
    assert!(other.diff(screen, &frame, false).is_none());
    assert!(tracker.diff(screen, &frame, false).is_none());
    let identical = tracker.diff(screen, &frame, false).unwrap();
    assert!(identical.changed.is_empty());
    assert_eq!(identical.unchanged, [screen]);
    policy.enable(false);
    assert!(tracker.diff(screen, &frame, false).is_none());
    policy.enable(true);
    assert!(tracker.diff(screen, &frame, false).is_none());
    assert!(tracker.diff(screen, &frame, false).is_some());
    assert!(tracker.diff(screen, &frame, true).is_none());
    assert!(tracker.diff(Rect::screen(201, 200), &frame, false).is_none());
    tracker.reset();
    assert!(tracker.diff(Rect::screen(201, 200), &frame, false).is_none());
}

#[test]
fn moved_deleted_and_recoloured_pixels_include_the_background_under_them() {
    let mut tracker = player();
    let mut frame = Scene::default();
    let screen = Rect::screen(800, 600);
    let mut bg = sample(0., 0., 1);
    bg.bounds = bounds(0., 0., 800., 600.);
    frame.quads.extend([bg, sample(24., 65., 2), sample(400., 400., 3), sample(615., 122., 4)]);
    assert!(tracker.diff(screen, &frame, false).is_none());
    frame.quads[1].bounds.origin.x = ScaledPixels(148.25);
    let damage = tracker.diff(screen, &frame, false).unwrap();
    assert_eq!(damage.changed, [rect(23, 64, 18, 26), rect(147, 64, 19, 26)]);
    assert_eq!(damage.visible(&frame).quads.len(), 2);
    frame.quads.remove(1);
    let damage = tracker.diff(screen, &frame, false).unwrap();
    assert_eq!(damage.changed, [rect(147, 64, 19, 26)]);
    assert_eq!(damage.visible(&frame).quads.len(), 1);
    frame.quads[1].background = rgb(0x121314).into();
    let damage = tracker.diff(screen, &frame, false).unwrap();
    assert_eq!(damage.changed, [rect(399, 399, 18, 26)]);
    frame.quads[1].content_mask.bounds = bounds(405., 406., 1., 1.);
    let damage = tracker.diff(screen, &frame, false).unwrap();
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
    let plan = |h: &mut History<&'static str>, scene: &Scene, rev| h.plan(scene, screen, rev, || Some("cache"));
    measure::start_trace(std::time::Instant::now() + std::time::Duration::from_secs(30));
    assert!(plan(&mut history, &scene, 1).is_none());
    let seed = plan(&mut history, &scene, 1).unwrap();
    let mut copies = Vec::new();
    seed.copy_regions(&"output", |r, from, to| copies.push((r, *from, *to)));
    assert_eq!(copies, [(screen, "output", "cache")]);
    let still = plan(&mut history, &scene, 1).unwrap();
    copies.clear();
    still.copy_regions(&"output", |r, from, to| copies.push((r, *from, *to)));
    assert_eq!(copies, [(screen, "cache", "output")]);
    scene.quads[0] = sample(276., 147., 0xffffff);
    let repaint = plan(&mut history, &scene, 1).unwrap();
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
    assert!(plan(&mut history, &scene, 2).is_none(), "atlas changed");
    assert!(plan(&mut history, &scene, 2).unwrap().damage().is_none());
    policy.enable(false);
    assert!(plan(&mut history, &scene, 2).is_none());
    policy.enable(true);
    assert!(plan(&mut history, &scene, 2).is_none());
    assert!(history.plan(&scene, screen, 2, || None).is_none(), "out of device memory");
    assert!(plan(&mut history, &scene, 2).unwrap().damage().is_none());
    assert!(plan(&mut history, &scene, 2).unwrap().damage().is_some());
    history.clear();
    assert!(plan(&mut history, &scene, 2).is_none());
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
        let Some(damage) = dirty.finish() else { continue };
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
    assert!(tracker.diff(screen, &scene, false).is_none());
    scene.paths[0] = string(324.);
    for bar in &mut scene.quads[bars..] {
        bar.bounds.origin.y = ScaledPixels(542.);
    }
    let dirty = tracker.diff(screen, &scene, false).unwrap();
    let visible = dirty.visible(&scene);
    assert_eq!(dirty.changed.len(), 2);
    assert_eq!(visible.quads.len(), 13);
    assert_eq!(visible.paths.len(), 1);
    assert!(dirty.changed.iter().map(|r| r.area()).sum::<u64>() < screen.area() / 20);
    assert!(!tracker.diff(screen, &scene, false).unwrap().changed.is_empty());
    scene.paths.clear();
    assert!(!tracker.diff(screen, &scene, false).unwrap().changed.is_empty());
    assert!(tracker.diff(screen, &scene, false).unwrap().changed.is_empty());
}

#[test]
fn reuse_allocations_but_never_pixels_after_a_full_draw_or_resize() {
    let mut history = History::default();
    let policy = WindowPolicy::claim();
    policy.enable(true);
    let frame = Scene::default();
    let screen = Rect::screen(800, 600);
    let unexpected = || -> Option<u32> { panic!("unexpected allocation") };
    assert!(history.plan(&frame, screen, 0, unexpected).is_none());
    assert!(history.plan(&frame, screen, 0, || Some(1)).unwrap().damage().is_none());
    assert!(history.plan(&frame, screen, 0, unexpected).unwrap().damage().is_some());
    assert!(history.plan(&frame, screen, 1, unexpected).is_none());
    assert!(history.plan(&frame, screen, 1, unexpected).unwrap().damage().is_none());
    let larger = Rect::screen(1600, 1200);
    assert!(history.plan(&frame, larger, 1, unexpected).is_none());
    let seed = history.plan(&frame, larger, 1, || Some(2)).unwrap();
    seed.copy_regions(&0, |rect, from, to| assert_eq!((rect, *from, *to), (larger, 0, 2)));
    for size in [Rect::screen(0, 600), Rect::screen(8192, 4096)] {
        assert!(history.plan(&frame, size, 1, unexpected).is_none());
        assert!(history.plan(&frame, size, 1, unexpected).is_none());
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
    let stop = Instant::now() + Duration::from_secs(30);
    measure::start_trace(stop);
    assert!(auxiliary.plan(&scene, screen, 0, || Some(1)).is_none());
    assert!(measure::finish_trace().is_none());
    measure::start_trace(stop);
    assert!(history.plan(&scene, screen, 0, || Some(1)).is_none());
    let stats = measure::finish_trace().unwrap();
    assert_eq!((stats.full_frames, stats.window_pixels, stats.redrawn_pixels), (1, screen.area(), screen.area()));
    measure::start_trace(Instant::now());
    assert!(history.plan(&scene, screen, 0, || Some(1)).is_none());
    assert!(measure::finish_trace().is_none());
}

#[test]
fn large_or_fragmented_updates_use_the_full_scene() {
    let screen = Rect::screen(1280, 720);
    let mut big = Damage::new(screen);
    big.add(bounds(-20., 0., 1300., 590.));
    assert!(big.finish().is_none());
    let mut tiny = Damage::new(screen);
    for n in 0..13 {
        tiny.add(bounds(2. + 96. * n as f32, 52., 4., 25.));
    }
    assert!(tiny.finish().is_none());
    assert_eq!(screen.clip(bounds(f32::NAN, 0., 20., 20.)), Some(screen));
    assert_eq!(screen.clip(bounds(1279.9, 719.9, 20., 20.)), Some(rect(1278, 718, 2, 2)));
}
