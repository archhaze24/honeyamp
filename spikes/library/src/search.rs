//! Search over the in-memory model.
//!
//! Names (albums, artists, tracks) go through nucleo's fuzzy matcher over pre-folded
//! haystacks. Lyrics are one folded byte buffer, scanned for substrings line by line.
//! Every query is searched in each of its [`query_variants`] (as typed, other layout).

use std::cell::RefCell;
use std::collections::HashSet;
use std::time::{Duration, Instant};

use memchr::memmem;
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32String};
use rayon::prelude::*;

use crate::fold::{fold, fold_into, query_variants};
use crate::model::{Library, LyricsStore};

/// Items per parallel work unit for name matching.
const NAME_CHUNK: usize = 2048;
/// Bytes per parallel work unit for the lyric scan.
const LYRIC_CHUNK: usize = 256 * 1024;
/// Added when the match is in the item's own name rather than in "name + artist".
const PRIMARY_BONUS: u32 = 24;
/// Added when the folded name equals the folded query.
const EXACT_BONUS: u32 = 60;
/// Default cut-off for scattered matches, in percent of the perfect score. A subsequence
/// match earns most of its score just for finding the letters: on the real library, letters
/// scattered over a long name reached 50-69% for queries of two words and more, while
/// acronyms and abbreviations reached 80% and more. Queries of three or four letters still
/// collect unrelated names at 70-78%; only ranking helps there.
pub const MIN_QUALITY: u32 = 70;

thread_local! {
    static MATCHER: RefCell<Matcher> = RefCell::new(Matcher::new(Config::DEFAULT));
}

/// One searchable list of names.
#[derive(Default)]
pub struct Section {
    /// The item's own folded name.
    primary: Vec<Utf32String>,
    /// A longer folded haystack with context (album + artist); empty when there is none.
    secondary: Vec<Utf32String>,
    /// Which characters occur in the item's haystacks, see [`char_bit`].
    mask: Vec<u64>,
    /// The secondary haystack starts with the primary one, so a query that does not match
    /// the secondary cannot match the primary.
    secondary_contains_primary: bool,
    /// How many words a query needs before the secondary haystack is consulted. Tracks use
    /// 2: one word must be in the title, or every track of a matching artist would show up
    /// (the artist and the albums are listed in their own sections anyway).
    context_from_words: usize,
}

/// Maps a folded character to one of 64 bits: a letter and a digit each have their own,
/// everything beyond ASCII shares the remaining 28. A query can only match an item whose
/// mask has every bit of the query's mask, which rejects most items without calling the
/// matcher.
fn char_bit(c: char) -> u64 {
    let bit = match c {
        'a'..='z' => c as u32 - 'a' as u32,
        '0'..='9' => 26 + c as u32 - '0' as u32,
        ' ' => return 0,
        _ => 36 + c as u32 % 28,
    };
    1 << bit
}

fn mask_of(chars: impl Iterator<Item = char>) -> u64 {
    chars.fold(0, |mask, c| mask | char_bit(c))
}

impl Section {
    fn new(
        (primary, secondary): (Vec<Utf32String>, Vec<Utf32String>),
        secondary_contains_primary: bool,
        context_from_words: usize,
    ) -> Section {
        let mask = primary
            .par_iter()
            .zip(&secondary)
            .with_min_len(1024)
            .map(|(p, s)| mask_of(p.slice(..).chars()) | mask_of(s.slice(..).chars()))
            .collect();
        Section { primary, secondary, mask, secondary_contains_primary, context_from_words }
    }

    pub fn len(&self) -> usize {
        self.primary.len()
    }

