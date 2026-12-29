//! The lyric index: substring search over all lyric lines.
//!
//! Each block holds folded lines separated by `\n`. A search checks which chunks can
//! contain the query and scans those chunks in parallel.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use memchr::memmem;
use rayon::prelude::*;

use crate::engine::{Cancel, SearchOptions};
use crate::error::{Cancelled, Error};
use crate::fold::{Mapped, fold_to};
use crate::query::{Interpretation, Needle, Query};
use crate::text::is_solo;

/// The lyrics of one track, as the index reads them.
///
/// Implement this for the type that holds lyrics in the application, or use
/// [`TrackLyrics`].
pub trait LyricSource: Sync {
    /// The identifier results refer to. Use the identifier the track has in the name index
    /// set together with these lyrics ([`SearchEngine::set_snapshot`]): the query's filters
    /// reach lyrics through it.
    ///
    /// [`SearchEngine::set_snapshot`]: crate::SearchEngine::set_snapshot
    fn track(&self) -> u64;

    /// The lines in playing order, each with its time in milliseconds.
    fn lines(&self) -> impl Iterator<Item = (u32, &str)>;

    /// Whether the times in [`Self::lines`] are real. A line can start at zero.
    fn is_synced(&self) -> bool {
        true
    }

    /// How much the listener cares about the track, from 0 to 1; breaks ties between
    /// equally good lines.
    fn popularity(&self) -> f32 {
        0.0
    }
}

/// Borrowed lyrics of one track: the simplest [`LyricSource`].
#[derive(Clone, Copy, Debug)]
pub struct TrackLyrics<'a, S = &'a str> {
    /// The track's identifier.
    pub track: u64,
    /// The lines in playing order, each with its time in milliseconds.
    pub lines: &'a [(u32, S)],
    /// See [`LyricSource::popularity`].
    pub popularity: f32,
}

impl<S: AsRef<str> + Sync> LyricSource for TrackLyrics<'_, S> {
    fn track(&self) -> u64 {
        self.track
    }

    fn lines(&self) -> impl Iterator<Item = (u32, &str)> {
        self.lines.iter().map(|(time, text)| (*time, text.as_ref()))
    }

    fn popularity(&self) -> f32 {
        self.popularity
    }
}

/// A lyric line that contains the query.
#[derive(Clone, Debug, PartialEq)]
pub struct LyricHit {
    /// The track the line belongs to.
    pub track: u64,
    /// Time of the line in milliseconds. A line repeated within a track (a chorus) is
    /// reported once, at its first time.
    pub time_ms: u32,
    /// The line as it was indexed.
    pub text: String,
    /// The matched part of [`LyricHit::text`], as a byte range.
    pub range: Range<usize>,
    /// Match quality; higher is better. Whole words score above parts of words.
    pub score: u32,
    /// How the query had to be read to match this line.
    pub interpretation: Interpretation,
}

/// The results of a lyric search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricResults {
    /// The generation of the snapshot searched, see
    /// [`SearchEngine::set_snapshot`](crate::SearchEngine::set_snapshot).
    pub generation: u64,
    /// How many lines matched, including those beyond the requested limit.
    pub total: usize,
    /// The best matches, best first.
    pub hits: Vec<LyricHit>,
}

/// Every track with a lyric line that contains a query, see
/// [`SearchEngine::match_lyric_tracks`](crate::SearchEngine::match_lyric_tracks).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LyricMatches {
    /// The generation of the snapshot searched.
    pub generation: u64,
    /// The identifiers of the tracks, ascending, each once.
    pub tracks: Vec<u64>,
    /// For each track of `tracks`, at the same position: when its first matching line
    /// (in the order the track's lines were given) starts, in milliseconds, as indexed.
    pub first_line_ms: Vec<u32>,
}

/// Tracks folded per parallel unit when building.
const BUILD_CHUNK: usize = 32;
/// Bound the work to replace a song while sharing the rest of the snapshot.
const TRACKS_PER_BLOCK: usize = 128;
/// Target bytes per chunk. Keep the parallel units larger to amortize
/// merging the best hits for common queries.
const SCAN_CHUNK: usize = 16 * 1024;
const CHUNKS_PER_TASK: usize = 16;
/// Shortest query that is searched in lyrics; shorter ones match nearly every line.
const MIN_NEEDLE_CHARS: usize = 3;
/// Shortest query in a script written without spaces.
const MIN_SOLO_NEEDLE_CHARS: usize = 2;
/// Shortest query that may match in the middle of a word.
const MIN_INSIDE_WORD_CHARS: usize = 4;
/// Longer lines are not lyrics and are left out.
const MAX_LINE_BYTES: usize = 64 * 1024;
/// Most readings of one query that are searched; a query has four at most.
const MAX_SCANS: usize = 8;

/// One bit per hash of four consecutive bytes in a chunk. A collision only
/// makes us scan an extra chunk. Shorter needles always go to the matcher.
struct Grams([u64; SCAN_CHUNK / 64]);

