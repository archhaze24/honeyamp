//! A lyric line that can grow and shrink smoothly.
//!
//! When a line becomes the current one it is set larger and bolder. GPUI cannot scale
//! an element, and text laid out anew at every size of the way would cost shaping
//! every frame, wrap differently on the way and leave a new set of glyph images in
//! the atlas at every frame (the atlas never forgets one). So a line is shaped once
//! per width, in its light and its heavy face, and drawn glyph by glyph: the places of
//! the glyphs are scaled to the size of the moment, the images come from the two
//! nearest steps of a short ladder of sizes, cross-faded, and the light glyphs give
//! way to the heavy ones in place.
//!
//! The line breaks are those of the heavy face at the large size, at every size: the
//! line keeps its shape while it grows instead of rewrapping on the way. Untimed
//! lyrics never grow, so they wrap and draw in the light face alone.

use std::rc::Rc;

use gpui::{
    Canvas, Font, FontId, GlyphId, Hsla, LineLayout, Rgba, SharedString, Styled, TextRun, Window, canvas, point, px,
};

/// One glyph, placed in ems of the size it was shaped at, from the start of its row
/// and from the baseline.
#[derive(Clone, Copy, Debug)]
struct Glyph {
    font: FontId,
    id: GlyphId,
    row: usize,
    x: f32,
    y: f32,
    emoji: bool,
    byte: usize,
    bytes: usize,
    advance: f32,
}

/// A line shaped in one face, cut into the rows of the heavy face.
#[derive(Clone, Debug, Default)]
struct Face {
    glyphs: Vec<Glyph>,
    /// Width of each row in ems, without the space it ends in.
    widths: Vec<f32>,
    ascent: f32,
    descent: f32,
}

impl Face {
    /// The glyphs of `layout`, shaped at `size`, with a row starting at each glyph
    /// whose text starts at one of `breaks` (byte offsets, ascending). Also returns
    /// the byte offset of each glyph.
    fn new(layout: &LineLayout, size: f32, text: &str, breaks: &[usize]) -> (Self, Vec<usize>) {
        let size = size.max(1.0);
        let flat: Vec<(FontId, &gpui::ShapedGlyph)> =
            layout.runs.iter().flat_map(|run| run.glyphs.iter().map(move |glyph| (run.font_id, glyph))).collect();
        let mut glyphs = Vec::with_capacity(flat.len());
        let mut offsets = Vec::with_capacity(flat.len());
        let mut widths = vec![0.0f32; breaks.len() + 1];
        let mut row = 0;
        let mut row_start = flat.first().map_or(0.0, |(_, glyph)| f32::from(glyph.position.x));
        for (at, (font, glyph)) in flat.iter().enumerate() {
            let x = f32::from(glyph.position.x);
            while row < breaks.len() && glyph.index >= breaks[row] {
                row += 1;
                row_start = x;
            }
            let advance = flat.get(at + 1).map_or(f32::from(layout.width), |(_, next)| f32::from(next.position.x)) - x;
            let blank = text.get(glyph.index..).and_then(|rest| rest.chars().next()).is_none_or(char::is_whitespace);
            if !blank {
                widths[row] = widths[row].max((x + advance - row_start) / size);
            }
            glyphs.push(Glyph {
                font: *font,
                id: glyph.id,
                row,
                x: (x - row_start) / size,
                y: f32::from(glyph.position.y) / size,
                emoji: glyph.is_emoji,
                byte: glyph.index,
                bytes: flat.get(at + 1).map_or(text.len(), |(_, g)| g.index).saturating_sub(glyph.index).max(1),
                advance: advance / size,
            });
            offsets.push(glyph.index);
        }
        let face =
            Self { glyphs, widths, ascent: f32::from(layout.ascent) / size, descent: f32::from(layout.descent) / size };
        (face, offsets)
    }
}

/// A lyric line shaped for drawing at any size between its two styles.
#[derive(Clone, Debug)]
pub(crate) struct LyricShape {
    rows: usize,
    light: Face,
    heavy: Option<Face>,
    /// Whether the two faces have the same glyphs for the same characters, so that
    /// each light glyph can turn into its heavy one in place.
    paired: bool,
}