    fn heap_bytes(&self) -> usize {
        let size = |s: &Utf32String| match s {
            Utf32String::Ascii(b) => b.len(),
            Utf32String::Unicode(c) => c.len() * 4,
        };
        let structs = (self.primary.capacity() + self.secondary.capacity()) * std::mem::size_of::<Utf32String>()
            + self.mask.capacity() * 8;
        structs + self.primary.iter().chain(&self.secondary).map(size).sum::<usize>()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameHit {
    pub index: u32,
    pub score: u32,
    /// The matcher's score as a percentage of what the query scores against itself.
    pub quality: u8,
    /// Length of the matched name, the tie-breaker (shorter first).
    len: u32,
}

#[derive(Debug, Default)]
pub struct SectionHits {
    /// How many items matched at all.
    pub total: usize,
    /// The best matches, best first.
    pub top: Vec<NameHit>,
}

fn rank(a: &NameHit, b: &NameHit) -> std::cmp::Ordering {
    b.score.cmp(&a.score).then(a.len.cmp(&b.len)).then(a.index.cmp(&b.index))
}

fn keep_best(hits: &mut Vec<NameHit>, limit: usize) {
    if hits.len() > limit {
        hits.select_nth_unstable_by(limit, rank);
        hits.truncate(limit);
    }
}

/// A query prepared for matching: one entry per layout variant.
pub struct Query {
    pub variants: Vec<String>,
    patterns: Vec<Pattern>,
    /// Character count of each variant, to recognize exact matches.
    lens: Vec<u32>,
    /// What each variant scores against itself: the best score any haystack can reach.
    perfect: Vec<u32>,
    /// Matches scoring below this percentage of the perfect score are dropped.
    pub min_quality: u32,
    /// Character mask of each variant, see [`char_bit`].
    masks: Vec<u64>,
    /// Reject items by character mask before calling the matcher.
    pub use_masks: bool,
}

impl Query {
    pub fn new(raw: &str) -> Query {
        let variants = query_variants(raw);
        let patterns: Vec<Pattern> = variants
            .iter()
            .map(|v| {
                // Both sides are folded already: no case folding or normalization in nucleo.
                Pattern::new(v, CaseMatching::Respect, Normalization::Never, AtomKind::Fuzzy)
            })
            .collect();
        let lens = variants.iter().map(|v| v.chars().count() as u32).collect();
        let perfect = MATCHER.with_borrow_mut(|matcher| {
            variants
                .iter()
                .zip(&patterns)
                .map(|(v, p)| {
                    let haystack = Utf32String::from(v.as_str());
                    p.score(haystack.slice(..), matcher).unwrap_or(1).max(1)
                })
                .collect()
        });
        let masks = variants.iter().map(|v| mask_of(v.chars())).collect();
        Query { variants, patterns, lens, perfect, min_quality: MIN_QUALITY, masks, use_masks: true }
    }

    pub fn is_empty(&self) -> bool {
        self.variants.is_empty()
    }
}

/// Returns the ranking score and the match quality (percent of the perfect score).
fn score_item(sec: &Section, i: usize, query: &Query, matcher: &mut Matcher) -> Option<(u32, u8)> {
    let primary = &sec.primary[i];
    let secondary = &sec.secondary[i];
    let mut best: Option<(u32, u8)> = None;
    for (v, pattern) in query.patterns.iter().enumerate() {
        if query.use_masks && query.masks[v] & !sec.mask[i] != 0 {
            continue;
        }
        // Most items do not match: when the secondary haystack contains the primary one,
        // one call on it settles that.
        let with_context = !secondary.is_empty() && pattern.atoms.len() >= sec.context_from_words;
        let in_secondary = if with_context { pattern.score(secondary.slice(..), matcher) } else { None };
        if in_secondary.is_none() && sec.secondary_contains_primary && with_context {
            continue;
        }
        let (raw, bonus) = match pattern.score(primary.slice(..), matcher) {
            Some(s) => {
                let exact = primary.len() as u32 == query.lens[v];
                (s, PRIMARY_BONUS + if exact { EXACT_BONUS } else { 0 })
            }
            None => match in_secondary {
                Some(s) => (s, 0),
                None => continue,
            },
        };
        let quality = (raw * 100 / query.perfect[v]).min(100);
        if quality >= query.min_quality {
            best = best.max(Some((raw + bonus, quality as u8)));
        }
    }
    best
}

fn search_section(sec: &Section, query: &Query, limit: usize) -> SectionHits {
    let n = sec.len();
    let chunks = n.div_ceil(NAME_CHUNK);
    let (total, mut top) = (0..chunks)
        .into_par_iter()
        .map(|c| {
            MATCHER.with_borrow_mut(|matcher| {
                let mut hits = Vec::new();
                let mut total = 0;
                for i in c * NAME_CHUNK..((c + 1) * NAME_CHUNK).min(n) {
                    if let Some((score, quality)) = score_item(sec, i, query, matcher) {
                        total += 1;
                        hits.push(NameHit { index: i as u32, score, quality, len: sec.primary[i].len() as u32 });
                    }
                }
                keep_best(&mut hits, limit);
                (total, hits)
            })
        })
        .reduce(
            || (0, Vec::new()),
            |(ta, mut a), (tb, b)| {
                a.extend(b);
                keep_best(&mut a, limit);
                (ta + tb, a)
            },
        );
    top.sort_by(rank);
    SectionHits { total, top }
}

/// Fuzzy index over the names of a library.
#[derive(Default)]
pub struct NameIndex {
    pub albums: Section,
    pub artists: Section,
    pub tracks: Section,
}

#[derive(Debug, Default)]
pub struct NameResults {
    pub albums: SectionHits,
    pub artists: SectionHits,
    pub tracks: SectionHits,
}

impl NameIndex {
    /// Folds every name, in parallel.
    pub fn build(lib: &Library) -> NameIndex {
        let with_context = |name: &str, context: &str| {
            let primary = fold(name);
            let mut secondary = primary.clone();
            secondary.push(' ');
            fold_into(context, &mut secondary);
            (Utf32String::from(primary), Utf32String::from(secondary))
        };
        let (albums, (artists, tracks)) = rayon::join(
            || lib.albums.par_iter().map(|a| with_context(&a.title, &a.album_artist)).unzip(),
            || {
                rayon::join(
                    || {
                        lib.artists
                            .par_iter()
                            .map(|a| {
                                let name = fold(&a.name);
                                // The sort name is often a transliteration: worth matching
                                // when it differs.
                                let sort = a.sort_name.as_deref().map(fold);
                                let sort = sort.filter(|s| *s != name).unwrap_or_default();
                                (Utf32String::from(name), Utf32String::from(sort))
                            })
                            .unzip()
                    },
                    || lib.tracks.par_iter().with_min_len(1024).map(|t| with_context(&t.title, &t.artist)).unzip(),
                )
            },
        );
        NameIndex {
            albums: Section::new(albums, true, 1),
            // An artist's secondary haystack is the sort name, a different string.
            artists: Section::new(artists, false, 1),
            tracks: Section::new(tracks, true, 2),
        }
    }

    pub fn search(&self, query: &Query, limit: usize) -> NameResults {
        if query.is_empty() {
            return NameResults::default();
        }
        NameResults {
            albums: search_section(&self.albums, query, limit),
            artists: search_section(&self.artists, query, limit),
            tracks: search_section(&self.tracks, query, limit),
        }
    }

    pub fn heap_bytes(&self) -> usize {
        self.albums.heap_bytes() + self.artists.heap_bytes() + self.tracks.heap_bytes()
    }
}

/// A lyric line that contains the query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LyricHit {
    /// Index into `Library::tracks`.
    pub track: u32,
    /// Timestamp of the line, without the file's offset.
    pub time_ms: u32,
    /// Position in `LyricsStore::tracks` and in that track's lines, to show the text.
    pub lyrics_index: u32,
    pub line_index: u32,
    /// 0..=3: match starts at a word boundary (+2), ends at one (+1).
    pub quality: u8,
    line: u32,
}

#[derive(Debug, Default)]
pub struct LyricResults {
    /// Lines that matched (a line repeated within a track counts once).
    pub total: usize,
    pub top: Vec<LyricHit>,
    /// Variants skipped because they contain a letter pair that occurs nowhere.
    pub variants_skipped: usize,
}

/// Which two-character sequences occur anywhere in the lyrics. A query containing a pair
/// that never occurs cannot match, which rules out most wrong-layout variants for free.
struct Bigrams {
    ascii: Vec<bool>,
    other: HashSet<(char, char)>,
}

impl Bigrams {
    fn new() -> Bigrams {
        Bigrams { ascii: vec![false; 128 * 128], other: HashSet::new() }
    }

