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
    Album, AlbumId, AlbumKey as LibraryAlbumKey, AlbumKind, ArtistId, Library, Rgb as LibraryRgb, TagNote, Track,
};
use honeyamp_core::player::{AlbumMatch, CurrentLyrics, QueueView, SearchResponse, SectionKind, Target, Waveform};
use honeyamp_core::queue::{EntryId, Shuffle};
use honeyamp_core::store::{PlaylistSummary, PlaylistTrack};
use honeyamp_ui::album_grid::{
    AlbumDetails, AlbumKey, AlbumTrack, GridAlbum, GroupAlbum, GroupDetails, MetaPart, TrackMark, fallback_colors,
};
use honeyamp_ui::format;
use honeyamp_ui::lyrics::{LyricLine, LyricWord};
use honeyamp_ui::queue::{CollectionArt, QueueAlbum, QueueTrack};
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
        AlbumKind::NonAlbumTracks if album.title.is_empty() => honeyamp_i18n::tr("app-no-album").to_string(),
        _ => album.title.clone(),
    }
}

/// A duration in seconds for the views.
pub(crate) fn seconds(duration: Duration) -> f32 {
    duration.as_secs_f32()
}

/// Which tag notes are left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NoteFilter {
    /// Missing loudness tags matter only while loudness is normalised: with the gain
    /// setting off, that note is left out.
    pub without_loudness: bool,
    /// The notes about missing MusicBrainz IDs (no release ID, artists without an ID,
    /// artists matched or left unmatched by name), left out for a library never tagged with them (`musicbrainz-warnings off`).
    pub without_musicbrainz: bool,
}

impl NoteFilter {
    fn keeps(self, note: &TagNote) -> bool {
        match note {
            TagNote::MissingLoudness { .. } => !self.without_loudness,
            TagNote::NoAlbumMbid
            | TagNote::NoArtistMbid { .. }
            | TagNote::ArtistMergedByName { .. }
            | TagNote::AmbiguousArtistName { .. } => !self.without_musicbrainz,
            _ => true,
        }
    }
}

/// The tag notes of an album as lines to read, without those `filter` leaves out.
pub(crate) fn tag_notes(notes: &[TagNote], filter: NoteFilter) -> Vec<SharedString> {
    notes.iter().filter(|note| filter.keeps(note)).map(note_text).collect()
}

fn note_text(note: &TagNote) -> SharedString {
    use honeyamp_i18n::tr;
    fn list<T: std::fmt::Display>(items: &[T]) -> String {
        items.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
    }
    let count = |id, n, total| format!("{} · {n}/{total}", tr(id));
    match note {
        TagNote::ArtistMergedByName { name } => format!("{} · {name}", tr("note-merged")),
        TagNote::AmbiguousArtistName { name } => format!("{} · {name}", tr("note-ambiguous")),
        TagNote::NoArtistMbid { names } => format!("{} · {}", tr("note-artist"), list(names)),
        TagNote::NoAlbumMbid => return tr("note-release").into(),
        TagNote::MissingYear { folder_year: Some(year) } => format!("{} · {year}", tr("note-year")),
        TagNote::MissingYear { folder_year: None } => return tr("note-no-year").into(),
        TagNote::MissingCover => return tr("note-cover").into(),
        TagNote::MissingLoudness { tracks, total } => count("note-gain", tracks, total),
        TagNote::MixedAlbumArtists { artists, untagged, total } => {
            let mut parts = Vec::new();
            if artists.len() > 1 {
                parts.push(format!("{} · {}", tr("note-mixed"), list(artists)));
            }
            if *untagged > 0 {
                parts.push(count("note-untagged", untagged, total));
            }
            parts.join(". ")
        }
        TagNote::InconsistentTrackNumbers { duplicates, missing, missing_discs, unnumbered, total } => {
            let mut parts = Vec::new();
            for (id, values) in [
                ("note-repeated", list(duplicates)),
                ("note-missing", list(missing)),
                ("note-discs", list(missing_discs)),
            ] {
                if !values.is_empty() {
                    parts.push(format!("{} · {values}", tr(id)));
                }
            }
            if *unnumbered > 0 {
                parts.push(count("note-number", unnumbered, total));
            }
            parts.join(". ")
        }
        _ => note.to_string(),
    }
    .into()
}

/// The grid key of a group tile. Group keys are hashed apart from album keys, so that
/// the two never meet in practice.
pub(crate) fn group_key(key: &GroupKey) -> AlbumKey {
    let mut hasher = DefaultHasher::new();
    "group".hash(&mut hasher);
    key.hash(&mut hasher);
    AlbumKey(hasher.finish())
}

/// Build only the requested tiles, in result order. Fallback colours belong to the
/// original positions so a tile keeps its colour as the query changes.
pub(super) fn tiles(
    view: &ArrangedView,
    notes: NoteFilter,
    colours: &super::colours::Colours,
    keys: &super::keys::KeyTable,
    places: impl Iterator<Item = usize>,
) -> Vec<GridAlbum> {
    let library = view.catalog.library();
    match view.units() {
        Units::Albums(albums) => {
            let count = places.size_hint().1.unwrap_or(0).min(albums.len());
            let mut seen = vec![false; library.albums.len()];
            let mut tiles: Vec<GridAlbum> = Vec::with_capacity(count);
            let mut previous_notes = &[][..];
            for place in places {
                let Some(&id) = albums.get(place) else { continue };
                let Some(album) = library.album(id) else { continue };
                let Some(tile) = keys.tile(id) else { continue };
                if std::mem::replace(&mut seen[tile.first.index()], true) {
                    continue;
                }
                // The raw captions live as long as the catalog. Resolve the
                // localized fallback and filtered tag warnings for this view.
                let warnings = library.album_notes(id);
                let previous = tiles.last();
                let (title, artist) = tile.caption.get_or_init(|| {
                    let artist = previous
                        .filter(|tile| tile.artist.as_ref() == album.artist)
                        .map_or_else(|| album.artist.clone().into(), |tile| tile.artist.clone());
                    (album.title.clone().into(), artist)
                });
                let lines = previous
                    .filter(|_| warnings == previous_notes)
                    .map_or_else(|| tag_notes(warnings, notes), |tile| tile.notes.clone());
                previous_notes = warnings;
                tiles.push(GridAlbum {
                    missing_cover: album.cover.is_none(),
                    key: tile.key,
                    title: if title.is_empty() { album_title(album).into() } else { title.clone() },
                    artist: artist.clone(),
                    colors: colors(album.cover.as_ref().and_then(|cover| colours.get(cover)), place),
                    collage: Vec::new(),
                    notes: lines,
                });
            }
            tiles
        }
        Units::Groups(groups) => {
            let mut labels: HashMap<usize, SharedString> = HashMap::new();
            places
                .filter_map(|place| {
                    let group = groups.get(place)?;
                    let colour = if group.cover_albums.is_empty() {
                        None
                    } else {
                        group.albums.iter().find_map(|&id| colours.get(library.album(id)?.cover.as_ref()?))
                    };
                    let collage = group.cover_albums.iter().filter_map(|&id| Some(keys.tile(id)?.key)).collect();
                    Some(GridAlbum {
                        missing_cover: group.cover_albums.is_empty(),
                        key: group_key(&group.key),
                        title: group.title.clone().into(),
                        artist: labels
                            .entry(group.album_count())
                            .or_insert_with_key(|&count| {
                                honeyamp_i18n::format("ui-albums", &[("count", count.into())]).into()
                            })
                            .clone(),
                        colors: colors(colour, place),
                        collage,
                        // A group's tile is no album: its albums carry their own notes.
                        notes: Vec::new(),
                    })
                })
                .collect()
        }
    }
}

