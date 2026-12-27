//! Building the model from what was read from the files.
//!
//! The rules, in short:
//!
//! - An album is a folder. `MUSICBRAINZ_ALBUMID` splits a folder that holds several
//!   releases; tracks without the ID join the folder's only release when their `ALBUM`
//!   tag does not say otherwise.
//! - Tracks lying directly in the root or in an artist folder are loose: they are grouped
//!   by release ID or `ALBUM` tag, and those naming no album become the "non-album tracks"
//!   of their artist.
//! - An artist is a MusicBrainz artist ID with every spelling it is credited under. A
//!   credit without an ID joins the artist carrying that name if exactly one ID carries it
//!   in the same folder; failing that, if exactly one ID carries it in the whole library
//!   (an album that is not on MusicBrainz next to the artist's tagged ones). When several
//!   IDs carry the name, or none does, the credit is an artist of its own, keyed by the
//!   name. Names are compared folded ([`fold_name`]) against every spelling an ID is
//!   credited under. Folder names never name an artist.
//! - Each album gets [`TagNote`]s for what looks wrong in its tags, from the same data.
//!
//! Stable keys of albums and tracks without MusicBrainz IDs are hashes of names; see
//! [`AlbumKey`] and [`TrackKey`] for what they depend on.

use std::collections::HashMap;
use std::path::PathBuf;

use xxhash_rust::xxh3::Xxh3;

use crate::ids::{AlbumKey, ArtistKey, Mbid, TrackKey, fold_name};
use crate::model::{
    Album, AlbumId, AlbumKind, AlbumLoudness, Artist, ArtistId, Cover, CoverKey, EmbeddedPicture, FileStamp, GenreId,
    Library, Rgb, Sidecar, Track, UnreadableFile, index_u32,
};
use crate::names::{depth, last_component, nfc, parse_album_dir_name, parse_track_file_name};
use crate::notes::{AlbumNotes, Numbered, TagNote, album_artist_note, loudness_note, numbering_note};
use crate::tags::FileTags;

/// Version of the rules in this module. Raise it whenever the same files give another
/// model (grouping, keys, names, what counts as a cover, tag notes): the snapshot of an
/// older version is then not used, and the model is built afresh from the database.
pub(crate) const RULES_VERSION: u32 = 3;

/// The album artist shown for a folder whose tracks name different artists and no album
/// artist.
const VARIOUS_ARTISTS: &str = "Various Artists";

/// One audio file as the store knows it: where it is, what it looked like when it was
/// read, and what was read.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FileRecord {
    /// Index of the library root.
    pub root: u32,
    /// Folder relative to the root, `/`-separated.
    pub dir: String,
    /// File name.
    pub name: String,
    pub stamp: FileStamp,
    /// The `.lrc` file next to it.
    pub lyrics: Option<Sidecar>,
    /// Modified too recently for the stamp to prove anything; read again next time.
    pub unsettled: bool,
    /// The tags, or why the file could not be read.
    pub content: Result<FileTags, String>,
}

/// A folder: root index and relative path.
pub(crate) type DirKey = (u32, String);

/// The key of one version of a cover image: its absolute path, size, modification and
/// change time, and whether the image is a file or embedded in an audio file.
pub(crate) fn cover_key(path: &std::path::Path, stamp: FileStamp, embedded: bool) -> CoverKey {
    let mut hasher = Xxh3::new();
    hasher.update(path.as_os_str().as_encoded_bytes());
    hasher.update(&[0x1f, u8::from(embedded)]);
    hasher.update(&stamp.size.to_le_bytes());
    hasher.update(&stamp.mtime_ns.to_le_bytes());
    hasher.update(&stamp.changed_ns.to_le_bytes());
    CoverKey(hasher.digest128().to_be_bytes())
}

/// A readable file on its way to becoming a track.
struct Source {
    root: u32,
    dir: String,
    name: String,
    stamp: FileStamp,
    lyrics: Option<Sidecar>,
    unsettled: bool,
    tags: FileTags,
}

/// What makes tracks of one folder one album.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum GroupKey {
    /// A MusicBrainz release.
    Release(Mbid),
    /// The folder itself: every track of an album folder without a release ID.
    Folder,
    /// Loose tracks naming an album: folded album title and album artist.
    Titled(String, String),
    /// Loose tracks naming no album, by artist.
    NonAlbum(ArtistKey),
}

/// The value that occurs most often; the first one seen wins a tie.
fn most_common<T: PartialEq + Clone>(values: impl Iterator<Item = T>) -> Option<T> {
    let mut counts: Vec<(T, u32)> = Vec::new();
    for value in values {
        match counts.iter_mut().find(|(seen, _)| *seen == value) {
            Some((_, count)) => *count += 1,
            None => counts.push((value, 1)),
        }
    }
    let mut best: Option<(T, u32)> = None;
    for (value, count) in counts {
        if best.as_ref().is_none_or(|(_, most)| count > *most) {
            best = Some((value, count));
        }
    }
    best.map(|(value, _)| value)
}

/// A credit as the tags give it: a name, an ID, or both.
type Credit<'a> = (Option<&'a str>, Option<Mbid>);

/// Every spelling each MusicBrainz artist ID is credited under, from the tags of some
/// files that pair a name with an ID unambiguously. Collected over the whole library for
/// the names shown, and over one folder for resolving credits.
#[derive(Default)]
struct ArtistNames {
    by_mbid: HashMap<Mbid, Vec<(String, u32)>>,
    /// Folded name to the one ID carrying it; `None` when several IDs share the name.
    mbid_by_name: HashMap<String, Option<Mbid>>,
}

impl ArtistNames {
    fn collect(sources: &[Source]) -> ArtistNames {
        let mut names = ArtistNames::default();
        for source in sources {
            let tags = &source.tags;
            if !tags.artists.is_empty() && tags.artists.len() == tags.artist_mbids.len() {
                for (name, id) in tags.artists.iter().zip(&tags.artist_mbids) {
                    names.add(*id, name);
                }
            } else if let (true, [id], Some(name)) =
                (tags.artists.is_empty(), tags.artist_mbids.as_slice(), &tags.artist)
            {
                names.add(*id, name);
            }
            if let ([id], Some(name)) = (tags.album_artist_mbids.as_slice(), &tags.album_artist) {
                names.add(*id, name);
            }
        }
        for (id, spellings) in &mut names.by_mbid {
            spellings.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            for (spelling, _) in spellings.iter() {
                names
                    .mbid_by_name
                    .entry(fold_name(spelling))
                    .and_modify(|known| {
                        if *known != Some(*id) {
                            *known = None;
                        }
                    })
                    .or_insert(Some(*id));
            }
        }
        names
    }

    fn add(&mut self, id: Mbid, name: &str) {
        let spellings = self.by_mbid.entry(id).or_default();
        match spellings.iter_mut().find(|(spelling, _)| spelling == name) {
            Some((_, count)) => *count += 1,
            None => spellings.push((name.to_string(), 1)),
        }
    }

    fn knows(&self, id: Mbid) -> bool {
        self.by_mbid.contains_key(&id)
    }
}

struct ArtistBuilder {
    key: ArtistKey,
    mbid: Option<Mbid>,
    /// Spellings with the number of credits, most frequent first for artists with an ID.
    spellings: Vec<(String, u32)>,
    sort_name: Option<String>,
    /// A sort name from a credit matched to this artist by name across folders: used only
    /// when no credit of the artist's own gives one, so that an album without IDs cannot
    /// decide how the tagged artist sorts.
    fallback_sort_name: Option<String>,
    albums: Vec<u32>,
    appears_on: Vec<u32>,
    track_count: u32,
}

/// How a credit found its artist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Via {
    /// The credit carries the artist's ID.
    Id,
    /// A name without an ID that a file of the same folder pairs with exactly one ID.
    Folder,
    /// A name without an ID that exactly one ID carries somewhere in the library.
    Library,
    /// A name without an ID that several IDs carry: it stays an artist of its own.
    Ambiguous,
    /// A name without an ID that no ID carries.
    Name,
}

struct ArtistTable {
    /// The spellings of every artist ID over the whole library: the names shown.
    spellings: HashMap<Mbid, Vec<(String, u32)>>,
    /// Folded spelling to the one ID carrying it anywhere in the library; `None` when
    /// several IDs share it.
    library_names: HashMap<String, Option<Mbid>>,
    list: Vec<ArtistBuilder>,
    index: HashMap<ArtistKey, u32>,
}

impl ArtistTable {
    fn new(names: ArtistNames) -> ArtistTable {
        ArtistTable {
            spellings: names.by_mbid,
            library_names: names.mbid_by_name,
            list: Vec::new(),
            index: HashMap::new(),
        }
    }

    /// The ID a name without one stands for, and how it was found: the credit's folder
    /// first, then the whole library. Both maps are built from every file before any
    /// album is added, so the answer does not depend on the order of folders.
    fn match_name(&self, folded: &str, local: &ArtistNames) -> (Option<Mbid>, Via) {
        match local.mbid_by_name.get(folded) {
            Some(Some(id)) => return (Some(*id), Via::Folder),
            // The library has every name the folder has, and these IDs as well.
            Some(None) => return (None, Via::Ambiguous),
            None => {}
        }
        match self.library_names.get(folded) {
            Some(Some(id)) => (Some(*id), Via::Library),
            Some(None) => (None, Via::Ambiguous),
            None => (None, Via::Name),
        }
    }

    /// The artist with an ID, created on first use. `None` for an ID no file gives a
    /// name for.
    fn with_id(&mut self, id: Mbid) -> Option<u32> {
        let key = ArtistKey::from_mbid(id);
        if let Some(&position) = self.index.get(&key) {
            return Some(position);
        }
        let spellings = self.spellings.get(&id)?.clone();
        Some(self.insert(key, Some(id), spellings))
    }

    /// The artist a credit stands for, created on first use, and how it was found;
    /// `local` holds the names and IDs of the credit's folder. `None` when the credit
    /// names nobody: an empty name, or an ID no file gives a name for.
    fn resolve(&mut self, (name, mbid): Credit<'_>, local: &ArtistNames) -> Option<(u32, Via)> {
        if let Some(id) = mbid {
            return self.with_id(id).map(|position| (position, Via::Id));
        }
        let name = name?;
        let folded = fold_name(name);
        if folded.is_empty() {
            return None;
        }
        let (found, via) = self.match_name(&folded, local);
        if let Some(id) = found {
            // The name is one of the ID's own spellings, so it adds none: the artist keeps
            // the names its tagged credits give it.
            return self.with_id(id).map(|position| (position, via));
        }
        let key = ArtistKey::from_name(name);
        let position = match self.index.get(&key) {
            Some(&position) => position,
            None => self.insert(key, None, Vec::new()),
        };
        let spellings = &mut self.list[position as usize].spellings;
        match spellings.iter_mut().find(|(spelling, _)| spelling == name) {
            Some((_, count)) => *count += 1,
            None => spellings.push((name.to_string(), 1)),
        }
        Some((position, via))
    }

