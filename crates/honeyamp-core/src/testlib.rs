//! Made-up libraries in memory for the unit tests: no files, only the model.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use honeyamp_library::{
    Album, AlbumId, AlbumKey, AlbumKind, AlbumLoudness, Artist, ArtistId, ArtistKey, AudioInfo, Codec, Cover, CoverKey,
    EmbeddedPicture, FileStamp, GenreId, Library, Loudness, PartialDate, Track, TrackKey,
};

use crate::catalog::Catalog;

/// One album to make up.
#[derive(Clone, Debug)]
pub(crate) struct AlbumSpec {
    title: String,
    artist: String,
    sort: Option<String>,
    artists: Vec<String>,
    year: Option<u16>,
    genres: Vec<String>,
    tracks: Vec<String>,
    /// Tracks, by position, with a guest artist.
    guests: Vec<(usize, String)>,
    cover: bool,
    date: Option<PartialDate>,
}

impl AlbumSpec {
    /// An album by one artist (none when `artist` is empty) with two tracks; year 0 is
    /// no year.
    pub(crate) fn new(title: &str, artist: &str, year: u16) -> AlbumSpec {
        AlbumSpec {
            title: title.to_string(),
            artist: artist.to_string(),
            sort: None,
            artists: if artist.is_empty() { Vec::new() } else { vec![artist.to_string()] },
            year: (year > 0).then_some(year),
            genres: Vec::new(),
            tracks: vec![format!("{title} One"), format!("{title} Two")],
            guests: Vec::new(),
            cover: false,
            date: None,
        }
    }

    /// The release date (`DATE`), `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
    pub(crate) fn date(mut self, date: &str) -> AlbumSpec {
        self.date = PartialDate::parse(date);
        self
    }

    /// A guest on the track at `track` (from 0): its artist is the album's "feat." the
    /// guest, and the guest is one of its individual artists.
    pub(crate) fn guest(mut self, track: usize, guest: &str) -> AlbumSpec {
        self.guests.push((track, guest.to_string()));
        self
    }

    /// The album artist's sort name.
    pub(crate) fn sort(mut self, sort: &str) -> AlbumSpec {
        self.sort = Some(sort.to_string());
        self
    }

    /// The individual album artists, instead of the one artist.
    pub(crate) fn artists(mut self, artists: &[&str]) -> AlbumSpec {
        self.artists = artists.iter().map(|name| name.to_string()).collect();
        self
    }

    /// The genres.
    pub(crate) fn genres(mut self, genres: &[&str]) -> AlbumSpec {
        self.genres = genres.iter().map(|name| name.to_string()).collect();
        self
    }

    /// The track titles.
    pub(crate) fn tracks(mut self, tracks: &[&str]) -> AlbumSpec {
        self.tracks = tracks.iter().map(|name| name.to_string()).collect();
        self
    }

    /// A cover of its own.
    pub(crate) fn cover(mut self) -> AlbumSpec {
        self.cover = true;
        self
    }
}

