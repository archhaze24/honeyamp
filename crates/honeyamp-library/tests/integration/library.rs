//! The library end to end, on a small generated library: scanning, the cache, incremental
//! rescans, lyrics, covers and watching.

use crate::common;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use common::{ARTIST_A, ARTIST_B, Fixture, RELEASE_1, RELEASE_2, RELEASE_3, TRACK_MS, options, picard, rescan, with};
use honeyamp_library::covers::{CoverCache, CoverEvent, CoverOptions, CoverPool, CoverRequest, CoverSource, Variant};
use honeyamp_library::names::INCOMPLETE_MARKER;
use honeyamp_library::watch::{WatchOptions, watch};
use honeyamp_library::{
    Album, AlbumId, AlbumKey, AlbumKind, Codec, EmbeddedPicture, Library, LibraryStore, LyricsStore, Mbid, OpenSource,
    PartialDate, ProblemKind, RootProbe, ScanOptions, Track, TrackId, TrackKey, TrackLyrics,
};

fn album<'a>(library: &'a Library, title: &str) -> (AlbumId, &'a Album) {
    let position = library.albums.iter().position(|album| album.title == title);
    let position = position.unwrap_or_else(|| panic!("no album titled {title:?}"));
    (AlbumId(position as u32), &library.albums[position])
}

fn track<'a>(library: &'a Library, title: &str) -> (TrackId, &'a Track) {
    let position = library.tracks.iter().position(|track| track.title == title);
    let position = position.unwrap_or_else(|| panic!("no track titled {title:?}"));
    (TrackId(position as u32), &library.tracks[position])
}

/// The synced lyrics of the track of `library` titled `title`, from a current store.
fn lyrics_of<'a>(store: &'a LyricsStore, library: &Library, title: &str) -> Option<TrackLyrics<'a>> {
    store.get(library, track(library, title).0).expect("the store is current")
}

fn album_titles(library: &Library) -> Vec<&str> {
    let mut titles: Vec<&str> = library.albums.iter().map(|album| album.title.as_str()).collect();
    titles.sort();
    titles
}

fn id(text: &str) -> Mbid {
    Mbid::parse(text).expect("a valid test ID")
}

fn near(actual: u32, expected: u32, tolerance: u32) -> bool {
    actual.abs_diff(expected) <= tolerance
}

#[test]
fn additional_formats_scan_and_preserve_tags_and_covers() {
    use std::borrow::Cow;
    use std::process::Command;

    use lofty::TextEncoding;
    use lofty::config::{ParseOptions, WriteOptions};
    use lofty::file::AudioFile;
    use lofty::id3::v2::{AttachedPictureFrame, ExtendedTextFrame, Frame, Id3v2Tag};
    use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst};
    use lofty::ogg::{OggPictureStorage, VorbisFile};
    use lofty::picture::{Picture, PictureType};
    use lofty::tag::{Accessor, TagExt};

    require_tools!("ffmpeg");
    let output = Command::new("ffmpeg").args(["-hide_banner", "-encoders"]).output().expect("list encoders");
    let encoders = String::from_utf8_lossy(&output.stdout);
    let available = |encoder| encoders.lines().any(|line| line.split_whitespace().nth(1) == Some(encoder));
    let vorbis = if available("libvorbis") { "libvorbis" } else { "vorbis" };
    let fixture = Fixture::new();
    let picture_path = fixture.cache.join("source.png");
    fixture.cover_at(&picture_path, [64, 128, 192]);
    let picture = Picture::unchecked(fs::read(picture_path).expect("image bytes"))
        .mime_type(lofty::picture::MimeType::Png)
        .pic_type(PictureType::CoverFront)
        .build();
    let mut cases = Vec::new();
    for (codec, encoder, format, name) in [
        (Codec::Aac, "aac", "ipod", "Track.M4A"),
        (Codec::Alac, "alac", "ipod", "Track.m4a"),
        (Codec::Wav, "pcm_s16le", "wav", "Track.WAV"),
        (Codec::Aiff, "pcm_s16be", "aiff", "Track.AIF"),
        (Codec::Aiff, "pcm_s16le", "aiff", "Track.AIFC"),
        (Codec::Vorbis, vorbis, "ogg", "Track.ogg"),
    ] {
        if !available(encoder) {
            eprintln!("SKIPPED: ffmpeg encoder {encoder} is unavailable");
            continue;
        }
        let title = format!("{encoder} {name}");
        let metadata: &[(&str, &str)] = if codec == Codec::Wav { &[("artist", "RIFF Artist")] } else { &[] };
        let path = fixture.ffmpeg(&format!("{title}/{name}"), encoder, format, metadata);
        match codec {
            Codec::Aac | Codec::Alac => {
                let mut tag = Ilst::new();
                tag.set_title(title.clone());
                tag.set_album(title.clone());
                tag.set_artist("One & Two".into());
                tag.set_track(3);
                tag.set_disk(2);
                tag.set_disk_total(4);
                tag.insert_picture(picture.clone());
                for (key, values) in [
                    ("ARTISTS", vec!["One", "Two"]),
                    ("MusicBrainz Artist Id", vec![ARTIST_A, ARTIST_B]),
                    ("MusicBrainz Album Artist Id", vec![ARTIST_A]),
                    ("MusicBrainz Album Id", vec![if codec == Codec::Aac { RELEASE_1 } else { RELEASE_2 }]),
                    ("MusicBrainz Release Group Id", vec![RELEASE_3]),
                    ("MusicBrainz Track Id", vec![RELEASE_3]),
                    ("MusicBrainz Release Track Id", vec![RELEASE_3]),
                    ("ORIGINALDATE", vec!["1996-11"]),
                    ("REPLAYGAIN_TRACK_GAIN", vec!["-3.5 dB"]),
                    ("REPLAYGAIN_TRACK_PEAK", vec!["0.75"]),
                ] {
                    let ident =
                        AtomIdent::Freeform { mean: Cow::Borrowed("com.apple.iTunes"), name: Cow::Borrowed(key) };
                    let data = values.into_iter().map(|value| AtomData::UTF8(value.into())).collect();
                    tag.insert(Atom::from_collection(ident, data).expect("atom data"));
                }
                for (key, value) in [(b"soar", "Two, One"), (b"aART", "One"), (b"soaa", "One, The")] {
                    tag.insert(
                        Atom::from_collection(AtomIdent::Fourcc(*key), vec![AtomData::UTF8(value.into())]).unwrap(),
                    );
                }
                tag.save_to_path(&path, WriteOptions::default()).expect("write ilst");
            }
            Codec::Wav | Codec::Aiff => {
                let mut tag = Id3v2Tag::new();
                tag.set_title(title.clone());
                tag.set_album(title.clone());
                tag.insert(Frame::Picture(AttachedPictureFrame::new(TextEncoding::UTF8, Cow::Owned(picture.clone()))));
                for (key, value) in [("REPLAYGAIN_TRACK_GAIN", "-3.5 dB"), ("REPLAYGAIN_TRACK_PEAK", "0.75")] {
                    tag.insert(Frame::UserText(ExtendedTextFrame::new(TextEncoding::UTF8, key, value)));
                }
                tag.save_to_path(&path, WriteOptions::default()).expect("write ID3");
            }
            Codec::Vorbis => {
                let mut input = fs::File::open(&path).expect("open Vorbis");
                let mut file = VorbisFile::read_from(&mut input, ParseOptions::default()).expect("read Vorbis");
                drop(input);
                let tag = file.vorbis_comments_mut();
                tag.set_title(title.clone());
                tag.set_album(title.clone());
                tag.insert_picture(picture.clone(), None).expect("add the cover");
                for (key, value) in [
                    ("REPLAYGAIN_TRACK_GAIN", "-3.5 dB"),
                    ("REPLAYGAIN_TRACK_PEAK", "0.75"),
                    ("R128_TRACK_GAIN", "256"),
                ] {
                    tag.insert(key.into(), value.into());
                }
                tag.save_to_path(&path, WriteOptions::default()).expect("write comments");
            }
            _ => unreachable!(),
        }
        cases.push((title, codec, path));
    }
    let mut store = fixture.store();
    let outcome = rescan(&mut store);
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert!(outcome.cache_errors.is_empty(), "{:?}", outcome.cache_errors);
    assert_eq!(outcome.library.tracks.len(), cases.len());
    let cache = CoverCache::new(CoverOptions::new(fixture.cache.join("covers")));
    for (title, codec, path) in cases {
        let (_, track) = track(&outcome.library, &title);
        assert_eq!(track.audio.codec, codec, "{title}");
        assert_eq!(track.audio.sample_rate, 44_100, "{title}");
        assert_eq!(track.loudness.replaygain_track_gain_db, Some(-3.5), "{title}");
        assert_eq!(track.loudness.replaygain_track_peak, Some(0.75), "{title}");
        assert_eq!(track.loudness.r128_track_gain_q8, None, "{title}");
        assert_eq!(track.picture, EmbeddedPicture::Present, "{title}");
        let cover = CoverSource::of_album(&outcome.library, track.album).expect("embedded cover");
        assert!(cover.embedded);
        assert_eq!(cover.path, path);
        cache.prepare(&cover, true).expect("prepare embedded cover");
        match codec {
            Codec::Aac | Codec::Alac => {
                let album = outcome.library.album(track.album).expect("album");
                assert_eq!(album.mbid, Some(id(if codec == Codec::Aac { RELEASE_1 } else { RELEASE_2 })));
                assert_eq!(album.release_group_mbid, Some(id(RELEASE_3)));
                assert_eq!(album.artist_mbids, [id(ARTIST_A)]);
                assert_eq!(album.artist_sort.as_deref(), Some("One, The"));
                assert_eq!(album.year, Some(1996));
                assert_eq!(track.recording_mbid, Some(id(RELEASE_3)));
                assert_eq!(track.release_track_mbid, Some(id(RELEASE_3)));
                assert_eq!(track.artists.len(), 2);
                assert_eq!(track.artist_sort.as_deref(), Some("Two, One"));
                assert_eq!((track.disc, track.number, album.disc_count), (2, Some(3), 4));
            }
            Codec::Wav => assert_eq!(track.artist, "RIFF Artist"),
            _ => {}
        }
    }
    assert!(rescan(&mut store).stats.unchanged);
    drop(store);
    fs::remove_file(fixture.cache.join("library.snapshot")).expect("remove the snapshot");
    let (reopened, report) = LibraryStore::open(&fixture.cache).expect("reload the database");
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(reopened.library().as_ref(), outcome.library.as_ref());
}

