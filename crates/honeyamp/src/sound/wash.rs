//! The Sound window's two accent gradients share one small texture once the colour settles.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{
    App, Bounds, Corners, Pixels, RenderImage, Rgba, Size, Window, canvas, fill, linear_color_stop, linear_gradient,
    prelude::*, px, rgb,
};
use honeyamp_ui::{
    backdrop::ground_bounds,
    images::{ImageStore, render_image},
    theme::radius,
    tint::{gradient_position, mix},
};

pub(super) const BASE: u32 = 0x19191d;
const LIGHTS: [(f32, f32, f32); 2] = [(150., 0.092, 0.44), (325., 0.037, 0.33)];
// One spare texel on either side keeps linear filtering within this tile.
const SIDE: u32 = 98;

#[derive(Default)]
pub(super) struct Wash(Rc<RefCell<Option<Tile>>>);

struct Tile {
    accent: Rgba,
    size: Size<Pixels>,
    image: Arc<RenderImage>,
}

fn rasterize(accent: Rgba, size: Size<Pixels>) -> Option<Arc<RenderImage>> {
    let (w, h) = (f32::from(size.width), f32::from(size.height));
    let lamps = LIGHTS.map(|(angle, alpha, end)| (gradient_position(angle, w, h), alpha, end));
    let mut rgba = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    let at = |i: u32| (i as f32 - 0.5) / (SIDE - 2) as f32 - 0.5;
    for row in 0..SIDE {
        for col in 0..SIDE {
            let mut color = rgb(BASE);
            for (position, alpha, end) in &lamps {
                let t = position(w * at(col), h * at(row));
                color = mix(color, accent, alpha * (1. - t / end).max(0.));
            }
            rgba.extend([color.r, color.g, color.b, 1.].map(|v| (v * 255.).round() as u8));
        }
    }
    render_image(SIDE, SIDE, rgba)
}

impl Wash {
    fn paint(cache: &mut Option<Tile>, bounds: Bounds<Pixels>, accent: Rgba, window: &mut Window, cx: &App) -> bool {
        if cache.as_ref().is_none_or(|tile| tile.size != bounds.size || tile.accent != accent) {
            let Some(image) = rasterize(accent, bounds.size) else {
                return false;
            };
            ImageStore::track(cx, &image);
            *cache = Some(Tile { accent, size: bounds.size, image });
        }
        let whole = ground_bounds(bounds.size, (SIDE, SIDE)) + bounds.origin;
        let corners = Corners::all(px(radius::CARD - 1.));
        window.paint_image(bounds, whole, corners, cache.as_ref().unwrap().image.clone(), 0, false).is_ok()
    }

    pub(super) fn element(&self, accent: Rgba, settled: bool) -> impl IntoElement + use<> {
        let saved = self.0.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                if settled && Self::paint(&mut saved.borrow_mut(), bounds, accent, window, cx) {
                    return;
                }
                // Keep both translucent layers while the window or the tint is fading.
                for (angle, alpha, stop) in LIGHTS {
                    let light = linear_gradient(
                        angle,
                        linear_color_stop(Rgba { a: alpha, ..accent }, 0.),
                        linear_color_stop(Rgba { a: 0., ..accent }, stop),
                    );
                    window.paint_quad(fill(bounds, light).corner_radii(px(radius::CARD - 1.)));
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

#[test]
fn the_two_corners_follow_the_accent_and_the_centre_keeps_the_base() {
    let size = gpui::size(px(960.), px(670.));
    let r = rasterize(rgb(0xff0000), size).unwrap();
    let b = rasterize(rgb(0x0000ff), size).unwrap();
    let bytes = |image: &RenderImage, x: usize, y: usize| {
        let i = 4 * (y * SIDE as usize + x);
        let buf = image.as_bytes(0).unwrap();
        [buf[i + 2], buf[i + 1], buf[i], buf[i + 3]]
    };
    for p in [1, SIDE as usize - 2] {
        assert!(bytes(&r, p, p)[0] > bytes(&b, p, p)[0]);
        assert!(bytes(&b, p, p)[2] > bytes(&r, p, p)[2]);
    }
    assert_eq!(bytes(&r, 49, 49), [25, 25, 29, 255]);
}