fn run(text: &str, font: &Font) -> TextRun {
    TextRun {
        len: text.len(),
        font: font.clone(),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

impl LyricShape {
    /// Wrap in the largest face the line will use. Return None if shaping fails.
    pub(crate) fn new(
        text: &SharedString,
        light: (&Font, f32),
        heavy: Option<(&Font, f32)>,
        width: f32,
        window: &Window,
    ) -> Option<Self> {
        // A line of lyrics is one paragraph.
        let text: SharedString = if text.contains('\n') { text.replace('\n', " ").into() } else { text.clone() };
        let system = window.text_system();
        let (font, size) = heavy.unwrap_or(light);
        let shaped = system.shape_text(text.clone(), px(size), &[run(&text, font)], Some(px(width)), None).ok()?;
        let wrapped = shaped.first()?;
        let unwrapped = &wrapped.unwrapped_layout;
        let breaks: Vec<usize> = wrapped
            .wrap_boundaries
            .iter()
            .filter_map(|boundary| unwrapped.runs.get(boundary.run_ix)?.glyphs.get(boundary.glyph_ix))
            .map(|glyph| glyph.index)
            .collect();
        let rows = breaks.len() + 1;
        let (face, offsets) = Face::new(unwrapped, size, &text, &breaks);
        if heavy.is_none() {
            return Some(Self { rows, light: face, heavy: None, paired: false });
        }
        let light_layout = system.layout_line(text.clone(), px(light.1), &[run(&text, light.0)], None);
        let (light_face, light_offsets) = Face::new(&light_layout, light.1, &text, &breaks);
        let paired = light_offsets == offsets
            && light_face.glyphs.iter().zip(&face.glyphs).all(|(light, heavy)| light.row == heavy.row);
        Some(Self { rows, light: light_face, heavy: Some(face), paired })
    }

    fn heavy(&self) -> &Face {
        self.heavy.as_ref().unwrap_or(&self.light)
    }

    /// How many rows the line takes.
    pub(crate) fn rows(&self) -> usize {
        self.rows
    }

    /// Where the baseline of row `row` lies below the top of the element, for the line
    /// drawn as `look` says. Both faces sit on it: its metrics turn from the light face's
    /// to the heavy face's with the weight, so the rows never jump when the faces swap.
    pub(crate) fn baseline(&self, look: &LyricLook, row: usize) -> f32 {
        let between = look.weight.clamp(0.0, 1.0);
        let blend = |light: f32, heavy: f32| light + (heavy - light) * between;
        let size = look.size.max(1.0);
        let ascent = blend(self.light.ascent, self.heavy().ascent) * size;
        let descent = blend(self.light.descent, self.heavy().descent) * size;
        look.top + row as f32 * look.line_height + (look.line_height - ascent - descent) / 2.0 + ascent
    }
}

#[cfg(test)]
impl LyricShape {
    /// A line of `rows` rows without glyphs, whose faces have these ascents and
    /// descents in ems, for working out where its rows go.
    pub(crate) fn metrics_only(rows: usize, light: (f32, f32), heavy: (f32, f32)) -> Self {
        let face =
            |(ascent, descent): (f32, f32)| Face { glyphs: Vec::new(), widths: vec![0.0; rows], ascent, descent };
        Self { rows, light: face(light), heavy: Some(face(heavy)), paired: true }
    }
}

/// How a shaped line is drawn in one frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LyricLook {
    /// Type size of the moment.
    pub size: f32,
    /// The two type sizes the line rests at: glyph images are made exactly at
    /// these, and from a ladder of sizes in between.
    pub rest: (f32, f32),
    /// How far the line has turned from its light face (0) to its heavy one (1).
    pub weight: f32,
    /// Height of a row.
    pub line_height: f32,
    /// How far below the top of the element the first row starts, to any fraction of a
    /// pixel. Each glyph is put on the pixel grid once, from its exact place: a line
    /// that grows while it moves then moves as smoothly as its exact place does,
    /// instead of adding up the rounding of the boxes around it.
    pub top: f32,
    /// The colour, opacity included.
    pub color: Rgba,
    /// Whether the rows are centred; otherwise they start at the left.
    pub centered: bool,
}

/// Neighbouring steps of the ladder of sizes glyph images are made at while a line
/// grows: about 2% apart, close enough that two neighbouring images cross-faded look
/// like one image between them, few enough that the atlas holds a handful of sizes per
/// line style.
const SIZE_STEP: f32 = 1.02;

/// The glyph images type of `size` is drawn from: the two neighbouring steps of the
/// ladder between the resting sizes `rest`, evenly spaced by ratio with both resting
/// sizes on it, and how far `size` lies from the first step to the second, from 0 to
/// 1 by ratio. A resting line is drawn from images of its exact size.
///
/// Both images are drawn, cross-faded ([`layered`]): from one image size alone, a
/// growing glyph stood still while the line grew past that size and then jumped a
/// whole step, a tick of every glyph late in the growth, where the line moves slowly.
fn raster_sizes(size: f32, rest: (f32, f32)) -> (f32, f32, f32) {
    let (low, high) = if rest.0 <= rest.1 { rest } else { (rest.1, rest.0) };
    let low = low.max(1.0);
    if size <= low + 0.01 {
        return (low, low, 0.0);
    }
    if size >= high - 0.01 {
        return (high, high, 0.0);
    }
    let span = (high / low).ln();
    let steps = (span / SIZE_STEP.ln()).ceil().max(1.0);
    let step = span / steps;
    let at = (size / low).ln() / step;
    let below = at.floor().clamp(0.0, steps - 1.0);
    // The ends are the resting sizes themselves, not a computed size a hair off them,
    // whose images the atlas would keep as well.
    let node = |k: f32| {
        if k <= 0.0 {
            low
        } else if k >= steps {
            high
        } else {
            low * (k * step).exp()
        }
    };
    (node(below), node(below + 1.0), (at - below).clamp(0.0, 1.0))
}

/// Opacities for two images drawn one over the other so that the upper one makes up
/// `share` of `alpha`: where both cover, the result is `alpha` instead of thinning out
/// halfway.
fn layered(alpha: f32, share: f32) -> (f32, f32) {
    let share = share.clamp(0.0, 1.0);
    let over = alpha * share;
    let rest = 1.0 - over;
    let under = if rest > 1e-4 { alpha * (1.0 - share) / rest } else { 0.0 };
    (under.min(1.0), over)
}

/// How opaque the light and the heavy glyphs are drawn for a line of `alpha` that has
/// turned `weight` of the way to its heavy face. The heavy glyphs come in over the
/// light ones ([`layered`]), and the light glyphs are gone before the heavy ones are
/// complete.
fn face_alphas(alpha: f32, weight: f32) -> (f32, f32) {
    let (light, heavy) = layered(alpha, weight);
    // Bits of a light glyph that stick out of its heavy one fade with the rest.
    let tail = ((1.0 - weight.clamp(0.0, 1.0)) * 5.0).min(1.0);
    (light * tail, heavy)
}

impl LyricShape {
    /// Where glyph `at` of `face` starts, right of the element's left edge `box_width`
    /// wide, with the places of the moment taken `between` the light (0) and the
    /// heavy (1) face.
    fn glyph_left(&self, face: &Face, at: usize, look: &LyricLook, between: f32, box_width: f32) -> f32 {
        let blend = |light: f32, heavy: f32| light + (heavy - light) * between;
        let size = look.size.max(1.0);
        let glyph = &face.glyphs[at];
        let x = if self.paired { blend(self.light.glyphs[at].x, self.heavy().glyphs[at].x) } else { glyph.x };
        let row_left = if look.centered {
            let width = |face: &Face| face.widths.get(glyph.row).copied().unwrap_or(0.0);
            (box_width - blend(width(&self.light), width(self.heavy())) * size) / 2.0
        } else {
            0.0
        };
        row_left + x * size
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WordFill {
    pub until: usize,
    pub boundary: f32,
    pub shine: f32,
    pub lift: f32,
}

pub(crate) struct Sweep {
    pub words: Vec<WordFill>,
    pub ink: Rgba,
}

fn glyph_fill(words: &[WordFill], glyph: &Glyph) -> (f32, f32, f32) {
    let index = words.partition_point(|word| word.until <= glyph.byte);
    words.get(index).map_or((0.0, 0.0, 0.0), |word| {
        let bytes = glyph.bytes.min(word.until - glyph.byte);
        let fill = ((word.boundary - glyph.byte as f32) / bytes as f32).clamp(0.0, 1.0);
        (fill, word.shine, word.lift)
    })
}

/// An element filling its parent with `shape` drawn as `look` says: rows of
/// `look.line_height` from `look.top`.
pub(crate) fn lyric_text(
    shape: Rc<LyricShape>,
    look: LyricLook,
    sweep: Option<Sweep>,
    opacity: impl Fn(usize) -> f32 + 'static,
) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let size = look.size.max(1.0);
            let scale = window.scale_factor();
            let (low, high, share) = raster_sizes(size, look.rest);
            let weight = look.weight.clamp(0.0, 1.0);
            let (light, heavy) = (&shape.light, shape.heavy());
            // Each face is drawn with its opacity at places taken that far between the
            // light (0) and the heavy (1) face. Paired faces share the places of the
            // moment; otherwise the line changes face halfway and each keeps its own.
            // Split the two inks independently. Dimming the raster layers after
            // compositing makes an unsung word flash as its font size changes.
            let alphas = |a| {
                if shape.paired {
                    face_alphas(a, weight)
                } else if weight < 0.5 {
                    (a, 0.0)
                } else {
                    (0.0, a)
                }
            };
            let base = alphas(look.color.a);
            let ink = sweep.as_ref().map_or(look.color, |s| s.ink);
            let sung = alphas(ink.a);
            let faces = [
                (light, base.0, sung.0, if shape.paired { weight } else { 0.0 }),
                (heavy, base.1, sung.1, if shape.paired { weight } else { 1.0 }),
            ];
            let left = f32::from(bounds.origin.x);
            let top = f32::from(bounds.origin.y);
            let box_width = f32::from(bounds.size.width);
            // Rows outside the view are not drawn; a row's glyphs may reach a little
            // above and below it.
            let mask = window.content_mask().bounds;
            let (shown_top, shown_bottom) = (f32::from(mask.top()), f32::from(mask.bottom()));
            let row_top = |row: usize| top + look.top + row as f32 * look.line_height;
            let baseline = top + shape.baseline(&look, 0);
            for (face, alpha, sung_alpha, between) in faces {
                if alpha.max(sung_alpha) <= 0.002 {
                    continue;
                }
                // Face::new emits rows in order. Skip the hidden prefix of long paragraphs.
                let start = face.glyphs.partition_point(|g| row_top(g.row) + look.line_height + size <= shown_top);
                let visible = face.glyphs[start..].iter().take_while(|g| row_top(g.row) - size < shown_bottom);
                // Each face from the two image sizes around the size of the moment, the
                // larger over the smaller. Emoji take no opacity: they come from the
                // nearer size alone.
                let (under, over) = layered(alpha, share);
                let (first, second) = layered(sung_alpha, share);
                for (raster, alpha, lit, emoji) in
                    [(low, under, first, share < 0.5), (high, over, second, share >= 0.5)]
                {
                    if alpha.max(lit) <= 0.002 {
                        continue;
                    }
                    let raster = px(raster);
                    let mut row = None;
                    let mut color = Hsla::default();
                    let mut accent = Hsla::default();
                    for (offset, glyph) in visible.clone().enumerate() {
                        if row != Some(glyph.row) {
                            row = Some(glyph.row);
                            let fade = opacity(glyph.row);
                            color = Rgba { a: alpha * fade, ..look.color }.into();
                            accent = Rgba { a: lit * fade, ..ink }.into();
                        }
                        if color.a.max(accent.a) <= 0.002 || (glyph.emoji && !emoji) {
                            continue;
                        }
                        let origin = point(
                            px(left + shape.glyph_left(face, start + offset, &look, between, box_width)),
                            px(baseline + glyph.row as f32 * look.line_height + glyph.y * size),
                        );
                        // A glyph that cannot be drawn is left out; the rest of the line stays.
                        if glyph.emoji {
                            let _ = window.paint_emoji(origin, glyph.font, glyph.id, raster);
                            continue;
                        }
                        let Some(sweep) = &sweep else {
                            let _ = window.paint_glyph(origin, glyph.font, glyph.id, raster, color);
                            continue;
                        };
                        let (fill, shine, lift) = glyph_fill(&sweep.words, glyph);
                        let accent = Hsla { l: accent.l + (1.0 - accent.l) * shine * 0.9, ..accent };
                        // GPUI snaps glyphs to whole device rows. Blend adjacent
                        // rows only for the moving word, on both sides of the fill.
                        let shift = lift * (size * 0.055).min(2.5) * scale;
                        let paint = |window: &mut Window, tint: Hsla| {
                            let mut at = origin;
                            if shift > 0.0 {
                                at.y -= px(shift.floor() / scale);
                            }
                            let part = shift.fract();
                            let (under, over) = lift_alphas(tint.a, part);
                            if under > 0.0 {
                                let _ = window.paint_glyph(at, glyph.font, glyph.id, raster, Hsla { a: under, ..tint });
                            }
                            if over > 0.0 {
                                at.y -= px(1.0 / scale);
                                let _ = window.paint_glyph(at, glyph.font, glyph.id, raster, Hsla { a: over, ..tint });
                            }
                        };
                        if fill <= 0.0 {
                            paint(window, color);
                        } else if fill >= 1.0 {
                            paint(window, accent);
                        } else {
                            let edge = origin.x + px(fill * glyph.advance * size);
                            let mut clip = window.content_mask();
                            let right = clip.bounds.right();
                            let edge = edge.clamp(clip.bounds.left(), right);
                            clip.bounds.size.width = edge - clip.bounds.left();
                            window.with_content_mask(Some(clip), |window| paint(window, accent));
                            clip.bounds.origin.x = edge;
                            clip.bounds.size.width = right - edge;
                            window.with_content_mask(Some(clip), |window| paint(window, color));
                        }
                    }
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

// Symmetric weights keep the lower row from sticking until the last frame
// at full opacity. Compensate for coverage shared by the two glyph images.
fn lift_alphas(alpha: f32, part: f32) -> (f32, f32) {
    let overlap = alpha * alpha * part * (1.0 - part) * 0.85;
    (alpha * (1.0 - part) + overlap, alpha * part + overlap)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::motion::{Clock, Motion, Time};

    #[test]
    fn glyph_images_come_from_a_short_ladder_of_sizes() {
        let rest = (25.0, 40.0);
        assert_eq!(raster_sizes(25.0, rest), (25.0, 25.0, 0.0), "a resting line is drawn at its exact size");
        assert_eq!(raster_sizes(40.0, rest), (40.0, 40.0, 0.0));
        let mut sizes: Vec<u32> = (0..=1500)
            .flat_map(|step| {
                let (low, high, _) = raster_sizes(25.0 + step as f32 * 0.01, rest);
                [low.to_bits(), high.to_bits()]
            })
            .collect();
        sizes.sort_unstable();
        sizes.dedup();
        assert!(sizes.len() <= 26, "the way from 25 to 40 takes {} sizes", sizes.len());
        assert!(sizes.contains(&25.0f32.to_bits()) && sizes.contains(&40.0f32.to_bits()), "the ends are the rests");
        for step in 1..1500 {
            let size = 25.0 + step as f32 * 0.01;
            let (low, high, share) = raster_sizes(size, rest);
            assert!(
                low <= size + 0.01 && size - 0.01 <= high && high / low <= SIZE_STEP + 1e-4,
                "{size}: {low} {high}"
            );
            // Cross-faded by ratio, the two images make up the size itself (or the
            // resting size, within a hundredth of a pixel of it).
            let drawn = low * (high / low).powf(share);
            assert!((drawn / size - 1.0).abs() < 5e-4, "{size} is drawn as {drawn}");
        }
    }

    /// The size the glyphs are drawn at, sampled at the frames of a display of `hz`
    /// while a line grows from `rest.0` to `rest.1`: the size of the two images
    /// cross-faded, by ratio.
    fn drawn_sizes(rest: (f32, f32), hz: f64) -> Vec<(f32, f32)> {
        let tween = Clock::new().tween_at(Time(0.0), 0.0, 1.0, Motion::LYRIC);
        (0..(0.45 * hz) as usize)
            .map(|frame| {
                let emphasis = tween.value(Time((frame as f64 + 0.37) / hz));
                let size = rest.0 + (rest.1 - rest.0) * emphasis;
                let (low, high, share) = raster_sizes(size, rest);
                (size, low * (high / low).powf(share))
            })
            .collect()
    }

    #[test]
    fn glyphs_grow_with_the_line_at_every_frame() {
        // Before the images were cross-faded, a glyph 40 px tall at twice the pixels
        // grew by 1.1 device pixels in a frame where the line grew by 0.2, and stood
        // still in frames where it grew by 0.7: a tick late in every growth.
        for rest in [(25.0, 40.0), (22.0, 34.0), (20.3, 26.6), (14.5, 19.0)] {
            for hz in [60.0, 120.0] {
                let frames = drawn_sizes(rest, hz);
                for pair in frames.windows(2) {
                    let ((size_0, drawn_0), (size_1, drawn_1)) = (pair[0], pair[1]);
                    // A cap height of 0.7 em at twice the pixels, in device pixels.
                    let (exact, drawn) = ((size_1 - size_0) * 1.4, (drawn_1 - drawn_0) * 1.4);
                    assert!(drawn >= 0.0, "{rest:?} at {hz} Hz: the glyphs shrink by {drawn} while the line grows");
                    assert!((drawn - exact).abs() < 0.02, "{rest:?} at {hz} Hz: grow by {drawn} for {exact}");
                }
                assert_eq!(frames.last().map(|frame| frame.1), Some(rest.1), "{rest:?} ends at its size");
            }
        }
    }

    #[test]
    fn glyphs_of_a_growing_centred_line_move_one_way() {
        let glyph = |x: f32| Glyph {
            font: FontId(0),
            id: GlyphId(0),
            row: 0,
            x,
            y: 0.0,
            emoji: false,
            byte: 0,
            bytes: 1,
            advance: 1.0,
        };
        let face = |xs: &[f32], width: f32, (ascent, descent): (f32, f32)| Face {
            glyphs: xs.iter().map(|x| glyph(*x)).collect(),
            widths: vec![width],
            ascent,
            descent,
        };
        // The heavy face is wider, as a bold one is.
        let shape = LyricShape {
            rows: 1,
            light: face(&[0.0, 0.5, 1.0, 1.5, 2.0], 2.4, (0.93, 0.24)),
            heavy: Some(face(&[0.0, 0.56, 1.12, 1.68, 2.24], 2.7, (1.02, 0.27))),
            paired: true,
        };
        let color = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        let look = |emphasis: f32| LyricLook {
            size: 25.0 + 15.0 * emphasis,
            rest: (25.0, 40.0),
            weight: emphasis * emphasis * (3.0 - 2.0 * emphasis),
            line_height: 34.0 + 14.0 * emphasis,
            top: 12.0 * emphasis,
            color,
            centered: true,
        };
        let places = |emphasis: f32| -> Vec<f32> {
            let look = look(emphasis);
            let mut places: Vec<f32> =
                (0..5).map(|at| shape.glyph_left(shape.heavy(), at, &look, look.weight, 300.0)).collect();
            places.push(shape.baseline(&look, 0));
            places
        };
        let first = places(0.0);
        let last = places(1.0);
        let mut before = first.clone();
        for step in 1..=200 {
            let now = places(step as f32 / 200.0);
            for (at, ((now, before), (first, last))) in now.iter().zip(&before).zip(first.iter().zip(&last)).enumerate()
            {
                let way = (last - first).signum();
                assert!((now - before) * way >= -1e-4, "place {at} goes back at {step}: {before} to {now}");
            }
            before = now;
        }
    }

    #[test]
    fn heavy_glyphs_come_in_without_thinning_the_line() {
        assert_eq!(face_alphas(1.0, 0.0), (1.0, 0.0));
        let (light, heavy) = face_alphas(0.8, 0.5);
        let covered = heavy + light * (1.0 - heavy);
        assert!((covered - 0.8).abs() < 1e-4, "where both cover, the line keeps its alpha: {covered}");
        assert_eq!(face_alphas(0.8, 1.0), (0.0, 0.8));
        let (light, _) = face_alphas(1.0, 0.99);
        assert!(light < 0.1, "light glyphs are gone by the end: {light}");
    }
}
