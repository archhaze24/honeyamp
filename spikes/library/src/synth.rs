//! Synthetic large library: the real model replicated with varied strings.
//!
//! Copy 0 is the real data. In every further copy each word is replaced by another word of
//! the same script and length taken from the library itself, so the text keeps realistic
//! letter statistics, word lengths and line shapes without being a plain duplicate.

use std::collections::HashMap;

use crate::model::{Library, LyricsStore, Mbid, TrackLyrics};

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Script {
    Ascii,
    Cyrillic,
    Other,
}

fn bucket_of(word: &str) -> (Script, usize) {
    let script = if word.is_ascii() {
        Script::Ascii
    } else if word.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)) {
        Script::Cyrillic
    } else {
        Script::Other
    };
    (script, word.chars().count().min(14))
}

/// Replaces words by other words of the same shape.
pub struct Varier {
    buckets: Vec<Vec<String>>,
    /// Word -> (bucket, position in the bucket).
    position: HashMap<String, (u32, u32)>,
}

impl Varier {
    pub fn new<'a>(texts: impl Iterator<Item = &'a str>) -> Varier {
        let mut by_bucket: HashMap<(Script, usize), Vec<&str>> = HashMap::new();
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for text in texts {
            for word in text.split_whitespace() {
                if seen.insert(word) {
                    by_bucket.entry(bucket_of(word)).or_default().push(word);
                }
            }
        }
        let mut keys: Vec<(Script, usize)> = by_bucket.keys().copied().collect();
        keys.sort();
        let mut buckets = Vec::with_capacity(keys.len());
        let mut position = HashMap::with_capacity(seen.len());
        for (b, key) in keys.iter().enumerate() {
            let mut words = by_bucket.remove(key).unwrap_or_default();
            words.sort_unstable();
            for (i, word) in words.iter().enumerate() {
                position.insert(word.to_string(), (b as u32, i as u32));
            }
            buckets.push(words.into_iter().map(str::to_string).collect());
        }
        Varier { buckets, position }
    }

    /// The text as it appears in copy number `copy`. Copy 0 is unchanged.
    pub fn vary(&self, text: &str, copy: usize) -> String {
        if copy == 0 {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len() + 8);
        for word in text.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            match self.position.get(word) {
                Some(&(b, i)) => {
                    let bucket = &self.buckets[b as usize];
                    // 7919 is prime: successive copies land far apart in the bucket.
                    out.push_str(&bucket[(i as usize + copy * 7919) % bucket.len()]);
                }
                None => out.push_str(word),
            }
        }
        out
    }
}

fn vary_id(id: Option<Mbid>, copy: usize) -> Option<Mbid> {
    id.map(|m| vary_one(m, copy))
}

fn vary_one(mut id: Mbid, copy: usize) -> Mbid {
    let bytes = (copy as u32).to_le_bytes();
    for (i, b) in bytes.iter().enumerate() {
        id.0[12 + i] ^= b;
    }
    id
}

