//! Open Sound on the player's display. Window geometry uses desktop points,
//! independent of the monitor's pixel density.
use gpui::{App, Bounds, Pixels, Size, WindowBounds, WindowOptions, px, size};

use super::{Sound, app};

fn sizes(screen: Size<Pixels>, previous: Option<Size<Pixels>>, scale: f32) -> (Size<Pixels>, Size<Pixels>) {
    let minimum = size(px(680.).min(screen.width), px(600.).min(screen.height));
    let preferred = previous.unwrap_or_else(|| {
        size(
            (screen.width * 0.72).clamp(px(960. * scale), px(1160. * scale)),
            (screen.height * 0.80).clamp(px(700. * scale), px(864. * scale)),
        )
    });
    let edge = |available: Pixels, requested: Pixels, min: Pixels| {
        let inset = if previous.is_some() { px(0.) } else { px(32.) };
        requested.min(available - inset).max(min).round()
    };
    (
        size(edge(screen.width, preferred.width, minimum.width), edge(screen.height, preferred.height, minimum.height)),
        minimum,
    )
}

pub(super) fn place(options: &mut WindowOptions, cx: &mut App) {
    let display = app::main_window(cx)
        .and_then(|main| main.update(cx, |_, window, cx| window.display(cx)).ok().flatten())
        .or_else(|| cx.primary_display());
    let screen = display.as_ref().map_or(size(px(1280.), px(800.)), |d| d.visible_bounds().size);
    let (preferred, min) = sizes(screen, cx.global::<Sound>().window_size, honeyamp_ui::ui_scale());
    options.display_id = display.map(|d| d.id());
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(options.display_id, preferred, cx)));
    options.window_min_size = Some(min);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_size_leaves_room_and_respects_the_last_resize() {
        let monitor = size(px(2000.), px(1096.));
        let compact = size(px(1120.), px(720.));
        assert_eq!(sizes(monitor, None, 1.).0, size(px(1160.), px(864.)));
        assert_eq!(sizes(compact, None, 1.).0, size(px(960.), px(688.)));
        assert_eq!(sizes(monitor, Some(compact), 1.5).0, compact);
        assert_eq!(sizes(compact, Some(monitor), 1.).0, compact);
        assert_eq!(sizes(monitor, None, 1.5).0, size(px(1440.), px(1050.)));
        let tiny = size(px(600.), px(560.));
        assert_eq!(sizes(tiny, None, 1.5), (tiny, tiny));
    }
}