impl Grams {
    fn hashes(text: &[u8]) -> impl Iterator<Item = usize> + '_ {
        text.array_windows::<4>().map(|&bytes| {
            let value = u32::from_le_bytes(bytes);
            (value.wrapping_mul(0x9e37_79b9) >> (32 - SCAN_CHUNK.ilog2())) as usize
        })
    }

    fn new(text: &[u8]) -> Self {
        let mut bits = [0; SCAN_CHUNK / 64];
        for hash in Self::hashes(text) {
            bits[hash / 64] |= 1 << (hash % 64);
        }
        Self(bits)
    }

    fn may_contain(&self, needle: &[u8]) -> bool {
        Self::hashes(needle).all(|hash| self.0[hash / 64] & (1 << (hash % 64)) != 0)
    }
}

/// Which two-character sequences occur anywhere in the lyrics. A query containing a pair
/// that never occurs cannot match, which rules out most wrong-layout readings for free.
struct Pairs {
    /// One bit per pair of common characters, see [`Pairs::common`].
    common: Box<[u64; 1024]>,
    other: HashSet<(char, char)>,
}

impl Pairs {
    fn new() -> Pairs {
        Pairs { common: Box::new([0; 1024]), other: HashSet::new() }
    }

    /// ASCII and the main Cyrillic block as a number below 256: their pairs fit a bit table.
    #[inline]
    fn common(c: char) -> Option<usize> {
        match c as u32 {
            code @ 0..0x80 => Some(code as usize),
            code @ 0x400..0x480 => Some((code - 0x400 + 0x80) as usize),
            _ => None,
        }
    }

    fn add_line(&mut self, line: &str) {
        let mut previous: Option<char> = None;
        for c in line.chars() {
            if let Some(p) = previous {
                match (Self::common(p), Self::common(c)) {
                    (Some(first), Some(second)) => {
                        let bit = first * 256 + second;
                        self.common[bit / 64] |= 1 << (bit % 64);
                    }
                    _ => {
                        self.other.insert((p, c));
                    }
                }
            }
            previous = Some(c);
        }
    }

    fn merge(&mut self, other: Pairs) {
        for (mine, theirs) in self.common.iter_mut().zip(other.common.iter()) {
            *mine |= *theirs;
        }
        self.other.extend(other.other);
    }

    fn may_contain(&self, needle: &str) -> bool {
        let mut previous: Option<char> = None;
        for c in needle.chars() {
            if let Some(p) = previous {
                let present = match (Self::common(p), Self::common(c)) {
                    (Some(first), Some(second)) => {
                        let bit = first * 256 + second;
                        self.common[bit / 64] & (1 << (bit % 64)) != 0
                    }
                    _ => self.other.contains(&(p, c)),
                };
                if !present {
                    return false;
                }
            }
            previous = Some(c);
        }
        true
    }
}

/// What one worker folded.
struct Part {
    folded: String,
    original: String,
    /// Per kept line: folded length with the `\n`, original length, time.
    lines: Vec<(u32, u32, u32)>,
    /// Identifier, popularity in thousandths, line count and timing for each track.
    tracks: Vec<(u64, u16, u32, bool)>,
    pairs: Pairs,
}

fn build_part<T: LyricSource>(sources: &[T]) -> Part {
    let mut part = Part {
        folded: String::new(),
        original: String::new(),
        lines: Vec::new(),
        tracks: Vec::new(),
        pairs: Pairs::new(),
    };
    let mut seen: Vec<(usize, usize)> = Vec::new();
    for source in sources {
        seen.clear();
        for (time, text) in source.lines() {
            if text.len() > MAX_LINE_BYTES {
                continue;
            }
            let start = part.folded.len();
            fold_to(text, &mut part.folded);
            let end = part.folded.len();
            // An empty line is an instrumental gap. A repeated line (a chorus) is indexed
            // once, at its first time.
            let repeated =
                seen.iter().any(|&(s, e)| e - s == end - start && part.folded[s..e] == part.folded[start..end]);
            if end == start || repeated {
                part.folded.truncate(start);
                continue;
            }
            seen.push((start, end));
            part.pairs.add_line(&part.folded[start..end]);
            part.folded.push('\n');
            part.lines.push(((end - start + 1) as u32, text.len() as u32, time));
            part.original.push_str(text);
        }
        // Keep a slot for a track whose first lyrics may arrive later.
        let popularity = (source.popularity().clamp(0.0, 1.0) * 1000.0) as u16;
        part.tracks.push((source.track(), popularity, seen.len() as u32, !seen.is_empty() && source.is_synced()));
    }
    part
}

/// A searchable snapshot of the lyrics of a library. Build one with
/// [`SearchEngine::build_lyrics`](crate::SearchEngine::build_lyrics).
///
/// The index keeps the original text of every distinct line next to its folded form, so
/// results can show and highlight the line without the caller keeping the lyrics around.
#[derive(Clone, Default)]
pub struct LyricIndex {
    blocks: Vec<Arc<Block>>,
    /// Input order is the tie breaker. Replacements keep the original position.
    slots: Arc<HashMap<u64, usize>>,
}

struct Block {
    /// Folded lines, each terminated by `\n`.
    folded: String,
    /// Byte offset where each folded line starts, plus one final entry.
    line_start: Vec<u32>,
    line_time: Vec<u32>,
    /// Original lines, back to back.
    original: String,
    /// Byte offset where each original line starts, plus one final entry.
    original_start: Vec<u32>,
    /// First line of each track, plus one final entry.
    track_first: Vec<u32>,
    track_ids: Vec<u64>,
    track_synced: Vec<bool>,
    track_popularity: Vec<u16>,
    /// Line where each parallel chunk starts, plus one final entry.
    chunks: Vec<u32>,
    grams: Vec<Grams>,
    pairs: Pairs,
}

