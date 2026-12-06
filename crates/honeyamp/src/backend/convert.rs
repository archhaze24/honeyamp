//! What the core player publishes, turned into what the views of the UI crate take.

use std::collections::HashMap;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use gpui::SharedString;
use honeyamp_core::browse::{ArrangedView, GroupKey, Units, ViewGroup};
use honeyamp_core::config::{GroupBy, View};
use honeyamp_core::library::{
    Album, AlbumId, AlbumKey as LibraryAlbumKey, AlbumKind, Library, Rgb as LibraryRgb, TrackKey,
};
use honeyamp_core::player::{AlbumMatch, CurrentLyrics, QueueView, SearchResponse, SectionKind, Target, Waveform};
use honeyamp_ui::album_grid::{
    AlbumDetails, AlbumKey, AlbumTrack, GridAlbum, GroupAlbum, GroupDetails, MetaPart, TrackMark, fallback_colors,
};
use honeyamp_ui::format;
use honeyamp_ui::lyrics::LyricLine;
use honeyamp_ui::queue::{QueueAlbum, QueueTrack};
use honeyamp_ui::search_popup::{SearchMeta, SearchRow, SearchSection};
use honeyamp_ui::tint::{CoverColors, Rgb};

use super::keys::grid_key;
use crate::player::{LinkTarget, SearchResults};

/// The colours of a cover, or made-up ones from the album's place until the library
/// knows them.
pub(crate) fn colors(colour: Option<LibraryRgb>, place: usize) -> CoverColors {
    match colour {
        Some(colour) => CoverColors::single(Rgb::new(colour.r, colour.g, colour.b)),
        None => fallback_colors(place),
    }
}

/// The title shown for an album; loose tracks of an artist have none of their own.
pub(crate) fn album_title(album: &Album) -> String {
    match album.kind {
        AlbumKind::NonAlbumTracks if album.title.is_empty() => "Tracks without an album".to_string(),
        _ => album.title.clone(),
    }
}

/// A duration in seconds for the views.
pub(crate) fn seconds(duration: Duration) -> f32 {
    duration.as_secs_f32()
}

/// The albums of a view for the grid, in order. An album that a view lists more than
/// once (in two genres) is shown at its first place: the grid needs unique keys.
pub(crate) fn grid_albums(view: &ArrangedView) -> Vec<GridAlbum> {
    let library = view.catalog.library();
    let mut seen = HashSet::new();
    view.albums()
        .filter_map(|id| library.album(id))
        .filter_map(|album| {
            let key = grid_key(&album.key);
            seen.insert(key).then_some((key, album))
        })
        .enumerate()
        .map(|(place, (key, album))| GridAlbum {
            key,
            title: album_title(album).into(),
            artist: album.artist.clone().into(),
            colors: colors(album.cover.as_ref().and_then(|cover| cover.colour), place),
            collage: Vec::new(),
        })
        .collect()
}

/// The grid key of a group tile. Group keys are hashed apart from album keys, so that
/// the two never meet in practice.
pub(crate) fn group_key(key: &GroupKey) -> AlbumKey {
    let mut hasher = DefaultHasher::new();
    "group".hash(&mut hasher);
    key.hash(&mut hasher);
    AlbumKey(hasher.finish())
}

/// The tiles of a view, in its order: its albums, or its groups with collages of their
/// covers.
pub(crate) fn tiles(view: &ArrangedView) -> Vec<GridAlbum> {
    let library = view.catalog.library();
    match view.units() {
        Units::Albums(_) => grid_albums(view),
        Units::Groups(groups) => groups
            .iter()
            .enumerate()
            .map(|(place, group)| {
                let albums: Vec<&Album> = group.albums.iter().filter_map(|id| library.album(*id)).collect();
                let colour = albums.iter().find_map(|album| album.cover.as_ref().and_then(|cover| cover.colour));
                // Each cover of the collage stands for the first album that shows it.
                let collage = group
                    .covers
                    .iter()
                    .filter_map(|cover| {
                        albums.iter().find(|album| album.cover.as_ref().is_some_and(|own| own.key == *cover))
                    })
                    .map(|album| grid_key(&album.key))
                    .collect();
                GridAlbum {
                    key: group_key(&group.key),
                    title: group.title.clone().into(),
                    artist: count_text(group.album_count(), "album", "albums").into(),
                    colors: colors(colour, place),
                    collage,
                }
            })
            .collect(),
    }
}

