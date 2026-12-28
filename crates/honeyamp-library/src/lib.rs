//! The music library of honeyamp: everything the player knows about the music on disk.
//!
//! The library folders are read-only for this crate. What it learns from them is kept in
//! a cache folder of the caller's choice and can be deleted at any time.
//!
//! # The parts
//!
//! - [`Library`]: the model. Artists, albums and tracks, held in memory as plain data.
//!   Identity comes from MusicBrainz IDs where the tags have them; every track and album
//!   has a stable key ([`TrackKey`], [`AlbumKey`]) that survives moving and re-encoding.
//! - [`LibraryStore`]: opens the library from its cache in a few milliseconds and brings
//!   it up to date with [`rescan`](LibraryStore::rescan), which reads only new and changed
//!   files and reports what changed ([`Changes`]) and what could not be used
//!   ([`Problem`]).
//! - [`notes`]: warnings about an album's tags ([`TagNote`]), worked out while the model
//!   is built: missing MusicBrainz IDs, loudness tags, year or cover, numbering that does
//!   not add up, an artist matched by name.
//! - [`watch`](mod@watch): optional file system watching that says which folders to
//!   rescan; [`mounts`] tells when drives come and go, and [`available_roots`] which
//!   library folders can be reached.
//! - [`lyrics`]: the synced lyrics of all tracks, loaded apart from the model; [`lrc`] is
//!   the parser.
//! - [`covers`]: thumbnails, dominant colours and blurred backdrops, made on worker
//!   threads and cached on disk.
//!
//! # Example
//!
//! ```no_run
//! use honeyamp_library::{LibraryStore, ScanOptions};
//!
//! # fn main() -> Result<(), honeyamp_library::Error> {
//! let (mut store, _report) = LibraryStore::open("/path/to/cache")?;
//! if store.roots().is_empty() {
//!     store.set_roots(["/path/to/music".into()])?;
//! }
//! // The library from the last run is available at once; this brings it up to date.
//! let outcome = store.rescan(&ScanOptions::default(), &|_progress| {});
//! for album in &outcome.library.albums {
//!     println!("{} - {} ({} tracks)", album.artist, album.title, album.track_count);
//! }
//! for problem in &outcome.problems {
//!     eprintln!("{problem}");
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # What the scanner expects, and what it tolerates
//!
//! The layout it is written for is
//! `<album artist>/<YYYY> - <album>/<disc>-<NN>. [<artist> - ]<title>.<ext>` with a
//! `cover.jpg` and one `.lrc` per track next to the audio, tagged by MusicBrainz Picard.
//! Opus, FLAC and MP3 files are read. Tags always win over names; names fill in for
//! missing tags; the artist folder's name is never used. The leftovers of Syncthing and of
//! operating systems ([`names::is_ignored`]) and albums marked as incomplete
//! ([`names::INCOMPLETE_MARKER`]) are skipped; any other name is scanned, a leading dot
//! or not. A folder that cannot be listed keeps what was known about it.

mod assemble;
mod caf;
pub mod covers;
mod db;
mod diff;
mod error;
pub mod export;
pub mod ids;
pub use honeyamp_lrc as lrc;
pub mod lyrics;
pub mod model;
pub mod mounts;
pub mod names;
pub mod notes;
pub mod priority;
pub mod problem;
mod scan;
mod snapshot;
mod store;
mod tag_reader;
mod tags;
mod versions;
mod walk;
pub mod watch;

pub use diff::{Changes, KeyMoves};
pub use error::{Error, Result};
pub use ids::{AlbumKey, ArtistKey, Mbid, StableKey, TrackKey};
pub use lyrics::{LyricLine, LyricsReport, LyricsStore, StaleLyrics, TrackLyrics};
pub use model::{
    Album, AlbumId, AlbumKind, AlbumLoudness, Artist, ArtistId, AudioInfo, Codec, Cover, CoverKey, EmbeddedLyrics,
    EmbeddedPicture, FileStamp, GenreId, Library, LibraryGeneration, Loudness, PartialDate, Rgb, Sidecar, Track,
    TrackId, UnreadableFile,
};
pub use notes::{AlbumNotes, TagNote, TrackPosition};
pub use problem::{Problem, ProblemKind};
pub use scan::{RootProbe, ScanOptions, ScanProgress, ScanStats, available_roots};
pub use store::{LibraryStore, OpenReport, OpenSource, RecordingProfile, ScanOutcome};
pub use versions::{SavedRecording, TrackVersions};

/// Whether the scanner recognizes this file extension, without the dot.
pub fn is_audio_extension(extension: &str) -> bool {
    model::FileFormat::from_extension(extension).is_some()
}