    fn add_line(&mut self, line: &str) {
        let mut prev: Option<char> = None;
        for c in line.chars() {
            if let Some(p) = prev {
                if p.is_ascii() && c.is_ascii() {
                    self.ascii[p as usize * 128 + c as usize] = true;
                } else {
                    self.other.insert((p, c));
                }
            }
            prev = Some(c);
        }
    }

    fn merge(mut self, other: Bigrams) -> Bigrams {
        for (mine, theirs) in self.ascii.iter_mut().zip(&other.ascii) {
            *mine |= *theirs;
        }
        self.other.extend(other.other);
        self
    }

    fn may_contain(&self, needle: &str) -> bool {
        let mut prev: Option<char> = None;
        for c in needle.chars() {
            if let Some(p) = prev {
                let present = if p.is_ascii() && c.is_ascii() {
                    self.ascii[p as usize * 128 + c as usize]
                } else {
                    self.other.contains(&(p, c))
                };
                if !present {
                    return false;
                }
            }
            prev = Some(c);
        }
        true
    }
}

/// All lyric lines, folded, in one buffer.
pub struct LyricIndex {
    /// Folded lines, each terminated by `\n`.
    buf: Vec<u8>,
    /// Byte offset where each line starts, plus one final entry equal to `buf.len()`.
    line_start: Vec<u32>,
    line_track: Vec<u32>,
    line_time: Vec<u32>,
    line_lyrics: Vec<u32>,
    line_index: Vec<u32>,
    /// Line index where each parallel chunk starts, plus one final entry.
    chunks: Vec<u32>,
    bigrams: Bigrams,
    pub use_bigrams: bool,
}

impl LyricIndex {
    pub fn build(lyrics: &LyricsStore) -> LyricIndex {
        let mut index = LyricIndex {
            buf: Vec::with_capacity(lyrics.text_bytes() + lyrics.line_count()),
            line_start: Vec::new(),
            line_track: Vec::new(),
            line_time: Vec::new(),
            line_lyrics: Vec::new(),
            line_index: Vec::new(),
            chunks: vec![0],
            bigrams: Bigrams::new(),
            use_bigrams: true,
        };
        // Fold each track's lines in parallel, then lay the pieces out one after another.
        struct Folded {
            /// Folded lines, each terminated by `\n`.
            text: String,
            /// Per kept line: its length in `text` (with the `\n`) and its index in the track.
            lines: Vec<(u32, u32)>,
        }
        let folded: Vec<Folded> = lyrics
            .tracks
            .par_iter()
            .with_min_len(16)
            .map(|track| {
                let mut out = Folded { text: String::new(), lines: Vec::with_capacity(track.lines.len()) };
                let mut starts: Vec<(usize, usize)> = Vec::new();
                for (line_index, line) in track.lines.iter().enumerate() {
                    let start = out.text.len();
                    fold_into(&line.text, &mut out.text);
                    // A repeated line (a chorus) is indexed once, at its first timestamp.
                    let repeated = starts.iter().any(|&(s, e)| out.text[s..e] == out.text[start..]);
                    if out.text.len() == start || repeated {
                        out.text.truncate(start);
                        continue;
                    }
                    starts.push((start, out.text.len()));
                    out.text.push('\n');
                    out.lines.push(((out.text.len() - start) as u32, line_index as u32));
                }
                out
            })
            .collect();

        let mut chunk_start = 0usize;
        for (lyrics_index, (track, folded)) in lyrics.tracks.iter().zip(&folded).enumerate() {
            let mut offset = index.buf.len();
            for &(len, line_index) in &folded.lines {
                if offset - chunk_start >= LYRIC_CHUNK {
                    index.chunks.push(index.line_track.len() as u32);
                    chunk_start = offset;
                }
                index.line_start.push(offset as u32);
                index.line_track.push(track.track);
                index.line_time.push(track.lines[line_index as usize].time_ms);
                index.line_lyrics.push(lyrics_index as u32);
                index.line_index.push(line_index);
                offset += len as usize;
            }
            index.buf.extend_from_slice(folded.text.as_bytes());
        }
        index.line_start.push(index.buf.len() as u32);
        index.chunks.push(index.line_track.len() as u32);

        // Letter pairs, collected per chunk in parallel.
        let chunk_text = |c: usize| {
            let start = index.line_start[index.chunks[c] as usize] as usize;
            let end = index.line_start[index.chunks[c + 1] as usize] as usize;
            // The buffer is built from `String`s and chunks end at line ends.
            std::str::from_utf8(&index.buf[start..end]).unwrap_or("")
        };
        let bigrams = (0..index.chunks.len() - 1)
            .into_par_iter()
            .map(|c| {
                let mut bigrams = Bigrams::new();
                for line in chunk_text(c).lines() {
                    bigrams.add_line(line);
                }
                bigrams
            })
            .reduce(Bigrams::new, Bigrams::merge);
        index.bigrams = bigrams;
        index
    }

