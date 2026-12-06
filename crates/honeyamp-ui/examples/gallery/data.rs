//! The made-up library the gallery shows: albums, tracks, lyrics and a waveform
//! that exist nowhere else.

use honeyamp_ui::{
    lyrics::LyricLine,
    tint::{CoverColors, Rgb},
};

/// A track of a gallery album.
#[derive(Clone, Debug)]
pub struct Track {
    pub disc: u32,
    pub number: u32,
    pub title: String,
    /// Seconds.
    pub duration: f32,
}

/// An album of the gallery.
#[derive(Clone, Debug)]
pub struct Album {
    pub title: String,
    pub artist: String,
    pub year: u32,
    pub date: String,
    pub genre: String,
    pub colors: CoverColors,
    pub tracks: Vec<Track>,
}

impl Album {
    pub fn duration(&self) -> f32 {
        self.tracks.iter().map(|track| track.duration).sum()
    }

    /// The key albums are sorted and indexed by: the title without leading
    /// punctuation, in lower case.
    pub fn sort_key(&self) -> String {
        self.title.trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
    }
}

/// The album that plays when the gallery starts, and the track in it.
pub const PLAYING_TITLE: &str = "Harbour Lights, Slowly";
pub const PLAYING_TRACK: usize = 2;
/// The album queued after it.
pub const NEXT_TITLE: &str = "Белый шум над рекой";

/// A small deterministic generator, so that the gallery looks the same every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }

    fn unit(&mut self) -> f32 {
        (self.next() % 10_000) as f32 / 10_000.0
    }
}

const FIRST_WORDS: [&str; 30] = [
    "Afternoon",
    "Amber",
    "Borrowed",
    "Cobalt",
    "Distant",
    "Ember",
    "Faint",
    "Glass",
    "Halfway",
    "Hollow",
    "Indigo",
    "July",
    "Kindling",
    "Lantern",
    "Low",
    "Marble",
    "Night",
    "Northern",
    "Open",
    "Paper",
    "Quiet",
    "Radio",
    "Salt",
    "Silver",
    "Tidal",
    "Umber",
    "Velvet",
    "Winter",
    "Yellow",
    "Zero",
];
const SECOND_WORDS: [&str; 16] = [
    "Hours", "Static", "Weather", "Gardens", "Rooms", "Signals", "Maps", "Engines", "Letters", "Orchards", "Rivers",
    "Arcades", "Meridian", "Tapes", "Choir", "Seasons",
];
const ARTISTS: [&str; 22] = [
    "Nine Lanterns",
    "Loomhouse",
    "Tin Orchard",
    "Glass Harbour Choir",
    "Moth & Meridian",
    "Hollow Atlas",
    "Velvet Antenna",
    "Paper Comet",
    "Slow Vesper",
    "Kiln",
    "Marrow Lake",
    "Sundial Thief",
    "Field Recorder Club",
    "Lantern Jaw",
    "Cobalt Fawn",
    "The Dim Arcade",
    "Orchid Engine",
    "Wren & Wire",
    "Halfmoon Depot",
    "Static Bloom",
    "Pale Kilometre",
    "Rust Choir",
];
const GENRES: [&str; 10] = [
    "Dream Pop",
    "Post-Punk",
    "Shoegaze",
    "Ambient",
    "Slowcore",
    "Art Rock",
    "Coldwave",
    "Folk",
    "Krautrock",
    "Chamber Pop",
];
const TRACK_WORDS: [&str; 28] = [
    "Morning", "Glass", "River", "Wire", "Slow", "Paper", "Lantern", "Harbour", "Signal", "Winter", "Orchard", "Low",
    "Tide", "Static", "Garden", "Hollow", "Radio", "Ember", "Field", "Window", "Silver", "Distance", "Room", "Sleep",
    "Atlas", "Thread", "Salt", "Evening",
];
const TRACK_FORMS: [&str; 8] =
    ["{a} {b}", "The {a} {b}", "{a} in the {b}", "{a}, {b}", "{a}", "No {a}", "{a} and {b}", "Last {a}"];

fn colors(random: &mut Random) -> CoverColors {
    let hue = random.unit() * 360.0;
    let second = hue + 110.0 + random.unit() * 120.0;
    CoverColors {
        primary: Rgb::from_hsl(hue, 0.55 + random.unit() * 0.4, 0.38 + random.unit() * 0.22),
        secondary: Rgb::from_hsl(second, 0.4 + random.unit() * 0.4, 0.3 + random.unit() * 0.25),
    }
}