/// The catalog of a library made of `specs`, albums in the order given.
pub(crate) fn library(specs: &[AlbumSpec]) -> Arc<Catalog> {
    let genre_names: Vec<String> =
        specs.iter().flat_map(|spec| spec.genres.iter().cloned()).collect::<BTreeSet<_>>().into_iter().collect();
    let genre_id = |name: &str| GenreId(genre_names.iter().position(|known| known == name).unwrap_or(0) as u32);
    let mut artists: Vec<Artist> = Vec::new();
    let mut artist_ids: HashMap<String, ArtistId> = HashMap::new();
    let mut albums = Vec::with_capacity(specs.len());
    let mut tracks = Vec::new();
    let mut intern = |artists: &mut Vec<Artist>, name: &str| {
        *artist_ids.entry(name.to_string()).or_insert_with(|| {
            artists.push(Artist {
                key: ArtistKey::from_name(name),
                name: name.to_string(),
                other_names: Vec::new(),
                sort_name: None,
                mbid: None,
                albums: Vec::new(),
                appears_on: Vec::new(),
                track_count: 0,
            });
            ArtistId(artists.len() as u32 - 1)
        })
    };
    for (position, spec) in specs.iter().enumerate() {
        let album_id = AlbumId(position as u32);
        let mut credited = Vec::new();
        for name in &spec.artists {
            let id = intern(&mut artists, name);
            let artist = &mut artists[id.0 as usize];
            artist.albums.push(album_id);
            artist.track_count += spec.tracks.len() as u32;
            if spec.artists.len() == 1 && spec.sort.is_some() {
                artist.sort_name.clone_from(&spec.sort);
            }
            credited.push(id);
        }
        let genres: Vec<GenreId> = spec.genres.iter().map(|name| genre_id(name)).collect();
        let first_track = tracks.len() as u32;
        for (at, title) in spec.tracks.iter().enumerate() {
            let number = at as u16 + 1;
            let (mut artist, mut individual) = (spec.artist.clone(), credited.clone());
            for (_, guest) in spec.guests.iter().filter(|(track, _)| *track == at) {
                artist = format!("{artist} feat. {guest}");
                let id = intern(&mut artists, guest);
                artists[id.0 as usize].appears_on.push(album_id);
                individual.push(id);
            }
            tracks.push(Track {
                key: TrackKey::from_names(&spec.artist, &spec.title, 1, Some(number), title),
                album: album_id,
                title: title.clone(),
                artist,
                artist_sort: None,
                artists: individual,
                disc: 1,
                number: Some(number),
                duration_ms: 180_000,
                audio: AudioInfo {
                    codec: Codec::Flac,
                    sample_rate: 44_100,
                    bit_depth: Some(16),
                    bitrate_kbps: 900,
                    channels: 2,
                },
                genres: genres.clone(),
                recording_mbid: None,
                release_track_mbid: None,
                flac_signature: None,
                loudness: Loudness::default(),
                file_name: format!("{number:02}.flac"),
                stamp: FileStamp::default(),
                lyrics: None,
                embedded_lyrics: honeyamp_library::EmbeddedLyrics::None,
                picture: EmbeddedPicture::Absent,
                unsettled: false,
            });
        }
        let mut cover_key = [0; 16];
        cover_key[..8].copy_from_slice(&(position as u64 + 1).to_le_bytes());
        albums.push(Album {
            key: AlbumKey::from_names(&spec.artist, &spec.title),
            kind: AlbumKind::Album,
            title: spec.title.clone(),
            artist: spec.artist.clone(),
            artist_sort: spec.sort.clone(),
            artists: credited,
            date: spec.date,
            original_date: None,
            year: spec.year,
            genres,
            disc_count: 1,
            duration_ms: 180_000 * spec.tracks.len() as u64,
            loudness: AlbumLoudness::default(),
            cover: spec.cover.then(|| Cover {
                key: CoverKey(cover_key),
                embedded: false,
                file_name: "cover.jpg".to_string(),
                stamp: FileStamp::default(),
                colour: None,
            }),
            mbid: None,
            release_group_mbid: None,
            artist_mbids: Vec::new(),
            modified_ns: position as i64,
            root: 0,
            dir: format!("{position:06}"),
            first_track,
            track_count: spec.tracks.len() as u32,
        });
    }
    let mut library = Library::default();
    library.roots = vec![PathBuf::from("/music")];
    library.genres = genre_names;
    library.artists = artists;
    library.albums = albums;
    library.tracks = tracks;
    Arc::new(Catalog::new(Arc::new(library)))
}

/// A large made-up library: `albums` albums of ten tracks by `albums / 5` artists, with
/// words that repeat across names as real ones do.
pub(crate) fn big_library(albums: usize) -> Arc<Catalog> {
    const WORDS: &[&str] = &[
        "water",
        "light",
        "night",
        "fire",
        "glass",
        "summer",
        "river",
        "stone",
        "dream",
        "heart",
        "silver",
        "shadow",
        "ocean",
        "morning",
        "electric",
        "golden",
        "winter",
        "garden",
        "echo",
        "velvet",
        "north",
        "paper",
        "wild",
        "lantern",
        "лето",
        "звезда",
        "город",
        "ночь",
        "море",
        "свет",
    ];
    const GENRES: &[&str] = &["Rock", "Jazz", "Electronic", "Folk", "Ambient", "Hip Hop", "Metal", "Pop"];
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut word = |count: usize| -> String {
        (0..count)
            .map(|_| {
                let w = WORDS[next(WORDS.len())];
                let mut chars = w.chars();
                chars.next().map(|first| first.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let artists: Vec<String> = (0..(albums / 5).max(1)).map(|n| format!("{} {n}", word(2))).collect();
    let specs: Vec<AlbumSpec> = (0..albums)
        .map(|n| {
            let title = format!("{} {n}", word(2));
            let tracks: Vec<String> = (0..10).map(|t| format!("{} {n}-{t}", word(3))).collect();
            let track_refs: Vec<&str> = tracks.iter().map(String::as_str).collect();
            AlbumSpec::new(&title, &artists[n % artists.len()], 1960 + (n % 60) as u16)
                .genres(&[GENRES[n % GENRES.len()]])
                .tracks(&track_refs)
                .cover()
        })
        .collect();
    library(&specs)
}
