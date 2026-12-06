//! Latency benchmark: types queries character by character against a generated library.
//!
//! The library is generated from a fixed seed, so two runs search the same data. Every
//! prefix of every query is searched, as a search field does on each keystroke; names and
//! lyrics are timed separately. Each keystroke counts with the median of its rounds,
//! because one run can always be delayed by something else on the machine; the slowest
//! single run is printed next to the percentiles.
//!
//! ```sh
//! cargo run --release --example typing_bench
//! cargo run --release --example typing_bench -- --tracks 100000 --threads 4 --rounds 9
//! ```
//!
//! Options: `--tracks A,B` library sizes (default `12000,100000`), `--threads A,B` thread
//! counts (default `10,4,1`), `--rounds N` repetitions of the typing (default 5),
//! `--limit N` results per section (default 20), `--query TEXT` (repeatable) to type your
//! own queries instead of the generated set.
//!
//! Budgets per keystroke at 100 000 tracks: 5 ms for names, 30 ms for lyrics.

use std::alloc::{GlobalAlloc, Layout, System};
use std::error::Error;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use honeyamp_search::{Cancel, Item, Kind, Query, SearchEngine, SearchOptions, TrackLyrics};

const NAMES_BUDGET: Duration = Duration::from_millis(5);
const LYRICS_BUDGET: Duration = Duration::from_millis(30);