    /// The keys of the artists a list of credits stands for, without creating anyone.
    /// Mirrors [`ArtistTable::resolve`].
    fn keys_of(&self, credits: &[Credit<'_>], local: &ArtistNames) -> Vec<ArtistKey> {
        let key_of = |(name, mbid): &Credit<'_>| -> Option<ArtistKey> {
            if let Some(id) = mbid {
                return self.spellings.contains_key(id).then(|| ArtistKey::from_mbid(*id));
            }
            let folded = fold_name((*name)?);
            if folded.is_empty() {
                return None;
            }
            match self.match_name(&folded, local) {
                (Some(id), _) => Some(ArtistKey::from_mbid(id)),
                (None, _) => Some(ArtistKey::from_name(&folded)),
            }
        };
        let mut keys: Vec<ArtistKey> = Vec::with_capacity(credits.len());
        for key in credits.iter().filter_map(key_of) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }

    fn insert(&mut self, key: ArtistKey, mbid: Option<Mbid>, spellings: Vec<(String, u32)>) -> u32 {
        let position = index_u32(self.list.len());
        self.list.push(ArtistBuilder {
            key,
            mbid,
            spellings,
            sort_name: None,
            fallback_sort_name: None,
            albums: Vec::new(),
            appears_on: Vec::new(),
            track_count: 0,
        });
        self.index.insert(key, position);
        position
    }

    /// Resolves a list of credits, dropping those that name nobody and repeats. Credits
    /// without an ID are told to `notes`, when given.
    fn resolve_all(
        &mut self,
        credits: &[Credit<'_>],
        local: &ArtistNames,
        mut notes: Option<&mut CreditNotes>,
    ) -> Vec<(u32, Via)> {
        let mut out: Vec<(u32, Via)> = Vec::with_capacity(credits.len());
        for credit in credits {
            let Some((position, via)) = self.resolve(*credit, local) else { continue };
            if let (Some(notes), Some(name)) = (notes.as_deref_mut(), credit.0) {
                notes.add(name, via);
            }
            if !out.iter().any(|(known, _)| *known == position) {
                out.push((position, via));
            }
        }
        out
    }

    /// Gives the artist a sort name unless it has one; one from a credit matched across
    /// folders only counts when nothing else gives one.
    fn set_sort_name(&mut self, (position, via): (u32, Via), sort_name: &Option<String>) {
        let (Some(artist), Some(sort_name)) = (self.list.get_mut(position as usize), sort_name) else { return };
        let slot = if via == Via::Library { &mut artist.fallback_sort_name } else { &mut artist.sort_name };
        if slot.is_none() {
            *slot = Some(sort_name.clone());
        }
    }
}

/// The notes about the artist credits of one album: credits without an ID, by how they
/// were resolved.
struct CreditNotes {
    /// Whether the tag the credits come from had IDs that could not be paired with its
    /// names. Its names then lack IDs only in this library's reading, so "no ID" would be
    /// wrong to say.
    ids_tagged: bool,
    /// Rank of the kind of note, folded name and the name as credited.
    found: Vec<(u8, String, String)>,
}

impl CreditNotes {
    fn new() -> CreditNotes {
        CreditNotes { ids_tagged: false, found: Vec::new() }
    }

    fn add(&mut self, name: &str, via: Via) {
        let rank = match via {
            Via::Id => return,
            Via::Folder | Via::Library => 0,
            Via::Ambiguous => 1,
            Via::Name if self.ids_tagged => return,
            Via::Name => 2,
        };
        let folded = fold_name(name);
        if !self.found.iter().any(|(known_rank, known, _)| *known_rank == rank && *known == folded) {
            self.found.push((rank, folded, name.to_string()));
        }
    }

    /// The notes, by kind and then by name: the same whatever order the credits came in.
    /// Names nobody carries an ID for share one note.
    fn finish(mut self, out: &mut Vec<TagNote>) {
        self.found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let mut without_id: Vec<String> = Vec::new();
        for (rank, _, name) in self.found {
            match rank {
                0 => out.push(TagNote::ArtistMergedByName { name }),
                1 => out.push(TagNote::AmbiguousArtistName { name }),
                _ => without_id.push(name),
            }
        }
        if !without_id.is_empty() {
            out.push(TagNote::NoArtistMbid { names: without_id });
        }
    }
}

/// The individual artists a track is credited to.
fn track_credits<'a>(tags: &'a FileTags, names: &ArtistNames) -> Vec<Credit<'a>> {
    let ids = &tags.artist_mbids;
    if !tags.artists.is_empty() {
        return if tags.artists.len() == ids.len() {
            tags.artists.iter().zip(ids).map(|(name, id)| (Some(name.as_str()), Some(*id))).collect()
        } else {
            tags.artists.iter().map(|name| (Some(name.as_str()), None)).collect()
        };
    }
    credits_from_joined(tags.artist.as_deref(), ids, names)
}

/// The individual artists an album is credited to.
fn album_credits<'a>(tags: &'a FileTags, names: &ArtistNames) -> Vec<Credit<'a>> {
    credits_from_joined(tags.album_artist.as_deref(), &tags.album_artist_mbids, names)
}

/// Credits for a tag that holds one display string next to one or more IDs. With one ID
/// the string is that artist's name. With several, the string is a joined name nobody can
/// take apart, so the IDs stand on their own if files of the same folder name every one
/// of them; otherwise the string is credited as it is.
fn credits_from_joined<'a>(joined: Option<&'a str>, ids: &[Mbid], names: &ArtistNames) -> Vec<Credit<'a>> {
    match ids {
        [] => joined.map(|name| (Some(name), None)).into_iter().collect(),
        [id] if joined.is_some() || names.knows(*id) => vec![(joined, Some(*id))],
        [_] => Vec::new(),
        _ if ids.iter().all(|id| names.knows(*id)) => ids.iter().map(|id| (None, Some(*id))).collect(),
        _ => joined.map(|name| (Some(name), None)).into_iter().collect(),
    }
}

/// The name of the first artist a track credits, for telling who an album is by.
fn primary_credit(tags: &FileTags) -> Option<&str> {
    tags.artists.first().map(String::as_str).or(tags.artist.as_deref())
}

/// The album artist that goes into the stable keys of an album without a release ID and
/// of its tracks: the album artist tag, else the artist credited first on more than half
/// of the tracks, else "Various Artists". Unlike the album artist shown, it does not flip
/// when one track among many credits a guest.
fn key_artist(sources: &[Source], tagged: Option<&str>) -> String {
    if let Some(artist) = tagged {
        return artist.to_string();
    }
    let names: Vec<String> = sources.iter().filter_map(|source| primary_credit(&source.tags)).map(fold_name).collect();
    let Some(top) = most_common(names.iter()) else { return String::new() };
    let votes = names.iter().filter(|name| *name == top).count();
    if votes * 2 > names.len() { top.clone() } else { VARIOUS_ARTISTS.to_string() }
}

/// The artist a loose track without an album is filed under.
fn primary_artist_key(tags: &FileTags) -> ArtistKey {
    if let Some(id) = tags.album_artist_mbids.first().or(tags.artist_mbids.first()) {
        return ArtistKey::from_mbid(*id);
    }
    let name = tags.album_artist.as_deref().or(tags.artist.as_deref()).or(tags.artists.first().map(String::as_str));
    ArtistKey::from_name(name.unwrap_or(""))
}

fn group_key(tags: &FileTags, loose: bool) -> GroupKey {
    if let Some(id) = tags.album_mbid {
        return GroupKey::Release(id);
    }
    if !loose {
        return GroupKey::Folder;
    }
    match &tags.album {
        Some(album) => {
            let artist = tags.album_artist.as_deref().or(tags.artist.as_deref()).unwrap_or("");
            GroupKey::Titled(fold_name(album), fold_name(artist))
        }
        None => GroupKey::NonAlbum(primary_artist_key(tags)),
    }
}

/// Splits the files of one folder into albums.
fn group_dir(sources: Vec<Source>) -> Vec<(GroupKey, Vec<Source>)> {
    let loose = sources.first().is_none_or(|source| depth(&source.dir) < 2);
    let mut groups: Vec<(GroupKey, Vec<Source>)> = Vec::new();
    for source in sources {
        let key = group_key(&source.tags, loose);
        match groups.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, members)) => members.push(source),
            None => groups.push((key, vec![source])),
        }
    }
    // An album folder with one tagged release: tracks without the ID belong to it unless
    // their ALBUM tag names something else.
    let releases = groups.iter().filter(|(key, _)| matches!(key, GroupKey::Release(_))).count();
    if releases == 1
        && let Some(untagged_at) = groups.iter().position(|(key, _)| *key == GroupKey::Folder)
    {
        let (_, untagged) = groups.remove(untagged_at);
        let mut left_over = Vec::new();
        if let Some((_, release)) = groups.iter_mut().find(|(key, _)| matches!(key, GroupKey::Release(_))) {
            let title = most_common(release.iter().filter_map(|s| s.tags.album.as_deref())).map(fold_name);
            for source in untagged {
                let same_album = match (&source.tags.album, &title) {
                    (Some(album), Some(title)) => fold_name(album) == *title,
                    _ => true,
                };
                if same_album { release.push(source) } else { left_over.push(source) }
            }
        }
        if !left_over.is_empty() {
            groups.push((GroupKey::Folder, left_over));
        }
    }
    groups
}

/// Interns genre names in order of first appearance.
#[derive(Default)]
struct Genres {
    names: Vec<String>,
    index: HashMap<String, u32>,
}

impl Genres {
    fn intern(&mut self, name: &str) -> u32 {
        if let Some(&position) = self.index.get(name) {
            return position;
        }
        let position = index_u32(self.names.len());
        self.names.push(name.to_string());
        self.index.insert(name.to_string(), position);
        position
    }
}

struct Builder<'a> {
    roots: &'a [PathBuf],
    covers: &'a HashMap<DirKey, Sidecar>,
    colours: &'a HashMap<CoverKey, Rgb>,
    artists: ArtistTable,
    genres: Genres,
    albums: Vec<Album>,
    tracks: Vec<Track>,
    /// Tag notes of the albums that have any, in album order.
    notes: Vec<AlbumNotes>,
}