/// `1 album`, `12 albums`.
fn count_text(count: usize, one: &str, many: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {many}") }
}

/// The entries of the letter index for the units of a view at `places`, in that order:
/// each letter with the first tile (counted among `places`) that has it.
pub(crate) fn letters_of(view: &ArrangedView, places: &[usize]) -> Vec<(SharedString, usize)> {
    let mut seen = HashSet::new();
    places
        .iter()
        .enumerate()
        .filter_map(|(tile, place)| Some((tile, *view.letters.get(*place)?)))
        .filter(|(_, letter)| seen.insert(*letter))
        .map(|(tile, letter)| (letter.to_string().into(), tile))
        .collect()
}

/// The entries of the letter index for the units of a view in `places`.
pub(crate) fn letters(view: &ArrangedView, places: std::ops::Range<usize>) -> Vec<(SharedString, usize)> {
    letters_of(view, &places.collect::<Vec<_>>())
}

/// Where a link in the line under an album's title leads: a group of the views that
/// group by `by`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    pub by: GroupBy,
    pub key: GroupKey,
}

impl Link {
    /// The link's id, the same for the same group every time.
    fn id(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.by.name().hash(&mut hasher);
        self.key.hash(&mut hasher);
        hasher.finish()
    }
}

/// Where a link leads in the views of the config: the first view that groups by its
/// kind, and the group's tile there. A year leads to the decade when no view groups
/// by year.
pub(crate) fn link_target(link: &Link, views: &[View]) -> Option<LinkTarget> {
    let view = |by: GroupBy| views.iter().find(|view| view.group == by);
    let (view, key) = match (&link.key, view(link.by)) {
        (_, Some(view)) => (view, link.key.clone()),
        (GroupKey::Year(year), None) => (view(GroupBy::Decade)?, GroupKey::Decade(year / 10 * 10)),
        _ => return None,
    };
    Some(LinkTarget { view: view.name.clone(), unit: group_key(&key) })
}

/// The panel of an open album: its line of facts (with links to its artist, year and
/// genres where `views` has views grouping by them) and its tracks, with the playing one
/// marked and those `matched` by the live filter. Returns the links made with their
/// targets.
pub(crate) fn album_details(
    library: &Library,
    id: AlbumId,
    playing: Option<TrackKey>,
    matched: Option<&AlbumMatch>,
    views: &[GroupBy],
) -> Option<(AlbumDetails, Vec<(u64, Link)>)> {
    let album = library.album(id)?;
    let tracks = library.album_tracks(id);
    let mut links = Vec::new();
    let mut part = |text: String, by: GroupBy, key: Option<GroupKey>| {
        // A year can lead to its decade.
        let reachable = views.contains(&by) || (by == GroupBy::Year && views.contains(&GroupBy::Decade));
        match key.filter(|_| reachable) {
            Some(key) => {
                let link = Link { by, key };
                let id = link.id();
                links.push((id, link));
                MetaPart::link(text, id)
            }
            None => MetaPart::text(text),
        }
    };
    let mut meta = Vec::new();
    if !album.artist.is_empty() {
        let artist = GroupKey::of_album(GroupBy::Artist, album, library).into_iter().next();
        meta.push(part(album.artist.clone(), GroupBy::Artist, artist));
    }
    if let Some(year) = album.year {
        meta.push(part(year.to_string(), GroupBy::Year, Some(GroupKey::Year(year))));
    }
    let genre_keys = GroupKey::of_album(GroupBy::Genre, album, library);
    for (index, genre) in album.genres.iter().filter_map(|genre| library.genre(*genre)).enumerate() {
        meta.push(part(genre.to_string(), GroupBy::Genre, genre_keys.get(index).cloned()));
    }
    meta.push(MetaPart::text(count_text(tracks.len(), "track", "tracks")));
    meta.push(MetaPart::text(format::duration(album.duration_ms as f32 / 1000.0)));
    let mark = |key: TrackKey| match matched.and_then(|found| found.tracks.iter().find(|track| track.key == key)) {
        Some(track) if track.title => TrackMark::Match,
        Some(track) if track.lyrics => TrackMark::Lyrics,
        _ => TrackMark::None,
    };
    let details = AlbumDetails {
        meta,
        tracks: tracks
            .iter()
            .map(|track| AlbumTrack {
                disc: u32::from(track.disc),
                number: track.number.map(|number| number.to_string()).unwrap_or_default().into(),
                title: track.title.clone().into(),
                duration: format::duration(track.duration_ms as f32 / 1000.0).into(),
                mark: mark(track.key),
            })
            .collect(),
        playing: playing.and_then(|key| tracks.iter().position(|track| track.key == key)),
    };
    Some((details, links))
}

