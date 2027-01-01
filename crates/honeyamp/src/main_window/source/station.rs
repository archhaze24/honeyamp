use super::*;
use honeyamp_ui::{
    images::{self, ImageStore},
    power, spectrum,
    theme::Theme,
    tint::{CoverColors, Rgb},
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    f32::consts::TAU,
    rc::Rc,
    sync::Arc,
};

const DEFAULT: CoverColors = CoverColors { primary: Rgb::hex(0x8754ff), secondary: Rgb::hex(0xec237c) };

fn colors(cover: CoverColors) -> CoverColors {
    // Lift dark inks into the light without inventing a second hue. Paper and
    // charcoal on monochrome sleeves become two different shades of silver.
    let lift = |ink: Rgb| {
        let (hue, saturation, lightness) = ink.hsl();
        // A muted cover still has a hue. Only fade to silver near neutral,
        // where a few levels of channel noise can change the hue completely.
        let strength = ((ink.chroma() - 0.02) / 0.06).clamp(0., 1.);
        let vivid = (0.58 + 0.42 * saturation) * strength;
        let silver = 0.32 + lightness * 0.5;
        let lit = 0.49 + lightness * 0.18;
        Rgb::from_hsl(hue, vivid, silver + strength * (lit - silver))
    };
    CoverColors { primary: lift(cover.primary), secondary: lift(cover.secondary) }
}

pub(in crate::main_window) fn thumbnail() -> Option<Arc<RenderImage>> {
    // Crop the bright part of the ribbon to a square for the queue.
    crop(&field(DEFAULT, 0))
}

fn crop(pixels: &[u8]) -> Option<Arc<RenderImage>> {
    let crop =
        pixels.as_chunks::<{ WIDTH * 4 }>().0.iter().flat_map(|row| row[144 * 4..(144 + ROWS) * 4].iter().copied());
    images::render_image(ROWS as u32, ROWS as u32, crop.collect())
}

// Eight fields per palette, 500 KiB of RGBA plus 112.5 KiB of square crops. The
// compositor interpolates adjacent fields without uploading pixels per frame.
const FRAMES: usize = 8;
const WIDTH: usize = 256;
const ROWS: usize = 60;

struct Aurora {
    colors: CoverColors,
    frames: [Option<Arc<RenderImage>>; FRAMES],
    thumbnails: [Option<Arc<RenderImage>>; FRAMES],
}

struct Transition {
    from: Option<Aurora>,
    to: Aurora,
    fade: Tween,
}

#[derive(Default)]
pub(super) struct Light {
    playing: Cell<bool>,
    tick: OnceCell<Entity<()>>,
    poster: OnceCell<Option<Arc<RenderImage>>>,
    textures: RefCell<Option<Transition>>,
    time: Cell<Option<honeyamp_ui::motion::Time>>,
    phase: Cell<f32>,
    intensity: Cell<Option<f32>>,
}

// Geometry depends only on the animation phase. Keep it separate from the
// cover colours so a change of track only has to recolour the ribbon.
#[derive(Clone, Copy, Default)]
struct LightSample {
    ribbon: f32,
    tint: f32,
    shine: f32,
}

static FADES: std::sync::LazyLock<[f32; WIDTH]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|column| {
        let x = column as f32 / WIDTH as f32;
        (x * x * (3. - 2. * x)).sqrt()
    })
});

fn shape(phase: f32) -> Vec<LightSample> {
    let mut samples = vec![LightSample::default(); WIDTH * ROWS];
    for column in 0..WIDTH {
        let x = column as f32 / WIDTH as f32;
        let fade = FADES[column];
        let crest = 0.53 + 0.28 * (x * 6.7 + 0.78 * phase.sin() - 2.3).sin() + 0.14 * (x * 10. - phase).cos();
        let veil = 0.48 + 0.42 * (x * 5.2 + 0.94 * phase.cos() + 1.1).cos();
        let width = 0.11 + 0.08 * (1. + (x * 9. + phase).cos());
        let sheen = (0.5 + 0.5 * (x * 11. - phase).cos()) * fade;
        for row in 0..ROWS {
            let y = row as f32 / ROWS as f32;
            let d = y - crest;
            let soft = |z: f32| (-z * z).exp();
            let ribbon = soft(d / if d < 0. { width } else { width * 2.4 });
            let tint = soft((y - veil) / 0.44);
            let shine = soft(d / (0.045 + width * 0.16)) * sheen;
            samples[row * WIDTH + column] = LightSample { ribbon, tint, shine: shine * 78. };
        }
    }
    samples
}