impl std::fmt::Debug for LyricIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LyricIndex")
            .field("tracks", &self.track_count())
            .field("lines", &self.line_count())
            .finish_non_exhaustive()
    }
}

/// A candidate line. `rank` packs score and popularity so that the better candidate
/// compares greater; the line number breaks ties.
#[derive(Clone, Copy)]
struct Hit {
    rank: u64,
    block: usize,
    line: u32,
    /// Where the match starts in the folded buffer.
    at: u32,
    needle: u8,
}

/// A line that one reading matches, while a chunk is scanned.
#[derive(Clone, Copy)]
struct Accepted {
    line: u32,
    /// Where the match starts in the folded buffer.
    at: u32,
    score: u32,
    track: u32,
}

thread_local! {
    static SCAN_WORK: RefCell<ScanWork> = RefCell::default();
}

#[derive(Default)]
struct ScanWork {
    seen: Vec<u64>,
    reading: Candidates,
    best: Vec<Hit>,
}

/// What one worker collects over the chunks it scans.
#[derive(Default)]
struct Candidates {
    /// Matching lines.
    total: usize,
    /// The best of them.
    hits: Vec<Hit>,
    /// Once `hits` has been cut to the limit, the worst hit kept: a hit that ranks below it
    /// can no longer be among the best.
    floor: Option<Hit>,
}

impl Candidates {
    fn merge(mut self, other: Self, limit: usize) -> Self {
        self.total += other.total;
        self.hits.extend(other.hits);
        keep_best(&mut self.hits, limit);
        self.floor = None;
        self
    }

    fn add(&mut self, hit: Hit, limit: usize) {
        self.total += 1;
        self.keep(hit, limit);
    }

    fn keep(&mut self, hit: Hit, limit: usize) {
        if limit == 0 || self.floor.is_some_and(|floor| better_first(&hit, &floor).is_gt()) {
            return;
        }
        let cut_at = limit.saturating_mul(2).saturating_add(64);
        if self.hits.capacity() == 0 {
            // One allocation instead of a series of growing ones.
            self.hits.reserve(cut_at.min(4096));
        }
        self.hits.push(hit);
        if self.hits.len() >= cut_at {
            keep_best(&mut self.hits, limit);
            self.floor = self.hits.last().copied();
        }
    }
}

fn better_first(a: &Hit, b: &Hit) -> std::cmp::Ordering {
    b.rank.cmp(&a.rank).then(a.block.cmp(&b.block)).then(a.line.cmp(&b.line))
}

/// Tracks that can match. A query without tag filters can borrow the index's timing flags.
type TrackMask<'i> = Option<Cow<'i, [bool]>>;

/// One reading of the query, ready to scan for.
struct Scan<'q> {
    finder: memmem::Finder<'q>,
    /// Position of the reading in the query's needles.
    number: u8,
    weight: u32,
    /// The text begins or ends with a character of a script written without spaces, where
    /// there are no word boundaries to prefer.
    solo_start: bool,
    solo_end: bool,
    /// Whether the text may match in the middle of a word.
    inside_words: bool,
}

impl<'q> Scan<'q> {
    /// `None` when the reading is too short to search or cannot occur in `pairs`.
    fn new(number: usize, needle: &'q Needle, pairs: &Pairs) -> Option<Scan<'q>> {
        let text = &needle.text;
        let chars = text.chars().count();
        let long_enough = chars >= MIN_NEEDLE_CHARS || (chars >= MIN_SOLO_NEEDLE_CHARS && text.chars().any(is_solo));
        if !long_enough || text.contains('\n') || !pairs.may_contain(text) {
            return None;
        }
        let solo = |c: Option<char>| c.is_some_and(is_solo);
        Some(Scan {
            finder: memmem::Finder::new(text.as_bytes()),
            number: u8::try_from(number).ok()?,
            weight: needle.weight,
            solo_start: solo(text.chars().next()),
            solo_end: solo(text.chars().next_back()),
            // A short text, or one that is only a guess at the layout, must begin a word:
            // inside words it matches by accident.
            inside_words: needle.interpretation == Interpretation::AsTyped && chars >= MIN_INSIDE_WORD_CHARS,
        })
    }
}

/// Keeps the `limit` best hits, the worst of them last.
fn keep_best(hits: &mut Vec<Hit>, limit: usize) {
    if hits.len() > limit {
        if limit > 0 {
            hits.select_nth_unstable_by(limit - 1, better_first);
        }
        hits.truncate(limit);
    }
}

impl LyricIndex {
    /// Folds every line, in parallel on the current thread pool.
    pub(crate) fn build<T: LyricSource>(tracks: &[T]) -> Result<LyricIndex, Error> {
        let blocks = tracks
            .par_chunks(TRACKS_PER_BLOCK)
            .map(|part| Block::build(part).map(Arc::new))
            .collect::<Result<Vec<_>, _>>()?;
        let slots = blocks.iter().flat_map(|b| &b.track_ids).enumerate().map(|(i, &id)| (id, i)).collect();
        Ok(Self { blocks, slots: Arc::new(slots) })
    }