    pub fn line_count(&self) -> usize {
        self.line_track.len()
    }

    pub fn buffer_bytes(&self) -> usize {
        self.buf.len()
    }

    pub fn heap_bytes(&self) -> usize {
        self.buf.capacity() + (self.line_start.capacity() + self.line_track.capacity() * 4) * 4
    }

    fn is_word_byte(b: u8) -> bool {
        // Folded text has only letters, digits, spaces and newlines; anything that is not
        // ASCII is part of a multi-byte letter.
        b != b' ' && b != b'\n'
    }

    fn scan_chunk(&self, chunk: usize, finder: &memmem::Finder<'_>, limit: usize) -> (usize, Vec<LyricHit>) {
        let first_line = self.chunks[chunk] as usize;
        let end_line = self.chunks[chunk + 1] as usize;
        let end = self.line_start[end_line] as usize;
        let needle_len = finder.needle().len();
        let mut pos = self.line_start[first_line] as usize;
        let mut line = first_line;
        let mut total = 0;
        let mut hits: Vec<LyricHit> = Vec::new();
        while pos < end {
            let Some(found) = finder.find(&self.buf[pos..end]) else { break };
            let at = pos + found;
            // The line containing `at`: the last one starting at or before it.
            let lines = &self.line_start[line..=end_line];
            line += lines.partition_point(|&s| s as usize <= at) - 1;
            let before = at > 0 && Self::is_word_byte(self.buf[at - 1]);
            let after = Self::is_word_byte(self.buf[at + needle_len]);
            total += 1;
            hits.push(LyricHit {
                track: self.line_track[line],
                time_ms: self.line_time[line],
                lyrics_index: self.line_lyrics[line],
                line_index: self.line_index[line],
                quality: u8::from(!before) * 2 + u8::from(!after),
                line: line as u32,
            });
            if hits.len() >= limit * 4 {
                Self::keep_best(&mut hits, limit);
            }
            // One hit per line: continue with the next line.
            line += 1;
            pos = self.line_start[line] as usize;
        }
        Self::keep_best(&mut hits, limit);
        (total, hits)
    }

