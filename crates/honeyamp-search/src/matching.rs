//! Matching one query word against one stretch of folded text.
//!
//! A word can match in five ways, from best to worst:
//!
//! 1. as the beginning of the text;
//! 2. as the beginning of a later word;
//! 3. as a chain of word beginnings (`fcbjag` for "Fake Can Be Just as Good", `halfli` for
//!    "Half-Light");
//! 4. somewhere inside a word (`head` in "Radiohead"), for words of three letters and more;
//! 5. as letters scattered over the text, found by the fuzzy matcher, when the match starts
//!    at a word beginning and stays tight enough.
//!
//! The first four are decided by structure, which keeps short queries precise; only the
//! last one relies on a quality threshold.
//!
//! A word made of digits is a number and matches in the first two ways only: `2020` finds
//! "2020" and "2020s", never the digits of "2016 2026" one by one.

use std::cell::RefCell;

use nucleo_matcher::{Config, Matcher};

use crate::text::{Hay, Unit, char_bit, word_end, word_start};

/// Points for a word that starts the text.
pub(crate) const PREFIX: u16 = 900;
/// Points for a word that starts a later word of the text.
pub(crate) const WORD: u16 = 800;
/// Added when the match also ends where a word ends.
pub(crate) const WHOLE: u16 = 40;
/// Chains of word beginnings score within this range.
pub(crate) const CHAIN_MIN: u16 = 540;
pub(crate) const CHAIN_BASE: u16 = 600;
pub(crate) const CHAIN_MAX: u16 = 750;
/// Points for a match inside a word, and what it gains by ending the word.
pub(crate) const INNER: u16 = 450;
pub(crate) const INNER_WHOLE: u16 = 20;
/// Scattered matches score within this range.
pub(crate) const SCATTER_MIN: u16 = 150;
pub(crate) const SCATTER_MAX: u16 = 400;

/// Shortest query word that may match inside a word.
const MIN_INNER: usize = 3;
/// Shortest query word that may match as scattered letters.
const MIN_SCATTER: usize = 4;
/// A scattered match must reach this share of the score of a perfect match, in percent.
/// The fuzzy matcher gives most of its score just for finding the letters in order, so the
/// useful range is narrow: letters far apart reach 50-69%, a word typed with a couple of
/// letters skipped reaches 70% and more.
const SCATTER_QUALITY: u32 = 70;
/// A scattered match may stretch over at most this many times the length of the word.
const SCATTER_SPAN: usize = 2;
/// Words of a text considered for chains.
const MAX_WORDS: usize = 64;

/// One spelling of a query word: as typed, or a correction of a typo.
#[derive(Clone, Debug)]
pub(crate) struct Form {
    pub(crate) wide: Vec<char>,
    pub(crate) ascii: Option<Vec<u8>>,
    /// Mask bits of every character.
    pub(crate) mask: u64,
    /// Mask bit of the first character.
    pub(crate) first: u64,
    /// Mask bits of the characters after the first.
    rest: u64,
    /// Edits between this spelling and what was typed.
    pub(crate) edits: u8,
    /// Made of digits only: a number, which matches only the beginning of a word, see
    /// [`Form::is_number`].
    digits: bool,
}

impl Form {
    pub(crate) fn new(text: &[char], edits: u8) -> Form {
        let ascii: Option<Vec<u8>> = text.iter().all(char::is_ascii).then(|| text.iter().map(|c| *c as u8).collect());
        let mask_of = |text: &[char]| text.iter().fold(0, |mask, c| mask | char_bit(*c));
        Form {
            wide: text.to_vec(),
            ascii,
            mask: mask_of(text),
            first: text.first().map_or(0, |c| char_bit(*c)),
            rest: mask_of(text.get(1..).unwrap_or_default()),
            edits,
            digits: !text.is_empty() && text.iter().all(char::is_ascii_digit),
        }
    }

    /// Whether the spelling is a number: digits only. A number matches as a number, at
    /// the beginning of a word and in one piece (`202` finds "2020" and "2024", `2020`
    /// finds "2020s" but not "2016 2026"), never inside a word, as initials, as scattered
    /// digits or after a typo correction.
    pub(crate) fn is_number(&self) -> bool {
        self.digits
    }

    pub(crate) fn len(&self) -> usize {
        self.wide.len()
    }

    /// Whether a match needs its first character at a word boundary.
    pub(crate) fn needs_initial(&self) -> bool {
        self.len() < MIN_INNER || self.is_number() || self.edits > 0
    }
}