/// Replicates the library until it has at least `target_tracks` tracks.
pub fn multiply(lib: &Library, lyrics: &LyricsStore, target_tracks: usize) -> (Library, LyricsStore) {
    if lib.tracks.is_empty() {
        return (lib.clone(), lyrics.clone());
    }
    let copies = target_tracks.div_ceil(lib.tracks.len()).max(1);
    let names = Varier::new(
        lib.artists
            .iter()
            .map(|a| a.name.as_str())
            .chain(lib.albums.iter().map(|a| a.title.as_str()))
            .chain(lib.albums.iter().map(|a| a.album_artist.as_str()))
            .chain(lib.tracks.iter().map(|t| t.title.as_str()))
            .chain(lib.tracks.iter().map(|t| t.artist.as_str()))
            .chain(lib.tracks.iter().flat_map(|t| t.artists.iter().map(String::as_str))),
    );
    let words = Varier::new(lyrics.tracks.iter().flat_map(|t| t.lines.iter().map(|l| l.text.as_str())));

    let mut out = Library { root: lib.root.clone(), genres: lib.genres.clone(), ..Library::default() };
    let mut out_lyrics = LyricsStore::default();
    out.artists.reserve(lib.artists.len() * copies);
    out.albums.reserve(lib.albums.len() * copies);
    out.tracks.reserve(lib.tracks.len() * copies);

    for copy in 0..copies {
        let artist_base = out.artists.len() as u32;
        let album_base = out.albums.len() as u32;
        let track_base = out.tracks.len() as u32;
        for a in &lib.artists {
            let mut a = a.clone();
            a.name = names.vary(&a.name, copy);
            a.sort_name = a.sort_name.map(|s| names.vary(&s, copy));
            a.mbid = vary_id(a.mbid, copy);
            out.artists.push(a);
        }
        for a in &lib.albums {
            let mut a = a.clone();
            if copy > 0 {
                a.dir = format!("copy-{copy}/{}", a.dir);
            }
            a.title = names.vary(&a.title, copy);
            a.album_artist = names.vary(&a.album_artist, copy);
            a.album_artist_sort = a.album_artist_sort.map(|s| names.vary(&s, copy));
            a.artist += artist_base;
            a.first_track += track_base;
            a.mb_album = vary_id(a.mb_album, copy);
            a.mb_release_group = vary_id(a.mb_release_group, copy);
            for id in &mut a.mb_album_artists {
                *id = vary_one(*id, copy);
            }
            out.albums.push(a);
        }
        for t in &lib.tracks {
            let mut t = t.clone();
            t.album += album_base;
            t.title = names.vary(&t.title, copy);
            t.artist = names.vary(&t.artist, copy);
            for name in &mut t.artists {
                *name = names.vary(name, copy);
            }
            t.artist_sort = t.artist_sort.map(|s| names.vary(&s, copy));
            t.mb_recording = vary_id(t.mb_recording, copy);
            t.mb_track = vary_id(t.mb_track, copy);
            for id in &mut t.mb_artists {
                *id = vary_one(*id, copy);
            }
            out.tracks.push(t);
        }
        for l in &lyrics.tracks {
            let mut lines = l.lines.clone();
            if copy > 0 {
                for line in &mut lines {
                    line.text = words.vary(&line.text, copy);
                }
            }
            out_lyrics.tracks.push(TrackLyrics { track: l.track + track_base, offset_ms: l.offset_ms, lines });
        }
    }
    (out, out_lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Album, Artist, LyricLine, Track};

    fn small() -> (Library, LyricsStore) {
        let lib = Library {
            artists: vec![Artist { name: "The Tin Foxes".to_string(), ..Artist::default() }],
            albums: vec![Album {
                title: "Quiet Water".to_string(),
                album_artist: "The Tin Foxes".to_string(),
                first_track: 0,
                track_count: 3,
                mb_album: Mbid::parse("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"),
                ..Album::default()
            }],
            tracks: ["Harbor Lights", "Paper Boats", "Winter Stones"]
                .iter()
                .map(|t| Track { title: t.to_string(), artist: "The Tin Foxes".to_string(), ..Track::default() })
                .collect(),
            ..Library::default()
        };
        let lyrics = LyricsStore {
            tracks: vec![TrackLyrics {
                track: 1,
                offset_ms: 0,
                lines: vec![LyricLine { time_ms: 1_000, text: "boats under copper skies".to_string() }],
            }],
        };
        (lib, lyrics)
    }

    #[test]
    fn copies_keep_structure_and_vary_text() {
        let (lib, lyrics) = small();
        let (big, big_lyrics) = multiply(&lib, &lyrics, 10);
        assert_eq!(big.tracks.len(), 12);
        assert_eq!(big.albums.len(), 4);
        assert_eq!(big.artists.len(), 4);
        assert_eq!(big_lyrics.tracks.len(), 4);

        // Copy 0 is the original.
        assert_eq!(&big.tracks[..3], &lib.tracks[..]);
        assert_eq!(big.albums[0], lib.albums[0]);

        // Later copies point into their own ranges and get new identifiers.
        let album = &big.albums[2];
        assert_eq!((album.first_track, album.track_count, album.artist), (6, 3, 2));
        assert_ne!(album.mb_album, lib.albums[0].mb_album);
        assert_eq!(big.tracks[7].album, 2);
        assert_eq!(big_lyrics.tracks[2].track, 7);

        // Words keep their length and stay words from the library.
        let varied = &big.tracks[3].title;
        assert_ne!(varied, &lib.tracks[0].title);
        let lengths = |s: &str| s.split(' ').map(|w| w.chars().count()).collect::<Vec<_>>();
        assert_eq!(lengths(varied), lengths(&lib.tracks[0].title));
        assert_eq!(lengths(&big_lyrics.tracks[1].lines[0].text), vec![5, 5, 6, 5]);
    }

    #[test]
    fn small_target_returns_one_copy() {
        let (lib, lyrics) = small();
        let (big, big_lyrics) = multiply(&lib, &lyrics, 2);
        assert_eq!(big, lib);
        assert_eq!(big_lyrics, lyrics);
    }
}