#[test]
fn wavpack_monkeys_audio_and_musepack_scan_apev2_tags_and_cover() {
    use lofty::ape::ApeTag;
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::tag::{Accessor, ItemKey, Tag, TagExt, TagType};

    let fixture = Fixture::new();
    let picture_path = fixture.cache.join("source.png");
    fixture.cover_at(&picture_path, [64, 128, 192]);
    let picture = Picture::unchecked(fs::read(picture_path).unwrap())
        .mime_type(MimeType::Png)
        .pic_type(PictureType::CoverFront)
        .build();
    let mut cases = Vec::new();
    for (tool, title, relative, codec) in [
        ("wavpack", "WavPack tone", "WavPack/01.WV", Codec::WavPack),
        ("mac", "Monkey's Audio tone", "APE/01.APE", Codec::Ape),
        ("mpcenc", "Musepack tone", "MPC/01.MPC", Codec::Musepack),
    ] {
        if !common::have_tools(&[tool]) {
            continue;
        }
        let path = fixture.ape_tagged_format(relative, tool);
        let mut tag = Tag::new(TagType::Ape);
        tag.set_title(title.into());
        tag.set_album(title.into());
        tag.set_artist("Tone Artist".into());
        tag.set_track(3);
        tag.push_picture(picture.clone());
        for (key, value) in [
            (ItemKey::ReplayGainTrackGain, "-3.5 dB"),
            (ItemKey::ReplayGainTrackPeak, "0.75"),
            (ItemKey::ReplayGainAlbumGain, "-2.25 dB"),
            (ItemKey::ReplayGainAlbumPeak, "0.82"),
        ] {
            assert!(tag.insert_text(key, value.into()));
        }
        ApeTag::from(tag).save_to_path(&path, WriteOptions::default()).expect("write APEv2 with a binary cover item");
        cases.push((title, codec, path));
    }

    let mut store = fixture.store();
    let outcome = rescan(&mut store);
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert_eq!(outcome.library.tracks.len(), cases.len());
    let cache = CoverCache::new(CoverOptions::new(fixture.cache.join("covers")));
    for (title, codec, path) in cases {
        let (_, track) = track(&outcome.library, title);
        assert_eq!(track.audio.codec, codec);
        assert_eq!(track.audio.sample_rate, 44_100);
        assert_eq!(track.audio.bit_depth, (codec != Codec::Musepack).then_some(16));
        assert_eq!(track.audio.channels, 2);
        assert_eq!(track.duration_ms, TRACK_MS);
        assert_eq!(track.artist, "Tone Artist");
        assert_eq!(track.number, Some(3));
        assert_eq!(track.loudness.replaygain_track_gain_db, Some(-3.5));
        assert_eq!(track.loudness.replaygain_track_peak, Some(0.75));
        assert_eq!(track.loudness.replaygain_album_gain_db, Some(-2.25));
        assert_eq!(track.loudness.replaygain_album_peak, Some(0.82));
        assert_eq!(track.picture, EmbeddedPicture::Present, "{title}");
        let cover = CoverSource::of_album(&outcome.library, track.album).expect("embedded cover");
        assert!(cover.embedded);
        assert_eq!(cover.path, path);
        cache.prepare(&cover, true).expect("prepare embedded cover");
    }
    assert!(rescan(&mut store).stats.unchanged);
    drop(store);
    fs::remove_file(fixture.cache.join("library.snapshot")).unwrap();
    let (reopened, report) = LibraryStore::open(&fixture.cache).unwrap();
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(reopened.library().as_ref(), outcome.library.as_ref());
}

#[test]
fn wavpack_surround_channels_survive_a_cache_reload() {
    require_tools!("ffmpeg");
    let fixture = Fixture::new();
    fixture.ape_tagged_format("Surround/01.wv", "ffmpeg");
    let mut store = fixture.store();
    let outcome = rescan(&mut store);
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    let track = &outcome.library.tracks[0];
    assert_eq!(track.audio.channels, 6);
    assert_eq!(track.audio.sample_rate, 44_100);
    assert_eq!(track.duration_ms, TRACK_MS);
    drop(store);
    fs::remove_file(fixture.cache.join("library.snapshot")).unwrap();
    let (reopened, report) = LibraryStore::open(&fixture.cache).unwrap();
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(reopened.library().as_ref(), outcome.library.as_ref());
}

#[test]
fn caf_imports_tags_and_survives_reopening_the_cache() {
    let fixture = Fixture::new();
    let mut file = b"caff\0\x01\0\0".to_vec();
    let mut description = 8_000f64.to_be_bytes().to_vec();
    description.extend_from_slice(b"lpcm");
    for field in [2u32, 2, 1, 1, 16] {
        description.extend_from_slice(&field.to_be_bytes());
    }
    let mut info = 4u32.to_be_bytes().to_vec();
    info.extend_from_slice(b"title\0Lanterns\0album\0The Quiet Hours\0artist\0Demo Artist\0track number\x003\0");
    let silence = vec![0; 4 + 8_000];
    for (name, body) in [(b"desc", description.as_slice()), (b"info", info.as_slice()), (b"data", silence.as_slice())] {
        file.extend_from_slice(name);
        file.extend_from_slice(&(body.len() as i64).to_be_bytes());
        file.extend_from_slice(body);
    }
    let album = fixture.root.join("Album");
    fs::create_dir(&album).unwrap();
    fs::write(album.join("01.CAF"), &file).unwrap();
    file[28..32].copy_from_slice(b"ima4");
    let unsupported = album.join("02.caf");
    fs::write(&unsupported, file).unwrap();

    let mut store = fixture.store();
    let outcome = rescan(&mut store);
    assert_eq!(outcome.library.tracks.len(), 1);
    let (_, imported) = track(&outcome.library, "Lanterns");
    assert_eq!(outcome.library.albums[imported.album.index()].title, "The Quiet Hours");
    assert_eq!(imported.artist, "Demo Artist");
    assert_eq!(imported.number, Some(3));
    assert_eq!(imported.duration_ms, 500);
    assert_eq!(imported.audio.codec, Codec::Caf);
    assert_eq!(imported.audio.sample_rate, 8_000);
    assert_eq!(imported.audio.bit_depth, Some(16));
    assert_eq!(imported.audio.channels, 1);
    assert!(
        outcome
            .problems
            .iter()
            .any(|problem| { problem.path == unsupported && matches!(problem.kind, ProblemKind::UnreadableAudio(_)) })
    );

    assert!(rescan(&mut store).stats.unchanged);
    drop(store);
    fs::remove_file(fixture.cache.join("library.snapshot")).unwrap();
    let (reopened, report) = LibraryStore::open(&fixture.cache).unwrap();
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(reopened.library().as_ref(), outcome.library.as_ref());
}

#[test]
fn ogg_opus_has_the_same_tags_as_the_same_stream_with_an_opus_extension() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let loudness = [
        ("R128_TRACK_GAIN", "-512"),
        ("R128_ALBUM_GAIN", "-700"),
        ("REPLAYGAIN_TRACK_GAIN", "-3.5 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "0.75"),
    ];
    let tags = |title: &str| with(picard("Artist", ARTIST_A, "Album", RELEASE_1, 1, 1, title), &loudness);
    fixture.opus("Album/01.opus", &tags("Opus"));
    fixture.opus("Album/02.OGG", &tags("Ogg"));
    fixture.opus("Album/03.oga", &tags("Oga"));

    let outcome = rescan(&mut fixture.store());
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert_eq!(outcome.library.tracks.len(), 3);
    let (_, opus) = track(&outcome.library, "Opus");
    for title in ["Opus", "Ogg", "Oga"] {
        let (_, other) = track(&outcome.library, title);
        assert_eq!(other.audio.codec, Codec::Opus);
        assert_eq!(other.audio.sample_rate, 48_000);
        assert_eq!(other.duration_ms, opus.duration_ms);
        assert_eq!(other.loudness, opus.loudness);
        assert_eq!(other.loudness.opus_header_gain_q8, Some(0));
        assert_eq!(other.loudness.r128_track_gain_q8, Some(-512));
        assert_eq!(other.loudness.r128_album_gain_q8, Some(-700));
        assert_eq!(other.loudness.replaygain_track_gain_db, Some(-3.5));
        assert_eq!(other.loudness.replaygain_track_peak, Some(0.75));
    }
}