/// How a query word matched a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AtomHit {
    pub(crate) points: u16,
    /// Position of the first matched character.
    pub(crate) start: u16,
    /// Found by the fuzzy matcher rather than by structure.
    pub(crate) scattered: bool,
    /// Length of the match when it is one piece of text, 0 for chains and scattered letters.
    pub(crate) piece: u16,
    /// A match a person types on purpose: the beginning of a word in one piece, or a chain
    /// whose runs are initials or whole words (the last run may stop inside its word).
    /// `wa` + `tre` over "water tre" is a chain but not a clean one: it cuts a word short.
    pub(crate) clean: bool,
}

impl AtomHit {
    /// Whether the word matched a whole word of the text, not just its beginning.
    pub(crate) fn whole_word(&self) -> bool {
        self.points == PREFIX + WHOLE || self.points == WORD + WHOLE
    }
}

/// Per-thread working memory, reused between items and between queries.
#[derive(Default)]
pub(crate) struct Scratch {
    matcher: Option<Matcher>,
    indices: Vec<u32>,
    words: Vec<u16>,
    costs: Vec<u16>,
    path: Vec<u32>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::default());
}

/// Runs `f` with this thread's [`Scratch`].
pub(crate) fn with_scratch<R>(f: impl FnOnce(&mut Scratch) -> R) -> R {
    SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut scratch) => f(&mut scratch),
        Err(_) => f(&mut Scratch::default()),
    })
}

fn new_matcher() -> Matcher {
    // Both sides are folded already: the matcher must not fold case or accents again.
    let mut config = Config::DEFAULT;
    config.normalize = false;
    config.ignore_case = false;
    Matcher::new(config)
}

/// Matches `form` against `hay`. `initials` is the mask of the characters that start a word
/// in `hay`. `taken` lists the stretches of `hay` that other words of the query matched
/// already: two words do not share a place, so that "lantern l" asks for a second word.
/// Positions of the matched characters are appended to `out`.
pub(crate) fn match_atom(
    hay: Hay<'_>,
    initials: u64,
    form: &Form,
    scatter: bool,
    taken: &[(u16, u16)],
    scratch: &mut Scratch,
    out: Option<&mut Vec<u32>>,
) -> Option<AtomHit> {
    match hay {
        Hay::Ascii(text) => match_in(text, form.ascii.as_deref()?, form, initials, scatter, false, taken, scratch, out),
        Hay::Wide(text) => match_in(text, &form.wide, form, initials, scatter, false, taken, scratch, out),
    }
}

/// Like [`match_atom`], but only in one piece at the beginning of a word: the match a
/// corrected spelling or a filter word is after, found without the cost of chains.
pub(crate) fn match_piece(
    hay: Hay<'_>,
    initials: u64,
    form: &Form,
    taken: &[(u16, u16)],
    scratch: &mut Scratch,
    out: Option<&mut Vec<u32>>,
) -> Option<AtomHit> {
    match hay {
        Hay::Ascii(text) => match_in(text, form.ascii.as_deref()?, form, initials, false, true, taken, scratch, out),
        Hay::Wide(text) => match_in(text, &form.wide, form, initials, false, true, taken, scratch, out),
    }
}