    fn rank(a: &LyricHit, b: &LyricHit) -> std::cmp::Ordering {
        b.quality.cmp(&a.quality).then(a.line.cmp(&b.line))
    }

    fn keep_best(hits: &mut Vec<LyricHit>, limit: usize) {
        if hits.len() > limit {
            hits.select_nth_unstable_by(limit, Self::rank);
            hits.truncate(limit);
        }
    }

    /// Finds the lines containing any variant of the query as a substring.
    pub fn search(&self, query: &Query, limit: usize) -> LyricResults {
        let mut results = LyricResults::default();
        for needle in &query.variants {
            if self.use_bigrams && !self.bigrams.may_contain(needle) {
                results.variants_skipped += 1;
                continue;
            }
            let finder = memmem::Finder::new(needle.as_bytes());
            let (total, hits) =
                (0..self.chunks.len() - 1).into_par_iter().map(|c| self.scan_chunk(c, &finder, limit)).reduce(
                    || (0, Vec::new()),
                    |(ta, mut a), (tb, b)| {
                        a.extend(b);
                        Self::keep_best(&mut a, limit);
                        (ta + tb, a)
                    },
                );
            results.total += total;
            results.top.extend(hits);
        }
        results.top.sort_by(Self::rank);
        results.top.dedup_by_key(|h| h.line);
        results.top.truncate(limit);
        results
    }
}

/// Names and lyrics together, with the time each part took.
pub struct SearchOutcome {
    pub names: NameResults,
    pub lyrics: LyricResults,
    pub names_time: Duration,
    pub lyrics_time: Duration,
}

pub struct SearchIndex {
    pub names: NameIndex,
    pub lyrics: LyricIndex,
}

impl SearchIndex {
    #[cfg(test)]
    pub fn build(lib: &Library, lyrics: &LyricsStore) -> SearchIndex {
        SearchIndex { names: NameIndex::build(lib), lyrics: LyricIndex::build(lyrics) }
    }

