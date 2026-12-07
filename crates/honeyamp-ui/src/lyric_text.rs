//! A lyric line that can grow and shrink smoothly.
//!
//! When a line becomes the current one it is set larger and bolder. GPUI cannot scale
//! an element, and text laid out anew at every size of the way would cost shaping
//! every frame, wrap differently on the way and leave a new set of glyph images in
//! the atlas at every frame (the atlas never forgets one). So a line is shaped once
//! per width, in its light and its heavy face, and drawn glyph by glyph: the places of
//! the glyphs are scaled to the size of the moment, the images come from a short
//! ladder of sizes, and the light glyphs give way to the heavy ones in place.
//!
//! The line breaks are those of the heavy face at the large size, at every size: the
//! line keeps its shape while it grows instead of rewrapping on the way.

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
    heavy: Face,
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
    /// Shapes `text` in the light face at `light.1` and in the heavy face at
    /// `heavy.1`, wrapped as the heavy face wraps at `width`. `None` when the text
    /// system fails.
    pub(crate) fn new(
        text: &SharedString,
        light: (&Font, f32),
        heavy: (&Font, f32),
        width: f32,
        window: &Window,
    ) -> Option<Self> {
        // A line of lyrics is one paragraph.
        let text: SharedString = if text.contains('\n') { text.replace('\n', " ").into() } else { text.clone() };
        let system = window.text_system();
        let shaped =
            system.shape_text(text.clone(), px(heavy.1), &[run(&text, heavy.0)], Some(px(width)), None).ok()?;
        let wrapped = shaped.first()?;
        let unwrapped = &wrapped.unwrapped_layout;
        let breaks: Vec<usize> = wrapped
            .wrap_boundaries
            .iter()
            .filter_map(|boundary| unwrapped.runs.get(boundary.run_ix)?.glyphs.get(boundary.glyph_ix))
            .map(|glyph| glyph.index)
            .collect();
        let (heavy_face, heavy_offsets) = Face::new(unwrapped, heavy.1, &text, &breaks);
        let light_layout = system.layout_line(text.clone(), px(light.1), &[run(&text, light.0)], None);
        let (light_face, light_offsets) = Face::new(&light_layout, light.1, &text, &breaks);
        let paired = light_offsets == heavy_offsets
            && light_face.glyphs.iter().zip(&heavy_face.glyphs).all(|(light, heavy)| light.row == heavy.row);
        Some(Self { rows: breaks.len() + 1, light: light_face, heavy: heavy_face, paired })
    }

    /// How many rows the line takes.
    pub(crate) fn rows(&self) -> usize {
        self.rows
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
    /// The colour, opacity included.
    pub color: Rgba,
    /// Whether the rows are centred; otherwise they start at the left.
    pub centered: bool,
}

/// Neighbouring steps of the ladder of sizes glyph images are made at while a line
/// grows: about 2% apart, close enough that a glyph drawn a step off its size cannot
/// be told apart, few enough that the atlas holds a handful of sizes per line style.
const SIZE_STEP: f32 = 1.02;

/// The size glyph images are made at for type of `size`.
fn raster_size(size: f32, rest: (f32, f32)) -> f32 {
    if (size - rest.0).abs() < 0.01 {
        return rest.0;
    }
    if (size - rest.1).abs() < 0.01 {
        return rest.1;
    }
    let step = SIZE_STEP.ln();
    ((size.max(1.0).ln() / step).round() * step).exp()
}

/// How opaque the light and the heavy glyphs are drawn for a line of `alpha` that has
/// turned `weight` of the way to its heavy face. The heavy glyphs come in over the
/// light ones; where both cover, the result stays `alpha` instead of thinning out
/// halfway, and the light glyphs are gone before the heavy ones are complete.
fn face_alphas(alpha: f32, weight: f32) -> (f32, f32) {
    let weight = weight.clamp(0.0, 1.0);
    let heavy = alpha * weight;
    let under = 1.0 - heavy;
    let light = if under > 1e-4 { alpha * (1.0 - weight) / under } else { 0.0 };
    // Bits of a light glyph that stick out of its heavy one fade with the rest.
    let tail = ((1.0 - weight) * 5.0).min(1.0);
    (light.min(1.0) * tail, heavy)
}