#[allow(clippy::too_many_arguments)]
fn match_in<T: Unit>(
    hay: &[T],
    needle: &[T],
    form: &Form,
    initials: u64,
    scatter: bool,
    pieces_only: bool,
    taken: &[(u16, u16)],
    scratch: &mut Scratch,
    mut out: Option<&mut Vec<u32>>,
) -> Option<AtomHit> {
    let n = needle.len();
    if n == 0 || n > hay.len() || hay.len() > u16::MAX as usize {
        return None;
    }
    let pieces_only = pieces_only || form.is_number();
    // A short word can only match where a word begins.
    let starts_a_word = form.first & initials != 0;
    if (n < MIN_INNER || pieces_only) && !starts_a_word {
        return None;
    }
    // The best place where the word stands in one piece.
    let mut best: Option<(u16, usize)> = None;
    let mut from = 0;
    while let Some(at) = T::find(hay, needle, from) {
        from = at + 1;
        if taken.iter().any(|&(start, end)| at < end as usize && (start as usize) < at + n) {
            continue;
        }
        let whole = word_end(hay, at + n);
        let points = if at == 0 {
            PREFIX + if whole { WHOLE } else { 0 }
        } else if word_start(hay, at) {
            WORD + if whole { WHOLE } else { 0 }
        } else if n >= MIN_INNER {
            INNER + if whole { INNER_WHOLE } else { 0 }
        } else {
            0
        };
        if points > best.map_or(0, |b| b.0) {
            best = Some((points, at));
        }
        if points >= WORD + WHOLE {
            break;
        }
    }
    let in_one_piece = |(points, at): (u16, usize), out: Option<&mut Vec<u32>>| {
        if let Some(out) = out {
            out.extend(at as u32..(at + n) as u32);
        }
        AtomHit { points, start: at as u16, scattered: false, piece: n as u16, clean: points >= WORD }
    };
    if let Some(found) = best.filter(|b| b.0 >= WORD) {
        return Some(in_one_piece(found, out));
    }
    if pieces_only {
        return None;
    }
    // Chains and scattered matches need the letters in order at least; most texts that
    // have all the letters do not have them in order, and this is the cheapest way to tell.
    let can_chain = n >= 2 && starts_a_word && form.rest & initials != 0;
    let can_scatter = scatter && n >= MIN_SCATTER && starts_a_word;
    if best.is_none() && (!(can_chain || can_scatter) || !in_order(hay, needle)) {
        return None;
    }
    // A chain has a second run, so a later letter of the word must begin a word too.
    if can_chain && let Some(hit) = chain(hay, needle, taken, scratch, out.as_deref_mut()) {
        return Some(hit);
    }
    if let Some(found) = best {
        return Some(in_one_piece(found, out));
    }
    if can_scatter {
        return scattered(hay, needle, taken, scratch, out);
    }
    None
}

/// Whether position `at` lies in one of the `taken` stretches.
fn is_taken(taken: &[(u16, u16)], at: u32) -> bool {
    taken.iter().any(|&(start, end)| (start as u32..end as u32).contains(&at))
}

/// Whether the characters of `needle` occur in `hay` in the same order.
fn in_order<T: Unit>(hay: &[T], needle: &[T]) -> bool {
    let mut wanted = needle.iter();
    let mut next = wanted.next();
    for unit in hay {
        match next {
            Some(want) if want == unit => next = wanted.next(),
            Some(_) => {}
            None => break,
        }
    }
    next.is_none()
}

/// Cost of one run in a chain; the remainder of a cost counts skipped words.
const RUN: u16 = 16;
const IMPOSSIBLE: u16 = u16::MAX;

/// Lays `needle` over `hay` as runs that each begin a word, in order: `fcbjag` over "fake
/// can be just as good". Prefers few runs, then few words skipped between them.
fn chain<T: Unit>(
    hay: &[T],
    needle: &[T],
    taken: &[(u16, u16)],
    scratch: &mut Scratch,
    out: Option<&mut Vec<u32>>,
) -> Option<AtomHit> {
    let Scratch { words, costs, path, .. } = scratch;
    words.clear();
    for at in 0..hay.len() {
        if !hay[at].is_space() && word_start(hay, at) {
            words.push(at as u16);
            if words.len() == MAX_WORDS {
                break;
            }
        }
    }
    let n = needle.len();
    let count = words.len();
    if count < 2 || !words.iter().any(|&at| hay[at as usize] == needle[0]) {
        return None;
    }
    // costs[p][w]: cheapest way to lay needle[p..] over the words from w on.
    let columns = count + 1;
    costs.clear();
    costs.resize((n + 1) * columns, IMPOSSIBLE);
    costs[n * columns..].fill(0);
    // Cost and length of the best run of needle[p..] that begins word `word`.
    let run = |costs: &[u16], p: usize, word: usize| {
        let start = words[word] as usize;
        let mut best = (IMPOSSIBLE, 0);
        let mut len = 0;
        while p + len < n
            && start + len < hay.len()
            && hay[start + len] == needle[p + len]
            && (len == 0 || !word_start(hay, start + len))
        {
            len += 1;
            let rest = costs[(p + len) * columns + word + 1];
            if rest != IMPOSSIBLE && RUN + rest <= best.0 {
                best = (RUN + rest, len);
            }
        }
        best
    };
    for p in (0..n).rev() {
        for word in (0..count).rev() {
            let here = run(costs, p, word).0;
            let later = costs[p * columns + word + 1];
            let skipped = if later == IMPOSSIBLE || later % RUN == RUN - 1 { IMPOSSIBLE } else { later + 1 };
            costs[p * columns + word] = here.min(skipped);
        }
    }
    // Words before the first run cost nothing.
    let (first, cost) =
        (0..count).map(|word| (word, run(costs, 0, word).0)).min_by_key(|&(word, cost)| (cost, word))?;
    if cost == IMPOSSIBLE {
        return None;
    }
    let runs = (cost / RUN) as usize;
    let skips = (cost % RUN) as usize;
    if runs < 2 || skips > n.saturating_sub(2) {
        return None;
    }
    let every_word = runs == count && skips == 0;
    let tightness = 50 * (n - runs) / (n - 1);
    let points = CHAIN_BASE as usize + if first == 0 { 30 } else { 0 } + if every_word { 70 } else { 0 } + tightness;
    let points = points.saturating_sub(10 * skips.min(5)).clamp(CHAIN_MIN as usize, CHAIN_MAX as usize) as u16;

    // Walk the cheapest chain: its runs tell whether it is clean, and its positions must
    // not fall on what another word of the query took.
    path.clear();
    let mut clean = true;
    let mut p = 0;
    let mut word = first;
    loop {
        let (_, len) = run(costs, p, word);
        if len == 0 {
            break;
        }
        let start = words[word] as usize;
        path.extend(start as u32..(start + len) as u32);
        p += len;
        if p >= n {
            break;
        }
        // A run before the last one is an initial or a whole word.
        if len > 1 && !word_end(hay, start + len) {
            clean = false;
        }
        word += 1;
        while word < count && run(costs, p, word).0 != costs[p * columns + word] {
            word += 1;
        }
        if word >= count {
            break;
        }
    }
    if path.iter().any(|&at| is_taken(taken, at)) {
        return None;
    }
    if let Some(out) = out {
        out.extend_from_slice(path);
    }
    Some(AtomHit { points, start: words[first], scattered: false, piece: 0, clean })
}