    pub(crate) fn updated<T: LyricSource>(&self, tracks: &[T]) -> Result<Self, Error> {
        let mut next = self.clone();
        let mut changes = HashMap::<usize, HashMap<usize, &T>>::new();
        for track in tracks {
            if let Some(&slot) = self.slots.get(&track.track()) {
                changes.entry(slot / TRACKS_PER_BLOCK).or_default().insert(slot % TRACKS_PER_BLOCK, track);
            }
        }
        for (number, changed) in changes {
            let block = &self.blocks[number];
            let sources = (0..block.track_ids.len())
                .map(|at| Revised { block, at, replacement: changed.get(&at).copied() })
                .collect::<Vec<_>>();
            next.blocks[number] = Arc::new(Block::build(&sources)?);
        }
        Ok(next)
    }

    /// Whether this track has timestamps. A synced line can start at zero.
    pub fn is_synced(&self, track: u64) -> bool {
        self.slots
            .get(&track)
            .is_some_and(|&slot| self.blocks[slot / TRACKS_PER_BLOCK].track_synced[slot % TRACKS_PER_BLOCK])
    }

    /// Number of indexed lines. A repeated line within a track counts once.
    pub fn line_count(&self) -> usize {
        self.blocks.iter().map(|block| block.line_time.len()).sum()
    }

    /// Number of tracks that have at least one indexed line.
    pub fn track_count(&self) -> usize {
        self.blocks.iter().flat_map(|block| block.track_first.windows(2)).filter(|range| range[0] != range[1]).count()
    }

    /// True when nothing is indexed.
    pub fn is_empty(&self) -> bool {
        self.blocks.iter().all(|block| block.line_time.is_empty())
    }

    /// Heap memory held by the index, in bytes.
    pub fn heap_bytes(&self) -> usize {
        self.slots.capacity() * size_of::<(u64, usize)>()
            + self.blocks.iter().map(|block| block.heap_bytes()).sum::<usize>()
    }

    pub(crate) fn search(
        &self,
        query: &Query,
        options: &SearchOptions,
        allowed: Option<&[u64]>,
        cancel: &Cancel,
    ) -> Result<LyricResults, Cancelled> {
        if cancel.is_cancelled() {
            return Err(Cancelled);
        }
        let limit = options.limit;
        let Candidates { total, hits: mut best, .. } = self
            .blocks
            .par_iter()
            .enumerate()
            .map(|(number, block)| {
                let mut found = block.candidates(query, limit, allowed, cancel);
                for hit in &mut found.hits {
                    hit.block = number;
                }
                found
            })
            .reduce(Candidates::default, |a, b| a.merge(b, limit));
        if cancel.is_cancelled() {
            return Err(Cancelled);
        }
        best.sort_unstable_by(better_first);
        best.truncate(limit);
        let mut mapped = Mapped::default();
        let hits = best
            .iter()
            .map(|hit| self.blocks[hit.block].explain(hit, &query.needles[hit.needle as usize], &mut mapped))
            .collect();
        Ok(LyricResults { total, hits, ..Default::default() })
    }

    pub(crate) fn matching_tracks(
        &self,
        query: &Query,
        allowed: Option<&[u64]>,
        cancel: &Cancel,
    ) -> Result<Vec<(u64, u32)>, Cancelled> {
        if cancel.is_cancelled() {
            return Err(Cancelled);
        }
        let mut matches: Vec<_> = self
            .blocks
            .par_iter()
            .map(|block| block.matching_tracks(query, allowed, cancel))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect();
        if cancel.is_cancelled() {
            return Err(Cancelled);
        }
        // The first input occurrence wins even if a recording spans two blocks.
        matches.sort_by_key(|&(track, _)| track);
        matches.dedup_by_key(|(track, _)| *track);
        Ok(matches)
    }
}

/// Reuse original text and times for neighbors of an updated track. Reading them
/// from the snapshot keeps a small change independent of disk and network access.
struct Revised<'a, T> {
    block: &'a Block,
    at: usize,
    replacement: Option<&'a T>,
}

impl<T: LyricSource> LyricSource for Revised<'_, T> {
    fn track(&self) -> u64 {
        self.block.track_ids[self.at]
    }

    fn is_synced(&self) -> bool {
        self.replacement.map_or(self.block.track_synced[self.at], LyricSource::is_synced)
    }

    fn popularity(&self) -> f32 {
        f32::from(self.block.track_popularity[self.at]) / 1000.0
    }

    fn lines(&self) -> impl Iterator<Item = (u32, &str)> {
        let block = self.block;
        let start = block.track_first[self.at] as usize;
        let end = if self.replacement.is_some() { start } else { block.track_first[self.at + 1] as usize };
        let previous = (start..end).map(move |line| {
            let text = &block.original[block.original_start[line] as usize..block.original_start[line + 1] as usize];
            (block.line_time[line], text)
        });
        previous.chain(self.replacement.into_iter().flat_map(LyricSource::lines))
    }
}

