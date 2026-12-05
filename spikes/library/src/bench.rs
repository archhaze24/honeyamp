//! Typing simulation: every prefix of every query is searched, as a search box would do on
//! each keystroke, and the latency distribution is reported.

use std::time::{Duration, Instant};

use crate::fold::{en_to_ru, ru_to_en};
use crate::model::{Library, LyricsStore};
use crate::search::{Query, SearchIndex};

/// Budgets from the plan, per keystroke at 100 thousand tracks.
pub const NAMES_BUDGET: Duration = Duration::from_millis(5);
pub const LYRICS_BUDGET: Duration = Duration::from_millis(30);

/// Queries that need no knowledge of the library.
const BUILT_IN: [&str; 12] = [
    "sonic youth",
    "ыщтшс нщгер",
    "sigur ros",
    "fcbjag",
    "loveless",
    "the",
    "zzqxjk",
    "i love you",
    "ш дщму нщг",
    "in the rain",
    "never",
    "я не",
];

fn evenly<T>(items: &[T], count: usize) -> impl Iterator<Item = &T> {
    let step = (items.len() / count.max(1)).max(1);
    items.iter().step_by(step).take(count)
}

fn clip_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn other_layout(s: &str) -> Option<String> {
    ru_to_en(s).or_else(|| en_to_ru(s))
}

/// Builds the query set: the built-in ones plus names and lyric phrases sampled from the
/// library, some of them as acronyms and some typed on the wrong layout.
pub fn queries(lib: &Library, lyrics: &LyricsStore) -> Vec<String> {
    let mut out: Vec<String> = BUILT_IN.iter().map(|q| q.to_string()).collect();
    let mut add = |q: String| {
        let q = q.trim().to_string();
        if q.chars().count() >= 3 && !out.contains(&q) {
            out.push(q);
        }
    };

    for album in evenly(&lib.albums, 12) {
        add(clip_chars(&album.title.to_lowercase(), 24));
    }
    let long_titles: Vec<&str> =
        lib.albums.iter().map(|a| a.title.as_str()).filter(|t| t.split_whitespace().count() >= 4).collect();
    for title in evenly(&long_titles, 4) {
        let acronym: String = title
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .flat_map(char::to_lowercase)
            .filter(|c| c.is_alphanumeric())
            .collect();
        add(acronym);
    }
    for artist in evenly(&lib.artists, 8) {
        add(clip_chars(&artist.name.to_lowercase(), 24));
    }
    for artist in evenly(&lib.artists, 4).skip(1) {
        if let Some(wrong) = other_layout(&artist.name.to_lowercase()) {
            add(clip_chars(&wrong, 24));
        }
    }
    for track in evenly(&lib.tracks, 8) {
        add(clip_chars(&track.title.to_lowercase(), 24));
    }

    let lines: Vec<&str> = lyrics
        .tracks
        .iter()
        .flat_map(|t| t.lines.get(t.lines.len() / 2))
        .map(|l| l.text.as_str())
        .filter(|t| t.chars().count() >= 12)
        .collect();
    for (i, line) in evenly(&lines, 16).enumerate() {
        let phrase: Vec<&str> = line.split_whitespace().take(4).collect();
        let phrase = clip_chars(&phrase.join(" ").to_lowercase(), 28);
        if i % 8 == 7 {
            if let Some(wrong) = other_layout(&phrase) {
                add(wrong);
                continue;
            }
        }
        add(phrase);
    }
    out
}

#[derive(Clone, Copy)]
struct Sample {
    time: Duration,
    query: u32,
    /// Prefix length in characters.
    len: u32,
}

#[derive(Default)]
pub struct Samples {
    /// One entry per keystroke: the median of its runs.
    items: Vec<Sample>,
    /// The slowest single run of any keystroke.
    worst_run: Duration,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

impl Samples {
    fn sorted(&self) -> Vec<Sample> {
        let mut v = self.items.clone();
        v.sort_by_key(|s| s.time);
        v
    }

    fn percentile(sorted: &[Sample], p: f64) -> Duration {
        if sorted.is_empty() {
            return Duration::ZERO;
        }
        let i = ((sorted.len() as f64 * p).ceil() as usize).clamp(1, sorted.len()) - 1;
        sorted[i].time
    }

