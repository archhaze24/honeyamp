//! Identifiers: MusicBrainz IDs and the stable keys of tracks, albums and artists.
//!
//! A stable key does not depend on where a file lies or how it is encoded: it is the
//! MusicBrainz ID from the tags when there is one, and a hash of the names otherwise. The
//! FLAC and the Opus copy of one album therefore share their keys, and data stored under
//! a key (play counts, lyric offsets) survives moving or re-encoding the files. Keys made
//! from names are as stable as the names; each key type says where that ends.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use xxhash_rust::xxh3::xxh3_128;

/// A MusicBrainz identifier, stored as the 16 raw bytes of the UUID.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mbid(pub [u8; 16]);

impl Mbid {
    /// The special-purpose artist MusicBrainz uses for compilations ("Various Artists").
    pub const VARIOUS_ARTISTS: Mbid =
        Mbid([0x89, 0xad, 0x4a, 0xc3, 0x39, 0xf7, 0x47, 0x0e, 0x96, 0x3a, 0x56, 0x50, 0x9c, 0x54, 0x63, 0x77]);

    /// Parses the canonical `8-4-4-4-12` hex form (case-insensitive, surrounding
    /// whitespace ignored). The all-zero UUID is not an identifier.
    pub fn parse(text: &str) -> Option<Mbid> {
        let text = text.trim().as_bytes();
        if text.len() != 36 {
            return None;
        }
        let mut out = [0u8; 16];
        let mut filled = 0;
        let mut high: Option<u8> = None;
        for (i, &byte) in text.iter().enumerate() {
            if matches!(i, 8 | 13 | 18 | 23) {
                if byte != b'-' {
                    return None;
                }
                continue;
            }
            let nibble = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return None,
            };
            match high.take() {
                None => high = Some(nibble),
                Some(h) => {
                    *out.get_mut(filled)? = (h << 4) | nibble;
                    filled += 1;
                }
            }
        }
        (filled == 16 && out != [0u8; 16]).then_some(Mbid(out))
    }

    /// Extracts every identifier from a value that may hold several of them, whatever
    /// separates them (`/`, `;`, NUL, spaces: taggers disagree).
    pub fn parse_all(text: &str) -> Vec<Mbid> {
        text.split(|c: char| !(c.is_ascii_hexdigit() || c == '-')).filter_map(Mbid::parse).collect()
    }
}

impl fmt::Display for Mbid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, byte) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Mbid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mbid({self})")
    }
}

/// A key that stays the same when files are moved, renamed or re-encoded.
///
/// The text form is `mb:<uuid>` for a MusicBrainz ID and `h:<32 hex digits>` for a hash
/// of names; [`FromStr`] reads both back.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StableKey {
    /// A MusicBrainz ID taken from the tags.
    Mbid(Mbid),
    /// A hash of normalized names, used when the tags carry no ID.
    Hash([u8; 16]),
}

impl StableKey {
    /// Hashes `parts` under a `domain` that keeps keys of different kinds apart.
    fn hash(domain: &str, parts: &[&str]) -> StableKey {
        let mut input = Vec::with_capacity(domain.len() + parts.iter().map(|p| p.len() + 1).sum::<usize>());
        input.extend_from_slice(domain.as_bytes());
        for part in parts {
            input.push(0x1f);
            input.extend_from_slice(part.as_bytes());
        }
        StableKey::Hash(xxh3_128(&input).to_be_bytes())
    }

    /// The MusicBrainz ID behind the key, if it is one.
    pub fn mbid(&self) -> Option<Mbid> {
        match self {
            StableKey::Mbid(id) => Some(*id),
            StableKey::Hash(_) => None,
        }
    }

    /// The 16 bytes of the key without its kind.
    pub fn bytes(&self) -> &[u8; 16] {
        match self {
            StableKey::Mbid(id) => &id.0,
            StableKey::Hash(hash) => hash,
        }
    }
}

impl fmt::Display for StableKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StableKey::Mbid(id) => write!(f, "mb:{id}"),
            StableKey::Hash(hash) => {
                f.write_str("h:")?;
                hash.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
            }
        }
    }
}

impl fmt::Debug for StableKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A stable key's text form could not be read back.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a stable key: {0:?}")]
pub struct ParseKeyError(pub String);

impl FromStr for StableKey {
    type Err = ParseKeyError;

    fn from_str(text: &str) -> Result<StableKey, ParseKeyError> {
        let error = || ParseKeyError(text.to_string());
        if let Some(uuid) = text.strip_prefix("mb:") {
            return Mbid::parse(uuid).map(StableKey::Mbid).ok_or_else(error);
        }
        let hex = text
            .strip_prefix("h:")
            .filter(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(error)?;
        let mut hash = [0u8; 16];
        for (i, byte) in hash.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| error())?;
        }
        Ok(StableKey::Hash(hash))
    }
}