impl Block {
    fn build<T: LyricSource>(tracks: &[T]) -> Result<Block, Error> {
        let parts: Vec<Part> = tracks.par_chunks(BUILD_CHUNK).map(build_part).collect();
        let too_large = || Error::TooLarge { what: "lyrics" };
        let sum = |len: fn(&Part) -> usize| parts.iter().map(len).sum::<usize>();
        let (folded_len, original_len) = (sum(|part| part.folded.len()), sum(|part| part.original.len()));
        let (line_count, track_count) = (sum(|part| part.lines.len()), sum(|part| part.tracks.len()));
        if u32::try_from(folded_len).is_err() || u32::try_from(original_len).is_err() {
            return Err(too_large());
        }
        let mut index = Block {
            folded: String::with_capacity(folded_len),
            line_start: Vec::with_capacity(line_count + 1),
            line_time: Vec::with_capacity(line_count),
            original: String::with_capacity(original_len),
            original_start: Vec::with_capacity(line_count + 1),
            track_first: Vec::with_capacity(track_count + 1),
            track_ids: Vec::with_capacity(track_count),
            track_synced: Vec::with_capacity(track_count),
            track_popularity: Vec::with_capacity(track_count),
            chunks: vec![0],
            grams: Vec::new(),
            pairs: Pairs::new(),
        };
        let (mut folded_at, mut original_at, mut line, mut chunk_start) = (0u32, 0u32, 0u32, 0u32);
        for part in parts {
            index.folded.push_str(&part.folded);
            index.original.push_str(&part.original);
            let mut lines = part.lines.iter();
            for (id, popularity, count, synced) in part.tracks {
                index.track_first.push(line);
                index.track_ids.push(id);
                index.track_synced.push(synced);
                index.track_popularity.push(popularity);
                for &(folded_len, original_len, time) in lines.by_ref().take(count as usize) {
                    if (folded_at - chunk_start) as usize >= SCAN_CHUNK {
                        index.chunks.push(line);
                        chunk_start = folded_at;
                    }
                    index.line_start.push(folded_at);
                    index.original_start.push(original_at);
                    index.line_time.push(time);
                    folded_at += folded_len;
                    original_at += original_len;
                    line += 1;
                }
            }
            index.pairs.merge(part.pairs);
        }
        index.line_start.push(folded_at);
        index.original_start.push(original_at);
        index.track_first.push(line);
        if line != 0 {
            index.chunks.push(line);
        }
        index.grams = index
            .chunks
            .par_windows(2)
            .map(|chunk| {
                let start = index.line_start[chunk[0] as usize] as usize;
                let end = index.line_start[chunk[1] as usize] as usize;
                Grams::new(&index.folded.as_bytes()[start..end])
            })
            .collect();
        Ok(index)
    }

    fn heap_bytes(&self) -> usize {
        self.folded.capacity()
            + self.original.capacity()
            + (self.line_start.capacity() + self.line_time.capacity() + self.original_start.capacity()) * 4
            + (self.track_first.capacity() + self.chunks.capacity()) * 4
            + self.track_ids.capacity() * 8
            + self.track_synced.capacity()
            + self.track_popularity.capacity() * 2
            + self.grams.capacity() * size_of::<Grams>()
            + 1024 * 8
            + self.pairs.other.capacity() * 12
    }

    /// The best place where `scan` matches in the line `start..end` (without its `\n`),
    /// given its first occurrence there. Later occurrences are tried while they can do
    /// better: the first one may sit inside a word where a later one begins a word. Returns
    /// the quality of the match and where it starts.
    fn best_in_line(&self, scan: &Scan<'_>, start: usize, end: usize, first: usize) -> Option<(u32, usize)> {
        let len = scan.finder.needle().len();
        let mut best: Option<(u32, usize)> = None;
        let mut found = first;
        // As in name searches, a character written without spaces marks a boundary
        // on both sides. A UTF-8 needle always matches at character boundaries.
        let boundary = |c: char| c == ' ' || (!c.is_ascii() && is_solo(c));
        loop {
            let starts_word = scan.solo_start || self.folded[start..found].chars().next_back().is_none_or(boundary);
            if starts_word || scan.inside_words {
                let after = found + len;
                let ends_word = scan.solo_end || self.folded[after..end].chars().next().is_none_or(boundary);
                let quality: u32 = match (starts_word, ends_word) {
                    (true, true) if found == start && after == end => 1050,
                    (true, true) => 1000,
                    (true, false) => 850,
                    (false, true) => 650,
                    (false, false) => 500,
                };
                if best.is_none_or(|(known, _)| quality > known) {
                    best = Some((quality, found));
                }
                // Only the whole line scores higher, and only the first occurrence can be it.
                if quality >= 1000 {
                    break;
                }
            }
            let from = found + 1;
            match scan.finder.find(&self.folded.as_bytes()[from..end]) {
                Some(next) => found = from + next,
                None => break,
            }
        }
        best
    }

