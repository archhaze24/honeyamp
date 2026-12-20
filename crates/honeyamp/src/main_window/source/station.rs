use super::*;
use honeyamp_ui::{
    images::{self, ImageStore},
    power, spectrum,
    theme::Theme,
    tint::Rgb,
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    f32::consts::TAU,
    sync::Arc,
};

fn colors(cx: &App, active: bool) -> (Rgb, Rgb) {
    if active && let Some(cover) = Theme::global(cx).tint() {
        let a = cover.primary;
        let b = cover.secondary;
        let primary = if a.chroma() > 0.1 { a } else { b };
        if primary.chroma() > 0.1 {
            let hue = primary.hsl().0;
            let other = if b.chroma() > 0.1 && (b.hsl().0 - hue).abs() > 32. { b.hsl().0 } else { hue - 56. };
            return (Rgb::from_hsl(hue, 0.92, 0.57), Rgb::from_hsl(other, 0.88, 0.48));
        }
    }
    (Rgb::hex(0x8754ff), Rgb::hex(0xec237c))
}

// Eight low-resolution fields per palette, 480 KiB of RGBA in total. The
// compositor interpolates adjacent fields without uploading pixels per frame.
const FRAMES: usize = 8;
const WIDTH: usize = 256;
const ROWS: usize = 60;

struct Aurora {
    colors: (Rgb, Rgb),
    frames: Vec<Arc<RenderImage>>,
}

#[derive(Default)]
pub(super) struct Light {
    poster: OnceCell<Option<Arc<RenderImage>>>,
    textures: RefCell<Option<Aurora>>,
    time: Cell<Option<honeyamp_ui::motion::Time>>,
    phase: Cell<f32>,
}

fn field((hot, cool): (Rgb, Rgb), phase: f32) -> Vec<u8> {
    let mut pixels = vec![0; WIDTH * ROWS * 4];
    for column in 0..WIDTH {
        let x = column as f32 / WIDTH as f32;
        let fade = (x * x * (3. - 2. * x)).sqrt();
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
            let channel = |base: f32, a: u8, b: u8| {
                let v = f32::from(a) * (0.09 + 0.85 * ribbon) + f32::from(b) * tint * (0.98 - 0.72 * ribbon);
                (base + fade * v + shine * 78.) as u8
            };
            let at = (row * WIDTH + column) * 4;
            pixels[at..at + 4].copy_from_slice(&[
                channel(15., hot.r, cool.r),
                channel(9., hot.g, cool.g),
                channel(33., hot.b, cool.b),
                255,
            ]);
        }
    }
    pixels
}

impl Light {
    fn draw(&self, active: Option<bool>, window: &Window, cx: &App) -> Div {
        let colors = colors(cx, active.is_some());
        let mut layer = div().absolute().inset_0();
        let picture = |image: &Arc<RenderImage>| {
            img(image.clone()).absolute().inset_0().size_full().object_fit(ObjectFit::Fill).rounded_xl()
        };
        let texture = |i| {
            let rgba = field(colors, TAU * i as f32 / FRAMES as f32);
            let image = images::render_image(WIDTH as u32, ROWS as u32, rgba)?;
            ImageStore::track(cx, &image);
            Some(image)
        };
        // Other stations share one still image and never touch the playing station's clock.
        let Some(playing) = active else {
            return layer.children(self.poster.get_or_init(|| texture(0)).as_ref().map(picture));
        };
        let mut textures = self.textures.borrow_mut();
        if textures.as_ref().is_none_or(|a| a.colors != colors) {
            let frames = (0..FRAMES).filter_map(texture).collect();
            *textures = Some(Aurora { colors, frames });
        }
        let Some(aurora) = textures.as_ref().filter(|a| a.frames.len() == FRAMES) else { return layer };
        let clock = Clock::global(cx);
        let mut phase = self.phase.get();
        let mut intensity = 0.87;
        if playing && !clock.reduce_motion() && !power::still(cx) {
            let now = clock.now();
            let dt = self.time.replace(Some(now)).map_or(0., |last| now.since(last).min(0.08));
            let levels = spectrum::levels(window, cx, "station glow", power::Pace::Visual);
            let bass = super::super::about::beat(&levels);
            let [_, mid, high] = spectrum::group::<3>(&levels.bands);
            phase = (phase + dt * (0.44 + 1.45 * bass + 0.6 * mid)) % FRAMES as f32;
            self.phase.set(phase);
            intensity = (0.76 + 0.19 * bass + 0.08 * high).min(1.);
            honeyamp_ui::debug::animate_at(window, cx, "station light", power::Pace::Visual);
        } else {
            self.time.set(None);
        }
        for (i, opacity) in [(phase as usize, 1.), ((phase as usize + 1) % FRAMES, phase.fract())] {
            layer = layer.child(picture(&aurora.frames[i]).opacity(opacity));
        }
        // Dim the composite, not both images: keep the lower frame opaque throughout a fade.
        layer.child(div().absolute().inset_0().rounded_xl().bg(Rgb::hex(0x100b21).alpha(1. - intensity)))
    }
}

pub(super) const HEIGHT: f32 = 144.;

impl Browser {
    pub(super) fn station_status(&self, id: &str, cx: &mut App) -> Option<(bool, String)> {
        let (provider, digest) = self.selected.as_ref()?;
        let state = player::with(cx, |p, _| p.snapshot())?.state;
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
            if self.source.station_playing == playing {
                return;
            }
            self.source.station_playing = playing;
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
    item: &Item,
    index: usize,
    frame: &Frame,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> impl IntoElement {
    let p = frame.palette;
    let selected = source.current.as_ref().is_some_and(|loc| loc.cursor == index && loc.native.navigation.is_none());
    let status = source.station_status(&item.id, cx);
    let playing = status.as_ref().is_some_and(|(playing, _)| *playing);
    let active = status.as_ref().map(|(playing, _)| *playing);
    let label = if source.resolving && selected {
        tr("source-loading").to_owned()
    } else if let Some((_, track)) = status {
        track
    } else {
        item.subtitle.clone().unwrap_or_else(|| tr("ui-play").into())
    };
    let pick = owner.clone();
    let menu = owner.clone();
    button_surface(("station", index), rgb(0x100b21), rgb(0x171026), window, cx)
        .relative()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap_4()
        .w_full()
        .h(px(HEIGHT))
        .px_6()
        .rounded_xl()
        .border_1()
        .border_color(if selected { p.white(0.42) } else { p.white(0.08) })
        .child(source.station_light.draw(active, window, cx))
        .child(div().absolute().inset_0().rounded_xl().bg(linear_gradient(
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
                .bg(rgb(0xffffff))
                .child(icon(if playing { Icon::Pause } else { Icon::Play }, 21., rgb(0x170e2a))),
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
        .on_click(move |_, w, cx| pick.update(cx, |m, cx| m.source_pick(index, w, cx)))
}