/// The entries of the letter index for the units of a view at `places`, in that order:
/// each letter with the first tile (counted among `places`) that has it.
pub(crate) fn letters(view: &ArrangedView, places: impl Iterator<Item = usize>) -> Vec<(SharedString, usize)> {
    if view.letters.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    places
        .enumerate()
        .filter_map(|(tile, place)| Some((tile, *view.letters.get(place)?)))
        .filter(|(_, letter)| seen.insert(*letter))
        .map(|(tile, letter)| (letter.to_string().into(), tile))
        .collect()
}

/// Where a link leads: a group of the views that group by its kind (from the line
/// under an album's title, or the playing track's artist and year), the playing album
/// itself, or the live filter for an artist without a group (a guest).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Source(crate::api::SourceId, String, Option<String>),
    /// A group of the views that group by `by`.
    Group {
        by: GroupBy,
        key: GroupKey,
    },
    /// An album, with the cursor on one of its tracks.
    Album {
        album: LibraryAlbumKey,
        track: usize,
    },
    /// The live filter with this text.
    Filter(String),
}

impl Link {
    /// The link's id, the same for the same target every time.
    pub(crate) fn id(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            Link::Source(provider, id, artist) => {
                ("source", provider, id, artist).hash(&mut hasher);
            }
            Link::Group { by, key } => {
                by.name().hash(&mut hasher);
                key.hash(&mut hasher);
            }
            Link::Album { album, track } => {
                "album".hash(&mut hasher);
                album.hash(&mut hasher);
                track.hash(&mut hasher);
            }
            Link::Filter(text) => {
                "filter".hash(&mut hasher);
                text.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    /// A text part that leads here, remembered in `links`.
    pub(super) fn part(self, text: impl Into<SharedString>, links: &mut Vec<(u64, Link)>) -> MetaPart {
        let id = self.id();
        links.push((id, self));
        MetaPart::link(text, id)
    }
}

/// Where a link leads in the views of the config: the first view that groups by its
/// kind and the group's tile there (a year leads to the decade when no view groups by
/// year), the first view of albums for an album, or the filter.
pub(crate) fn link_target(link: &Link, views: &[View]) -> Option<LinkTarget> {
    let view = |by: GroupBy| views.iter().find(|view| view.group == by);
    match link {
        Link::Group { by, key } => {
            let (view, key) = match (key, view(*by)) {
                (_, Some(view)) => (view, key.clone()),
                (GroupKey::Year(year), None) => (view(GroupBy::Decade)?, GroupKey::Decade(year / 10 * 10)),
                _ => return None,
            };
            Some(LinkTarget::Unit { view: view.name.clone(), unit: group_key(&key) })
        }
        Link::Album { album, track } => {
            Some(LinkTarget::Album { view: view(GroupBy::None)?.name.clone(), album: grid_key(album), track: *track })
        }
        Link::Source(provider, id, artist) => Some(LinkTarget::Source(provider.clone(), id.clone(), artist.clone())),
        Link::Filter(text) => Some(LinkTarget::Filter(text.clone())),
    }
}

fn artist_filter(name: &str) -> String {
    if name.contains(char::is_whitespace) || name.contains('"') {
        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        format!("artist:\"{escaped}\"")
    } else {
        format!("artist:{name}")
    }
}

/// Where a credited artist appears in the browse views.
pub(crate) fn artist_link(library: &Library, id: ArtistId, by_artist: bool) -> Option<Link> {
    let artist = library.artist(id)?;
    if by_artist && library.albums.iter().any(|album| album.artists.contains(&id)) {
        Some(Link::Group { by: GroupBy::Artist, key: GroupKey::Artist(artist.key) })
    } else {
        Some(Link::Filter(artist_filter(&artist.name)))
    }
}

/// The line of the playing track's artists as text and links: each artist a link to
/// their group in the artists' view, or to the filter for their name when they have no
/// group (a guest), set in the track's own artist text where it names them (`A feat.
/// B`). Returns the parts with the links made.
pub(crate) fn artist_parts(library: &Library, track: &Track, views: &[GroupBy]) -> (Vec<MetaPart>, Vec<(u64, Link)>) {
    let mut links = Vec::new();
    let by_artist = views.contains(&GroupBy::Artist);
    let names: Vec<(&str, Link)> = track
        .artists
        .iter()
        .filter_map(|&id| Some((library.artist(id)?.name.as_str(), artist_link(library, id, by_artist)?)))
        .collect();
    if names.is_empty() {
        return (vec![MetaPart::text(track.artist.clone())], links);
    }
    // The names in the artist text, in order, with the words between them as text.
    let mut parts = Vec::new();
    let mut rest = track.artist.as_str();
    let mut placed = true;
    for (name, _) in &names {
        match rest.find(name) {
            Some(at) => {
                if at > 0 {
                    parts.push((rest[..at].to_string(), None));
                }
                parts.push((name.to_string(), Some(())));
                rest = &rest[at + name.len()..];
            }
            None => {
                placed = false;
                break;
            }
        }
    }
    let mut out = Vec::new();
    if placed {
        if !rest.is_empty() {
            parts.push((rest.to_string(), None));
        }
        let mut links_left = names.into_iter().map(|(_, link)| link);
        for (text, is_link) in parts {
            match is_link.and_then(|()| links_left.next()) {
                Some(link) => out.push(link.part(text, &mut links)),
                None => out.push(MetaPart::text(text)),
            }
        }
    } else {
        // The text does not name them as tagged: the names alone, between dots.
        for (index, (name, link)) in names.into_iter().enumerate() {
            if index > 0 {
                out.push(MetaPart::text(" · "));
            }
            out.push(link.part(name.to_string(), &mut links));
        }
    }
    (out, links)
}

/// The line under the playing track's artists: its album, a link that opens it with
/// the track under the cursor, and its year, a link to the year's group.
pub(crate) fn album_parts(album: &Album, track: usize, views: &[GroupBy]) -> (Vec<MetaPart>, Vec<(u64, Link)>) {
    let mut links = Vec::new();
    let mut parts = vec![Link::Album { album: album.key, track }.part(album_title(album), &mut links)];
    if let Some(year) = album.year {
        parts.push(MetaPart::text(" · "));
        let reachable = views.contains(&GroupBy::Year) || views.contains(&GroupBy::Decade);
        parts.push(if reachable {
            Link::Group { by: GroupBy::Year, key: GroupKey::Year(year) }.part(year.to_string(), &mut links)
        } else {
            MetaPart::text(year.to_string())
        });
    }
    (parts, links)
}

/// The panel of an open album: its line of facts (with links to its artist, year and
/// genres where `views` has views grouping by them) and its tracks, with the playing one
/// marked and those `matched` by the live filter, and its tag notes (without those
/// `note_filter` leaves out, as on its tile). Returns the
/// links made with their targets.
pub(crate) fn album_details(
    library: &Library,
    id: AlbumId,
    playing: Option<usize>,
    matched: Option<&AlbumMatch>,
    views: &[GroupBy],
    note_filter: NoteFilter,
) -> Option<(AlbumDetails, Vec<(u64, Link)>)> {
    let album = library.album(id)?;
    let tracks = library.album_tracks(id);
    let mut links = Vec::new();
    let mut part = |text: String, by: GroupBy, key: Option<GroupKey>| {
        // A year can lead to its decade.
        let reachable = views.contains(&by) || (by == GroupBy::Year && views.contains(&GroupBy::Decade));
        match key.filter(|_| reachable) {
            Some(key) => Link::Group { by, key }.part(text, &mut links),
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
    // Genres fold into a `+N` chip when the line has no room for them all.
    for (index, genre) in album.genres.iter().filter_map(|genre| library.genre(*genre)).enumerate() {
        meta.push(part(genre.to_string(), GroupBy::Genre, genre_keys.get(index).cloned()).foldable());
    }
    meta.push(MetaPart::text(honeyamp_i18n::format("ui-tracks", &[("count", tracks.len().into())])));
    meta.push(MetaPart::text(format::duration(album.duration_ms as f32 / 1000.0)));
    // Matches are a subsequence in album order. Compare IDs so a match on one
    // occurrence does not also light up another with the same stable key.
    let mut hits = matched.into_iter().flat_map(|found| &found.tracks).peekable();
    let mut mark = |index: usize| match hits.next_if(|hit| hit.id.index() == index) {
        Some(track) if track.lyrics => TrackMark::Lyrics,
        Some(track) if track.title || track.artist => TrackMark::Match,
        _ => TrackMark::None,
    };
    // Why the album matched by itself; its tracks say for themselves.
    let reasons = matched.map_or_else(Vec::new, |found| {
        found.fields.iter().map(|field| SharedString::from(field.to_string())).collect()
    });
    let details = AlbumDetails {
        layout: Default::default(),
        meta,
        tracks: tracks
            .iter()
            .enumerate()
            .map(|(index, track)| AlbumTrack {
                explicit: false,
                id: u128::from_le_bytes(*track.key.0.bytes()),
                disc: u32::from(track.disc),
                number: track.number.map(|number| number.to_string()).unwrap_or_default().into(),
                title: track.title.clone().into(),
                duration: format::duration(track.duration_ms as f32 / 1000.0).into(),
                mark: mark(album.first_track as usize + index),
            })
            .collect(),
        playing,
        reasons,
        notes: tag_notes(library.album_notes(id), note_filter),
    };
    Some((details, links))
}

/// Why the live filter matched an album, in short words for chips: its fields (`year
/// 2020`, `genre Shoegaze`, `artist …`), then `title`, `track`, `guest` and `lyrics`
/// for what else matched.
pub(crate) fn match_reasons(found: &AlbumMatch) -> Vec<SharedString> {
    use honeyamp_core::player::FieldMatch;
    use honeyamp_i18n::tr;
    let mut reasons: Vec<SharedString> = found
        .fields
        .iter()
        .map(|field| {
            match field {
                FieldMatch::Year(value) => format!("{} {value}", tr("app-year-label")),
                FieldMatch::Genre(value) => format!("{} {value}", tr("app-genre-label")),
                FieldMatch::Artist(value) => format!("{} {value}", tr("app-artist")),
            }
            .into()
        })
        .collect();
    let words = [
        (found.name && found.fields.is_empty(), tr("note-title")),
        (found.by_track(), tr("app-track")),
        (found.by_track_artist(), tr("note-guest")),
        (found.by_lyrics(), tr("app-lyrics")),
    ];
    reasons.extend(words.into_iter().filter(|(matched, _)| *matched).map(|(_, word)| SharedString::from(word)));
    reasons
}

/// The panel of an open group: how many albums over which years, and the albums, those
/// the live filter `matched` with the reasons.
pub(super) fn group_details(
    library: &Library,
    group: &ViewGroup,
    matched: &[AlbumMatch],
    colours: &super::colours::Colours,
) -> GroupDetails {
    let albums: Vec<&Album> = group.albums.iter().filter_map(|id| library.album(*id)).collect();
    let mut hits = matched.iter().peekable();
    let years = albums.iter().filter_map(|album| album.year);
    let mut meta = honeyamp_i18n::format("ui-albums", &[("count", albums.len().into())]);
    match (years.clone().min(), years.max()) {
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
                missing_cover: album.cover.is_none(),
                key: grid_key(&album.key),
                title: album_title(album).into(),
                detail: match album.year {
                    // In an artist's row the year is what tells albums apart; elsewhere the artist.
                    Some(year) if matches!(group.key, GroupKey::Artist(_)) => year.to_string().into(),
                    Some(year) => format!("{} · {year}", album.artist).into(),
                    None => album.artist.clone().into(),
                },
                colors: colors(album.cover.as_ref().and_then(|cover| colours.get(cover)), place),
                reasons: hits.next_if(|found| found.key == album.key).map(match_reasons).unwrap_or_default(),
            })
            .collect(),
    }
}

/// Keep the current copy of the album, even with repeated albums or reordered tracks.
pub(super) fn current_block_entry(view: &QueueView, key: &str, file: &std::path::Path) -> Option<EntryId> {
    let block = view.albums.iter().find(|block| block.tracks.iter().any(|row| row.current))?;
    block.tracks.iter().find(|row| row.key == key && row.file.as_deref() == Some(file)).map(|row| row.entry)
}

#[derive(Default)]
pub(super) struct QueueRows {
    positions: HashMap<EntryId, usize>,
    rows: Vec<FormattedRow>,
}

struct FormattedRow {
    source: Arc<honeyamp_core::player::QueueTrack>,
    playlist_position: Option<usize>,
    row: QueueTrack,
}

impl FormattedRow {
    fn new(track: &Arc<honeyamp_core::player::QueueTrack>, playlist_position: Option<usize>) -> Self {
        let row = QueueTrack {
            disc: track.disc,
            id: track.entry.0,
            upcoming: None,
            number: playlist_position
                .or_else(|| track.number.map(usize::from))
                .map(|number| number.to_string())
                .unwrap_or_default()
                .into(),
            title: track.title.clone().into(),
            explicit: track.remote.as_ref().is_some_and(|r| r.explicit),
            artist: playlist_position.map(|_| track.artist.clone().into()),
            duration: format::track_duration(seconds(track.duration)).into(),
        };
        Self { source: track.clone(), playlist_position, row }
    }

    fn matches(&self, track: &Arc<honeyamp_core::player::QueueTrack>, playlist_position: Option<usize>) -> bool {
        let old = &self.source;
        self.playlist_position == playlist_position
            && (Arc::ptr_eq(old, track)
                || (old.title == track.title
                    && old.artist == track.artist
                    && old.disc == track.disc
                    && old.number == track.number
                    && old.duration == track.duration
                    && old.remote.as_ref().is_some_and(|r| r.explicit)
                        == track.remote.as_ref().is_some_and(|r| r.explicit)))
    }
}

impl QueueRows {
    fn update(&mut self, view: &QueueView, next: &[EntryId]) {
        let rows = view.albums.iter().flat_map(|block| {
            block.tracks.iter().enumerate().map(move |(index, track)| (track, block.playlist.then_some(index + 1)))
        });
        if !self.rows.iter().map(|cached| cached.source.entry).eq(rows.clone().map(|(track, _)| track.entry)) {
            self.positions.clear();
            self.rows.clear();
            for (index, (track, position)) in rows.enumerate() {
                self.positions.insert(track.entry, index);
                self.rows.push(FormattedRow::new(track, position));
            }
        } else {
            for (cached, (track, position)) in self.rows.iter_mut().zip(rows) {
                if !cached.matches(track, position) {
                    *cached = FormattedRow::new(track, position);
                } else {
                    if !Arc::ptr_eq(&cached.source, track) {
                        cached.source = track.clone();
                    }
                    cached.row.upcoming = None;
                }
            }
        }
        for (rank, entry) in next.iter().enumerate() {
            if let Some(&index) = self.positions.get(entry) {
                self.rows[index].row.upcoming = Some(rank);
            }
        }
    }
}

/// The queue for the queue panel, with the playing track as `(block id, track)`.
pub(super) fn queue(
    view: &QueueView,
    next: &[EntryId],
    cache: &mut QueueRows,
) -> (Vec<QueueAlbum>, Option<(u64, usize)>, QueueTime) {
    cache.update(view, next);
    let mut rows = cache.rows.iter();
    let mut time = QueueTime { omit_remaining: view.albums.is_empty(), ..QueueTime::default() };
    let mut playing = None;
    let albums = view
        .albums
        .iter()
        .enumerate()
        .map(|(place, block)| {
            if let Some(track) = block.tracks.iter().position(|track| track.current) {
                playing = Some((block.id.0, track));
            }
            let length: Option<Duration> =
                block.tracks.iter().map(|track| (!track.duration.is_zero()).then_some(track.duration)).sum();
            let mut detail = Vec::new();
            if let Some(year) = block.year {
                detail.push(year.to_string());
            }
            if let Some(length) = length {
                detail.push(format::duration(seconds(length)));
            }
            let remote = block.tracks.first().and_then(|track| track.remote.as_ref());
            let collection = remote.filter(|_| block.playlist).and_then(|r| r.collection).map(|art| {
                use honeyamp_core::net::playback::CollectionArt as SourceArt;
                match art {
                    SourceArt::Likes => CollectionArt::Likes,
                    SourceArt::History => CollectionArt::History,
                }
            });
            QueueAlbum {
                playlist: block.playlist,
                collection,
                missing_cover: block.cover.is_none() && remote.is_none_or(|r| r.artwork.is_none()),
                id: block.id.0,
                title: block.title.clone().into(),
                artist: if block.playlist && block.artist.is_empty() {
                    let radio =
                        block.tracks.iter().any(|row| row.remote.as_ref().is_some_and(|r| r.radio_cursor.is_some()));
                    honeyamp_i18n::tr(if radio { "plugins-radio-title" } else { "queue-playlist" }).into()
                } else {
                    block.artist.clone().into()
                },
                detail: detail.join(" · ").into(),
                colors: colors(block.cover_colour, place),
                cover: None,
                tracks: block
                    .tracks
                    .iter()
                    .map(|track| {
                        let row = &rows.next().expect("formatted queue row").row;
                        if track.duration.is_zero()
                            && (track.current || row.upcoming.is_some() || view.current.is_none())
                        {
                            time.omit_remaining = true;
                        }
                        if track.current {
                            time.current = track.duration;
                        } else if row.upcoming.is_some() {
                            time.future += track.duration;
                        }
                        row.clone()
                    })
                    .collect(),
                whole: block.whole || block.playlist,
            }
        })
        .collect();
    if view.current.is_none() {
        time.future = view.duration;
    }
    (albums, playing, time)
}

/// Sum once per queue snapshot, not once per position update.
#[derive(Default)]
pub(crate) struct QueueTime {
    omit_remaining: bool,
    current: Duration,
    future: Duration,
}

impl QueueTime {
    // Position ticks and unrelated state updates (volume, pause, ...)
    // must use exactly the same boundary for each displayed second.
    pub(crate) fn remaining_seconds(&self, position: Duration) -> u64 {
        let left = self.current.saturating_sub(position) + self.future;
        left.as_secs() + u64::from(left.subsec_millis() >= 500)
    }

    pub(crate) fn remaining(&self, position: Duration) -> SharedString {
        if self.omit_remaining {
            return SharedString::default();
        }
        honeyamp_i18n::format(
            "app-time-left",
            &[("time", format::duration_seconds(self.remaining_seconds(position)).into())],
        )
        .into()
    }
}

pub(crate) fn shuffle_mode(shuffle: Shuffle) -> &'static str {
    match shuffle {
        Shuffle::Off => "",
        Shuffle::Tracks => honeyamp_i18n::tr("app-shuffle-tracks"),
        Shuffle::Albums => honeyamp_i18n::tr("app-shuffle-albums"),
    }
}

/// The lines of the lyrics view.
pub(crate) fn lyrics(lyrics: &CurrentLyrics) -> Vec<LyricLine> {
    lyrics
        .lines
        .iter()
        .map(|line| LyricLine {
            time: seconds(line.time),
            end: line.end.map(seconds),
            text: line.text.clone().into(),
            words: line
                .words
                .iter()
                .map(|word| LyricWord { until: word.until, start: seconds(word.start), end: seconds(word.end) })
                .collect(),
        })
        .collect()
}

/// The levels of the seek bar, 0 to 1 on a decibel scale fitted to the track: from the
/// loudness of each bucket ([`Waveform::levels`]), which follows what the ear hears, or,
/// in a waveform without it (an older cache), from the louder of its two peaks.
pub(crate) fn peaks(waveform: &Waveform) -> Arc<[f32]> {
    let levels = waveform.levels();
    if !levels.is_empty() {
        return levels.into();
    }
    let peaks: Vec<f32> =
        waveform.min.iter().zip(&waveform.max).map(|(low, high)| high.max(-low).clamp(0.0, 1.0)).collect();
    honeyamp_ui::waveform::levels_from_peaks(&peaks).into()
}

/// The codec and the rest of a format line: `FLAC 44.1 kHz 16 bit` gives `FLAC` and
/// `44.1 kHz 16 bit`.
pub(crate) fn split_format(format: &str) -> (SharedString, SharedString) {
    let format = format.trim();
    let ape = honeyamp_core::library::Codec::Ape.name();
    if let Some(detail) = format.strip_prefix(ape)
        && (detail.is_empty() || detail.starts_with(' '))
    {
        return (ape.into(), detail.trim().to_string().into());
    }
    match format.split_once(' ') {
        Some((codec, detail)) => (codec.to_string().into(), detail.trim().to_string().into()),
        None => (format.to_string().into(), SharedString::default()),
    }
}

/// A result's id: the same for the same target within its section, so that the
/// selection stays on it while the results change.
fn result_id(section: SectionKind, target: &Target, title: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    std::mem::discriminant(&section).hash(&mut hasher);
    target.hash(&mut hasher);
    // Plain lines of one song have the same playback target. Timed lines
    // can also share a timestamp, e.g. a translation beside the original.
    if section == SectionKind::Lyrics {
        title.hash(&mut hasher);
    }
    hasher.finish() & !PLAYLIST_BIT
}

/// The first four distinct local covers, in playlist order, for both the grid and search.
pub(crate) fn playlist_artwork<'a>(
    catalog: &honeyamp_core::catalog::Catalog,
    tracks: impl Iterator<Item = &'a PlaylistTrack>,
) -> Vec<LibraryAlbumKey> {
    let mut seen = Vec::with_capacity(4);
    tracks
        .filter_map(|item| {
            let PlaylistTrack::Local(key) = item else { return None };
            let (_, track) = catalog.track_in_album(*key)?;
            let album = catalog.library().album(track.album)?;
            let cover = album.cover.as_ref()?.key;
            if seen.contains(&cover) {
                return None;
            }
            seen.push(cover);
            Some(album.key)
        })
        .take(4)
        .collect()
}