    #[cfg(test)]
    pub fn search(&self, raw: &str, limit: usize) -> SearchOutcome {
        self.search_query(&Query::new(raw), limit)
    }

    pub fn search_query(&self, query: &Query, limit: usize) -> SearchOutcome {
        let t = Instant::now();
        let names = self.names.search(query, limit);
        let names_time = t.elapsed();
        let t = Instant::now();
        let lyrics = if query.is_empty() { LyricResults::default() } else { self.lyrics.search(query, limit) };
        let lyrics_time = t.elapsed();
        SearchOutcome { names, lyrics, names_time, lyrics_time }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Album, Artist, LyricLine, Track, TrackLyrics};

    fn library() -> (Library, LyricsStore) {
        let artists = ["The Tin Foxes", "Mará Vale", "Тихий Свет", "Glass Harbor"];
        let albums = [
            ("Paper Lanterns Over Quiet Water", 0),
            ("Quiet Water", 0),
            ("Écailles of Winter", 1),
            ("Долгая зима", 2),
            ("( )", 3),
        ];
        let tracks = [("Harbor Lights", 0), ("Winter's End", 2), ("Белый шум", 3), ("Lanterns", 0), ("Paper", 1)];
        let lib = Library {
            artists: artists.iter().map(|n| Artist { name: n.to_string(), ..Artist::default() }).collect(),
            albums: albums
                .iter()
                .map(|(t, a)| Album {
                    title: t.to_string(),
                    album_artist: artists[*a].to_string(),
                    artist: *a as u32,
                    ..Album::default()
                })
                .collect(),
            tracks: tracks
                .iter()
                .map(|(t, album)| Track {
                    title: t.to_string(),
                    album: *album as u32,
                    artist: artists[albums[*album].1].to_string(),
                    ..Track::default()
                })
                .collect(),
            ..Library::default()
        };
        let line = |ms: u32, text: &str| LyricLine { time_ms: ms, text: text.to_string() };
        let lyrics = LyricsStore {
            tracks: vec![
                TrackLyrics {
                    track: 0,
                    offset_ms: 0,
                    lines: vec![
                        line(1_000, "Paper boats on a copper lake"),
                        line(5_000, "We don't sleep, we drift"),
                        line(9_000, "Paper boats on a copper lake"),
                    ],
                },
                TrackLyrics {
                    track: 2,
                    offset_ms: 0,
                    lines: vec![line(2_000, "Тихий свет над рекой"), line(6_000, "Ещё один день")],
                },
                TrackLyrics { track: 4, offset_ms: 0, lines: vec![line(3_000, "A newspaper, a lake house")] },
            ],
        };
        (lib, lyrics)
    }

    fn first<'a>(
        lib: &'a Library,
        hits: &SectionHits,
        name: impl Fn(&'a Library, usize) -> &'a str,
    ) -> Option<&'a str> {
        hits.top.first().map(|h| name(lib, h.index as usize))
    }

    fn album(lib: &Library, i: usize) -> &str {
        &lib.albums[i].title
    }

    fn artist(lib: &Library, i: usize) -> &str {
        &lib.artists[i].name
    }

    fn track(lib: &Library, i: usize) -> &str {
        &lib.tracks[i].title
    }

