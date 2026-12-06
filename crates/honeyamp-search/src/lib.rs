//! Instant search over names and lyrics for honeyamp.
//!
//! The crate searches a music library that lives in memory: albums, artists and tracks by
//! name, lyric lines by content. It is made to be called on every keystroke.
//!
//! # Feeding it
//!
//! The caller owns the library and hands over plain data: [`Item`]s for the names and
//! [`LyricSource`]s for the lyrics, identified by the caller's own numbers.
//! [`SearchEngine::build_names`] and [`SearchEngine::build_lyrics`] turn them into
//! immutable indexes, which [`SearchEngine::set_snapshot`] puts to use together under a
//! new generation number. When the library changes, build new indexes and set them; with
//! four threads, building takes a few tens of milliseconds for the names of 100 000 tracks
//! and a few hundred for their lyrics, on threads of its own while searches go on.
//!
//! # Asking it
//!
//! [`Query::parse`] prepares what the user typed, once. [`SearchEngine::search_names`]
//! returns albums, artists and tracks, [`SearchEngine::search_lyrics`] returns lyric
//! lines; both take a [`Cancel`] handle, which a [`QueryChannel`] per search field hands
//! out so that a newer keystroke stops an older query. Results come in sections of a fixed
//! order with a total per section, carry the generation of the snapshot they came from,
//! and say which parts of the original strings matched.
//!
//! A filter over a whole list needs every match rather than the best ones:
//! [`SearchEngine::match_names`] and [`SearchEngine::match_lyric_tracks`] return the
//! identifiers of all matching items and tracks, by the same rules, without ranking them.
//!
//! # What matches
//!
//! Both sides are [folded](fold): case, diacritics and punctuation do not matter. Names
//! match word by word, in any order: by beginnings of words, by initials (`fcbjag` finds
//! "Fake Can Be Just as Good"), inside words, and loosely as scattered letters. A query is
//! also read as if typed on the other keyboard layout (US and Russian), a Latin query finds
//! Cyrillic names by transliteration, and the words of a query that matches nothing are
//! corrected against the library's own vocabulary ([`NameHit::correction`] says to what).
//! `year:`, `genre:`, `artist:` and `album:` filter the results, see [`Filter`]. Lyrics
//! match the query's text as a substring of a line.

mod engine;
mod error;
mod fold;
mod hays;
mod layout;
mod lyrics;
mod matching;
mod names;
mod query;
mod text;
mod translit;
mod typo;
mod vocab;

pub use engine::{Cancel, QueryChannel, SearchEngine, SearchOptions, SearchResults};
pub use error::{Cancelled, Error};
pub use fold::fold;
pub use lyrics::{LyricHit, LyricIndex, LyricMatches, LyricResults, LyricSource, TrackLyrics};
pub use names::{Item, Kind, NameHit, NameIndex, NameMatches, NameResults, SectionResults};
pub use query::{Filter, FilterField, Interpretation, MAX_QUERY_CHARS, Query};
