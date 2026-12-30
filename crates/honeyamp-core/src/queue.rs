//! The play queue: what plays now and what plays next.
//!
//! The queue is a list of tracks, most often whole albums. The list order is what the
//! queue panel shows. The play order is the same list unless shuffle is on, in which case
//! it is a permutation of it: the tracks already played keep their places, the ones to
//! come are shuffled.
//!
//! The queue knows nothing about audio. The player asks it what to play ([`Queue::next`],
//! [`Queue::previous`], [`Queue::jump_to`]) and hands the answer to the audio engine; it
//! reports that the queue has ended with the [`QueueEnd`] action the config asks for, and
//! the caller supplies the album to continue with when there is one.
//!
//! Positions come in two kinds: an *index* is a place in the list order, and every
//! method that takes or returns a track's place uses indices. The play order is internal
//! apart from [`Queue::upcoming`] and the [`QueueSnapshot`] kept for session restore.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::gain::{GainMode, GainSetting, choose_gain_mode};
use crate::net::playback::{QueueCollection, Remote};

/// What to play again at a natural track boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Repeat {
    /// Follow the configured queue end policy.
    #[default]
    Off,
    /// Loop the whole queue in play order.
    All,
    /// Loop the current album or playlist insertion.
    Block,
    /// Loop the current entry.
    One,
}

impl Repeat {
    /// The next mode in the playback controls.
    pub fn cycled(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::Block,
            Self::Block => Self::One,
            Self::One => Self::Off,
        }
    }

    /// The command and session spelling of this mode.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::All => "all",
            Self::Block => "block",
            Self::One => "one",
        }
    }

    /// Reads [`name`](Self::name) back.
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Off, Self::All, Self::Block, Self::One].into_iter().find(|mode| mode.name() == name)
    }
}

/// How the queue is shuffled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Shuffle {
    /// Play in queue order.
    #[default]
    Off,
    /// Play the tracks in random order.
    Tracks,
    /// Play the albums in random order, each album's tracks in order.
    Albums,
}

impl Shuffle {
    /// The mode after this one in the cycle off, tracks, albums.
    pub fn cycled(self) -> Shuffle {
        match self {
            Shuffle::Off => Shuffle::Tracks,
            Shuffle::Tracks => Shuffle::Albums,
            Shuffle::Albums => Shuffle::Off,
        }
    }

    /// The name used in commands and storage: `off`, `tracks`, `albums`.
    pub fn name(self) -> &'static str {
        match self {
            Shuffle::Off => "off",
            Shuffle::Tracks => "tracks",
            Shuffle::Albums => "albums",
        }
    }

    /// Reads [`name`](Shuffle::name) back.
    pub fn from_name(name: &str) -> Option<Shuffle> {
        [Shuffle::Off, Shuffle::Tracks, Shuffle::Albums].into_iter().find(|mode| mode.name() == name)
    }
}

/// A track as the queue holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    /// Provider identity and display metadata for a remote track. Never a URL.
    pub remote: Option<std::sync::Arc<crate::net::playback::Remote>>,
    /// The track's stable key in its text form (`mb:<uuid>` or `h:<hex>`).
    pub key: String,
    /// The stable key of the track's album, in its text form.
    pub album_key: String,
    /// The audio file, empty for a remote track.
    pub path: PathBuf,
}

/// A saved playlist ID and the ID of one occurrence within it.
pub type PlaylistOrigin = (i64, i64);

/// A library selection, keeping whole albums distinct from individually chosen tracks.
pub(crate) enum Selection {
    Album(Vec<Track>),
    Playlist(String, Vec<(Option<PlaylistOrigin>, Track)>),
    Track(Track),
}

/// Where queued tracks go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Right after the current track ("play next").
    Next,
    /// At the end of the queue ("add to queue").
    End,
}

/// What to do when the last track of the queue has finished, from the config file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QueueEndPolicy {
    /// Stop playing.
    #[default]
    Stop,
    /// Continue with the album after the last one, in the current browse view.
    NextAlbum,
    /// Continue with a random album.
    RandomAlbum,
}

impl QueueEndPolicy {
    /// The name used in the config file.
    pub fn name(self) -> &'static str {
        match self {
            QueueEndPolicy::Stop => "stop",
            QueueEndPolicy::NextAlbum => "next-album",
            QueueEndPolicy::RandomAlbum => "random-album",
        }
    }
}

/// What the caller should do now that the queue has run out.
///
/// For the two ways to continue, the caller queues the album it picks with
/// [`Queue::insert_album`] at [`Placement::End`] and calls [`Queue::next`] again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueueEnd {
    /// Stop playing.
    Stop,
    /// Queue the album that follows this one in the current browse view; `None` when the
    /// queue was empty, in which case the view's first album is the natural choice.
    NextAlbumAfter(Option<String>),
    /// Queue a random album; [`Queue::pick_random_album`] helps choosing one.
    RandomAlbum,
}

/// The answer to [`Queue::next`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Advance {
    /// Play the track at this index.
    Play(usize),
    /// Nothing is left to play.
    End(QueueEnd),
}

/// The answer to [`Queue::previous`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Back {
    /// Start the current track again.
    Restart,
    /// Play the track at this index.
    Play(usize),
    /// Nothing was played yet: there is nothing to go back to.
    Nothing,
}

/// Where the queue stands, as a position in the play order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    /// The track at this play position is the current one.
    At(usize),
    /// No track is current; the next one to play is at this play position. `Gap(0)` is a
    /// queue that has not started, `Gap(len)` one that has run out.
    Gap(usize),
}

/// The album a queued track was added with, kept to tell whether the album is still whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlbumGroup {
    /// Tells apart albums queued separately, even the same album queued twice.
    pub id: u64,
    /// The original number of tracks minus any removed after playback.
    pub size: usize,
}

/// A single insertion of a playlist, independent of later edits to the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistGroup {
    /// Unique within the queue, even for repeated copies of one playlist.
    pub id: u64,
    /// The name at enqueue time.
    pub name: Arc<str>,
    /// Source of this row, independent of the queue block.
    pub origin: Option<PlaylistOrigin>,
}

/// A track of a [`QueueSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotEntry {
    /// The track.
    pub track: Track,
    /// The album it was queued with, if it was queued as part of one.
    pub group: Option<AlbumGroup>,
    /// The playlist it was queued with, if any.
    pub playlist: Option<PlaylistGroup>,
}

impl SnapshotEntry {
    pub(crate) fn matches_row(
        &self,
        track: &Track,
        group: Option<AlbumGroup>,
        playlist: Option<&PlaylistGroup>,
    ) -> bool {
        self.group == group
            && self.playlist.as_ref() == playlist
            && self.track.key == track.key
            && self.track.album_key == track.album_key
            && self.track.path.as_os_str() == track.path.as_os_str()
            && match (&self.track.remote, &track.remote) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || session_fields(a) == session_fields(b),
                (None, None) => true,
                _ => false,
            }
    }
}

// Match Remote's serialized fields. Destructure exhaustively so that new fields
// require a decision here, too.
fn session_fields(remote: &Remote) -> impl Eq + '_ {
    let Remote {
        explicit,
        offline_only,
        provider,
        digest,
        session,
        id,
        artist_id,
        album_id,
        album_artist,
        genre,
        bitrate_kbps,
        year,
        disc,
        number,
        title,
        artist,
        album,
        duration_ms,
        radio_cursor,
        sequential,
        buffered,
        extension,
        liked: _,
        actions: _,
        artwork: _,
        queue_context: _,
        queue_origin: _,
        collection,
        station_id: _,
        event_context: _,
    } = remote;
    (
        (provider, digest, session, id, artist_id, album_id, radio_cursor),
        (title, artist, album, album_artist, genre, year, disc, number, explicit),
        (bitrate_kbps, duration_ms, sequential, buffered, extension, collection, offline_only),
    )
}

/// Everything needed to rebuild a queue, for session restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueSnapshot {
    /// The tracks in list order.
    pub entries: Vec<SnapshotEntry>,
    /// The play order: indices into `entries`.
    pub order: Vec<usize>,
    /// Where the queue stands in `order`.
    pub cursor: Cursor,
    /// The shuffle mode.
    pub shuffle: Shuffle,
}

/// A request the queue cannot carry out.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueueError {
    /// An index past the end of the queue.
    #[error("no queue entry {index}: the queue has {len}")]
    OutOfRange {
        /// The index asked for.
        index: usize,
        /// The length of the queue.
        len: usize,
    },
    /// An album without tracks.
    #[error("the album has no tracks")]
    EmptyAlbum,
    /// A snapshot that does not describe a queue.
    #[error("the saved queue is inconsistent: {0}")]
    InvalidSnapshot(&'static str),
}

/// Names one entry of a queue for as long as it is queued, whatever moves around it. Every
/// entry gets an id of its own, also when the same track is queued twice; ids are not
/// reused within a queue, and a queue rebuilt from a snapshot hands out new ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryId(pub u64);

#[derive(Clone, Debug)]
struct Entry {
    id: EntryId,
    track: Arc<Track>,
    group: Option<AlbumGroup>,
    playlist: Option<PlaylistGroup>,
}

/// The play queue. See the [module documentation](self).
#[derive(Clone, Debug)]
pub struct Queue {
    entries: Vec<Entry>,
    // Only the active insertion may request more tracks, including after a
    // Play Next split. Neither snapshots nor a new queue inherit this handle.
    collection: Option<(u64, Arc<QueueCollection>)>,
    /// The play order: a permutation of the indices of `entries`, the identity when shuffle
    /// is off.
    order: Vec<usize>,
    cursor: Cursor,
    shuffle: Shuffle,
    next_group: u64,
    next_entry: u64,
    /// Album groups that lost a track before it was played: no longer whole.
    broken: HashSet<u64>,
    rng: fastrand::Rng,
}

impl Default for Queue {
    fn default() -> Self {
        Queue::new()
    }
}

impl Queue {
    pub(crate) fn for_device() -> Self {
        Self { next_entry: 1 << 63, ..Self::new() }
    }

    /// An empty queue with a randomly seeded generator for shuffling.
    pub fn new() -> Queue {
        Queue::with_rng(fastrand::Rng::new())
    }

    /// An empty queue that shuffles and picks random albums with `rng`; a seeded generator
    /// makes both reproducible.
    pub fn with_rng(rng: fastrand::Rng) -> Queue {
        Queue {
            entries: Vec::new(),
            collection: None,
            order: Vec::new(),
            cursor: Cursor::Gap(0),
            shuffle: Shuffle::Off,
            next_group: 0,
            next_entry: 0,
            broken: HashSet::new(),
            rng,
        }
    }

    fn new_entry(&mut self, track: Track, group: Option<AlbumGroup>) -> Entry {
        let id = EntryId(self.next_entry);
        self.next_entry += 1;
        Entry { id, track: Arc::new(track), group, playlist: None }
    }

    pub(crate) fn playlist(&self, index: usize) -> Option<&PlaylistGroup> {
        self.entries.get(index)?.playlist.as_ref()
    }

    /// The id of the entry at an index.
    pub fn entry_id(&self, index: usize) -> Option<EntryId> {
        self.entries.get(index).map(|entry| entry.id)
    }

    /// The index of the entry with this id, if it is still queued.
    pub fn index_of(&self, id: EntryId) -> Option<usize> {
        // Consecutive insertions keep their offsets after trimming history.
        // Check the ID before trusting an offset across a move or deletion.
        if let Some(offset) = id.0.checked_sub(self.entries.first()?.id.0)
            && let Ok(index) = usize::try_from(offset)
            && self.entry_id(index) == Some(id)
        {
            return Some(index);
        }
        self.entries.iter().position(|entry| entry.id == id)
    }

    /// The album the entry at an index was queued with, if it was queued as part of one.
    pub fn group(&self, index: usize) -> Option<AlbumGroup> {
        self.entries.get(index).and_then(|entry| entry.group)
    }

    /// The number of tracks in the queue.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the queue holds no tracks.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The track at an index.
    pub fn track(&self, index: usize) -> Option<&Track> {
        self.entries.get(index).map(|entry| entry.track.as_ref())
    }