    #[test]
    fn acronym_finds_the_album() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        let out = index.search("ploqw", 10);
        assert_eq!(first(&lib, &out.names.albums, album), Some("Paper Lanterns Over Quiet Water"));
    }

    #[test]
    fn exact_title_beats_longer_title() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        let out = index.search("quiet water", 10);
        assert_eq!(first(&lib, &out.names.albums, album), Some("Quiet Water"));
        assert_eq!(out.names.albums.total, 2);
    }

    #[test]
    fn diacritics_case_and_punctuation() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        assert_eq!(first(&lib, &index.search("mara vale", 10).names.artists, artist), Some("Mará Vale"));
        assert_eq!(first(&lib, &index.search("ECAILLES", 10).names.albums, album), Some("Écailles of Winter"));
        assert_eq!(first(&lib, &index.search("winters end", 10).names.tracks, track), Some("Winter's End"));
        assert_eq!(first(&lib, &index.search("( )", 10).names.albums, album), Some("( )"));
    }

    #[test]
    fn album_by_artist_and_title_words() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        let out = index.search("vale winter", 10);
        assert_eq!(first(&lib, &out.names.albums, album), Some("Écailles of Winter"));
    }

    #[test]
    fn wrong_layout_both_directions() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        // "quiet water" typed on the Russian layout.
        let out = index.search("йгшуе цфеук", 10);
        assert_eq!(first(&lib, &out.names.albums, album), Some("Quiet Water"));
        // "тихий свет" typed on the US layout.
        let out = index.search("nb[bq cdtn", 10);
        assert_eq!(first(&lib, &out.names.artists, artist), Some("Тихий Свет"));
        // "белый" typed on the US layout; `,` is the letter `б`.
        let out = index.search(",tksq", 10);
        assert_eq!(first(&lib, &out.names.tracks, track), Some("Белый шум"));
    }

    #[test]
    fn lyric_hits_know_track_and_time() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        let out = index.search("copper lake", 10);
        // The repeated line is reported once, at its first timestamp.
        assert_eq!(out.lyrics.total, 1);
        let hit = out.lyrics.top[0];
        assert_eq!((hit.track, hit.time_ms), (0, 1_000));
        assert_eq!(
            lyrics.tracks[hit.lyrics_index as usize].lines[hit.line_index as usize].text,
            "Paper boats on a copper lake"
        );

        let out = index.search("dont sleep", 10);
        assert_eq!((out.lyrics.top[0].track, out.lyrics.top[0].time_ms), (0, 5_000));

        // "ещё один" typed with е instead of ё, and on the US layout.
        assert_eq!(index.search("еще один", 10).lyrics.top[0].time_ms, 6_000);
        assert_eq!(index.search("tot jlby", 10).lyrics.top[0].time_ms, 6_000);
    }

    #[test]
    fn lyric_hits_do_not_cross_lines_and_rank_whole_words_first() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        assert_eq!(index.search("lake we", 10).lyrics.total, 0);
        let out = index.search("paper", 10);
        assert_eq!(out.lyrics.total, 2);
        // "Paper boats" (whole word) before "newspaper".
        assert_eq!(out.lyrics.top[0].track, 0);
        assert_eq!(out.lyrics.top[1].track, 4);
        assert!(out.lyrics.top[0].quality > out.lyrics.top[1].quality);
    }

    #[test]
    fn impossible_variants_are_skipped_but_results_do_not_change() {
        let (lib, lyrics) = library();
        let mut index = SearchIndex::build(&lib, &lyrics);
        let with = index.search("copper", 10);
        assert_eq!(with.lyrics.variants_skipped, 1, "the Cyrillic variant cannot match");
        index.lyrics.use_bigrams = false;
        let without = index.search("copper", 10);
        assert_eq!(without.lyrics.variants_skipped, 0);
        assert_eq!(with.lyrics.top, without.lyrics.top);
    }

    #[test]
    fn character_mask_filter_does_not_change_results() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        for text in ["ploqw", "quiet water", "vale winter", "nb[bq cdtn", "( )", "a", "зима", "x"] {
            let mut query = Query::new(text);
            query.min_quality = 0;
            let with = index.names.search(&query, 10);
            query.use_masks = false;
            let without = index.names.search(&query, 10);
            assert_eq!(with.albums.top, without.albums.top, "albums for {text:?}");
            assert_eq!(with.artists.top, without.artists.top, "artists for {text:?}");
            assert_eq!(with.tracks.top, without.tracks.top, "tracks for {text:?}");
        }
    }

    #[test]
    fn scattered_letters_are_cut_off() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        // Every letter of "pansuit" occurs in order in the long title, far apart.
        let mut query = Query::new("pansuit");
        assert_eq!(index.names.search(&query, 10).albums.total, 0);
        query.min_quality = 0;
        let loose = index.names.search(&query, 10);
        assert_eq!(first(&lib, &loose.albums, album), Some("Paper Lanterns Over Quiet Water"));
        assert!(loose.albums.top[0].quality < MIN_QUALITY as u8);
    }

    #[test]
    fn empty_query_matches_nothing() {
        let (lib, lyrics) = library();
        let index = SearchIndex::build(&lib, &lyrics);
        let out = index.search("  ", 10);
        assert_eq!(out.names.albums.total + out.names.artists.total + out.names.tracks.total, 0);
        assert_eq!(out.lyrics.total, 0);
    }
}