// SQLite gives playlists positive signed IDs. Reserve the high bit for them.
const PLAYLIST_BIT: u64 = 1 << 63;

pub(super) fn playlist_id(id: u64) -> Option<i64> {
    (id & PLAYLIST_BIT != 0).then_some((id & !PLAYLIST_BIT) as i64)
}

fn playlist_section(query: &str, lists: &[PlaylistSummary]) -> Option<(SearchSection, usize, bool)> {
    let mut hits = lists
        .iter()
        .filter_map(|list| {
            let (score, ranges) = honeyamp_core::command::command_matches(query, "", &list.name)?;
            Some((score, list, ranges))
        })
        .collect::<Vec<_>>();
    hits.sort_by_key(|(score, ..)| std::cmp::Reverse(*score));
    let total = hits.len();
    let exact = hits.first()?.1.name.to_lowercase() == query.trim().to_lowercase();
    let rows = hits
        .into_iter()
        .take(20)
        .enumerate()
        .map(|(place, (_, list, matches))| SearchRow {
            explicit: false,
            id: PLAYLIST_BIT | list.id as u64,
            title: list.name.clone().into(),
            matches,
            subtitle: honeyamp_i18n::format("ui-tracks", &[("count", list.entry_count.into())]).into(),
            action: honeyamp_i18n::tr("playlist-play").into(),
            colors: colors(None, place),
            covers: Vec::new(),
            missing_cover: true,
            artist_picture: None,
            round: false,
            stacked: false,
            meta: SearchMeta::None,
        })
        .collect::<Vec<_>>();
    let count = section_count(total, rows.len());
    Some((SearchSection { title: honeyamp_i18n::tr("app-playlists").into(), count, rows }, total, exact))
}

