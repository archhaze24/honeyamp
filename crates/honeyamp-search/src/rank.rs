//! How results are ordered: by how precisely they match, then by what the listener picked
//! and plays.
//!
//! Every match falls into a [`Tier`], the same scale for every field: a name, an album, an
//! artist, a year, a genre. Within a tier a match in the name comes before one in another
//! field, and words found in one field before words spread over several ([`Place`]); among
//! guesses, the more precise guess first ([`Relevance::detail`]). Only
//! then do the listener's own picks for similar queries ([`Query::with_boosts`]) and the
//! item's popularity count, and last the finer score of the match. Popularity never lifts
//! an item above a more precise one.
//!
//! [`Query::with_boosts`]: crate::Query::with_boosts

use std::cmp::Ordering;

/// How precisely a query matched, the most precise first.
///
/// For a query of several words, the item's tier is the one of its least precise word,
/// unless every word together equals a whole field, which is [`Tier::Exact`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    /// The whole field equals the query: the title "Rock", the genre "Rock", the year
    /// 2020, the artist "Low".
    Exact = 1,
    /// Every word is a whole word of a field: "Rock Bottom", "Indie Rock" for `rock`.
    Word = 2,
    /// A word begins a word of a field, or the words are initials or whole words run
    /// together: "Rockets" for `rock`, "Fake Can Be Just as Good" for `fcbjag`.
    Prefix = 3,
    /// A word sits inside a word: "Krautrock" for `rock`.
    Inside = 4,
    /// A guess: a corrected typo, the other keyboard layout, a partial transliteration,
    /// letters scattered over a word.
    Loose = 5,
    /// Only a lyric line matched.
    Lyrics = 6,
}

impl Tier {
    /// The tier numbered `number` as the variants are; anything past them is lyrics.
    pub(crate) fn from_number(number: u64) -> Tier {
        match number {
            1 => Tier::Exact,
            2 => Tier::Word,
            3 => Tier::Prefix,
            4 => Tier::Inside,
            5 => Tier::Loose,
            _ => Tier::Lyrics,
        }
    }
}

/// Where the words of a query matched, within one tier: the name first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// Every word in the name (the title of an album or track, an artist's name).
    Name = 0,
    /// Every word in one other field: the artist, the album, the year, the genres.
    Field = 1,
    /// The words spread over several fields.
    Spread = 2,
}

impl Place {
    fn from_number(number: u64) -> Place {
        match number {
            0 => Place::Name,
            1 => Place::Field,
            _ => Place::Spread,
        }
    }
}

/// How relevant a result is: compared tier first, then place, the listener's picks,
/// popularity and the score of the match. A greater `Relevance` is the more relevant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Relevance {
    /// How precisely it matched.
    pub tier: Tier,
    /// Within [`Tier::Loose`], how precisely the guess matched: a corrected word that is a
    /// whole title before one that only begins a word. The same as `tier` otherwise.
    pub detail: Tier,
    /// Where the words matched.
    pub place: Place,
    /// How often the listener picked it for a query like this one, from 0 to 1000; see
    /// [`Query::with_boosts`](crate::Query::with_boosts).
    pub boost: u16,
    /// Its popularity, from 0 to 1000 ([`Item::popularity`](crate::Item::popularity)).
    pub popularity: u16,
    /// The finer score of the match, as [`NameHit::score`](crate::NameHit::score).
    pub score: u32,
}

/// The largest boost and popularity.
pub(crate) const PER_MILLE: u16 = 1000;
/// Bits of the score kept in a packed rank.
const SCORE_BITS: u32 = 20;

impl Relevance {
    // The upper bits hold every criterion before the score. At least
    // 32 low bits remain for the full score or a score and a tie-breaker.
    fn prefix(self) -> u64 {
        (7 - self.tier as u64) << 61
            | (7 - self.detail as u64) << 58
            | (3 - self.place as u64) << 56
            | (self.boost.min(PER_MILLE) as u64) << 46
            | (self.popularity.min(PER_MILLE) as u64) << 36
    }