#[test]
fn a_scan_reads_opus_flac_and_mp3() {
    require_tools!("opusenc", "flac", "lame");
    let fixture = Fixture::new();

    // An Opus album with two discs, lyrics and a cover.
    let opus_dir = "The Tin Foxes/1997 - Quiet Water";
    let guest_tags = with(
        picard("The Tin Foxes feat. Mara Vale", ARTIST_A, "Quiet Water", RELEASE_1, 1, 2, "Lanterns"),
        &[
            ("ARTISTS", "Mara Vale"),
            ("MUSICBRAINZ_ARTISTID", ARTIST_B),
            ("GENRE", "Slowcore"),
            ("MUSICBRAINZ_RELEASETRACKID", "eeeeeeee-0000-4000-8000-00000000000e"),
            ("MUSICBRAINZ_TRACKID", "ffffffff-0000-4000-8000-00000000000f"),
            ("R128_TRACK_GAIN", "-512"),
            ("R128_ALBUM_GAIN", "-700"),
            ("ORIGINALDATE", "1996-11"),
        ],
    );
    fixture.opus(&format!("{opus_dir}/1-02. The Tin Foxes feat. Mara Vale - Lanterns.opus"), &guest_tags);
    let plain = picard("The Tin Foxes", ARTIST_A, "Quiet Water", RELEASE_1, 1, 1, "Harbor");
    fixture.opus(&format!("{opus_dir}/1-01. Harbor.opus"), &plain);
    // No disc number in the tags: the file name says disc 2.
    let mut second_disc = picard("The Tin Foxes", ARTIST_A, "Quiet Water", RELEASE_1, 2, 1, "Low Tide");
    second_disc.retain(|(key, _)| key != "DISCNUMBER");
    fixture.opus(&format!("{opus_dir}/2-01. Low Tide.opus"), &second_disc);
    fixture.text(&format!("{opus_dir}/1-01. Harbor.lrc"), "[ar:The Tin Foxes]\n[00:00.10]paper boats\n[00:00.30]\n");
    fixture.cover(&format!("{opus_dir}/cover.jpg"), [200, 60, 20]);

    // A FLAC album with Cyrillic names, ReplayGain tags and an embedded picture only.
    let flac_dir = "Тихий Свет/2010 - Над рекой";
    let picture = fixture.root.join("../picture.png");
    fixture.cover_at(&picture, [20, 60, 200]);
    let flac_tags = with(
        picard("Тихий Свет", ARTIST_B, "Над рекой", RELEASE_2, 1, 1, "Утро"),
        &[
            ("REPLAYGAIN_TRACK_GAIN", "-6.27 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "0.988770"),
            ("REPLAYGAIN_ALBUM_GAIN", "-6.92 dB"),
            ("REPLAYGAIN_ALBUM_PEAK", "0.999023"),
        ],
    );
    fixture.flac_at(&fixture.root.join(format!("{flac_dir}/1-01. Утро.flac")), &flac_tags, Some(&picture));

    // An MP3 album tagged with ID3v2.4: several values in one frame, IDs in TXXX frames.
    let mp3_dir = "Mara Vale/2005 - Copper Lake";
    fixture.mp3(
        &format!("{mp3_dir}/1-03. Glass Birds.mp3"),
        &[
            ("TIT2", "Glass Birds"),
            ("TPE1", "Mara Vale & The Tin Foxes"),
            ("TPE2", "Mara Vale"),
            ("TALB", "Copper Lake"),
            ("TRCK", "3/9"),
            ("TPOS", "1/1"),
            ("TCON", "Dream Pop\0Slowcore\0(17)"),
            ("TDRC", "2005-06"),
        ],
        &[
            ("ARTISTS", "Mara Vale\0The Tin Foxes"),
            ("MusicBrainz Artist Id", &format!("{ARTIST_B}\0{ARTIST_A}")),
            ("MusicBrainz Album Artist Id", ARTIST_B),
            ("MusicBrainz Album Id", RELEASE_3),
            ("MusicBrainz Release Track Id", "dddddddd-0000-4000-8000-00000000000d"),
            ("REPLAYGAIN_TRACK_GAIN", "-3.50 dB"),
            ("replaygain_album_gain", "-4.25 dB"),
        ],
        Some("cccccccc-0000-4000-8000-00000000000c"),
    );

    // A loose track in an artist folder, naming no album.
    let mut loose = picard("The Tin Foxes", ARTIST_A, "", RELEASE_1, 1, 1, "Stray Single");
    loose.retain(|(key, _)| !matches!(key.as_str(), "ALBUM" | "MUSICBRAINZ_ALBUMID" | "TRACKNUMBER" | "DISCNUMBER"));
    fixture.opus("The Tin Foxes/Stray Single.opus", &loose);

    let mut store = fixture.store();
    let outcome = rescan(&mut store);
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert!(outcome.cache_errors.is_empty(), "{:?}", outcome.cache_errors);
    assert_eq!((outcome.stats.files_found, outcome.stats.files_read), (6, 6));
    let library = &outcome.library;
    assert_eq!(library.tracks.len(), 6);
    assert_eq!(outcome.changes.tracks_added.len(), 6);
    assert_eq!(outcome.changes.albums_added.len(), 4);

    // Artists: two IDs, each one artist whatever the folders are called.
    let names: Vec<&str> = library.artists.iter().map(|artist| artist.name.as_str()).collect();
    assert_eq!(names, ["Mara Vale", "The Tin Foxes"]);
    let foxes = library.artist_by_key(honeyamp_library::ArtistKey::from_mbid(id(ARTIST_A))).expect("artist A");
    let mara = library.artist_by_key(honeyamp_library::ArtistKey::from_mbid(id(ARTIST_B))).expect("artist B");
    assert_eq!(library.artists[mara.index()].other_names, ["Тихий Свет"], "one ID, two spellings, one artist");

    // The Opus album.
    let (opus_id, quiet_water) = album(library, "Quiet Water");
    assert_eq!(quiet_water.kind, AlbumKind::Album);
    assert_eq!(quiet_water.key, AlbumKey::from_mbid(id(RELEASE_1)));
    assert_eq!(quiet_water.artist, "The Tin Foxes");
    assert_eq!(quiet_water.artists, [foxes]);
    assert_eq!((quiet_water.track_count, quiet_water.disc_count), (3, 2));
    assert_eq!(quiet_water.date, PartialDate::parse("2001-02-03"));
    assert_eq!(quiet_water.original_date, PartialDate::parse("1996-11"));
    assert_eq!(quiet_water.year, Some(1996));
    assert_eq!(quiet_water.loudness.r128_gain_q8, Some(-700));
    assert!(near(quiet_water.duration_ms as u32, 3 * TRACK_MS, 150), "{}", quiet_water.duration_ms);
    let cover = quiet_water.cover.as_ref().expect("the cover file");
    assert_eq!((cover.file_name.as_str(), cover.embedded, cover.colour), ("cover.jpg", false, None));
    let order: Vec<(u16, Option<u16>, &str)> =
        library.album_tracks(opus_id).iter().map(|track| (track.disc, track.number, track.title.as_str())).collect();
    assert_eq!(order, [(1, Some(1), "Harbor"), (1, Some(2), "Lanterns"), (2, Some(1), "Low Tide")]);

    let (lanterns_id, lanterns) = track(library, "Lanterns");
    assert_eq!(lanterns.artist, "The Tin Foxes feat. Mara Vale");
    assert_eq!(lanterns.artists, [foxes, mara]);
    assert_eq!(lanterns.key, TrackKey::from_mbid(id("eeeeeeee-0000-4000-8000-00000000000e")));
    assert_eq!(lanterns.recording_mbid, Some(id("ffffffff-0000-4000-8000-00000000000f")));
    assert_eq!(lanterns.audio.codec, Codec::Opus);
    assert_eq!((lanterns.audio.sample_rate, lanterns.audio.channels, lanterns.audio.bit_depth), (48_000, 2, None));
    assert!(lanterns.audio.bitrate_kbps > 0);
    assert!(lanterns.audio.to_string().starts_with("Opus 48 kHz "), "{}", lanterns.audio);
    assert!(near(lanterns.duration_ms, TRACK_MS, 30), "{}", lanterns.duration_ms);
    assert_eq!(lanterns.loudness.r128_track_gain_q8, Some(-512));
    assert_eq!(lanterns.loudness.r128_album_gain_q8, Some(-700));
    assert_eq!(lanterns.loudness.opus_header_gain_q8, Some(0));
    assert_eq!(lanterns.loudness.replaygain_track_gain_db, None);
    let genres: Vec<&str> = lanterns.genres.iter().filter_map(|genre| library.genre(*genre)).collect();
    assert_eq!(genres, ["Dream Pop", "Slowcore"]);
    assert_eq!(lanterns.lyrics, None);
    assert_eq!(lanterns.picture, EmbeddedPicture::Unknown, "with a cover file nobody looks for pictures");
    assert!(lanterns.stamp.size > 0 && lanterns.stamp.mtime_ns > 0);
    assert_eq!(
        library.track_path(lanterns_id),
        Some(fixture.root.join(opus_dir).join("1-02. The Tin Foxes feat. Mara Vale - Lanterns.opus"))
    );
    let (harbor_id, harbor) = track(library, "Harbor");
    assert_eq!(harbor.lyrics.as_ref().map(|lyrics| lyrics.file_name.as_str()), Some("1-01. Harbor.lrc"));
    assert_eq!(library.lyrics_path(harbor_id), Some(fixture.root.join(opus_dir).join("1-01. Harbor.lrc")));
    assert!(!harbor.loudness.has_gain());

    // The FLAC album.
    let (flac_id, river) = album(library, "Над рекой");
    assert_eq!(river.artist, "Тихий Свет");
    assert_eq!(river.artists, [mara]);
    assert_eq!(river.year, Some(2010), "the folder names the original year");
    assert_eq!(river.loudness.replaygain_gain_db, Some(-6.92));
    assert_eq!(river.loudness.replaygain_peak, Some(0.999_023));
    let embedded = river.cover.as_ref().expect("the embedded picture");
    assert!(embedded.embedded);
    assert_eq!(embedded.file_name, "1-01. Утро.flac");
    let (_, morning) = track(library, "Утро");
    assert_eq!(morning.audio.codec, Codec::Flac);
    assert_eq!((morning.audio.sample_rate, morning.audio.bit_depth, morning.audio.channels), (44_100, Some(16), 2));
    assert!(morning.audio.to_string().starts_with("FLAC 44.1 kHz 16 bit"), "{}", morning.audio);
    assert!(near(morning.duration_ms, TRACK_MS, 5), "{}", morning.duration_ms);
    assert_eq!(morning.loudness.replaygain_track_gain_db, Some(-6.27));
    assert_eq!(morning.loudness.replaygain_track_peak, Some(0.988_77));
    assert_eq!(morning.loudness.opus_header_gain_q8, None);
    assert_eq!(morning.picture, EmbeddedPicture::Present);

    // The MP3 album.
    let (_, lake) = album(library, "Copper Lake");
    assert_eq!(lake.key, AlbumKey::from_mbid(id(RELEASE_3)));
    assert_eq!((lake.artist.as_str(), lake.date, lake.year), ("Mara Vale", PartialDate::parse("2005-06"), Some(2005)));
    assert_eq!(lake.artists, [mara]);
    assert_eq!(lake.loudness.replaygain_gain_db, Some(-4.25));
    let (_, birds) = track(library, "Glass Birds");
    assert_eq!(birds.audio.codec, Codec::Mp3);
    assert_eq!((birds.audio.sample_rate, birds.audio.bit_depth), (44_100, None));
    assert!(near(birds.duration_ms, TRACK_MS, 80), "{}", birds.duration_ms);
    assert_eq!((birds.disc, birds.number), (1, Some(3)));
    assert_eq!(birds.artist, "Mara Vale & The Tin Foxes");
    assert_eq!(birds.artists, [mara, foxes], "NUL-separated values are several values");
    let genres: Vec<&str> = birds.genres.iter().filter_map(|genre| library.genre(*genre)).collect();
    assert_eq!(genres, ["Dream Pop", "Slowcore", "Rock"]);
    assert_eq!(birds.key, TrackKey::from_mbid(id("dddddddd-0000-4000-8000-00000000000d")));
    assert_eq!(birds.recording_mbid, Some(id("cccccccc-0000-4000-8000-00000000000c")));
    assert_eq!(birds.loudness.replaygain_track_gain_db, Some(-3.5));

    // The loose track.
    let (_, stray) = track(library, "Stray Single");
    let singles = library.album(stray.album).expect("its group");
    assert_eq!(singles.kind, AlbumKind::NonAlbumTracks);
    assert_eq!(
        (singles.title.as_str(), singles.artist.as_str(), singles.dir.as_str()),
        ("", "The Tin Foxes", "The Tin Foxes")
    );
    assert_eq!(singles.artists, [foxes]);
    assert_eq!((stray.disc, stray.number), (1, None));

    // Covers load from the file and from the embedded picture.
    let cache = CoverCache::new(CoverOptions {
        small_px: 32,
        large_px: 64,
        backdrop_px: 8,
        ..CoverOptions::new(fixture.cache.join("covers"))
    });
    let from_file =
        cache.load(&CoverSource::of_album(library, opus_id).expect("a cover"), Variant::Small).expect("load");
    let from_picture =
        cache.load(&CoverSource::of_album(library, flac_id).expect("a cover"), Variant::Small).expect("load");
    let (red, blue) = (from_file.colour.expect("a colour"), from_picture.colour.expect("a colour"));
    assert!(red.r > 150 && red.b < 80, "{red:?}");
    assert!(blue.b > 150 && blue.r < 80, "{blue:?}");
    assert_eq!((from_picture.image.width, from_picture.image.height), (32, 32));
}

#[test]
fn the_cache_brings_the_library_back() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    fixture.opus_album("The Tin Foxes/1997 - Quiet Water", "Quiet Water", RELEASE_1, 3);
    fixture.opus_album("The Tin Foxes/2001 - Shelter", "Shelter", RELEASE_2, 2);
    fixture.cover("The Tin Foxes/1997 - Quiet Water/cover.jpg", [200, 60, 20]);
    fixture.text("The Tin Foxes/1997 - Quiet Water/1-01. Track 1.lrc", "[00:00.10]paper boats\n");
    fixture.text("The Tin Foxes/2001 - Shelter/1-01. Track 1.opus.broken", "ignored");
    fs::write(fixture.root.join("The Tin Foxes/2001 - Shelter/1-03. Broken.opus"), b"not opus").expect("write");

    let scanned = {
        let (mut store, report) = LibraryStore::open(&fixture.cache).expect("open");
        assert_eq!(report.source, OpenSource::Empty);
        assert!(report.notes.is_empty(), "{:?}", report.notes);
        assert!(store.library().is_empty() && store.roots().is_empty());
        store.set_roots([fixture.root.clone()]).expect("set roots");
        let outcome = rescan(&mut store);
        assert_eq!(outcome.library.tracks.len(), 5);
        assert_eq!(outcome.library.unreadable.len(), 1);
        outcome.library
    };

    // A new start: from the snapshot, equal in every field, and nothing to rescan.
    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Snapshot);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert_eq!(store.roots(), std::slice::from_ref(&fixture.root));
    assert_eq!(store.library().as_ref(), scanned.as_ref());
    let outcome = rescan(&mut store);
    assert!(outcome.stats.unchanged, "{:?}", outcome.stats);
    assert_eq!((outcome.stats.files_found, outcome.stats.files_read), (6, 0));
    assert!(outcome.changes.is_empty());
    assert_eq!(outcome.problems.len(), 1, "the broken file is still reported");
    assert!(matches!(outcome.problems[0].kind, ProblemKind::UnreadableAudio(_)));
    drop(store);

    // Without the snapshot the database rebuilds the same library, and the snapshot.
    fs::remove_file(fixture.cache.join("library.snapshot")).expect("remove the snapshot");
    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(store.library().as_ref(), scanned.as_ref());
    assert!(fixture.cache.join("library.snapshot").is_file());
    assert!(rescan(&mut store).stats.unchanged);
    drop(store);
    assert_eq!(LibraryStore::open(&fixture.cache).expect("open").1.source, OpenSource::Snapshot);
}