/// What the fuzzy matcher gives a word of `n` characters that starts the text: 16 for each
/// character, a doubled word-start bonus of 10 for the first and a carried bonus of 10 for
/// each of the others.
fn perfect_score(n: usize) -> u32 {
    26 * n as u32 + 10
}

/// Letters scattered over the text, accepted when the match begins a word and is tight.
fn scattered<T: Unit>(
    hay: &[T],
    needle: &[T],
    taken: &[(u16, u16)],
    scratch: &mut Scratch,
    out: Option<&mut Vec<u32>>,
) -> Option<AtomHit> {
    let Scratch { matcher, indices, .. } = scratch;
    let matcher = matcher.get_or_insert_with(new_matcher);
    indices.clear();
    let score = matcher.fuzzy_indices(T::utf32(hay), T::utf32(needle), indices)?;
    let first = indices.iter().copied().min()? as usize;
    let last = indices.iter().copied().max()? as usize;
    // A word typed with letters left out, not letters picked from all over the text.
    if first >= hay.len()
        || !word_start(hay, first)
        || last - first >= needle.len() * SCATTER_SPAN
        || indices.iter().any(|&at| is_taken(taken, at))
    {
        return None;
    }
    let quality = score as u32 * 100 / perfect_score(needle.len());
    if quality < SCATTER_QUALITY {
        return None;
    }
    let above = (quality - SCATTER_QUALITY).min(100 - SCATTER_QUALITY);
    let points = SCATTER_MIN as u32 + above * (SCATTER_MAX - SCATTER_MIN) as u32 / (100 - SCATTER_QUALITY);
    if let Some(out) = out {
        out.extend_from_slice(indices);
    }
    Some(AtomHit { points: points as u16, start: first as u16, scattered: true, piece: 0, clean: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn initials(text: &str) -> u64 {
        let chars: Vec<char> = text.chars().collect();
        (0..chars.len())
            .filter(|&at| chars[at] != ' ' && word_start(&chars, at))
            .fold(0, |mask, at| mask | char_bit(chars[at]))
    }

    fn hit(text: &str, word: &str) -> Option<(AtomHit, Vec<u32>)> {
        let form = Form::new(&word.chars().collect::<Vec<_>>(), 0);
        let wide: Vec<char> = text.chars().collect();
        let mut scratch = Scratch::default();
        let mut wide_at = Vec::new();
        let in_wide = match_atom(Hay::Wide(&wide), initials(text), &form, true, &[], &mut scratch, Some(&mut wide_at));
        if text.is_ascii() {
            // The byte and the character paths must agree.
            let mut at = Vec::new();
            let in_ascii =
                match_atom(Hay::Ascii(text.as_bytes()), initials(text), &form, true, &[], &mut scratch, Some(&mut at));
            assert_eq!((in_ascii, &at), (in_wide, &wide_at), "{word:?} in {text:?}");
        }
        in_wide.map(|hit| (hit, wide_at))
    }

    fn points(text: &str, word: &str) -> u16 {
        hit(text, word).map_or(0, |(hit, _)| hit.points)
    }

    #[test]
    fn classes_in_order() {
        let prefix_whole = points("quiet water", "quiet");
        let prefix = points("quiet water", "qui");
        let word_whole = points("quiet water", "water");
        let word = points("quiet water", "wat");
        let acronym = points("quiet water", "qw");
        let inner = points("quiet water", "ate");
        assert_eq!(prefix_whole, PREFIX + WHOLE);
        assert_eq!(prefix, PREFIX);
        assert_eq!(word_whole, WORD + WHOLE);
        assert_eq!(word, WORD);
        assert!((CHAIN_MIN..=CHAIN_MAX).contains(&acronym));
        assert_eq!(inner, INNER);
        assert!(prefix_whole > prefix && prefix > word_whole && word_whole > word && word > acronym && acronym > inner);
        assert_eq!(points("radiohead", "head"), INNER + INNER_WHOLE);
    }

    #[test]
    fn the_best_occurrence_wins() {
        // "at" occurs inside "water" first, then as a word.
        let (found, at) = hit("water at night", "at").unwrap();
        assert_eq!(found.points, WORD + WHOLE);
        assert_eq!(at, vec![6, 7]);
    }

    #[test]
    fn short_words_do_not_match_inside_words() {
        assert_eq!(hit("quiet water", "ie"), None);
        assert_eq!(hit("quiet water", "u"), None);
        assert!(hit("quiet water", "w").is_some());
    }

    #[test]
    fn acronyms_and_word_chains() {
        let (found, at) = hit("fake can be just as good", "fcbjag").unwrap();
        assert_eq!(found.points, CHAIN_BASE + 30 + 70);
        assert_eq!(at, vec![0, 5, 9, 12, 17, 20]);
        let (found, at) = hit("half light", "halfli").unwrap();
        assert!(found.points > CHAIN_BASE + 100, "two long runs: {}", found.points);
        assert_eq!(at, vec![0, 1, 2, 3, 5, 6]);
        // "dj r": a prefix of the first word, then an initial.
        let (_, at) = hit("dj rust", "djr").unwrap();
        assert_eq!(at, vec![0, 1, 3]);
        // The runs must follow the order of the words.
        assert_eq!(hit("water quiet", "qw"), None);
    }

    #[test]
    fn two_initials_must_be_neighbours() {
        assert!(hit("quiet water", "qw").is_some());
        assert_eq!(hit("quiet and deep water", "qw"), None);
        // Longer acronyms may skip a word.
        let (skipping, _) = hit("quiet and deep water", "qdw").unwrap();
        let (dense, _) = hit("quiet deep water", "qdw").unwrap();
        assert!(dense.points > skipping.points);
    }

    #[test]
    fn chains_prefer_fewer_runs() {
        // "sow" could be s-o-w over three words or "so" + "w".
        let (_, at) = hit("some other song of winter", "sow").unwrap();
        assert_eq!(at, vec![11, 12, 19]);
    }

    #[test]
    fn scattered_letters_need_a_tight_match_from_a_word_start() {
        let (found, at) = hit("radiohead", "rdiohd").unwrap();
        assert!(found.scattered);
        assert!((SCATTER_MIN..=SCATTER_MAX).contains(&found.points));
        assert_eq!(at, vec![0, 2, 3, 4, 5, 8]);
        // Far apart.
        assert_eq!(hit("paper lanterns over quiet water", "pansuit"), None);
        // A strong beginning does not excuse letters picked from the rest of the text.
        assert_eq!(hit("sign of the southern cross", "sigur"), None);
        // Tight, but starting inside a word.
        assert_eq!(hit("radiohead", "adohea"), None);
        // Too short to trust.
        assert_eq!(hit("radiohead", "rdh"), None);
    }

    #[test]
    fn the_perfect_score_matches_the_matcher() {
        let mut matcher = new_matcher();
        for word in ["a", "quiet", "paperlanterns", "тихий"] {
            let chars: Vec<char> = word.chars().collect();
            let score = matcher.fuzzy_match(char::utf32(&chars), char::utf32(&chars));
            assert_eq!(score.map(u32::from), Some(perfect_score(chars.len())), "{word}");
        }
    }

    #[test]
    fn other_scripts() {
        assert_eq!(points("тихий свет", "свет"), WORD + WHOLE);
        assert_eq!(points("тихий свет", "тс"), CHAIN_BASE + 30 + 70);
        // Every character of a script without spaces starts a word.
        assert_eq!(points("静かな光", "な光"), WORD + WHOLE);
        assert!(points("静かな光", "静な光") >= CHAIN_MIN);
        // An ASCII-only text cannot hold a Cyrillic word.
        let form = Form::new(&['я'], 0);
        assert_eq!(match_atom(Hay::Ascii(b"quiet"), !0, &form, true, &[], &mut Scratch::default(), None), None);
    }

    #[test]
    fn a_taken_place_is_skipped() {
        let form = Form::new(&['l'], 0);
        let hay = Hay::Ascii(b"lantern light");
        let mut scratch = Scratch::default();
        let free = match_atom(hay, !0, &form, true, &[], &mut scratch, None).unwrap();
        assert_eq!((free.points, free.start, free.piece), (PREFIX, 0, 1));
        let after = match_atom(hay, !0, &form, true, &[(0, 7)], &mut scratch, None).unwrap();
        assert_eq!((after.points, after.start), (WORD, 8));
        assert_eq!(match_atom(hay, !0, &form, true, &[(0, 7), (8, 13)], &mut scratch, None), None);
    }

    #[test]
    fn chains_of_initials_and_whole_words_are_clean() {
        assert!(hit("fake can be just as good", "fcbjag").unwrap().0.clean);
        assert!(hit("half light", "halfli").unwrap().0.clean, "the last run may stop inside its word");
        assert!(hit("dj rust", "djr").unwrap().0.clean);
        assert!(hit("quiet water", "water").unwrap().0.clean);
        // A typo that happens to spell a chain: `wa` cuts "water" short.
        let (found, _) = hit("water tre", "watre").unwrap();
        assert!(found.points >= CHAIN_MIN && !found.clean);
        assert!(!hit("radiohead", "head").unwrap().0.clean, "inside a word");
        assert!(!hit("radiohead", "rdiohd").unwrap().0.clean, "scattered");
    }

    #[test]
    fn chains_and_scattered_letters_keep_off_taken_places() {
        let mut scratch = Scratch::default();
        let form = Form::new(&['q', 'w'], 0);
        let hay = Hay::Ascii(b"quiet water");
        assert!(match_atom(hay, !0, &form, true, &[], &mut scratch, None).is_some());
        assert_eq!(match_atom(hay, !0, &form, true, &[(6, 11)], &mut scratch, None), None);
        let form = Form::new(&"rdiohd".chars().collect::<Vec<_>>(), 0);
        let hay = Hay::Ascii(b"radiohead");
        assert!(match_atom(hay, !0, &form, true, &[], &mut scratch, None).is_some());
        assert_eq!(match_atom(hay, !0, &form, true, &[(8, 9)], &mut scratch, None), None);
    }

    #[test]
    fn numbers_match_as_numbers() {
        // The digits of two numbers do not chain or scatter into a third.
        assert_eq!(hit("misplaced misanthropy 2016 2026", "2020"), None);
        assert_eq!(hit("misplaced misanthropy 2016 2026", "2026").map(|(hit, _)| hit.points), Some(WORD + WHOLE));
        // A number typed so far is the beginning of a number.
        assert_eq!(points("live 2020", "202"), WORD);
        assert_eq!(points("2024", "202"), PREFIX);
        assert_eq!(points("the 2020s", "2020"), WORD);
        // Never inside a number, nor inside a word.
        assert_eq!(hit("12020", "2020"), None);
        assert_eq!(hit("ok2020", "2020"), None);
        assert_eq!(hit("1 2 3 4", "1234"), None);
        // Letters and digits together keep the rules of words.
        assert!(hit("blink 182", "b182").is_some());
        assert_eq!(points("ok2 live", "ok2"), PREFIX + WHOLE);
        assert!(!Form::new(&['o', 'k', '2'], 0).is_number());
        assert!(Form::new(&['2', '0'], 0).is_number());
        assert!(!Form::new(&[], 0).is_number());
    }

    #[test]
    fn degenerate_input() {
        assert_eq!(hit("", "a"), None);
        assert_eq!(hit("a", "ab"), None);
        assert_eq!(hit("quiet", ""), None);
        let long = "ab ".repeat(400);
        assert!(hit(long.trim_end(), "abab").is_some());
    }
}