/// Normalizes a name for hashing and for comparing spellings: NFC, lower case, runs of
/// whitespace collapsed to one space.
pub fn fold_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for word in name.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.nfc().flat_map(char::to_lowercase));
    }
    out
}

macro_rules! key_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub StableKey);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }

        impl FromStr for $name {
            type Err = ParseKeyError;

            fn from_str(text: &str) -> Result<$name, ParseKeyError> {
                text.parse().map($name)
            }
        }
    };
}

key_type! {
    /// Stable key of an artist: the MusicBrainz artist ID, or a hash of the folded name.
    ///
    /// A credit without an ID takes the ID when a file of the same folder pairs that name
    /// with exactly one ID, or else when exactly one ID carries the name anywhere in the
    /// library; otherwise it is keyed by its name. The limit: the key of such a credit
    /// depends on the rest of the library. It turns into the ID when an album of the
    /// artist with IDs is added, and back into the name hash when that album goes or a
    /// second artist with an ID and the same name turns up.
    ArtistKey
}

key_type! {
    /// Stable key of an album: the MusicBrainz release ID, or a hash of the folded album
    /// artist and title.
    ///
    /// Without a release ID, the album artist is the `ALBUMARTIST` tag, else the artist
    /// credited first on more than half of the tracks, else "Various Artists"; the title
    /// is the `ALBUM` tag. The limits: an album without an `ALBUM` tag is titled after
    /// its folder, so renaming the folder changes the key; one without `ALBUMARTIST` can
    /// change its key when tracks come or go and a different artist gains or loses the
    /// majority.
    AlbumKey
}

key_type! {
    /// Stable key of a track: the MusicBrainz release-track ID, or a hash built from the
    /// release and recording IDs and the position, or from the folded album artist,
    /// album, disc, track number and title.
    ///
    /// The fallbacks share the limits of [`AlbumKey`], and the position may come from the
    /// file name when the tags have none, so renaming such a file can change the key.
    TrackKey
}

impl ArtistKey {
    /// The key of an artist known by MusicBrainz ID.
    pub fn from_mbid(id: Mbid) -> ArtistKey {
        ArtistKey(StableKey::Mbid(id))
    }

    /// The key of an artist known only by name.
    pub fn from_name(name: &str) -> ArtistKey {
        ArtistKey(StableKey::hash("artist", &[&fold_name(name)]))
    }
}

impl AlbumKey {
    /// Group tracks from the same music source without matching a local album.
    pub fn from_source(provider: &str, artist: &str, album: &str) -> Self {
        Self(StableKey::hash("source-album", &[provider, artist, album]))
    }

    /// The key of a release known by MusicBrainz ID.
    pub fn from_mbid(id: Mbid) -> AlbumKey {
        AlbumKey(StableKey::Mbid(id))
    }

    /// The key of an album known only by its album artist and title.
    pub fn from_names(album_artist: &str, title: &str) -> AlbumKey {
        AlbumKey(StableKey::hash("album", &[&fold_name(album_artist), &fold_name(title)]))
    }

    /// The key of the group of tracks of one artist that belong to no album.
    pub fn non_album(artist: ArtistKey) -> AlbumKey {
        AlbumKey(StableKey::hash("non-album", &[&artist.to_string()]))
    }
}

impl TrackKey {
    /// An opaque ID scoped to a music source, independent of expiring URLs.
    pub fn from_source(provider: &str, id: &str) -> Self {
        Self(StableKey::hash("source-track", &[provider, id]))
    }

    /// The key of a track known by its MusicBrainz release-track ID.
    pub fn from_mbid(release_track: Mbid) -> TrackKey {
        TrackKey(StableKey::Mbid(release_track))
    }

    /// The key of a track whose tags carry the release and recording IDs but no
    /// release-track ID.
    pub fn from_release(release: Mbid, recording: Mbid, disc: u16, number: Option<u16>) -> TrackKey {
        let position = position_text(disc, number);
        TrackKey(StableKey::hash("track-mb", &[&release.to_string(), &recording.to_string(), &position]))
    }

    /// A different FLAC master at the same named track position.
    pub(crate) fn for_master(self, signature: [u8; 16], rate: u32, bits: Option<u8>, channels: u8, ms: u32) -> Self {
        let version = format!("{:032x}/{rate}/{}/{channels}/{ms}", u128::from_be_bytes(signature), bits.unwrap_or(0));
        Self(StableKey::hash("track-flac", &[&self.to_string(), &version]))
    }