impl Builder<'_> {
    /// Adds the album made of `sources`; `local` holds the artist names and IDs of the
    /// album's folder.
    fn add_album(&mut self, group_key: GroupKey, mut sources: Vec<Source>, local: &ArtistNames) {
        let Some(first) = sources.first() else { return };
        let (root, dir) = (first.root, first.dir.clone());
        let album_position = index_u32(self.albums.len());
        let dir_name = nfc(last_component(&dir)).into_owned();
        let in_album_folder = depth(&dir) >= 2;
        let non_album = matches!(group_key, GroupKey::NonAlbum(_));
        // With a cover file nobody looks for embedded pictures, whatever an older reading
        // of the file found: the model is the same as after reading it now.
        let has_cover_file = self.covers.contains_key(&(root, dir.clone()));

        let title = match most_common(sources.iter().filter_map(|s| s.tags.album.as_deref())) {
            Some(title) => title.to_string(),
            None if non_album || !in_album_folder => String::new(),
            None => parse_album_dir_name(&dir_name).map_or(dir_name.as_str(), |(_, title)| title).to_string(),
        };

        // The album artist: the tag, or the track artist when all tracks agree on it.
        let tagged_artist = most_common(sources.iter().filter_map(|s| s.tags.album_artist.as_deref()));
        let representative = match tagged_artist {
            Some(artist) => sources.iter().position(|s| s.tags.album_artist.as_deref() == Some(artist)),
            None => None,
        };
        // "All tracks agree" means the same artists, however each track spells them.
        let uniform_track_artist = if tagged_artist.is_none() {
            let mut credited = sources.iter().map(|s| self.artists.keys_of(&track_credits(&s.tags, local), local));
            match credited.next() {
                Some(first) if !first.is_empty() && credited.all(|other| other == first) => {
                    most_common(sources.iter().filter_map(|s| s.tags.artist.as_deref()))
                }
                _ => None,
            }
        } else {
            None
        };
        let no_artist_at_all = sources.iter().all(|s| s.tags.artist.is_none() && s.tags.artists.is_empty());
        let artist = match (tagged_artist, uniform_track_artist) {
            (Some(artist), _) | (None, Some(artist)) => artist.to_string(),
            (None, None) if no_artist_at_all => String::new(),
            (None, None) => VARIOUS_ARTISTS.to_string(),
        };

        let mut credit_notes = CreditNotes::new();
        let (credits, ids_tagged): (Vec<Credit<'_>>, Option<bool>) = match (representative, uniform_track_artist) {
            (Some(position), _) => {
                let tags = &sources[position].tags;
                (album_credits(tags, local), Some(!tags.album_artist_mbids.is_empty()))
            }
            (None, Some(_)) => {
                let tags = &sources[0].tags;
                (track_credits(tags, local), Some(!tags.artist_mbids.is_empty()))
            }
            (None, None) if no_artist_at_all => (Vec::new(), None),
            // Made up here, not tagged: nothing to say about it.
            (None, None) => (vec![(Some(VARIOUS_ARTISTS), None)], None),
        };
        let notes = ids_tagged.map(|ids_tagged| {
            credit_notes.ids_tagged = ids_tagged;
            &mut credit_notes
        });
        let album_credited = self.artists.resolve_all(&credits, local, notes);
        let album_artists: Vec<u32> = album_credited.iter().map(|(position, _)| *position).collect();
        let artist_sort: Option<String> =
            most_common(sources.iter().filter_map(|s| s.tags.album_artist_sort.as_deref())).map(str::to_string);
        if let [only] = album_credited.as_slice() {
            self.artists.set_sort_name(*only, &artist_sort);
        }
        for &position in &album_artists {
            self.artists.list[position as usize].albums.push(album_position);
        }
        let artist_mbids = representative.map(|p| sources[p].tags.album_artist_mbids.clone()).unwrap_or_default();

        let key_artist = key_artist(&sources, tagged_artist);
        let key = match &group_key {
            GroupKey::Release(id) => AlbumKey::from_mbid(*id),
            GroupKey::NonAlbum(artist_key) => AlbumKey::non_album(*artist_key),
            GroupKey::Folder | GroupKey::Titled(..) => AlbumKey::from_names(&key_artist, &title),
        };
        let mbid = match group_key {
            GroupKey::Release(id) => Some(id),
            _ => None,
        };

        let release_group_mbid = most_common(sources.iter().filter_map(|s| s.tags.release_group_mbid));
        let date = most_common(sources.iter().filter_map(|s| s.tags.date));
        let original_date = most_common(sources.iter().filter_map(|s| s.tags.original_date));
        let folder_year = if in_album_folder { parse_album_dir_name(&dir_name).map(|(year, _)| year) } else { None };
        let year = original_date.map(|d| d.year).or(folder_year).or(date.map(|d| d.year));

        // Disc and track numbers: the tags first, then the file name; disc 1 by default.
        let mut positions: Vec<(u16, Option<u16>)> = sources
            .iter()
            .map(|source| {
                let from_name = parse_track_file_name(&source.name);
                let disc =
                    source.tags.disc_number.filter(|&d| d > 0).or(from_name.disc.filter(|&d| d > 0)).unwrap_or(1);
                (disc, source.tags.track_number.or(from_name.number))
            })
            .collect();
        let mut order: Vec<usize> = (0..sources.len()).collect();
        order.sort_by(|&a, &b| {
            let key = |i: usize| (positions[i].0, positions[i].1.unwrap_or(u16::MAX), sources[i].name.as_str());
            key(a).cmp(&key(b))
        });

        let mut loudness = AlbumLoudness::default();
        let mut genres: Vec<GenreId> = Vec::new();
        let mut disc_count = 1u16;
        let mut duration_ms = 0u64;
        let mut modified_ns = i64::MIN;
        let mut embedded_cover: Option<(String, FileStamp)> = None;
        let first_track = index_u32(self.tracks.len());

        // What the notes need from the tags, taken before the tracks consume them.
        let without_gain = sources.iter().filter(|source| !source.tags.loudness.has_gain()).count();
        let (mixed_album_artists, numbered) = if non_album {
            (None, Vec::new())
        } else {
            let mixed = album_artist_note(sources.iter().map(|source| source.tags.album_artist.as_deref()));
            let numbered: Vec<Numbered> = sources
                .iter()
                .zip(&positions)
                .map(|(source, &(disc, number))| Numbered { disc, number, tagged: source.tags.track_number.is_some() })
                .collect();
            (mixed, numbered)
        };

        let mut slots: Vec<Option<Source>> = sources.drain(..).map(Some).collect();
        for i in order {
            let Some(source) = slots.get_mut(i).and_then(Option::take) else { continue };
            let (disc, number) = std::mem::take(&mut positions[i]);
            let track_credits = track_credits(&source.tags, local);
            credit_notes.ids_tagged = !source.tags.artist_mbids.is_empty();
            let mut track_credited = self.artists.resolve_all(&track_credits, local, Some(&mut credit_notes));
            if track_credited.is_empty() {
                // Nothing names the track's artist: it is the album's.
                track_credited.clone_from(&album_credited);
            }
            for &(position, _) in &track_credited {
                let credited = &mut self.artists.list[position as usize];
                credited.track_count += 1;
                if !album_artists.contains(&position) && credited.appears_on.last() != Some(&album_position) {
                    credited.appears_on.push(album_position);
                }
            }
            let Source { name, stamp, lyrics, unsettled, tags, .. } = source;
            if let [only] = track_credited.as_slice() {
                self.artists.set_sort_name(*only, &tags.artist_sort);
            }

            let track_title = match tags.title {
                Some(title) => title,
                None => nfc(parse_track_file_name(&name).rest).into_owned(),
            };
            let track_key = match (tags.release_track_mbid, mbid, tags.recording_mbid) {
                (Some(release_track), _, _) => TrackKey::from_mbid(release_track),
                (None, Some(release), Some(recording)) => TrackKey::from_release(release, recording, disc, number),
                _ => TrackKey::from_names(&key_artist, &title, disc, number, &track_title),
            };

            let track_genres: Vec<GenreId> = tags.genres.iter().map(|g| GenreId(self.genres.intern(g))).collect();
            for genre in &track_genres {
                if !genres.contains(genre) {
                    genres.push(*genre);
                }
            }
            disc_count = disc_count.max(disc).max(tags.disc_total.unwrap_or(0));
            duration_ms += u64::from(tags.duration_ms);
            modified_ns = modified_ns.max(stamp.mtime_ns);
            let track_loudness = tags.loudness;
            loudness.replaygain_gain_db = loudness.replaygain_gain_db.or(track_loudness.replaygain_album_gain_db);
            loudness.replaygain_peak = loudness.replaygain_peak.or(track_loudness.replaygain_album_peak);
            loudness.r128_gain_q8 = loudness.r128_gain_q8.or(track_loudness.r128_album_gain_q8);
            if embedded_cover.is_none() && tags.picture == EmbeddedPicture::Present {
                embedded_cover = Some((name.clone(), stamp));
            }

            self.tracks.push(Track {
                key: track_key,
                album: AlbumId(album_position),
                title: track_title,
                artist: tags.artist.unwrap_or_else(|| artist.clone()),
                artist_sort: tags.artist_sort,
                artists: track_credited.into_iter().map(|(position, _)| ArtistId(position)).collect(),
                disc,
                number,
                duration_ms: tags.duration_ms,
                audio: tags.audio,
                flac_signature: tags.flac_signature,
                genres: track_genres,
                recording_mbid: tags.recording_mbid,
                release_track_mbid: tags.release_track_mbid,
                loudness: track_loudness,
                file_name: name,
                stamp,
                lyrics,
                embedded_lyrics: tags.embedded_lyrics,
                picture: if has_cover_file { EmbeddedPicture::Unknown } else { tags.picture },
                unsettled,
            });
        }

        let cover = self.cover(root, &dir, embedded_cover);

        // The notes, always in this order. A group of loose tracks is no release: it has
        // no release ID, year, cover or numbering to speak of.
        let mut notes: Vec<TagNote> = Vec::new();
        credit_notes.finish(&mut notes);
        if !non_album {
            if mbid.is_none() {
                notes.push(TagNote::NoAlbumMbid);
            }
            if date.is_none() && original_date.is_none() {
                notes.push(TagNote::MissingYear { folder_year });
            }
            if cover.is_none() {
                notes.push(TagNote::MissingCover);
            }
        }
        // One slot per track, emptied as the tracks were built.
        notes.extend(loudness_note(without_gain, slots.len()));
        notes.extend(mixed_album_artists);
        if !non_album {
            notes.extend(numbering_note(&numbered, disc_count));
        }
        if !notes.is_empty() {
            self.notes.push(AlbumNotes { album: AlbumId(album_position), notes });
        }

        self.albums.push(Album {
            key,
            kind: if non_album { AlbumKind::NonAlbumTracks } else { AlbumKind::Album },
            title,
            artist,
            artist_sort,
            artists: album_artists.into_iter().map(ArtistId).collect(),
            date,
            original_date,
            year,
            genres,
            disc_count,
            duration_ms,
            loudness,
            cover,
            mbid,
            release_group_mbid,
            artist_mbids,
            modified_ns: if modified_ns == i64::MIN { 0 } else { modified_ns },
            root,
            dir,
            first_track,
            track_count: index_u32(self.tracks.len()) - first_track,
        });
    }

    /// The album's cover: the folder's cover file, or else an embedded picture.
    fn cover(&self, root: u32, dir: &str, embedded: Option<(String, FileStamp)>) -> Option<Cover> {
        let folder =
            self.roots.get(root as usize).map(|path| if dir.is_empty() { path.clone() } else { path.join(dir) });
        let (file_name, stamp, embedded) = match self.covers.get(&(root, dir.to_string())) {
            Some(sidecar) => (sidecar.file_name.clone(), sidecar.stamp, false),
            None => {
                let (file_name, stamp) = embedded?;
                (file_name, stamp, true)
            }
        };
        let key = cover_key(&folder?.join(&file_name), stamp, embedded);
        Some(Cover { key, embedded, file_name, stamp, colour: self.colours.get(&key).copied() })
    }
}