fn field(colors: CoverColors, frame: usize) -> Vec<u8> {
    // The poster needs just one shape. All eight together take 1.41 MiB.
    static SHAPES: [std::sync::OnceLock<Vec<LightSample>>; FRAMES] = [const { std::sync::OnceLock::new() }; FRAMES];
    let samples = SHAPES[frame].get_or_init(|| shape(TAU * frame as f32 / FRAMES as f32));
    let CoverColors { primary: hot, secondary: cool } = colors;
    let base = if colors == DEFAULT { [15., 9., 33.] } else { [12., 13., 16.] };
    let mut pixels = Vec::with_capacity(WIDTH * ROWS * 4);
    let fades = &*FADES;
    for (i, sample) in samples.iter().enumerate() {
        let hot_weight = 0.09 + 0.85 * sample.ribbon;
        let cool_weight = 0.98 - 0.72 * sample.ribbon;
        let channel = |base: f32, a: u8, b: u8| {
            let v = f32::from(a) * hot_weight + f32::from(b) * sample.tint * cool_weight;
            (base + fades[i % WIDTH] * v + sample.shine) as u8
        };
        pixels.extend_from_slice(&[
            channel(base[0], hot.r, cool.r),
            channel(base[1], hot.g, cool.g),
            channel(base[2], hot.b, cool.b),
            255,
        ]);
    }
    pixels
}

// Linear filtering at the card edge can sample an adjacent image in the atlas.
// Repeat the outer texel on each side and draw only the original field.
fn padded(pixels: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((WIDTH + 2) * (ROWS + 2) * 4);
    let (rows, _) = pixels.as_chunks::<{ WIDTH * 4 }>();
    for y in 0..ROWS + 2 {
        let row = &rows[y.saturating_sub(1).min(ROWS - 1)];
        rgba.extend_from_slice(&row[..4]);
        rgba.extend_from_slice(row);
        rgba.extend_from_slice(&row[row.len() - 4..]);
    }
    rgba
}

fn texture_bounds(card: Bounds<Pixels>) -> Bounds<Pixels> {
    let x = card.size.width / WIDTH as f32;
    let y = card.size.height / ROWS as f32;
    card.extend(gpui::Edges { left: x, right: x, top: y, bottom: y })
}

fn texture(pixels: &[u8], cx: &App) -> Option<Arc<RenderImage>> {
    let image = images::render_image((WIDTH + 2) as u32, (ROWS + 2) as u32, padded(pixels))?;
    ImageStore::track(cx, &image);
    Some(image)
}

impl Aurora {
    fn new(colors: CoverColors) -> Self {
        Self { colors, frames: Default::default(), thumbnails: Default::default() }
    }

    // Only the two neighbours of the current phase are visible. A paused
    // station never needs the rest, even when its cover changes.
    fn frame(&mut self, index: usize, round: bool, cx: &App) -> Option<&Arc<RenderImage>> {
        if self.frames[index].is_none() {
            let pixels = field(self.colors, index);
            let image = crop(&pixels)?;
            ImageStore::track(cx, &image);
            self.thumbnails[index] = Some(image);
            self.frames[index] = texture(&pixels, cx);
        }
        if round { self.thumbnails[index].as_ref() } else { self.frames[index].as_ref() }
    }
}

// For two opaque frames drawn in order, the upper frame also covers part
// of the lower one. Compensate so their total opacity is exactly the fade.
fn weights(fraction: f32, fade: f32) -> [f32; 2] {
    let upper = fraction * fade;
    [if fade == 1. { 1. } else { (fade - upper) / (1. - upper) }, upper]
}