    /// Calls `found` with every line of `chunk` that `scan` matches, in order, and the best
    /// match in it; lines of tracks that `allowed` rules out are skipped. With `per_track`,
    /// only the first matching line of each track is reported.
    fn matching_lines(
        &self,
        chunk: usize,
        scan: &Scan<'_>,
        allowed: Option<&[bool]>,
        per_track: bool,
        mut found: impl FnMut(Accepted),
    ) {
        if !self.grams[chunk].may_contain(scan.finder.needle()) {
            return;
        }
        let first_line = self.chunks[chunk] as usize;
        let end_line = self.chunks[chunk + 1] as usize;
        let end = self.line_start[end_line] as usize;
        let mut at = self.line_start[first_line] as usize;
        let mut line = first_line;
        let mut track = self.track_first.partition_point(|first| *first as usize <= first_line).saturating_sub(1);
        while at < end {
            let Some(first) = scan.finder.find(&self.folded.as_bytes()[at..end]) else { break };
            let first = at + first;
            // The line containing the match: the last one starting at or before it. Matches
            // of a common word are a few lines apart, so look nearby first.
            let mut step = 1;
            while line + step <= end_line && self.line_start[line + step] as usize <= first {
                line += step;
                step *= 2;
            }
            let nearby = &self.line_start[line..(line + step).min(end_line + 1)];
            line += nearby.partition_point(|start| *start as usize <= first) - 1;
            let (start, next) = (self.line_start[line] as usize, self.line_start[line + 1] as usize);
            // The rest of the line is looked at by `best_in_line`; continue with the next.
            at = next;
            while self.track_first[track + 1] as usize <= line {
                track += 1;
            }
            // `next - 1` is the line's `\n`.
            if allowed.is_none_or(|allowed| allowed[track]) {
                let Some((quality, place)) = self.best_in_line(scan, start, next - 1, first) else { continue };
                found(Accepted {
                    line: line as u32,
                    at: place as u32,
                    score: quality * scan.weight / 1000,
                    track: track as u32,
                });
                if !per_track {
                    continue;
                }
            }
            // An excluded track, or one already reported, needs no further scanning.
            line = (self.track_first[track + 1] as usize).min(end_line);
            at = self.line_start[line] as usize;
        }
    }