#[test]
fn upgrading_from_040_only_rereads_flac_files_for_their_audio_checksums() {
    require_tools!("flac");
    let fixture = Fixture::new();
    common::write_wav(&fixture.root.join("Local.wav"), 44_100);
    fixture.flac("New.flac", &[("TITLE".into(), "New".into())]);
    let mut store = fixture.store();
    rescan(&mut store);
    drop(store);
    fs::remove_file(fixture.cache.join("library.snapshot")).unwrap();
    let db = rusqlite::Connection::open(fixture.cache.join("library.sqlite")).unwrap();
    db.execute_batch("ALTER TABLE files DROP COLUMN flac_signature; UPDATE files SET unsettled = 0;").unwrap();
    db.pragma_update(None, "user_version", (3 << 16) | 5).unwrap();
    drop(db);

    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("upgrade");
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(store.library().tracks.len(), 2);
    assert!(store.library().tracks.iter().all(|track| track.flac_signature.is_none()));
    let outcome = rescan(&mut store);
    assert_eq!(outcome.stats.files_read, 1);
    assert!(track(&outcome.library, "New").1.flac_signature.is_some());
    assert_eq!(rescan(&mut store).stats.files_read, 0);
}

#[test]
fn upgrading_the_reader_keeps_offline_tracks_until_they_can_be_reread() {
    let fixture = Fixture::new();
    common::write_wav(&fixture.root.join("Local.wav"), 44_100);
    common::write_wav(&fixture.other_root.join("Removable.wav"), 48_000);
    fs::write(fixture.root.join("Retry.ogg"), b"not an Ogg file").expect("write broken file");
    let roots = [fixture.root.clone(), fixture.other_root.clone()];
    let mut store = fixture.store();
    store.set_roots(roots.clone()).expect("set roots");
    let before = rescan(&mut store).library;
    let keys = |library: &Library| library.tracks.iter().map(|track| track.key).collect::<HashSet<_>>();
    assert_eq!(keys(&before).len(), 2);
    assert_eq!(before.unreadable.len(), 1);
    drop(store);

    // Both cache files advertise the reader version shipped with 0.1.3.
    let database = rusqlite::Connection::open(fixture.cache.join("library.sqlite")).expect("open database");
    database
        .execute_batch("ALTER TABLE files DROP COLUMN flac_signature; ALTER TABLE files DROP COLUMN embedded_lyrics")
        .expect("old schema");
    database.pragma_update(None, "user_version", (2 << 16) | 1).expect("set old database version");
    drop(database);
    let snapshot_path = fixture.cache.join("library.snapshot");
    let mut snapshot = fs::read(&snapshot_path).expect("read snapshot");
    snapshot[8] = 1;
    fs::write(&snapshot_path, snapshot).expect("set old snapshot reader version");
    let offline = fixture.other_root.with_file_name("detached");
    fs::rename(&fixture.other_root, &offline).expect("disconnect root");

    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("upgrade cache");
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(store.roots(), roots);
    assert_eq!(keys(store.library()), keys(&before));
    let outcome = rescan(&mut store);
    assert_eq!(outcome.stats.files_read, 2, "retry the local track and the unreadable file");
    assert_eq!(keys(&outcome.library), keys(&before));
    assert_eq!(outcome.library.unreadable.len(), 1);
    drop(store);

    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("reopen cache");
    assert_eq!(report.source, OpenSource::Snapshot);
    assert_eq!(keys(store.library()), keys(&before));
    assert_eq!(rescan(&mut store).stats.files_read, 0);
    fs::rename(offline, &fixture.other_root).expect("reconnect root");
    let outcome = rescan(&mut store);
    assert_eq!(outcome.stats.files_read, 1, "reread the returning track");
    assert_eq!(keys(&outcome.library), keys(&before));
}

#[test]
fn damaged_cache_files_are_rebuilt() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    fixture.opus_album("The Tin Foxes/1997 - Quiet Water", "Quiet Water", RELEASE_1, 3);
    let scanned = rescan(&mut fixture.store()).library;
    let snapshot = fixture.cache.join("library.snapshot");
    let database = fixture.cache.join("library.sqlite");
    let good_snapshot = fs::read(&snapshot).expect("read the snapshot");

    // A damaged snapshot: the database takes over.
    let mut damaged = good_snapshot.clone();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 0xff;
    fs::write(&snapshot, &damaged).expect("damage the snapshot");
    let (store, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Database);
    assert!(report.notes.iter().any(|note| note.contains("checksum")), "{:?}", report.notes);
    assert_eq!(store.library().as_ref(), scanned.as_ref());
    drop(store);

    // A snapshot cut short and one of a future version are no better.
    fs::write(&snapshot, &good_snapshot[..good_snapshot.len() / 2]).expect("truncate the snapshot");
    assert_eq!(LibraryStore::open(&fixture.cache).expect("open").1.source, OpenSource::Database);
    let mut future = good_snapshot.clone();
    future[8] = future[8].wrapping_add(1);
    fs::write(&snapshot, &future).expect("change the version");
    let (_, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Database);
    assert!(report.notes.iter().any(|note| note.contains("version")), "{:?}", report.notes);

    // Both files damaged: an empty library, and the next rescan reads everything again.
    fs::write(&snapshot, b"garbage").expect("damage the snapshot");
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{suffix}", database.display()));
    }
    fs::write(&database, b"this is not a database at all, just some text that is long enough")
        .expect("damage the database");
    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Empty);
    assert!(report.notes.len() >= 2, "{:?}", report.notes);
    assert!(store.library().is_empty());
    store.set_roots([fixture.root.clone()]).expect("set roots");
    let outcome = rescan(&mut store);
    assert_eq!(outcome.stats.files_read, 3);
    assert!(outcome.cache_errors.is_empty(), "{:?}", outcome.cache_errors);
    assert_eq!(outcome.library.as_ref(), scanned.as_ref());
    drop(store);

    // A good snapshot with a lost database: the start is normal, and the first change
    // makes the rescan read everything, because the database knows nothing.
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{suffix}", database.display()));
    }
    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Snapshot);
    assert!(rescan(&mut store).stats.unchanged);
    fixture.opus_album("The Tin Foxes/2001 - Shelter", "Shelter", RELEASE_2, 1);
    let outcome = rescan(&mut store);
    assert_eq!(outcome.stats.files_read, 4);
    assert_eq!(outcome.library.tracks.len(), 4);
    assert_eq!(outcome.changes.tracks_added.len(), 1, "what was known before is not reported as new");
    assert!(outcome.changes.tracks_changed.is_empty());
    drop(store);
    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Snapshot);
    assert!(rescan(&mut store).stats.unchanged);
}

#[test]
fn an_incremental_rescan_reports_what_changed() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let water = "The Tin Foxes/1997 - Quiet Water";
    fixture.opus_album(water, "Quiet Water", RELEASE_1, 3);
    fixture.cover(&format!("{water}/cover.jpg"), [200, 60, 20]);
    let mut store = fixture.store();
    let first = rescan(&mut store);
    assert_eq!(first.changes.albums_added, [AlbumId(0)]);
    assert!(rescan(&mut store).stats.unchanged);

    // Add an album.
    fixture.opus_album("The Tin Foxes/2001 - Shelter", "Shelter", RELEASE_2, 2);
    let outcome = rescan(&mut store);
    assert_eq!((outcome.stats.files_read, outcome.stats.files_removed), (2, 0));
    let changes = &outcome.changes;
    assert_eq!(changes.albums_added.len(), 1);
    assert_eq!(outcome.library.albums[changes.albums_added[0].index()].title, "Shelter");
    assert_eq!(changes.tracks_added.len(), 2);
    assert!(changes.albums_changed.is_empty() && changes.albums_removed.is_empty());
    assert!(changes.tracks_changed.is_empty() && changes.tracks_removed.is_empty());
    assert!(rescan(&mut store).stats.unchanged);

    // Change a file's tags.
    let retagged = picard("The Tin Foxes", ARTIST_A, "Quiet Water", RELEASE_1, 1, 2, "A New Name For Track 2");
    fixture.opus(&format!("{water}/1-02. Track 2.opus"), &retagged);
    let outcome = rescan(&mut store);
    assert_eq!(outcome.stats.files_read, 1, "only the changed file is read");
    let changes = &outcome.changes;
    assert_eq!(changes.tracks_changed.len(), 1);
    let (old, new) = changes.tracks_changed[0];
    assert_eq!(outcome.previous.tracks[old.index()].title, "Track 2");
    assert_eq!(outcome.library.tracks[new.index()].title, "A New Name For Track 2");
    assert_eq!(changes.albums_changed.len(), 1);
    assert_eq!(outcome.library.albums[changes.albums_changed[0].1.index()].title, "Quiet Water");
    assert!(changes.tracks_added.is_empty() && changes.tracks_removed.is_empty() && changes.albums_added.is_empty());

    // Rename a file: the track is removed and added, under the same key.
    let key_before = track(&outcome.library, "Track 3").1.key;
    fs::rename(
        fixture.root.join(water).join("1-03. Track 3.opus"),
        fixture.root.join(water).join("1-03. Renamed.opus"),
    )
    .expect("rename");
    let outcome = rescan(&mut store);
    assert_eq!((outcome.stats.files_read, outcome.stats.files_removed), (1, 1));
    let changes = &outcome.changes;
    assert_eq!((changes.tracks_added.len(), changes.tracks_removed.len()), (1, 1));
    let added = &outcome.library.tracks[changes.tracks_added[0].index()];
    let removed = &outcome.previous.tracks[changes.tracks_removed[0].index()];
    assert_eq!((added.file_name.as_str(), removed.file_name.as_str()), ("1-03. Renamed.opus", "1-03. Track 3.opus"));
    assert_eq!(added.key, key_before);
    assert_eq!(removed.key, key_before);
    assert_eq!(changes.albums_changed.len(), 1);

    // Delete a file.
    fs::remove_file(fixture.root.join(water).join("1-01. Track 1.opus")).expect("remove");
    let outcome = rescan(&mut store);
    assert_eq!((outcome.stats.files_read, outcome.stats.files_removed), (0, 1));
    assert_eq!(outcome.changes.tracks_removed.len(), 1);
    assert_eq!(outcome.changes.albums_changed.len(), 1);
    assert_eq!(album(&outcome.library, "Quiet Water").1.track_count, 2);

    // Lyrics appear: the track changes, its audio file is not read again.
    fixture.text(&format!("{water}/1-03. Renamed.lrc"), "[00:00.10]paper boats\n");
    let outcome = rescan(&mut store);
    assert_eq!(outcome.stats.files_read, 0);
    assert_eq!(outcome.changes.tracks_changed.len(), 1);
    assert!(outcome.library.tracks[outcome.changes.tracks_changed[0].1.index()].lyrics.is_some());

    // The cover is replaced: the album changes, its key for thumbnails too.
    let old_cover = album(&outcome.library, "Quiet Water").1.cover.clone().expect("a cover");
    fixture.cover(&format!("{water}/cover.jpg"), [20, 200, 60]);
    common::set_age(&fixture.root.join(water).join("cover.jpg"), 500);
    let outcome = rescan(&mut store);
    assert_eq!(outcome.stats.files_read, 0);
    assert_eq!(outcome.changes.albums_changed.len(), 1);
    assert!(outcome.changes.tracks_changed.is_empty());
    assert_ne!(album(&outcome.library, "Quiet Water").1.cover.as_ref().map(|cover| cover.key), Some(old_cover.key));

    // Rename an album folder: removed and added, under the same key.
    let key_before = album(&outcome.library, "Shelter").1.key;
    fs::rename(fixture.root.join("The Tin Foxes/2001 - Shelter"), fixture.root.join("The Tin Foxes/2001 - Moved"))
        .expect("rename");
    let outcome = rescan(&mut store);
    let changes = &outcome.changes;
    assert_eq!((changes.albums_added.len(), changes.albums_removed.len()), (1, 1));
    assert_eq!(outcome.library.albums[changes.albums_added[0].index()].key, key_before);
    assert_eq!(outcome.previous.albums[changes.albums_removed[0].index()].key, key_before);
    assert_eq!((changes.tracks_added.len(), changes.tracks_removed.len()), (2, 2));

    // Delete the whole album.
    fs::remove_dir_all(fixture.root.join("The Tin Foxes/2001 - Moved")).expect("remove");
    let outcome = rescan(&mut store);
    assert_eq!(outcome.changes.albums_removed.len(), 1);
    assert_eq!(album_titles(&outcome.library), ["Quiet Water"]);
    assert!(rescan(&mut store).stats.unchanged);

    // What the store holds now is what a fresh scan of the same files finds.
    drop(store);
    let reopened = LibraryStore::open(&fixture.cache).expect("open").0.library().clone();
    let fresh_cache = fixture.cache.join("fresh");
    let (mut fresh, _) = LibraryStore::open(&fresh_cache).expect("open");
    fresh.set_roots([fixture.root.clone()]).expect("set roots");
    assert_eq!(reopened.as_ref(), rescan(&mut fresh).library.as_ref());
}