/// Lower-cased text artists and genres are sorted by.
fn sort_text(text: &str) -> String {
    text.to_lowercase()
}

/// Builds the library from the records of all files.
///
/// `covers` maps a folder to its cover file; `colours` holds the dominant colours already
/// computed, by cover key.
pub(crate) fn assemble(
    roots: Vec<PathBuf>,
    mut records: Vec<FileRecord>,
    covers: &HashMap<DirKey, Sidecar>,
    colours: &HashMap<CoverKey, Rgb>,
) -> Library {
    records.sort_by(|a, b| (a.root, &a.dir, &a.name).cmp(&(b.root, &b.dir, &b.name)));

    let mut unreadable = Vec::new();
    let mut sources = Vec::with_capacity(records.len());
    for record in records {
        let FileRecord { root, dir, name, stamp, lyrics, unsettled, content } = record;
        match content {
            Ok(tags) => sources.push(Source { root, dir, name, stamp, lyrics, unsettled, tags }),
            Err(reason) => unreadable.push(UnreadableFile { root, dir, file_name: name, stamp, reason }),
        }
    }

    let names = ArtistNames::collect(&sources);
    let mut builder = Builder {
        roots: &roots,
        covers,
        colours,
        artists: ArtistTable::new(names),
        genres: Genres::default(),
        albums: Vec::new(),
        tracks: Vec::with_capacity(sources.len()),
        notes: Vec::new(),
    };

    let mut pending: Vec<Source> = Vec::new();
    let add_folder = |builder: &mut Builder<'_>, folder: Vec<Source>| {
        let local = ArtistNames::collect(&folder);
        for (key, members) in group_dir(folder) {
            builder.add_album(key, members, &local);
        }
    };
    for source in sources {
        if pending.first().is_some_and(|first| (first.root, &first.dir) != (source.root, &source.dir)) {
            add_folder(&mut builder, std::mem::take(&mut pending));
        }
        pending.push(source);
    }
    add_folder(&mut builder, pending);

    let Builder { artists, genres, mut albums, mut tracks, notes, .. } = builder;

    // Artists and genres were numbered as they turned up; sort them and renumber.
    let (artists, artist_map) = finish_artists(artists);
    let (genres, genre_map) = finish_genres(genres);
    for album in &mut albums {
        remap(&mut album.artists, &artist_map, |id| id.0, ArtistId);
        remap(&mut album.genres, &genre_map, |id| id.0, GenreId);
    }
    for track in &mut tracks {
        remap(&mut track.artists, &artist_map, |id| id.0, ArtistId);
        remap(&mut track.genres, &genre_map, |id| id.0, GenreId);
    }
    Library::from_parts(roots, genres, artists, albums, tracks, unreadable, notes)
}

fn remap<T: Copy>(ids: &mut [T], map: &[u32], get: impl Fn(T) -> u32, make: impl Fn(u32) -> T) {
    for id in ids {
        if let Some(&new) = map.get(get(*id) as usize) {
            *id = make(new);
        }
    }
}

/// Sorts the artists and returns them with the map from old to new positions.
fn finish_artists(table: ArtistTable) -> (Vec<Artist>, Vec<u32>) {
    let mut built: Vec<(usize, String, Artist)> = table
        .list
        .into_iter()
        .enumerate()
        .map(|(old, mut builder)| {
            if builder.mbid.is_none() {
                builder.spellings.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            }
            let mut spellings = builder.spellings.into_iter().map(|(spelling, _)| spelling);
            let name = spellings.next().unwrap_or_default();
            let artist = Artist {
                key: builder.key,
                name,
                other_names: spellings.collect(),
                sort_name: builder.sort_name.or(builder.fallback_sort_name),
                mbid: builder.mbid,
                albums: builder.albums.into_iter().map(AlbumId).collect(),
                appears_on: builder.appears_on.into_iter().map(AlbumId).collect(),
                track_count: builder.track_count,
            };
            let sort_key = sort_text(artist.sort_name.as_deref().unwrap_or(&artist.name));
            (old, sort_key, artist)
        })
        .collect();
    built.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.key.cmp(&b.2.key)));
    let mut map = vec![0u32; built.len()];
    let mut artists = Vec::with_capacity(built.len());
    for (new, (old, _, artist)) in built.into_iter().enumerate() {
        if let Some(slot) = map.get_mut(old) {
            *slot = index_u32(new);
        }
        artists.push(artist);
    }
    (artists, map)
}