    /// Scans one chunk for every reading, adding the matching lines to `candidates`. A line
    /// that several readings match counts once, with its best match.
    fn scan_chunk(
        &self,
        chunk: usize,
        scans: &[Scan<'_>],
        allowed: Option<&[bool]>,
        limit: usize,
        candidates: &mut Candidates,
    ) {
        let hit_of = |found: Accepted, number: u8| {
            let rank = (found.score as u64) << 16 | self.track_popularity[found.track as usize] as u64;
            Hit { rank, block: 0, line: found.line, at: found.at, needle: number }
        };
        if let [scan] = scans {
            self.matching_lines(chunk, scan, allowed, false, |found| candidates.add(hit_of(found, scan.number), limit));
            return;
        }
        // Count distinct lines with a bitset. Only the best `limit` lines of each
        // reading can make the final list: every line ahead of a discarded line still
        // beats it when we take the best reading of that line.
        SCAN_WORK.with(|cell| {
            let mut own = ScanWork::default();
            let mut borrowed = cell.try_borrow_mut();
            let ScanWork { seen, reading, best } = match &mut borrowed {
                Ok(work) => &mut **work,
                Err(_) => &mut own,
            };
            let first = self.chunks[chunk];
            let count = (self.chunks[chunk + 1] - first) as usize;
            seen.clear();
            seen.resize(count.div_ceil(64), 0);
            best.clear();
            for scan in scans {
                reading.hits.clear();
                reading.floor = candidates.floor;
                self.matching_lines(chunk, scan, allowed, false, |found| {
                    let line = (found.line - first) as usize;
                    seen[line / 64] |= 1 << (line % 64);
                    reading.keep(hit_of(found, scan.number), limit);
                });
                keep_best(&mut reading.hits, limit);
                best.extend_from_slice(&reading.hits);
            }
            candidates.total += seen.iter().map(|word| word.count_ones() as usize).sum::<usize>();
            best.sort_unstable_by(|a, b| a.line.cmp(&b.line).then(b.rank.cmp(&a.rank)).then(a.needle.cmp(&b.needle)));
            best.dedup_by_key(|hit| hit.line);
            for &hit in best.iter() {
                candidates.keep(hit, limit);
            }
        });
    }

    /// Finds the lines that contain the query's text. Runs on the current thread pool.
    /// With `allowed`, a sorted list of track identifiers, only lines of those tracks are
    /// reported.
    fn candidates(&self, query: &Query, limit: usize, allowed: Option<&[u64]>, cancel: &Cancel) -> Candidates {
        if cancel.is_cancelled() {
            return Candidates::default();
        }
        let Some((scans, allowed)) = self.prepare(query, allowed) else { return Candidates::default() };
        (0..self.chunks.len() - 1)
            .into_par_iter()
            .with_min_len(CHUNKS_PER_TASK)
            .fold(Candidates::default, |mut candidates, chunk| {
                if !cancel.is_cancelled() {
                    self.scan_chunk(chunk, &scans, allowed.as_deref(), limit, &mut candidates);
                }
                candidates
            })
            .reduce(Candidates::default, |a, b| a.merge(b, limit))
    }

    /// The readings of the query to scan for and, with `allowed`, which tracks of this
    /// index the filters let through. `None` when nothing can match.
    fn prepare<'q>(&self, query: &'q Query, allowed: Option<&[u64]>) -> Option<(Vec<Scan<'q>>, TrackMask<'_>)> {
        let scans: Vec<Scan<'_>> = query
            .needles
            .iter()
            .enumerate()
            .filter_map(|(number, needle)| Scan::new(number, needle, &self.pairs))
            .take(MAX_SCANS)
            .collect();
        if self.line_time.is_empty() || scans.is_empty() {
            return None;
        }
        let allowed: TrackMask<'_> = match allowed {
            Some(ids) => Some(Cow::Owned(
                self.track_ids
                    .par_iter()
                    .enumerate()
                    .map(|(i, id)| (!query.synced_lyrics_only || self.track_synced[i]) && ids.binary_search(id).is_ok())
                    .collect(),
            )),
            None if query.synced_lyrics_only => Some(Cow::Borrowed(&self.track_synced)),
            None => None,
        };
        if allowed.as_ref().is_some_and(|allowed| !allowed.contains(&true)) {
            return None;
        }
        Some((scans, allowed))
    }

    /// The identifiers of every track with a line that contains the query's text,
    /// ascending, each with the time of its first matching line: the lines
    /// [`LyricIndex::search`] would count, by track. Runs on the current thread pool.
    pub(crate) fn matching_tracks(
        &self,
        query: &Query,
        allowed: Option<&[u64]>,
        cancel: &Cancel,
    ) -> Result<Vec<(u64, u32)>, Cancelled> {
        if cancel.is_cancelled() {
            return Err(Cancelled);
        }
        let Some((scans, allowed)) = self.prepare(query, allowed) else { return Ok(Vec::new()) };
        let found = (0..self.chunks.len() - 1)
            .into_par_iter()
            .with_min_len(CHUNKS_PER_TASK)
            .fold(Vec::new, |mut found: Vec<(u32, u32)>, chunk| {
                for scan in &scans {
                    if cancel.is_cancelled() {
                        break;
                    }
                    self.matching_lines(chunk, scan, allowed.as_deref(), true, |line| {
                        found.push((line.track, line.line));
                    });
                }
                found
            })
            .reduce(Vec::new, |mut a, b| {
                a.extend(b);
                a
            });
        if cancel.is_cancelled() {
            return Err(Cancelled);
        }
        let mut tracks: Vec<(u64, u32)> =
            found.into_iter().map(|(track, line)| (self.track_ids[track as usize], line)).collect();
        // Each track once, with its first matching line: the one sorted first.
        tracks.par_sort_unstable();
        tracks.dedup_by_key(|(track, _)| *track);
        Ok(tracks.into_iter().map(|(track, line)| (track, self.line_time[line as usize])).collect())
    }

    /// Turns a candidate into a result with the original line and the matched range in it.
    fn explain(&self, hit: &Hit, needle: &Needle, mapped: &mut Mapped) -> LyricHit {
        let line = hit.line as usize;
        let track = self.track_first.partition_point(|first| *first as usize <= line).saturating_sub(1);
        let text = &self.original[self.original_start[line] as usize..self.original_start[line + 1] as usize];
        // Characters before the match in the folded line, then back to the original.
        let before = &self.folded[self.line_start[line] as usize..hit.at as usize];
        let from = before.chars().count();
        let len = needle.text.chars().count();
        mapped.clear();
        fold_to(text, mapped);
        LyricHit {
            track: self.track_ids[track],
            time_ms: self.line_time[line],
            text: text.to_string(),
            range: mapped.original(from, from + len).unwrap_or(0..0),
            score: (hit.rank >> 16) as u32,
            interpretation: needle.interpretation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_rule_out_what_never_occurs() {
        let mut pairs = Pairs::new();
        pairs.add_line("paper boats");
        pairs.add_line("тихий свет");
        assert!(pairs.may_contain("pape"));
        assert!(pairs.may_contain("r b"));
        assert!(pairs.may_contain("свет"));
        assert!(!pairs.may_contain("pb"));
        assert!(!pairs.may_contain("сх"));
        assert!(pairs.may_contain("x"), "a single character has no pair to miss");
        let mut other = Pairs::new();
        other.add_line("pb сх");
        pairs.merge(other);
        assert!(pairs.may_contain("pb") && pairs.may_contain("сх"));
    }

    #[test]
    fn chunk_filter_keeps_every_substring() {
        let text = "quiet water\nтихий свет\n静かな夜".as_bytes();
        let grams = Grams::new(text);
        for start in 0..text.len() {
            for end in start..=text.len() {
                assert!(grams.may_contain(&text[start..end]));
            }
        }
        assert!(grams.may_contain(b"xyz"));
        assert!(!grams.may_contain(b"quiet light"));
    }

    #[test]
    fn synced_only_filters_before_ranking_and_preserves_a_timestamp_at_zero() {
        struct Song(u64);
        impl LyricSource for Song {
            fn track(&self) -> u64 {
                self.0
            }
            fn lines(&self) -> impl Iterator<Item = (u32, &str)> {
                std::iter::once((0, "Cloudless morning"))
            }
            fn is_synced(&self) -> bool {
                self.0 == 21
            }
            fn popularity(&self) -> f32 {
                if self.is_synced() { 0.0 } else { 1.0 }
            }
        }

        let index = LyricIndex::build(&(1..=21).map(Song).collect::<Vec<_>>()).unwrap();
        let query = Query::parse("cloudless");
        let cancel = Cancel::new();
        let options = SearchOptions::default();
        let first = index.search(&query, &options, None, &cancel).unwrap();
        assert_eq!(first.total, 21);
        assert!(first.hits.iter().all(|hit| hit.track != 21));

        let timed = query.with_synced_lyrics_only(true);
        for allowed in [None, Some(&[1, 21][..])] {
            let result = index.search(&timed, &options, allowed, &cancel).unwrap();
            assert_eq!(result.total, 1);
            assert_eq!(result.hits[0].track, 21);
            assert_eq!(index.matching_tracks(&timed, allowed, &cancel).unwrap(), [(21, 0)]);
        }
        let excluded = Some(&[1, 2][..]);
        assert!(index.matching_tracks(&timed, excluded, &cancel).unwrap().is_empty());
        assert_eq!(index.search(&timed.with_synced_lyrics_only(false), &options, excluded, &cancel).unwrap().total, 2);
    }

    #[test]
    fn layout_of_a_small_index() {
        let first = [(1_000, "Paper boats"), (2_000, ""), (3_000, "Paper boats"), (4_000, "We drift")];
        let second: [(u32, &str); 0] = [];
        let third = [(500, "Тихий свет")];
        let tracks = [
            TrackLyrics { track: 7, lines: &first[..], popularity: 0.0 },
            TrackLyrics { track: 8, lines: &second[..], popularity: 0.0 },
            TrackLyrics { track: 9, lines: &third[..], popularity: 0.5 },
        ];
        let index = LyricIndex::build(&tracks).unwrap();
        assert_eq!((index.line_count(), index.track_count()), (3, 2));
        let index = &index.blocks[0];
        assert_eq!(index.folded, "paper boats\nwe drift\nтихий свет\n");
        assert_eq!(index.line_time, [1_000, 4_000, 500]);
        assert_eq!(index.original, "Paper boatsWe driftТихий свет");
        assert_eq!(index.track_ids, [7, 8, 9]);
        assert_eq!(index.track_first, [0, 2, 2, 3]);
        assert_eq!(index.track_popularity, [0, 0, 500]);
        assert_eq!(index.chunks, [0, 3]);
    }

    #[test]
    fn excluded_tracks_can_span_chunks() {
        let long: Vec<_> = (0..6).map(|i| (i, format!("light {i} {}", "x".repeat(MAX_LINE_BYTES - 8)))).collect();
        let short = [(4, "light rain".to_string()), (8, "light snow".to_string())];
        let tracks = [
            TrackLyrics { track: 1, lines: &long, popularity: 0.0 },
            TrackLyrics { track: 2, lines: &short, popularity: 0.0 },
            TrackLyrics { track: 3, lines: &long, popularity: 0.0 },
        ];
        let index = LyricIndex::build(&tracks).unwrap();
        assert!(index.blocks[0].chunks.len() > 2);
        let query = Query::parse("light");
        let allowed = Some(&[2][..]);
        let found = index.search(&query, &SearchOptions::default(), allowed, &Cancel::new()).unwrap();
        assert_eq!(found.total, 2);
        assert!(found.hits.iter().all(|hit| hit.track == 2));
        assert_eq!(index.matching_tracks(&query, allowed, &Cancel::new()).unwrap(), [(2, 4)]);
    }

    #[test]
    fn an_empty_index_is_consistent() {
        let none: [TrackLyrics<'_>; 0] = [];
        let built = LyricIndex::build(&none).unwrap();
        let default = LyricIndex::default();
        assert!(built.blocks.is_empty() && default.blocks.is_empty());
        let query = Query::parse("light");
        for index in [&built, &default] {
            assert_eq!(index.search(&query, &SearchOptions::default(), None, &Cancel::new()).unwrap().total, 0);
            assert!(index.matching_tracks(&query, None, &Cancel::new()).unwrap().is_empty());
        }
        assert!(built.is_empty() && default.is_empty());
    }

    #[test]
    fn replacing_lyrics_keeps_old_snapshots_and_shares_unaffected_blocks() {
        let first = [(40, "First amber")];
        let second = [(90, "Second amber")];
        let mut sources = (0..TRACKS_PER_BLOCK * 3)
            .map(|i| TrackLyrics { track: i as u64, lines: &[][..], popularity: 0.0 })
            .collect::<Vec<_>>();
        sources[1].lines = &first;
        sources[3].popularity = 0.8;
        sources[TRACKS_PER_BLOCK].lines = &first;
        sources[TRACKS_PER_BLOCK * 2].lines = &second;
        let before = LyricIndex::build(&sources).unwrap();
        sources[1].lines = &[];
        sources[3].lines = &second;
        let after = before.updated(&sources[1..4]).unwrap();
        assert!(!Arc::ptr_eq(&before.blocks[0], &after.blocks[0]));
        assert!(Arc::ptr_eq(&before.blocks[1], &after.blocks[1]));
        assert!(Arc::ptr_eq(&before.blocks[2], &after.blocks[2]));
        let query = Query::parse("amber");
        let cancel = Cancel::new();
        let search = |index: &LyricIndex| index.search(&query, &SearchOptions::default(), None, &cancel).unwrap();
        assert_eq!(search(&before).hits[0].track, 1);
        assert_eq!(search(&after).hits[0].track, 3);
        assert_eq!(search(&after), search(&LyricIndex::build(&sources).unwrap()));
        assert_eq!(after.matching_tracks(&query, Some(&[1, 3]), &cancel).unwrap(), [(3, 90)]);
    }
}