/// The panel of an open group: how many albums over which years, and the albums.
pub(crate) fn group_details(library: &Library, group: &ViewGroup) -> GroupDetails {
    let albums: Vec<&Album> = group.albums.iter().filter_map(|id| library.album(*id)).collect();
    let years: Vec<u16> = albums.iter().filter_map(|album| album.year).collect();
    let mut meta = count_text(albums.len(), "album", "albums");
    match (years.iter().min(), years.iter().max()) {
        // A year's albums all have that year, which is the group's name.
        _ if matches!(group.key, GroupKey::Year(_)) => {}
        (Some(first), Some(last)) if first == last => meta.push_str(&format!(" · {first}")),
        (Some(first), Some(last)) => meta.push_str(&format!(" · {first}–{last}")),
        _ => {}
    }
    GroupDetails {
        meta: meta.into(),
        albums: albums
            .iter()
            .enumerate()
            .map(|(place, album)| GroupAlbum {
                key: grid_key(&album.key),
                title: album_title(album).into(),
                detail: match album.year {
                    // In an artist's row the year is what tells albums apart; elsewhere the artist.
                    Some(year) if matches!(group.key, GroupKey::Artist(_)) => year.to_string().into(),
                    Some(year) => format!("{} · {year}", album.artist).into(),
                    None => album.artist.clone().into(),
                },
                colors: colors(album.cover.as_ref().and_then(|cover| cover.colour), place),
            })
            .collect(),
    }
}

/// The queue for the queue panel, with the playing track as `(block id, track)`.
pub(crate) fn queue(view: &QueueView) -> (Vec<QueueAlbum>, Option<(u64, usize)>) {
    let mut playing = None;
    let albums = view
        .albums
        .iter()
        .enumerate()
        .map(|(place, block)| {
            if let Some(track) = block.tracks.iter().position(|track| track.current) {
                playing = Some((block.id.0, track));
            }
            let length: Duration = block.tracks.iter().map(|track| track.duration).sum();
            let mut detail = Vec::new();
            if let Some(year) = block.year {
                detail.push(year.to_string());
            }
            detail.push(format::duration(seconds(length)));
            QueueAlbum {
                id: block.id.0,
                title: block.title.clone().into(),
                artist: block.artist.clone().into(),
                detail: detail.join(" · ").into(),
                colors: colors(block.cover_colour, place),
                cover: None,
                tracks: block
                    .tracks
                    .iter()
                    .map(|track| QueueTrack {
                        number: track.number.map(|number| number.to_string()).unwrap_or_default().into(),
                        title: track.title.clone().into(),
                        duration: format::duration(seconds(track.duration)).into(),
                    })
                    .collect(),
                whole: block.whole,
            }
        })
        .collect();
    (albums, playing)
}