/// Sorts the genre names and returns them with the map from old to new positions.
fn finish_genres(genres: Genres) -> (Vec<String>, Vec<u32>) {
    let mut named: Vec<(usize, String)> = genres.names.into_iter().enumerate().collect();
    named.sort_by(|a, b| sort_text(&a.1).cmp(&sort_text(&b.1)).then_with(|| a.1.cmp(&b.1)));
    let mut map = vec![0u32; named.len()];
    let mut names = Vec::with_capacity(named.len());
    for (new, (old, name)) in named.into_iter().enumerate() {
        if let Some(slot) = map.get_mut(old) {
            *slot = index_u32(new);
        }
        names.push(name);
    }
    (names, map)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::{AudioInfo, Codec, Loudness, PartialDate, TrackId};
    use crate::notes::TrackPosition;

    const ARTIST_A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    const ARTIST_B: &str = "bbbbbbbb-0000-4000-8000-000000000002";
    const ARTIST_C: &str = "cccccccc-0000-4000-8000-000000000003";
    const RELEASE_1: &str = "11111111-0000-4000-8000-000000000001";
    const RELEASE_2: &str = "22222222-0000-4000-8000-000000000002";

    fn id(text: &str) -> Mbid {
        Mbid::parse(text).expect("a valid test ID")
    }

    fn audio(codec: Codec) -> AudioInfo {
        AudioInfo { codec, sample_rate: 48_000, bit_depth: None, bitrate_kbps: 128, channels: 2 }
    }

    /// A record of a readable Opus file; `edit` fills in its tags.
    pub(crate) fn record(dir: &str, name: &str, edit: impl FnOnce(&mut FileTags)) -> FileRecord {
        let mut tags = FileTags::empty(audio(Codec::Opus));
        tags.duration_ms = 60_000;
        tags.picture = EmbeddedPicture::Absent;
        edit(&mut tags);
        FileRecord {
            root: 0,
            dir: dir.to_string(),
            name: name.to_string(),
            stamp: FileStamp { size: 1000, mtime_ns: 5_000, changed_ns: 5_000 },
            lyrics: None,
            unsettled: false,
            content: Ok(tags),
        }
    }

    pub(crate) fn build(records: Vec<FileRecord>) -> Library {
        assemble(vec![PathBuf::from("/music")], records, &HashMap::new(), &HashMap::new())
    }

    fn text(value: &str) -> Option<String> {
        Some(value.to_string())
    }

    /// Tags as Picard writes them for a track of a one-artist album.
    fn tagged(
        tags: &mut FileTags,
        artist: &str,
        artist_id: &str,
        album: &str,
        release: &str,
        number: u16,
        title: &str,
    ) {
        tags.title = text(title);
        tags.artist = text(artist);
        tags.artists = vec![artist.to_string()];
        tags.artist_mbids = vec![id(artist_id)];
        tags.album = text(album);
        tags.album_artist = text(artist);
        tags.album_artist_mbids = vec![id(artist_id)];
        tags.album_mbid = Some(id(release));
        tags.track_number = Some(number);
        tags.disc_number = Some(1);
    }

    fn artist_names(library: &Library) -> Vec<&str> {
        library.artists.iter().map(|artist| artist.name.as_str()).collect()
    }

    fn titles(library: &Library) -> Vec<&str> {
        library.tracks.iter().map(|track| track.title.as_str()).collect()
    }

    #[test]
    fn one_artist_id_with_several_spellings_is_one_artist() {
        // One folder holds albums credited to "Dusk" and to "DUSK": the same artist ID.
        let library = build(vec![
            record("dusk/2001 - One", "1-01. A.opus", |t| tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A")),
            record("dusk/2001 - One", "1-02. B.opus", |t| tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 2, "B")),
            record("dusk/2005 - Two", "1-01. C.opus", |t| tagged(t, "DUSK", ARTIST_A, "Two", RELEASE_2, 1, "C")),
        ]);
        assert_eq!(library.artists.len(), 1);
        let artist = &library.artists[0];
        assert_eq!(artist.name, "Dusk", "the most frequent spelling names the artist");
        assert_eq!(artist.other_names, ["DUSK"]);
        assert_eq!(artist.mbid, Some(id(ARTIST_A)));
        assert_eq!(artist.key, ArtistKey::from_mbid(id(ARTIST_A)));
        assert_eq!(artist.albums, [AlbumId(0), AlbumId(1)]);
        assert_eq!(artist.track_count, 3);
        assert!(artist.appears_on.is_empty());
        // Each album keeps the spelling it was tagged with.
        assert_eq!(library.albums[1].artist, "DUSK");
        assert_eq!(library.albums[1].artists, [ArtistId(0)]);
        assert_eq!(library.artist_by_key(artist.key), Some(ArtistId(0)));
    }

    #[test]
    fn the_folder_name_never_names_the_artist() {
        let library = build(vec![record("Some Folder/2001 - Shelter", "03. Rain.opus", |_| {})]);
        assert!(library.artists.is_empty(), "{:?}", artist_names(&library));
        let album = &library.albums[0];
        assert_eq!((album.title.as_str(), album.artist.as_str(), album.year), ("Shelter", "", Some(2001)));
        assert!(album.artists.is_empty());
        let track = &library.tracks[0];
        assert_eq!((track.title.as_str(), track.disc, track.number), ("Rain", 1, Some(3)));
        assert_eq!(track.artist, "");
    }

    #[test]
    fn a_credit_without_an_id_joins_the_artist_of_that_name_in_its_folder() {
        let dir = "x/2001 - One";
        let library = build(vec![
            record(dir, "1-01. A.opus", |t| tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A")),
            // A track of the same release without IDs, in other letter case.
            record(dir, "1-02. B.opus", |t| {
                tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 2, "B");
                t.artist = text("DUSK");
                t.artists.clear();
                t.artist_mbids.clear();
            }),
        ]);
        assert_eq!(artist_names(&library), ["Dusk"]);
        assert_eq!(library.tracks[1].artists, [ArtistId(0)]);
        assert_eq!(library.artists[0].other_names, Vec::<String>::new(), "spellings come from credits with an ID");
    }

    /// Tags with nothing to warn about besides what a test sets: a date, loudness and an
    /// embedded picture on top of [`tagged`].
    fn fine(tags: &mut FileTags) {
        tags.date = PartialDate::parse("2001-02-03");
        tags.loudness.r128_track_gain_q8 = Some(-512);
        tags.picture = EmbeddedPicture::Present;
    }

    fn notes_of<'a>(library: &'a Library, title: &str) -> &'a [TagNote] {
        let position = library.albums.iter().position(|album| album.title == title).expect("the album");
        library.album_notes(AlbumId(index_u32(position)))
    }

    const SUN: &str = "Конец солнечных дней";

    /// Three albums of an artist with IDs in folders of their own, and one album that is
    /// not on MusicBrainz, spelled in other letter case.
    fn split_artist() -> Vec<FileRecord> {
        let album = |year: u16, title: &'static str, release: &'static str| {
            record(&format!("{SUN}/{year} - {title}"), "1-01. T.opus", move |t| {
                tagged(t, SUN, ARTIST_A, title, release, 1, "T");
                fine(t);
            })
        };
        vec![
            album(2021, "Первый", RELEASE_1),
            album(2023, "Второй", RELEASE_2),
            album(2024, "Третий", "33333333-0000-4000-8000-000000000003"),
            record(&format!("{SUN}/2024 - Live"), "1-01. L.opus", |t| {
                fine(t);
                t.title = text("L");
                t.artist = text("КОНЕЦ СОЛНЕЧНЫХ ДНЕЙ");
                t.album = text("Live");
                t.album_artist = text("КОНЕЦ СОЛНЕЧНЫХ ДНЕЙ");
                t.track_number = Some(1);
            }),
        ]
    }

    #[test]
    fn an_artist_without_an_id_joins_the_only_artist_of_that_name_in_the_library() {
        let library = build(split_artist());
        assert_eq!(artist_names(&library), [SUN], "one artist, not two");
        let artist = &library.artists[0];
        assert_eq!(artist.key, ArtistKey::from_mbid(id(ARTIST_A)));
        assert_eq!(artist.albums.len(), 4);
        assert!(artist.other_names.is_empty(), "the name shown and the spellings come from tagged credits");
        assert_eq!(artist.track_count, 4);
        let (position, live) = library.albums.iter().enumerate().find(|(_, a)| a.title == "Live").expect("Live");
        assert_eq!(live.artists, [ArtistId(0)]);
        assert_eq!(live.artist, "КОНЕЦ СОЛНЕЧНЫХ ДНЕЙ", "the album keeps its own display string");
        assert_eq!(library.album_tracks(AlbumId(index_u32(position)))[0].artists, [ArtistId(0)]);
        // The album's own keys are made of names, as before.
        assert_eq!(live.key, AlbumKey::from_names("КОНЕЦ СОЛНЕЧНЫХ ДНЕЙ", "Live"));
        assert_eq!(
            notes_of(&library, "Live"),
            [TagNote::ArtistMergedByName { name: "КОНЕЦ СОЛНЕЧНЫХ ДНЕЙ".into() }, TagNote::NoAlbumMbid]
        );
        assert!(notes_of(&library, "Первый").is_empty());

        // Alone, the album is an artist of its own.
        let alone = build(split_artist().split_off(3));
        assert_eq!(alone.artists[0].key, ArtistKey::from_name(SUN));
        assert_eq!(alone.albums[0].key, live.key);
        assert_eq!(alone.tracks[0].key, library.album_tracks(AlbumId(index_u32(position)))[0].key);
        assert_eq!(
            alone.album_notes(AlbumId(0)),
            [TagNote::NoArtistMbid { names: vec!["КОНЕЦ СОЛНЕЧНЫХ ДНЕЙ".into()] }, TagNote::NoAlbumMbid]
        );
    }

    #[test]
    fn the_artist_with_the_id_keeps_its_sort_name() {
        // The album without IDs sorts first and has a sort name of its own.
        let mut records = split_artist();
        for record in &mut records {
            if let Ok(tags) = &mut record.content {
                tags.album_artist_sort =
                    text(if tags.album_mbid.is_some() { "Konets solnechnykh dney" } else { "wrong" });
            }
        }
        records[3].dir = format!("{SUN}/1999 - Live");
        let library = build(records.clone());
        assert_eq!(library.artists[0].sort_name.as_deref(), Some("Konets solnechnykh dney"));

        // Only when the tagged albums give none does it count.
        for record in &mut records[..3] {
            if let Ok(tags) = &mut record.content {
                tags.album_artist_sort = None;
            }
        }
        assert_eq!(build(records).artists[0].sort_name.as_deref(), Some("wrong"));
    }

    #[test]
    fn the_merge_does_not_depend_on_the_order_of_files() {
        let records = split_artist();
        let expected = build(records.clone());
        for turn in 1..records.len() {
            let mut turned = records.clone();
            turned.rotate_left(turn);
            assert_eq!(build(turned.clone()), expected);
            turned.reverse();
            assert_eq!(build(turned), expected);
        }
    }

    #[test]
    fn guests_without_ids_join_the_same_way() {
        let library = build(vec![
            record("x/2001 - One", "1-01. A.opus", |t| {
                tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A");
                t.artist = text("Dusk feat. Mara Vale, Jr.");
                t.artists = vec!["Dusk".to_string(), "Mara Vale, Jr.".to_string()];
                t.artist_mbids = vec![id(ARTIST_A), id(ARTIST_B)];
            }),
            record("y/2002 - Bootleg", "1-01. B.opus", |t| {
                t.title = text("B");
                t.album = text("Bootleg");
                t.album_artist = text("Dusk");
                t.artist = text("Dusk feat. Mara Vale, Jr.");
                t.artists = vec!["Dusk".to_string(), "Mara Vale, Jr.".to_string()];
                t.track_number = Some(1);
            }),
        ]);
        assert_eq!(artist_names(&library), ["Dusk", "Mara Vale, Jr."], "a comma inside a name splits nothing");
        let guest = &library.artists[1];
        assert_eq!(guest.key, ArtistKey::from_mbid(id(ARTIST_B)));
        assert_eq!(guest.appears_on, [AlbumId(0), AlbumId(1)]);
        assert_eq!(library.tracks[1].artists, [ArtistId(0), ArtistId(1)]);
        let merged: Vec<&TagNote> = notes_of(&library, "Bootleg")
            .iter()
            .filter(|note| matches!(note, TagNote::ArtistMergedByName { .. }))
            .collect();
        assert_eq!(
            merged,
            [
                &TagNote::ArtistMergedByName { name: "Dusk".into() },
                &TagNote::ArtistMergedByName { name: "Mara Vale, Jr.".into() }
            ]
        );
    }

    #[test]
    fn a_merge_that_comes_or_goes_is_a_change() {
        let records = split_artist();
        let alone = build(records[3..].to_vec());
        let together = build(records.clone());
        let live = index_u32(together.albums.iter().position(|album| album.title == "Live").expect("Live"));
        let live_track = together.albums[live as usize].first_track;
        let changes = crate::diff::diff(&alone, &together);
        assert_eq!(changes.tracks_changed, [(TrackId(0), TrackId(live_track))], "the track's artist is another one");
        assert_eq!(changes.albums_changed, [(AlbumId(0), AlbumId(live))]);

        // A homonym with another ID turns up: the merge is undone.
        let mut with_homonym = records;
        with_homonym.push(record("Other/2000 - Homonym", "1-01. H.opus", |t| {
            tagged(t, SUN, ARTIST_B, "Homonym", RELEASE_2, 1, "H");
        }));
        let ambiguous = build(with_homonym);
        assert_eq!(
            notes_of(&ambiguous, "Live")[0],
            TagNote::AmbiguousArtistName { name: "КОНЕЦ СОЛНЕЧНЫХ ДНЕЙ".into() }
        );
        let changes = crate::diff::diff(&alone, &ambiguous);
        assert!(changes.tracks_changed.is_empty(), "the key is the name again, as when alone");
        assert_eq!(changes.albums_changed.len(), 1, "but the album's notes changed");
    }

    #[test]
    fn a_guest_on_one_track_does_not_change_the_keys() {
        let dir = "x/2001 - One";
        let track = |number: u16, artist: &'static str| {
            record(dir, &format!("1-0{number}. T{number}.opus"), move |t| {
                t.title = text(&format!("T{number}"));
                t.artist = text(artist);
                t.album = text("One");
                t.track_number = Some(number);
            })
        };
        let before = build(vec![track(1, "Dusk"), track(2, "Dusk"), track(3, "Dusk")]);
        let after = build(vec![track(1, "Dusk"), track(2, "Dusk"), track(3, "Dusk"), track(4, "Dusk feat. Mara Vale")]);
        assert_eq!(before.albums[0].artist, "Dusk");
        assert_eq!(after.albums[0].artist, "Various Artists", "the artist shown does follow the guest");
        assert_eq!(before.albums[0].key, after.albums[0].key);
        assert_eq!(before.albums[0].key, AlbumKey::from_names("Dusk", "One"));
        let keys = |library: &Library| library.tracks.iter().take(3).map(|track| track.key).collect::<Vec<_>>();
        assert_eq!(keys(&before), keys(&after));

        // Without a majority the keys say "Various Artists", as before.
        let mix = build(vec![track(1, "Dusk"), track(2, "Mara Vale")]);
        assert_eq!(mix.albums[0].key, AlbumKey::from_names("Various Artists", "One"));
    }

    #[test]
    fn a_cover_file_hides_what_an_older_reading_said_about_pictures() {
        let dir = "x/2001 - One";
        let records = vec![
            record(dir, "1-01. A.opus", |t| t.picture = EmbeddedPicture::Present),
            record(dir, "1-02. B.opus", |t| t.picture = EmbeddedPicture::Absent),
            record(dir, "1-03. C.opus", |t| t.picture = EmbeddedPicture::Unknown),
        ];
        let mut covers = HashMap::new();
        let stamp = FileStamp { size: 4_000, mtime_ns: 77, changed_ns: 78 };
        covers.insert((0, dir.to_string()), Sidecar { file_name: "cover.jpg".to_string(), stamp });
        let library = assemble(vec![PathBuf::from("/music")], records.clone(), &covers, &HashMap::new());
        assert!(library.tracks.iter().all(|track| track.picture == EmbeddedPicture::Unknown));
        let without = build(records);
        let pictures: Vec<EmbeddedPicture> = without.tracks.iter().map(|track| track.picture).collect();
        assert_eq!(pictures, [EmbeddedPicture::Present, EmbeddedPicture::Absent, EmbeddedPicture::Unknown]);
    }

    #[test]
    fn a_name_shared_by_two_ids_is_not_guessed() {
        let library = build(vec![
            record("x/2001 - One", "1-01. A.opus", |t| tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A")),
            record("y/2001 - Two", "1-01. B.opus", |t| tagged(t, "Dusk", ARTIST_B, "Two", RELEASE_2, 1, "B")),
            record("z/2002 - Loose", "1-01. C.opus", |t| {
                t.artist = text("Dusk");
                t.album = text("Loose");
            }),
        ]);
        assert_eq!(artist_names(&library), ["Dusk", "Dusk", "Dusk"]);
        let without_id: Vec<&Artist> = library.artists.iter().filter(|artist| artist.mbid.is_none()).collect();
        assert_eq!(without_id.len(), 1);
        assert_eq!(without_id[0].key, ArtistKey::from_name("dusk"));
        assert_eq!(without_id[0].albums.len(), 1);
        assert_eq!(notes_of(&library, "Loose")[0], TagNote::AmbiguousArtistName { name: "Dusk".into() });
    }

    #[test]
    fn a_well_tagged_album_has_no_notes() {
        let library = build(vec![
            record("x/2001 - One", "1-01. A.opus", |t| {
                tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A");
                fine(t);
            }),
            record("x/2001 - One", "1-02. B.opus", |t| {
                tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 2, "B");
                fine(t);
                // R128 or ReplayGain, track or album gain: any of them will do.
                t.loudness = Loudness { replaygain_album_gain_db: Some(-7.0), ..Loudness::default() };
            }),
        ]);
        assert!(library.tag_notes.is_empty(), "{:?}", library.tag_notes);
        assert_eq!(library.albums_with_notes().count(), 0);
    }

    #[test]
    fn each_kind_of_note() {
        let dir = "x/1997 - One";
        let track = |number: u16, edit: fn(&mut FileTags)| {
            record(dir, &format!("1-0{number}. T.opus"), move |t| {
                tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, number, "T");
                fine(t);
                edit(t);
            })
        };
        let notes = |records: Vec<FileRecord>| build(records).album_notes(AlbumId(0)).to_vec();

        assert_eq!(notes(vec![track(1, |t| t.album_mbid = None)]), [TagNote::NoAlbumMbid]);
        assert_eq!(notes(vec![track(1, |t| t.date = None)]), [TagNote::MissingYear { folder_year: Some(1997) }]);
        let mut no_year = track(1, |t| t.date = None);
        no_year.dir = "x/One".to_string();
        assert_eq!(notes(vec![no_year]), [TagNote::MissingYear { folder_year: None }]);
        // An original year alone is enough.
        assert!(
            notes(vec![track(1, |t| {
                t.date = None;
                t.original_date = PartialDate::parse("1996");
            })])
            .is_empty()
        );

        assert_eq!(notes(vec![track(1, |t| t.picture = EmbeddedPicture::Absent)]), [TagNote::MissingCover]);
        // A cover file is a cover, whatever the tracks hold.
        let records = vec![track(1, |t| t.picture = EmbeddedPicture::Unknown)];
        let stamp = FileStamp { size: 1, mtime_ns: 1, changed_ns: 1 };
        let covers = HashMap::from([((0, dir.to_string()), Sidecar { file_name: "cover.jpg".into(), stamp })]);
        assert!(assemble(vec![PathBuf::from("/music")], records, &covers, &HashMap::new()).tag_notes.is_empty());

        let no_gain = |t: &mut FileTags| t.loudness = Loudness { opus_header_gain_q8: Some(0), ..Loudness::default() };
        assert_eq!(
            notes(vec![track(1, |_| {}), track(2, no_gain), track(3, no_gain)]),
            [TagNote::MissingLoudness { tracks: 2, total: 3 }],
            "the Opus header gain is no loudness tag"
        );

        assert_eq!(
            notes(vec![track(1, |_| {}), track(2, |t| t.album_artist = text("Dusk & Friends"))]),
            [TagNote::MixedAlbumArtists {
                artists: vec!["Dusk".into(), "Dusk & Friends".into()],
                untagged: 0,
                total: 2
            }]
        );

        assert_eq!(
            notes(vec![track(1, |_| {}), track(3, |_| {}), track(4, |t| t.track_number = Some(3))]),
            [TagNote::InconsistentTrackNumbers {
                duplicates: vec![TrackPosition { disc: 1, number: 3 }],
                missing: vec![TrackPosition { disc: 1, number: 2 }],
                missing_discs: Vec::new(),
                unnumbered: 0,
                total: 3,
            }]
        );
        assert_eq!(
            notes(vec![track(1, |t| t.disc_total = Some(2))]),
            [TagNote::InconsistentTrackNumbers {
                duplicates: Vec::new(),
                missing: Vec::new(),
                missing_discs: vec![2],
                unnumbered: 0,
                total: 1,
            }]
        );
        // The file name numbers the track, but the tags do not.
        assert_eq!(
            notes(vec![track(1, |t| t.track_number = None)]),
            [TagNote::InconsistentTrackNumbers {
                duplicates: Vec::new(),
                missing: Vec::new(),
                missing_discs: Vec::new(),
                unnumbered: 1,
                total: 1,
            }]
        );

        assert_eq!(
            notes(vec![track(1, |t| {
                t.artists = vec!["Zed Guest".to_string(), "Nobody Known".to_string()];
                t.artist_mbids.clear();
                t.album_artist_mbids.clear();
                t.artist = text("Nobody Known feat. Zed Guest");
                t.album_artist = text("Nobody Known");
            })]),
            [TagNote::NoArtistMbid { names: vec!["Nobody Known".into(), "Zed Guest".into()] }],
            "one note for all of them"
        );
    }

    #[test]
    fn loose_tracks_get_only_artist_and_loudness_notes() {
        let library = build(vec![record("Nobody Known", "Single.opus", |t| {
            t.title = text("Single");
            t.artist = text("Nobody Known");
        })]);
        assert_eq!(library.albums[0].kind, AlbumKind::NonAlbumTracks);
        assert_eq!(
            library.album_notes(AlbumId(0)),
            [
                TagNote::NoArtistMbid { names: vec!["Nobody Known".into()] },
                TagNote::MissingLoudness { tracks: 1, total: 1 }
            ]
        );
    }

    #[test]
    fn names_with_unpaired_ids_are_not_said_to_lack_them() {
        // Two artists, one ID: the names stand alone, but the tags do carry an ID.
        let library = build(vec![record("x/2001 - One", "1-01. A.opus", |t| {
            tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A");
            fine(t);
            t.artists = vec!["Dusk".to_string(), "Nobody Known".to_string()];
            t.artist_mbids = vec![id(ARTIST_B)];
        })]);
        assert_eq!(library.album_notes(AlbumId(0)), [TagNote::ArtistMergedByName { name: "Dusk".into() }]);
    }

    #[test]
    fn a_made_up_various_artists_gets_no_note() {
        let dir = "x/2001 - Mix";
        let library = build(vec![
            record(dir, "1-01. A.opus", |t| {
                fine(t);
                tagged(t, "Dusk", ARTIST_A, "Mix", RELEASE_1, 1, "A");
                t.album_artist = None;
                t.album_artist_mbids.clear();
            }),
            record(dir, "1-02. B.opus", |t| {
                fine(t);
                tagged(t, "Mara Vale", ARTIST_B, "Mix", RELEASE_1, 2, "B");
                t.album_artist = None;
                t.album_artist_mbids.clear();
            }),
        ]);
        assert_eq!(library.albums[0].artist, "Various Artists");
        assert!(library.tag_notes.is_empty(), "{:?}", library.tag_notes);
    }

    #[test]
    fn individual_artists_come_from_artists_and_their_ids() {
        let library = build(vec![record("x/2001 - One", "1-01. A.opus", |t| {
            tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A");
            t.artist = text("Dusk feat. Mara Vale");
            t.artists = vec!["Dusk".to_string(), "Mara Vale".to_string()];
            t.artist_mbids = vec![id(ARTIST_A), id(ARTIST_B)];
            t.artist_sort = text("ignored for two artists");
        })]);
        assert_eq!(artist_names(&library), ["Dusk", "Mara Vale"]);
        let track = &library.tracks[0];
        assert_eq!(track.artist, "Dusk feat. Mara Vale");
        assert_eq!(track.artists, [ArtistId(0), ArtistId(1)]);
        let guest = &library.artists[1];
        assert_eq!((guest.track_count, guest.albums.len()), (1, 0));
        assert_eq!(guest.appears_on, [AlbumId(0)]);
        assert_eq!(guest.sort_name, None);
    }

    #[test]
    fn mismatched_artist_lists_fall_back_to_names() {
        let library = build(vec![record("x/2001 - One", "1-01. A.opus", |t| {
            tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A");
            t.artists = vec!["Dusk".to_string(), "Nobody Known".to_string()];
            t.artist_mbids = vec![id(ARTIST_B)];
        })]);
        // "Dusk" is known by ID through the album artist; the other credit is a name.
        assert_eq!(artist_names(&library), ["Dusk", "Nobody Known"]);
        assert_eq!(library.artists[0].mbid, Some(id(ARTIST_A)));
        assert_eq!(library.artists[1].mbid, None);
    }

    #[test]
    fn several_album_artist_ids_resolve_through_the_credits_of_their_folder() {
        let dir = "x/2001 - Together";
        let collaboration = |artist: &'static str, artist_id: &'static str, number: u16| {
            move |t: &mut FileTags| {
                tagged(t, artist, artist_id, "Together", RELEASE_1, number, "T");
                t.album_artist = text("Dusk & Mara Vale");
                t.album_artist_mbids = vec![id(ARTIST_A), id(ARTIST_B)];
            }
        };
        let library = build(vec![
            record(dir, "1-01. A.opus", collaboration("Dusk", ARTIST_A, 1)),
            record(dir, "1-02. B.opus", collaboration("Mara Vale", ARTIST_B, 2)),
        ]);
        assert_eq!(artist_names(&library), ["Dusk", "Mara Vale"]);
        let together = &library.albums[0];
        assert_eq!(together.artist, "Dusk & Mara Vale");
        assert_eq!(together.artists, [ArtistId(0), ArtistId(1)]);
        assert_eq!(together.artist_mbids, [id(ARTIST_A), id(ARTIST_B)]);

        // The folder names only one of the two IDs: the joined string is credited, even
        // when another folder names the second one.
        let library = build(vec![
            record(dir, "1-01. A.opus", collaboration("Dusk", ARTIST_A, 1)),
            record("y/2002 - Alone", "1-01. B.opus", |t| tagged(t, "Mara Vale", ARTIST_B, "Alone", RELEASE_2, 1, "B")),
        ]);
        let together = &library.albums[0];
        let credited: Vec<&str> =
            together.artists.iter().map(|artist| library.artists[artist.index()].name.as_str()).collect();
        assert_eq!(credited, ["Dusk & Mara Vale"]);
        assert_eq!(library.artists[together.artists[0].index()].mbid, None);

        // Nobody names the two IDs: the joined string is all there is.
        let library = build(vec![record(dir, "1-01. A.opus", |t| {
            t.title = text("A");
            t.album = text("Together");
            t.album_artist = text("Dusk & Mara Vale");
            t.album_artist_mbids = vec![id(ARTIST_A), id(ARTIST_B)];
        })]);
        assert_eq!(artist_names(&library), ["Dusk & Mara Vale"]);
        assert_eq!(library.artists[0].mbid, None);
    }

    #[test]
    fn sort_names_reach_single_artists() {
        let library = build(vec![record("x/2001 - One", "1-01. A.opus", |t| {
            tagged(t, "The Dusk", ARTIST_A, "One", RELEASE_1, 1, "A");
            t.album_artist_sort = text("Dusk, The");
        })]);
        assert_eq!(library.artists[0].sort_name.as_deref(), Some("Dusk, The"));
        assert_eq!(library.albums[0].artist_sort.as_deref(), Some("Dusk, The"));
    }

    #[test]
    fn artists_and_genres_are_sorted() {
        let library = build(vec![
            record("x/2001 - One", "1-01. A.opus", |t| {
                tagged(t, "zebra", ARTIST_A, "One", RELEASE_1, 1, "A");
                t.genres = vec!["Slowcore".to_string(), "dream pop".to_string()];
            }),
            record("y/2002 - Two", "1-01. B.opus", |t| {
                tagged(t, "The Alpha", ARTIST_B, "Two", RELEASE_2, 1, "B");
                t.album_artist_sort = text("Alpha, The");
                t.genres = vec!["Ambient".to_string(), "Slowcore".to_string()];
            }),
        ]);
        assert_eq!(artist_names(&library), ["The Alpha", "zebra"]);
        assert_eq!(library.genres, ["Ambient", "dream pop", "Slowcore"]);
        let genre_names = |ids: &[GenreId]| ids.iter().filter_map(|g| library.genre(*g)).collect::<Vec<_>>();
        assert_eq!(genre_names(&library.tracks[0].genres), ["Slowcore", "dream pop"]);
        assert_eq!(genre_names(&library.albums[1].genres), ["Ambient", "Slowcore"]);
        // Albums stay in folder order and point at the renumbered artists.
        assert_eq!(library.albums[0].artists, [ArtistId(1)]);
        assert_eq!(library.albums[1].artists, [ArtistId(0)]);
    }

    #[test]
    fn a_folder_with_two_releases_is_two_albums() {
        let dir = "x/2001 - Both";
        let library = build(vec![
            record(dir, "1-01. A.opus", |t| tagged(t, "Dusk", ARTIST_A, "First", RELEASE_1, 1, "A")),
            record(dir, "1-02. B.opus", |t| tagged(t, "Dusk", ARTIST_A, "First", RELEASE_1, 2, "B")),
            record(dir, "1-03. C.opus", |t| tagged(t, "Dusk", ARTIST_A, "Second", RELEASE_2, 1, "C")),
            // No release ID: with two releases around, nobody can say where it belongs.
            record(dir, "stray.opus", |t| t.title = text("Stray")),
        ]);
        let albums: Vec<(&str, u32)> = library.albums.iter().map(|a| (a.title.as_str(), a.track_count)).collect();
        assert_eq!(albums, [("First", 2), ("Second", 1), ("Both", 1)]);
        assert_eq!(library.albums[0].mbid, Some(id(RELEASE_1)));
        assert_eq!(library.albums[0].key, AlbumKey::from_mbid(id(RELEASE_1)));
        assert_eq!(library.albums[2].mbid, None);
        assert!(library.albums.iter().all(|album| album.dir == dir && album.kind == AlbumKind::Album));
        let keys: std::collections::HashSet<AlbumKey> = library.albums.iter().map(|album| album.key).collect();
        assert_eq!(keys.len(), 3, "albums of one folder have distinct keys");
    }

    #[test]
    fn untagged_tracks_join_the_only_release_of_their_folder() {
        let dir = "x/2001 - One";
        let library = build(vec![
            record(dir, "1-01. A.opus", |t| tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A")),
            record(dir, "1-02. B.opus", |t| t.title = text("B")),
            record(dir, "1-03. C.opus", |t| {
                t.title = text("C");
                t.album = text("ONE");
            }),
            record(dir, "1-04. D.opus", |t| {
                t.title = text("D");
                t.album = text("Something Else");
            }),
        ]);
        let albums: Vec<(&str, u32)> = library.albums.iter().map(|a| (a.title.as_str(), a.track_count)).collect();
        assert_eq!(albums, [("One", 3), ("Something Else", 1)]);
        assert_eq!(titles(&library), ["A", "B", "C", "D"]);
    }

    #[test]
    fn loose_tracks_become_non_album_tracks_of_their_artist() {
        let loose = |artist: &'static str, artist_id: &'static str, title: &'static str| {
            move |t: &mut FileTags| {
                t.title = text(title);
                t.artist = text(artist);
                t.artist_mbids = vec![id(artist_id)];
            }
        };
        let library = build(vec![
            record("dusk", "Single.opus", loose("Dusk", ARTIST_A, "Single")),
            record("dusk", "Other Single.opus", loose("DUSK", ARTIST_A, "Other Single")),
            record("dusk", "Third Single.opus", loose("Dusk", ARTIST_A, "Third Single")),
            record("dusk", "Guest.opus", loose("Mara Vale", ARTIST_B, "Guest")),
            // A loose file that names its album is an album.
            record("dusk", "From An Album.opus", |t| tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 4, "From An Album")),
            record("dusk", "Tagged Loosely.opus", |t| {
                t.title = text("Tagged Loosely");
                t.artist = text("Dusk");
                t.album = text("Rarities");
            }),
            record("", "At The Root.opus", loose("Dusk", ARTIST_A, "At The Root")),
        ]);
        let albums: Vec<(&str, AlbumKind, &str, u32)> =
            library.albums.iter().map(|a| (a.dir.as_str(), a.kind, a.title.as_str(), a.track_count)).collect();
        assert_eq!(
            albums,
            [
                ("", AlbumKind::NonAlbumTracks, "", 1),
                ("dusk", AlbumKind::Album, "One", 1),
                ("dusk", AlbumKind::NonAlbumTracks, "", 1),
                ("dusk", AlbumKind::NonAlbumTracks, "", 3),
                ("dusk", AlbumKind::Album, "Rarities", 1),
            ]
        );
        let dusk = ArtistKey::from_mbid(id(ARTIST_A));
        assert_eq!(library.albums[3].key, AlbumKey::non_album(dusk));
        assert_eq!(library.albums[0].key, AlbumKey::non_album(dusk), "the same artist's loose tracks share a key");
        assert_eq!(library.albums[3].artist, "Dusk");
        assert_eq!(library.albums[3].year, None, "an artist folder has no year");
        assert_eq!(library.albums[2].artist, "Mara Vale");
        assert_ne!(library.albums[2].key, library.albums[3].key);
    }

    #[test]
    fn numbers_come_from_tags_then_from_the_file_name() {
        let dir = "x/2001 - One";
        let library = build(vec![
            record(dir, "2-01. From The Name.opus", |_| {}),
            record(dir, "9-09. Tags Win.opus", |t| {
                t.disc_number = Some(1);
                t.track_number = Some(2);
                t.disc_total = Some(3);
            }),
            record(dir, "05. No Disc.opus", |_| {}),
            record(dir, "No Numbers.opus", |_| {}),
            record(dir, "1-01. Disc Zero.opus", |t| t.disc_number = Some(0)),
        ]);
        let order: Vec<(&str, u16, Option<u16>)> =
            library.tracks.iter().map(|t| (t.title.as_str(), t.disc, t.number)).collect();
        assert_eq!(
            order,
            [
                ("Disc Zero", 1, Some(1)),
                ("Tags Win", 1, Some(2)),
                ("No Disc", 1, Some(5)),
                ("No Numbers", 1, None),
                ("From The Name", 2, Some(1)),
            ]
        );
        assert_eq!(library.albums[0].disc_count, 3, "the declared total counts");
        assert_eq!(library.albums[0].track_ids().collect::<Vec<_>>().len(), 5);
    }

    #[test]
    fn album_fields_come_from_the_majority_of_tracks() {
        let dir = "x/1997 - One";
        let with = |number: u16, date: &'static str, original: Option<&'static str>| {
            move |t: &mut FileTags| {
                tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, number, "T");
                t.date = PartialDate::parse(date);
                t.original_date = original.and_then(PartialDate::parse);
                t.duration_ms = 100_000;
                t.genres = vec![format!("Genre {}", number % 2)];
                t.loudness = Loudness {
                    r128_album_gain_q8: Some(-900),
                    replaygain_album_gain_db: (number == 2).then_some(-7.5),
                    replaygain_album_peak: (number == 2).then_some(0.9),
                    ..Loudness::default()
                };
                t.release_group_mbid = Some(id(RELEASE_2));
            }
        };
        let mut records = vec![
            record(dir, "1-01. A.opus", with(1, "2015-06-01", None)),
            record(dir, "1-02. B.opus", with(2, "2015-06-01", None)),
            record(dir, "1-03. C.opus", with(3, "2016", None)),
        ];
        records[2].stamp.mtime_ns = 9_000;
        let library = build(records.clone());
        let album = &library.albums[0];
        assert_eq!(album.date, PartialDate::parse("2015-06-01"));
        assert_eq!(album.original_date, None);
        assert_eq!(album.year, Some(1997), "the folder's year is the original year when no tag gives one");
        assert_eq!(album.duration_ms, 300_000);
        assert_eq!(album.genres.len(), 2);
        assert_eq!(album.loudness.r128_gain_q8, Some(-900));
        assert_eq!(album.loudness.replaygain_gain_db, Some(-7.5));
        assert_eq!(album.loudness.replaygain_peak, Some(0.9));
        assert_eq!(album.release_group_mbid, Some(id(RELEASE_2)));
        assert_eq!(album.modified_ns, 9_000);
        assert_eq!((album.first_track, album.track_count), (0, 3));
        assert_eq!(library.album_tracks(AlbumId(0)).len(), 3);
        assert_eq!(library.album_dir(AlbumId(0)), Some(PathBuf::from("/music/x/1997 - One")));
        assert_eq!(
            library.track_path(crate::model::TrackId(1)),
            Some(PathBuf::from("/music/x/1997 - One/1-02. B.opus"))
        );

        // An original date beats the folder; without either, the release date is used.
        records[0] = record(dir, "1-01. A.opus", with(1, "2015-06-01", Some("1996-11")));
        assert_eq!(build(records.clone()).albums[0].year, Some(1996));
        for record in &mut records {
            record.dir = "x/One".to_string();
            if let Ok(tags) = &mut record.content {
                tags.original_date = None;
            }
        }
        assert_eq!(build(records).albums[0].year, Some(2015));
    }

    #[test]
    fn a_compilation_without_album_artist_is_various_artists() {
        let dir = "x/2001 - Mix";
        let library = build(vec![
            record(dir, "1-01. A.opus", |t| {
                t.artist = text("Dusk");
                t.album = text("Mix");
            }),
            record(dir, "1-02. B.opus", |t| {
                t.artist = text("Mara Vale");
                t.album = text("Mix");
            }),
        ]);
        assert_eq!(library.albums[0].artist, "Various Artists");
        assert_eq!(artist_names(&library), ["Dusk", "Mara Vale", "Various Artists"]);
        assert_eq!(library.artists[2].albums, [AlbumId(0)]);
        assert_eq!(library.artists[0].appears_on, [AlbumId(0)]);

        // All tracks by one artist: that artist is the album artist.
        let library = build(vec![record(dir, "1-01. A.opus", |t| {
            t.artist = text("Dusk");
            t.album = text("Mix");
        })]);
        assert_eq!(library.albums[0].artist, "Dusk");
        assert_eq!(artist_names(&library), ["Dusk"]);
    }

    #[test]
    fn keys_survive_moving_and_re_encoding() {
        let flac = |t: &mut FileTags| {
            tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A");
            t.release_track_mbid = Some(id(ARTIST_C));
            t.audio = audio(Codec::Flac);
        };
        let opus = |t: &mut FileTags| {
            tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A");
            t.release_track_mbid = Some(id(ARTIST_C));
        };
        let library = build(vec![
            record("flac/Dusk/2001 - One", "1-01. A.flac", flac),
            record("elsewhere/renamed folder", "a.opus", opus),
        ]);
        assert_eq!(library.tracks[0].key, library.tracks[1].key);
        assert_eq!(library.tracks[0].key, TrackKey::from_mbid(id(ARTIST_C)));
        assert_eq!(library.albums[0].key, library.albums[1].key);
        assert_eq!(library.track_by_key(library.tracks[0].key), Some(crate::model::TrackId(0)), "the first one wins");

        // Without a release-track ID: release and recording.
        let no_track_id = |t: &mut FileTags| {
            tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 3, "A");
            t.recording_mbid = Some(id(ARTIST_B));
        };
        let library = build(vec![record("x/2001 - One", "1-03. A.opus", no_track_id)]);
        assert_eq!(library.tracks[0].key, TrackKey::from_release(id(RELEASE_1), id(ARTIST_B), 1, Some(3)));

        // Without any ID: names, the same whatever the folder, file name and letter case.
        let untagged = |album_artist: &'static str, title: &'static str| {
            move |t: &mut FileTags| {
                t.title = text(title);
                t.artist = text("Someone Else");
                t.album = text("One");
                t.album_artist = text(album_artist);
                t.track_number = Some(2);
            }
        };
        let library = build(vec![
            record("a/2001 - One", "1-02. Song.flac", untagged("Dusk", "Song")),
            record("b/whatever", "02 song.opus", untagged("DUSK", "song ")),
        ]);
        let expected = TrackKey::from_names("Dusk", "One", 1, Some(2), "Song");
        assert_eq!(library.tracks[0].key, expected);
        assert_eq!(library.tracks[1].key, expected);
        assert_eq!(library.albums[0].key, AlbumKey::from_names("dusk", "one"));
        assert_eq!(library.albums[0].key, library.albums[1].key);
    }

    #[test]
    fn covers_prefer_the_file_and_fall_back_to_embedded_pictures() {
        let records = || {
            vec![
                record("x/2001 - One", "1-01. A.opus", |t| tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A")),
                record("x/2001 - One", "1-02. B.opus", |t| {
                    tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 2, "B");
                    t.picture = EmbeddedPicture::Present;
                }),
                record("x/2002 - Bare", "1-01. C.opus", |t| tagged(t, "Dusk", ARTIST_A, "Bare", RELEASE_2, 1, "C")),
            ]
        };
        let roots = vec![PathBuf::from("/music")];
        let library = assemble(roots.clone(), records(), &HashMap::new(), &HashMap::new());
        let embedded = library.albums[0].cover.as_ref().expect("the embedded picture is the cover");
        assert!(embedded.embedded);
        assert_eq!(embedded.file_name, "1-02. B.opus");
        assert_eq!(library.cover_path(AlbumId(0)), Some(PathBuf::from("/music/x/2001 - One/1-02. B.opus")));
        assert_eq!(library.albums[1].cover, None);

        let stamp = FileStamp { size: 4_000, mtime_ns: 77, changed_ns: 78 };
        let mut covers = HashMap::new();
        covers.insert((0, "x/2001 - One".to_string()), Sidecar { file_name: "cover.jpg".to_string(), stamp });
        // Joined as the library joins it: Windows puts its own separator between the parts.
        let cover = std::path::Path::new("/music").join("x/2001 - One").join("cover.jpg");
        let key = cover_key(&cover, stamp, false);
        let mut colours = HashMap::new();
        colours.insert(key, Rgb { r: 1, g: 2, b: 3 });
        let library = assemble(roots, records(), &covers, &colours);
        let file = library.albums[0].cover.as_ref().expect("the file is the cover");
        assert_eq!((file.embedded, file.file_name.as_str(), file.key), (false, "cover.jpg", key));
        assert_eq!(file.colour, Some(Rgb { r: 1, g: 2, b: 3 }));
        assert_ne!(key, embedded.key);
        assert_ne!(key, cover_key(&cover, FileStamp { size: 4_001, ..stamp }, false));
    }

    #[test]
    fn unreadable_files_are_listed_not_modelled() {
        let mut broken = record("x/2001 - One", "1-02. Broken.opus", |_| {});
        broken.content = Err("not a readable Opus file".to_string());
        let library = build(vec![
            record("x/2001 - One", "1-01. A.opus", |t| tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A")),
            broken,
        ]);
        assert_eq!(library.tracks.len(), 1);
        assert_eq!(library.unreadable.len(), 1);
        let unreadable = &library.unreadable[0];
        assert_eq!((unreadable.dir.as_str(), unreadable.file_name.as_str()), ("x/2001 - One", "1-02. Broken.opus"));
        assert_eq!(unreadable.reason, "not a readable Opus file");
    }

    #[test]
    fn decomposed_names_are_composed_for_display() {
        // The folder and the file are named in decomposed form, as some file systems do.
        let library = build(vec![record("x/2001 - Cafe\u{301}", "1-01. Re\u{301}sume\u{301}.opus", |_| {})]);
        assert_eq!(library.albums[0].title, "Caf\u{e9}");
        assert_eq!(library.tracks[0].title, "R\u{e9}sum\u{e9}");
        assert_eq!(library.albums[0].dir, "x/2001 - Cafe\u{301}", "paths stay exactly as the file system gives them");
    }

    #[test]
    fn building_is_deterministic_and_independent_of_input_order() {
        let records = vec![
            record("x/2001 - One", "1-01. A.opus", |t| tagged(t, "Dusk", ARTIST_A, "One", RELEASE_1, 1, "A")),
            record("x/2001 - One", "1-02. B.opus", |t| tagged(t, "DUSK", ARTIST_A, "One", RELEASE_1, 2, "B")),
            record("y/2002 - Two", "1-01. C.opus", |t| tagged(t, "Mara Vale", ARTIST_B, "Two", RELEASE_2, 1, "C")),
            record("y", "Loose.opus", |t| t.artist = text("Mara Vale")),
        ];
        let mut reversed = records.clone();
        reversed.reverse();
        assert_eq!(build(records), build(reversed));
    }

    #[test]
    fn most_common_prefers_the_first_on_a_tie() {
        assert_eq!(most_common(["b", "a", "a", "b"].into_iter()), Some("b"));
        assert_eq!(most_common(["b", "a", "a"].into_iter()), Some("a"));
        assert_eq!(most_common(std::iter::empty::<u8>()), None);
    }
}