impl Light {
    fn advance(&self, dt: f32, bass: f32, mid: f32, high: f32) {
        let phase = self.phase.get() + dt * (0.44 + 1.45 * bass + 0.6 * mid);
        self.phase.set(phase % FRAMES as f32);
        let target = (0.76 + 0.19 * bass + 0.08 * high).min(1.);
        let intensity = self.intensity.get().unwrap_or(0.87);
        self.intensity.set(Some(intensity + (target - intensity) * (1. - (-dt * 18.).exp())));
    }

    // The card and its queue thumbnail share the same clock. A beat changes
    // their pixels, but never changes the rows or their input targets.
    fn draw(self: &Rc<Self>, active: Option<bool>, round: bool, window: &Window, cx: &mut App) -> Div {
        let signal = (active == Some(true) && window.animation_paint_enabled())
            .then(|| self.tick.get_or_init(|| cx.new(|_| ())).clone());
        let light = self.clone();
        let canvas = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let paint = move |window: &mut Window, cx: &mut App| {
                    light.paint(active, round, bounds, window, cx);
                };
                if let Some(tick) = signal {
                    window.paint_animation_for(Some(&tick), cx, paint.clone(), paint);
                } else {
                    paint(window, cx);
                }
            },
        );
        div().absolute().inset_0().child(canvas.size_full())
    }

    fn paint(&self, active: Option<bool>, round: bool, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) {
        let radius = if round { bounds.size.width.min(bounds.size.height) * 0.5 } else { px(INNER_RADIUS) };
        let image_bounds = if round { bounds } else { texture_bounds(bounds) };
        let draw = |window: &mut Window, image: &Arc<RenderImage>, opacity: f32| {
            window.with_element_opacity(Some(opacity), |window| {
                let _ = window.paint_image(bounds, image_bounds, Corners::all(radius), image.clone(), 0, false);
            });
        };
        let dim = |window: &mut Window, intensity: f32| {
            window.paint_quad(fill(bounds, Rgb::hex(0x100b21).alpha(1. - intensity)).corner_radii(radius));
        };
        let Some(playing) = active else {
            if let Some(poster) = self.poster.get_or_init(|| texture(&field(DEFAULT, 0), cx)) {
                draw(window, poster, 1.);
            }
            dim(window, 0.87);
            return;
        };
        let clock = Clock::global(cx);
        let now = clock.now();
        let target = Theme::global(cx).tint().map(colors).unwrap_or(DEFAULT);
        let mut textures = self.textures.borrow_mut();
        let light =
            textures.get_or_insert_with(|| Transition { from: None, to: Aurora::new(DEFAULT), fade: Tween::fixed(1.) });
        if target != light.to.colors {
            let previous = std::mem::replace(&mut light.to, Aurora::new(target));
            light.from = Some(match &light.from {
                Some(from) if !light.fade.done(now) => {
                    Aurora::new(from.colors.lerp(previous.colors, light.fade.value(now)))
                }
                _ => previous,
            });
            light.fade = clock.tween_at(now, 0., 1., Motion::TINT);
        }
        let moving = playing && !clock.reduce_motion() && !power::still(cx);
        if moving {
            let dt = self.time.replace(Some(now)).map_or(0., |last| now.since(last).min(0.08));
            let levels = spectrum::levels(window, cx, "station glow", power::Pace::Visual);
            let bass = super::super::about::beat(&levels);
            let [_, mid, high] = spectrum::group::<3>(&levels.bands);
            self.advance(dt, bass, mid, high);
            honeyamp_ui::debug::animate_at(window, cx, "station light", power::Pace::Visual);
        } else {
            self.time.set(None);
            light.fade = Tween::fixed(1.);
        }
        let phase = self.phase.get();
        let intensity = self.intensity.get().unwrap_or(0.87);
        let fade = light.fade.value(now);
        if !light.fade.done(now) {
            honeyamp_ui::debug::animate(window, cx, "station colors");
        } else {
            light.from = None;
        }
        let layers = light.from.iter_mut().map(|old| (old, 1.)).chain([(&mut light.to, fade)]);
        for (field, amount) in layers {
            for (offset, opacity) in weights(phase.fract(), amount).into_iter().enumerate() {
                if opacity > 0.
                    && let Some(image) = field.frame((phase as usize + offset) % FRAMES, round, cx)
                {
                    draw(window, image, opacity);
                }
            }
        }
        dim(window, intensity);
    }
}