#[test]
fn incomplete_albums_and_ignored_files_stay_out() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let (ready, half) = ("The Tin Foxes/1997 - Quiet Water", "The Tin Foxes/2001 - Shelter");
    fixture.opus_album(ready, "Quiet Water", RELEASE_1, 2);
    fixture.opus_album(half, "Shelter", RELEASE_2, 2);
    fixture.opus_album(&format!("{half}/CD2"), "Shelter", RELEASE_2, 1);
    let marker = fixture.text(&format!("{half}/{INCOMPLETE_MARKER}"), "");

    // Leftovers of a synchronization tool and of operating systems.
    let source = fixture.root.join(ready).join("1-01. Track 1.opus");
    for name in [
        ".syncthing.1-03. Track 3.opus.tmp",
        "~syncthing~1-03. Track 3.opus.tmp",
        "1-01. Track 1.sync-conflict-20260101-101010-ABCDEFG.opus",
        "._1-01. Track 1.opus",
    ] {
        fs::copy(&source, fixture.root.join(ready).join(name)).expect("copy");
    }
    for folder in [".stversions/The Tin Foxes/1997 - Quiet Water", ".stfolder", ".Trash-1000/files"] {
        fs::create_dir_all(fixture.root.join(folder)).expect("create");
        fs::copy(&source, fixture.root.join(folder).join("1-09. Leftover.opus")).expect("copy");
    }

    let mut store = fixture.store();
    let outcome = rescan(&mut store);
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert_eq!(album_titles(&outcome.library), ["Quiet Water"]);
    assert_eq!(outcome.library.tracks.len(), 2);
    assert_eq!(outcome.incomplete_albums, [fixture.root.join(half)]);

    // The marker goes: the album arrives, with the folder below it.
    fs::remove_file(&marker).expect("remove the marker");
    let outcome = rescan(&mut store);
    assert!(outcome.incomplete_albums.is_empty());
    assert_eq!(album_titles(&outcome.library), ["Quiet Water", "Shelter", "Shelter"]);
    assert_eq!(outcome.changes.albums_added.len(), 2);

    // The marker comes back: the album leaves again.
    fixture.text(&format!("{half}/{INCOMPLETE_MARKER}"), "");
    let outcome = rescan(&mut store);
    assert_eq!(outcome.changes.albums_removed.len(), 2);
    assert_eq!(album_titles(&outcome.library), ["Quiet Water"]);
    // A rescan of only the folder below the marked one does not bring it back either.
    let scoped = store.rescan_dirs(&[fixture.root.join(half).join("CD2")], &options(), &|_| {});
    assert!(scoped.stats.unchanged);
    assert_eq!(album_titles(&scoped.library), ["Quiet Water"]);
}

#[test]
fn unreadable_files_are_problems_not_failures() {
    require_tools!("opusenc", "flac");
    let fixture = Fixture::new();
    let dir = "The Tin Foxes/1997 - Quiet Water";
    fixture.opus_album(dir, "Quiet Water", RELEASE_1, 2);
    let good = fs::read(fixture.root.join(dir).join("1-01. Track 1.opus")).expect("read");
    let folder = fixture.root.join(dir);
    fs::write(folder.join("1-03. Half Written.opus"), &good[..good.len() / 3]).expect("write");
    fs::write(folder.join("1-04. Empty.flac"), b"").expect("write");
    fs::write(folder.join("1-05. Text.mp3"), "these are words, not sound\n".repeat(200)).expect("write");
    fs::write(folder.join("1-06. Wrong Extension.flac"), &good).expect("write");
    fs::write(folder.join("1-07. Garbage.opus"), [0xffu8; 4096]).expect("write");
    fs::write(folder.join("1-08. Unsynced.lrc"), [0xff, 0xfe, 0x00, 0xd8]).expect("write");
    let flac = fixture.flac(
        &format!("{dir}/1-09. Fine.flac"),
        &picard("The Tin Foxes", ARTIST_A, "Quiet Water", RELEASE_1, 1, 9, "Fine"),
    );
    let flac_bytes = fs::read(&flac).expect("read");
    fs::write(folder.join("1-10. Cut Flac.flac"), &flac_bytes[..flac_bytes.len() / 2]).expect("write");

    let mut store = fixture.store();
    let outcome = rescan(&mut store);
    assert!(outcome.cache_errors.is_empty(), "{:?}", outcome.cache_errors);
    let library = &outcome.library;
    let unreadable: HashSet<&str> = library.unreadable.iter().map(|file| file.file_name.as_str()).collect();
    for name in ["1-04. Empty.flac", "1-06. Wrong Extension.flac", "1-07. Garbage.opus"] {
        assert!(unreadable.contains(name), "{name} must be unreadable: {unreadable:?}");
    }
    // Every file is either a track or a reported problem; none is lost and none is both.
    assert_eq!(library.tracks.len() + library.unreadable.len(), 9);
    assert_eq!(outcome.problems.len(), library.unreadable.len());
    assert!(
        outcome.problems.iter().all(|problem| problem.path.starts_with(&folder) && !problem.to_string().is_empty())
    );
    assert!(library.tracks.iter().any(|track| track.title == "Fine"));
    assert!(library.tracks.iter().all(|track| track.audio.codec != Codec::Mp3 || track.title == "Text"));

    // Broken files are remembered: nothing is read twice.
    let again = rescan(&mut store);
    assert!(again.stats.unchanged, "{:?}", again.stats);
    assert_eq!(again.problems.len(), outcome.problems.len());

    // A repaired file is read when it changes.
    fs::write(folder.join("1-07. Garbage.opus"), &good).expect("repair");
    let repaired = rescan(&mut store);
    assert_eq!(repaired.stats.files_read, 1);
    assert_eq!(repaired.library.unreadable.len(), library.unreadable.len() - 1);
    assert_eq!(repaired.changes.tracks_added.len(), 1);
}

#[test]
fn root_probes_distinguish_a_new_folder_from_a_disconnected_drive() {
    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.root).unwrap();
    fs::create_dir_all(&fixture.other_root).unwrap();
    let mut roots = vec![fixture.root.clone(), fixture.other_root.clone()];
    let nested = fixture.root.join("Albums");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("Broken.mp3"), b"broken").unwrap();
    roots.insert(0, nested.clone());
    #[cfg(unix)]
    let alias = {
        let path = fixture.root.with_extension("alias");
        std::os::unix::fs::symlink(&fixture.root, &path).unwrap();
        roots.push(path.clone());
        path
    };
    let (mut store, _) = LibraryStore::open(&fixture.cache).unwrap();
    store.set_roots(roots).unwrap();
    let library = rescan(&mut store).library;
    assert_eq!(library.unreadable.len(), 1);
    let probe = |path| RootProbe::new(&library, path).unwrap();
    let music = probe(&fixture.root);
    let empty = probe(&fixture.other_root);
    assert!(music.available() && empty.available());
    let child = probe(&nested);
    assert_eq!(child.indexed(), nested);
    assert!(child.available());
    fs::rename(&fixture.root, fixture.root.with_extension("parked")).unwrap();
    assert!(!music.available());
    fs::create_dir_all(fixture.root.join(".honeyamp/history")).unwrap();
    assert!(!music.available());
    assert!(!probe(&fixture.root).available());
    assert!(empty.available());
    #[cfg(unix)]
    {
        let other_name = probe(&alias);
        assert_eq!(other_name.indexed(), fixture.root);
        assert!(!other_name.available());
        fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&fixture.other_root, &alias).unwrap();
        fs::write(fixture.root.join("back"), b"").unwrap();
        assert!(music.available());
        assert!(!other_name.available());
    }
    fs::create_dir(&nested).unwrap();
    assert!(!child.available());
    assert!(!probe(&nested).available());
}

#[test]
fn several_roots_and_roots_that_go_away() {
    require_tools!("opusenc", "flac");
    let fixture = Fixture::new();
    let tags = |number: u16| {
        picard("The Tin Foxes", ARTIST_A, "Quiet Water", RELEASE_1, 1, number, &format!("Track {number}"))
    };
    // The same album twice: Opus in one root, FLAC in the other.
    for number in 1..=2 {
        fixture.opus(&format!("The Tin Foxes/1997 - Quiet Water/1-{number:02}. Track {number}.opus"), &tags(number));
        let flac = fixture.other_root.join(format!("Foxes/Quiet Water (lossless)/{number} Track {number}.flac"));
        fixture.flac_at(&flac, &tags(number), None);
    }
    fixture.opus_album("The Tin Foxes/2001 - Shelter", "Shelter", RELEASE_2, 1);

    let (mut store, _) = LibraryStore::open(&fixture.cache).expect("open");
    let nested = fixture.root.join("The Tin Foxes");
    store
        .set_roots([fixture.root.clone(), fixture.other_root.clone(), nested.clone(), fixture.root.clone()])
        .expect("set roots");
    assert_eq!(store.roots().len(), 3, "a repeated root is dropped");
    let outcome = rescan(&mut store);
    let library = outcome.library.clone();
    assert_eq!(library.tracks.len(), 5, "a root inside another root adds nothing");
    assert!(outcome.problems.iter().any(|problem| problem.path == nested && problem.kind == ProblemKind::NestedRoot));

    // Both copies carry the same keys.
    let copies: Vec<&Album> = library.albums.iter().filter(|album| album.title == "Quiet Water").collect();
    assert_eq!(copies.len(), 2);
    assert_eq!(copies[0].key, copies[1].key);
    assert_ne!(copies[0].root, copies[1].root);
    let keys = |album: &Album| library.tracks[album.track_range()].iter().map(|track| track.key).collect::<Vec<_>>();
    assert_eq!(keys(copies[0]), keys(copies[1]));
    let codecs: HashSet<Codec> = library.tracks.iter().map(|track| track.audio.codec).collect();
    assert_eq!(codecs.len(), 2);

    let drive = RootProbe::new(&library, &fixture.other_root).unwrap();
    assert!(drive.available());
    // A root that cannot be reached keeps its albums.
    let parked = fixture.other_root.with_extension("parked");
    fs::rename(&fixture.other_root, &parked).expect("park the root");
    let outcome = rescan(&mut store);
    assert_eq!(outcome.library.tracks.len(), 5);
    assert!(outcome.changes.is_empty());
    let unavailable = outcome.problems.iter().find(|problem| matches!(problem.kind, ProblemKind::RootUnavailable(_)));
    assert_eq!(unavailable.map(|problem| problem.path.as_path()), Some(fixture.other_root.as_path()));
    // So does a root that is suddenly empty, like the mount point of an unplugged drive.
    fs::create_dir(&fixture.other_root).expect("create an empty folder");
    assert!(!drive.available());
    let outcome = rescan(&mut store);
    assert_eq!(outcome.library.tracks.len(), 5);
    assert!(outcome.problems.iter().any(|problem| matches!(problem.kind, ProblemKind::RootUnavailable(_))));
    // Desktop metadata at the mount point doesn't bring the drive back.
    fs::write(fixture.other_root.join(".DS_Store"), b"").unwrap();
    let outcome = rescan(&mut store);
    assert_eq!(outcome.library.tracks.len(), 5);
    assert!(outcome.problems.iter().any(|problem| matches!(problem.kind, ProblemKind::RootUnavailable(_))));
    // A journal left behind at the mount point doesn't bring the drive back.
    fs::create_dir_all(fixture.other_root.join(".honeyamp/history")).expect("create a journal");
    let outcome = rescan(&mut store);
    assert_eq!(outcome.library.tracks.len(), 5);
    assert!(outcome.problems.iter().any(|problem| matches!(problem.kind, ProblemKind::RootUnavailable(_))));
    fs::rename(&fixture.other_root, fixture.other_root.with_extension("offline")).expect("move aside the mount point");
    fs::rename(&parked, &fixture.other_root).expect("bring the root back");
    assert!(drive.available());
    let outcome = rescan(&mut store);
    assert!(outcome.stats.unchanged);

    // A root taken off the list takes its albums with it.
    store.set_roots([fixture.root.clone()]).expect("set roots");
    let outcome = rescan(&mut store);
    assert_eq!(outcome.library.roots, std::slice::from_ref(&fixture.root));
    assert_eq!(outcome.library.tracks.len(), 3);
    assert_eq!(outcome.changes.albums_removed.len(), 1);
    assert_eq!(outcome.stats.files_read, 0, "what stays is not read again");
    assert!(outcome.changes.albums_changed.is_empty() && outcome.changes.tracks_changed.is_empty());
    drop(store);
    let (mut store, _) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(store.library().tracks.len(), 3);
    assert!(rescan(&mut store).stats.unchanged);

    // Paths that cannot be library folders are refused.
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let odd = PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff, 0xfe]));
        assert!(matches!(store.set_roots([odd]), Err(honeyamp_library::Error::RootNotUnicode(_))));
        assert_eq!(store.roots(), std::slice::from_ref(&fixture.root), "a refused change leaves the roots alone");
    }
}

