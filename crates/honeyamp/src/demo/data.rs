//! The made-up library of the demo, and pictures painted for it.

use std::sync::Arc;

use gpui::RenderImage;
use honeyamp_ui::album_grid::AlbumKey;
use honeyamp_ui::images;
use honeyamp_ui::lyrics::LyricLine;
use honeyamp_ui::tint::{CoverColors, Palette, Rgb};

const ADJECTIVES: [&str; 12] = [
    "Amber", "Quiet", "Northern", "Velvet", "Paper", "Silver", "Hollow", "Golden", "Distant", "Glass", "Winter",
    "Electric",
];
const NOUNS: [&str; 10] =
    ["Harbour", "Gardens", "Signals", "Rooms", "Lanterns", "Rivers", "Engines", "Orchards", "Tides", "Bridges"];
const ARTISTS: [&str; 8] = [
    "The Lowlands",
    "Mira Vale",
    "Cassette Bloom",
    "North Atlas",
    "Juniper Hall",
    "Static Choir",
    "Ivo Lane",
    "Pale Comet",
];
const WORDS: [&str; 16] = [
    "Morning",
    "Static",
    "Blue",
    "Letters",
    "Satellite",
    "Ember",
    "Lowlight",
    "Ferris",
    "Coast",
    "Marble",
    "Undertow",
    "Halo",
    "Signal",
    "Paper",
    "Swim",
    "Return",
];
const LYRICS: [&str; 12] = [
    "Somewhere the evening keeps its promise",
    "Lanterns on the water, slow and bright",
    "",
    "We left the city sleeping",
    "Counting every window still awake",
    "And all the roads were humming",
    "Like a song we used to know",
    "",
    "Hold on to the quiet",
    "It is ours for one more mile",
    "Hold on to the quiet",
    "Until the morning finds us",
];
/// How many albums the demo has.
const ALBUMS: usize = 40;
/// Seconds between two lines of the made-up lyrics.
const LYRIC_STEP: f32 = 4.0;

/// An album of the demo.
pub(super) struct Album {
    pub title: String,
    pub artist: String,
    pub year: u32,
    pub colors: CoverColors,
    /// Titles and durations in seconds.
    pub tracks: Vec<(String, f32)>,
}

impl Album {
    pub fn duration(&self) -> f32 {
        self.tracks.iter().map(|(_, seconds)| seconds).sum()
    }
}

/// The key of the album at `index`.
pub(super) fn key(index: usize) -> AlbumKey {
    AlbumKey(index as u64)
}

/// The album index behind a key, if it is one of the demo's.
pub(super) fn index(key: AlbumKey) -> Option<usize> {
    usize::try_from(key.0).ok().filter(|index| *index < ALBUMS)
}

/// The colours of the album at `index`.
pub(super) fn colors(index: usize) -> CoverColors {
    CoverColors::single(Rgb::from_hsl((index * 47 % 360) as f32, 0.5, 0.42))
}

/// The made-up albums, sorted by title.
pub(super) fn albums() -> Vec<Album> {
    let mut albums: Vec<Album> = (0..ALBUMS)
        .map(|index| Album {
            title: format!("{} {}", ADJECTIVES[index % ADJECTIVES.len()], NOUNS[index * 7 % NOUNS.len()]),
            artist: ARTISTS[index * 5 % ARTISTS.len()].to_string(),
            year: 1968 + (index * 13 % 56) as u32,
            colors: colors(index),
            tracks: (0..6 + index % 9)
                .map(|track| {
                    let title = format!(
                        "{} {}",
                        WORDS[(index + track * 3) % WORDS.len()],
                        WORDS[(index * 5 + track * 7 + 1) % WORDS.len()]
                    );
                    (title, 150.0 + ((index * 37 + track * 53) % 180) as f32)
                })
                .collect(),
        })
        .collect();
    albums.sort_by(|a, b| a.title.cmp(&b.title));
    // The colours go with the place, as the keys do.
    for (index, album) in albums.iter_mut().enumerate() {
        album.colors = colors(index);
    }
    albums
}