/// The time left in the queue at `position` in the current track, as the heading of
/// the queue shows it; empty for an empty queue.
pub(crate) fn remaining(view: &QueueView, position: Duration) -> SharedString {
    let tracks = view.albums.iter().flat_map(|block| block.tracks.iter());
    let mut current_seen = false;
    let mut left = Duration::ZERO;
    for track in tracks {
        if track.current {
            current_seen = true;
            left += track.duration.saturating_sub(position);
        } else if current_seen {
            left += track.duration;
        }
    }
    if view.albums.is_empty() {
        return SharedString::default();
    }
    if !current_seen {
        left = view.duration;
    }
    format!("{} left", format::duration(seconds(left))).into()
}

/// The lines of the lyrics view.
pub(crate) fn lyrics(lyrics: &CurrentLyrics) -> Vec<LyricLine> {
    lyrics.lines.iter().map(|line| LyricLine { time: seconds(line.time), text: line.text.clone().into() }).collect()
}

/// The peaks of the seek bar: the louder of the two sides of every bucket.
pub(crate) fn peaks(waveform: &Waveform) -> Arc<[f32]> {
    waveform.min.iter().zip(&waveform.max).map(|(low, high)| high.max(-low).clamp(0.0, 1.0)).collect()
}

/// The codec and the rest of a format line: `FLAC 44.1 kHz 16 bit` gives `FLAC` and
/// `44.1 kHz 16 bit`.
pub(crate) fn split_format(format: &str) -> (SharedString, SharedString) {
    let format = format.trim();
    match format.split_once(' ') {
        Some((codec, detail)) => (codec.to_string().into(), detail.trim().to_string().into()),
        None => (format.to_string().into(), SharedString::default()),
    }
}

/// A result's id: the same for the same target in every response, so that the
/// selection stays on it while the results change.
fn result_id(target: &Target) -> u64 {
    let mut hasher = DefaultHasher::new();
    format!("{target:?}").hash(&mut hasher);
    hasher.finish()
}

/// The results of a search for the popup, without covers yet.
pub(crate) struct Search {
    /// The results.
    pub results: SearchResults,
    /// What each result id stands for.
    pub targets: HashMap<u64, Target>,
    /// The album whose cover each result shows, by result id.
    pub albums: HashMap<u64, LibraryAlbumKey>,
}

