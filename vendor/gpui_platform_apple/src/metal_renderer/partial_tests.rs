use super::*;
use gpui::{
    AtlasKey, AtlasTile, ImageId, MonochromeSprite, PlatformAtlas, PolychromeSprite, Quad,
    RenderImageParams, RenderSvgParams, point, rgb, rgba,
};
use honeyamp_damage::{WindowPolicy, measure};
use std::borrow::Cow;
use std::time::{Duration, Instant};

fn patch(x: f32, y: f32) -> Bounds<ScaledPixels> {
    Bounds::new(
        point(ScaledPixels(x), ScaledPixels(y)),
        size(ScaledPixels(24.), ScaledPixels(24.)),
    )
}

fn scene(x: Option<f32>, mask: AtlasTile, image: AtlasTile) -> Scene {
    let mut scene = Scene::default();
    let content_mask = ContentMask {
        bounds: Bounds::new(
            Default::default(),
            size(ScaledPixels(320.), ScaledPixels(180.)),
        ),
    };
    scene.insert_primitive(Quad {
        bounds: patch(150., 80.),
        content_mask,
        background: rgb(0xff3366).into(),
        ..Quad::default()
    });
    if let Some(x) = x {
        for y in [12., 135.] {
            scene.insert_primitive(Quad {
                bounds: patch(x, y),
                content_mask,
                background: rgba(0xff443388).into(),
                ..Quad::default()
            });
            scene.insert_primitive(PolychromeSprite {
                order: 0,
                pad: 0,
                tile: image,
                grayscale: false.into(),
                opacity: 0.6,
                bounds: patch(x + 6., y),
                content_mask,
                corner_radii: Default::default(),
            });
            scene.insert_primitive(MonochromeSprite {
                order: 0,
                animation: Default::default(),
                tile: mask,
                bounds: patch(x + 12., y),
                content_mask,
                color: rgb(0xaaff22).into(),
                transformation: Default::default(),
            });
        }
    }
    scene.finish();
    scene
}

#[test]
fn moving_sprites_redraws_the_old_and_new_positions_but_leaves_the_center_alone() {
    use gpui::{AtlasTextureKind, TileId};
    use honeyamp_damage::{AtlasChanges, Damage, History, Rect};

    let tile = |kind| AtlasTile {
        texture_id: AtlasTextureId { kind, index: 0 },
        tile_id: TileId(1),
        padding: 0,
        bounds: Bounds::new(Default::default(), size(DevicePixels(8), DevicePixels(8))),
    };
    let frame = |x| {
        scene(
            x,
            tile(AtlasTextureKind::Monochrome),
            tile(AtlasTextureKind::Polychrome),
        )
    };
    let mut history = History::default();
    WindowPolicy::claim().enable(true);
    let mut plan = |scene: &Scene| {
        history.plan(
            scene,
            Rect::screen(320, 180),
            &AtlasChanges::default(),
            || Some(()),
        )
    };
    let start = frame(Some(18.));
    assert!(plan(&start).is_none());
    assert!(plan(&start).unwrap().damage().is_none());
    assert!(plan(&start).unwrap().damage().unwrap().changed.is_empty());
    let moved = frame(Some(240.));
    let repaint = plan(&moved).unwrap();
    let damage = repaint.damage().unwrap();
    let covers = |x, y| {
        damage
            .changed
            .iter()
            .any(|r| (r.x..r.x + r.width()).contains(&x) && (r.y..r.y + r.height()).contains(&y))
    };
    for y in [12, 158] {
        assert!(covers(18, y) && covers(53, y) && covers(240, y) && covers(275, y));
    }
    assert!(!covers(160, 88));
    Damage::with_visible(&moved, Some(damage), |visible| {
        assert_eq!(visible.quads.len(), 2);
        assert_eq!(visible.monochrome_sprites.len(), 2);
        assert_eq!(visible.polychrome_sprites.len(), 2);
    });
    let removed = frame(None);
    let repaint = plan(&removed).unwrap();
    assert!(!repaint.damage().unwrap().changed.is_empty());
    Damage::with_visible(&removed, repaint.damage(), |visible| {
        assert!(visible.quads.is_empty());
    });
}