fn section_count(total: usize, shown: usize) -> SharedString {
    if total > shown {
        honeyamp_i18n::format("app-out-of", &[("shown", shown.into()), ("total", total.into())]).into()
    } else {
        total.to_string().into()
    }
}

/// The results of a search for the popup, without covers yet.
pub(crate) struct Search {
    /// The results.
    pub results: SearchResults,
    /// What each result id stands for.
    pub targets: HashMap<u64, Target>,
    /// Albums in display order for each result, including playlist collages.
    pub albums: HashMap<u64, Vec<LibraryAlbumKey>>,
}

/// The results of a search for the popup, with what each result id stands for and
/// whose cover it shows.
pub(crate) fn search(response: &SearchResponse, playlists: &[PlaylistSummary]) -> Search {
    let mut targets = HashMap::new();
    let mut albums = HashMap::new();
    let mut total = 0;
    let mut correction = None;
    let mut sections = response
        .sections
        .iter()
        .map(|section| {
            total += section.total;
            let (title, action) = match section.kind {
                SectionKind::Albums => (honeyamp_i18n::tr("app-albums"), honeyamp_i18n::tr("app-play-album")),
                SectionKind::Artists => (honeyamp_i18n::tr("app-artists"), honeyamp_i18n::tr("app-play-artist")),
                SectionKind::Tracks => (honeyamp_i18n::tr("app-tracks"), honeyamp_i18n::tr("app-play-track")),
                SectionKind::Lyrics => (honeyamp_i18n::tr("app-lyrics"), honeyamp_i18n::tr("app-play-track")),
                SectionKind::Recent => (honeyamp_i18n::tr("app-played"), honeyamp_i18n::tr("app-play-album")),
            };
            let rows = section
                .hits
                .iter()
                .enumerate()
                .map(|(place, hit)| {
                    let id = result_id(section.kind, &hit.target, &hit.title);
                    targets.insert(id, hit.target.clone());
                    if let Some(album) = hit.album {
                        albums.insert(id, vec![album]);
                    }
                    if correction.is_none() {
                        correction.clone_from(&hit.correction);
                    }
                    let meta = match (&hit.target, hit.year) {
                        (Target::LyricLine { time, .. }, _) => {
                            SearchMeta::Timestamp(format::position(seconds(*time)).into())
                        }
                        _ if section.kind == SectionKind::Lyrics => SearchMeta::PlainLyrics,
                        (Target::Album(_), Some(year)) => SearchMeta::Text(year.to_string().into()),
                        _ => SearchMeta::None,
                    };
                    SearchRow {
                        explicit: false,
                        missing_cover: false,
                        id,
                        covers: Vec::new(),
                        artist_picture: None,
                        colors: colors(hit.cover_colour, place),
                        round: section.kind == SectionKind::Artists,
                        title: hit.title.clone().into(),
                        matches: hit.title_ranges.clone(),
                        subtitle: hit.subtitle.clone().into(),
                        stacked: section.kind == SectionKind::Lyrics,
                        meta,
                        // Recent listening mixes albums and tracks.
                        action: match (&hit.target, section.kind) {
                            (Target::Album(_), SectionKind::Recent) => honeyamp_i18n::tr("app-play-album"),
                            (_, SectionKind::Recent) => honeyamp_i18n::tr("app-play-track"),
                            _ => action,
                        }
                        .into(),
                    }
                })
                .collect::<Vec<_>>();
            SearchSection { title: title.into(), count: section_count(section.total, rows.len()), rows }
        })
        .collect::<Vec<_>>();
    if let Some((section, count, exact)) = playlist_section(&response.query, playlists) {
        total += count;
        let position = if exact {
            correction = None;
            0
        } else {
            response.sections.iter().take_while(|s| s.kind != SectionKind::Lyrics).count()
        };
        sections.insert(position, section);
    }
    Search {
        results: SearchResults {
            sections,
            summary: summary(&response.query, total, correction).into(),
            pending: false,
        },
        targets,
        albums,
    }
}

