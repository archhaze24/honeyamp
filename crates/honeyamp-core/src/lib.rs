//! The player logic of honeyamp, independent of the interface.
//!
//! # The parts
//!
//! - [`player`]: the player itself. It puts the library, the audio engine and search
//!   together behind one handle that an interface drives with non-blocking calls and that
//!   publishes its state as updates. Start here.
//! - [`catalog`]: the library with one copy of every album, as the player uses it.
//! - [`browse`]: the units of a browse view (albums, or groups of them by artist, year,
//!   decade or genre), ordered, with their letters for the letter index.
//! - [`queue`]: the play queue of albums and tracks, with "play next", "add to queue",
//!   random albums, shuffle by tracks or albums, "previous" that restarts the track, and
//!   what to do when the queue ends.
//! - [`gain`]: whether a track plays with its album or track loudness value, chosen by
//!   what the queue holds.
//! - [`history`]: when listening counts as a play.
//! - [`store`]: the user's own data in SQLite (listening history, play counts, lyric
//!   offsets, the saved session), keyed by the library's stable keys. Never in the music
//!   folders.
//! - [`config`]: the TOML config file, with typed errors that point into the file and
//!   warnings for unknown keys.
//! - [`command`]: the registry of named commands shared by the keymap, the `:` command
//!   line, the command line interface and global hotkeys.
//! - [`keys`] and [`keymap`]: vim-style key notation and the bindings per context.
//! - [`net`]: what is fetched from the network (lyrics from LRCLIB, artist pictures) and
//!   the one switch over all of it.
//! - [`paths`]: where the config, the user data and the cache live.
//!
//! Tracks and albums are identified by their stable keys ([`library::TrackKey`],
//! [`library::AlbumKey`]); the queue and the user data store hold them in their text form
//! (`mb:<uuid>` or `h:<32 hex digits>`). The crates the player is built on are re-exported
//! as [`library`] and [`audio`], so that their types can be named without depending on
//! them directly.
//!
//! # Example
//!
//! ```
//! use std::path::PathBuf;
//! use honeyamp_core::queue::{Advance, Placement, Queue, QueueEndPolicy, Track};
//!
//! let album = |key: &str, count: usize| -> Vec<Track> {
//!     (1..=count)
//!         .map(|n| Track {
//!             remote: None,
//!             key: format!("h:{key}{n}"),
//!             album_key: format!("h:{key}"),
//!             path: PathBuf::from(format!("/music/{key}/{n}.flac")),
//!         })
//!         .collect()
//! };
//!
//! let mut queue = Queue::new();
//! let first = queue.play_album(album("a", 2), None)?;
//! queue.insert_album(album("b", 1), Placement::End)?;
//! assert_eq!(queue.track(first).map(|t| t.key.as_str()), Some("h:a1"));
//! assert_eq!(queue.next(QueueEndPolicy::Stop), Advance::Play(1));
//! assert_eq!(queue.next(QueueEndPolicy::Stop), Advance::Play(2));
//! assert!(matches!(queue.next(QueueEndPolicy::Stop), Advance::End(_)));
//! # Ok::<(), honeyamp_core::queue::QueueError>(())
//! ```

pub mod browse;
pub mod catalog;
pub mod command;
pub mod config;
pub mod gain;
pub mod history;
mod history_sync;
pub mod keymap;
pub mod keys;
pub mod media_cache;
pub mod net;
pub mod paths;
pub mod player;
pub mod queue;
pub mod share_archive;
pub mod sound;
pub mod store;
pub mod task;
#[cfg(test)]
mod testlib;

pub use honeyamp_audio as audio;
pub use honeyamp_library as library;