    /// The key of a track without MusicBrainz IDs.
    pub fn from_names(album_artist: &str, album: &str, disc: u16, number: Option<u16>, title: &str) -> TrackKey {
        let position = position_text(disc, number);
        TrackKey(StableKey::hash("track", &[&fold_name(album_artist), &fold_name(album), &position, &fold_name(title)]))
    }
}

fn position_text(disc: u16, number: Option<u16>) -> String {
    match number {
        Some(number) => format!("{disc}-{number}"),
        None => format!("{disc}-"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

    #[test]
    fn mbid_round_trip() {
        let id = Mbid::parse(ID).expect("valid");
        assert_eq!(id.to_string(), ID);
        assert_eq!(Mbid::parse(&ID.to_uppercase()), Some(id));
        assert_eq!(Mbid::parse(&format!("  {ID}\n")), Some(id));
    }

    #[test]
    fn mbid_rejects_garbage() {
        for bad in [
            "",
            "not-a-uuid",
            "0f1e2d3c4b5a69788796a5b4c3d2e1f0aaaa",
            "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1fz",
            "00000000-0000-0000-0000-000000000000",
            "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1fй",
        ] {
            assert_eq!(Mbid::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn several_ids_in_one_value() {
        let other = "1f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
        for separator in ["/", "; ", "\0", " "] {
            let ids = Mbid::parse_all(&format!("{ID}{separator}{other}"));
            assert_eq!(ids, vec![Mbid::parse(ID).expect("valid"), Mbid::parse(other).expect("valid")]);
        }
        assert!(Mbid::parse_all("nothing here").is_empty());
    }

    #[test]
    fn various_artists_constant() {
        assert_eq!(Mbid::VARIOUS_ARTISTS.to_string(), "89ad4ac3-39f7-470e-963a-56509c546377");
    }

    #[test]
    fn keys_have_a_text_form() {
        let id = Mbid::parse(ID).expect("valid");
        let key = TrackKey::from_mbid(id);
        assert_eq!(key.to_string(), format!("mb:{ID}"));
        assert_eq!(key.to_string().parse::<TrackKey>(), Ok(key));

        let key = AlbumKey::from_names("The Tin Foxes", "Quiet Water");
        let text = key.to_string();
        assert!(text.starts_with("h:") && text.len() == 34, "{text}");
        assert_eq!(text.parse::<AlbumKey>(), Ok(key));

        for bad in [
            "",
            "mb:",
            "mb:xyz",
            "h:12",
            "x:0f1e",
            "h:+f1e2d3c4b5a69788796a5b4c3d2e1f0",
            "h:zz1e2d3c4b5a69788796a5b4c3d2e1f0",
        ] {
            assert!(bad.parse::<StableKey>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn name_keys_ignore_case_spacing_and_normalization() {
        assert_eq!(ArtistKey::from_name("The  Tin Foxes "), ArtistKey::from_name("the tin foxes"));
        // "é" precomposed and as "e" + combining acute.
        assert_eq!(ArtistKey::from_name("Caf\u{e9}"), ArtistKey::from_name("Cafe\u{301}"));
        assert_ne!(ArtistKey::from_name("Tin Foxes"), ArtistKey::from_name("The Tin Foxes"));
    }

    #[test]
    fn keys_of_different_kinds_do_not_collide() {
        let artist = ArtistKey::from_name("Quiet Water");
        let album = AlbumKey::from_names("", "Quiet Water");
        assert_ne!(artist.0, album.0);
        assert_ne!(AlbumKey::from_names("a", "b c"), AlbumKey::from_names("a b", "c"));
    }

    #[test]
    fn name_hashes_are_pinned() {
        // These values are stored by other parts of the player; they must never change.
        assert_eq!(ArtistKey::from_name("The Tin Foxes").to_string(), "h:7f9fc1ab3e886b9d7c3173c17823f661");
        assert_eq!(
            TrackKey::from_names("The Tin Foxes", "Quiet Water", 1, Some(4), "Lanterns").to_string(),
            "h:9e90a6324fefe8caab80460942063b36"
        );
    }

    #[test]
    fn track_keys_depend_on_position() {
        let a = TrackKey::from_names("x", "y", 1, Some(1), "z");
        assert_ne!(a, TrackKey::from_names("x", "y", 2, Some(1), "z"));
        assert_ne!(a, TrackKey::from_names("x", "y", 1, None, "z"));
        let release = Mbid::parse(ID).expect("valid");
        assert_ne!(
            TrackKey::from_release(release, release, 1, Some(1)),
            TrackKey::from_release(release, release, 1, Some(2))
        );
    }
}