/// An element filling its parent with `shape` drawn as `look` says: rows of
/// `look.line_height` from the top.
pub(crate) fn lyric_text(shape: Rc<LyricShape>, look: LyricLook) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let size = look.size.max(1.0);
            let raster = px(raster_size(size, look.rest));
            let weight = look.weight.clamp(0.0, 1.0);
            let (light, heavy) = (&shape.light, &shape.heavy);
            // Each face is drawn with its opacity at places taken that far between the
            // light (0) and the heavy (1) face. Paired faces share the places of the
            // moment; otherwise the line changes face halfway and each keeps its own.
            let faces: [(&Face, f32, f32); 2] = if shape.paired {
                let (light_alpha, heavy_alpha) = face_alphas(look.color.a, weight);
                [(light, light_alpha, weight), (heavy, heavy_alpha, weight)]
            } else if weight < 0.5 {
                [(light, look.color.a, 0.0), (heavy, 0.0, 1.0)]
            } else {
                [(light, 0.0, 0.0), (heavy, look.color.a, 1.0)]
            };
            let left = f32::from(bounds.origin.x);
            let top = f32::from(bounds.origin.y);
            let box_width = f32::from(bounds.size.width);
            // Rows outside the view are not drawn; a row's glyphs may reach a little
            // above and below it.
            let mask = window.content_mask().bounds;
            let (shown_top, shown_bottom) = (f32::from(mask.top()), f32::from(mask.bottom()));
            let row_shown = |row: usize| {
                let row_top = top + row as f32 * look.line_height;
                row_top + look.line_height + size > shown_top && row_top - size < shown_bottom
            };
            for (face, alpha, between) in faces {
                if alpha <= 0.002 {
                    continue;
                }
                let blend = |light: f32, heavy: f32| light + (heavy - light) * between;
                let color: Hsla = Rgba { a: alpha, ..look.color }.into();
                let ascent = blend(light.ascent, heavy.ascent) * size;
                let descent = blend(light.descent, heavy.descent) * size;
                let baseline = (look.line_height - ascent - descent) / 2.0 + ascent;
                let row_width = |row: usize| {
                    let width = |face: &Face| face.widths.get(row).copied().unwrap_or(0.0);
                    blend(width(light), width(heavy))
                };
                for (at, glyph) in face.glyphs.iter().enumerate() {
                    if !row_shown(glyph.row) {
                        continue;
                    }
                    let x = if shape.paired { blend(light.glyphs[at].x, heavy.glyphs[at].x) } else { glyph.x };
                    let row_left = if look.centered { (box_width - row_width(glyph.row) * size) / 2.0 } else { 0.0 };
                    let origin = point(
                        px(left + row_left + x * size),
                        px(top + glyph.row as f32 * look.line_height + baseline + glyph.y * size),
                    );
                    // A glyph that cannot be drawn is left out; the rest of the line stays.
                    let _ = if glyph.emoji {
                        window.paint_emoji(origin, glyph.font, glyph.id, raster)
                    } else {
                        window.paint_glyph(origin, glyph.font, glyph.id, raster, color)
                    };
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_images_come_from_a_short_ladder_of_sizes() {
        let rest = (25.0, 40.0);
        assert_eq!(raster_size(25.0, rest), 25.0, "a resting line is drawn at its exact size");
        assert_eq!(raster_size(40.0, rest), 40.0);
        let mut sizes: Vec<u32> =
            (0..=1500).map(|step| raster_size(25.0 + step as f32 * 0.01, rest).to_bits()).collect();
        sizes.dedup();
        assert!(sizes.len() <= 28, "the way from 25 to 40 takes {} sizes", sizes.len());
        for step in 1..1500 {
            let size = 25.0 + step as f32 * 0.01;
            let off = raster_size(size, rest) / size;
            assert!((off - 1.0).abs() <= 0.011, "{size} is drawn from {}", raster_size(size, rest));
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