/// The results of a search for the popup, with what each result id stands for and
/// whose cover it shows.
pub(crate) fn search(response: &SearchResponse) -> Search {
    let mut targets = HashMap::new();
    let mut albums = HashMap::new();
    let mut total = 0;
    let mut correction = None;
    let sections = response
        .sections
        .iter()
        .map(|section| {
            total += section.total;
            let (title, action) = match section.kind {
                SectionKind::Albums => ("Albums", "Play album"),
                SectionKind::Artists => ("Artists", "Play artist"),
                SectionKind::Tracks => ("Tracks", "Play track"),
                SectionKind::Lyrics => ("Lyrics", "Play from line"),
                SectionKind::Recent => ("Recently played", "Play album"),
            };
            let rows = section
                .hits
                .iter()
                .enumerate()
                .map(|(place, hit)| {
                    let id = result_id(&hit.target);
                    targets.insert(id, hit.target.clone());
                    if let Some(album) = hit.album {
                        albums.insert(id, album);
                    }
                    if correction.is_none() {
                        correction.clone_from(&hit.correction);
                    }
                    let meta = match (&hit.target, hit.year) {
                        (Target::LyricLine { time, .. }, _) => {
                            SearchMeta::Timestamp(format::position(seconds(*time)).into())
                        }
                        (Target::Album(_), Some(year)) => SearchMeta::Text(year.to_string().into()),
                        _ => SearchMeta::None,
                    };
                    SearchRow {
                        id,
                        cover: None,
                        colors: colors(hit.cover_colour, place),
                        round: section.kind == SectionKind::Artists,
                        title: hit.title.clone().into(),
                        matches: hit.title_ranges.clone(),
                        subtitle: hit.subtitle.clone().into(),
                        stacked: section.kind == SectionKind::Lyrics,
                        meta,
                        // Recent listening mixes albums and tracks.
                        action: match (&hit.target, section.kind) {
                            (Target::Album(_), SectionKind::Recent) => "Play album",
                            (_, SectionKind::Recent) => "Play track",
                            _ => action,
                        }
                        .into(),
                    }
                })
                .collect::<Vec<_>>();
            let count = if section.total > rows.len() {
                format!("{} of {}", rows.len(), section.total)
            } else {
                section.total.to_string()
            };
            SearchSection { title: title.into(), count: count.into(), rows }
        })
        .collect();
    let summary = match (total, correction) {
        // Before anything is typed the popup shows what was played lately.
        _ if response.query.trim().is_empty() => String::new(),
        (0, _) => "no matches".to_string(),
        (_, Some(corrected)) => format!("matches for “{corrected}”"),
        (1, None) => "1 match".to_string(),
        (count, None) => format!("{count} matches"),
    };
    Search { results: SearchResults { sections, summary: summary.into() }, targets, albums }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::player::{QueueAlbum as CoreBlock, QueueTrack as CoreTrack};
    use honeyamp_core::queue::EntryId;

    fn track(entry: u64, seconds: u64, current: bool) -> CoreTrack {
        CoreTrack {
            entry: EntryId(entry),
            key: String::new(),
            title: format!("Track {entry}"),
            artist: String::new(),
            disc: 1,
            number: Some(entry as u16),
            duration: Duration::from_secs(seconds),
            current,
        }
    }

    fn block(id: u64, tracks: Vec<CoreTrack>) -> CoreBlock {
        CoreBlock {
            id: EntryId(id),
            album: None,
            title: "Album".into(),
            artist: "Artist".into(),
            year: Some(1999),
            cover_colour: None,
            cover: None,
            tracks,
            whole: false,
        }
    }

    #[test]
    fn the_queue_marks_the_playing_track_and_counts_what_is_left() {
        let view = QueueView {
            albums: vec![
                block(1, vec![track(1, 100, false), track(2, 200, true)]),
                block(3, vec![track(3, 60, false)]),
            ],
            current: Some(EntryId(2)),
            track_count: 3,
            duration: Duration::from_secs(360),
        };
        let (albums, playing) = queue(&view);
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0].detail.as_ref(), "1999 · 5:00");
        assert_eq!(playing, Some((1, 1)));
        // 150 s of the current track and the 60 s after it.
        assert_eq!(remaining(&view, Duration::from_secs(50)).as_ref(), "3:30 left");
        assert_eq!(remaining(&QueueView::default(), Duration::ZERO).as_ref(), "");
    }

    #[test]
    fn formats_split_into_codec_and_detail() {
        let (codec, detail) = split_format("FLAC 44.1 kHz 16 bit 912 kbps");
        assert_eq!((codec.as_ref(), detail.as_ref()), ("FLAC", "44.1 kHz 16 bit 912 kbps"));
        assert_eq!(split_format("Opus").1.as_ref(), "");
    }

    #[test]
    fn result_ids_follow_the_target() {
        let key: TrackKey = "h:0102030405060708090a0b0c0d0e0f10".parse().expect("key");
        let line = |time| Target::LyricLine { track: key, time: Duration::from_secs(time) };
        assert_eq!(result_id(&line(5)), result_id(&line(5)));
        assert_ne!(result_id(&line(5)), result_id(&line(6)));
    }

    #[test]
    fn peaks_take_the_louder_side() {
        let waveform = Waveform {
            entry: EntryId(1),
            path: Default::default(),
            min: vec![-0.5, -0.1, -2.0],
            max: vec![0.2, 0.3, 0.1],
        };
        assert_eq!(&*peaks(&waveform), &[0.5, 0.3, 1.0]);
    }
}