fn track_title(random: &mut Random) -> String {
    let form = TRACK_FORMS[random.below(TRACK_FORMS.len() as u64) as usize];
    let a = TRACK_WORDS[random.below(TRACK_WORDS.len() as u64) as usize];
    let b = TRACK_WORDS[random.below(TRACK_WORDS.len() as u64) as usize];
    form.replace("{a}", a).replace("{b}", b)
}

fn tracks(random: &mut Random, count: usize, discs: u32) -> Vec<Track> {
    let per_disc = count.div_ceil(discs as usize);
    (0..count)
        .map(|index| Track {
            disc: (index / per_disc) as u32 + 1,
            number: (index % per_disc) as u32 + 1,
            title: track_title(random),
            duration: 95.0 + random.unit() * 260.0,
        })
        .collect()
}

fn named_tracks(titles: &[(&str, f32)]) -> Vec<Track> {
    titles
        .iter()
        .enumerate()
        .map(|(index, (title, duration))| Track {
            disc: 1,
            number: index as u32 + 1,
            title: title.to_string(),
            duration: *duration,
        })
        .collect()
}

fn album(title: &str, artist: &str, year: u32, genre: &str, colors: CoverColors, tracks: Vec<Track>) -> Album {
    let (month, day) = (1 + (year * 7 + title.len() as u32) % 12, 1 + (year * 13 + artist.len() as u32) % 28);
    Album {
        title: title.to_string(),
        artist: artist.to_string(),
        year,
        date: format!("{year}-{month:02}-{day:02}"),
        genre: genre.to_string(),
        colors,
        tracks,
    }
}

/// The albums of the gallery, sorted by title.
pub fn albums() -> Vec<Album> {
    let mut random = Random(0x5eed);
    let mut albums = Vec::new();

    // Generated albums: enough to scroll through, with initials across the alphabet.
    for round in 0..2 {
        for (index, first) in FIRST_WORDS.iter().enumerate() {
            let second = SECOND_WORDS[(index * 5 + round * 7 + 3) % SECOND_WORDS.len()];
            let artist = ARTISTS[(index * 3 + round * 11) % ARTISTS.len()];
            let genre = GENRES[(index + round * 3) % GENRES.len()];
            let year = 1968 + random.below(57) as u32;
            let count = 7 + random.below(8) as usize;
            let colors = colors(&mut random);
            let tracks = tracks(&mut random, count, 1);
            albums.push(album(&format!("{first} {second}"), artist, year, genre, colors, tracks));
        }
    }

    // The album that plays: its colours give the window its tint.
    albums.push(album(
        PLAYING_TITLE,
        "Nine Lanterns",
        1990,
        "Dream Pop",
        CoverColors { primary: Rgb::hex(0xec4a24), secondary: Rgb::hex(0x5650be) },
        named_tracks(&[
            ("Cherry Light on the Quay", 192.0),
            ("Pitch and Lull", 197.0),
            ("Glasswing Luck", 199.0),
            ("Fifty Small Clocks", 197.0),
            ("Harbour Lights, Slowly", 298.0),
            ("I Keep Your Weather", 222.0),
            ("Fotografika", 214.0),
            ("Wolves at the Ferry", 212.0),
            ("Road, River and Reel", 200.0),
            ("Frost-Fern Foxes in Midsummer Rain", 348.0),
        ]),
    ));
    // Names in other scripts, long names, names that start with punctuation.
    albums.push(album(
        NEXT_TITLE,
        "Северный маяк",
        2017,
        "Coldwave",
        CoverColors { primary: Rgb::hex(0x8f9aa3), secondary: Rgb::hex(0x4a5560) },
        named_tracks(&[
            ("тихий двор", 177.0),
            ("мосты", 168.0),
            ("люди в окнах", 179.0),
            ("поезд уходит", 189.0),
            ("серое утро", 211.0),
            ("прятки во дворе", 199.0),
            ("электричество", 215.0),
            ("тишина", 260.0),
            ("я ничего не помню", 193.0),
        ]),
    ));
    albums.push(album(
        "С той стороны окна",
        "Квартал тишины",
        2021,
        "Post-Punk",
        colors(&mut random),
        named_tracks(&[
            ("Первый снег", 201.0),
            ("Трамвай номер девять", 187.0),
            ("Ёлка на подоконнике", 174.0),
            ("Щёлк", 122.0),
            ("Объявление в подъезде", 240.0),
            ("Съёмная квартира", 215.0),
            ("До востребования", 263.0),
        ]),
    ));
    let pieces = tracks(&mut random, 8, 1);
    albums.push(album("夜の庭", "水無月アンサンブル", 2009, "Ambient", colors(&mut random), pieces));
    let pieces = tracks(&mut random, 11, 1);
    albums.push(album(
        "…And Then the Lights Went Out in the Reading Room",
        "Field Recorder Club",
        2003,
        "Slowcore",
        colors(&mut random),
        pieces,
    ));
    let pieces = tracks(&mut random, 9, 1);
    albums.push(album("“Honey” for the Bees", "Wren & Wire", 1977, "Folk", colors(&mut random), pieces));
    let pieces = tracks(&mut random, 24, 2);
    albums.push(album(
        "Hours at the Old Observatory (Live)",
        "Glass Harbour Choir",
        1998,
        "Art Rock",
        colors(&mut random),
        pieces,
    ));
    // A very long album: its track list must not cost anything off screen.
    let pieces = tracks(&mut random, 176, 4);
    albums.push(album("Hundred Seventy-Six Short Pieces", "Kiln", 2012, "Ambient", colors(&mut random), pieces));
    // Covers without colour: grey and nearly white.
    let pieces = tracks(&mut random, 10, 1);
    let grey = CoverColors { primary: Rgb::hex(0x9a9a9a), secondary: Rgb::hex(0x3c3c3c) };
    albums.push(album("Halftone", "Pale Kilometre", 1984, "Coldwave", grey, pieces));
    let pieces = tracks(&mut random, 12, 1);
    let white = CoverColors { primary: Rgb::hex(0xf4f1ea), secondary: Rgb::hex(0xd9d4c8) };
    albums.push(album("Heavy Snow", "Slow Vesper", 2015, "Ambient", white, pieces));

    albums.sort_by_key(Album::sort_key);
    albums
}