#[test]
fn a_rescan_of_some_folders_leaves_the_rest_alone() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let (water, shelter) = ("The Tin Foxes/1997 - Quiet Water", "The Tin Foxes/2001 - Shelter");
    fixture.opus_album(water, "Quiet Water", RELEASE_1, 2);
    fixture.opus_album(shelter, "Shelter", RELEASE_2, 2);
    let mut store = fixture.store();
    rescan(&mut store);

    // Something changes in both albums; only one of them is rescanned.
    fs::remove_file(fixture.root.join(water).join("1-02. Track 2.opus")).expect("remove");
    fs::remove_file(fixture.root.join(shelter).join("1-02. Track 2.opus")).expect("remove");
    let scoped = store.rescan_dirs(&[fixture.root.join(water)], &options(), &|_| {});
    assert_eq!((scoped.stats.dirs_walked, scoped.stats.files_found, scoped.stats.files_removed), (1, 1, 1));
    assert_eq!(album(&scoped.library, "Quiet Water").1.track_count, 1);
    assert_eq!(album(&scoped.library, "Shelter").1.track_count, 2, "not looked at yet");
    assert_eq!(scoped.changes.tracks_removed.len(), 1);

    // Folders outside the library are ignored; a folder that is gone drops its album.
    let outside = store.rescan_dirs(&[PathBuf::from("/"), fixture.cache.clone()], &options(), &|_| {});
    assert!(outside.stats.unchanged && outside.stats.dirs_walked == 0);
    fs::remove_dir_all(fixture.root.join(shelter)).expect("remove");
    let gone = store.rescan_dirs(&[fixture.root.join(shelter)], &options(), &|_| {});
    assert_eq!(gone.changes.albums_removed.len(), 1);
    assert_eq!(album_titles(&gone.library), ["Quiet Water"]);

    // A new artist folder, rescanned through its parent.
    fixture.opus_album("Mara Vale/2005 - Copper Lake", "Copper Lake", RELEASE_3, 1);
    let added = store.rescan_dirs(&[fixture.root.join("Mara Vale")], &options(), &|_| {});
    assert_eq!(added.changes.albums_added.len(), 1);
    assert!(rescan(&mut store).stats.unchanged, "a full rescan agrees with the partial ones");
}

#[test]
fn an_album_without_ids_joins_its_artist_through_partial_rescans() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let (water, live) = ("The Tin Foxes/1997 - Quiet Water", "The Tin Foxes/2003 - Live");
    fixture.opus_album(water, "Quiet Water", RELEASE_1, 1);
    let mut store = fixture.store();
    rescan(&mut store);

    // An album that is not on MusicBrainz: no IDs at all, the name in other letter case.
    let untagged = [
        ("TITLE", "Live Track"),
        ("ARTIST", "the tin foxes"),
        ("ALBUM", "Live"),
        ("ALBUMARTIST", "the tin foxes"),
        ("TRACKNUMBER", "1"),
    ]
    .map(|(key, value)| (key.to_string(), value.to_string()));
    fixture.opus(&format!("{live}/1-01. Live Track.opus"), &untagged);
    let added = store.rescan_dirs(&[fixture.root.join(live)], &options(), &|_| {});
    let library = &added.library;
    assert_eq!(library.artists.len(), 1, "one artist, not two");
    assert_eq!(library.artists[0].mbid, Some(id(ARTIST_A)));
    assert_eq!(library.artists[0].name, "The Tin Foxes");
    let (live_id, live_album) = album(library, "Live");
    assert_eq!(live_album.artists, library.album(album(library, "Quiet Water").0).expect("album").artists);
    assert!(
        library
            .album_notes(live_id)
            .contains(&honeyamp_library::TagNote::ArtistMergedByName { name: "the tin foxes".to_string() })
    );
    assert!(library.albums_with_notes().any(|(id, _)| id == live_id));
    assert!(rescan(&mut store).stats.unchanged, "a full rescan agrees with the partial one");

    // The notes come back with the cache.
    drop(store);
    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Snapshot);
    assert_eq!(store.library().album_notes(album(store.library(), "Live").0), library.album_notes(live_id));

    // The tagged album goes: the album without IDs is an artist of its own again, and
    // its track is reported as changed.
    fs::remove_dir_all(fixture.root.join(water)).expect("remove");
    let gone = store.rescan_dirs(&[fixture.root.join(water)], &options(), &|_| {});
    assert_eq!(gone.library.artists.len(), 1);
    assert_eq!(gone.library.artists[0].mbid, None);
    assert_eq!(gone.library.artists[0].name, "the tin foxes");
    assert_eq!(gone.changes.tracks_changed.len(), 1);
    assert_eq!(gone.changes.albums_removed.len(), 1);
    assert!(rescan(&mut store).stats.unchanged);
}

#[test]
fn a_partial_rescan_without_a_database_does_not_lose_the_rest() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let (water, shelter) = ("The Tin Foxes/1997 - Quiet Water", "The Tin Foxes/2001 - Shelter");
    fixture.opus_album(water, "Quiet Water", RELEASE_1, 2);
    fixture.opus_album(shelter, "Shelter", RELEASE_2, 2);
    rescan(&mut fixture.store());

    // The snapshot survives, the database does not.
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(fixture.cache.join(format!("library.sqlite{suffix}")));
    }
    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Snapshot);
    fs::remove_file(fixture.root.join(water).join("1-02. Track 2.opus")).expect("remove");
    let outcome = store.rescan_dirs(&[fixture.root.join(water)], &options(), &|_| {});
    // Only a full rescan can fill the empty database, so that is what happened.
    assert_eq!(outcome.stats.files_read, 3);
    assert_eq!(album_titles(&outcome.library), ["Quiet Water", "Shelter"]);
    assert_eq!(outcome.library.tracks.len(), 3);
    assert_eq!((outcome.changes.tracks_removed.len(), outcome.changes.tracks_added.len()), (1, 0));
    drop(store);
    let (mut store, _) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(store.library().tracks.len(), 3);
    assert!(rescan(&mut store).stats.unchanged);
}

#[test]
fn settling_a_fresh_file_does_not_report_a_library_change() {
    let fixture = Fixture::new();
    let path = fixture.root.join("Fresh.wav");
    common::write_wav(&path, 44_100);
    let mut store = fixture.store();

    // Narrow the settle window for the second scan without touching the file.
    let wide = ScanOptions { settle_window: Duration::from_secs(3600), ..options() };
    let imported = store.rescan(&wide, &|_| {});
    assert!(imported.library.tracks[0].unsettled);
    let settled = rescan(&mut store);
    assert_eq!(settled.stats.files_read, 1);
    assert!(!settled.library.tracks[0].unsettled);
    assert!(settled.changes.is_empty(), "{:?}", settled.changes);
    drop(store);

    let mut store = fixture.store();
    assert!(rescan(&mut store).stats.unchanged);
    common::write_wav(&path, 48_000);
    let edited = store.rescan_dirs(std::slice::from_ref(&fixture.root), &wide, &|_| {});
    assert_eq!(edited.changes.tracks_changed, [(TrackId(0), TrackId(0))]);
    assert_eq!(edited.changes.albums_changed, [(AlbumId(0), AlbumId(0))]);
}

#[test]
fn files_written_just_now_are_read_again_later() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let dir = "The Tin Foxes/1997 - Quiet Water";
    fixture.opus_album(dir, "Quiet Water", RELEASE_1, 2);
    let old = fixture.root.join(dir).join("1-01. Track 1.opus");
    common::set_age(&old, 3600);

    // With the default settle window the fresh file is not trusted yet.
    let mut store = fixture.store();
    let scan = ScanOptions::default();
    let outcome = store.rescan(&scan, &|_| {});
    let settled: Vec<bool> = outcome.library.tracks.iter().map(|track| !track.unsettled).collect();
    assert_eq!(settled, [true, false]);
    let again = store.rescan(&scan, &|_| {});
    assert_eq!(again.stats.files_read, 1, "the fresh file is read once more");

    // Once its modification time lies back far enough, it settles.
    common::set_age(&fixture.root.join(dir).join("1-02. Track 2.opus"), 3600);
    let later = store.rescan(&scan, &|_| {});
    assert_eq!(later.stats.files_read, 1);
    assert!(later.library.tracks.iter().all(|track| !track.unsettled));
    assert_eq!(later.changes.tracks_changed.len(), 1);
    assert!(store.rescan(&scan, &|_| {}).stats.unchanged);

    // A forced rescan reads everything whatever the stamps say.
    let forced = store.rescan(&ScanOptions { force: true, ..ScanOptions::default() }, &|_| {});
    assert_eq!(forced.stats.files_read, 2);
    assert!(forced.changes.is_empty());
}

#[test]
fn disconnect_during_tag_reading_keeps_the_last_index_and_retries_new_files() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    fixture.opus_album("Quiet Water", "Quiet Water", RELEASE_1, 2);
    let mut store = fixture.store();
    store.set_roots([fixture.root.clone(), fixture.other_root.clone()]).unwrap();
    let before = rescan(&mut store);
    assert_eq!(before.library.tracks.len(), 2);

    fixture.opus_album("Shelter", "Shelter", RELEASE_2, 1);
    fs::copy(fixture.root.join("Shelter/1-01. Track 1.opus"), fixture.other_root.join("new.opus")).unwrap();
    let parked = fixture.root.with_extension("parked");
    let partial = store.rescan(&ScanOptions { force: true, ..options() }, &|progress| {
        if matches!(progress, honeyamp_library::ScanProgress::Reading { done: 0, .. }) {
            fs::rename(&fixture.root, &parked).unwrap();
        }
    });
    assert_eq!(partial.library.tracks.len(), 3, "the other root still updates");
    assert!(partial.library.unreadable.is_empty());
    assert!(
        partial
            .problems
            .iter()
            .any(|problem| problem.path == fixture.root && matches!(problem.kind, ProblemKind::RootUnavailable(_)))
    );
    drop(store);
    let (mut store, _) = LibraryStore::open(&fixture.cache).unwrap();
    assert_eq!(store.library().tracks.len(), 3);
    fs::rename(parked, &fixture.root).unwrap();
    let restored = rescan(&mut store);
    assert_eq!(restored.library.tracks.len(), 4);
    assert_eq!(restored.stats.files_read, 1);
}

