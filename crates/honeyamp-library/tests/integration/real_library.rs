//! Checks against a real music library, for whoever has one at hand:
//!
//! ```text
//! HONEYAMP_TEST_LIBRARY=~/Music/library cargo test -p honeyamp-library --test integration real_library:: -- --nocapture
//! ```
//!
//! Several folders can be given, separated like `PATH`. The library is only read; the
//! cache goes to a temporary folder. Without the variable the tests skip. They print
//! counts and timings, never names.

use std::collections::HashSet;
use std::path::PathBuf;

use honeyamp_library::{AlbumId, ArtistId, Library, LibraryStore, LyricsStore, OpenSource, ScanOptions, TrackId};

fn roots() -> Option<Vec<PathBuf>> {
    let value = std::env::var_os("HONEYAMP_TEST_LIBRARY")?;
    let roots: Vec<PathBuf> = std::env::split_paths(&value).filter(|path| !path.as_os_str().is_empty()).collect();
    (!roots.is_empty()).then_some(roots)
}

/// Everything in a library must point at something that exists.
fn check_consistency(library: &Library) {
    let mut covered = 0;
    for (position, album) in library.albums.iter().enumerate() {
        let id = AlbumId(position as u32);
        assert_eq!(album.first_track as usize, covered, "albums own consecutive runs of tracks");
        assert!(album.track_count > 0, "an album has tracks");
        covered += album.track_count as usize;
        let tracks = library.album_tracks(id);
        assert_eq!(tracks.len(), album.track_count as usize);
        assert!(tracks.iter().all(|track| track.album == id));
        assert!(tracks.windows(2).all(|pair| (pair[0].disc, pair[0].number.unwrap_or(u16::MAX))
            <= (pair[1].disc, pair[1].number.unwrap_or(u16::MAX))));
        assert!(album.disc_count >= tracks.iter().map(|track| track.disc).max().unwrap_or(1));
        assert!((album.root as usize) < library.roots.len());
        assert!(album.artists.iter().all(|artist| library.artist(*artist).is_some()));
        assert!(album.genres.iter().all(|genre| library.genre(*genre).is_some()));
        assert!(library.album_by_key(album.key).is_some());
    }
    assert_eq!(covered, library.tracks.len(), "every track belongs to an album");
    for (position, track) in library.tracks.iter().enumerate() {
        assert!(track.disc >= 1);
        assert!(track.artists.iter().all(|artist| library.artist(*artist).is_some()));
        assert!(track.genres.iter().all(|genre| library.genre(*genre).is_some()));
        assert!(library.track_by_key(track.key).is_some());
        assert!(library.track_path(TrackId(position as u32)).is_some());
    }
    let mut artist_keys = HashSet::new();
    for (position, artist) in library.artists.iter().enumerate() {
        assert!(artist_keys.insert(artist.key), "artist keys are unique");
        assert!(!artist.name.is_empty());
        assert_eq!(library.artist_by_key(artist.key), Some(ArtistId(position as u32)));
        assert!(artist.albums.iter().chain(&artist.appears_on).all(|album| library.album(*album).is_some()));
        assert!(artist.track_count > 0 || !artist.albums.is_empty());
    }
    let places: HashSet<_> = library.albums.iter().map(|album| (album.root, &album.dir, album.key)).collect();
    assert_eq!(places.len(), library.albums.len(), "albums of one folder have distinct keys");
}

#[test]
fn a_real_library_scans_reopens_and_stays_unchanged() {
    let Some(roots) = roots() else {
        eprintln!("SKIPPED: set HONEYAMP_TEST_LIBRARY to a music folder to run this test");
        return;
    };
    let cache = tempfile::tempdir().expect("create a temporary folder");
    let options = ScanOptions::default();

    let (mut store, report) = LibraryStore::open(cache.path()).expect("open");
    assert_eq!(report.source, OpenSource::Empty);
    store.set_roots(roots).expect("set the roots");
    let first = store.rescan(&options, &|_| {});
    let library = first.library.clone();
    eprintln!(
        "scan: {:?}; {} artists, {} albums, {} tracks, {} unreadable, {} problems, {} incomplete albums",
        first.stats.total_time,
        library.artists.len(),
        library.albums.len(),
        library.tracks.len(),
        library.unreadable.len(),
        first.problems.len(),
        first.incomplete_albums.len()
    );
    assert!(first.cache_errors.is_empty(), "{:?}", first.cache_errors);
    assert!(!library.is_empty(), "the folder holds no music the library reads");
    assert_eq!(first.stats.files_found, library.tracks.len() + library.unreadable.len());
    assert_eq!(first.changes.tracks_added.len(), library.tracks.len());
    check_consistency(&library);

    // A second look finds nothing to do. Files modified in the last seconds are read
    // again by design, so a library that is being written to may take a second round.
    let second = store.rescan(&options, &|_| {});
    eprintln!("rescan: {:?}, {} files read", second.stats.total_time, second.stats.files_read);
    if library.tracks.iter().all(|track| !track.unsettled) {
        assert!(second.stats.unchanged, "{:?}", second.stats);
        assert!(second.changes.is_empty());
    }
    let settled = second.library.clone();
    drop(store);

    // The next start has the same library without touching the music.
    let (store, report) = LibraryStore::open(cache.path()).expect("open");
    eprintln!("open: {:?} from {:?}", report.elapsed, report.source);
    assert_eq!(report.source, OpenSource::Snapshot);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert_eq!(store.library().as_ref(), settled.as_ref());
    drop(store);

    // So does a start from the database alone.
    std::fs::remove_file(cache.path().join("library.snapshot")).expect("remove the snapshot");
    let (store, report) = LibraryStore::open(cache.path()).expect("open");
    eprintln!("open: {:?} from {:?}", report.elapsed, report.source);
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(store.library().as_ref(), settled.as_ref());

    let has_source = |track: &honeyamp_library::Track| {
        track.lyrics.is_some() || track.embedded_lyrics != honeyamp_library::EmbeddedLyrics::None
    };
    let with_lrc = settled.tracks.iter().filter(|track| has_source(track)).count();
    let (lyrics, report) = LyricsStore::load(&settled, cache.path());
    eprintln!(
        "lyrics: {:?}; {} of {} tracks with a local source have words, {} lines, {} unsynced files, {} problems",
        report.elapsed,
        report.tracks,
        with_lrc,
        report.lines,
        report.unsynced,
        report.problems.len()
    );
    assert!(report.tracks <= with_lrc);
    assert!(report.tracks + report.unsynced + report.problems.len() >= report.parsed.min(with_lrc));
    for (track, track_lyrics) in lyrics.iter(&settled).expect("the store is current") {
        assert!(settled.track(track).is_some_and(has_source));
        assert!(!track_lyrics.is_empty());
        let times: Vec<u32> = track_lyrics.lines().map(|line| line.time_ms).collect();
        assert!(times.windows(2).all(|pair| pair[0] <= pair[1]), "lines are sorted by time");
    }
    let (again, report) = LyricsStore::load(&settled, cache.path());
    eprintln!("lyrics from the snapshot: {:?}", report.elapsed);
    assert_eq!((report.parsed, again.line_count()), (0, lyrics.line_count()));
    assert!(!report.snapshot_written);
}