/// Counts heap allocations, to show that a keystroke does not cause a storm of them.
struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call is forwarded unchanged to the system allocator; the counter is a
// side effect that touches no allocator state.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller upholds the contract of `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: `pointer` came from `System.alloc` with the same layout.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: `pointer` came from this allocator with `layout`; the caller upholds the rest.
        unsafe { System.realloc(pointer, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

// ---------------------------------------------------------------------------------------
// Generated library
// ---------------------------------------------------------------------------------------

/// SplitMix64: small, fast and the same on every platform.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// An index below `n`, small ones far more often: common words stay common.
    fn skewed(&mut self, n: usize) -> usize {
        let u = self.unit();
        ((u * u * u) * n as f64) as usize % n.max(1)
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const COMMON: &str = "the of a in to and you i me my love night day time light dark all on is it for with no one \
    we are not be this that your heart sun moon life world blue black white red dream song home away never again \
    alone down up out into from summer winter rain fire water sky stars end last first new old little big long way \
    back girl boy man come go gone good bad dead live run fall rise sleep dance cry eyes hands river sea ocean city \
    road house door window room morning evening tonight forever nothing everything something here there now when where \
    what why how who if so but or as at by was were will can just like more still only over under after before until \
    through between waltz blues ballad theme reprise interlude intro outro part two three hundred thousand years days \
    golden silver broken empty silent quiet lost found young wild sweet cold warm slow fast soft loud paper glass stone \
    wind snow ghost angel devil king queen god soul mind body blood bones ashes dust shadow mirror garden flowers tree";

const RUSSIAN: &str = "и в не на я ты мы он она это как все день ночь свет тень дом город море небо звезда солнце луна \
    любовь сердце мир время жизнь смерть сон дорога река ветер дождь снег огонь вода зима лето весна осень утро вечер \
    один одна никто никогда всегда снова опять здесь там когда если только еще уже мой твой наш белый черный красный \
    тихий долгий последний первый новый старый песня танец голос слово имя рука глаза душа кровь пепел зеркало сад \
    птица поезд окно дверь улица письмо память тишина пустота холод тепло завтра вчера сегодня навсегда";

const ONSETS: [&str; 26] = [
    "b", "br", "c", "ch", "d", "dr", "f", "fl", "g", "gr", "h", "j", "k", "l", "m", "n", "p", "pl", "r", "s", "sh",
    "st", "t", "tr", "v", "w",
];
const NUCLEI: [&str; 12] = ["a", "e", "i", "o", "u", "ai", "ea", "ee", "io", "oo", "ou", "y"];
const CODAS: [&str; 16] = ["", "", "", "l", "m", "n", "r", "s", "t", "ck", "nd", "ng", "rd", "rn", "st", "x"];
const RU_ONSETS: [&str; 22] =
    ["б", "в", "г", "д", "ж", "з", "к", "л", "м", "н", "п", "р", "с", "т", "ф", "х", "ц", "ч", "ш", "щ", "ст", "пр"];
const RU_NUCLEI: [&str; 10] = ["а", "е", "и", "о", "у", "ы", "э", "ю", "я", "ё"];
const RU_CODAS: [&str; 12] = ["", "", "", "й", "л", "м", "н", "р", "с", "т", "ть", "к"];
const KANA: [&str; 20] = [
    "か", "き", "く", "さ", "し", "た", "な", "の", "は", "ひ", "ま", "み", "ゆ", "り", "る", "ア", "ガ", "ラ", "ス",
    "光",
];

fn invented(rng: &mut Rng, onsets: &[&str], nuclei: &[&str], codas: &[&str]) -> String {
    let mut word = String::new();
    for _ in 0..1 + rng.below(3) {
        word.push_str(rng.pick(onsets));
        word.push_str(rng.pick(nuclei));
    }
    word.push_str(rng.pick(codas));
    word
}

/// The vocabulary names and lyrics are made of.
struct Words {
    common: Vec<&'static str>,
    invented: Vec<String>,
    russian: Vec<&'static str>,
    russian_invented: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Script {
    Latin,
    Cyrillic,
    Japanese,
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

impl Words {
    fn new(rng: &mut Rng) -> Words {
        Words {
            common: COMMON.split_whitespace().collect(),
            invented: (0..6000).map(|_| invented(rng, &ONSETS, &NUCLEI, &CODAS)).collect(),
            russian: RUSSIAN.split_whitespace().collect(),
            russian_invented: (0..2500).map(|_| invented(rng, &RU_ONSETS, &RU_NUCLEI, &RU_CODAS)).collect(),
        }
    }

    fn word(&self, rng: &mut Rng, script: Script, common_percent: u64) -> String {
        match script {
            Script::Latin if rng.chance(common_percent) => self.common[rng.skewed(self.common.len())].to_string(),
            Script::Latin => self.invented[rng.skewed(self.invented.len())].clone(),
            Script::Cyrillic if rng.chance(common_percent) => self.russian[rng.skewed(self.russian.len())].to_string(),
            Script::Cyrillic => self.russian_invented[rng.skewed(self.russian_invented.len())].clone(),
            Script::Japanese => (0..2 + rng.below(4)).map(|_| rng.pick(&KANA)).collect(),
        }
    }

    /// A title-like name with the punctuation and accents real names have.
    fn name(&self, rng: &mut Rng, script: Script, common_percent: u64) -> String {
        let count = [1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 4, 4, 5, 6][rng.below(14)];
        let mut words: Vec<String> = (0..count).map(|_| capitalized(&self.word(rng, script, common_percent))).collect();
        match rng.below(40) {
            0 => words.push("(Live)".to_string()),
            1 => words.push("Pt. 2".to_string()),
            2 if count > 1 => words.insert(1, "&".to_string()),
            3 => words[0] = words[0].replace('o', "ö").replace('e', "é"),
            4 => words[0].push_str("'s"),
            5 if count > 1 => words[0].push(','),
            _ => {}
        }
        words.join(" ")
    }

    fn line(&self, rng: &mut Rng, script: Script) -> String {
        let count = 3 + rng.below(7);
        let mut line = (0..count).map(|_| self.word(rng, script, 78)).collect::<Vec<_>>().join(" ");
        if rng.chance(30) {
            line.push(',');
        }
        capitalized(&line)
    }
}

struct Album {
    title: String,
    artist: usize,
    year: u16,
    genres: Vec<usize>,
    popularity: f32,
}

struct Track {
    title: String,
    album: usize,
    popularity: f32,
    lyrics: Vec<(u32, String)>,
}

struct Library {
    genres: Vec<String>,
    artists: Vec<String>,
    albums: Vec<Album>,
    tracks: Vec<Track>,
}

/// Generates a library of about `target` tracks: around 12 tracks per album and 2.4 albums
/// per artist, two thirds of the tracks with about forty lines of lyrics.
fn generate(target: usize) -> Library {
    let mut rng = Rng(0x686f_6e65_7961_6d70);
    let words = Words::new(&mut rng);
    let genres: Vec<String> = (0..48)
        .map(|n| match n % 4 {
            0 => format!("{} Rock", capitalized(&words.invented[n])),
            1 => format!("Post-{}", capitalized(&words.invented[n])),
            2 => capitalized(&words.invented[n]),
            _ => format!("{} Pop", capitalized(&words.invented[n])),
        })
        .collect();
    let mut library = Library { genres, artists: Vec::new(), albums: Vec::new(), tracks: Vec::new() };
    while library.tracks.len() < target {
        let script = match rng.below(100) {
            0..=7 => Script::Cyrillic,
            8 => Script::Japanese,
            _ => Script::Latin,
        };
        let artist = library.artists.len();
        let mut name = words.name(&mut rng, script, 35);
        if script == Script::Latin && rng.chance(12) {
            name = format!("The {name}");
        }
        library.artists.push(name);
        let artist_genres: Vec<usize> = (0..1 + rng.below(3)).map(|_| rng.skewed(library.genres.len())).collect();
        for _ in 0..1 + rng.skewed(8) {
            let album = library.albums.len();
            let popularity = rng.unit().powi(4) as f32;
            library.albums.push(Album {
                title: words.name(&mut rng, script, 55),
                artist,
                year: 1965 + rng.below(61) as u16,
                genres: artist_genres.clone(),
                popularity,
            });
            for _ in 0..6 + rng.below(13) {
                let mut lyrics = Vec::new();
                if rng.chance(66) {
                    let chorus: Vec<String> = (0..4).map(|_| words.line(&mut rng, script)).collect();
                    let mut time = 8_000;
                    for verse in 0..3 {
                        for _ in 0..6 + rng.below(8) {
                            lyrics.push((time, words.line(&mut rng, script)));
                            time += 2_000 + rng.below(4_000) as u32;
                        }
                        if verse < 2 || rng.chance(50) {
                            for line in &chorus {
                                lyrics.push((time, line.clone()));
                                time += 3_000;
                            }
                        }
                    }
                }
                library.tracks.push(Track {
                    title: words.name(&mut rng, script, 60),
                    album,
                    popularity: (popularity * rng.unit() as f32).min(1.0),
                    lyrics,
                });
            }
        }
    }
    library
}

// ---------------------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Plain,
    Initials,
    Layout,
    Typo,
    Translit,
    Filter,
    Miss,
    Lyric,
}

const CLASSES: [Class; 8] = [
    Class::Plain,
    Class::Initials,
    Class::Layout,
    Class::Typo,
    Class::Translit,
    Class::Filter,
    Class::Miss,
    Class::Lyric,
];

const US: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбю";

/// The same key presses on the other layout.
fn other_layout(text: &str) -> String {
    text.chars()
        .map(|c| {
            if let Some(at) = US.chars().position(|us| us == c) {
                RU.chars().nth(at).unwrap_or(c)
            } else if let Some(at) = RU.chars().position(|ru| ru == c) {
                US.chars().nth(at).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

fn romanized(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let latin = match c {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' | 'э' | 'ё' => "e",
            'ж' => "zh",
            'з' => "z",
            'и' => "i",
            'й' | 'ы' => "y",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "kh",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "shch",
            'ъ' | 'ь' => "",
            'ю' => "yu",
            'я' => "ya",
            _ => {
                out.push(c);
                ""
            }
        };
        out.push_str(latin);
    }
    out
}

/// Swaps two neighbouring letters in the middle of the longest word.
fn with_typo(text: &str) -> Option<String> {
    let longest = text.split(' ').max_by_key(|word| word.chars().count())?;
    let mut chars: Vec<char> = longest.chars().collect();
    if chars.len() < 5 {
        return None;
    }
    let middle = chars.len() / 2;
    if chars[middle] == chars[middle + 1] {
        chars.remove(middle);
    } else {
        chars.swap(middle, middle + 1);
    }
    Some(text.replacen(longest, &chars.into_iter().collect::<String>(), 1))
}

fn evenly<T>(items: &[T], count: usize) -> impl Iterator<Item = &T> {
    let step = (items.len() / count.max(1)).max(1);
    items.iter().step_by(step).take(count)
}

fn clipped(text: &str) -> String {
    text.to_lowercase().chars().take(24).collect::<String>().trim().to_string()
}

fn queries(library: &Library) -> Vec<(Class, String)> {
    let mut out: Vec<(Class, String)> = Vec::new();
    let mut add = |class: Class, text: String| {
        if text.chars().count() >= 2 && !out.iter().any(|known| known.1 == text) {
            out.push((class, text));
        }
    };
    for text in ["the", "love", "a", "night and day", "in the rain", "you and me", "ночь", "я не"] {
        add(Class::Plain, text.to_string());
    }
    for text in ["zzqxjk", "qqqq wwww", "xvbnmk lpoiu", "ъъыыээ"] {
        add(Class::Miss, text.to_string());
    }
    for text in ["year:1997", "year:1990-1999 love", "genre:rock the", "artist:the night"] {
        add(Class::Filter, text.to_string());
    }
    let cyrillic = |text: &str| text.chars().any(|c| ('а'..='я').contains(&c));
    let titles: Vec<&String> = library.albums.iter().map(|album| &album.title).collect();
    let track_titles: Vec<&String> = library.tracks.iter().map(|track| &track.title).collect();
    let artists: Vec<&String> = library.artists.iter().collect();

    for title in evenly(&titles, 12) {
        add(Class::Plain, clipped(title));
    }
    for artist in evenly(&artists, 8) {
        add(Class::Plain, clipped(artist));
    }
    for title in evenly(&track_titles, 8) {
        add(Class::Plain, clipped(title));
    }
    // An artist together with a word of one of its albums.
    for album in evenly(&library.albums, 6) {
        let word = album.title.split(' ').next().unwrap_or_default();
        add(Class::Plain, clipped(&format!("{} {word}", library.artists[album.artist])));
    }
    let long: Vec<&String> =
        titles.iter().copied().filter(|title| title.is_ascii() && title.split(' ').count() >= 4).collect();
    for title in evenly(&long, 6) {
        let initials: String =
            title.split(' ').filter_map(|word| word.chars().next()).filter(|c| c.is_alphanumeric()).collect();
        add(Class::Initials, initials.to_lowercase());
    }
    let latin_artists: Vec<&String> = artists.iter().copied().filter(|artist| artist.is_ascii()).collect();
    for artist in evenly(&latin_artists, 6) {
        add(Class::Layout, other_layout(&clipped(artist)));
        if let Some(typo) = with_typo(&clipped(artist)) {
            add(Class::Typo, typo);
        }
    }
    let latin_titles: Vec<&String> = titles.iter().copied().filter(|title| title.is_ascii()).collect();
    for title in evenly(&latin_titles, 6).skip(1) {
        if let Some(typo) = with_typo(&clipped(title)) {
            add(Class::Typo, typo);
        }
    }
    let cyrillic_titles: Vec<&String> = titles.iter().copied().filter(|title| cyrillic(title)).collect();
    for title in evenly(&cyrillic_titles, 6) {
        add(Class::Translit, romanized(&clipped(title)));
        add(Class::Layout, other_layout(&clipped(title)));
    }
    let lines: Vec<&String> = library
        .tracks
        .iter()
        .filter_map(|track| track.lyrics.get(track.lyrics.len() / 2))
        .map(|line| &line.1)
        .collect();
    for (n, line) in evenly(&lines, 16).enumerate() {
        let phrase = clipped(&line.split(' ').take(4).collect::<Vec<_>>().join(" "));
        add(Class::Lyric, if n % 8 == 7 { other_layout(&phrase) } else { phrase });
    }
    out
}

// ---------------------------------------------------------------------------------------
// Measurement
// ---------------------------------------------------------------------------------------

struct Keystroke {
    class: Class,
    query: usize,
    chars: usize,
    names: Vec<Duration>,
    lyrics: Vec<Duration>,
    names_allocations: u64,
    lyrics_allocations: u64,
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

fn median(times: &[Duration]) -> Duration {
    let mut sorted = times.to_vec();
    sorted.sort();
    sorted[sorted.len() / 2]
}

fn percentile(sorted: &[Duration], share: f64) -> Duration {
    let at = ((sorted.len() as f64 * share).ceil() as usize).clamp(1, sorted.len()) - 1;
    sorted[at]
}

fn report(label: &str, keystrokes: &[Keystroke], queries: &[(Class, String)], budget: Duration, lyrics: bool) {
    let times = |key: &Keystroke| if lyrics { median(&key.lyrics) } else { median(&key.names) };
    let mut medians: Vec<Duration> = keystrokes.iter().map(times).collect();
    medians.sort();
    let Some(slowest) = keystrokes.iter().max_by_key(|key| times(key)) else { return };
    let worst_run = keystrokes
        .iter()
        .flat_map(|key| if lyrics { &key.lyrics } else { &key.names })
        .max()
        .copied()
        .unwrap_or_default();
    let prefix: String = queries[slowest.query].1.chars().take(slowest.chars).collect();
    let over = medians.iter().filter(|time| **time > budget).count();
    println!(
        "  {label:<7} p50 {:>6.3}  p90 {:>6.3}  p99 {:>6.3}  max {:>6.3} ms   slowest single run {:>6.3} ms   over {} ms: {} of {}   slowest: {prefix:?}",
        ms(percentile(&medians, 0.50)),
        ms(percentile(&medians, 0.90)),
        ms(percentile(&medians, 0.99)),
        ms(times(slowest)),
        ms(worst_run),
        budget.as_millis(),
        over,
        medians.len(),
    );
}

fn bench(engine: &SearchEngine, queries: &[(Class, String)], rounds: usize, limit: usize) {
    let options = SearchOptions { limit, ..SearchOptions::default() };
    let cancel = Cancel::new();
    let mut keystrokes: Vec<Keystroke> = Vec::new();
    for (number, (class, text)) in queries.iter().enumerate() {
        for chars in 1..=text.chars().count() {
            keystrokes.push(Keystroke {
                class: *class,
                query: number,
                chars,
                names: Vec::with_capacity(rounds),
                lyrics: Vec::with_capacity(rounds),
                names_allocations: 0,
                lyrics_allocations: 0,
            });
        }
    }
    // One untimed round warms the threads and their working memory.
    for round in 0..=rounds {
        for key in &mut keystrokes {
            let prefix: String = queries[key.query].1.chars().take(key.chars).collect();

            let before = ALLOCATIONS.load(Ordering::Relaxed);
            let started = Instant::now();
            let query = Query::parse(&prefix);
            let names = engine.search_names(&query, &options, &cancel);
            let elapsed = started.elapsed();
            let names_allocations = ALLOCATIONS.load(Ordering::Relaxed) - before;
            std::hint::black_box(&names);
            drop(names);
            drop(query);

            let before = ALLOCATIONS.load(Ordering::Relaxed);
            let started = Instant::now();
            let query = Query::parse(&prefix);
            let lyrics = engine.search_lyrics(&query, &options, &cancel);
            let lyrics_elapsed = started.elapsed();
            let lyrics_allocations = ALLOCATIONS.load(Ordering::Relaxed) - before;
            std::hint::black_box(&lyrics);

            if round > 0 {
                key.names.push(elapsed);
                key.lyrics.push(lyrics_elapsed);
                key.names_allocations = key.names_allocations.max(names_allocations);
                key.lyrics_allocations = key.lyrics_allocations.max(lyrics_allocations);
            }
        }
    }
    report("names", &keystrokes, queries, NAMES_BUDGET, false);
    report("lyrics", &keystrokes, queries, LYRICS_BUDGET, true);

    let mut by_length = String::new();
    for (label, range) in [("1", 1..=1), ("2", 2..=2), ("3", 3..=3), ("4+", 4..=usize::MAX)] {
        let worst = |lyrics: bool| {
            keystrokes
                .iter()
                .filter(|key| range.contains(&key.chars))
                .map(|key| median(if lyrics { &key.lyrics } else { &key.names }))
                .max()
                .unwrap_or_default()
        };
        by_length.push_str(&format!("  {label} chars {:.2}/{:.2}", ms(worst(false)), ms(worst(true))));
    }
    println!("  max by query length, names/lyrics ms:{by_length}");
    let mut by_class = String::new();
    for class in CLASSES {
        let of_class: Vec<&Keystroke> = keystrokes.iter().filter(|key| key.class == class).collect();
        let worst = |lyrics: bool| {
            of_class.iter().map(|key| median(if lyrics { &key.lyrics } else { &key.names })).max().unwrap_or_default()
        };
        by_class.push_str(&format!("  {class:?} {:.2}/{:.2}", ms(worst(false)), ms(worst(true))));
    }
    println!("  max by kind of query, names/lyrics ms:{by_class}");
    let count = keystrokes.len().max(1) as u64;
    let total = |pick: fn(&Keystroke) -> u64| keystrokes.iter().map(pick).sum::<u64>() / count;
    let most = |pick: fn(&Keystroke) -> u64| keystrokes.iter().map(pick).max().unwrap_or(0);
    println!(
        "  heap allocations per keystroke: names average {} / most {}, lyrics average {} / most {}",
        total(|key| key.names_allocations),
        most(|key| key.names_allocations),
        total(|key| key.lyrics_allocations),
        most(|key| key.lyrics_allocations),
    );
}

fn numbers(text: &str) -> Result<Vec<usize>, Box<dyn Error>> {
    text.split(',').map(|part| part.trim().parse::<usize>().map_err(Into::into)).collect()
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut sizes = vec![12_000, 100_000];
    let mut thread_counts = vec![10, 4, 1];
    let mut rounds = 5;
    let mut limit = 20;
    let mut own_queries: Vec<(Class, String)> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--tracks" => sizes = numbers(&value()?)?,
            "--threads" => thread_counts = numbers(&value()?)?,
            "--rounds" => rounds = value()?.parse::<usize>()?.max(1),
            "--limit" => limit = value()?.parse()?,
            "--query" => own_queries.push((Class::Plain, value()?)),
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }
    let cores = std::thread::available_parallelism().map_or(1, |count| count.get());
    println!("{cores} cores; each keystroke counts with the median of {rounds} rounds");

    for size in sizes {
        let started = Instant::now();
        let library = generate(size);
        let line_count: usize = library.tracks.iter().map(|track| track.lyrics.len()).sum();
        println!(
            "\n== {} tracks, {} albums, {} artists, {} lyric lines (generated in {:.1?})",
            library.tracks.len(),
            library.albums.len(),
            library.artists.len(),
            line_count,
            started.elapsed()
        );

        let album_genres: Vec<Vec<&str>> = library
            .albums
            .iter()
            .map(|album| album.genres.iter().map(|genre| library.genres[*genre].as_str()).collect())
            .collect();
        let mut items: Vec<Item<'_>> = Vec::with_capacity(library.tracks.len() + library.albums.len() * 2);
        for (id, artist) in library.artists.iter().enumerate() {
            items.push(Item::new(Kind::Artist, id as u64, artist));
        }
        for (id, album) in library.albums.iter().enumerate() {
            items.push(Item {
                artist: Some(&library.artists[album.artist]),
                year: Some(album.year),
                genres: &album_genres[id],
                popularity: album.popularity,
                ..Item::new(Kind::Album, id as u64, &album.title)
            });
        }
        for (id, track) in library.tracks.iter().enumerate() {
            let album = &library.albums[track.album];
            items.push(Item {
                artist: Some(&library.artists[album.artist]),
                album: Some(&album.title),
                year: Some(album.year),
                genres: &album_genres[track.album],
                popularity: track.popularity,
                ..Item::new(Kind::Track, id as u64, &track.title)
            });
        }
        let lyrics: Vec<TrackLyrics<'_, String>> = library
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| !track.lyrics.is_empty())
            .map(|(id, track)| TrackLyrics { track: id as u64, lines: &track.lyrics, popularity: track.popularity })
            .collect();
        let queries = if own_queries.is_empty() { queries(&library) } else { own_queries.clone() };
        let keystrokes: usize = queries.iter().map(|query| query.1.chars().count()).sum();
        println!("{} queries, {keystrokes} keystrokes", queries.len());

        for &threads in &thread_counts {
            let engine = SearchEngine::new(threads)?;
            let mut names_times = Vec::new();
            let mut lyrics_times = Vec::new();
            for _ in 0..3 {
                let started = Instant::now();
                let names = engine.build_names(&items)?;
                names_times.push(started.elapsed());
                let started = Instant::now();
                let lyric_index = engine.build_lyrics(&lyrics)?;
                lyrics_times.push(started.elapsed());
                engine.set_snapshot(names, lyric_index);
            }
            println!(
                "{threads} threads: index built in {:.1} ms (names, {:.1} MiB) and {:.1} ms (lyrics, {:.1} MiB, {} distinct lines)",
                ms(median(&names_times)),
                engine.names().heap_bytes() as f64 / 1048576.0,
                ms(median(&lyrics_times)),
                engine.lyrics().heap_bytes() as f64 / 1048576.0,
                engine.lyrics().line_count(),
            );
            bench(&engine, &queries, rounds, limit);
        }
    }
    Ok(())
}