pub(super) const HEIGHT: f32 = 144.;
pub(super) const RADIUS: f32 = 12.;
// Absolute children start inside the one pixel border.
const INNER_RADIUS: f32 = RADIUS - 1.;
const BLUR: f32 = 22.;

// Keep the shadow in one piece behind the ribbon. GPUI extends the blur
// three radii beyond its source, so shorten the source near the scroll edge.
fn glow_bounds(mut bounds: Bounds<Pixels>, viewport_top: Pixels) -> Option<Bounds<Pixels>> {
    let bottom = bounds.bottom();
    bounds.origin.y = bounds.top().max(viewport_top + px(3. * BLUR));
    bounds.size.height = bottom - bounds.top();
    (bounds.size.height > px(0.)).then_some(bounds)
}

struct Thumbnail(Rc<Light>);

fn station_state(cx: &mut App) -> Option<Arc<honeyamp_core::player::PlayerState>> {
    let state = player::with(cx, |p, _| p.snapshot())?.state;
    let remote = state.now_playing.as_ref()?.remote.as_ref()?;
    api::current_stream(remote, cx).then_some(state)
}

impl Render for Thumbnail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if station_state(cx).is_none() {
            return div().absolute();
        }
        self.0.draw(Some(self.0.playing.get()), true, window, cx)
    }
}

impl Browser {
    pub(in crate::main_window) fn station_view(&self, cx: &mut App) -> AnyView {
        cx.new(|_| Thumbnail(self.station_light.clone())).into()
    }

    pub(super) fn station_status(&self, id: &str, cx: &mut App) -> Option<(bool, String)> {
        let (provider, digest) = self.selected.as_ref()?;
        let state = station_state(cx)?;
        let now = state.now_playing.as_ref()?;
        let remote = now.remote.as_ref()?;
        if remote.provider != *provider || remote.digest != *digest || remote.station_id.as_deref() != Some(id) {
            return None;
        }
        Some((state.playback == honeyamp_core::player::Playback::Playing, format!("{} · {}", now.artist, now.title)))
    }
}

impl MainWindow {
    pub(in crate::main_window) fn refresh_station(&mut self, playing: Option<bool>, cx: &mut Context<Self>) {
        if let Some(playing) = playing {
            if self.source.station_light.playing.replace(playing) == playing {
                return;
            }
            self.queue.update(cx, |_, cx| cx.notify());
        }
        if self.source.active
            && self.source.current.as_ref().is_some_and(|loc| loc.page.items.iter().any(|i| i.kind == Kind::Station))
        {
            self.center.update(cx, |_, cx| cx.notify());
        }
    }
}