#[test]
fn progress_is_reported() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    fixture.opus_album("The Tin Foxes/1997 - Quiet Water", "Quiet Water", RELEASE_1, 2);
    let seen = std::sync::Mutex::new(Vec::new());
    let mut store = fixture.store();
    store.rescan(&ScanOptions { threads: Some(2), ..options() }, &|progress| seen.lock().expect("lock").push(progress));
    let seen = seen.into_inner().expect("lock");
    use honeyamp_library::ScanProgress::{Reading, Saving, Walking};
    assert!(seen.contains(&Walking { dirs: 3, files: 2 }), "{seen:?}");
    assert!(seen.contains(&Reading { done: 0, total: 2 }) && seen.contains(&Reading { done: 2, total: 2 }), "{seen:?}");
    assert_eq!(seen.last(), Some(&Saving));
}

#[test]
fn lyrics_load_apart_from_the_library() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let dir = "The Tin Foxes/1997 - Quiet Water";
    fixture.opus_album(dir, "Quiet Water", RELEASE_1, 5);
    fixture.text(
        &format!("{dir}/1-01. Track 1.lrc"),
        "[offset:-250]\r\n[00:02.00]second\r\n[00:01.00]first\r\n[00:03.00]\r\n",
    );
    fixture.text(&format!("{dir}/1-02. Track 2.lrc"), "just words\nwithout any time\n");
    fs::write(fixture.root.join(dir).join("1-03. Track 3.lrc"), [b'[', b'0', 0xd2, 0xe8, 0xf5, 0xe8, 0xe9])
        .expect("write");
    fixture.text(
        &format!("{dir}/1-04. Track 4.lrc"),
        "[00:00.50][00:04.00]chorus\n[00:02.00]<00:02.00>word <00:02.40>marks\n",
    );
    fixture.text(&format!("{dir}/no such track.lrc"), "[00:01.00]orphan\n");
    let mut store = fixture.store();
    let library = rescan(&mut store).library;

    let (lyrics, report) = LyricsStore::load(&library, &fixture.cache);
    assert_eq!((report.parsed, report.reused, report.tracks, report.unsynced), (4, 0, 3, 1));
    assert!(report.snapshot_written && report.notes.is_empty(), "{:?}", report.notes);
    assert_eq!(report.problems.len(), 1);
    assert!(report.problems[0].path.ends_with("1-03. Track 3.lrc"));
    assert!(matches!(report.problems[0].kind, ProblemKind::UnreadableLyrics(_)));

    let first = lyrics_of(&lyrics, &library, "Track 1").expect("synced lyrics");
    let lines: Vec<(u32, &str)> = first.lines().map(|line| (line.time_ms, line.text)).collect();
    assert_eq!(lines, [(1_000, "first"), (2_000, "second"), (3_000, "")]);
    assert_eq!(first.offset_ms(), Some(-250), "the offset is handed out, not applied");
    assert_eq!(first.line_index_at(2_500), Some(1));
    let fourth = lyrics_of(&lyrics, &library, "Track 4").expect("synced lyrics");
    let lines: Vec<(u32, &str)> = fourth.lines().map(|line| (line.time_ms, line.text)).collect();
    assert_eq!(lines, [(500, "chorus"), (2_000, "word marks"), (4_000, "chorus")]);
    let plain = lyrics_of(&lyrics, &library, "Track 2").expect("plain words");
    assert!(!plain.is_synced());
    assert_eq!(plain.line_index_at(30_000), None);
    assert_eq!(plain.line(1).unwrap().text, "without any time");
    assert!(lyrics_of(&lyrics, &library, "Track 3").is_none());
    assert!(lyrics_of(&lyrics, &library, "Track 5").is_none());
    assert_eq!(lyrics.iter(&library).expect("current").len(), 3);
    assert_eq!((lyrics.track_count(), lyrics.line_count()), (3, 8));

    // The next start takes everything from the snapshot and writes nothing.
    let (reloaded, report) = LyricsStore::load(&library, &fixture.cache);
    assert_eq!((report.parsed, report.reused, report.tracks), (0, 4, 3));
    assert!(!report.snapshot_written);
    assert_eq!(report.problems.len(), 1, "what could not be read is still reported");
    let lines: Vec<(u32, &str)> = lyrics_of(&reloaded, &library, "Track 4")
        .expect("lyrics")
        .lines()
        .map(|line| (line.time_ms, line.text))
        .collect();
    assert_eq!(lines, [(500, "chorus"), (2_000, "word marks"), (4_000, "chorus")]);

    // After a rescan only what changed is parsed.
    fixture.text(&format!("{dir}/1-02. Track 2.lrc"), "[00:07.00]now it has a time\n");
    fixture.text(&format!("{dir}/1-05. Track 5.lrc"), "[00:09.00]new\n");
    fs::remove_file(fixture.root.join(dir).join("1-01. Track 1.lrc")).expect("remove");
    let outcome = rescan(&mut store);
    assert_eq!(outcome.changes.tracks_changed.len(), 3);
    let (refreshed, report) = reloaded.refresh(&outcome.library, &fixture.cache);
    assert_eq!((report.parsed, report.reused, report.tracks), (2, 2, 3));
    assert!(report.snapshot_written);
    let new = &outcome.library;
    let get_new = |title: &str| refreshed.get(new, track(new, title).0).expect("the store is current");
    assert!(get_new("Track 1").is_none());
    assert_eq!(get_new("Track 2").and_then(|lyrics| lyrics.line(0)).map(|line| line.text), Some("now it has a time"));
    assert_eq!(get_new("Track 5").map(|lyrics| lyrics.len()), Some(1));
    assert_eq!(get_new("Track 4").map(|lyrics| lyrics.len()), Some(3));
    assert!(lyrics_of(&reloaded, &library, "Track 1").is_some(), "the old store still answers for the old library");
    assert!(reloaded.get(new, track(new, "Track 4").0).is_err(), "but not for the new one");

    // A damaged snapshot only costs time.
    fs::write(fixture.cache.join("lyrics.snapshot"), b"garbage").expect("damage");
    let (rebuilt, report) = LyricsStore::load(&outcome.library, &fixture.cache);
    assert_eq!((report.parsed, report.reused, report.tracks), (4, 0, 3));
    assert_eq!(report.notes.len(), 1);
    assert_eq!(rebuilt.line_count(), refreshed.line_count());
}

#[test]
fn cover_colours_are_stored_with_the_albums() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    fixture.opus_album("The Tin Foxes/1997 - Quiet Water", "Quiet Water", RELEASE_1, 1);
    fixture.opus_album("The Tin Foxes/2001 - Shelter", "Shelter", RELEASE_2, 1);
    fixture.opus_album("The Tin Foxes/2003 - Bare", "Bare", RELEASE_3, 1);
    fixture.cover("The Tin Foxes/1997 - Quiet Water/cover.jpg", [200, 60, 20]);
    fixture.cover("The Tin Foxes/2001 - Shelter/cover.jpg", [20, 60, 200]);
    let mut store = fixture.store();
    let library = rescan(&mut store).library;
    assert!(CoverSource::of_album(&library, album(&library, "Bare").0).is_none());

    // Prepare every cover on the pool, as an application does after a scan.
    let cache = CoverCache::new(CoverOptions {
        small_px: 48,
        large_px: 64,
        backdrop_px: 8,
        ..CoverOptions::new(fixture.cache.join("covers"))
    });
    let (sender, receiver) = mpsc::channel();
    let sender = std::sync::Mutex::new(sender);
    let pool = CoverPool::new(cache.clone(), 2, move |event| {
        let _ = sender.lock().map(|sender| sender.send(event));
    })
    .expect("start the pool");
    let requests: Vec<CoverRequest> = (0..library.albums.len() as u32)
        .filter_map(|position| CoverSource::of_album(&library, AlbumId(position)))
        .map(|source| CoverRequest::Prepare { source, need_colour: true })
        .collect();
    assert_eq!(requests.len(), 2);
    pool.enqueue(requests);
    let mut colours = Vec::new();
    for _ in 0..2 {
        match receiver.recv_timeout(Duration::from_secs(30)).expect("an event") {
            CoverEvent::Prepared { key, prepared } => colours.push((key, prepared.colour.expect("a colour"))),
            other => panic!("unexpected event {other:?}"),
        }
    }
    drop(pool);

    let updated = store.set_cover_colours(&colours).expect("store the colours");
    let red = album(&updated, "Quiet Water").1.cover.as_ref().and_then(|cover| cover.colour).expect("a colour");
    let blue = album(&updated, "Shelter").1.cover.as_ref().and_then(|cover| cover.colour).expect("a colour");
    assert!(red.r > 150 && red.b < 80 && blue.b > 150 && blue.r < 80, "{red:?} {blue:?}");
    assert!(rescan(&mut store).stats.unchanged, "colours are not a change on disk");
    drop(store);

    // The colours are there at the next start, from the snapshot and from the database.
    let (store, _) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(store.library().as_ref(), updated.as_ref());
    drop(store);
    fs::remove_file(fixture.cache.join("library.snapshot")).expect("remove the snapshot");
    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("open");
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(store.library().as_ref(), updated.as_ref());

    // A rescan that changes other things keeps them; a new cover starts without one.
    fixture.cover("The Tin Foxes/2003 - Bare/cover.jpg", [20, 200, 60]);
    fixture.cover("The Tin Foxes/2001 - Shelter/cover.jpg", [200, 200, 20]);
    common::set_age(&fixture.root.join("The Tin Foxes/2001 - Shelter/cover.jpg"), 900);
    let outcome = rescan(&mut store);
    assert_eq!(outcome.changes.albums_changed.len(), 2);
    let colour = |title: &str| album(&outcome.library, title).1.cover.as_ref().and_then(|cover| cover.colour);
    assert_eq!(colour("Quiet Water"), Some(red));
    assert_eq!(colour("Shelter"), None, "the replaced cover has no colour yet");
    assert_eq!(colour("Bare"), None);

    // Thumbnails of covers that are gone can be cleared out.
    let live: HashSet<_> =
        outcome.library.albums.iter().filter_map(|album| album.cover.as_ref()).map(|cover| cover.key).collect();
    assert_eq!(cache.prune(&live).expect("prune"), 3, "the three images of the replaced cover");
}

#[test]
fn the_watcher_says_which_folders_to_rescan() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    fixture.opus_album("The Tin Foxes/1997 - Quiet Water", "Quiet Water", RELEASE_1, 1);
    let mut store = fixture.store();
    rescan(&mut store);

    let (sender, receiver) = mpsc::channel();
    let watch_options =
        WatchOptions { quiet: Duration::from_millis(400), max_wait: Duration::from_secs(5), ..WatchOptions::default() };
    let watcher = watch(store.roots(), watch_options, move |batch| {
        let _ = sender.send(batch);
    })
    .expect("watch");
    assert!(watcher.unwatched().is_empty(), "{:?}", watcher.unwatched());

    fixture.opus_album("Mara Vale/2005 - Copper Lake", "Copper Lake", RELEASE_3, 2);
    // Batches may arrive in pieces; feed each to the store until the album is complete.
    let mut library = store.library().clone();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while library.tracks.len() < 3 {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let batch = receiver.recv_timeout(left).expect("the watcher reports the new album");
        assert!(batch.dirs.iter().all(|dir| dir.starts_with(&fixture.root)), "{batch:?}");
        library = if batch.rescan_all {
            rescan(&mut store).library
        } else {
            store.rescan_dirs(&batch.dirs, &options(), &|_| {}).library
        };
    }
    assert_eq!(album_titles(&library), ["Copper Lake", "Quiet Water"]);
    drop(watcher);
    assert!(rescan(&mut store).stats.unchanged, "the partial rescans found everything");
}