    /// A sortable key for ranking large lists without recomputing relevance
    /// on every comparison. Higher keys rank first.
    pub fn sort_key(self) -> impl Ord + Copy {
        self.prefix() | u64::from(self.score)
    }

    /// A key that leaves the low 16 bits for a tie-breaker. Keep the full
    /// score separately to distinguish values beyond the packed range.
    pub(crate) fn pack(&self) -> u64 {
        self.prefix() | ((self.score.min((1 << SCORE_BITS) - 1) as u64) << 16)
    }

    /// The relevance a packed rank stands for, with the score kept beside it.
    pub(crate) fn unpack(rank: u64, score: u32) -> Relevance {
        Relevance {
            tier: Tier::from_number(7 - (rank >> 61)),
            detail: Tier::from_number(7 - (rank >> 58 & 7)),
            place: Place::from_number(3 - (rank >> 56 & 3)),
            boost: (rank >> 46 & 1023) as u16,
            popularity: (rank >> 36 & 1023) as u16,
            score,
        }
    }
}

impl PartialOrd for Relevance {
    fn partial_cmp(&self, other: &Relevance) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Relevance {
    fn cmp(&self, other: &Relevance) -> Ordering {
        self.sort_key().cmp(&other.sort_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relevance(tier: Tier, place: Place, boost: u16, popularity: u16, score: u32) -> Relevance {
        Relevance { tier, detail: tier, place, boost, popularity, score }
    }

    #[test]
    fn a_precise_guess_comes_first_among_guesses() {
        let guess = |detail: Tier, popularity: u16| Relevance {
            detail,
            ..relevance(Tier::Loose, Place::Name, 0, popularity, 1)
        };
        assert!(guess(Tier::Exact, 0) > guess(Tier::Word, 1000), "a corrected whole title first");
        assert!(guess(Tier::Exact, 1000) < relevance(Tier::Inside, Place::Spread, 0, 0, 0), "still a guess");
    }

    #[test]
    fn tier_first_then_place_picks_popularity_and_score() {
        let exact_field = relevance(Tier::Exact, Place::Field, 0, 0, 400);
        let word_name = relevance(Tier::Word, Place::Name, 1000, 1000, 1100);
        assert!(exact_field > word_name, "nothing lifts an item over a more precise one");
        let exact_name = relevance(Tier::Exact, Place::Name, 0, 0, 1);
        assert!(exact_name > exact_field, "the name first within a tier");
        let picked = relevance(Tier::Word, Place::Name, 10, 0, 1);
        assert!(picked > relevance(Tier::Word, Place::Name, 0, 1000, 1100), "picks before popularity");
        assert!(relevance(Tier::Word, Place::Name, 0, 5, 1) > relevance(Tier::Word, Place::Name, 0, 4, 9000));
        assert!(relevance(Tier::Loose, Place::Spread, 0, 0, 0) > relevance(Tier::Lyrics, Place::Name, 1000, 0, 0));
    }

    #[test]
    fn sorting_keeps_the_full_score_below_all_other_criteria() {
        let rank = |popularity, score| relevance(Tier::Word, Place::Name, 0, popularity, score);
        let at_limit = rank(0, (1 << SCORE_BITS) - 1);
        let above = rank(0, u32::MAX);
        assert_eq!(at_limit.pack(), above.pack());
        assert!(at_limit.sort_key() < above.sort_key());
        assert!(above.sort_key() < rank(1, 0).sort_key());
    }

    #[test]
    fn packing_round_trips() {
        for tier in [Tier::Exact, Tier::Word, Tier::Prefix, Tier::Inside, Tier::Loose, Tier::Lyrics] {
            for place in [Place::Name, Place::Field, Place::Spread] {
                let original = relevance(tier, place, 999, 7, 1234);
                assert_eq!(Relevance::unpack(original.pack() | 0xffff, 1234), original);
            }
        }
        // Out of range values are clamped, not spilled into other parts.
        let clamped = relevance(Tier::Word, Place::Name, u16::MAX, u16::MAX, u32::MAX);
        let back = Relevance::unpack(clamped.pack(), 5);
        assert_eq!((back.tier, back.place, back.boost, back.popularity), (Tier::Word, Place::Name, 1000, 1000));
    }
}