fn read_drawable(
    renderer: &mut MetalRenderer,
    scene: &Scene,
    viewport: Size<DevicePixels>,
) -> Result<RgbaImage> {
    // Use a fresh output each time. Only the renderer's private texture survives.
    let descriptor = MTLTextureDescriptor::new();
    // SAFETY: The test uses a fixed positive viewport.
    unsafe {
        descriptor.setWidth(viewport.width.into());
        descriptor.setHeight(viewport.height.into());
    }
    descriptor.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    descriptor.setUsage(MTLTextureUsage::RenderTarget);
    let shared = cfg!(target_os = "ios") || renderer.is_apple_gpu;
    descriptor.setStorageMode(if shared {
        MTLStorageMode::Shared
    } else {
        MTLStorageMode::Managed
    });
    let target = renderer
        .device
        .newTextureWithDescriptor(&descriptor)
        .context("allocating test drawable")?;
    let commands = renderer.render_drawable(scene, &target, viewport)?;
    if !shared {
        let blit = commands
            .blitCommandEncoder()
            .context("synchronizing test drawable")?;
        blit.synchronizeResource(ProtocolObject::from_ref(&*target));
        blit.endEncoding();
    }
    finish_readback(&commands)?;
    read_texture_to_image(&target)
}

#[test]
fn partial_frames_match_full_frames_after_moving_and_removing_sprites() -> Result<()> {
    let Some(device) = MTLCreateSystemDefaultDevice() else {
        eprintln!("Skipping Metal pixel comparisons because no Metal device is available");
        return Ok(());
    };
    eprintln!("Checking Metal frames on {}", device.name());
    let mut renderer = MetalRenderer::new_internal(device, None, true, Default::default())?;
    let viewport = size(DevicePixels(320), DevicePixels(180));
    let clear = renderer
        .render_scene_to_image(&Scene::default(), viewport)
        .context("clearing an empty Metal target")?;
    assert_eq!(clear.get_pixel(6, 6)[3], 255);
    WindowPolicy::claim().enable(true);
    let tile_size = size(DevicePixels(8), DevicePixels(8));
    let mask_key = AtlasKey::Svg(RenderSvgParams {
        path: "mask".into(),
        size: tile_size,
    });
    let image_key = AtlasKey::Image(RenderImageParams {
        image_id: ImageId(1),
        frame_index: 0,
    });
    let atlas = renderer.sprite_atlas();
    let mask = atlas
        .get_or_insert_with(mask_key, &mut || {
            Ok(Some((tile_size, Cow::Owned(vec![148; 64]))))
        })?
        .context("uploading a mask")?;
    let image = atlas
        .get_or_insert_with(image_key, &mut || {
            Ok(Some((tile_size, Cow::Owned([34, 86, 185, 255].repeat(64)))))
        })?
        .context("uploading an image")?;

    for transparent in [false, true] {
        renderer.update_transparency(transparent);
        measure::start_trace(Instant::now() + Duration::from_secs(30));
        for (index, x) in [
            Some(18.),
            Some(18.),
            Some(18.),
            Some(240.),
            Some(240.),
            None,
            None,
        ]
        .into_iter()
        .enumerate()
        {
            let frame = scene(x, mask, image);
            let expected = renderer
                .render_scene_to_image(&frame, viewport)
                .with_context(|| {
                    format!("full frame {index}, x={x:?}, transparent={transparent}")
                })?;
            let actual =
                objc2::rc::autoreleasepool(|_| read_drawable(&mut renderer, &frame, viewport))
                    .with_context(|| {
                        format!("window frame {index}, x={x:?}, transparent={transparent}")
                    })?;
            assert_eq!(actual.get_pixel(6, 6)[3], if transparent { 0 } else { 255 });
            assert_ne!(actual.get_pixel(160, 88), actual.get_pixel(6, 6));
            assert!(
                actual == expected,
                "different pixels for x={x:?}, transparent={transparent}"
            );
        }
        let trace = measure::finish_trace().unwrap();
        assert!(trace.copied_frames > 0);
        assert!(trace.partial_frames >= 2);
        assert!(trace.plans.iter().any(|plan| plan.regions > 1));
    }
    compare_pulses(&mut renderer, mask, image, None)?;
    let next = renderer
        .sprite_atlas()
        .get_or_insert_with(
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(2),
                frame_index: 0,
            }),
            &mut || {
                Ok(Some((
                    tile_size,
                    Cow::Owned([201, 140, 50, 255].repeat(64)),
                )))
            },
        )?
        .context("uploading a second image")?;
    compare_pulses(&mut renderer, mask, image, Some(next))
}