    /// Upgrade existing rows only. A late decoder reply or radio batch still needs its exact grant.
    pub(crate) fn upgrade_streams(
        &mut self,
        grants: &std::collections::HashMap<String, crate::player::StreamGrant>,
    ) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            let Some(remote) = &entry.track.remote else { continue };
            // Stored copies must be unlocked by a fresh selection. A catalog
            // ID alone cannot move a download to another account or build.
            if remote.offline_only() {
                continue;
            }
            let grant = grants
                .get(&remote.provider)
                .filter(|grant| grant.digest == remote.digest || grant.queue_predecessors.contains(&remote.digest));
            if grant.map_or(remote.session.is_none(), |grant| grant.allows(remote)) {
                continue;
            }
            // The profile shares track IDs between accounts. A station cursor
            // and feedback for an earlier listen belong to the old sign-in.
            let item = Arc::make_mut(Arc::make_mut(&mut entry.track).remote.as_mut().expect("remote track"));
            if let Some(grant) = grant {
                item.digest = grant.digest;
            }
            item.session = grant.map(|grant| grant.session);
            item.radio_cursor = None;
            item.station_id = None;
            item.artwork = None;
            item.actions = None;
            item.liked = None;
            item.event_context = None;
            item.queue_context = None;
            item.queue_origin = None;
            changed = true;
        }
        changed
    }

    pub(crate) fn update_likes(
        &mut self,
        provider: &(String, [u8; 32]),
        session: u64,
        id: &str,
        state: &honeyamp_plugins::source::ItemState,
    ) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            if let Some(remote) = &entry.track.remote
                && remote.provider == provider.0
                && remote.digest == provider.1
                && remote.session == Some(session)
                && remote.id == id
            {
                let item = Arc::make_mut(Arc::make_mut(&mut entry.track).remote.as_mut().expect("remote track"));
                item.liked = Some(state.liked);
                item.actions = Some(state.actions.clone());
                changed = true;
            }
        }
        changed
    }

    /// Keep a refreshed cover and source links on this occurrence, including
    /// after restoring a session without the original signed thumbnail URL.
    pub(crate) fn refresh_remote(&mut self, index: usize, item: Arc<crate::net::playback::Remote>) {
        let entry = &mut self.entries[index];
        debug_assert_eq!(entry.track.key, item.key().to_string());
        entry.track = Arc::new(item.queued());
    }

    /// The tracks in list order.
    pub fn tracks(&self) -> impl ExactSizeIterator<Item = &Track> {
        self.entries.iter().map(|entry| entry.track.as_ref())
    }

    /// The index of the current track.
    pub fn current_index(&self) -> Option<usize> {
        match self.cursor {
            Cursor::At(position) => self.order.get(position).copied(),
            Cursor::Gap(_) => None,
        }
    }

    /// The current track.
    pub fn current(&self) -> Option<&Track> {
        self.current_index().and_then(|index| self.track(index))
    }

    /// The indices of the tracks still to play, in play order.
    pub fn upcoming(&self) -> impl Iterator<Item = usize> + '_ {
        self.order[self.split().min(self.order.len())..].iter().copied()
    }

    /// At most one cycle, so even a queue of broken tracks can be exhausted.
    /// A shuffled block may be scattered across the play order.
    pub(crate) fn successors(&self, repeat: Repeat) -> impl Iterator<Item = usize> + '_ {
        let split = self.split();
        let (ahead, wrap) = match (repeat, self.cursor) {
            (Repeat::Off, _) | (_, Cursor::Gap(_)) => (&self.order[split..], &self.order[..0]),
            (Repeat::One, Cursor::At(at)) => (&self.order[at..split], &self.order[..0]),
            _ => (&self.order[split..], &self.order[..split]),
        };
        let block = self.repeat_block(repeat);
        ahead.iter().chain(wrap).copied().filter(move |index| block.as_ref().is_none_or(|range| range.contains(index)))
    }

    fn repeat_block(&self, repeat: Repeat) -> Option<Range<usize>> {
        self.current_index().filter(|_| repeat == Repeat::Block).map(|at| {
            let end = (at + 1..self.len()).find(|&i| !self.same_block(at, i)).unwrap_or(self.len());
            self.block_start_in_list(at)..end
        })
    }

    /// The shuffle mode.
    pub fn shuffle(&self) -> Shuffle {
        self.shuffle
    }

    /// Whether the track at `index` was queued with an album that is still whole in the
    /// queue: none of its tracks was removed before it was played. Tracks queued on their
    /// own are not. Removing tracks that were played already (tidying up the queue) keeps
    /// the album whole, so the gain of what is still to come does not change.
    pub fn is_from_whole_album(&self, index: usize) -> bool {
        self.entries.get(index).and_then(|entry| entry.group).is_some_and(|group| !self.broken.contains(&group.id))
    }

    /// The gain mode for the track at `index`: see [`choose_gain_mode`]. `None` for an
    /// index past the end.
    pub fn gain_mode(&self, index: usize, setting: GainSetting) -> Option<GainMode> {
        (index < self.len()).then(|| choose_gain_mode(setting, self.shuffle, self.is_from_whole_album(index)))
    }

    /// The play position just after the current track: where the tracks to come start.
    fn split(&self) -> usize {
        match self.cursor {
            Cursor::At(position) => position + 1,
            Cursor::Gap(position) => position,
        }
    }

    fn new_group(&mut self, size: usize) -> AlbumGroup {
        let group = AlbumGroup { id: self.next_group, size };
        self.next_group += 1;
        group
    }

    /// Replaces the queue with an album and makes one of its tracks current.
    ///
    /// `start` is the index of the track to begin with, as when a track is picked from the
    /// search results. Without it the album plays from its first track, or from a random
    /// one when tracks are shuffled. Returns the index of the track to play.
    pub fn play_album(&mut self, tracks: Vec<Track>, start: Option<usize>) -> Result<usize, QueueError> {
        if tracks.is_empty() {
            return Err(QueueError::EmptyAlbum);
        }
        if let Some(index) = start
            && index >= tracks.len()
        {
            return Err(QueueError::OutOfRange { index, len: tracks.len() });
        }
        let group = Some(self.new_group(tracks.len()));
        self.collection = None;
        self.entries = tracks.into_iter().map(|track| self.new_entry(track, group)).collect();
        self.broken.clear();
        self.order = (0..self.entries.len()).collect();
        if self.shuffle == Shuffle::Tracks {
            let first = start.unwrap_or_else(|| self.rng.usize(..self.entries.len()));
            self.order.swap(0, first);
            self.rng.shuffle(&mut self.order[1..]);
            self.cursor = Cursor::At(0);
        } else {
            self.cursor = Cursor::At(start.unwrap_or(0));
        }
        Ok(self.order[self.split() - 1])
    }

    /// Insert the resolved selection in one block so Next keeps its order and
    /// the queue's existing play order needs adjusting only once.
    pub(crate) fn apply_selection(&mut self, selection: Vec<Selection>, placement: Option<Placement>) {
        let mut entries = Vec::new();
        for item in selection {
            match item {
                Selection::Album(album) => {
                    let group = Some(self.new_group(album.len()));
                    entries.extend(album.into_iter().map(|track| self.new_entry(track, group)));
                }
                Selection::Playlist(name, tracks) => {
                    let id = self.next_group;
                    let name: Arc<str> = name.into();
                    self.next_group += 1;
                    entries.extend(tracks.into_iter().map(|(origin, track)| {
                        let mut entry = self.new_entry(track, None);
                        entry.playlist = Some(PlaylistGroup { id, name: name.clone(), origin });
                        entry
                    }));
                }
                Selection::Track(track) => entries.push(self.new_entry(track, None)),
            }
        }
        if entries.is_empty() {
            return;
        }
        if let Some(placement) = placement {
            let shuffle = if placement == Placement::Next { Shuffle::Off } else { self.shuffle };
            self.insert(entries, placement, shuffle);
        } else {
            self.clear();
            self.insert(entries, Placement::End, Shuffle::Off);
            self.cursor = Cursor::At(0);
        }
    }

    /// Insert a group of albums immediately after the current track. Splice
    /// once so the rest of the queue only moves once. Unlike manual picks,
    /// group actions still shuffle tracks within each album independently.
    pub(crate) fn insert_albums_next(&mut self, albums: impl Iterator<Item = Vec<Track>>) -> bool {
        let mut entries = Vec::new();
        let mut blocks = Vec::new();
        for tracks in albums.filter(|tracks| !tracks.is_empty()) {
            let group = Some(self.new_group(tracks.len()));
            let start = entries.len();
            entries.extend(tracks.into_iter().map(|track| self.new_entry(track, group)));
            blocks.push(start..entries.len());
        }
        if entries.is_empty() {
            return false;
        }
        let split = self.split();
        self.insert(entries, Placement::Next, Shuffle::Off);
        if self.shuffle == Shuffle::Tracks {
            // Next used to insert the last album first. Keep the RNG sequence.
            let added = &mut self.order[split..];
            for block in blocks.into_iter().rev() {
                self.rng.shuffle(&mut added[block]);
            }
        }
        true
    }

    /// Queues an album, next or at the end. The queue's current track does not change.
    /// Returns the indices the album's tracks got.
    pub fn insert_album(&mut self, tracks: Vec<Track>, placement: Placement) -> Result<Range<usize>, QueueError> {
        if tracks.is_empty() {
            return Err(QueueError::EmptyAlbum);
        }
        let group = Some(self.new_group(tracks.len()));
        let entries = tracks.into_iter().map(|track| self.new_entry(track, group)).collect();
        Ok(self.insert(entries, placement, self.shuffle))
    }

    /// Queues a single track, next or at the end. Returns the index it got.
    pub fn insert_track(&mut self, track: Track, placement: Placement) -> usize {
        let entry = self.new_entry(track, None);
        self.insert(vec![entry], placement, self.shuffle).start
    }

    /// Keep the playing occurrence, but give the station its own block and continuation.
    pub(crate) fn track_radio(&mut self, name: String, first: Arc<Remote>) {
        let Some(index) = self.current_index() else { return };
        let mut current = self.entries.swap_remove(index);
        self.clear();
        current.group = None;
        current.playlist = Some(PlaylistGroup { id: self.next_group, name: name.into(), origin: None });
        self.next_group += 1;
        if let Some(remote) = &mut Arc::make_mut(&mut current.track).remote {
            let item = Arc::make_mut(remote);
            item.queue_context = None;
            item.queue_origin = None;
            item.collection = None;
            item.radio_cursor = None;
            item.station_id.clone_from(&first.station_id);
        }
        self.entries.push(current);
        self.order.push(0);
        self.cursor = Cursor::At(0);
        self.append_batch(std::iter::once(first.queued()));
    }

    /// New station or collection tracks belong to the same insertion, even across albums.
    pub(crate) fn append_batch(&mut self, tracks: impl Iterator<Item = Track>) {
        let group = self.entries.last().and_then(|entry| entry.playlist.clone());
        let entries = tracks
            .map(|track| {
                let mut entry = self.new_entry(track, None);
                entry.playlist = group.clone();
                entry
            })
            .collect();
        self.insert(entries, Placement::End, self.shuffle);
    }

    fn insert(&mut self, new: Vec<Entry>, placement: Placement, shuffle: Shuffle) -> Range<usize> {
        let count = new.len();
        let (list_at, play_at) = match placement {
            Placement::End => (self.entries.len(), self.order.len()),
            Placement::Next => {
                let play_at = self.split();
                let list_at = match self.cursor {
                    Cursor::At(position) => self.order[position] + 1,
                    Cursor::Gap(position) => self.order.get(position).copied().unwrap_or(self.entries.len()),
                };
                (list_at, play_at)
            }
        };
        self.entries.splice(list_at..list_at, new);
        // Appending albums one by one must not rescan the growing play order.
        if list_at < self.order.len() {
            for index in &mut self.order {
                if *index >= list_at {
                    *index += count;
                }
            }
        }
        let mut block: Vec<usize> = (list_at..list_at + count).collect();
        if shuffle == Shuffle::Tracks {
            self.rng.shuffle(&mut block);
        }
        self.order.splice(play_at..play_at, block);
        list_at..list_at + count
    }

    /// Moves on to the next track in play order, or reports the end of the queue with the
    /// action `policy` asks for. At the end no track is current any more.
    pub fn next(&mut self, policy: QueueEndPolicy) -> Advance {
        let position = self.split();
        if let Some(&index) = self.order.get(position) {
            self.cursor = Cursor::At(position);
            return Advance::Play(index);
        }
        self.finish(policy, self.order.last().copied())
    }

    fn finish(&mut self, policy: QueueEndPolicy, last: Option<usize>) -> Advance {
        self.cursor = Cursor::Gap(self.order.len());
        Advance::End(match policy {
            QueueEndPolicy::Stop => QueueEnd::Stop,
            QueueEndPolicy::NextAlbum => {
                QueueEnd::NextAlbumAfter(last.and_then(|index| self.track(index)).map(|track| track.album_key.clone()))
            }
            QueueEndPolicy::RandomAlbum => QueueEnd::RandomAlbum,
        })
    }

    /// Goes back: restarts the current track when more than `restart_after` of it was
    /// played (and at the start of the queue), otherwise makes the previous track in play
    /// order current.
    pub fn previous(&mut self, played: Duration, restart_after: Duration) -> Back {
        self.previous_with_repeat(played, restart_after, Repeat::Off)
    }

    pub(crate) fn previous_with_repeat(&mut self, played: Duration, restart_after: Duration, repeat: Repeat) -> Back {
        match self.cursor {
            Cursor::At(_) if played > restart_after => Back::Restart,
            Cursor::At(at) if matches!(repeat, Repeat::All | Repeat::Block) => {
                let block = self.repeat_block(repeat);
                let previous = (0..at)
                    .rev()
                    .chain((at + 1..self.len()).rev())
                    .find(|&position| block.as_ref().is_none_or(|range| range.contains(&self.order[position])));
                let Some(position) = previous else { return Back::Restart };
                self.cursor = Cursor::At(position);
                Back::Play(self.order[position])
            }
            Cursor::At(0) => Back::Restart,
            Cursor::At(position) | Cursor::Gap(position) if position > 0 => {
                self.cursor = Cursor::At(position - 1);
                Back::Play(self.order[position - 1])
            }
            _ => Back::Nothing,
        }
    }

    /// A playlist insertion spans album boundaries, without implying album gain.
    pub(crate) fn same_block(&self, a: usize, b: usize) -> bool {
        let (a, b) = (&self.entries[a], &self.entries[b]);
        if a.playlist.is_some() || b.playlist.is_some() {
            return a.playlist.as_ref().map(|p| p.id) == b.playlist.as_ref().map(|p| p.id);
        }
        a.track.album_key == b.track.album_key && a.group.map(|g| g.id) == b.group.map(|g| g.id)
    }

    /// The first list index of the album block that holds the entry at `index`, going by
    /// the list order.
    fn block_start_in_list(&self, index: usize) -> usize {
        let mut start = index;
        while start > 0 && self.same_block(start - 1, index) {
            start -= 1;
        }
        start
    }

    /// The first play position of the album block that holds play position `position`.
    fn block_start_in_order(&self, position: usize) -> usize {
        let mut start = position;
        while start > 0 && self.same_block(self.order[start - 1], self.order[position]) {
            start -= 1;
        }
        start
    }

    /// Moves on to the first track of the next album block, or reports the end of the
    /// queue with the action `policy` asks for, as [`Queue::next`] does.
    ///
    /// An album block is a run of tracks of one album queued together, in play order: with
    /// shuffle off or by albums it is the album as it plays. With [`Shuffle::Tracks`] the
    /// albums are scattered over the play order, so the block is taken in list order, as
    /// the queue panel shows it: the next album is the block after the current track's
    /// block in the list, and it plays from its first track.
    pub fn next_album(&mut self, policy: QueueEndPolicy) -> Advance {
        let Cursor::At(position) = self.cursor else { return self.next(policy) };
        let current = self.order[position];
        let next = match self.shuffle {
            Shuffle::Tracks => {
                let mut end = current + 1;
                while end < self.entries.len() && self.same_block(end, current) {
                    end += 1;
                }
                (end < self.entries.len()).then_some(end)
            }
            Shuffle::Off | Shuffle::Albums => {
                let mut later = position + 1;
                while later < self.order.len() && self.same_block(self.order[later], current) {
                    later += 1;
                }
                if later < self.order.len() {
                    self.cursor = Cursor::At(later);
                    return Advance::Play(self.order[later]);
                }
                None
            }
        };
        match next {
            Some(index) if self.jump_to(index).is_ok() => Advance::Play(index),
            // No album after this one: the queue ends here, whatever tracks of this album
            // are still to come.
            _ => self.finish(policy, Some(current)),
        }
    }

    fn jump_back_to(&mut self, target: usize) -> Back {
        match self.jump_to(target) {
            Ok(()) => Back::Play(target),
            Err(_) => Back::Nothing,
        }
    }

    /// Goes back by albums, as [`Queue::previous`] does by tracks: restarts the current
    /// album block from its first track when a later track of it is current or more than
    /// `restart_after` of its first track was played (and at the start of the queue);
    /// otherwise makes the first track of the album block before it current. Album blocks
    /// are those of [`Queue::next_album`]. [`Back::Restart`] means the current track is
    /// the first of its block and starts again.
    pub fn previous_album(&mut self, played: Duration, restart_after: Duration) -> Back {
        let position = match self.cursor {
            Cursor::At(position) => position,
            Cursor::Gap(position) if position > 0 && self.shuffle == Shuffle::Tracks => {
                let target = self.block_start_in_list(self.order[position - 1]);
                return self.jump_back_to(target);
            }
            Cursor::Gap(position) if position > 0 => {
                let start = self.block_start_in_order(position - 1);
                self.cursor = Cursor::At(start);
                return Back::Play(self.order[start]);
            }
            Cursor::Gap(_) => return Back::Nothing,
        };
        let current = self.order[position];
        match self.shuffle {
            Shuffle::Tracks => {
                let start = self.block_start_in_list(current);
                let target = if current > start || played > restart_after || start == 0 {
                    start
                } else {
                    self.block_start_in_list(start - 1)
                };
                if target == current {
                    return Back::Restart;
                }
                self.jump_back_to(target)
            }
            Shuffle::Off | Shuffle::Albums => {
                let start = self.block_start_in_order(position);
                let target = if position > start || played > restart_after || start == 0 {
                    start
                } else {
                    self.block_start_in_order(start - 1)
                };
                if target == position {
                    return Back::Restart;
                }
                self.cursor = Cursor::At(target);
                Back::Play(self.order[target])
            }
        }
    }

    /// Makes the track at `index` current. With shuffle on it is moved in the play order to
    /// right after the previous current track, so the shuffled tracks still to come stay
    /// to come. With [`Shuffle::Albums`] the tracks of its album that follow it in the list
    /// and are still to come move along with it, so the album plays on in order.
    pub fn jump_to(&mut self, index: usize) -> Result<(), QueueError> {
        let len = self.entries.len();
        let from = self.position_of(index).ok_or(QueueError::OutOfRange { index, len })?;
        if self.shuffle == Shuffle::Off {
            self.cursor = Cursor::At(from);
            return Ok(());
        }
        let split = self.split();
        let mut end = index + 1;
        if self.shuffle == Shuffle::Albums {
            // The first played row after the target in list order breaks the run.
            // All rows between the target and that boundary are still to come.
            let limit = self.order[..split].iter().copied().filter(|&i| i > index).min().unwrap_or(len);
            while end < limit && self.same_shuffle_run(index, end) {
                end += 1;
            }
        }
        // Only the target itself can come from the played prefix.
        let to = split - usize::from(from < split);
        if end > index + 1 {
            self.order.retain(|i| !(index..end).contains(i));
            self.order.splice(to..to, index..end);
        } else if from != to {
            self.order.remove(from);
            self.order.insert(to, index);
        }
        self.cursor = Cursor::At(to);
        Ok(())
    }

    /// The play position of the track at `index`.
    fn position_of(&self, index: usize) -> Option<usize> {
        // List order and the next shuffled track need no search.
        for position in [index, self.split()] {
            if self.order.get(position) == Some(&index) {
                return Some(position);
            }
        }
        self.order.iter().position(|&i| i == index)
    }

    /// Makes the track at `index` current where it stands in the play order, without
    /// moving it: the tracks before it count as played. Returns whether `index` exists.
    pub fn move_cursor_to(&mut self, index: usize) -> bool {
        match self.position_of(index) {
            Some(position) => {
                self.cursor = Cursor::At(position);
                true
            }
            None => false,
        }
    }

    /// The tracks still to come that play before the one at `index`, in play order; `None`
    /// when the track at `index` is not still to come.
    pub fn upcoming_before(&self, index: usize) -> Option<Vec<usize>> {
        let split = self.split();
        let position = self.position_of(index).filter(|&position| position >= split)?;
        Some(self.order[split..position].to_vec())
    }

    /// Starts the queue over after it has run out (or anywhere else): nothing is current,
    /// and the next track is the first in list order, or with shuffle on the first of a
    /// new shuffle of the whole queue.
    pub fn restart(&mut self) {
        self.order = (0..self.entries.len()).collect();
        self.cursor = Cursor::Gap(0);
        match self.shuffle {
            Shuffle::Off => {}
            Shuffle::Tracks => self.rng.shuffle(&mut self.order),
            Shuffle::Albums => {
                let all = std::mem::take(&mut self.order);
                self.order = self.shuffle_albums(all);
            }
        }
    }

    /// Removes the oldest played tracks (in play order) while more than `keep` were played,
    /// so that a queue that keeps going on its own does not grow without end. The current
    /// track and the tracks to come stay, and so does what plays with album gain. Returns
    /// how many tracks were removed.
    pub fn trim_played(&mut self, keep: usize) -> usize {
        let played = match self.cursor {
            Cursor::At(position) | Cursor::Gap(position) => position,
        };
        let Some(excess) = played.checked_sub(keep).filter(|&excess| excess > 0) else { return 0 };
        let gone: HashSet<_> = self.order[..excess].iter().map(|&index| self.entries[index].id).collect();
        self.remove_ids(&gone);
        excess
    }

    /// Move an intact selection relative to a live entry. With shuffle off, rotating the
    /// list past the cursor also changes playback order without changing any entry IDs.
    pub(crate) fn move_entries(&mut self, entries: &[EntryId], anchor: EntryId, after: bool) -> bool {
        if self.shuffle != Shuffle::Off {
            return false;
        }
        let Some(&first) = entries.first() else { return false };
        let (Some(start), Some(anchor)) = (self.index_of(first), self.index_of(anchor)) else { return false };
        let end = start + entries.len();
        let to = anchor + usize::from(after);
        if (start..=end).contains(&to)
            || end > self.len()
            || !self.entries[start..end].iter().map(|entry| entry.id).eq(entries.iter().copied())
        {
            return false;
        }

        // Follow the playing occurrence, even when another copy of the
        // same track crosses it. A stopped queue keeps its numeric gap.
        let current = self.current_index().and_then(|i| self.entry_id(i));
        // Only groups cut by a selection edge or the insertion point can split.
        let mut cut = HashSet::new();
        for edge in [start, end, to] {
            if edge > 0
                && let Some(group) = self.group(edge)
                && self.group(edge - 1) == Some(group)
            {
                cut.insert(group.id);
            }
        }
        if to < start {
            self.entries[to..end].rotate_right(entries.len());
        } else {
            self.entries[start..to].rotate_left(entries.len());
        }
        if let Some(position) = current.and_then(|id| self.index_of(id)) {
            self.cursor = Cursor::At(position);
        }
        if !cut.is_empty() {
            self.split_groups(&cut);
        }
        true
    }

    /// A rearranged but contiguous album keeps its group. Separate fragments each
    /// remember the unsplit group size, so they stay incomplete on session restore.
    fn split_groups(&mut self, cut: &HashSet<u64>) {
        let mut seen = HashSet::new();
        for block in self.entries.chunk_by_mut(|a, b| a.group == b.group) {
            let Some(group) = block[0].group else { continue };
            if cut.contains(&group.id) && !seen.insert(group.id) {
                let id = self.next_group;
                self.next_group += 1;
                self.broken.extend([group.id, id]);
                for entry in block {
                    entry.group = Some(AlbumGroup { id, ..group });
                }
            }
        }
    }

    /// Removes the tracks at the indices in `range`. Returns whether the current track was
    /// among them; if so no track is current, and [`next`](Queue::next) continues with the
    /// track that would have followed it.
    pub fn remove(&mut self, range: Range<usize>) -> Result<bool, QueueError> {
        let len = self.entries.len();
        if range.start > range.end || range.end > len {
            return Err(QueueError::OutOfRange { index: range.end.max(range.start), len });
        }
        Ok(!range.is_empty() && self.remove_matching(|index, _| range.contains(&index)))
    }

    /// Remove selected occurrences, ignoring repeated IDs and entries that have left
    /// the queue. Returns whether playback needs to advance past the removed track.
    pub(crate) fn remove_entries(&mut self, entries: &[EntryId]) -> bool {
        self.remove_ids(&entries.iter().copied().collect())
    }

    fn remove_ids(&mut self, wanted: &HashSet<EntryId>) -> bool {
        !wanted.is_empty() && self.remove_matching(|_, id| wanted.contains(&id))
    }

    /// Compact the list and the play order once each, even for a scattered selection.
    fn remove_matching(&mut self, remove: impl Fn(usize, EntryId) -> bool) -> bool {
        enum Change {
            Kept(usize),
            Removed(Option<u64>),
        }

        let current = self.current_index();
        let split = self.split();
        let mut changes = Vec::with_capacity(self.len());
        let mut kept = 0;
        self.entries.retain(|entry| {
            if remove(changes.len(), entry.id) {
                changes.push(Change::Removed(entry.group.map(|group| group.id)));
                false
            } else {
                changes.push(Change::Kept(kept));
                kept += 1;
                true
            }
        });
        if kept == changes.len() {
            return false;
        }

        // The current track counts as played. Only losing an upcoming track
        // breaks its album, even when the current track also disappears.
        let current_removed = current.is_some_and(|index| matches!(changes[index], Change::Removed(_)));
        let mut removed_played = HashMap::<u64, usize>::new();
        let mut played = 0;
        let mut position = 0;
        self.order.retain_mut(|index| {
            let upcoming = position >= split;
            position += 1;
            match changes[*index] {
                Change::Kept(new) => {
                    *index = new;
                    played += usize::from(!upcoming);
                    true
                }
                Change::Removed(group) => {
                    if upcoming {
                        self.broken.extend(group);
                    } else if let Some(id) = group {
                        *removed_played.entry(id).or_default() += 1;
                    }
                    false
                }
            }
        });
        // A snapshot recognises broken albums by their missing tracks. Discount only
        // played removals so any missing upcoming tracks still count after restore.
        if !removed_played.is_empty() {
            for group in self.entries.iter_mut().filter_map(|entry| entry.group.as_mut()) {
                if let Some(count) = removed_played.get(&group.id) {
                    group.size -= count;
                }
            }
        }
        self.cursor = match self.cursor {
            Cursor::At(_) if !current_removed => Cursor::At(played - 1),
            _ => Cursor::Gap(played),
        };
        current_removed
    }

    pub(crate) fn bind_collection(&mut self, source: Arc<QueueCollection>) {
        self.collection = self.entries.last().and_then(|row| row.playlist.as_ref()).map(|group| (group.id, source));
    }

    pub(crate) fn tail_collection(&self) -> Option<&Arc<QueueCollection>> {
        let (insertion, source) = self.collection.as_ref()?;
        (self.entries.last()?.playlist.as_ref()?.id == *insertion).then_some(source)
    }

    /// Empties the queue. The shuffle mode stays.
    pub fn clear(&mut self) {
        self.collection = None;
        self.entries.clear();
        self.order.clear();
        self.broken.clear();
        self.cursor = Cursor::Gap(0);
    }

    /// Changes the shuffle mode. Turning shuffle on (or choosing it again) shuffles the
    /// tracks still to come; with [`Shuffle::Albums`] the rest of the current album comes
    /// first. Turning it off goes back to list order, continuing after the current track.
    pub fn set_shuffle(&mut self, mode: Shuffle) {
        self.shuffle = mode;
        if mode == Shuffle::Off {
            self.cursor = match self.cursor {
                Cursor::At(position) => Cursor::At(self.order[position]),
                Cursor::Gap(position) => Cursor::Gap(self.order.get(position).copied().unwrap_or(self.order.len())),
            };
            self.order = (0..self.entries.len()).collect();
            return;
        }
        let split = self.split();
        let mut upcoming = self.order.split_off(split);
        match mode {
            Shuffle::Tracks => self.rng.shuffle(&mut upcoming),
            Shuffle::Albums | Shuffle::Off => upcoming = self.shuffle_albums(upcoming),
        }
        self.order.extend(upcoming);
    }

    fn same_shuffle_run(&self, a: usize, b: usize) -> bool {
        if self.playlist(a).is_some() || self.playlist(b).is_some() {
            return self.same_block(a, b);
        }
        self.entries[a].track.album_key == self.entries[b].track.album_key
    }

    /// Shuffles runs of tracks that are adjacent in the list and share an album, keeping the
    /// rest of the current album first.
    fn shuffle_albums(&mut self, mut upcoming: Vec<usize>) -> Vec<usize> {
        upcoming.sort_unstable();
        let current = self.current_index();
        let mut first = Vec::new();
        let mut runs: Vec<Vec<usize>> = Vec::new();
        for index in upcoming {
            // In list order a missing successor ends the current run.
            if let Some(current) = current
                && index == current + 1 + first.len()
                && self.same_shuffle_run(current, index)
            {
                first.push(index);
                continue;
            }
            match runs.last_mut() {
                Some(run)
                    if run.last().is_some_and(|&last| last + 1 == index && self.same_shuffle_run(last, index)) =>
                {
                    run.push(index);
                }
                _ => runs.push(vec![index]),
            }
        }
        self.rng.shuffle(&mut runs);
        first.into_iter().chain(runs.into_iter().flatten()).collect()
    }

    /// Picks a random album among `candidates`, preferring albums none of whose tracks are
    /// queued; when every candidate is queued already, any of them may be picked. `key`
    /// gives a candidate's album key. `None` only when there are no candidates.
    pub fn pick_random_album<'a, T>(&mut self, candidates: &'a [T], key: impl Fn(&T) -> &str) -> Option<&'a T> {
        let queued: HashSet<&str> = self.entries.iter().map(|entry| entry.track.album_key.as_str()).collect();
        let fresh: Vec<&T> = candidates.iter().filter(|candidate| !queued.contains(key(candidate))).collect();
        if fresh.is_empty() { self.rng.choice(candidates) } else { self.rng.choice(fresh) }
    }

    /// Cursor movement and transient source state need no new copy of the queue.
    pub(crate) fn matches_contents(&self, saved: &QueueSnapshot) -> bool {
        self.shuffle == saved.shuffle
            && self.order == saved.order
            && self.entries.len() == saved.entries.len()
            && self
                .entries
                .iter()
                .zip(&saved.entries)
                .all(|(entry, old)| old.matches_row(&entry.track, entry.group, entry.playlist.as_ref()))
    }

    pub(crate) fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// A restored session must not reuse entry IDs held by windows or the engine.
    pub(crate) fn install_session(&mut self, mut saved: Self) {
        for entry in &mut saved.entries {
            entry.id = EntryId(self.next_entry);
            self.next_entry += 1;
        }
        saved.next_entry = self.next_entry;
        *self = saved;
    }

    /// Keep the live entry or the end of playback when undoing a non-playing edit.
    pub(crate) fn follow_playback(&mut self, live: &Self) -> bool {
        if self.current_index().is_some() && matches!(live.cursor, Cursor::Gap(pos) if pos == live.len() && pos > 0) {
            self.cursor = Cursor::Gap(self.len());
            return true;
        }
        live.current_index()
            .and_then(|i| live.entry_id(i))
            .and_then(|id| self.index_of(id))
            .is_some_and(|index| self.move_cursor_to(index))
    }

    /// Undo must never recycle IDs that a window or the audio engine may still hold.
    pub(crate) fn restore_edit(&mut self, mut saved: Self) {
        saved.next_entry = self.next_entry.max(saved.next_entry);
        saved.next_group = self.next_group.max(saved.next_group);
        if saved.shuffle != self.shuffle {
            saved.set_shuffle(self.shuffle);
        }
        *self = saved;
    }

    /// The queue's state for saving.
    pub fn snapshot(&self) -> QueueSnapshot {
        QueueSnapshot {
            entries: self
                .entries
                .iter()
                .map(|entry| SnapshotEntry {
                    track: (*entry.track).clone(),
                    group: entry.group,
                    playlist: entry.playlist.clone(),
                })
                .collect(),
            order: self.order.clone(),
            cursor: self.cursor,
            shuffle: self.shuffle,
        }
    }

    /// Rebuilds a queue from a snapshot, checking that it is consistent.
    pub fn from_snapshot(snapshot: QueueSnapshot, rng: fastrand::Rng) -> Result<Queue, QueueError> {
        let len = snapshot.entries.len();
        let mut seen = vec![false; len];
        if snapshot.order.len() != len {
            return Err(QueueError::InvalidSnapshot("the play order has the wrong length"));
        }
        for &index in &snapshot.order {
            match seen.get_mut(index) {
                Some(slot) if !*slot => *slot = true,
                _ => return Err(QueueError::InvalidSnapshot("the play order is not a permutation")),
            }
        }
        if snapshot.shuffle == Shuffle::Off && snapshot.order.iter().enumerate().any(|(i, &index)| i != index) {
            return Err(QueueError::InvalidSnapshot("the play order is shuffled while shuffle is off"));
        }
        match snapshot.cursor {
            Cursor::At(position) if position >= len => {
                return Err(QueueError::InvalidSnapshot("the current track is past the end"));
            }
            Cursor::Gap(position) if position > len => {
                return Err(QueueError::InvalidSnapshot("the position is past the end"));
            }
            _ => {}
        }
        let mut known_groups = HashMap::<u64, usize>::new();
        let mut groups: Vec<AlbumGroup> = Vec::new();
        for group in snapshot.entries.iter().filter_map(|entry| entry.group) {
            match known_groups.get(&group.id) {
                Some(&size) if size != group.size => {
                    return Err(QueueError::InvalidSnapshot("an album group has two sizes"));
                }
                Some(_) => {}
                None => {
                    known_groups.insert(group.id, group.size);
                    groups.push(group);
                }
            }
        }
        let mut members = HashMap::<u64, usize>::new();
        for group in snapshot.entries.iter().filter_map(|entry| entry.group) {
            *members.entry(group.id).or_default() += 1;
        }
        let mut broken = HashSet::new();
        for group in &groups {
            let count = members.get(&group.id).copied().unwrap_or(0);
            if count > group.size {
                return Err(QueueError::InvalidSnapshot("an album group has more tracks than its size"));
            }
            // Removing played tracks already reduced the expected size.
            if count < group.size {
                broken.insert(group.id);
            }
        }
        let playlists = snapshot.entries.iter().filter_map(|entry| entry.playlist.as_ref().map(|p| p.id));
        let next_group = groups.iter().map(|g| g.id).chain(playlists).max().map_or(Some(0), |id| id.checked_add(1));
        let entries: Vec<Entry> = snapshot
            .entries
            .into_iter()
            .zip(0..)
            .map(|(entry, id)| Entry {
                id: EntryId(id),
                track: Arc::new(entry.track),
                group: entry.group,
                playlist: entry.playlist,
            })
            .collect();
        Ok(Queue {
            next_entry: entries.len() as u64,
            collection: None,
            entries,
            order: snapshot.order,
            cursor: snapshot.cursor,
            shuffle: snapshot.shuffle,
            next_group: next_group.ok_or(QueueError::InvalidSnapshot("album group ids are exhausted"))?,
            broken,
            rng,
        })
    }

    /// Brings every track up to date, or drops it: `update` gets each track in list order
    /// and returns `false` to remove it. Meant for a library that changed, where a track's
    /// file may have moved or disappeared. Removal works as with
    /// [`remove`](Queue::remove); returns whether the current track was removed.
    pub fn retain_tracks(&mut self, mut update: impl FnMut(&mut Track) -> bool) -> bool {
        let mut gone = HashSet::new();
        for entry in &mut self.entries {
            if !update(Arc::make_mut(&mut entry.track)) {
                gone.insert(entry.id);
            }
        }
        self.remove_ids(&gone)
    }

    /// The album keys of every queued track, for choosing albums that are not queued yet.
    pub fn album_keys(&self) -> HashSet<&str> {
        self.entries.iter().map(|entry| entry.track.album_key.as_str()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);
    const RESTART: Duration = Duration::from_secs(3);

    fn album(key: &str, count: usize) -> Vec<Track> {
        (1..=count)
            .map(|n| Track {
                remote: None,
                key: format!("{key}-{n}"),
                album_key: key.to_string(),
                path: PathBuf::from(format!("/music/{key}/{n}.opus")),
            })
            .collect()
    }

    fn single(key: &str, album_key: &str) -> Track {
        Track {
            remote: None,
            key: key.into(),
            album_key: album_key.into(),
            path: PathBuf::from(format!("/music/{key}.opus")),
        }
    }

    fn queue() -> Queue {
        Queue::with_rng(fastrand::Rng::with_seed(7))
    }

    fn keys(queue: &Queue) -> Vec<&str> {
        queue.tracks().map(|t| t.key.as_str()).collect()
    }

    fn current_key(queue: &Queue) -> Option<&str> {
        queue.current().map(|t| t.key.as_str())
    }

    /// Plays the queue to its end, returning the keys in the order played.
    fn play_out(queue: &mut Queue) -> Vec<String> {
        let mut played: Vec<String> = queue.current().map(|t| t.key.clone()).into_iter().collect();
        while let Advance::Play(index) = queue.next(QueueEndPolicy::Stop) {
            played.push(queue.track(index).expect("index in range").key.clone());
        }
        played
    }

    #[test]
    fn empty_queue() {
        let mut q = queue();
        assert!(q.is_empty());
        assert_eq!(q.current(), None);
        assert_eq!(q.next(QueueEndPolicy::Stop), Advance::End(QueueEnd::Stop));
        assert_eq!(q.next(QueueEndPolicy::NextAlbum), Advance::End(QueueEnd::NextAlbumAfter(None)));
        assert_eq!(q.previous(Duration::ZERO, RESTART), Back::Nothing);
        assert_eq!(q.jump_to(0), Err(QueueError::OutOfRange { index: 0, len: 0 }));
        assert_eq!(q.remove(0..0), Ok(false));
        assert!(q.remove(0..1).is_err());
        assert_eq!(q.play_album(Vec::new(), None), Err(QueueError::EmptyAlbum));
        assert_eq!(q.insert_album(Vec::new(), Placement::End), Err(QueueError::EmptyAlbum));
        assert_eq!(q.gain_mode(0, GainSetting::Auto), None);
        q.set_shuffle(Shuffle::Albums);
        q.set_shuffle(Shuffle::Off);
        assert!(q.is_empty());
    }

    #[test]
    fn playing_an_album_replaces_the_queue() {
        let mut q = queue();
        q.play_album(album("a", 3), None).expect("plays");
        assert_eq!(current_key(&q), Some("a-1"));
        assert_eq!(q.play_album(album("b", 4), Some(2)), Ok(2));
        assert_eq!(keys(&q), ["b-1", "b-2", "b-3", "b-4"]);
        assert_eq!(current_key(&q), Some("b-3"));
        assert_eq!(play_out(&mut q), ["b-3", "b-4"]);
        assert_eq!(q.play_album(album("c", 2), Some(2)), Err(QueueError::OutOfRange { index: 2, len: 2 }));
        // A failed call leaves the queue alone.
        assert_eq!(q.len(), 4);
    }

    #[test]
    fn selection_inserts_whole_albums_next_with_separate_gain_groups() {
        let mut q = queue();
        q.play_album(album("a", 2), None).expect("plays");
        q.apply_selection(
            vec![album("b", 2), album("c", 2)].into_iter().map(Selection::Album).collect(),
            Some(Placement::Next),
        );
        assert_eq!(keys(&q), ["a-1", "b-1", "b-2", "c-1", "c-2", "a-2"]);
        assert_eq!(q.group(1), q.group(2));
        assert_ne!(q.group(2), q.group(3));
        q.remove(1..2).expect("remove one track");
        assert!(!q.is_from_whole_album(1));
        assert!(q.is_from_whole_album(2));
        assert_eq!(play_out(&mut q), ["a-1", "b-2", "c-1", "c-2", "a-2"]);
    }

    #[test]
    fn selection_keeps_list_order_and_shuffle_when_replacing_or_inserting() {
        for mode in [Shuffle::Off, Shuffle::Tracks, Shuffle::Albums] {
            let mut q = queue();
            q.play_album(album("old", 2), None).expect("plays");
            q.set_shuffle(mode);
            q.apply_selection(album("a", 3).into_iter().map(Selection::Track).collect(), None);
            assert_eq!(q.shuffle(), mode);
            assert_eq!(keys(&q), ["a-1", "a-2", "a-3"]);
            assert!((0..3).all(|i| q.group(i).is_none()));
            let current = q.current_index().expect("playing");
            let rest: Vec<_> = q.upcoming().collect();
            q.apply_selection(album("b", 2).into_iter().map(Selection::Track).collect(), Some(Placement::Next));
            assert_eq!(q.current_index(), Some(current));
            assert_eq!(&keys(&q)[current + 1..current + 3], ["b-1", "b-2"]);
            let mut upcoming = q.upcoming();
            let mut next = upcoming.by_ref().take(2).collect::<Vec<_>>();
            if mode == Shuffle::Tracks {
                next.sort_unstable();
            }
            assert_eq!(next, [current + 1, current + 2]);
            assert!(upcoming.eq(rest.into_iter().map(|i| if i > current { i + 2 } else { i })));
        }
    }

    #[test]
    fn play_next_and_add_to_end() {
        let mut q = queue();
        q.play_album(album("a", 3), None).expect("plays");
        assert_eq!(q.insert_album(album("z", 2), Placement::End), Ok(3..5));
        assert_eq!(q.insert_album(album("n", 2), Placement::Next), Ok(1..3));
        assert_eq!(q.insert_track(single("t", "x"), Placement::Next), 1);
        assert_eq!(keys(&q), ["a-1", "t", "n-1", "n-2", "a-2", "a-3", "z-1", "z-2"]);
        assert_eq!(current_key(&q), Some("a-1"));
        assert_eq!(play_out(&mut q), ["a-1", "t", "n-1", "n-2", "a-2", "a-3", "z-1", "z-2"]);
    }

    #[test]
    fn manual_picks_override_track_shuffle_for_play_and_next_only() {
        let mut q = queue();
        q.set_shuffle(Shuffle::Tracks);
        q.apply_selection(vec![single("8", "a"), single("3", "a")].into_iter().map(Selection::Track).collect(), None);
        q.apply_selection(
            vec![album("n", 4), album("b", 2)].into_iter().map(Selection::Album).collect(),
            Some(Placement::Next),
        );
        q.apply_selection(album("z", 10).into_iter().map(Selection::Track).collect(), Some(Placement::End));
        assert_eq!(q.shuffle(), Shuffle::Tracks);
        let played = play_out(&mut q);
        assert_eq!(played[..8], ["8", "n-1", "n-2", "n-3", "n-4", "b-1", "b-2", "3"]);
        assert_eq!(played.len(), 18);
        assert_ne!(played[8..], keys(&q)[8..]);
    }

    #[test]
    fn queueing_before_the_start_and_after_the_end() {
        let mut q = queue();
        q.insert_album(album("a", 2), Placement::End).expect("queued");
        assert_eq!(q.current(), None);
        q.insert_track(single("t", "x"), Placement::Next);
        assert_eq!(play_out(&mut q), ["t", "a-1", "a-2"]);
        // The queue has ended; what is queued now plays next.
        assert_eq!(q.current(), None);
        q.insert_track(single("u", "x"), Placement::Next);
        q.insert_track(single("v", "x"), Placement::End);
        assert_eq!(play_out(&mut q), ["u", "v"]);
    }

    #[test]
    fn undoing_removal_from_a_stopped_queue_keeps_unplayed_tracks() {
        let mut q = queue();
        q.insert_track(single("heard", "x"), Placement::End);
        assert_eq!(play_out(&mut q), ["heard"]);
        q.insert_track(single("next", "x"), Placement::End);
        let mut saved = q.clone();
        q.remove(1..2).unwrap();
        assert!(!saved.follow_playback(&q));
        q.restore_edit(saved);
        assert_eq!(play_out(&mut q), ["next"]);
    }

    #[test]
    fn previous_restarts_or_goes_back() {
        let mut q = queue();
        q.play_album(album("a", 3), None).expect("plays");
        // At the start there is nothing before: restart.
        assert_eq!(q.previous(Duration::ZERO, RESTART), Back::Restart);
        q.next(QueueEndPolicy::Stop);
        assert_eq!(q.previous(RESTART + SECOND, RESTART), Back::Restart);
        assert_eq!(current_key(&q), Some("a-2"));
        // Exactly at the threshold is not "more than".
        assert_eq!(q.previous(RESTART, RESTART), Back::Play(0));
        assert_eq!(current_key(&q), Some("a-1"));
        // After the end, previous goes to the last track.
        q.jump_to(2).expect("in range");
        assert!(matches!(q.next(QueueEndPolicy::Stop), Advance::End(_)));
        assert_eq!(q.previous(Duration::ZERO, RESTART), Back::Play(2));
    }

    #[test]
    fn next_and_previous_album_go_by_album_blocks() {
        let mut q = queue();
        q.play_album(album("a", 3), Some(1)).expect("plays");
        q.insert_album(album("b", 2), Placement::End).expect("queued");
        q.insert_track(single("t", "x"), Placement::End);
        q.insert_album(album("a", 2), Placement::End).expect("the same album, queued again");
        // From the middle of `a` to the first track of `b`, then the single track, then
        // the second copy of `a`, which is a block of its own.
        assert_eq!(q.next_album(QueueEndPolicy::Stop), Advance::Play(3));
        assert_eq!(current_key(&q), Some("b-1"));
        assert_eq!(q.next_album(QueueEndPolicy::Stop), Advance::Play(5));
        assert_eq!(q.next_album(QueueEndPolicy::Stop), Advance::Play(6));
        assert_eq!(current_key(&q), Some("a-1"));
        // No album after the last: the queue-end policy answers, tracks left or not.
        assert_eq!(q.next_album(QueueEndPolicy::RandomAlbum), Advance::End(QueueEnd::RandomAlbum));
        assert_eq!(q.current(), None);

        // Back: from a later track of `b` to its start, and near the start to `a`.
        q.jump_to(4).expect("in range");
        assert_eq!(current_key(&q), Some("b-2"));
        assert_eq!(q.previous_album(Duration::ZERO, RESTART), Back::Play(3));
        assert_eq!(q.previous_album(RESTART + SECOND, RESTART), Back::Restart, "well into its first track");
        assert_eq!(q.previous_album(RESTART, RESTART), Back::Play(0));
        assert_eq!(current_key(&q), Some("a-1"));
        assert_eq!(q.previous_album(Duration::ZERO, RESTART), Back::Restart, "nothing before the first album");
        // After the end, back to the start of the last album.
        q.jump_to(7).expect("in range");
        assert!(matches!(q.next(QueueEndPolicy::Stop), Advance::End(_)));
        assert_eq!(q.previous_album(Duration::ZERO, RESTART), Back::Play(6));
        assert_eq!(queue().previous_album(Duration::ZERO, RESTART), Back::Nothing);
        // Before anything played, the next album is the next track.
        let mut fresh = queue();
        fresh.insert_album(album("c", 2), Placement::End).expect("queued");
        assert_eq!(fresh.next_album(QueueEndPolicy::Stop), Advance::Play(0));
    }

    #[test]
    fn under_track_shuffle_an_album_is_its_block_in_the_list() {
        let mut q = queue();
        q.play_album(album("a", 4), None).expect("plays");
        q.insert_album(album("b", 4), Placement::End).expect("queued");
        q.insert_album(album("c", 4), Placement::End).expect("queued");
        q.set_shuffle(Shuffle::Tracks);
        q.jump_to(5).expect("in range");
        assert_eq!(current_key(&q), Some("b-2"));
        // The block after `b` in the list is `c`, from its first track.
        assert_eq!(q.next_album(QueueEndPolicy::Stop), Advance::Play(8));
        assert_eq!(current_key(&q), Some("c-1"));
        // Back near the start of `c`: the first track of `b`; then, later into `b`, its start.
        assert_eq!(q.previous_album(Duration::ZERO, RESTART), Back::Play(4));
        q.jump_to(6).expect("in range");
        assert_eq!(q.previous_album(Duration::ZERO, RESTART), Back::Play(4));
        assert_eq!(current_key(&q), Some("b-1"));
        assert_eq!(q.previous_album(RESTART + SECOND, RESTART), Back::Restart);
        q.jump_to(10).expect("in range");
        assert!(matches!(q.next_album(QueueEndPolicy::Stop), Advance::End(QueueEnd::Stop)), "`c` is the last");
    }

    #[test]
    fn previous_album_after_track_shuffle_ends_starts_the_last_heard_album_in_list_order() {
        let mut q = queue();
        q.play_album(album("a", 2), None).unwrap();
        q.insert_album(album("b", 1), Placement::End).unwrap();
        q.set_shuffle(Shuffle::Tracks);
        q.jump_to(2).unwrap();
        assert_eq!(play_out(&mut q), ["b-1", "a-2"]);
        assert_eq!(q.previous_album(Duration::ZERO, RESTART), Back::Play(0));
        assert_eq!(current_key(&q), Some("a-1"));
    }

    #[test]
    fn skipping_the_last_list_album_continues_after_it_even_when_tracks_are_shuffled() {
        let mut q = queue();
        q.insert_album(album("a", 1), Placement::End).unwrap();
        q.insert_album(album("b", 1), Placement::End).unwrap();
        q.set_shuffle(Shuffle::Tracks);
        q.jump_to(1).unwrap();
        assert_eq!(current_key(&q), Some("b-1"));
        assert_eq!(q.upcoming().collect::<Vec<_>>(), [0]);
        assert_eq!(q.next_album(QueueEndPolicy::NextAlbum), Advance::End(QueueEnd::NextAlbumAfter(Some("b".into()))));
        assert_eq!(q.current(), None);
    }

    #[test]
    fn jumping() {
        let mut q = queue();
        q.play_album(album("a", 4), None).expect("plays");
        q.jump_to(2).expect("in range");
        assert_eq!(current_key(&q), Some("a-3"));
        q.jump_to(0).expect("in range");
        assert_eq!(play_out(&mut q), ["a-1", "a-2", "a-3", "a-4"]);
        assert_eq!(q.jump_to(4), Err(QueueError::OutOfRange { index: 4, len: 4 }));
        assert_eq!(q.jump_to(usize::MAX), Err(QueueError::OutOfRange { index: usize::MAX, len: 4 }));
    }

    #[test]
    fn removing() {
        let mut q = queue();
        q.play_album(album("a", 5), Some(2)).expect("plays");
        // Before the current track.
        assert_eq!(q.remove(0..1), Ok(false));
        assert_eq!(current_key(&q), Some("a-3"));
        // After it.
        assert_eq!(q.remove(3..4), Ok(false));
        assert_eq!(keys(&q), ["a-2", "a-3", "a-4"]);
        // The current track itself: nothing is current, next continues after it.
        assert_eq!(q.remove(1..2), Ok(true));
        assert_eq!(q.current(), None);
        assert_eq!(q.next(QueueEndPolicy::Stop), Advance::Play(1));
        assert_eq!(current_key(&q), Some("a-4"));
        // The last track while current: the queue has run out.
        assert_eq!(q.remove(1..2), Ok(true));
        assert_eq!(q.next(QueueEndPolicy::Stop), Advance::End(QueueEnd::Stop));
        assert!(q.remove(1..3).is_err());
        #[allow(clippy::reversed_empty_ranges)]
        let backwards = 1..0;
        assert!(q.remove(backwards).is_err());
        assert_eq!(keys(&q), ["a-2"]);
    }

    #[test]
    fn removing_any_subset_matches_individual_removals_in_reverse_list_order() {
        fn fixture(mode: Shuffle, cursor: Cursor) -> Queue {
            let mut q = queue();
            q.play_album(album("a", 3), None).expect("plays");
            q.insert_album(album("a", 3), Placement::End).expect("queued");
            // Inserting in the middle makes entry IDs differ from list indices.
            q.insert_track(single("t", "x"), Placement::Next);
            q.set_shuffle(mode);
            q.cursor = cursor;
            q
        }

        for mode in [Shuffle::Off, Shuffle::Albums, Shuffle::Tracks] {
            for cursor in [Cursor::At(3), Cursor::Gap(0), Cursor::Gap(3), Cursor::Gap(7)] {
                // Every contiguous and scattered selection, including the current
                // entry alone, the whole queue, and only stale IDs.
                for mask in 0..1 << 7 {
                    let mut batch = fixture(mode, cursor);
                    let mut single = fixture(mode, cursor);
                    let mut ids = vec![EntryId(u64::MAX)];
                    let mut removed = false;
                    for index in (0..single.len()).rev() {
                        if mask & (1 << index) != 0 {
                            let id = single.entry_id(index).expect("queued");
                            ids.extend([id, id]);
                            removed |= single.remove(index..index + 1).expect("in range");
                        }
                    }
                    assert_eq!(batch.remove_entries(&ids), removed, "{mode:?} {cursor:?} {mask:b}");
                    assert_eq!(batch.snapshot(), single.snapshot(), "{mode:?} {cursor:?} {mask:b}");
                    assert_eq!(batch.broken, single.broken);
                    assert_eq!(batch.next_entry, single.next_entry);
                    assert_eq!(batch.next_group, single.next_group);
                    assert!(batch.entries.iter().zip(&single.entries).all(|(a, b)| a.id == b.id));
                    let resolved = single.cursor;
                    assert_eq!(batch.previous(Duration::ZERO, RESTART), single.previous(Duration::ZERO, RESTART));
                    batch.cursor = resolved;
                    single.cursor = resolved;
                    assert_eq!(batch.next(QueueEndPolicy::Stop), single.next(QueueEndPolicy::Stop));
                }
            }
        }
    }

    #[test]
    fn whole_albums_and_gain() {
        let mut q = queue();
        q.play_album(album("a", 3), None).expect("plays");
        q.insert_track(single("t", "x"), Placement::End);
        q.insert_album(album("b", 2), Placement::End).expect("queued");
        q.insert_album(album("b", 2), Placement::End).expect("queued");
        assert!(q.is_from_whole_album(0));
        assert!(!q.is_from_whole_album(3));
        assert_eq!(q.gain_mode(0, GainSetting::Auto), Some(GainMode::Album));
        assert_eq!(q.gain_mode(3, GainSetting::Auto), Some(GainMode::Track));
        // Removing one track of the first "b" leaves the second copy whole.
        q.remove(4..5).expect("in range");
        assert!(!q.is_from_whole_album(4));
        assert!(q.is_from_whole_album(5) && q.is_from_whole_album(6));
        // Shuffling tracks means track gain for everything.
        q.set_shuffle(Shuffle::Tracks);
        assert_eq!(q.gain_mode(0, GainSetting::Auto), Some(GainMode::Track));
        q.set_shuffle(Shuffle::Albums);
        assert_eq!(q.gain_mode(0, GainSetting::Auto), Some(GainMode::Album));
        assert_eq!(q.gain_mode(3, GainSetting::Album), Some(GainMode::Album));
    }

    #[test]
    fn queue_end_policies() {
        let mut q = queue();
        q.play_album(album("a", 1), None).expect("plays");
        assert_eq!(q.next(QueueEndPolicy::NextAlbum), Advance::End(QueueEnd::NextAlbumAfter(Some("a".into()))));
        assert_eq!(q.next(QueueEndPolicy::RandomAlbum), Advance::End(QueueEnd::RandomAlbum));
        // The caller continues with the album it chose.
        q.insert_album(album("b", 2), Placement::End).expect("queued");
        assert_eq!(q.next(QueueEndPolicy::NextAlbum), Advance::Play(1));
        assert_eq!(current_key(&q), Some("b-1"));
    }

    #[test]
    fn inserting_an_album_group_next_preserves_album_boundaries_and_shuffle() {
        for shuffle in [Shuffle::Off, Shuffle::Tracks, Shuffle::Albums] {
            let build = || {
                let mut q = queue();
                q.play_album(album("current", 7), Some(3)).unwrap();
                q.set_shuffle(shuffle);
                q
            };
            let mut reference = build();
            let mut q = build();
            let albums = || [album("a", 9), vec![], album("b", 13), album("a", 2)];
            for tracks in albums().into_iter().rev() {
                let _ = reference.insert_album(tracks, Placement::Next);
            }
            assert!(q.insert_albums_next(albums().into_iter()));
            assert_eq!(keys(&q), keys(&reference));
            assert_eq!(q.order, reference.order);
            assert_eq!(q.cursor, reference.cursor);
            assert!((4..28).all(|index| q.is_from_whole_album(index)));
            assert!(!q.insert_albums_next([vec![]].into_iter()));
        }
    }

    #[test]
    fn next_with_a_gap_and_track_shuffle_does_not_split_the_added_albums() {
        let mut q = queue();
        q.set_shuffle(Shuffle::Tracks);
        assert!(q.insert_albums_next([album("a", 9), album("b", 13)].into_iter()));
        assert_eq!(q.cursor, Cursor::Gap(0));
        assert!(q.order[..9].iter().all(|index| *index < 9));
        assert!(q.order[9..].iter().all(|index| *index >= 9));
        assert!(q.entries[..9].iter().all(|entry| entry.track.album_key == "a"));
        assert!(q.entries[9..].iter().all(|entry| entry.track.album_key == "b"));
    }

    #[test]
    fn appending_preserves_shuffled_order_and_only_cursor_moves_reuse_the_snapshot() {
        let mut q = queue();
        q.play_album(album("a", 6), None).unwrap();
        q.set_shuffle(Shuffle::Tracks);
        let before = q.snapshot();
        q.next(QueueEndPolicy::Stop);
        assert!(q.matches_contents(&before));
        q.insert_album(album("b", 3), Placement::End).unwrap();
        assert_eq!(&q.order[..6], before.order);
        assert!(!q.matches_contents(&before));
        let appended = q.snapshot();
        q.retain_tracks(|track| {
            track.key.push('x');
            true
        });
        assert!(!q.matches_contents(&appended));
    }

    #[test]
    fn track_shuffle_is_reproducible_and_complete() {
        let build = || {
            let mut q = queue();
            q.play_album(album("a", 6), None).expect("plays");
            q.insert_album(album("b", 6), Placement::End).expect("queued");
            q.set_shuffle(Shuffle::Tracks);
            q
        };
        let (mut first, mut second) = (build(), build());
        assert_eq!(first.upcoming().collect::<Vec<_>>(), second.upcoming().collect::<Vec<_>>());
        let played = play_out(&mut first);
        assert_eq!(played, play_out(&mut second));
        assert_eq!(played[0], "a-1", "the current track stays current");
        let mut sorted = played.clone();
        sorted.sort();
        let mut expected: Vec<String> = keys(&build()).iter().map(|k| k.to_string()).collect();
        expected.sort();
        assert_eq!(sorted, expected, "every track plays once");
        assert_ne!(played, keys(&build()), "the order changed");
        // List order is untouched by shuffling.
        assert_eq!(keys(&first)[..3], ["a-1", "a-2", "a-3"]);
    }

    #[test]
    fn album_shuffle_keeps_albums_together() {
        let mut q = queue();
        q.play_album(album("a", 3), Some(1)).expect("plays");
        for key in ["b", "c", "d", "e"] {
            q.insert_album(album(key, 3), Placement::End).expect("queued");
        }
        q.set_shuffle(Shuffle::Albums);
        let played = play_out(&mut q);
        assert_eq!(played[..2], ["a-2", "a-3"], "the rest of the current album comes first");
        for chunk in played[2..].chunks(3) {
            let album_key = &chunk[0][..1];
            let expected: Vec<String> = (1..=3).map(|n| format!("{album_key}-{n}")).collect();
            assert_eq!(chunk, expected.as_slice());
        }
        assert_eq!(played.len(), 14);
    }

    #[test]
    fn shuffle_off_returns_to_list_order() {
        let mut q = queue();
        q.play_album(album("a", 8), None).expect("plays");
        q.set_shuffle(Shuffle::Tracks);
        q.next(QueueEndPolicy::Stop);
        let current = q.current_index().expect("current");
        q.set_shuffle(Shuffle::Off);
        assert_eq!(q.current_index(), Some(current));
        let rest: Vec<usize> = q.upcoming().collect();
        assert_eq!(rest, ((current + 1)..8).collect::<Vec<_>>());
    }

    #[test]
    fn shuffled_queue_operations() {
        let mut q = queue();
        q.set_shuffle(Shuffle::Tracks);
        q.play_album(album("a", 6), Some(3)).expect("plays");
        assert_eq!(current_key(&q), Some("a-4"));
        // Play next still plays next, and shows after the current track in the list.
        q.insert_track(single("t", "x"), Placement::Next);
        assert_eq!(keys(&q)[4], "t");
        assert_eq!(q.upcoming().next(), Some(4));
        // Jumping keeps the rest of the shuffle to come.
        let before: Vec<usize> = q.upcoming().collect();
        let target = *before.last().expect("upcoming");
        q.jump_to(target).expect("in range");
        assert_eq!(q.current_index(), Some(target));
        let after: Vec<usize> = q.upcoming().collect();
        assert_eq!(after, before[..before.len() - 1]);
        // Removing keeps the order consistent.
        q.remove(0..2).expect("in range");
        let snapshot = q.snapshot();
        assert!(Queue::from_snapshot(snapshot, fastrand::Rng::with_seed(1)).is_ok());
        let expected = usize::from(q.current().is_some()) + q.upcoming().count();
        assert_eq!(play_out(&mut q).len(), expected);
    }

    #[test]
    fn random_album_prefers_albums_not_queued() {
        let mut q = queue();
        q.play_album(album("a", 2), None).expect("plays");
        let candidates = ["a", "b", "c"];
        for _ in 0..50 {
            let picked = q.pick_random_album(&candidates, |key| *key).expect("picked");
            assert_ne!(*picked, "a");
        }
        q.insert_album(album("b", 1), Placement::End).expect("queued");
        q.insert_album(album("c", 1), Placement::End).expect("queued");
        assert!(q.pick_random_album(&candidates, |key| *key).is_some(), "all queued: any will do");
        let none: [&str; 0] = [];
        assert_eq!(q.pick_random_album(&none, |key| *key), None);
        let mut a = queue();
        let mut b = queue();
        let picks_a: Vec<_> = (0..10).map(|_| a.pick_random_album(&candidates, |k| *k).copied()).collect();
        let picks_b: Vec<_> = (0..10).map(|_| b.pick_random_album(&candidates, |k| *k).copied()).collect();
        assert_eq!(picks_a, picks_b);
    }

    #[test]
    fn entry_offsets_survive_trimming_and_fall_back_after_edits() {
        let mut q = queue();
        q.play_album(album("a", 6), Some(2)).unwrap();
        let [a, b, c, d, e, f] = std::array::from_fn(|i| q.entry_id(i).unwrap());
        q.remove(0..2).unwrap();
        assert_eq!(q.index_of(a), None);
        assert_eq!(q.index_of(b), None);
        assert_eq!(q.index_of(f), Some(3));
        q.remove(1..2).unwrap();
        assert_eq!(q.index_of(d), None);
        assert_eq!(q.index_of(e), Some(1));
        assert!(q.move_entries(&[f], c, false));
        assert_eq!(q.index_of(f), Some(0));
        assert_eq!(q.index_of(c), Some(1));
        assert_eq!(q.index_of(e), Some(2));
        assert_eq!(q.index_of(EntryId(u64::MAX)), None);
    }

    #[test]
    fn moves_keep_entry_ids_and_split_only_the_affected_album_copy() {
        let mut q = queue();
        q.play_album(album("a", 3), None).expect("plays");
        q.insert_album(album("b", 2), Placement::End).expect("queued");
        q.insert_album(album("b", 2), Placement::End).expect("queued");
        let [a, b, c, d, e, f, g] = std::array::from_fn(|i| q.entry_id(i).expect("queued"));
        assert!(q.move_entries(&[c], a, true));
        assert_eq!(q.group(0), q.group(2));
        assert!(q.is_from_whole_album(0));
        assert!(q.move_entries(&[d, e], g, true));
        assert_eq!(q.index_of(f), Some(3));
        assert!(q.move_entries(&[b], d, true));
        assert_eq!(q.current_index(), Some(0));
        let ids = q.upcoming().filter_map(|i| q.entry_id(i)).collect::<Vec<_>>();
        assert_eq!(ids, [c, f, g, d, b, e]);
        assert_ne!(q.group(0), q.group(5));
        assert_ne!(q.group(4), q.group(6));
        let restored = Queue::from_snapshot(q.snapshot(), fastrand::Rng::with_seed(3)).expect("restored");
        for queue in [&q, &restored] {
            for i in 0..queue.len() {
                assert_eq!(queue.is_from_whole_album(i), (2..4).contains(&i));
            }
        }
    }

    #[test]
    fn moving_duplicate_tracks_across_the_cursor_keeps_the_playing_occurrence() {
        let mut q = queue();
        q.play_album(vec![album("a", 1)[0].clone(); 5], Some(2)).expect("plays");
        let [a, b, playing, d, e] = std::array::from_fn(|i| q.entry_id(i).unwrap());
        for (block, anchor, after, expected) in [
            (vec![a], d, true, vec![b, playing, d, a, e]),
            (vec![a, e], playing, false, vec![b, a, e, playing, d]),
            (vec![playing, d], b, false, vec![playing, d, b, a, e]),
            (vec![playing], e, true, vec![d, b, a, e, playing]),
        ] {
            assert!(q.move_entries(&block, anchor, after));
            let position = q.current_index().unwrap();
            assert_eq!(q.entry_id(position), Some(playing));
            assert_eq!((0..q.len()).map(|i| q.entry_id(i).unwrap()).collect::<Vec<_>>(), expected);
            assert!(q.upcoming().map(|i| q.entry_id(i).unwrap()).eq(expected[position + 1..].iter().copied()));
        }
    }

    #[test]
    fn moves_reject_stale_entries_no_ops_and_shuffle() {
        let mut q = queue();
        q.play_album(album("a", 5), Some(1)).expect("plays");
        let [_, _, a, b, c] = std::array::from_fn(|i| q.entry_id(i).expect("queued"));
        let stale = EntryId(99);
        let before = q.snapshot();
        for entries in [vec![], vec![a, stale], vec![a, a], vec![a, c], vec![b, a]] {
            assert!(!q.move_entries(&entries, c, true));
        }
        assert!(!q.move_entries(&[c], stale, false));
        assert!(!q.move_entries(&[a, b], b, false));
        assert!(!q.move_entries(&[a, b], c, false));
        assert_eq!(q.snapshot(), before);
        q.next(QueueEndPolicy::Stop);
        assert!(q.move_entries(&[a], c, true));
        for mode in [Shuffle::Tracks, Shuffle::Albums] {
            q.set_shuffle(mode);
            let before = q.snapshot();
            assert!(!q.move_entries(&[c], b, false));
            assert_eq!(q.snapshot(), before);
        }
    }

    #[test]
    fn entry_ids_follow_their_entries() {
        let mut q = queue();
        q.play_album(album("a", 2), None).expect("plays");
        let second = q.entry_id(1).expect("queued");
        q.insert_track(single("t", "x"), Placement::Next);
        assert_eq!(q.index_of(second), Some(2));
        q.insert_track(single("t", "x"), Placement::End);
        assert_ne!(q.entry_id(1), q.entry_id(3), "the same track queued twice has two ids");
        q.remove(0..1).expect("in range");
        assert_eq!(q.index_of(second), Some(1));
        let ids: HashSet<EntryId> = (0..q.len()).filter_map(|i| q.entry_id(i)).collect();
        assert_eq!(ids.len(), q.len());
        assert_eq!(q.entry_id(99), None);
    }

    #[test]
    fn retaining_updates_and_drops_tracks() {
        let mut q = queue();
        q.play_album(album("a", 4), Some(1)).expect("plays");
        let removed = q.retain_tracks(|track| {
            track.path.set_extension("flac");
            track.key != "a-1" && track.key != "a-3"
        });
        assert!(!removed);
        assert_eq!(keys(&q), ["a-2", "a-4"]);
        assert_eq!(current_key(&q), Some("a-2"));
        assert!(q.tracks().all(|t| t.path.extension().is_some_and(|e| e == "flac")));
        assert!(!q.is_from_whole_album(0), "the album lost tracks");
        assert!(q.retain_tracks(|track| track.key != "a-2"), "the current track went");
        assert_eq!(q.next(QueueEndPolicy::Stop), Advance::Play(0));
        assert_eq!(current_key(&q), Some("a-4"));
    }

    #[test]
    fn repeat_block_stops_at_the_next_header_even_when_the_album_returns() {
        let mut q = queue();
        for track in [single("a1", "a"), single("b", "b"), single("a2", "a")] {
            q.insert_track(track, Placement::End);
        }
        q.move_cursor_to(0);
        assert_eq!(q.successors(Repeat::Block).collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn track_radio_keeps_the_current_occurrence_and_replaces_the_collection() {
        use crate::net::playback::{CollectionArt, QueueContext, QueueList};
        let mut q = queue();
        let collection = Arc::new(QueueCollection {
            source: ("music".into(), [1; 32]),
            list: Arc::new(QueueList {
                session: 4,
                id: "likes".into(),
                tab: true,
                section: None,
                collection: Some(CollectionArt::Likes),
                tracks: None,
            }),
            context: Arc::new(QueueContext { name: "Likes".into(), subtitle: Some("Library".into()), portrait: None }),
        });
        let remote = |id: &str| {
            let metadata = serde_json::from_value(serde_json::json!({
                "artist":"Sky","album":"Blue","title":id,"extension":"wav","duration_ms":10000
            }))
            .unwrap();
            Remote::from_metadata("music".into(), [1; 32], id.into(), metadata).in_session(4)
        };
        let mut seed = remote("seed");
        seed.queue_context = Some(collection.context.clone());
        seed.queue_origin = Some((collection.list.clone(), 1));
        seed.collection = collection.list.collection;
        seed.radio_cursor = Some("old".into());
        let track = Arc::new(seed).queued();
        let rows = vec![(Some((1, 1)), track.clone()), (Some((1, 2)), track.clone()), (None, track)];
        q.apply_selection(vec![Selection::Playlist("Likes".into(), rows)], None);
        q.bind_collection(collection);
        q.move_cursor_to(1);
        q.set_shuffle(Shuffle::Tracks);
        let previous = q.clone();
        let mut first = remote("next");
        first.station_id = Some("wave".into());
        first.radio_cursor = Some("more".into());
        q.track_radio("Wave".into(), Arc::new(first));
        assert_eq!(q.current_index(), Some(0));
        assert_eq!(q.entry_id(0), previous.entry_id(1));
        assert!(previous.index_of(q.entry_id(1).unwrap()).is_none());
        assert_eq!(q.shuffle(), Shuffle::Tracks);
        assert!(q.upcoming().eq([1]));
        assert!(q.tail_collection().is_none());
        let group = q.playlist(0).unwrap();
        assert_ne!(group.id, previous.playlist(1).unwrap().id);
        assert_eq!(&*group.name, "Wave");
        assert_eq!(group.origin, None);
        assert!(q.same_block(0, 1));
        let seed = q.current().unwrap().remote.as_ref().unwrap();
        assert_eq!(seed.id, "seed");
        assert_eq!(seed.station_id.as_deref(), Some("wave"));
        assert!(seed.queue_context.is_none() && seed.queue_origin.is_none() && seed.collection.is_none());
        assert!(seed.radio_cursor.is_none());
        assert_eq!(q.track(1).unwrap().remote.as_ref().unwrap().radio_cursor.as_deref(), Some("more"));
        q.append_batch(std::iter::once(Arc::new(remote("later")).queued()));
        assert!(q.same_block(0, 2));
        assert_eq!(q.next(QueueEndPolicy::Stop), Advance::Play(1));
        assert_eq!(q.next(QueueEndPolicy::Stop), Advance::Play(2));
    }

    #[test]
    fn radio_refills_keep_the_station_block_but_separate_launches_do_not_merge() {
        let mut q = queue();
        for _ in 0..2 {
            q.apply_selection(
                vec![Selection::Playlist("Wave".into(), vec![(None, single("one", "a"))])],
                Some(Placement::End),
            );
            q.append_batch([single("two", "b"), single("three", "c")].into_iter());
            q.append_batch(std::iter::once(single("four", "d")));
        }
        assert!(q.same_block(0, 3));
        assert!(!q.same_block(3, 4));
        assert!(q.same_block(4, 7));
        q.move_cursor_to(3);
        assert_eq!(q.successors(Repeat::Block).collect::<Vec<_>>(), [0, 1, 2, 3]);
    }

    #[test]
    fn repeat_follows_play_order_and_keeps_playlist_occurrences_in_their_own_block() {
        let mut q = queue();
        let mix = vec![
            (Some((1, 2)), single("first", "a")),
            (Some((1, 3)), single("second", "b")),
            (Some((1, 4)), single("first", "a")),
        ];
        for _ in 0..2 {
            q.apply_selection(vec![Selection::Playlist("Mix".into(), mix.clone())], Some(Placement::End));
        }
        q.move_cursor_to(2);
        assert_eq!(q.successors(Repeat::Block).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(q.successors(Repeat::One).collect::<Vec<_>>(), [2]);
        assert_eq!(q.successors(Repeat::Off).collect::<Vec<_>>(), [3, 4, 5]);
        q.set_shuffle(Shuffle::Tracks);
        q.restart();
        q.move_cursor_to(2);
        let mut order = q.snapshot().order;
        let after = order.iter().position(|&i| i == 2).unwrap() + 1;
        order.rotate_left(after);
        assert_eq!(q.successors(Repeat::All).collect::<Vec<_>>(), order);
        order.retain(|&i| i < 3);
        assert_eq!(q.successors(Repeat::Block).collect::<Vec<_>>(), order);

        for repeat in [Repeat::All, Repeat::Block] {
            let cycle = q.successors(repeat).collect::<Vec<_>>();
            assert_eq!(q.previous_with_repeat(RESTART + SECOND, RESTART, repeat), Back::Restart);
            for &index in cycle.iter().rev().skip(1).chain([&2]) {
                assert_eq!(q.previous_with_repeat(RESTART, RESTART, repeat), Back::Play(index));
            }
        }
    }

    #[test]
    fn album_shuffle_keeps_a_playlist_together_after_a_jump() {
        let mut q = queue();
        q.play_album(album("a", 3), None).unwrap();
        let mix = vec![(None, single("first", "a")), (None, single("second", "b")), (None, single("third", "c"))];
        q.apply_selection(vec![Selection::Playlist("Mix".into(), mix)], Some(Placement::End));
        q.set_shuffle(Shuffle::Albums);
        q.jump_to(3).unwrap();
        assert_eq!(play_out(&mut q), ["first", "second", "third", "a-2", "a-3"]);
    }

    // Two insertions of the same playlist are separate runs. The adjacent
    // tracks from album a outside the playlists form a single shuffle run.
    fn for_each_shuffle_cursor(mut check: impl FnMut(&Queue)) {
        let mut q = queue();
        let mix = vec![(None, single("one", "a")), (None, single("two", "b")), (None, single("one", "a"))];
        q.apply_selection(
            vec![
                Selection::Track(single("first", "a")),
                Selection::Album(album("a", 2)),
                Selection::Playlist("Mix".into(), mix.clone()),
                Selection::Playlist("Mix".into(), mix),
            ],
            None,
        );
        let mut rng = fastrand::Rng::with_seed(17);
        for _ in 0..32 {
            for cursor in (0..q.len()).map(Cursor::At).chain((0..=q.len()).map(Cursor::Gap)) {
                q.cursor = cursor;
                check(&q);
            }
            rng.shuffle(&mut q.order);
        }
    }

    // Reference operation for both jumps and album shuffle. Look up and
    // remove each successor separately, stopping at the first missing row.
    fn pick_successors(q: &Queue, index: usize, rest: &mut Vec<usize>, picked: &mut Vec<usize>) {
        for next in index + 1..q.len() {
            if !q.same_shuffle_run(index, next) {
                break;
            }
            let Some(at) = rest.iter().position(|&i| i == next) else { break };
            picked.push(rest.remove(at));
        }
    }

    #[test]
    fn jumping_matches_picking_each_upcoming_successor_in_list_order() {
        for_each_shuffle_cursor(|q| {
            let (played, upcoming) = q.order.split_at(q.split());
            for mode in [Shuffle::Tracks, Shuffle::Albums] {
                for index in 0..q.len() {
                    let mut expected: Vec<_> = played.iter().copied().filter(|&i| i != index).collect();
                    let cursor = Cursor::At(expected.len());
                    expected.push(index);
                    let mut rest = upcoming.to_vec();
                    rest.retain(|&i| i != index);
                    if mode == Shuffle::Albums {
                        pick_successors(q, index, &mut rest, &mut expected);
                    }
                    expected.extend(rest);
                    let mut actual = q.clone();
                    actual.shuffle = mode;
                    actual.jump_to(index).unwrap();
                    assert_eq!(actual.cursor, cursor);
                    assert_eq!(actual.order, expected, "{mode:?} {:?} {:?} to {index}", q.order, q.cursor);
                }
            }
        });
    }

    #[test]
    fn album_shuffle_matches_taking_the_current_run_one_track_at_a_time() {
        for_each_shuffle_cursor(|q| {
            let mut expected = q.order[..q.split()].to_vec();
            let mut rest: Vec<_> = q.upcoming().collect();
            rest.sort_unstable();
            if let Some(current) = q.current_index() {
                pick_successors(q, current, &mut rest, &mut expected);
            }
            let mut runs: Vec<_> = rest.chunk_by(|&a, &b| a + 1 == b && q.same_shuffle_run(a, b)).collect();
            q.rng.clone().shuffle(&mut runs);
            expected.extend(runs.into_iter().flatten().copied());
            let mut actual = q.clone();
            actual.set_shuffle(Shuffle::Albums);
            assert_eq!(actual.cursor, q.cursor);
            assert_eq!(actual.order, expected, "{:?} {:?}", q.order, q.cursor);
        });
    }

    #[test]
    #[ignore = "manual timings for album shuffle and jumps in long playlists"]
    fn time_long_playlist_shuffle_and_jump() {
        use std::time::Instant;

        for size in [10_000, 50_000] {
            let mut q = queue();
            let mix = (0..size).map(|i| (None, single(&i.to_string(), "a"))).collect();
            q.apply_selection(vec![Selection::Playlist("Mix".into(), mix)], None);
            let start = Instant::now();
            q.set_shuffle(Shuffle::Albums);
            let shuffle = start.elapsed();
            let start = Instant::now();
            q.jump_to(size / 4).unwrap();
            let jump = start.elapsed();
            assert_eq!(q.current_index(), Some(size / 4));
            assert!(q.upcoming().eq((size / 4 + 1..size).chain(1..size / 4)));
            eprintln!("{size} tracks, album shuffle {shuffle:?}, jump {jump:?}");
        }
    }

    #[test]
    fn jumping_while_albums_are_shuffled_keeps_the_album_together() {
        let mut q = queue();
        q.play_album(album("a", 3), None).expect("plays");
        q.insert_album(album("b", 3), Placement::End).expect("queued");
        q.insert_album(album("c", 3), Placement::End).expect("queued");
        q.set_shuffle(Shuffle::Albums);
        q.jump_to(3).expect("in range");
        let played = play_out(&mut q);
        assert_eq!(played[..3], ["b-1", "b-2", "b-3"], "{played:?}");
        let mut sorted = played.clone();
        sorted.sort();
        assert_eq!(sorted.len(), 8, "every other track still plays once: {played:?}");
        sorted.dedup();
        assert_eq!(sorted.len(), 8);
    }

    #[test]
    fn restarting_a_shuffled_queue_that_ran_out_plays_all_of_it() {
        for mode in [Shuffle::Off, Shuffle::Tracks, Shuffle::Albums] {
            let mut q = queue();
            q.play_album(album("a", 4), None).expect("plays");
            q.insert_album(album("b", 2), Placement::End).expect("queued");
            q.set_shuffle(mode);
            play_out(&mut q);
            q.restart();
            assert_eq!(q.current(), None);
            let mut played = play_out(&mut q);
            played.sort();
            assert_eq!(played, ["a-1", "a-2", "a-3", "a-4", "b-1", "b-2"], "{mode:?}");
        }
    }

    #[test]
    fn removing_played_tracks_keeps_the_album_whole() {
        let mut q = queue();
        q.play_album(album("a", 4), Some(2)).expect("plays");
        // a-1 and a-2 were played (or skipped): tidying them away keeps album gain.
        q.remove(0..2).expect("in range");
        assert!(q.is_from_whole_album(0) && q.is_from_whole_album(1));
        assert_eq!(q.gain_mode(0, GainSetting::Auto), Some(GainMode::Album));
        // A track still to come makes the album incomplete.
        q.remove(1..2).expect("in range");
        assert!(!q.is_from_whole_album(0));
    }

    #[test]
    fn restoring_after_cleanup_keeps_album_gain_until_an_upcoming_track_is_removed() {
        let mut q = queue();
        q.play_album(album("a", 5), Some(1)).unwrap();
        q.remove(0..1).unwrap();
        let snapshot = q.snapshot();
        q.next(QueueEndPolicy::Stop);
        assert!(q.matches_contents(&snapshot));
        let mut q = Queue::from_snapshot(snapshot, fastrand::Rng::with_seed(3)).unwrap();
        assert_eq!(q.gain_mode(0, GainSetting::Auto), Some(GainMode::Album));
        q.next(QueueEndPolicy::Stop);
        q.remove(3..4).unwrap();
        q.remove(0..1).unwrap();
        let restored = Queue::from_snapshot(q.snapshot(), fastrand::Rng::with_seed(3)).unwrap();
        assert_eq!(restored.gain_mode(0, GainSetting::Auto), Some(GainMode::Track));
    }

    #[test]
    fn trimming_keeps_the_newest_played_tracks() {
        let mut q = queue();
        q.play_album(album("a", 5), None).expect("plays");
        q.insert_album(album("b", 5), Placement::End).expect("queued");
        for _ in 0..7 {
            q.next(QueueEndPolicy::Stop);
        }
        assert_eq!(current_key(&q), Some("b-3"));
        assert_eq!(q.trim_played(3), 4);
        assert_eq!(keys(&q), ["a-5", "b-1", "b-2", "b-3", "b-4", "b-5"]);
        assert_eq!(current_key(&q), Some("b-3"));
        assert!(q.is_from_whole_album(3), "trimming played tracks keeps the album whole");
        assert_eq!(q.trim_played(3), 0);
        assert_eq!(play_out(&mut q), ["b-3", "b-4", "b-5"]);
    }

    #[test]
    fn moving_the_cursor_passes_tracks_without_reordering() {
        let mut q = queue();
        q.set_shuffle(Shuffle::Tracks);
        q.play_album(album("a", 5), Some(0)).expect("plays");
        let upcoming: Vec<usize> = q.upcoming().collect();
        assert_eq!(q.upcoming_before(upcoming[2]), Some(upcoming[..2].to_vec()));
        assert_eq!(q.upcoming_before(0), None, "the current track is not to come");
        assert!(q.move_cursor_to(upcoming[2]));
        assert_eq!(q.current_index(), Some(upcoming[2]));
        assert_eq!(q.upcoming().collect::<Vec<_>>(), upcoming[3..]);
        assert!(!q.move_cursor_to(99));
    }

    #[test]
    fn snapshots_round_trip_and_are_checked() {
        let mut q = queue();
        q.play_album(album("a", 3), Some(1)).expect("plays");
        q.insert_track(single("t", "x"), Placement::End);
        q.set_shuffle(Shuffle::Tracks);
        let snapshot = q.snapshot();
        let mut restored = Queue::from_snapshot(snapshot.clone(), fastrand::Rng::with_seed(3)).expect("valid");
        assert_eq!(restored.snapshot(), snapshot);
        assert_eq!(restored.current_index(), q.current_index());
        assert_eq!(play_out(&mut restored), play_out(&mut q));
        // New groups do not collide with restored ones.
        restored.insert_album(album("a", 3), Placement::End).expect("queued");
        assert!(restored.is_from_whole_album(4));

        let broken = |change: fn(&mut QueueSnapshot)| {
            let mut s = snapshot.clone();
            change(&mut s);
            Queue::from_snapshot(s, fastrand::Rng::with_seed(0)).map(|_| ())
        };
        assert!(
            broken(|s| {
                s.order.pop();
            })
            .is_err()
        );
        assert!(broken(|s| s.order[0] = s.order[1]).is_err());
        assert!(broken(|s| s.order[0] = 99).is_err());
        assert!(broken(|s| s.cursor = Cursor::At(4)).is_err());
        assert!(broken(|s| s.cursor = Cursor::Gap(5)).is_err());
        assert!(broken(|s| s.cursor = Cursor::Gap(4)).is_ok());
        assert!(
            broken(|s| {
                s.shuffle = Shuffle::Off;
                s.order = vec![1, 0, 2, 3];
            })
            .is_err()
        );
        assert!(broken(|s| s.entries[0].group = Some(AlbumGroup { id: 0, size: 9 })).is_err());
        assert!(broken(|s| s.entries[3].group = Some(AlbumGroup { id: 0, size: 3 })).is_err());
    }
}