#[test]
fn a_cover_that_comes_and_goes_gives_the_model_of_a_fresh_scan() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let dir = "The Tin Foxes/1997 - Quiet Water";
    fixture.opus_album(dir, "Quiet Water", RELEASE_1, 2);
    let mut store = fixture.store();
    rescan(&mut store);
    let fresh_scan = |name: &str| {
        let (mut fresh, _) = LibraryStore::open(fixture.cache.join(name)).expect("open");
        fresh.set_roots([fixture.root.clone()]).expect("set roots");
        rescan(&mut fresh).library
    };

    let cover = fixture.cover(&format!("{dir}/cover.jpg"), [200, 60, 20]);
    let with_cover = rescan(&mut store).library;
    assert!(with_cover.tracks.iter().all(|track| track.picture == EmbeddedPicture::Unknown));
    assert_eq!(with_cover.as_ref(), fresh_scan("fresh with cover").as_ref());

    fs::remove_file(&cover).expect("remove the cover");
    let without = rescan(&mut store).library;
    assert!(without.tracks.iter().all(|track| track.picture == EmbeddedPicture::Absent));
    assert_eq!(without.as_ref(), fresh_scan("fresh without cover").as_ref());
}

#[test]
fn nothing_is_written_into_the_library() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let dir = "The Tin Foxes/1997 - Quiet Water";
    fixture.opus_album(dir, "Quiet Water", RELEASE_1, 2);
    fixture.cover(&format!("{dir}/cover.jpg"), [200, 60, 20]);
    fixture.text(&format!("{dir}/1-01. Track 1.lrc"), "[00:00.10]paper boats\n");

    fn listing(folder: &Path, into: &mut Vec<(PathBuf, u64, std::time::SystemTime)>) {
        for entry in fs::read_dir(folder).expect("list").flatten() {
            let metadata = entry.metadata().expect("metadata");
            into.push((entry.path(), metadata.len(), metadata.modified().expect("mtime")));
            if metadata.is_dir() {
                listing(&entry.path(), into);
            }
        }
        into.sort();
    }
    let mut before = Vec::new();
    listing(&fixture.root, &mut before);

    let mut store = fixture.store();
    let library = rescan(&mut store).library;
    rescan(&mut store);
    LyricsStore::load(&library, &fixture.cache);
    let cache = CoverCache::new(CoverOptions::new(fixture.cache.join("covers")));
    let source = CoverSource::of_album(&library, AlbumId(0)).expect("a cover");
    let prepared = cache.prepare(&source, true).expect("prepare");
    store.set_cover_colours(&[(source.key, prepared.colour.expect("a colour"))]).expect("store");

    let mut after = Vec::new();
    listing(&fixture.root, &mut after);
    assert_eq!(before, after, "the library folder is exactly as it was");
}

#[test]
fn the_cached_flac_samples_identify_a_track_after_a_title_and_path_change() {
    require_tools!("flac");
    let fixture = Fixture::new();
    let tags = |title: &str| {
        [
            ("TITLE".into(), title.into()),
            ("ARTIST".into(), "Juniper".into()),
            ("ALBUM".into(), "Night".into()),
            ("TRACKNUMBER".into(), "1".into()),
        ]
    };
    let path = fixture.flac("Juniper/Night/1.flac", &tags("Lullaby"));
    fixture.text("Juniper/Night/1.lrc", "[00:02.30]first\n");
    let mut store = fixture.store();
    let original = rescan(&mut store).library;
    let checksum = original.tracks[0].flac_signature.expect("STREAMINFO checksum");
    drop(store);
    fs::remove_file(fixture.cache.join("library.snapshot")).unwrap();
    let (mut store, report) = LibraryStore::open(&fixture.cache).expect("reopen");
    assert_eq!(report.source, OpenSource::Database);
    assert_eq!(store.library().tracks[0].flac_signature, Some(checksum));
    let (lyrics, _) = LyricsStore::load(store.library(), &fixture.cache);
    assert_eq!(lyrics_of(&lyrics, store.library(), "Lullaby").unwrap().line(0).unwrap().time_ms, 2300);
    fs::rename(path.with_extension("lrc"), path.with_file_name("01 - Berceuse.lrc")).unwrap();
    fs::remove_file(path).unwrap();
    fixture.flac("Juniper/Night/01 - Berceuse.flac", &tags("Berceuse"));
    let outcome = rescan(&mut store);
    let moves = outcome.changes.key_moves(&outcome.previous, &outcome.library);
    assert_eq!(moves.tracks, [(original.tracks[0].key, outcome.library.tracks[0].key)]);
    assert!(moves.albums.is_empty());
    let (lyrics, _) = lyrics.refresh(&outcome.library, &fixture.cache);
    assert_eq!(lyrics_of(&lyrics, &outcome.library, "Berceuse").unwrap().line(0).unwrap().time_ms, 2300);
    assert!(rescan(&mut store).stats.unchanged);
}

#[test]
fn keys_that_gain_musicbrainz_ids_are_reported_as_moved() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let water = "The Tin Foxes/1997 - Quiet Water";
    let plain = |number: u16, title: &str| -> Vec<(String, String)> {
        [
            ("TITLE", title.to_string()),
            ("ARTIST", "The Tin Foxes".to_string()),
            ("ALBUM", "Quiet Water".to_string()),
            ("ALBUMARTIST", "The Tin Foxes".to_string()),
            ("DISCNUMBER", "1".to_string()),
            ("TRACKNUMBER", number.to_string()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect()
    };
    for (number, title) in [(1, "Lanterns"), (2, "Harbour"), (3, "Tide")] {
        fixture.opus(&format!("{water}/1-0{number}. {title}.opus"), &plain(number, title));
    }
    let mut store = fixture.store();
    let first = rescan(&mut store);
    assert!(first.changes.key_moves(&first.previous, &first.library).is_empty());
    let before = first.library.clone();
    let old_album = album(&before, "Quiet Water").1.key;
    assert_eq!(old_album, AlbumKey::from_names("The Tin Foxes", "Quiet Water"));

    // Tagged with MusicBrainz: two files in place, one renamed on the way.
    let release_track = |n: u16| format!("99999999-0000-4000-8000-00000000000{n}");
    for (number, title) in [(1, "Lanterns"), (2, "Harbour")] {
        let tags = with(
            picard("The Tin Foxes", ARTIST_A, "Quiet Water", RELEASE_1, 1, number, title),
            &[("MUSICBRAINZ_RELEASETRACKID", &release_track(number))],
        );
        fixture.opus(&format!("{water}/1-0{number}. {title}.opus"), &tags);
    }
    fs::remove_file(fixture.root.join(water).join("1-03. Tide.opus")).expect("remove");
    let tags = with(
        picard("The Tin Foxes", ARTIST_A, "Quiet Water", RELEASE_1, 1, 3, "Tide"),
        &[("MUSICBRAINZ_RELEASETRACKID", &release_track(3))],
    );
    fixture.opus(&format!("{water}/1-03. The Tin Foxes - Tide.opus"), &tags);
    let outcome = rescan(&mut store);
    let moves = outcome.changes.key_moves(&outcome.previous, &outcome.library);
    let new_album = album(&outcome.library, "Quiet Water").1.key;
    assert_eq!(new_album, AlbumKey::from_mbid(id(RELEASE_1)));
    assert_eq!(moves.albums, [(old_album, new_album)]);
    let mut tracks = moves.tracks.clone();
    tracks.sort_by_key(|(_, new)| *new);
    let expected: Vec<(TrackKey, TrackKey)> = [(1, "Lanterns"), (2, "Harbour"), (3, "Tide")]
        .into_iter()
        .map(|(number, title)| (track(&before, title).1.key, TrackKey::from_mbid(id(&release_track(number)))))
        .collect();
    assert_eq!(tracks, expected);

    // Nothing moves the other way, or again.
    assert!(rescan(&mut store).changes.key_moves(&outcome.library, &outcome.library).is_empty());
}

#[test]
fn renamed_tracks_need_one_destination_by_the_same_artist() {
    require_tools!("opusenc");
    for same_artist in [true, false] {
        let fixture = Fixture::new();
        let plain = [
            ("TITLE".into(), "Intro".into()),
            ("ARTIST".into(), "The Tin Foxes".into()),
            ("ALBUM".into(), "Live".into()),
            ("ALBUMARTIST".into(), "The Tin Foxes".into()),
            ("TRACKNUMBER".into(), "1".into()),
            ("DISCNUMBER".into(), "1".into()),
        ];
        let original = "The Tin Foxes/Live/01. Intro.opus";
        fixture.opus(original, &plain);
        let mut store = fixture.store();
        rescan(&mut store);
        fs::remove_file(fixture.root.join(original)).expect("remove original");
        // Either two distinct releases of the same artist, or a single
        // unrelated artist with a common album title and opening track.
        let (artist, id, count) =
            if same_artist { ("The Tin Foxes", ARTIST_A, 2) } else { ("Another Band", ARTIST_B, 1) };
        for (index, release) in [RELEASE_1, RELEASE_2].into_iter().take(count).enumerate() {
            let track_id = format!("99999999-0000-4000-8000-00000000000{index}");
            let tags =
                with(picard(artist, id, "Live", release, 1, 1, "Intro"), &[("MUSICBRAINZ_RELEASETRACKID", &track_id)]);
            fixture.opus(&format!("{artist}/Live {index}/01. Intro.opus"), &tags);
        }
        let outcome = rescan(&mut store);
        assert_eq!(outcome.changes.tracks_removed.len(), 1);
        assert_eq!(outcome.changes.tracks_added.len(), count);
        let moves = outcome.changes.key_moves(&outcome.previous, &outcome.library);
        assert!(moves.is_empty(), "{artist}: {moves:?}");
    }
}

#[test]
fn timed_lyrics_win_then_sidecars_break_ties() {
    require_tools!("opusenc");
    let fixture = Fixture::new();
    let dir = "The Tin Foxes/1997 - Quiet Water";
    for (number, embedded, sidecar) in [
        (1, "[00:02]embedded", "[00:01]sidecar"),
        (2, "[00:02]embedded", "sidecar"),
        (3, "embedded", "sidecar"),
        (4, "embedded", "[ar:artist]\n\n"),
        (5, "embedded\n\nnext", ""),
    ] {
        let title = format!("Track {number}");
        let tags = picard("The Tin Foxes", ARTIST_A, "Quiet Water", RELEASE_1, 1, number, &title);
        let stem = format!("{dir}/1-{number:02}. {title}");
        fixture.opus(&format!("{stem}.opus"), &with(tags, &[("LYRICS", embedded)]));
        if !sidecar.is_empty() {
            fixture.text(&format!("{stem}.lrc"), sidecar);
        }
    }
    let mut store = fixture.store();
    let library = rescan(&mut store).library;
    let (lyrics, report) = LyricsStore::load(&library, &fixture.cache);
    assert_eq!(report.tracks, 5);
    for (i, timed, embedded) in
        [(1, true, false), (2, true, true), (3, false, false), (4, false, true), (5, false, true)]
    {
        let lines = lyrics_of(&lyrics, &library, &format!("Track {i}")).unwrap();
        assert_eq!((lines.is_synced(), lines.is_embedded()), (timed, embedded));
        assert_eq!(lines.line(0).unwrap().text, if embedded { "embedded" } else { "sidecar" });
    }
    assert_eq!(lyrics_of(&lyrics, &library, "Track 5").unwrap().len(), 3);
    let (_, report) = LyricsStore::load(&library, &fixture.cache);
    assert_eq!(report.parsed, 0);
    fixture.text(&format!("{dir}/1-02. Track 2.lrc"), "[00:03]updated");
    let library = rescan(&mut store).library;
    let (lyrics, report) = lyrics.refresh(&library, &fixture.cache);
    assert_eq!(report.parsed, 1);
    assert_eq!(lyrics_of(&lyrics, &library, "Track 2").unwrap().line(0).unwrap().text, "updated");
}
