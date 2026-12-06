//! Covers for the gallery: painted from an album's colours, or read from a library
//! folder when `--covers` is given.

use std::path::Path;

use honeyamp_ui::tint::{CoverColors, Rgb};

/// Straight RGBA pixels.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Paints an abstract cover from two colours: a slanted gradient with a few soft
/// shapes on it. The same seed gives the same picture.
pub fn painted(colors: CoverColors, seed: u64, side: u32) -> Picture {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(0x1234_5678);
    let mut unit = move || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((state >> 33) % 10_000) as f32 / 10_000.0
    };
    let channels = |color: Rgb| [f32::from(color.r), f32::from(color.g), f32::from(color.b)];
    let (primary, secondary) = (channels(colors.primary), channels(colors.secondary));
    let angle = unit() * std::f32::consts::TAU;
    let (slant_x, slant_y) = (angle.cos(), angle.sin());

    // Soft shapes: position, radius, colour, strength.
    let (hue, saturation, lightness) = colors.primary.hsl();
    let shapes: Vec<([f32; 2], f32, [f32; 3], f32)> = (0..4)
        .map(|index| {
            let tone = Rgb::from_hsl(
                hue + (unit() - 0.5) * 70.0,
                (saturation + 0.1).min(1.0),
                (lightness + (unit() - 0.4) * 0.35).clamp(0.12, 0.85),
            );
            let color = if index == 3 { [245.0, 240.0, 230.0] } else { channels(tone) };
            let strength = if index == 3 { 0.35 } else { 0.85 };
            ([unit(), unit()], 0.12 + unit() * 0.3, color, strength)
        })
        .collect();

    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for row in 0..side {
        for column in 0..side {
            let (x, y) = (column as f32 / side as f32, row as f32 / side as f32);
            let along = ((x - 0.5) * slant_x + (y - 0.5) * slant_y + 0.5).clamp(0.0, 1.0);
            let blend = along * along * (3.0 - 2.0 * along);
            let mut pixel =
                [0, 1, 2].map(|channel| secondary[channel] + (primary[channel] - secondary[channel]) * blend);
            for (center, radius, color, strength) in &shapes {
                let distance = ((x - center[0]).powi(2) + (y - center[1]).powi(2)) / (radius * radius);
                let weight = (-distance * 1.6).exp() * strength;
                for channel in 0..3 {
                    pixel[channel] += (color[channel] - pixel[channel]) * weight;
                }
            }
            // A little darker towards the corners.
            let vignette = 1.0 - 0.28 * ((x - 0.5).powi(2) + (y - 0.5).powi(2)) * 2.0;
            rgba.extend(pixel.map(|value| (value * vignette).clamp(0.0, 255.0) as u8));
            rgba.push(255);
        }
    }
    Picture { width: side, height: side, rgba }
}

/// Reads a cover file and scales it down to fit `side` pixels.
pub fn from_file(path: &Path, side: u32) -> Option<Picture> {
    let image = image::open(path).ok()?.thumbnail(side, side).to_rgba8();
    Some(Picture { width: image.width(), height: image.height(), rgba: image.into_raw() })
}