/// Made-up synced lyrics for the playing track.
pub fn lyrics() -> Vec<LyricLine> {
    const LINES: [&str; 30] = [
        "Lanterns on the water line",
        "Count the boats and call them mine",
        "",
        "We were only passing through",
        "Salt along the avenue",
        "Paper kites and copper wire",
        "Hold the evening one note higher",
        "You're the hinge of every door",
        "Thank the tide for coming back for more",
        "You're the slow and silver thread",
        "That will pull this old lighthouse down",
        "And I'll fold up like a paper crane",
        "You will seem more like the rain",
        "That same harbour, that same bell, yes",
        "You are the thread of silver coal",
        "That will pull this old lighthouse down",
        "",
        "Glasswing, glasswing, hold the light",
        "Carry me across the night",
        "Fifty clocks and none agree",
        "Every hour belongs to me",
        "Lanterns on the water line",
        "Count the boats and call them mine",
        "We were only passing through",
        "Только свет на той стороне",
        "Тихий берег снится мне",
        "",
        "Hold the evening one note higher",
        "Slowly, slowly, harbour lights",
        "Slowly now",
    ];
    LINES
        .iter()
        .enumerate()
        .map(|(index, text)| LyricLine { time: 14.0 + index as f32 * 10.6, text: (*text).into() })
        .collect()
}

/// A made-up waveform: an intro, verses, louder choruses and a fade.
pub fn waveform(seed: u64, count: usize) -> Vec<f32> {
    let mut random = Random(seed.wrapping_mul(977).wrapping_add(13));
    let sections: Vec<f32> = (0..9).map(|_| 0.45 + random.unit() * 0.5).collect();
    (0..count)
        .map(|index| {
            let t = index as f32 / count.max(1) as f32;
            let envelope = (t * 30.0).min(1.0) * ((1.0 - t) * 14.0).min(1.0);
            let section = sections[((t * sections.len() as f32) as usize).min(sections.len() - 1)];
            let ripple = 0.82 + 0.18 * (t * 190.0).sin();
            (envelope * section * ripple * (0.8 + random.unit() * 0.28)).clamp(0.0, 1.0)
        })
        .collect()
}

/// Spectrum levels for a moment of a made-up track: a falling slope that breathes
/// with the loudness of the waveform.
pub fn spectrum(position: f32, loudness: f32, bars: usize) -> Vec<f32> {
    (0..bars)
        .map(|bar| {
            let x = bar as f32 / bars.max(2) as f32;
            let slope = 0.95 - 0.55 * x;
            let beat = 0.5 + 0.5 * (position * (5.2 + bar as f32 * 1.7) + bar as f32 * 2.1).sin();
            let shimmer = 0.5 + 0.5 * (position * 13.0 + bar as f32 * 0.9).cos();
            (slope * loudness.sqrt() * (0.45 + 0.4 * beat + 0.15 * shimmer)).clamp(0.0, 1.0)
        })
        .collect()
}