pub(super) fn card(
    owner: &Entity<MainWindow>,
    source: &Browser,
    (item, index): (&Item, usize),
    (height, accent): (f32, Option<Rgba>),
    frame: &Frame,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> Div {
    let p = frame.palette;
    let selected = honeyamp_ui::keyboard_cursor::visible(window, cx)
        && source.current.as_ref().is_some_and(|loc| loc.cursor == index && loc.native.navigation.is_none());
    let focus = honeyamp_ui::controls::focus_fade(("station-focus", index), selected, window, cx);
    let status = source.station_status(&item.id, cx);
    let playing = status.as_ref().is_some_and(|(playing, _)| *playing);
    let active = status.as_ref().map(|(playing, _)| *playing);
    let loading = source.loading.indicator((AlbumKey(index as u64), None), frame.now, window, cx);
    let label = if let Some((_, track)) = status {
        track
    } else {
        item.subtitle.clone().unwrap_or_else(|| tr("ui-play").into())
    };
    let pick = owner.clone();
    let menu = owner.clone();
    let (card, hover) = honeyamp_ui::controls::hover_surface(("station", index), window, cx, |_, _, _| {});
    let toggle = window.use_keyed_state(("station-toggle", index), cx, |_, _| Tween::fixed(u8::from(playing) as f32));
    let pause = toggle.update(cx, |fade, cx| {
        let target = u8::from(playing) as f32;
        if fade.target() != target {
            *fade = Clock::global(cx).tween_at(frame.now, fade.value(frame.now), target, Motion::FADE);
        }
        if !fade.done(frame.now) {
            honeyamp_ui::debug::animate(window, cx, "station toggle");
        }
        fade.value(frame.now)
    });
    let card = card
        .bg(rgb(0x100b21))
        .cursor_pointer()
        .relative()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap_4()
        .w_full()
        .h(px(height))
        .px_6()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(p.white(0.08 + 0.34 * focus))
        .child(source.station_light.draw(active, false, window, cx))
        .child(div().absolute().inset_0().rounded(px(INNER_RADIUS)).bg(linear_gradient(
            90.,
            linear_color_stop(rgba(0x0b0718ed), 0.),
            linear_color_stop(rgba(0x10072200), 0.68),
        )))
        .child(
            div()
                .size(px(44.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(Rgba { a: 0.9 + hover * 0.1, ..accent.unwrap_or(p.white(1.)) })
                .relative()
                .child(
                    div()
                        .opacity(loading.map_or(1., |i| 1. - i.alpha))
                        .relative()
                        .size(px(21.))
                        .child(div().absolute().inset_0().opacity(1. - pause).child(icon(
                            Icon::Play,
                            21.,
                            rgb(0x170e2a),
                        )))
                        .child(div().absolute().inset_0().opacity(pause).child(icon(Icon::Pause, 21., rgb(0x170e2a)))),
                )
                .children(loading.map(|i| i.ring(22., rgb(0x170e2a)).absolute().left(px(11.)).top(px(11.)))),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_color(rgb(0xffffff))
                .child(
                    div()
                        .truncate()
                        .font_family(frame.display_font.clone())
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(34.))
                        .line_height(px(40.))
                        .mb_1()
                        .child(item.title.clone()),
                )
                .child(div().truncate().text_color(rgba(0xffffffeb)).child(label)),
        )
        .on_mouse_down(MouseButton::Right, move |event, w, cx| {
            menu.update(cx, |m, cx| m.source_menu(index, event.position, w, cx))
        })
        .on_click(move |_, w, cx| pick.update(cx, |m, cx| m.source_pick(index, w, cx)));
    let glow = focus > 0. && source.current.as_ref().is_some_and(|loc| !loc.page.sections.is_empty());
    div()
        .relative()
        .when(glow, |row| {
            let shadow = honeyamp_ui::theme::glow(p.white(0.3 * focus), BLUR, 0.);
            row.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if let Some(bounds) = glow_bounds(bounds, window.content_mask().bounds.top()) {
                            window.paint_drop_shadows(bounds, Corners::all(px(RADIUS)), &shadow);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
        })
        .child(card)
}

#[cfg(test)]
mod tests {
    use super::{CoverColors, Light, Rgb, colors, field, weights};

    #[test]
    fn station_glow_fits_the_viewport_and_keeps_its_bottom_when_scrolling() {
        use gpui::{Bounds, point, px, size};
        let card = Bounds::new(point(px(10.), px(100.)), size(px(600.), px(super::HEIGHT)));
        assert_eq!(super::glow_bounds(card, px(0.)), Some(card));
        for top in [100., 111.5, 143.25] {
            let glow = super::glow_bounds(card, px(top)).unwrap();
            assert_eq!(glow.top() - px(3. * super::BLUR), px(top));
            assert_eq!(glow.bottom(), card.bottom());
        }
        assert!(super::glow_bounds(card, card.bottom()).is_none());
    }

    #[test]
    fn station_fills_every_edge_of_the_texture_with_its_own_pixels() {
        use super::{ROWS, WIDTH};
        for phase in 0..super::FRAMES {
            let pixels = field(super::DEFAULT, phase);
            let image = super::padded(&pixels);
            assert_eq!(image.len(), (WIDTH + 2) * (ROWS + 2) * 4);
            for (i, pixel) in image.as_chunks::<4>().0.iter().enumerate() {
                let x = (i % (WIDTH + 2)).clamp(1, WIDTH) - 1;
                let y = (i / (WIDTH + 2)).clamp(1, ROWS) - 1;
                let offset = (y * WIDTH + x) * 4;
                assert_eq!(pixel, &pixels[offset..offset + 4]);
            }
        }
    }

    #[test]
    fn station_clips_the_padding_without_moving_the_ribbon() {
        use gpui::{Bounds, point, px, size};
        for (width, height) in [(240., 106.), (786.5, 142.), (1921.25, 203.), (4096., 284.)] {
            let card = Bounds::new(point(px(308.75), px(45.25)), size(px(width), px(height)));
            let image = super::texture_bounds(card);
            assert_eq!(card.intersect(&image), card);
            // GPUI rounds the visible part to a whole number of source texels.
            for (inset, visible, total, count) in [
                (card.left() - image.left(), card.size.width, image.size.width, super::WIDTH),
                (card.top() - image.top(), card.size.height, image.size.height, super::ROWS),
            ] {
                let source = (count + 2) as f32;
                assert_eq!((inset / total * source).round(), 1.);
                assert_eq!((visible / total * source).round(), count as f32);
            }
        }
    }

    #[test]
    fn queue_thumbnail_uses_the_same_ribbon_pixels_at_each_phase() {
        let palette = colors(CoverColors { primary: Rgb::hex(0x413b21), secondary: Rgb::hex(0x794542) });
        for phase in 0..super::FRAMES {
            let pixels = field(palette, phase);
            let image = super::crop(&pixels).unwrap();
            let bytes = image.as_bytes(0).unwrap();
            assert_eq!(bytes.len(), super::ROWS * super::ROWS * 4);
            for (row, line) in bytes.as_chunks::<{ super::ROWS * 4 }>().0.iter().enumerate() {
                let offset = (row * super::WIDTH + 144) * 4;
                let [r, g, b, a] = pixels[offset..offset + 4] else { unreachable!() };
                assert_eq!(line[..4], [b, g, r, a]);
            }
        }
    }

    #[test]
    fn first_frame_after_pause_keeps_the_last_light() {
        let light = Light::default();
        light.advance(0.05, 0.85, 0.5, 0.8);
        let last = (light.phase.get(), light.intensity.get());
        light.advance(0., 0., 0., 0.);
        assert_eq!((light.phase.get(), light.intensity.get()), last);
        light.advance(0.016, 0., 0., 0.);
        assert!(light.phase.get() > last.0);
    }

    #[test]
    fn moving_frames_do_not_pulse_during_a_palette_change() {
        for phase in 0..100 {
            let fraction = phase as f32 / 100.;
            for step in 0..=50 {
                let fade = step as f32 / 50.;
                let [lower, upper] = weights(fraction, fade);
                assert!((lower * (1. - upper) + upper - fade).abs() < 1e-5);
                assert!((upper - fade * fraction).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn muted_sleeves_keep_their_hues_in_the_ribbon() {
        let cover = CoverColors { primary: Rgb::hex(0x40382c), secondary: Rgb::hex(0x30374a) };
        let inks = colors(cover);
        for (ink, source) in [(inks.primary, cover.primary), (inks.secondary, cover.secondary)] {
            assert!((ink.hsl().0 - source.hsl().0).abs() < 1.);
            assert!(ink.chroma() > 0.55);
            assert!(ink.luminance() > source.luminance());
        }
        assert!(field(inks, 0).as_chunks::<4>().0.iter().any(|rgba| rgba[0].abs_diff(rgba[2]) > 80));
    }

    #[test]
    fn black_and_white_sleeves_light_up_in_silver() {
        let inks = colors(CoverColors { primary: Rgb::hex(0x0b0f10), secondary: Rgb::hex(0xf2f3f3) });
        assert!(inks.primary.chroma() < 0.01 && inks.secondary.chroma() < 0.01);
        assert!(inks.secondary.r > inks.primary.r + 80);
        for pixel in field(inks, 1).as_chunks::<4>().0 {
            assert!(pixel[0].abs_diff(pixel[2]) <= 5);
        }
    }
}