/// The note at the right of the popup's field: how many results, and the spelling a
/// typo was corrected to, worded as the filter field of the main window words it.
fn summary(query: &str, total: usize, correction: Option<String>) -> String {
    let matches = honeyamp_i18n::format("app-matches", &[("count", total.into())]);
    match (total, correction) {
        // Before anything is typed the popup shows what was played lately.
        _ if query.trim().is_empty() => String::new(),
        (0, _) => honeyamp_i18n::tr("app-no-match").to_string(),
        (_, Some(corrected)) => {
            format!("{} · {matches}", honeyamp_i18n::format("ui-corrected", &[("query", corrected.into())]))
        }
        (_, None) => matches,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::player::{QueueAlbum as CoreBlock, QueueTrack as CoreTrack};

    #[test]
    fn artist_links_keep_the_whole_name_in_one_filter() {
        use honeyamp_search::{Filter, Query};

        assert_eq!(artist_filter("Sky"), "artist:Sky");
        for name in ["Velvet North", r#"J "Sky" Jones"#, r#"A \ "B" year:2020"#, r#"A "B"\"#] {
            let query = Query::parse(&artist_filter(name));
            assert_eq!(query.filters(), [Filter::Artist(name.into())]);
            assert_eq!(query.text(), "");
        }
    }

    #[test]
    fn filtered_groups_keep_their_colours_and_reindex_their_letters() {
        use honeyamp_core::browse::IndexLetter;
        use honeyamp_core::config::SortKey;
        let view = ArrangedView {
            name: "Genres".into(),
            groups: ["Ambient", "Blues", "Classical"]
                .map(|title| ViewGroup {
                    title: title.into(),
                    albums: Vec::new(),
                    key: GroupKey::Genre(title.into()),
                    sort_name: title.into(),
                    search_name: title.to_lowercase(),
                    cover_albums: Vec::new(),
                })
                .into(),
            catalog: Arc::new(honeyamp_core::catalog::Catalog::new(Arc::default())),
            generation: 1,
            group: GroupBy::Genre,
            sort: SortKey::Title,
            letters: ['A', 'B', 'C'].map(IndexLetter::Latin).into(),
        };
        let notes = NoteFilter::default();
        let colours = Default::default();
        let keys = super::super::keys::KeyTable::default();
        let all = tiles(&view, notes, &colours, &keys, 0..3);
        let places = [2, 0];
        assert_eq!(tiles(&view, notes, &colours, &keys, places.into_iter()), [all[2].clone(), all[0].clone()]);
        assert_eq!(letters(&view, places.into_iter()), [("C".into(), 0), ("A".into(), 1)]);
        assert!(tiles(&view, notes, &colours, &keys, std::iter::empty()).is_empty());
    }

    #[test]
    fn tag_notes_read_as_lines_and_loudness_only_counts_with_gain() {
        let notes = [
            TagNote::NoAlbumMbid,
            TagNote::MissingLoudness { tracks: 2, total: 9 },
            TagNote::NoArtistMbid { names: vec!["Dusk".into()] },
            TagNote::MissingCover,
            TagNote::ArtistMergedByName { name: "Dusk".into() },
            TagNote::AmbiguousArtistName { name: "Dawn".into() },
        ];
        let lines = tag_notes(&notes, NoteFilter::default());
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0].as_ref(), TagNote::NoAlbumMbid.to_string());
        let without = tag_notes(&notes, NoteFilter { without_loudness: true, ..NoteFilter::default() });
        assert_eq!(without.len(), 5);
        assert!(!without.contains(&lines[1]));
        // Without the MusicBrainz notes, the other notes stay.
        let untagged = tag_notes(&notes, NoteFilter { without_musicbrainz: true, ..NoteFilter::default() });
        assert_eq!(
            untagged,
            vec![
                SharedString::from("Missing loudness tags · 2/9"),
                SharedString::from("No cover file or embedded artwork")
            ]
        );
        assert!(tag_notes(&[], NoteFilter::default()).is_empty());
    }

    fn track(entry: u64, seconds: u64, current: bool) -> CoreTrack {
        CoreTrack {
            origin: None,
            album: None,
            album_title: None,
            remote: None,
            file: None,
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
            playlist: false,
            insertion: None,
            id: EntryId(id),
            album: None,
            title: "Album".into(),
            artist: "Artist".into(),
            year: Some(1999),
            cover_colour: None,
            cover: None,
            tracks: tracks.into_iter().map(Arc::new).collect(),
            whole: false,
        }
    }

    #[test]
    fn grid_play_reuses_only_the_matching_file_in_the_current_block() {
        let song =
            |entry, path: &str| CoreTrack { key: "song".into(), file: Some(path.into()), ..track(entry, 100, false) };
        let view = QueueView {
            albums: vec![
                block(1, vec![song(1, "song.opus")]),
                block(2, vec![track(2, 100, true), song(3, "song.flac"), song(4, "song.opus")]),
                block(5, vec![song(5, "other.opus")]),
            ],
            current: Some(EntryId(2)),
            ..QueueView::default()
        };
        let find = |path: &str| current_block_entry(&view, "song", std::path::Path::new(path));
        assert_eq!(find("song.opus"), Some(EntryId(4)));
        assert_eq!(find("other.opus"), None);
    }

    #[test]
    fn collection_art_belongs_only_to_the_playlist_header() {
        use honeyamp_core::net::playback::{CollectionArt as SourceArt, Remote};

        let metadata = serde_json::from_value(serde_json::json!({
            "title": "Song", "artist": "Artist", "album": "Release", "duration_ms": 1000, "extension": "opus"
        }))
        .unwrap();
        let mut remote = Remote::from_metadata("source".into(), [0; 32], "song".into(), metadata);
        for (source, expected) in [
            (Some(SourceArt::Likes), Some(CollectionArt::Likes)),
            (Some(SourceArt::History), Some(CollectionArt::History)),
            (None, None),
        ] {
            remote.collection = source;
            let row = |id| CoreTrack { remote: Some(Arc::new(remote.clone())), ..track(id, 1, false) };
            let playlist = CoreBlock { playlist: true, ..block(1, vec![row(1)]) };
            let view = QueueView { albums: vec![playlist, block(2, vec![row(2)])], ..QueueView::default() };
            let (albums, _, _) = queue(&view, &[], &mut QueueRows::default());
            assert_eq!(albums[0].collection, expected);
            assert_eq!(albums[1].collection, None);
        }
    }

    #[test]
    fn queue_playlist_has_its_own_positions_and_track_artists() {
        let row = CoreTrack { artist: "Sky".into(), ..track(7, 42, true) };
        let mix = CoreBlock { playlist: true, title: "Mix".into(), year: None, ..block(7, vec![row]) };
        let view = QueueView { albums: vec![mix, block(8, vec![track(8, 1, false)])], ..QueueView::default() };
        let (albums, playing, _) = queue(&view, &[], &mut QueueRows::default());
        assert_eq!(playing, Some((7, 0)));
        assert_eq!(albums[0].title.as_ref(), "Mix");
        assert_eq!(albums[0].tracks[0].number.as_ref(), "1");
        assert_eq!(albums[0].tracks[0].title.as_ref(), "Track 7");
        assert_eq!(albums[0].tracks[0].artist.as_deref(), Some("Sky"));
        assert_eq!(albums[1].tracks[0].number.as_ref(), "8");
        assert_eq!(albums[1].tracks[0].title.as_ref(), "Track 8");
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
            ..QueueView::default()
        };
        let mut rows = QueueRows::default();
        let (albums, playing, time) = queue(&view, &[EntryId(3)], &mut rows);
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0].detail.as_ref(), "1999 · 5:00");
        assert_eq!(playing, Some((1, 1)));
        // 150 s of the current track and the 60 s after it.
        assert_eq!(time.remaining(Duration::from_secs(50)).as_ref(), "3:30 left");
        let empty = queue(&QueueView::default(), &[], &mut QueueRows::default()).2;
        assert_eq!(empty.remaining(Duration::ZERO).as_ref(), "");
        let (albums, _, shuffled) = queue(&view, &[EntryId(1)], &mut rows);
        assert_eq!(albums[0].tracks[0].upcoming, Some(0));
        assert_eq!(albums[1].tracks[0].upcoming, None);
        assert_eq!(shuffled.remaining(Duration::from_secs(50)).as_ref(), "4:10 left");
        assert_eq!(shuffled.remaining(Duration::from_secs(220)).as_ref(), "1:40 left");
        assert_eq!(shuffle_mode(Shuffle::Tracks), "Shuffle tracks");
        assert_eq!(shuffle_mode(Shuffle::Albums), "Shuffle albums");
        assert_eq!(shuffle_mode(Shuffle::Off), "");
    }

    #[test]
    fn queue_switch_reuses_labels_but_refreshes_changed_metadata() {
        // Long titles use shared storage instead of the inline string buffer.
        let tracks = (1..=2273)
            .map(|id| CoreTrack {
                title: format!("A long title for a playlist track number {id}"),
                ..track(id, 90, id == 1)
            })
            .collect();
        let mut view = QueueView {
            albums: vec![CoreBlock { playlist: true, ..block(1, tracks) }],
            current: Some(EntryId(1)),
            ..QueueView::default()
        };
        let mut rows = QueueRows::default();
        let (before, _, _) = queue(&view, &[EntryId(2), EntryId(3)], &mut rows);
        view.current = Some(EntryId(2));
        Arc::make_mut(&mut view.albums[0].tracks[0]).current = false;
        Arc::make_mut(&mut view.albums[0].tracks[1]).current = true;
        let (after, playing, _) = queue(&view, &[EntryId(3)], &mut rows);
        assert_eq!(playing, Some((1, 1)));
        assert_eq!(after[0].tracks[1].upcoming, None);
        assert_eq!(after[0].tracks[2].upcoming, Some(0));
        for (old, new) in before[0].tracks.iter().zip(&after[0].tracks) {
            assert_eq!(old.title.as_ptr(), new.title.as_ptr());
        }
        Arc::make_mut(&mut view.albums[0].tracks[2]).title = "Renamed".into();
        let (updated, _, _) = queue(&view, &[], &mut rows);
        assert_eq!(updated[0].tracks[2].title.as_ref(), "Renamed");
    }

    #[test]
    fn an_unknown_track_length_does_not_make_a_partial_total_look_complete() {
        for current in [1, 2] {
            let view = QueueView {
                albums: vec![block(1, vec![track(1, 0, current == 1), track(2, 60, current == 2)])],
                current: Some(EntryId(current)),
                track_count: 2,
                ..QueueView::default()
            };
            let next = if current == 1 { &[EntryId(2)][..] } else { &[] };
            let (albums, _, time) = queue(&view, next, &mut QueueRows::default());
            assert_eq!(albums[0].detail.as_ref(), "1999");
            assert_eq!(albums[0].tracks[0].duration.as_ref(), "--:--");
            let expected = if current == 1 { "" } else { "0:55 left" };
            assert_eq!(time.remaining(Duration::from_secs(5)).as_ref(), expected);
        }
    }

    #[test]
    fn queue_clock_ticks_on_remaining_time_even_in_a_long_queue() {
        let time = QueueTime {
            current: Duration::from_millis(60_300),
            future: Duration::from_secs(5_000 * 3600),
            omit_remaining: false,
        };
        for (elapsed, label) in [
            (0, "5000:01:00 left"),
            (800, "5000:01:00 left"),
            (801, "5000:00:59 left"),
            (1000, "5000:00:59 left"),
            (1801, "5000:00:58 left"),
        ] {
            assert_eq!(time.remaining(Duration::from_millis(elapsed)).as_ref(), label);
        }
    }

    #[test]
    fn formats_split_into_codec_and_detail() {
        for (format, expected) in [
            ("FLAC 44.1 kHz 16 bit 912 kbps", ("FLAC", "44.1 kHz 16 bit 912 kbps")),
            ("Monkey's Audio 96 kHz 24 bit", ("Monkey's Audio", "96 kHz 24 bit")),
            ("Monkey's Audio", ("Monkey's Audio", "")),
            ("FLAC · 24 bit · 96 kHz", ("FLAC", "· 24 bit · 96 kHz")),
            ("Opus", ("Opus", "")),
            ("", ("", "")),
        ] {
            let (codec, detail) = split_format(format);
            assert_eq!((codec.as_ref(), detail.as_ref()), expected);
            assert_eq!(format!("{codec} {detail}").trim(), format);
        }
    }

    #[test]
    fn playlist_names_match_cyrillic_and_keep_duplicate_names_distinct() {
        let list = |id, name: &str| PlaylistSummary { id, name: name.into(), revision: 1, entry_count: 3 };
        let lists = [list(1, "Белая ночь"), list(2, "Ночь"), list(3, "Ночь"), list(4, "День")];
        let (section, total, exact) = playlist_section(" нОЧЬ ", &lists).expect("playlist matches");
        assert!(exact);
        assert_eq!(total, 3);
        assert_eq!(section.rows.iter().filter_map(|row| playlist_id(row.id)).collect::<Vec<_>>(), [2, 3, 1]);
        let last = &section.rows[2];
        assert_eq!(&last.title[last.matches[0].clone()], "ночь");
        assert!(playlist_section(" ", &lists).is_none());
        assert!(playlist_section("ночь", &[]).is_none());
        assert!(playlist_section("дождь", &lists).is_none());
    }

    #[test]
    fn playlist_sections_limit_rows_but_count_every_match() {
        let lists = (1..=25)
            .map(|id| PlaylistSummary { id, name: format!("Morning {id}"), revision: 1, entry_count: 0 })
            .collect::<Vec<_>>();
        let (section, total, exact) = playlist_section("morn", &lists).expect("playlist matches");
        assert!(!exact);
        assert_eq!((section.rows.len(), total), (20, 25));
    }

    #[test]
    fn result_ids_follow_the_target() {
        let key: honeyamp_core::library::TrackKey = "h:0102030405060708090a0b0c0d0e0f10".parse().expect("key");
        let track = Target::Track(key);
        assert_eq!(playlist_id(result_id(SectionKind::Tracks, &track, "a")), None);
        let lyric = |target: &Target, text: &str| result_id(SectionKind::Lyrics, target, text);
        assert_ne!(result_id(SectionKind::Tracks, &track, "a"), lyric(&track, "a"));
        assert_ne!(lyric(&track, "first"), lyric(&track, "second"));
        let line = |time| Target::LyricLine { track: key, time: Duration::from_secs(time) };
        assert_eq!(lyric(&line(5), "a"), lyric(&line(5), "a"));
        assert_ne!(lyric(&line(5), "a"), lyric(&line(6), "a"));
        assert_ne!(lyric(&line(5), "a"), lyric(&line(5), "b"));
    }

    #[test]
    fn peaks_take_the_louder_side() {
        let waveform = Waveform {
            entry: EntryId(1),
            path: Default::default(),
            min: vec![-0.5, -0.1, -2.0],
            max: vec![0.2, 0.3, 0.1],
            rms: vec![],
        };
        // Without loudness the peaks give the levels: the loudest is 1.
        let levels = peaks(&waveform);
        assert_eq!(levels[2], 1.0);
        assert!(levels[0] > levels[1], "{levels:?}");
    }

    #[test]
    fn loudness_is_preferred_to_peaks() {
        let waveform = Waveform {
            entry: EntryId(1),
            path: Default::default(),
            min: vec![-1.0, -1.0],
            max: vec![1.0, 1.0],
            rms: vec![0.5, 0.25],
        };
        assert_eq!(&*peaks(&waveform), &waveform.levels()[..]);
        assert!(peaks(&waveform)[1] < 1.0, "loud peaks everywhere, but not loud everywhere");
    }

    #[test]
    fn the_popup_says_what_a_typo_was_corrected_to_and_how_many_match() {
        assert_eq!(summary("watre", 3, Some("water".into())), "corrected to “water” · 3 matches");
        assert_eq!(summary("watre", 1, Some("water".into())), "corrected to “water” · 1 match");
        assert_eq!(summary("water", 2, None), "2 matches");
        assert_eq!(summary("zzzz", 0, Some("zz".into())), "no matches");
        assert_eq!(summary("  ", 5, None), "", "the recent listening needs no note");
    }
}