/// Made-up lyrics for a track of `duration` seconds.
pub(super) fn lyrics(duration: f32) -> Vec<LyricLine> {
    (0..(duration / LYRIC_STEP) as usize)
        .map(|line| LyricLine { time: 6.0 + line as f32 * LYRIC_STEP, text: LYRICS[line % LYRICS.len()].into() })
        .collect()
}

/// A waveform that looks like music, the same for the same seed.
pub(super) fn peaks(seed: u64) -> Arc<[f32]> {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..400)
        .map(|bar| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let noise = (state % 1000) as f32 / 1000.0;
            let swell = 0.55 + 0.35 * (bar as f32 / 37.0).sin();
            (swell * (0.6 + 0.4 * noise)).clamp(0.05, 1.0)
        })
        .collect()
}

/// Straight RGBA pixels of a square cover painted from two colours.
pub(super) fn paint(colors: CoverColors, seed: u64, side: u32) -> Vec<u8> {
    let channels = |color: Rgb| [f32::from(color.r), f32::from(color.g), f32::from(color.b)];
    let (primary, secondary) = (channels(colors.primary), channels(colors.secondary));
    let angle = (seed % 360) as f32 / 360.0 * std::f32::consts::TAU;
    let (slant_x, slant_y) = (angle.cos(), angle.sin());
    let light = [245.0, 238.0, 225.0];
    let center = [0.3 + (seed % 5) as f32 * 0.1, 0.35 + (seed % 3) as f32 * 0.12];
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for row in 0..side {
        for column in 0..side {
            let (x, y) = (column as f32 / side as f32, row as f32 / side as f32);
            let along = ((x - 0.5) * slant_x + (y - 0.5) * slant_y + 0.5).clamp(0.0, 1.0);
            let distance = ((x - center[0]).powi(2) + (y - center[1]).powi(2)).sqrt();
            let glow = (1.0 - distance / 0.28).clamp(0.0, 1.0).powi(2) * 0.6;
            for channel in 0..3 {
                let base = secondary[channel] + (primary[channel] - secondary[channel]) * along;
                rgba.push((base + (light[channel] - base) * glow).clamp(0.0, 255.0) as u8);
            }
            rgba.push(255);
        }
    }
    rgba
}

/// The pictures made from a playing album's cover.
#[derive(Clone)]
pub(super) struct Art {
    pub cover: Option<Arc<RenderImage>>,
    pub hero: Option<Arc<RenderImage>>,
    pub backdrop: Option<Arc<RenderImage>>,
}

/// Paints the cover of a playing album and the pictures made from it. Slow: run it
/// in the background.
pub(super) fn art(colors: CoverColors, seed: u64) -> Art {
    const SIDE: u32 = 480;
    let rgba = paint(colors, seed, SIDE);
    let ground = Palette::tinted(colors).ground;
    let channel = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    let ground = Rgb::new(channel(ground.r), channel(ground.g), channel(ground.b));
    Art {
        hero: images::hero(SIDE, SIDE, &rgba),
        backdrop: images::backdrop(SIDE, SIDE, &rgba, ground),
        cover: images::render_image(SIDE, SIDE, rgba),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_albums_are_distinct_and_sorted() {
        let albums = albums();
        assert_eq!(albums.len(), ALBUMS);
        assert!(albums.windows(2).all(|pair| pair[0].title < pair[1].title), "sorted, no title twice");
        assert!(albums.iter().all(|album| !album.tracks.is_empty() && album.duration() > 0.0));
        for index in [0, 17, ALBUMS - 1] {
            assert_eq!(super::index(key(index)), Some(index));
        }
        assert_eq!(super::index(AlbumKey(ALBUMS as u64)), None);
    }

    #[test]
    fn lyrics_are_ordered_and_fit_the_track() {
        let lines = lyrics(200.0);
        assert!(lines.windows(2).all(|pair| pair[0].time < pair[1].time));
        assert!(lines.last().is_some_and(|line| line.time < 200.0 + LYRIC_STEP));
        assert!(lyrics(1.0).is_empty());
    }

    #[test]
    fn pictures_have_the_right_size() {
        let colors = colors(3);
        assert_eq!(paint(colors, 3, 16).len(), 16 * 16 * 4);
        assert!(peaks(9).iter().all(|peak| (0.0..=1.0).contains(peak)));
    }
}