fn button(frame: u8, mask: AtlasTile, image: AtlasTile, banner: Option<AtlasTile>) -> Scene {
    let area = |x, y, side| {
        Bounds::new(
            point(ScaledPixels(x), ScaledPixels(y)),
            size(ScaledPixels(side), ScaledPixels(side)),
        )
    };
    let content_mask = ContentMask {
        bounds: area(0., 0., 480.),
    };
    let mut scene = Scene::default();
    scene.insert_primitive(Quad {
        bounds: area(172., 138., 110.),
        content_mask,
        background: rgb(if frame < 7 { 0x213458 } else { 0x4c6317 }).into(),
        ..Quad::default()
    });
    scene.insert_primitive(PolychromeSprite {
        order: 0,
        pad: 0,
        tile: image,
        grayscale: false.into(),
        opacity: 0.6,
        bounds: area(200., 140., 100.),
        content_mask,
        corner_radii: Default::default(),
    });
    // The light can shrink within its saved pixels, then grow again.
    let radius = if (5..9).contains(&frame) { 76. } else { 88. };
    scene.insert_primitive(gpui::Shadow {
        order: 0,
        blur_radius: ScaledPixels(18.),
        bounds: area(240. - radius, 200. - radius, 2. * radius),
        corner_radii: Default::default(),
        content_mask,
        color: rgba(0xff365500 | (64 + 12 * u32::from(frame))).into(),
        shape_bounds: area(208., 168., 64.),
        shape_corner_radii: gpui::Corners::all(ScaledPixels(32.)),
        inset: false.into(),
        pad: 0,
    });
    scene.insert_primitive(Quad {
        bounds: area(220., 180., 40.),
        content_mask,
        background: rgb(0x33cc99).into(),
        ..Quad::default()
    });
    scene.insert_primitive(MonochromeSprite {
        order: 0,
        animation: Default::default(),
        tile: mask,
        bounds: patch(228., 188.),
        content_mask,
        color: rgb(0xeaeaff).into(),
        transformation: Default::default(),
    });
    // A second scissor still needs its usual full range of draws.
    scene.insert_primitive(Quad {
        bounds: patch(430., 340.),
        content_mask,
        background: rgb(0x880000 | u32::from(frame)).into(),
        ..Quad::default()
    });
    if let Some(next) = banner {
        let bounds = Bounds::new(
            point(ScaledPixels(510.5), ScaledPixels(90.5)),
            size(ScaledPixels(530.), ScaledPixels(144.)),
        );
        let content_mask = ContentMask { bounds };
        // At a different frame from the button's background change, replace the
        // bottom image. The banner must refresh without invalidating the button.
        for (tile, opacity) in [
            (if frame < 5 { image } else { next }, 1.),
            (
                if frame < 5 { next } else { image },
                0.1 + f32::from(frame) * 0.07,
            ),
        ] {
            scene.insert_primitive(PolychromeSprite {
                order: 0,
                pad: 0,
                tile,
                grayscale: false.into(),
                opacity,
                bounds,
                content_mask,
                corner_radii: gpui::Corners::all(ScaledPixels(14.)),
            });
        }
    }
    scene.finish();
    scene
}

fn compare_pulses(
    renderer: &mut MetalRenderer,
    mask: AtlasTile,
    image: AtlasTile,
    banner: Option<AtlasTile>,
) -> Result<()> {
    let viewport = size(
        DevicePixels(if banner.is_some() { 1100 } else { 800 }),
        DevicePixels(480),
    );
    for transparent in [false, true] {
        renderer.update_transparency(transparent);
        renderer.history.patch_counts = [0; 2];
        for index in 0..12 {
            let frame = button(index, mask, image, banner);
            let expected = renderer.render_scene_to_image(&frame, viewport)?;
            let actual = objc2::rc::autoreleasepool(|_| read_drawable(renderer, &frame, viewport))?;
            assert!(
                actual == expected,
                "different pixels for pulse {index}, transparent={transparent}"
            );
        }
        let [saved, reused] = renderer.history.patch_counts;
        assert!(saved >= 2 && reused >= 3, "saved {saved}, reused {reused}");
        if banner.is_some() {
            assert!(
                saved >= 4 && saved + reused > 12,
                "expected simultaneous patches, saved {saved}, reused {reused}"
            );
        }
    }
    Ok(())
}