    /// One line: sample count, percentiles, share over budget and the slowest prefix.
    pub fn summary(&self, queries: &[String], budget: Duration) -> String {
        let sorted = self.sorted();
        let Some(worst) = sorted.last() else {
            return "no samples".to_string();
        };
        let over = sorted.iter().filter(|s| s.time > budget).count();
        let worst_prefix: String = queries[worst.query as usize].chars().take(worst.len as usize).collect();
        format!(
            "p50 {:>6.3}  p90 {:>6.3}  p99 {:>6.3}  max {:>6.3} ms; slowest single run {:>7.3} ms; over the {:.0} ms budget: {} of {} keystrokes; slowest: {:?}",
            ms(Self::percentile(&sorted, 0.50)),
            ms(Self::percentile(&sorted, 0.90)),
            ms(Self::percentile(&sorted, 0.99)),
            ms(worst.time),
            ms(self.worst_run),
            ms(budget),
            over,
            sorted.len(),
            worst_prefix,
        )
    }

    /// Worst latency by prefix length: 1, 2, 3 and 4 or more characters.
    pub fn by_prefix_length(&self) -> String {
        let mut worst = [Duration::ZERO; 4];
        let mut median: [Vec<Duration>; 4] = Default::default();
        for s in &self.items {
            let slot = (s.len as usize).clamp(1, 4) - 1;
            worst[slot] = worst[slot].max(s.time);
            median[slot].push(s.time);
        }
        let labels = ["1 char", "2 chars", "3 chars", "4+ chars"];
        let mut parts = Vec::new();
        for (i, label) in labels.iter().enumerate() {
            median[i].sort();
            let mid = median[i].get(median[i].len() / 2).copied().unwrap_or_default();
            parts.push(format!("{label}: p50 {:.3} / max {:.3} ms", ms(mid), ms(worst[i])));
        }
        parts.join("; ")
    }
}

pub struct TypingResult {
    pub names: Samples,
    pub lyrics: Samples,
}

/// Types every query character by character, `rounds` times, timing the name search and
/// the lyric search of each prefix separately. Query preparation is part of both timings.
///
/// The machine is shared, so a single run can be delayed by somebody else's work. Each
/// keystroke therefore counts with the median of its `rounds` runs; the slowest single run
/// is reported next to the percentiles.
pub fn simulate_typing(
    index: &SearchIndex,
    queries: &[String],
    rounds: usize,
    limit: usize,
    use_masks: bool,
) -> TypingResult {
    let prepare = |text: &str| {
        let mut query = Query::new(text);
        query.use_masks = use_masks;
        query
    };
    // Warm-up: thread-local matchers, caches.
    for q in queries {
        let query = prepare(q);
        std::hint::black_box(index.names.search(&query, limit));
        std::hint::black_box(index.lyrics.search(&query, limit));
    }
    // Every keystroke of every query, in typing order.
    let keystrokes: Vec<(u32, u32, &str)> = queries
        .iter()
        .enumerate()
        .flat_map(|(qi, q)| {
            q.char_indices().enumerate().map(move |(n, (i, c))| (qi as u32, n as u32 + 1, &q[..i + c.len_utf8()]))
        })
        .collect();
    let mut names: Vec<Vec<Duration>> = vec![Vec::with_capacity(rounds); keystrokes.len()];
    let mut lyrics: Vec<Vec<Duration>> = vec![Vec::with_capacity(rounds); keystrokes.len()];
    for _ in 0..rounds.max(1) {
        for (k, &(_, _, prefix)) in keystrokes.iter().enumerate() {
            let t = Instant::now();
            let query = prepare(prefix);
            std::hint::black_box(index.names.search(&query, limit));
            names[k].push(t.elapsed());

            let t = Instant::now();
            let query = prepare(prefix);
            if !query.is_empty() {
                std::hint::black_box(index.lyrics.search(&query, limit));
            }
            lyrics[k].push(t.elapsed());
        }
    }
    let collect = |mut runs: Vec<Vec<Duration>>| {
        let mut samples = Samples::default();
        for (k, times) in runs.iter_mut().enumerate() {
            times.sort();
            samples.worst_run = samples.worst_run.max(times[times.len() - 1]);
            samples.items.push(Sample { time: times[times.len() / 2], query: keystrokes[k].0, len: keystrokes[k].1 });
        }
        samples
    };
    TypingResult { names: collect(names), lyrics: collect(lyrics) }
}
