//! The state of the album grid and everything that changes it, apart from GPUI:
//! which tiles there are, which is selected, open, scrolled to and has its cover, and
//! where the keyboard cursor is inside an open panel.
//!
//! The view in the parent module draws this state and turns input into calls. Every
//! call takes the clock and the moment it happens at, so that the behaviour can be
//! tested frame by frame, and leaves what the owner should hear about in an event
//! queue that the view empties.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

use gpui::{RenderImage, Rgba, ScrollDelta};

use super::{
    AlbumKey, CoverChange, GridAlbum, GridCoverUsage, GridCursor, GridEvent, GridFocus, GridStep,
    layout::{self, GridLayout, GridMetrics, PanelSlot},
    panel::{self, AlbumDetails, GroupDetails, GroupGeometry, MetaLayout, MetaStop, PanelGeometry, PanelLine},
};
use crate::{
    motion::{Clock, Easing, Motion, Spring, Time, Tween, lerp, playlist_progress},
    tint::{ColorFade, CoverColors, CoverGlide},
};

/// Rows beyond the viewport that count as nearby.
const NEARBY_ROWS: usize = 2;
/// Rows of an open group's albums beyond the viewport that count as nearby.
const NEARBY_INNER_ROWS: usize = 1;
/// Distance scrolled per wheel line.
const WHEEL_LINE: f32 = 44.0;

/// The places of the tiles on screen, of those near it, of the albums of an open
/// group near the screen, and of the tiles of the row at the top.
type Ranges = (Range<usize>, Range<usize>, Range<usize>, Range<usize>);

#[derive(Clone, Copy)]
struct ThumbnailColors {
    measured: CoverColors,
    /// Lets a metadata refresh distinguish a repeated placeholder from an
    /// explicit change of colour in an otherwise unchanged listing.
    listed: Option<CoverColors>,
}

#[derive(Clone)]
pub(super) struct Cover {
    pub image: Arc<RenderImage>,
    /// Measured from this thumbnail. A fresh library listing only has a
    /// single placeholder colour, even when we still hold the pixels.
    colors: Option<ThumbnailColors>,
    /// When the cover began fading in, if it arrived after its tile.
    since: Option<Time>,
    /// The tile and panel can still draw this image while the provider loads the next one.
    reloading: bool,
}

impl Cover {
    fn restore_colors(&mut self, album: &mut GridAlbum) {
        if let Some(colors) = &mut self.colors
            && !self.reloading
            && !album.missing_cover
        {
            colors.listed = Some(album.colors);
            album.colors = colors.measured;
        }
    }

    pub fn opacity(&self, now: Time) -> f32 {
        self.since.map_or(1.0, |since| (now.since(since) / Motion::COVER.seconds).min(1.0))
    }
}

/// Keep the outgoing picture over its collage while the thumbnails load. Some
/// albums have no artwork, so the fade must start eventually even without them.
pub(super) struct OutgoingPicture {
    pub image: Arc<RenderImage>,
    opacity: f32,
    fade_at: Time,
}

impl OutgoingPicture {
    pub fn opacity(&self, now: Time) -> f32 {
        self.opacity * (1.0 - Motion::COVER.easing.apply((now.since(self.fade_at) / Motion::COVER.seconds).min(1.0)))
    }
}

/// Hidden views share roughly one 512 px portrait per visible tile, or about
/// two screens of 320 px covers. Even a narrow grid keeps a small working set.
/// Each retained image can also keep its GPU texture alive.
const REMEMBERED_BYTES: usize = 192 << 20;

fn hidden_budget(cols: usize, height: f32, pitch: f32) -> usize {
    let rows = (height / pitch).ceil() as usize;
    cols.saturating_mul(rows).clamp(16, 192) << 20
}

/// What a view leaves behind when another takes the grid: where its cursor and its
/// scroll were, and the images it showed around its viewport.
struct Remembered {
    /// The selected tile and its place.
    selected: Option<AlbumKey>,
    index: usize,
    /// The scroll offset, and the tile that held its place on screen with the distance
    /// of its row from the top: the view comes back to that tile even if the tiles
    /// before it have changed.
    scroll: f32,
    anchor: Option<(AlbumKey, f32)>,
    /// The images of the tiles on screen, then of those nearby, and of their collages.
    covers: Vec<(AlbumKey, Cover)>,
    /// How many of `covers` are of the tiles that were on screen.
    on_screen: usize,
}

/// The bytes of pixels an image holds.
fn image_bytes(image: &RenderImage) -> usize {
    image.as_bytes(0).map_or(0, <[u8]>::len)
}

/// The scroll offset is driven by a spring while the user moves around, and by a
/// tween while a panel opens or closes, so that it runs in step with the panel.
#[derive(Clone, Copy)]
pub enum ScrollMotion {
    /// Retargetable keyboard and wheel movement.
    Spring(Spring),
    /// Tile navigation keeps the normal scroll speed for a tap. During
    /// repeat the covers catch up with the outline only after release.
    Following {
        /// Offset at the speed of the selection outline.
        ring: Spring,
        /// Offset at the normal keyboard scroll speed.
        page: Spring,
        /// Time and direction of the last scroll step.
        step: (Time, f32),
        /// Smoothed difference between the two offsets and when to release it.
        lead: Option<(Spring, Time)>,
    },
    /// Movement synchronized with panel height.
    Tween(Tween),
}

impl ScrollMotion {
    fn lead_at((mut lead, until): (Spring, Time), now: Time) -> Spring {
        if now >= until {
            lead.retarget(until, 0., Spring::SCROLL);
        }
        lead
    }

    /// Current viewport offset.
    pub fn value(&self, now: Time) -> f32 {
        match self {
            ScrollMotion::Spring(spring) => spring.value(now),
            Self::Following { ring, lead: Some(lead), .. } => ring.value(now) + Self::lead_at(*lead, now).value(now),
            Self::Following { page, .. } => page.value(now),
            ScrollMotion::Tween(tween) => tween.value(now),
        }
    }

    fn follow_tiles(&mut self, goal: f32, limit: f32, now: Time) {
        let direction = (goal - self.target()).signum();
        let mut next = None;
        let (mut ring, mut page) = match *self {
            Self::Following { ring, mut page, step: (last, previous), lead } => {
                let elapsed = now.since(last);
                let lag = page.value(now) - ring.value(now);
                if direction == previous && elapsed <= 0.125 {
                    // The slower grid catches up a little between keystrokes.
                    // Follow the peak gap so the outline doesn't bob in place.
                    let mut smooth = lead.map_or_else(|| Spring::rest(lag), |l| Self::lead_at(l, now));
                    let distance = (-direction * lag).max(-direction * smooth.target()).clamp(0., limit);
                    smooth.retarget(now, -direction * distance, Spring::RING);
                    next = Some((smooth, now.after((1.2 * elapsed + 0.012).clamp(0.05, 0.15))));
                } else if lead.is_some() {
                    page.shift(self.value(now) - page.value(now));
                }
                (ring, page)
            }
            Self::Spring(spring) => (spring, spring),
            Self::Tween(tween) => {
                let start = Spring::rest(tween.value(now));
                (start, start)
            }
        };
        ring.retarget(now, goal, Spring::RING);
        page.retarget(now, goal, Spring::SCROLL);
        *self = Self::Following { ring, page, step: (now, direction), lead: next };
    }

    /// Final viewport offset.
    pub fn target(&self) -> f32 {
        match self {
            ScrollMotion::Spring(spring) | ScrollMotion::Following { page: spring, .. } => spring.target(),
            ScrollMotion::Tween(tween) => tween.target(),
        }
    }

    /// Whether another frame is necessary.
    pub fn moving(&self, now: Time) -> bool {
        match self {
            ScrollMotion::Spring(spring) => !spring.settled(now),
            ScrollMotion::Following { ring, page, lead, .. } => {
                !ring.settled(now)
                    || !page.settled(now)
                    || lead.is_some_and(|l| now < l.1 || !Self::lead_at(l, now).settled(now))
            }
            ScrollMotion::Tween(tween) => !tween.done(now),
        }
    }
}

struct RowChange {
    offset: f32,
    /// Distance still to clear before a restored entry can appear, in row pitches.
    reveal: f32,
}

/// An album's track list in a panel, with the keyboard's place in it.
pub(super) struct AlbumBody {
    row_offsets: HashMap<usize, RowChange>,
    height_offset: f32,
    pub row_motion: Tween,
    pub playback: RefCell<super::playback::Highlight>,
    pub key: AlbumKey,
    pub details: AlbumDetails,
    pub lines: Vec<PanelLine>,
    /// The track under the keyboard cursor, an index into the tracks.
    pub cursor: usize,
    /// The stop of the line under the title under the cursor, counted among its stops
    /// ([`AlbumBody::meta_stops`]).
    pub link: usize,
    /// Whether the line under the title is open: its foldable parts on a second line.
    pub meta_open: bool,
    pub meta_room: Tween,
    /// How many foldable parts of the line under the title did not fit it in the last
    /// frame: they fold into a `+N` chip. Written while drawing, where the text is
    /// measured.
    pub folded: Cell<usize>,
    /// When the content was put in: its lines appear one after the other.
    pub shown_at: Time,
    /// The grid keeps the last painted card while it fades out.
    pub notes_open: bool,
}

impl AlbumBody {
    /// Keep a bounded number of extra rows around the viewport during edits.
    pub const EDIT_MARGIN: usize = 3;

    // Normalize once when opening or refreshing. The panel measures and
    // paints the same metadata on every frame of the opening animation.
    fn normalize_meta(details: &mut AlbumDetails) {
        for part in &mut details.meta {
            part.text = crate::format::label(std::mem::take(&mut part.text));
        }
    }

    fn new(key: AlbumKey, mut details: AlbumDetails, now: Time) -> Self {
        Self::normalize_meta(&mut details);
        let lines = panel::lines(&details.tracks);
        // The cursor starts on the playing track, or else on the first.
        let cursor = details.playing.unwrap_or(0).min(details.tracks.len().saturating_sub(1));
        Self {
            row_offsets: HashMap::new(),
            height_offset: 0.0,
            row_motion: Tween::fixed(1.0),
            playback: RefCell::default(),
            key,
            details,
            lines,
            cursor,
            link: 0,
            meta_open: false,
            meta_room: Tween::fixed(0.0),
            folded: Cell::new(0),
            shown_at: now,
            notes_open: false,
        }
    }

    pub fn row_offset(&self, row: usize, now: Time) -> f32 {
        self.row_offsets.get(&row).map_or(0.0, |change| change.offset * (1.0 - self.row_motion.value(now)))
    }

    pub fn row_opacity(&self, row: usize, now: Time) -> f32 {
        let Some(change) = self.row_offsets.get(&row) else { return 1.0 };
        // The cover has seven pixels of padding on each side in a 50 px row.
        // Fade in over the last six pixels, once the two covers are clear.
        (1.0 - change.reveal * (1.0 - self.row_motion.value(now)) / 0.12).max(0.0)
    }

    fn extra_rows(&self, now: Time) -> f32 {
        self.height_offset * (1.0 - self.row_motion.value(now))
    }

    fn reorder(&mut self, next: &AlbumDetails, clock: &Clock, now: Time) {
        let old = &self.details.tracks;
        if clock.reduce_motion() {
            self.row_offsets.clear();
            self.height_offset = 0.0;
            self.row_motion = Tween::fixed(1.0);
            return;
        }
        let prefix = old.iter().zip(&next.tracks).take_while(|(a, b)| a.id == b.id).count();
        if prefix == old.len().min(next.tracks.len()) {
            // Loading another page or trimming the tail moves no surviving rows.
            if next.tracks.len() < old.len() {
                self.row_offsets.retain(|&row, _| row < next.tracks.len());
            }
            return;
        }
        // A second edit can catch even the unchanged prefix in motion.
        let moving = !self.row_motion.done(now);
        let start = if moving { 0 } else { prefix };
        // Playlist IDs identify occurrences, even for two copies of one song.
        let origins: HashMap<_, _> = old.iter().enumerate().skip(start).map(|(i, track)| (track.id, i)).collect();
        let mut inserted = Vec::new();
        let remaining = 1.0 - self.row_motion.value(now);
        let mut travel = 0.0_f32;
        self.row_offsets = next
            .tracks
            .iter()
            .enumerate()
            .skip(start)
            .filter_map(|(i, track)| {
                let Some(&from) = origins.get(&track.id) else {
                    inserted.push(i);
                    return None;
                };
                let mut offset = from as f32 - i as f32;
                let mut reveal = 0.0;
                if moving && let Some(previous) = self.row_offsets.get(&from) {
                    offset += previous.offset * remaining;
                    reveal = previous.reveal * remaining;
                }
                if old.len() != next.tracks.len() && !moving {
                    let margin = Self::EDIT_MARGIN as f32;
                    offset = offset.clamp(-margin, margin);
                }
                travel = travel.max(offset.abs());
                (offset.abs() > 0.001 || reveal > 0.0).then_some((i, RowChange { offset, reveal }))
            })
            .collect();
        // Keep the bottom edge with the moving rows, including a quick undo.
        let margin = Self::EDIT_MARGIN as f32;
        self.height_offset =
            (old.len() as f32 - next.tracks.len() as f32 + self.extra_rows(now)).clamp(-margin, margin);
        if travel > 0.001 {
            for i in inserted {
                self.row_offsets.insert(i, RowChange { offset: 0.0, reveal: travel });
            }
        }
        self.row_motion = if self.row_offsets.is_empty() {
            Tween::fixed(1.0)
        } else {
            clock.tween_at(now, 0.0, 1.0, Motion::REORDER)
        };
    }

    /// Takes new details of the same album: the lines stay on screen, the cursor in
    /// its place.
    fn refresh(&mut self, mut details: AlbumDetails) {
        Self::normalize_meta(&mut details);
        self.lines = panel::lines(&details.tracks);
        // A newly inserted track must not take the cursor from its neighbour.
        // When identical copies share a key, prefer the nearest occurrence.
        self.cursor = self
            .details
            .tracks
            .get(self.cursor)
            .and_then(|selected| {
                details
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, track)| track.id == selected.id)
                    .map(|(index, _)| index)
                    .min_by_key(|index| index.abs_diff(self.cursor))
            })
            .unwrap_or_else(|| self.cursor.min(details.tracks.len().saturating_sub(1)));
        if !details.meta.iter().any(|part| part.foldable) {
            self.meta_open = false;
            self.meta_room = Tween::fixed(0.0);
        }
        // A later scan or filter can bring the badge back. Only a new
        // request should reopen a card that lost its last warning.
        self.notes_open &= !details.notes.is_empty();
        self.details = details;
        self.link = self.link.min(self.meta_stops().len().saturating_sub(1));
    }

    /// How the line under the title is laid out now.
    pub fn meta_layout(&self) -> MetaLayout {
        MetaLayout::new(&self.details.meta, self.folded.get(), self.meta_open)
    }

    /// The stops of the cursor on the line under the title.
    pub fn meta_stops(&self) -> Vec<MetaStop> {
        self.meta_layout().stops(&self.details.meta)
    }

    /// A track can be displaced only by the disc headings before it.
    pub fn track_line(&self, track: usize) -> Option<usize> {
        let headings = self.lines.len().saturating_sub(self.details.tracks.len());
        self.lines
            .get(track..)?
            .iter()
            .take(headings + 1)
            .position(|line| *line == PanelLine::Track(track))
            .map(|offset| track + offset)
    }

    pub fn cursor_line(&self) -> Option<usize> {
        self.track_line(self.cursor)
    }

    /// How the album's content is laid out `width` wide, with the large cover beside
    /// the list where it fits.
    pub fn geometry(&self, width: f32) -> PanelGeometry {
        if matches!(self.details.layout, panel::PanelLayout::Playlist(_)) {
            return PanelGeometry::playlist(width, self.lines.len());
        }
        PanelGeometry::new(width, &self.lines, !self.details.reasons.is_empty()).with_meta_open(self.meta_open)
    }
}

/// Keeps what the content of a panel that opens again for the same tile had: the
/// lines on screen and the cursor of an album, the place in the row of a group and
/// the album opened in it, if the group still has it.
fn merge_content(content: &mut Content, previous: Content) {
    match (content, previous) {
        (Content::Album(new), Content::Album(mut old)) => {
            old.refresh(new.details.clone());
            *new = old;
        }
        (Content::Group(new), Content::Group(old)) => {
            new.selected = old.selected.min(new.details.albums.len().saturating_sub(1));
            new.entered = old.entered;
            new.open = old.open.and_then(|(_, body)| {
                let index = new.details.albums.iter().position(|candidate| candidate.key == body.key)?;
                Some((index, body))
            });
            if new.open.is_some() {
                new.card_motion = old.card_motion;
            }
        }
        _ => {}
    }
}

/// The albums of an open group and the one opened among them.
pub(super) struct GroupBody {
    pub details: GroupDetails,
    /// All cells reserve a chip row when any album has a match. Only a
    /// filter or library refresh can change this, even while scrolling.
    pub has_reasons: bool,
    /// The album under the cursor among the group's albums.
    pub selected: usize,
    /// The cursor's offset from the selected cover, in panel coordinates.
    ring: (Spring, Spring),
    /// Whether the cursor has been among the albums: from then on the panel takes the
    /// colours of the selected album instead of the group's own.
    pub entered: bool,
    /// The grid's cover size, which the covers of the albums follow.
    pub aim: f32,
    /// The album opened among them, with its index.
    pub open: Option<(usize, Box<AlbumBody>)>,
    pub closing_card: Option<(usize, Box<AlbumBody>)>,
    pub card_motion: Tween,
}

impl GroupBody {
    fn new(details: GroupDetails, aim: f32) -> Self {
        Self {
            has_reasons: details.has_reasons(),
            details,
            selected: 0,
            ring: (Spring::rest(0.0), Spring::rest(0.0)),
            entered: false,
            aim,
            open: None,
            closing_card: None,
            card_motion: Tween::fixed(0.0),
        }
    }

    /// How the panel is laid out `width` wide.
    pub fn geometry(&self, width: f32) -> GroupGeometry {
        self.geometry_for(width, self.open.as_ref())
    }

    fn geometry_for(&self, width: f32, card: Option<&(usize, Box<AlbumBody>)>) -> GroupGeometry {
        let open = card.map(|(index, body)| (*index, body.geometry(GroupGeometry::card_width(width))));
        GroupGeometry::new(width, self.aim, self.details.albums.len(), self.has_reasons, open)
    }

    pub fn painted_geometry(&self, width: f32, now: Time) -> GroupGeometry {
        let mut geometry = self.geometry_for(width, self.open.as_ref().or(self.closing_card.as_ref()));
        geometry.reveal_card(self.card_motion.value(now));
        geometry
    }

    /// Where the cover under the moving ring would sit within the panel.
    pub fn cursor_cover_origin(&self, geometry: &GroupGeometry, now: Time) -> (f32, f32) {
        (
            geometry.cell_left(self.selected) + self.ring.0.value(now),
            geometry.row_top(geometry.row_of(self.selected)) + self.ring.1.value(now),
        )
    }
}

/// What a panel shows.
pub(super) enum Content {
    Album(Box<AlbumBody>),
    Group(GroupBody),
}

impl Content {
    fn is_playlist(&self) -> bool {
        matches!(self, Self::Album(body) if matches!(body.details.layout, panel::PanelLayout::Playlist(_)))
    }
}

/// The panel of an open or closing tile.
pub(super) struct Panel {
    pub key: AlbumKey,
    /// The tile's index in the grid.
    pub album: usize,
    pub content: Content,
    pub tint: CoverGlide,
    /// Height the panel had when its current animation started.
    pub from_height: f32,
    /// Progress from `from_height` to the panel's full height, or to zero when closing.
    pub progress: Tween,
    pub closing: bool,
    /// When the current content was put in: its header appears from then.
    pub shown_at: Time,
    /// The column the notch on top points at while it glides there, after another tile
    /// of the same row took the panel over; at rest the notch follows the tile itself.
    pub notch: Tween,
}

impl Panel {
    /// The column the notch points at now, fractional while it glides between tiles.
    pub fn notch_column(&self, now: Time, cols: usize) -> f32 {
        if self.notch.progress(now) < 1.0 {
            self.notch.value(now)
        } else {
            // At rest the tile decides, also after the grid reflowed to other columns.
            (self.album % cols.max(1)) as f32
        }
    }

    /// The height of the content at rest, for a panel `width` wide.
    pub fn rest_height(&self, width: f32) -> f32 {
        match &self.content {
            Content::Album(body) => body.geometry(width).height,
            Content::Group(group) => group.geometry(width).height,
        }
    }

    /// The room the panel takes: now, and when its animation has finished.
    pub fn heights(&self, now: Time, width: f32, row_gap: f32, viewport: f32) -> (f32, f32) {
        let rest = if self.closing { 0.0 } else { self.rest_height(width) + row_gap };
        let mut t = self.progress.value(now);
        let mut current = rest;
        if self.content.is_playlist() {
            t = playlist_progress(t, rest - self.from_height, viewport);
            if !self.closing
                && let Content::Album(body) = &self.content
                && !body.row_motion.done(now)
            {
                current += body.extra_rows(now) * body.geometry(width).pitch;
            }
        }
        (lerp(self.from_height, current, t), rest)
    }

    /// The album whose tracks the keyboard can walk: the album of the panel, or the
    /// one opened in a group.
    pub fn album_body(&self) -> Option<&AlbumBody> {
        match &self.content {
            Content::Album(body) => Some(body),
            Content::Group(group) => group.open.as_ref().map(|(_, body)| body.as_ref()),
        }
    }

    fn album_body_mut(&mut self) -> Option<&mut AlbumBody> {
        match &mut self.content {
            Content::Album(body) => Some(body),
            Content::Group(group) => group.open.as_mut().map(|(_, body)| body.as_mut()),
        }
    }

    pub fn group(&self) -> Option<&GroupBody> {
        match &self.content {
            Content::Group(group) => Some(group),
            Content::Album(_) => None,
        }
    }

    fn group_mut(&mut self) -> Option<&mut GroupBody> {
        match &mut self.content {
            Content::Group(group) => Some(group),
            Content::Album(_) => None,
        }
    }

    /// The top of the album's track list from the top of the panel, and the
    /// geometry of that list, for a panel `width` wide.
    pub fn album_frame(&self, width: f32) -> Option<(f32, PanelGeometry)> {
        match &self.content {
            Content::Album(body) => Some((0.0, body.geometry(width))),
            Content::Group(group) => {
                let geometry = group.geometry(width);
                Some((geometry.album_top, geometry.album?))
            }
        }
    }
}

/// Where a cell is on screen: its left and top edges from the viewport's, and the
/// side of its cover.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub left: f32,
    pub top: f32,
    pub side: f32,
}

impl Place {
    pub const CAPTION_FADE: f32 = 12.0;

    pub fn visible_in(self, layout: &GridLayout) -> bool {
        self.top < layout.height && self.top + self.side + layout.metrics.caption.max(super::COVER_SHADOW_TAIL) >= 0.0
    }

    /// Keep a caption out of a neighbouring tile as covers change rows.
    /// Fade it across the last few pixels of clear space on either side.
    pub fn caption_clearance(self, other: Self, caption: f32) -> f32 {
        let horizontal = (other.left - self.left - self.side).max(self.left - other.left - other.side);
        let top = self.top + self.side;
        let vertical = (other.top - top - caption).max(top - other.top - other.side - caption);
        (horizontal.max(vertical) / Self::CAPTION_FADE).clamp(0.0, 1.0)
    }

    /// The place `t` of the way from this one to `to`.
    fn towards(self, to: Place, t: f32) -> Place {
        Place { left: lerp(self.left, to.left, t), top: lerp(self.top, to.top, t), side: lerp(self.side, to.side, t) }
    }
}

/// A cover can blend with its replacement. Two titles in the same slot
/// become unreadable. Give each caption its own half of the fade, using
/// the actual tile opacity so reversing the filter keeps the current frame.
pub(super) fn filter_caption_alpha(opacity: f32) -> f32 {
    // The parent already applies the cover opacity to the caption.
    if opacity <= 0.5 { 0.0 } else { (opacity * 2.0 - 1.0) / opacity }
}

/// During a filter change only cells in the old viewport can fade out.
/// Their images are independent of the live grid's cover requests.
#[derive(Default)]
struct TileSnapshot {
    panel: Option<Box<FadingPanel>>,
    cells: Vec<OldTile>,
    covers: HashMap<AlbumKey, Cover>,
}

pub(super) struct FadingPanel {
    pub panel: Panel,
    pub tile: GridAlbum,
    pub top: f32,
    pub shown: f32,
    art: HashMap<AlbumKey, Cover>,
    opacity: f32,
}

struct OldTile {
    album: GridAlbum,
    place: Place,
    opacity: f32,
    shift: f32,
}

impl OldTile {
    fn sample(&self, progress: f32) -> (Place, f32) {
        let left = self.place.left + self.shift * progress;
        (Place { left, ..self.place }, self.opacity * (1.0 - progress))
    }
}

/// The pulse of the ring after a jump: waiting for the view to come to rest, then
/// running from a moment on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pulse {
    None,
    AfterScroll,
    Since(Time),
}

/// How long the ring's pulse after a jump takes, in seconds.
const PULSE: f32 = 0.5;
const OPEN_COVER_ALPHA: f32 = 0.55;
const COVER_FADE: Motion = Motion { moves: true, ..Motion::FADE };

/// Pulse after the destination settles. The same timing drives inline
/// cursors and the highlight over a cached grid.
pub(super) fn pulse_level(start: Time, now: Time) -> f32 {
    let t = (now.since(start) / PULSE).clamp(0.0, 1.0);
    (std::f32::consts::PI * Easing::OutCubic.apply(t)).sin().max(0.0)
}

pub(super) fn pulse_running(start: Time, now: Time) -> bool {
    now.since(start) < PULSE
}

pub(super) struct Prepared {
    ranges: Ranges,
    pub layout: GridLayout,
    pub scroll: f32,
    pub visible: Range<usize>,
    /// Motion that needs another grid layout, even with the cursor drawn separately.
    pub moving: bool,
    pub ring_moving: bool,
    pub pulse: Option<Time>,
}

pub(super) struct Model {
    requested_track_art: HashSet<AlbumKey>,
    pub albums: Vec<GridAlbum>,
    /// Where each key is in `albums`.
    index: HashMap<AlbumKey, usize>,
    /// The albums whose covers make up the tiles of groups.
    collage_keys: HashSet<AlbumKey>,
    pub metrics: GridMetrics,

    pub selected: usize,
    pub playing: Option<AlbumKey>,
    /// The tile of the group the playing album belongs to.
    pub playing_group: Option<AlbumKey>,
    /// Colours of titles still highlighted or on their way back to plain.
    playing_titles: HashMap<AlbumKey, ColorFade>,
    pub covers: HashMap<AlbumKey, Cover>,
    /// Visible keys in order of last use. The images stay in `covers`, so
    /// invalidating a cover never leaves a second copy to restore.
    recent_covers: Vec<AlbumKey>,
    pub outgoing: HashMap<AlbumKey, OutgoingPicture>,
    pub large_cover: Option<(AlbumKey, Arc<RenderImage>)>,
    /// The view whose tiles these are (lower case; empty when it is not told) and what
    /// the views left since have behind, the one left longest ago first.
    view: String,
    remembered: Vec<(String, Remembered)>,
    /// What was visible before the live filter hid it, under the same memory budget.
    before_filter: Option<Remembered>,
    /// The current arrangement while a filter is active. A changed arrangement
    /// can have different covers under the same album keys.
    filter_generation: Option<u64>,
    /// [`REMEMBERED_BYTES`]; smaller in tests.
    remembered_limit: usize,

    pub scroll: ScrollMotion,
    pub page_offset: Option<f32>,
    /// Origin for whole-device-pixel scrolling at the current grid width.
    scroll_origin: f32,
    /// Offset of the selection ring from the selected cell; it springs to zero.
    pub ring: (Spring, Spring),
    /// A vertical track step starts at the same instant as its scroll, even between frames.
    pub track_ring: Option<Spring>,
    /// The ring fading in on the tiles, and the cursor inside a panel fading in.
    ring_shown: Tween,
    inner_shown: Tween,
    /// Opening a cover restarts its outline even when a closing panel keeps its content.
    open_ring: Tween,
    /// Whether the cursor was on the tiles in the last frame.
    ring_on_tiles: bool,
    /// At most one panel per row: the open one, and the ones closing elsewhere.
    pub panels: Vec<Panel>,
    /// After the column count changed: how far the cells have glided to their new
    /// places, and where those on screen were before.
    pub reflow: Tween,
    reflow_from: BTreeMap<usize, (Place, f32)>,
    pub(super) filtering_tiles: bool,
    departing: TileSnapshot,
    /// Bounds of the old columns in the window, before the panel settled.
    reflow_width: f32,
    reflow_left: f32,

    /// Viewport size and column count of the last frame.
    pub viewport: (f32, f32),
    viewport_left: f32,
    pub cols: usize,
    /// Whether the selection still has to be brought into view (at startup and after
    /// a programmatic selection before the first layout).
    reveal_pending: bool,
    /// Whether the selected row was on screen in the last frame.
    selection_on_screen: bool,
    /// The restored row and its offset, to place again if the returning view
    /// changes the grid width on its first frame.
    restored_row: Option<(usize, f32, f32)>,
    /// Whether the cursor landed after a jump before the grid was laid out: the view
    /// is placed for it at the first layout ([`Model::land`]).
    land_pending: bool,
    /// The soft pulse of the ring that shows where the cursor landed after a jump.
    pulse: Pulse,
    /// A scroll offset to show at the first layout instead of bringing the selection
    /// into view: a place the grid comes back to.
    pending_scroll: Option<f32>,
    /// Where the keyboard cursor is: on the tiles or inside the open panel.
    focus: GridFocus,
    /// The tiles on screen and nearby, and the albums nearby in the row of an open
    /// group, last reported.
    /// The tiles on screen, near it, of an open group near the screen, and of the row
    /// at the top, as last reported.
    ranges: Option<Ranges>,
    /// Tiles whose collages were hidden in the last range report.
    reported_pictures: Vec<AlbumKey>,
    events: Vec<GridEvent>,
    /// The tile whose tag notes are open. They belong to the selected tile: they close
    /// when the selection moves on.
    notes_open: Option<AlbumKey>,
}

/// Where each key is; of albums that share a key the first one counts.
fn key_index(albums: &[GridAlbum]) -> HashMap<AlbumKey, usize> {
    let mut index = HashMap::with_capacity(albums.len());
    for (position, album) in albums.iter().enumerate() {
        index.entry(album.key).or_insert(position);
    }
    index
}

fn collage_keys(albums: &[GridAlbum]) -> HashSet<AlbumKey> {
    albums.iter().flat_map(|album| album.collage.iter().copied()).collect()
}

impl Model {
    pub fn new(albums: Vec<GridAlbum>) -> Self {
        Self {
            index: key_index(&albums),
            requested_track_art: HashSet::new(),
            collage_keys: collage_keys(&albums),
            albums,
            metrics: GridMetrics::default(),
            selected: 0,
            playing: None,
            playing_group: None,
            playing_titles: HashMap::new(),
            covers: HashMap::new(),
            recent_covers: Vec::new(),
            outgoing: HashMap::new(),
            large_cover: None,
            view: String::new(),
            remembered: Vec::new(),
            before_filter: None,
            filter_generation: None,
            remembered_limit: REMEMBERED_BYTES,
            scroll: ScrollMotion::Spring(Spring::rest(0.0)),
            page_offset: None,
            scroll_origin: 0.0,
            ring: (Spring::rest(0.0), Spring::rest(0.0)),
            track_ring: None,
            ring_shown: Tween::fixed(1.0),
            inner_shown: Tween::fixed(1.0),
            open_ring: Tween::fixed(OPEN_COVER_ALPHA),
            ring_on_tiles: true,
            panels: Vec::new(),
            reflow: Tween::fixed(1.0),
            reflow_from: BTreeMap::new(),
            filtering_tiles: false,
            departing: TileSnapshot::default(),
            reflow_width: 0.0,
            reflow_left: 0.0,
            viewport: (0.0, 0.0),
            viewport_left: 0.0,
            cols: 0,
            reveal_pending: true,
            selection_on_screen: false,
            restored_row: None,
            land_pending: false,
            pulse: Pulse::None,
            pending_scroll: None,
            focus: GridFocus::Tiles,
            ranges: None,
            reported_pictures: Vec::new(),
            events: Vec::new(),
            notes_open: None,
        }
    }

    /// Opens the tag notes of tile `index`, or closes them if they are open. A tile
    /// without notes has nothing to open. Returns whether anything changed.
    pub fn toggle_notes(&mut self, index: usize) -> bool {
        let Some(album) = self.albums.get(index) else { return false };
        if self.notes_open == Some(album.key) {
            self.notes_open = None;
            return true;
        }
        if album.notes.is_empty() {
            return false;
        }
        self.notes_open = Some(album.key);
        self.close_panel_notes();
        true
    }

    /// A click on the open album's tile badge uses the panel card, just
    /// like `!`, without moving the cursor off the selected track.
    pub fn click_notes(&mut self, index: usize, clock: &Clock, now: Time) -> bool {
        if self.open_panel().is_some_and(|p| p.album == index && matches!(p.content, Content::Album(_))) {
            self.select(index, clock, now);
            self.toggle_panel_notes()
        } else {
            self.focus_tile(index, clock, now);
            self.toggle_notes(index)
        }
    }

    /// Closes the open tag notes. Returns whether they were open.
    pub fn close_notes(&mut self) -> bool {
        self.notes_open.take().is_some()
    }

    /// The tile whose tag notes are open: the selected one, while the cursor is on the
    /// tiles. Moving the selection or the cursor into a panel closes them (see
    /// [`Model::follow_notes`]).
    /// Notes that were hidden while open (`musicbrainz-warnings off`) close with them.
    pub fn notes_open(&self) -> Option<usize> {
        let key = self.notes_open?;
        let shown = self.selected_key() == Some(key)
            && self.focus == GridFocus::Tiles
            && self.albums.get(self.selected).is_some_and(|album| !album.notes.is_empty());
        shown.then_some(self.selected)
    }

    /// Whether the tag notes to open are those of the album open in the panel rather
    /// than of the selected tile: the cursor is inside the panel, or the panel is the
    /// selected tile's own album (its tile's notes would lie over it).
    pub fn notes_in_panel(&self) -> bool {
        let Some(panel) = self.open_panel() else { return false };
        let Some(body) = panel.album_body() else { return false };
        body.notes_open
            || matches!(self.focus(), GridFocus::Meta | GridFocus::Tracks)
            || matches!(panel.content, Content::Album(_)) && self.selected_key() == Some(panel.key)
    }

    /// Opens the tag notes of the album open in the panel (an album's own panel, or the
    /// album opened in a group), or closes them. Returns whether anything changed: an
    /// album without notes has nothing to open.
    pub fn toggle_panel_notes(&mut self) -> bool {
        let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
        if body.details.notes.is_empty() {
            return false;
        }
        body.notes_open = !body.notes_open;
        self.close_notes();
        true
    }

    /// Closes the tag notes of the album open in the panel. Returns whether they were
    /// open.
    pub fn close_panel_notes(&mut self) -> bool {
        self.open_panel_mut().and_then(Panel::album_body_mut).is_some_and(|body| std::mem::take(&mut body.notes_open))
    }

    /// Lets go of tag notes whose tile is no longer the selected one under the cursor,
    /// so that they do not open again when the selection comes back.
    fn follow_notes(&mut self) {
        if self.notes_open.is_some() && self.notes_open().is_none() {
            self.notes_open = None;
        }
    }

    /// The events gathered since the last call.
    pub fn take_events(&mut self) -> Vec<GridEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn index_of(&self, key: AlbumKey) -> Option<usize> {
        self.index.get(&key).copied()
    }

    pub fn key_at(&self, index: usize) -> Option<AlbumKey> {
        self.albums.get(index).map(|album| album.key)
    }

    pub fn selected_key(&self) -> Option<AlbumKey> {
        self.key_at(self.selected)
    }

    pub fn open_album(&self) -> Option<AlbumKey> {
        self.open_panel().map(|panel| panel.key)
    }

    /// The leading album of the top row, or the tile owning the panel at the top.
    pub fn first_visible(&self) -> usize {
        self.ranges.as_ref().map_or(0, |(_, _, _, top)| top.start)
    }

    fn open_index(&self) -> Option<usize> {
        self.open_panel().map(|panel| panel.album)
    }

    pub fn open_panel(&self) -> Option<&Panel> {
        self.panels.iter().find(|panel| !panel.closing)
    }

    fn open_panel_mut(&mut self) -> Option<&mut Panel> {
        self.panels.iter_mut().find(|panel| !panel.closing)
    }

    /// Whether the grid wants the cover of this album: a tile's own, one of a
    /// collage, or one of the albums of an open group.
    pub fn wants_cover(&self, key: AlbumKey) -> bool {
        self.index.contains_key(&key)
            || self.collage_keys.contains(&key)
            || self.requested_track_art.contains(&key)
            || self
                .panels
                .iter()
                .filter_map(Panel::group)
                .any(|group| group.details.albums.iter().any(|album| album.key == key))
    }

    // ---- data -----------------------------------------------------------------------

    /// Replaces the albums. What belongs to albums that are still there stays: the
    /// selection, the open panel, the covers, and the place on screen of the
    /// selection (or, when it is not on screen, of the first visible album). An open
    /// album that is gone is closed.
    pub fn set_albums(&mut self, albums: Vec<GridAlbum>, now: Time) {
        self.replace_albums(albums, None, now);
    }

    pub(super) fn append_tiles(&mut self, tiles: Vec<GridAlbum>) {
        for tile in tiles {
            self.index.entry(tile.key).or_insert(self.albums.len());
            self.collage_keys.extend(tile.collage.iter().copied());
            self.albums.push(tile);
        }
        self.ranges = None;
    }

    fn same_order(&self, albums: &[GridAlbum]) -> bool {
        self.albums.len() == albums.len() && self.albums.iter().zip(albums).all(|(old, new)| old.key == new.key)
    }

    pub(super) fn replace_albums(&mut self, mut albums: Vec<GridAlbum>, target: Option<AlbumKey>, now: Time) {
        self.outgoing.clear();
        // The same albums in the same order with new titles or colours: nothing moves,
        // not even a scroll that is under way.
        if self.same_order(&albums) {
            self.collage_keys = collage_keys(&albums);
            // If only the caption changed, keep the measured tint. An update
            // to the colours alone still replaces it, as before.
            for (key, cover) in &self.covers {
                let Some(&index) = self.index.get(key) else { continue };
                let (old, new) = (&self.albums[index], &mut albums[index]);
                if (old.title != new.title || old.artist != new.artist)
                    && !cover.reloading
                    && !new.missing_cover
                    && let Some(colors) = cover.colors
                    && colors.listed == Some(new.colors)
                {
                    new.colors = old.colors;
                }
            }
            self.albums = albums;
            self.follow_notes();
            return;
        }
        // The saved positions are indexed by the old order.
        self.departing = TileSnapshot::default();
        self.reflow_from.clear();
        self.reflow = Tween::fixed(1.0);
        let target = target.filter(|key| self.index_of(*key).is_none());
        let anchor = self.anchor(now);
        let selected_key = self.selected_key();
        self.albums = albums;
        self.index = key_index(&self.albums);
        self.collage_keys = collage_keys(&self.albums);

        // Closing panels simply go; the open one follows its album or closes.
        self.panels.retain(|panel| !panel.closing);
        let mut closed = Vec::new();
        let index = &self.index;
        self.panels.retain_mut(|panel| match index.get(&panel.key) {
            Some(&album) => {
                panel.album = album;
                true
            }
            None => {
                closed.push(panel.key);
                false
            }
        });
        if !closed.is_empty() {
            self.focus = GridFocus::Tiles;
        }
        self.events.extend(closed.into_iter().map(GridEvent::Closed));
        let covers = std::mem::take(&mut self.covers);
        self.covers = covers.into_iter().filter(|(key, _)| self.wants_cover(*key)).collect();
        for (key, cover) in &mut self.covers {
            if let Some(&index) = self.index.get(key) {
                cover.restore_colors(&mut self.albums[index]);
            }
        }
        if self.large_cover.as_ref().is_some_and(|(key, _)| !self.accepts_large_cover(*key)) {
            self.large_cover = None;
        }

        let inserted = target.and_then(|key| self.index_of(key));
        let kept = inserted.or_else(|| selected_key.and_then(|key| self.index_of(key)));
        self.selected = kept.unwrap_or_else(|| self.selected.min(self.albums.len().saturating_sub(1)));
        self.follow_notes();
        let new_key = self.selected_key();
        if let Some(key) = new_key
            && new_key != selected_key
        {
            self.events.push(GridEvent::Selected(key));
        }

        self.ring = (Spring::rest(0.0), Spring::rest(0.0));
        self.ranges = None;
        self.restored_row = None;
        let anchored = anchor.and_then(|(key, offset)| {
            let index = inserted.filter(|_| Some(key) == selected_key).or_else(|| self.index_of(key))?;
            Some((index, offset))
        });
        self.reveal_pending |= inserted.is_some();
        match (self.layout(now), anchored) {
            (Some(layout), Some((album, offset))) => {
                let goal = layout.row_top(layout.row_of(album), false) - offset;
                self.scroll = ScrollMotion::Spring(Spring::rest(goal.clamp(0.0, layout.max_scroll(false))));
            }
            (Some(layout), None) => {
                let goal = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
                self.scroll = ScrollMotion::Spring(Spring::rest(goal));
                self.reveal_pending |= kept.is_none();
            }
            (None, _) => self.reveal_pending = true,
        }
    }

    /// The album whose place on screen a change of albums keeps, with the distance
    /// of its row from the top of the viewport.
    fn anchor(&self, now: Time) -> Option<(AlbumKey, f32)> {
        self.anchor_at(&self.layout(now)?, self.scroll.value(now))
    }

    /// [`Model::anchor`] for the grid scrolled to `scroll`.
    fn anchor_at(&self, layout: &GridLayout, scroll: f32) -> Option<(AlbumKey, f32)> {
        let last = self.albums.len().checked_sub(1)?;
        let scroll = scroll.clamp(0.0, layout.max_scroll(false));
        let visible = layout.visible_rows(scroll);
        let album = if visible.contains(&layout.row_of(self.selected)) {
            self.selected
        } else {
            layout.albums_in(visible).start.min(last)
        };
        Some((self.albums[album].key, layout.row_top(layout.row_of(album), false) - scroll))
    }

    /// Replaces the albums with those of the view `view` (compared without regard to
    /// case). Tiles of the view already shown go as with [`Model::set_albums`]. Those of
    /// another view take the grid with what that view left the last time: its selected
    /// tile (by key; if the tile is gone, the one now at its place, or the last), its
    /// scroll, and the images it showed around its viewport, at full opacity. A view
    /// seen for the first time starts at its first tile. The view that is left is
    /// remembered the same way. Tiles of no view (empty name) are just replaced.
    pub fn set_view_albums(&mut self, view: &str, albums: Vec<GridAlbum>, now: Time) {
        let view = view.to_lowercase();
        if view.is_empty() || view == self.view {
            let restore = !view.is_empty()
                && self.albums.is_empty()
                && !albums.is_empty()
                && self.remembered.iter().any(|(saved, _)| *saved == view);
            self.set_albums(albums, now);
            if restore {
                self.enter_view(now);
            }
            return;
        }
        let left = std::mem::replace(&mut self.view, view);
        self.recent_covers.clear();
        self.departing = TileSnapshot::default();
        self.reflow_from.clear();
        self.reflow = Tween::fixed(1.0);
        // An empty grid has nothing to remember, and must not wipe what was.
        if !left.is_empty() && !self.albums.is_empty() {
            let remembered = self.remember(now);
            self.remembered.retain(|(view, _)| *view != left);
            self.remembered.push((left, remembered));
        }
        self.set_albums(albums, now);
        self.enter_view(now);
        // The returning view's covers belong to the visible grid now.
        self.trim_remembered();
    }

    fn same_view(&self, view: &str) -> bool {
        // set_view_albums stores Unicode lowercase, including custom tab names.
        view.eq_ignore_ascii_case(&self.view) || (!view.is_ascii() && view.to_lowercase() == self.view)
    }

    pub(super) fn update_tiles(
        &mut self,
        view: &str,
        albums: Vec<GridAlbum>,
        generation: u64,
        filtered: bool,
        clock: &Clock,
        now: Time,
    ) {
        let same_view = self.same_view(view);
        let filtering = (filtered || self.filter_generation.is_some()) && same_view;
        // With no matches there is no cursor to carry over. Leave the unfiltered
        // view's place for enter_view, whether we clear here or switch views first.
        if self.albums.is_empty()
            && (!same_view || !filtered)
            && self.filter_generation == Some(generation)
            && let Some(saved) = self.before_filter.take()
        {
            self.remembered.push((self.view.clone(), saved));
        }
        if !same_view || self.filter_generation.is_some_and(|previous| previous != generation) {
            self.before_filter = None;
        }
        if same_view && filtered && self.filter_generation.is_none() {
            self.before_filter = Some(self.remember(now));
            self.trim_remembered();
        }
        let before = self.tile_snapshot(&albums, filtering, clock, now);
        self.filter_generation = filtered.then_some(generation);
        self.set_view_albums(view, albums, now);
        // Backspace can bring an album back before the filter is empty.
        if let Some(saved) = self.before_filter.take() {
            self.restore_covers(&saved.covers);
            self.before_filter = filtered.then_some(saved);
        }
        if let Some(before) = before {
            self.move_tiles(before, true, clock, now);
        }
    }

    /// What the view shown leaves behind. The covers come first for the tiles on screen,
    /// then for those nearby, up to [`REMEMBERED_BYTES`]; they are clones, so that they
    /// outlive the grid letting go of its own far from the viewport.
    fn remember(&self, now: Time) -> Remembered {
        let (on_screen, nearby) = match &self.ranges {
            Some((visible, nearby, _, _)) => (visible.clone(), nearby.clone()),
            None => (0..0, 0..self.albums.len()),
        };
        let visible = on_screen.len();
        let places =
            on_screen.clone().chain(nearby.start..on_screen.start).chain(on_screen.end.max(nearby.start)..nearby.end);
        let mut seen = HashSet::new();
        let mut room = self.remembered_limit;
        let mut covers = Vec::new();
        let mut on_screen = None;
        'tiles: for (place, tile) in places.filter_map(|place| self.albums.get(place)).enumerate() {
            if place == visible {
                on_screen = Some(covers.len());
            }
            // A tile with its own image (an artist's picture) does not show its collage.
            let collage = if self.covers.contains_key(&tile.key) { &[][..] } else { &tile.collage[..] };
            for key in std::iter::once(tile.key).chain(collage.iter().copied()) {
                let Some(cover) = self.covers.get(&key).filter(|cover| !cover.reloading && seen.insert(key)) else {
                    continue;
                };
                let bytes = image_bytes(&cover.image);
                if bytes > room {
                    break 'tiles;
                }
                room -= bytes;
                covers.push((key, Cover { since: None, ..cover.clone() }));
            }
        }
        // No tile nearby was reached: all of them were on screen.
        let on_screen = on_screen.unwrap_or(covers.len());
        let scroll = self.scroll.target();
        // Changing views closes the panel. If the top of the viewport was inside
        // its row, bring the tile back instead of scrolling past it by the depth
        // of the cursor in the panel. Use the final geometry for a switch mid-open.
        let anchor = self.layout(now).and_then(|layout| {
            let row = layout.row_of(self.selected);
            if self.open_index() == Some(self.selected)
                && self.focus != GridFocus::Tiles
                && scroll > layout.row_top(row, true)
                && scroll < layout.row_top(row + 1, true)
            {
                Some((self.albums[self.selected].key, self.metrics.pad_top))
            } else {
                self.anchor_at(&layout, scroll)
            }
        });
        Remembered { selected: self.selected_key(), index: self.selected, scroll, anchor, covers, on_screen }
    }

    pub fn cover_usage(&self) -> GridCoverUsage {
        let mut usage = GridCoverUsage::default();
        let mut active = HashSet::with_capacity(self.covers.len());
        for image in self
            .covers
            .values()
            .map(|cover| &cover.image)
            .chain(self.outgoing.values().map(|picture| &picture.image))
            .chain(self.large_cover.iter().map(|(_, i)| i))
        {
            if active.insert(Arc::as_ptr(image)) {
                usage.active_bytes += image_bytes(image);
            }
        }
        let mut saved = HashSet::new();
        for remembered in self.remembered.iter().map(|(_, view)| view).chain(&self.before_filter) {
            for (_, cover) in &remembered.covers {
                let image = &cover.image;
                let id = Arc::as_ptr(image);
                if saved.insert(id) {
                    let bytes = image_bytes(image);
                    usage.remembered_bytes += bytes;
                    if active.contains(&id) {
                        usage.shared_bytes += bytes;
                    }
                }
            }
        }
        usage
    }

    /// Keeps the images of the views that are not shown within [`REMEMBERED_BYTES`]. An
    /// image several views hold counts once. The tiles that were nearby go first, of the
    /// view left longest ago first; only then what was on screen, in the same order.
    /// Where their cursor and scroll were costs nothing and stays.
    fn trim_remembered(&mut self) {
        let mut holders: HashMap<*const RenderImage, usize> = HashMap::new();
        let mut total = 0;
        for remembered in self.remembered.iter().map(|(_, view)| view).chain(&self.before_filter) {
            for (_, cover) in &remembered.covers {
                let image = &cover.image;
                let count = holders.entry(Arc::as_ptr(image)).or_default();
                if *count == 0 {
                    total += image_bytes(image);
                }
                *count += 1;
            }
        }
        for nearby in [true, false] {
            for old in self.remembered.iter_mut().map(|(_, view)| view).chain(&mut self.before_filter) {
                let keep = if nearby { old.on_screen } else { 0 };
                while total > self.remembered_limit && old.covers.len() > keep {
                    let Some((_, cover)) = old.covers.pop() else { break };
                    let image = cover.image;
                    let count = holders.get_mut(&Arc::as_ptr(&image)).expect("counted above");
                    *count -= 1;
                    if *count == 0 {
                        total -= image_bytes(&image);
                    }
                }
                old.on_screen = old.on_screen.min(old.covers.len());
            }
        }
    }

    /// Puts the grid where the view it now shows was left, once its tiles are in.
    fn enter_view(&mut self, now: Time) {
        // Tiles of a filter without matches: the view stays remembered for the next.
        let Some(last) = self.albums.len().checked_sub(1) else { return };
        let saved = self.remembered.iter().position(|(view, _)| *view == self.view);
        let Some(saved) = saved.map(|position| self.remembered.remove(position).1) else {
            self.jump_to_first(now);
            return;
        };
        self.restore_covers(&saved.covers);
        let previous = self.selected_key();
        let found = saved.selected.and_then(|key| self.index_of(key));
        self.selected = found.unwrap_or(saved.index.min(last));
        self.ring = (Spring::rest(0.0), Spring::rest(0.0));
        self.pulse = Pulse::None;
        self.pending_scroll = None;
        match self.layout(now) {
            Some(layout) => {
                let anchored = saved.anchor.and_then(|(key, offset)| Some((self.index_of(key)?, offset)));
                let goal = match anchored {
                    Some((album, offset)) => layout.row_top(layout.row_of(album), false) - offset,
                    None => saved.scroll,
                };
                self.scroll = ScrollMotion::Spring(Spring::rest(goal.clamp(0.0, layout.max_scroll(false))));
                self.restored_row = anchored.map(|(album, offset)| (album, offset, self.scroll.target()));
                // The tile is gone: the view comes back where it was, and moves only as
                // far as it takes to show the tile that took its place.
                self.reveal_pending = found.is_none();
            }
            // Not laid out yet: the first layout puts the scroll back.
            None => {
                self.pending_scroll = found.map(|_| saved.scroll);
                self.reveal_pending = true;
            }
        }
        if let Some(key) = self.selected_key()
            && Some(key) != previous
        {
            self.events.push(GridEvent::Selected(key));
        }
    }

    fn restore_covers(&mut self, covers: &[(AlbumKey, Cover)]) {
        for (key, saved) in covers {
            if self.wants_cover(*key)
                && let std::collections::hash_map::Entry::Vacant(slot) = self.covers.entry(*key)
            {
                let cover = slot.insert(saved.clone());
                if let Some(&index) = self.index.get(key) {
                    cover.restore_colors(&mut self.albums[index]);
                }
            }
        }
    }

    fn group_colors(&self, mut details: GroupDetails) -> GroupDetails {
        for album in &mut details.albums {
            if !album.missing_cover
                && let Some(cover) = self.covers.get(&album.key)
                && !cover.reloading
                && let Some(colors) = cover.colors
            {
                album.colors = colors.measured;
            }
        }
        details
    }

    /// A rescan can change an image without moving the tile. Also drop copies
    /// that would otherwise come back when a filter clears or a tab reopens.
    pub fn retain_covers(&mut self, change: impl Fn(AlbumKey) -> CoverChange) {
        self.covers.retain(|key, cover| match change(*key) {
            CoverChange::Keep => true,
            CoverChange::Reload => {
                cover.reloading = true;
                true
            }
            CoverChange::Remove => false,
        });
        if let Some((key, image)) = self.large_cover.take() {
            match change(key) {
                CoverChange::Keep => self.large_cover = Some((key, image)),
                CoverChange::Reload => {
                    self.covers.entry(key).or_insert(Cover { image, colors: None, since: None, reloading: true });
                }
                CoverChange::Remove => {}
            }
        }
        let keep = |key| change(key) == CoverChange::Keep;
        self.departing.covers.retain(|key, _| keep(*key));
        if let Some(last) = &mut self.departing.panel {
            last.art.retain(|key, _| keep(*key));
        }
        for saved in self.remembered.iter_mut().map(|(_, view)| view).chain(&mut self.before_filter) {
            saved.on_screen = saved.covers.iter().take(saved.on_screen).filter(|(key, _)| keep(*key)).count();
            saved.covers.retain(|(key, _)| keep(*key));
        }
        // A tile without any picture yet may have gained its first one.
        self.report_range_again();
    }

    /// Lets go of the images the views that are not shown remember, for artist pictures
    /// that have been switched off: those views would bring them back.
    pub fn forget_remembered_covers(&mut self) {
        self.departing.covers.clear();
        if let Some(last) = &mut self.departing.panel {
            last.art.clear();
        }
        for remembered in self.remembered.iter_mut().map(|(_, view)| view).chain(&mut self.before_filter) {
            remembered.covers.clear();
            remembered.on_screen = 0;
        }
    }

    /// Selects the first tile and shows the top of the grid at once, without an
    /// animation: for a list that has been replaced by another, such as a new filter.
    pub fn jump_to_first(&mut self, now: Time) -> bool {
        let previous = self.selected_key();
        self.selected = 0;
        self.ring = (Spring::rest(0.0), Spring::rest(0.0));
        let top = match (self.layout(now), self.open_index()) {
            (Some(layout), Some(open)) if layout.row_of(open) == 0 => {
                Self::scroll_for_open_row(&layout, 0, 0.0).min(layout.row_top(0, true))
            }
            _ => 0.0,
        };
        self.scroll = ScrollMotion::Spring(Spring::rest(top));
        if let Some(key) = self.selected_key()
            && Some(key) != previous
        {
            self.events.push(GridEvent::Selected(key));
        }
        true
    }

    pub fn set_metrics(&mut self, metrics: GridMetrics) {
        self.metrics = metrics;
        for group in self.panels.iter_mut().filter_map(Panel::group_mut) {
            group.aim = metrics.cover;
        }
        // A group can change its own column count even if the outer grid
        // does not. Never pull a hidden cursor back after manual scrolling.
        self.reveal_pending |= self.selection_on_screen && self.focus() != GridFocus::Tiles;
    }

    pub fn set_playing(&mut self, key: Option<AlbumKey>, group: Option<AlbumKey>) -> bool {
        let changed = self.playing != key || self.playing_group != group;
        self.playing = key;
        self.playing_group = group;
        changed
    }

    pub fn update_playing_titles(&mut self, plain: Rgba, accent: Rgba, clock: &Clock, now: Time) -> bool {
        let playing = [self.playing, self.playing_group];
        self.playing_titles.retain(|key, fade| {
            if playing.contains(&Some(*key)) {
                return true;
            }
            fade.fade_to(plain, clock, now, Motion::PLAYING_TITLE);
            fade.is_animating(now)
        });
        for key in playing.into_iter().flatten() {
            self.playing_titles.entry(key).or_insert_with(|| ColorFade::new(plain)).fade_to(
                accent,
                clock,
                now,
                Motion::PLAYING_TITLE,
            );
        }
        self.playing_titles.values().any(|fade| fade.is_animating(now))
    }

    pub fn title_color(&self, key: AlbumKey, plain: Rgba, now: Time) -> Rgba {
        self.playing_titles.get(&key).map_or(plain, |fade| fade.at(now))
    }

    pub fn set_playing_track(&mut self, key: AlbumKey, track: Option<usize>) -> bool {
        let mut changed = false;
        for body in self.panels.iter_mut().filter_map(Panel::album_body_mut).filter(|body| body.key == key) {
            changed |= body.details.playing != track;
            body.details.playing = track;
        }
        changed
    }

    pub fn set_colors(&mut self, key: AlbumKey, colors: CoverColors) -> bool {
        let mut changed = false;
        if let Some(index) = self.index_of(key) {
            let album = &mut self.albums[index];
            changed |= album.colors != colors;
            album.colors = colors;
        }
        for group in self.panels.iter_mut().filter_map(Panel::group_mut) {
            for album in group.details.albums.iter_mut().filter(|album| album.key == key) {
                changed |= album.colors != colors;
                album.colors = colors;
            }
        }
        changed
    }

    pub fn has_cover(&self, key: AlbumKey) -> bool {
        self.covers.get(&key).is_some_and(|cover| !cover.reloading)
    }

    /// Gives an album its cover. The same image again changes nothing; a new one
    /// replaces the old, which is freed once nothing else holds it.
    pub fn set_cover(&mut self, key: AlbumKey, image: Arc<RenderImage>, since: Option<Time>) -> bool {
        self.set_thumbnail(key, image, since, None)
    }

    pub fn set_thumbnail(
        &mut self,
        key: AlbumKey,
        image: Arc<RenderImage>,
        since: Option<Time>,
        colors: Option<CoverColors>,
    ) -> bool {
        if !self.wants_cover(key) {
            return false;
        }
        let colors = colors.map(|measured| ThumbnailColors {
            measured,
            listed: self.index_of(key).map(|index| self.albums[index].colors),
        });
        let recolored = colors.is_some_and(|colors| self.set_colors(key, colors.measured));
        // A cover already shown is only swapped: it does not fade in again.
        let since = match self.covers.get_mut(&key) {
            Some(cover) if !cover.reloading && Arc::ptr_eq(&cover.image, &image) => {
                if cover.colors.is_none() || recolored {
                    cover.colors = colors;
                }
                return recolored;
            }
            Some(cover) => cover.since,
            None => since,
        };
        self.outgoing.remove(&key);
        self.covers.insert(key, Cover { image, colors, since, reloading: false });
        true
    }

    /// Keep the last few screens ready when scrolling back. Bound the reserve
    /// by pixel bytes as portraits can be much larger than album thumbnails.
    /// Closing panels and moving tiles still draw their old covers.
    pub fn trim_covers(&mut self, nearby: &[AlbumKey], playing: Option<AlbumKey>) -> bool {
        const SPARE: usize = 32;
        if self.covers.len() <= SPARE
            || self.panels.iter().any(|panel| panel.closing)
            || (!self.filtering_tiles && !self.reflow_from.is_empty())
        {
            return false;
        }
        let mut keep: HashSet<_> = nearby.iter().copied().chain(playing).collect();
        if self.covers.keys().filter(|key| !keep.contains(key)).nth(SPARE).is_none() {
            return false;
        }
        // Only reuse images that made it onto the screen. A large prefetch
        // or a change of zoom should not displace the most recent rows.
        let mut bytes = self.remembered_limit.saturating_mul(3).min(64 << 20);
        for key in self.recent_covers.iter().rev() {
            if keep.contains(key) {
                continue;
            }
            if let Some(cover) = self.covers.get(key)
                && !cover.reloading
                && let Some(left) = bytes.checked_sub(image_bytes(&cover.image))
            {
                bytes = left;
                keep.insert(*key);
            }
        }
        let count = self.covers.len();
        self.covers.retain(|key, _| keep.contains(key));
        count != self.covers.len()
    }

    pub fn release_cover(&mut self, key: AlbumKey) -> bool {
        self.covers.remove(&key).is_some()
    }

    pub fn hide_artist_pictures(&mut self, now: Time) {
        self.covers.retain(|key, cover| {
            let Some(&index) = self.index.get(key) else { return true };
            if self.ranges.as_ref().is_some_and(|ranges| ranges.0.contains(&index)) {
                self.outgoing.insert(
                    *key,
                    OutgoingPicture {
                        image: cover.image.clone(),
                        opacity: Motion::COVER.easing.apply(cover.opacity(now)),
                        fade_at: now.after(1.0),
                    },
                );
            }
            false
        });
    }

    /// Makes the next frame report the tiles on screen and nearby again, though they
    /// have not changed, so that the owner asks for their covers anew.
    pub fn report_range_again(&mut self) -> bool {
        self.ranges = None;
        true
    }

    fn accepts_large_cover(&self, key: AlbumKey) -> bool {
        self.index.contains_key(&key) || self.open_panel().and_then(Panel::album_body).is_some_and(|b| b.key == key)
    }

    pub fn set_large_cover(&mut self, key: AlbumKey, image: Arc<RenderImage>) -> bool {
        if !self.accepts_large_cover(key) {
            return false;
        }
        self.large_cover = Some((key, image));
        true
    }

    // ---- selection and scrolling ---------------------------------------------------

    /// Selects an album and brings it into view.
    pub fn select(&mut self, album: usize, clock: &Clock, now: Time) -> bool {
        let Some(last) = self.albums.len().checked_sub(1) else { return false };
        let album = album.min(last);
        if album == self.selected {
            return false;
        }
        // A step of the cursor is no landing: a pulse still to come is dropped.
        self.pulse = Pulse::None;
        if let Some(layout) = self.layout(now) {
            // Send the ring after the selection: put it back where it was and let it
            // travel. A jump across more than a screen is not worth watching.
            let (old_x, old_y) =
                (layout.column_left(self.selected % layout.cols), layout.row_top(layout.row_of(self.selected), false));
            let (new_x, new_y) = (layout.column_left(album % layout.cols), layout.row_top(layout.row_of(album), false));
            let jump = clock.reduce_motion() || (old_y - new_y).abs() > layout.height;
            if jump {
                self.ring.0.snap(0.0);
                self.ring.1.snap(0.0);
            } else {
                // The cursor can settle without another grid layout.
                // Resume from the displayed endpoint on a reversal.
                self.ring.0.settle(now);
                self.ring.1.settle(now);
                self.ring.0.displace(now, old_x - new_x, Spring::RING);
                self.ring.1.displace(now, old_y - new_y, Spring::RING);
            }
            self.selected = album;
            if let Some(goal) = layout.scroll_to_reveal(layout.row_of(album), self.scroll.target()) {
                if jump || old_y == new_y {
                    self.spring_scroll_to(goal, clock, now);
                } else {
                    self.scroll_origin = goal;
                    // At the fastest repeat rates leave part of the outline on screen.
                    let limit = (layout.scrolloff() - layout.metrics.pad_top).max(0.) + layout.cover * 0.7;
                    self.scroll.follow_tiles(goal, limit, now);
                }
            }
        } else {
            self.selected = album;
            self.reveal_pending = true;
        }
        self.events.push(GridEvent::Selected(self.albums[album].key));
        true
    }

    /// Selects an album and scrolls so that its row is at the top of the view, as far
    /// as the content allows: for jumps to the start of a letter.
    pub fn select_at_top(&mut self, album: usize, clock: &Clock, now: Time) -> bool {
        let Some(last) = self.albums.len().checked_sub(1) else { return false };
        let album = album.min(last);
        let Some(layout) = self.layout(now) else {
            return self.focus_tile(album, clock, now);
        };
        self.focus = GridFocus::Tiles;
        if album != self.selected {
            // The ring jumps with the view instead of flying across it.
            self.ring = (Spring::rest(0.0), Spring::rest(0.0));
            self.selected = album;
            self.events.push(GridEvent::Selected(self.albums[album].key));
        }
        let goal =
            (layout.row_top(layout.row_of(album), true) - self.metrics.pad_top).clamp(0.0, layout.max_scroll(true));
        self.spring_scroll_to(goal, clock, now);
        true
    }

    /// Shows the grid scrolled `offset` down at once, as it was left: now if it is laid
    /// out (and its panels have come to rest), else at its first layout.
    pub fn restore_scroll(&mut self, offset: f32, now: Time) -> bool {
        self.land_pending = false;
        self.pending_scroll = None;
        let offset = if offset.is_finite() { offset.max(0.0) } else { 0.0 };
        match self.layout(now) {
            Some(layout) if !self.reveal_pending => {
                self.scroll = ScrollMotion::Spring(Spring::rest(offset.min(layout.max_scroll(true))));
            }
            _ => self.pending_scroll = Some(offset),
        }
        true
    }

    /// How far the grid is scrolled, or will be once it comes to rest.
    pub fn scroll_offset(&self) -> f32 {
        self.pending_scroll.unwrap_or_else(|| self.scroll.target())
    }

    /// Scrolls so that the row of an album is at the top, without selecting it.
    pub fn scroll_to(&mut self, album: usize, clock: &Clock, now: Time) -> bool {
        let Some(layout) = self.layout(now) else { return false };
        let row = layout.row_of(album.min(self.albums.len().saturating_sub(1)));
        let goal = (layout.row_top(row, true) - self.metrics.pad_top).clamp(0.0, layout.max_scroll(true));
        self.spring_scroll_to(goal, clock, now);
        true
    }

    pub fn scroll_by(&mut self, delta: ScrollDelta, clock: &Clock, now: Time) -> bool {
        let Some(layout) = self.layout(now) else { return false };
        let max = layout.max_scroll(true);
        match delta {
            // Trackpads report pixels, with the system's own momentum: follow them 1:1.
            ScrollDelta::Pixels(delta) => {
                let goal = (self.scroll.value(now) - f32::from(delta.y)).clamp(0.0, max);
                self.scroll = ScrollMotion::Spring(Spring::rest(goal));
            }
            // Wheel notches are coarse: glide to the new position.
            ScrollDelta::Lines(delta) => {
                let goal = (self.scroll.target() - delta.y * WHEEL_LINE).clamp(0.0, max);
                self.spring_scroll_to(goal, clock, now);
            }
        }
        true
    }

    pub fn move_by_rows(&mut self, rows: isize, clock: &Clock, now: Time) -> bool {
        layout::move_rows(self.selected, rows, self.cols, self.albums.len())
            .is_some_and(|target| self.select(target, clock, now))
    }

    pub fn half_page(&self) -> isize {
        (self.page() / 2).max(1)
    }

    /// The rows a page moves: as many as fit the viewport.
    pub fn page(&self) -> isize {
        let pitch = self.layout(Time(0.0)).map_or(1.0, |layout| layout.row_pitch());
        ((self.viewport.1 / pitch).floor() as isize).max(1)
    }

    // ---- the cursor inside the open panel ------------------------------------------

    /// Where the keyboard cursor is, as far as the open panel allows.
    pub fn focus(&self) -> GridFocus {
        let Some(panel) = self.open_panel() else { return GridFocus::Tiles };
        match self.focus {
            GridFocus::Tracks if panel.album_body().is_some_and(|body| !body.details.tracks.is_empty()) => {
                GridFocus::Tracks
            }
            GridFocus::Meta if panel.album_body().is_some_and(|body| !body.meta_stops().is_empty()) => GridFocus::Meta,
            GridFocus::Strip if panel.group().is_some_and(|group| !group.details.albums.is_empty()) => GridFocus::Strip,
            _ => GridFocus::Tiles,
        }
    }

    pub(super) fn saved_cursor(&self) -> GridCursor {
        match self.focus() {
            GridFocus::Tiles => None,
            GridFocus::Strip => self.strip_selection().map(GridCursor::Strip),
            GridFocus::Meta => self.open_panel().and_then(Panel::album_body).map(|body| GridCursor::Meta(body.link)),
            GridFocus::Tracks => self.track_cursor().map(|(_, index)| GridCursor::Track(index)),
        }
        .unwrap_or(GridCursor::Tiles)
    }

    pub(super) fn restore_cursor(&mut self, cursor: GridCursor, clock: &Clock, now: Time) -> bool {
        let restored = match cursor {
            GridCursor::Tiles => false,
            GridCursor::Strip(key) => {
                let index = self
                    .open_panel()
                    .and_then(Panel::group)
                    .and_then(|group| group.details.albums.iter().position(|album| album.key == key));
                index.is_some_and(|index| self.select_in_group(index, clock, now))
            }
            GridCursor::Meta(link) => {
                if let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) {
                    body.link = link;
                }
                self.enter_meta(clock, now)
            }
            GridCursor::Track(track) => self.put_track_cursor(track, clock, now),
        };
        restored || self.focus_tile(self.selected, clock, now)
    }

    /// The album whose tracks the cursor walks and the track under it, if the album
    /// has tracks.
    pub fn track_cursor(&self) -> Option<(AlbumKey, usize)> {
        let body = self.open_panel()?.album_body()?;
        (!body.details.tracks.is_empty()).then_some((body.key, body.cursor))
    }

    /// The album of the open group under the cursor of its row.
    pub fn strip_selection(&self) -> Option<AlbumKey> {
        let group = self.open_panel()?.group()?;
        group.details.albums.get(group.selected).map(|album| album.key)
    }

    /// The album whose line under the title the cursor is on, and the stop under it.
    pub fn meta_cursor(&self) -> Option<(AlbumKey, MetaStop)> {
        let body = self.open_panel()?.album_body()?;
        Some((body.key, *body.meta_stops().get(body.link)?))
    }

    /// Half the track lines that fit the viewport, for paging through a long album.
    pub fn half_track_page(&self) -> isize {
        let (height, pitch) = self
            .open_panel()
            .and_then(|p| p.album_frame(self.panel_width()))
            .filter(|(_, g)| g.playlist)
            .map_or((self.viewport.1, panel::LINE), |(_, g)| (self.viewport.1 - g.list_top(), g.pitch));
        ((height / pitch / 2.0).floor() as isize).max(1)
    }

    /// Moves the cursor of the open album by `delta` tracks, stopping at the first
    /// and the last, and scrolls it into view.
    pub fn move_track_cursor(&mut self, delta: isize, clock: &Clock, now: Time) -> bool {
        let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
        let Some(last) = body.details.tracks.len().checked_sub(1) else { return false };
        let dismissed = std::mem::take(&mut body.notes_open);
        let target = (body.cursor as isize).saturating_add(delta).clamp(0, last as isize) as usize;
        if target == body.cursor && !dismissed {
            return false;
        }
        let previous = body.cursor_line();
        body.cursor = target;
        self.follow_track_cursor(previous, clock, now);
        true
    }

    /// Scrolls so that a band of the open panel (from `top`, `height` high, in the
    /// panel's coordinates) is in view, with `margin` of room around it.
    fn reveal_in_panel(&mut self, top: f32, height: f32, margin: f32, clock: &Clock, now: Time) {
        let (Some(layout), Some(panel)) = (self.layout(now), self.open_panel()) else { return };
        let top = layout.panel_top(layout.row_of(panel.album), true) + top;
        let (current, clear) = (self.scroll.target(), layout.clear_height());
        let goal = if top - margin < current {
            top - margin
        } else if top + height + margin > current + clear {
            top + height + margin - clear
        } else {
            return;
        };
        let stiffness = match self.focus() {
            GridFocus::Tracks | GridFocus::Strip => Spring::RING,
            GridFocus::Meta | GridFocus::Tiles => Spring::SCROLL,
        };
        self.spring_scroll_with(goal.clamp(0.0, layout.max_scroll(true)), clock, now, stiffness);
    }

    /// Scrolls so that the cursor line of the open album is in view, with a line of
    /// room around it.
    fn reveal_track_cursor(&mut self, clock: &Clock, now: Time) {
        self.follow_track_cursor(None, clock, now);
    }

    fn follow_track_cursor(&mut self, previous: Option<usize>, clock: &Clock, now: Time) {
        let moving = self.track_ring.take();
        let width = self.panel_width();
        let Some(panel) = self.open_panel() else { return };
        let (Some(body), Some((album_top, geometry))) = (panel.album_body(), panel.album_frame(width)) else {
            return;
        };
        let Some(line) = body.cursor_line() else { return };
        let (column, row) = geometry.place(line);
        let top = album_top + geometry.list_top() + row as f32 * geometry.pitch;
        let Some(layout) = self.layout(now) else { return };
        let panel_top = layout.panel_top(layout.row_of(panel.album), true);
        let travel = (layout.clear_height() - geometry.list_top() - geometry.pitch).max(0.0);
        let (margin, stiffness) = if geometry.playlist {
            Spring::list_follow(geometry.pitch, travel)
        } else {
            (geometry.pitch, Spring::RING)
        };
        // Use the row distance, including disc separators. Crossing columns
        // or entering the panel still uses the transition between shapes.
        if !clock.reduce_motion()
            && let Some((old_column, old_row)) = previous.map(|line| geometry.place(line))
            && column == old_column
        {
            let distance = (old_row as f32 - row as f32) * geometry.pitch;
            if distance.abs() <= layout.clear_height() {
                let mut ring = moving.unwrap_or_else(|| Spring::rest(0.0));
                ring.displace(now, distance, stiffness);
                self.track_ring = Some(ring);
            }
        }
        if !geometry.playlist {
            self.reveal_in_panel(top, geometry.pitch, margin, clock, now);
            return;
        }
        let upper = panel_top + top - geometry.list_top();
        let lower = upper - travel;
        let goal = self.scroll.target().max(lower + margin).min(upper - margin).clamp(0.0, layout.max_scroll(true));
        if goal != self.scroll.target() {
            self.spring_scroll_with(goal, clock, now, stiffness);
        }
        // Counted jumps and bursts can still outrun the visible area.
        if let ScrollMotion::Spring(spring) = &mut self.scroll {
            let current = spring.value(now);
            let bounded = current.clamp(lower, upper);
            if bounded != current {
                spring.displace(now, bounded - current, stiffness);
                if let Some(ring) = &mut self.track_ring {
                    ring.displace(now, bounded - current, stiffness);
                }
            }
        }
    }

    /// Scrolls so that the title and its line of the open album are in view.
    fn reveal_meta(&mut self, clock: &Clock, now: Time) {
        let width = self.panel_width();
        let Some((album_top, _)) = self.open_panel().and_then(|panel| panel.album_frame(width)) else { return };
        self.reveal_in_panel(album_top, panel::PAD + panel::TITLE + panel::META, panel::LINE, clock, now);
    }

    /// Scrolls so that the selected album of the open group is in view.
    fn reveal_strip(&mut self, clock: &Clock, now: Time) {
        let width = self.panel_width();
        let Some(group) = self.open_panel().and_then(Panel::group) else { return };
        let geometry = group.geometry(width);
        let top = geometry.row_top(geometry.row_of(group.selected));
        self.reveal_in_panel(top, geometry.cell, panel::PAD, clock, now);
    }

    /// The open group's layout and the album selected among its albums.
    pub(super) fn group_cursor(&self) -> Option<(GroupGeometry, usize)> {
        let group = self.open_panel()?.group()?;
        Some((group.geometry(self.panel_width()), group.selected))
    }

    /// Puts the cursor on album `index` of the open group and brings it into view.
    pub(super) fn select_in_group(&mut self, index: usize, clock: &Clock, now: Time) -> bool {
        let animate = self.focus() == GridFocus::Strip && !clock.reduce_motion();
        let width = self.panel_width();
        let Some(group) = self.open_panel_mut().and_then(Panel::group_mut) else { return false };
        if index >= group.details.albums.len() {
            return false;
        }
        let geometry = group.geometry(width);
        let top = geometry.row_top(geometry.row_of(index));
        if !animate {
            group.ring.0.snap(0.0);
            group.ring.1.snap(0.0);
        } else if index != group.selected {
            // Cancel the change in anchor while keeping the ring's current speed.
            let dx = geometry.cell_left(group.selected) - geometry.cell_left(index);
            let dy = geometry.row_top(geometry.row_of(group.selected)) - top;
            group.ring.0.displace(now, dx, Spring::RING);
            group.ring.1.displace(now, dy, Spring::RING);
        }
        group.selected = index;
        group.entered = true;
        self.focus = GridFocus::Strip;
        self.reveal_in_panel(top, geometry.cell, panel::PAD, clock, now);
        true
    }

    /// The column of the opened album's track list under album `index` of the open
    /// group, as the cursor comes into the list from that album's row.
    fn card_column_under(&self, index: usize) -> usize {
        let Some((geometry, _)) = self.group_cursor() else { return 0 };
        let Some(card) = geometry.album else { return 0 };
        let place = (index % geometry.cols) as f32 + 0.5;
        ((place / geometry.cols as f32 * card.columns as f32) as usize).min(card.columns.saturating_sub(1))
    }

    /// From the bottom of the opened album's card to the row of albums below it.
    fn strip_below_card(&mut self, clock: &Clock, now: Time) -> bool {
        let Some(group) = self.open_panel().and_then(Panel::group) else { return false };
        let Some((open, _)) = group.open else { return false };
        let below = group.geometry(self.panel_width()).step_rows(open, 1);
        below.is_some_and(|below| self.select_in_group(below, clock, now))
    }

    /// From the row of tiles below an open group up into its panel: the opened
    /// album's tracks when its card ends the panel, else the last row of albums.
    fn enter_group_from_below(&mut self, clock: &Clock, now: Time) -> bool {
        let Some((geometry, _)) = self.group_cursor() else { return false };
        let Some(last_row) = geometry.rows.checked_sub(1) else { return false };
        if geometry.open_row == Some(last_row) && geometry.album.is_some() {
            let open = self.open_panel().and_then(Panel::group).and_then(|group| group.open.as_ref().map(|(i, _)| *i));
            let column = open.map_or(0, |open| self.card_column_under(open));
            if self.enter_tracks_in(column, true, clock, now) {
                return true;
            }
        }
        let cols = self.cols.max(1);
        let place = (self.selected % cols) as f32 + 0.5;
        let column = ((place / cols as f32 * geometry.cols as f32) as usize).min(geometry.cols - 1);
        self.select_in_group((last_row * geometry.cols + column).min(geometry.count - 1), clock, now)
    }

    /// A deliberate scroll can leave the cursor on another screen. Use the
    /// destination of an in-progress keyboard move so fast navigation still
    /// works. A large cover need only show its middle to be identifiable.
    pub fn reveal_hidden_cursor(&mut self, clock: &Clock, now: Time) -> bool {
        // The notes can hide the track even when its row is in the viewport.
        // The first shortcut uncovers it. A fresh press acts on that track.
        if self.in_tracks() && self.close_panel_notes() {
            self.reveal_track_cursor(clock, now);
            return true;
        }
        if self.albums.is_empty() {
            return false;
        }
        let Some(layout) = self.layout(now) else { return false };
        let current = self.scroll.target();
        let (top, height) = self
            .cursor_band(&layout)
            .unwrap_or_else(|| (layout.row_top(layout.row_of(self.selected), true), layout.cover));
        let center = top + height * 0.5 - current;
        if self.focus() == GridFocus::Tracks
            && let Some((_, geometry)) = self.open_panel().and_then(|p| p.album_frame(self.panel_width()))
            && geometry.playlist
            && center < geometry.list_top()
        {
            self.reveal_track_cursor(clock, now);
            return true;
        }
        if (0.0..=layout.clear_height()).contains(&center) {
            return false;
        }
        // In a short window the panel header identifies the selected
        // album even when most of its cover has scrolled above the grid.
        if self.focus() == GridFocus::Tiles && self.open_index() == Some(self.selected) {
            let header = layout.panel_top(layout.row_of(self.selected), true) + panel::PAD - current;
            if header >= 0.0 && header + panel::TITLE <= layout.clear_height() {
                return false;
            }
        }
        let Some(goal) = self.jump_goal(&layout, current) else { return false };
        self.spring_scroll_to(goal, clock, now);
        self.pulse = Pulse::AfterScroll;
        true
    }

    /// Scrolls so that the keyboard cursor is in view, wherever it is.
    pub fn reveal_cursor(&mut self, clock: &Clock, now: Time) -> bool {
        match self.focus() {
            GridFocus::Tiles => {
                let Some(layout) = self.layout(now) else { return false };
                if let Some(goal) = layout.scroll_to_reveal(layout.row_of(self.selected), self.scroll.target()) {
                    self.spring_scroll_to(goal, clock, now);
                }
            }
            GridFocus::Strip => self.reveal_strip(clock, now),
            GridFocus::Meta => self.reveal_meta(clock, now),
            GridFocus::Tracks => self.reveal_track_cursor(clock, now),
        }
        true
    }

    /// The cursor landed here after a jump (`gp`, a link, a search result, a place come
    /// back to): places the view by [`GridLayout::scroll_for_jump`] unless `keep_scroll`
    /// (a place come back to with its own scroll), and once the view is at rest the
    /// ring pulses once to show where the cursor is. Steps of the cursor do neither.
    pub fn land(&mut self, keep_scroll: bool, clock: &Clock, now: Time) -> bool {
        if self.albums.is_empty() {
            return false;
        }
        // The ring arrives with the view rather than flying across it.
        self.ring = (Spring::rest(0.0), Spring::rest(0.0));
        self.pulse = Pulse::AfterScroll;
        if keep_scroll {
            return true;
        }
        self.pending_scroll = None;
        match self.layout(now) {
            Some(layout) if !self.reveal_pending => {
                if let Some(goal) = self.jump_goal(&layout, self.scroll.target()) {
                    self.spring_scroll_to(goal, clock, now);
                }
            }
            _ => self.land_pending = true,
        }
        true
    }

    /// Where a jump to the cursor puts the view in `layout`, from `current`.
    fn jump_goal(&self, layout: &GridLayout, current: f32) -> Option<f32> {
        let row = layout.row_of(self.selected);
        let panel = self.open_panel().is_some_and(|panel| layout.row_of(panel.album) == row);
        layout.scroll_for_jump(row, panel, self.cursor_band(layout), current)
    }

    /// The band of the keyboard cursor inside the open panel, in content coordinates
    /// at rest: the track line, the line under the title or the row of a group's
    /// albums. `None` while the cursor is on the tiles.
    pub(super) fn cursor_band(&self, layout: &GridLayout) -> Option<(f32, f32)> {
        let width = self.panel_width();
        let panel = self.open_panel()?;
        let panel_top = layout.panel_top(layout.row_of(panel.album), true);
        let (top, height) = match self.focus() {
            GridFocus::Tiles => return None,
            GridFocus::Tracks => {
                let (body, (album_top, geometry)) = (panel.album_body()?, panel.album_frame(width)?);
                let (_, row) = geometry.place(body.cursor_line()?);
                (album_top + geometry.list_top() + row as f32 * geometry.pitch, geometry.pitch)
            }
            GridFocus::Meta => {
                let (album_top, _) = panel.album_frame(width)?;
                (album_top, panel::PAD + panel::TITLE + panel::META)
            }
            GridFocus::Strip => {
                let group = panel.group()?;
                let geometry = group.geometry(width);
                (geometry.row_top(geometry.row_of(group.selected)), geometry.cell)
            }
        };
        Some((panel_top + top, height))
    }

    /// How far the ring's pulse after a jump is, from 0 (at rest) up to 1 and back.
    pub fn ring_pulse(&self, now: Time) -> f32 {
        match self.pulse {
            Pulse::Since(start) => pulse_level(start, now),
            _ => 0.0,
        }
    }

    /// Start the pulse only after both scrolling and the panels settle.
    fn follow_pulse(&mut self, now: Time) -> Option<Time> {
        if self.pulse == Pulse::AfterScroll
            && !self.scroll.moving(now)
            && self.panels.iter().all(|panel| panel.progress.done(now))
        {
            self.pulse = Pulse::Since(now);
        }
        let Pulse::Since(start) = self.pulse else { return None };
        if pulse_running(start, now) {
            Some(start)
        } else {
            self.pulse = Pulse::None;
            None
        }
    }

    /// Puts the cursor on a track of the open album, if there is one.
    pub fn put_track_cursor(&mut self, track: usize, clock: &Clock, now: Time) -> bool {
        self.close_panel_notes();
        self.enter_tracks(track, clock, now)
    }

    // ---- moving the cursor in space ------------------------------------------------

    /// Whether the keyboard cursor is in the track list of an open album.
    pub fn in_tracks(&self) -> bool {
        self.focus() == GridFocus::Tracks
    }

    /// Moves the keyboard cursor one step, across the covers and into and out of the
    /// open panel as things lie on screen. Returns whether it moved: `false` means it
    /// stands at the edge of the grid in that direction.
    pub fn step(&mut self, step: GridStep, clock: &Clock, now: Time) -> bool {
        let dismissed = self.close_panel_notes();
        let moved = match step {
            GridStep::Down => self.step_down(clock, now),
            GridStep::Up => self.step_up(clock, now),
            GridStep::Left => self.step_sideways(-1, clock, now),
            GridStep::Right => self.step_sideways(1, clock, now),
        };
        moved || dismissed
    }

    /// Puts the cursor in the open album's track list, on `track`.
    fn enter_tracks(&mut self, track: usize, clock: &Clock, now: Time) -> bool {
        let stepping = self.in_tracks();
        let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
        if body.details.tracks.is_empty() {
            return false;
        }
        let previous = if stepping { body.cursor_line() } else { None };
        body.cursor = track.min(body.details.tracks.len() - 1);
        self.focus = GridFocus::Tracks;
        self.follow_track_cursor(previous, clock, now);
        true
    }

    /// The column of the open album's track list under the selected tile, as the
    /// cursor comes down or up into the list: the list's columns share the grid's
    /// width the way the tiles do.
    fn track_column_under_cursor(&self) -> usize {
        let width = self.panel_width();
        let Some((_, geometry)) = self.open_panel().and_then(|panel| panel.album_frame(width)) else { return 0 };
        let cols = self.cols.max(1);
        let place = (self.selected % cols) as f32 + 0.5;
        ((place / cols as f32 * geometry.columns as f32) as usize).min(geometry.columns.saturating_sub(1))
    }

    /// Puts the cursor in the open album's track list: on its first track coming from
    /// above, whatever the column, and on the last track of the column under the
    /// selected tile coming from below.
    fn enter_tracks_column(&mut self, from_below: bool, clock: &Clock, now: Time) -> bool {
        let column = if from_below { self.track_column_under_cursor() } else { 0 };
        self.enter_tracks_in(column, from_below, clock, now)
    }

    /// Puts the cursor in column `column` of the open album's track list: on its first
    /// track, or on its last one `from_below`.
    fn enter_tracks_in(&mut self, column: usize, from_below: bool, clock: &Clock, now: Time) -> bool {
        let width = self.panel_width();
        let Some(panel) = self.open_panel() else { return false };
        let (Some(body), Some((_, geometry))) = (panel.album_body(), panel.album_frame(width)) else { return false };
        let lines = &body.lines[geometry.column(column)];
        let track = |line: &PanelLine| match line {
            PanelLine::Track(track) => Some(*track),
            PanelLine::Disc(_) => None,
        };
        let found = if from_below { lines.iter().rev().find_map(track) } else { lines.iter().find_map(track) };
        // An empty column (a short album) falls back to the list's own ends.
        let fallback = if from_below { body.details.tracks.len().checked_sub(1) } else { Some(0) };
        match found.or(fallback) {
            Some(track) => self.enter_tracks(track, clock, now),
            None => false,
        }
    }

    /// The track above (`-1`) or below (`1`) the cursor in its column of the track
    /// list, if there is one.
    fn track_in_column(&self, delta: isize) -> Option<usize> {
        let width = self.panel_width();
        let panel = self.open_panel()?;
        let (body, (_, geometry)) = (panel.album_body()?, panel.album_frame(width)?);
        let line = body.cursor_line()?;
        let (column, _) = geometry.place(line);
        let lines = geometry.column(column);
        let track = |line: &PanelLine| match line {
            PanelLine::Track(track) => Some(*track),
            PanelLine::Disc(_) => None,
        };
        if delta < 0 {
            body.lines[lines.start..line].iter().rev().find_map(track)
        } else {
            body.lines[line + 1..lines.end].iter().find_map(track)
        }
    }

    /// Puts the cursor among the albums of the open group: on the opened one, or the
    /// one selected last.
    fn enter_strip(&mut self, clock: &Clock, now: Time) -> bool {
        let Some(group) = self.open_panel().and_then(Panel::group) else { return false };
        let Some(last) = group.details.albums.len().checked_sub(1) else { return false };
        let target = group.open.as_ref().map_or(group.selected, |(open, _)| *open).min(last);
        self.select_in_group(target, clock, now)
    }

    /// Puts the cursor on the links under the open album's title.
    fn enter_meta(&mut self, clock: &Clock, now: Time) -> bool {
        let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
        let links = body.meta_stops().len();
        if links == 0 {
            return false;
        }
        body.link = body.link.min(links - 1);
        self.focus = GridFocus::Meta;
        self.reveal_meta(clock, now);
        true
    }

    /// Takes the cursor up out of the panel, to the open tile's row: on the tile in the
    /// selected tile's column, so that the next step up goes on through the grid.
    fn leave_panel(&mut self, clock: &Clock, now: Time) {
        self.focus = GridFocus::Tiles;
        let cols = self.cols.max(1);
        if let Some(album) = self.open_index() {
            let row_start = album / cols * cols;
            let target = (row_start + self.selected % cols).min(self.albums.len().saturating_sub(1));
            if target != self.selected {
                self.select(target, clock, now);
                return;
            }
        }
        if let Some(layout) = self.layout(now)
            && let Some(goal) = layout.scroll_to_reveal(layout.row_of(self.selected), self.scroll.target())
        {
            self.spring_scroll_to(goal, clock, now);
        }
    }

    /// From the bottom of the open panel to the cover below the selected one.
    fn leave_panel_down(&mut self, clock: &Clock, now: Time) -> bool {
        let cols = self.cols.max(1);
        let Some(album) = self.open_index() else { return false };
        let below = (album / cols + 1) * cols;
        if below >= self.albums.len() {
            return false;
        }
        self.focus = GridFocus::Tiles;
        let target = (below + self.selected % cols).min(self.albums.len() - 1);
        self.select(target, clock, now);
        true
    }

    pub fn counted_steps(&mut self, step: GridStep, count: usize, clock: &Clock) -> bool {
        if self.open_panel().is_none() {
            return self.counted_tiles(step, count, clock);
        }
        // Panel steps can cross columns, links and covers. Walk that same
        // route, stopping immediately at an edge even for a very large count.
        let now = clock.now();
        let mut moved = false;
        for _ in 0..count {
            if !self.step(step, clock, now) {
                break;
            }
            moved = true;
        }
        moved
    }

    /// A count on a closed grid selects once. Clamp to the last row before
    /// clamping the column, just like individual moves into a partial row.
    pub(super) fn counted_tiles(&mut self, step: GridStep, count: usize, clock: &Clock) -> bool {
        let Some(last) = self.albums.len().checked_sub(1) else { return false };
        let cols = self.cols.max(1);
        let row = self.selected / cols;
        let col = self.selected % cols;
        let target = match step {
            GridStep::Left => row * cols + col.saturating_sub(count),
            GridStep::Right => row * cols + col.saturating_add(count).min(cols - 1),
            GridStep::Up => row.saturating_sub(count) * cols + col,
            GridStep::Down => row.saturating_add(count).min(last / cols) * cols + col,
        };
        self.select(target.min(last), clock, clock.now())
    }

    fn is_group_open(&self) -> bool {
        self.open_panel().is_some_and(|panel| panel.group().is_some())
    }

    fn step_down(&mut self, clock: &Clock, now: Time) -> bool {
        let cols = self.cols.max(1);
        match self.focus() {
            // Down a column of the track list, and out below its last track: to the
            // group's albums below the card, or the tiles below the panel.
            GridFocus::Tracks => match self.track_in_column(1) {
                Some(track) => self.enter_tracks(track, clock, now),
                None => self.strip_below_card(clock, now) || self.leave_panel_down(clock, now),
            },
            // From the links under the title to the first track.
            GridFocus::Meta => {
                self.enter_tracks_in(0, false, clock, now)
                    || self.strip_below_card(clock, now)
                    || self.leave_panel_down(clock, now)
            }
            // Down the group's albums: into the card of the album opened under this
            // row, to the row below, and out below the last row.
            GridFocus::Strip => {
                let Some((geometry, selected)) = self.group_cursor() else { return false };
                // Into a track list from above: on its first track, as for the tiles.
                if geometry.open_row == Some(geometry.row_of(selected)) && self.enter_tracks_in(0, false, clock, now) {
                    return true;
                }
                match geometry.step_rows(selected, 1) {
                    Some(below) => self.select_in_group(below, clock, now),
                    None => self.leave_panel_down(clock, now),
                }
            }
            GridFocus::Tiles => match self.open_index() {
                // From the open tile's row into the panel.
                Some(album) if self.selected / cols == album / cols => {
                    if self.is_group_open() {
                        self.enter_strip(clock, now)
                    } else {
                        self.enter_tracks_column(false, clock, now)
                            || self.enter_meta(clock, now)
                            || self.move_by_rows(1, clock, now)
                    }
                }
                _ => self.move_by_rows(1, clock, now),
            },
        }
    }

    pub(super) fn enter_section_from_below(&mut self, clock: &Clock, now: Time) -> bool {
        let cols = self.cols.max(1);
        self.open_index().is_some_and(|album| album / cols == self.selected / cols)
            && self.enter_tracks_column(true, clock, now)
    }

    fn step_up(&mut self, clock: &Clock, now: Time) -> bool {
        let cols = self.cols.max(1);
        match self.focus() {
            // Up a column of the track list, and out above its first track: to the
            // links under the title, the row of a group's albums, or the tile's row.
            GridFocus::Tracks => {
                if let Some(track) = self.track_in_column(-1) {
                    return self.enter_tracks(track, clock, now);
                }
                if self.enter_meta(clock, now) || self.enter_strip(clock, now) {
                    return true;
                }
                self.leave_panel(clock, now);
                true
            }
            GridFocus::Meta => {
                if !self.enter_strip(clock, now) {
                    self.leave_panel(clock, now);
                }
                true
            }
            // Up the group's albums: into the bottom of the card opened above, to the
            // row above, and out of the panel above the first row.
            GridFocus::Strip => {
                let Some((geometry, selected)) = self.group_cursor() else { return false };
                let row = geometry.row_of(selected);
                if row == 0 {
                    self.leave_panel(clock, now);
                    return true;
                }
                if geometry.open_row == Some(row - 1) {
                    let column = self.card_column_under(selected);
                    if self.enter_tracks_in(column, true, clock, now) {
                        return true;
                    }
                }
                geometry.step_rows(selected, -1).is_some_and(|above| self.select_in_group(above, clock, now))
            }
            GridFocus::Tiles => match self.open_index() {
                // From the row below the open tile into the bottom of its panel: the
                // last track of the column above the cursor, or a group's albums.
                Some(album) if self.selected / cols == album / cols + 1 => {
                    let entered = if self.is_group_open() {
                        self.enter_group_from_below(clock, now)
                    } else {
                        self.enter_tracks_column(true, clock, now)
                    };
                    entered || self.move_by_rows(-1, clock, now)
                }
                _ => self.move_by_rows(-1, clock, now),
            },
        }
    }

    /// One step left (`-1`) or right (`1`): to the next cover in the row, the next
    /// album of an open group, the next link, or the track in the next column.
    fn step_sideways(&mut self, delta: isize, clock: &Clock, now: Time) -> bool {
        match self.focus() {
            GridFocus::Tracks => self.step_track_column(delta, clock, now),
            GridFocus::Meta => {
                let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
                let target = body.link as isize + delta;
                if target < 0 || target as usize >= body.meta_stops().len() {
                    return false;
                }
                body.link = target as usize;
                true
            }
            // Along a row of the group's albums, stopping at its ends.
            GridFocus::Strip => {
                let Some((geometry, selected)) = self.group_cursor() else { return false };
                let target = selected as isize + delta;
                if target < 0
                    || target as usize >= geometry.count
                    || geometry.row_of(target as usize) != geometry.row_of(selected)
                {
                    return false;
                }
                self.select_in_group(target as usize, clock, now)
            }
            GridFocus::Tiles => {
                let Some(last) = self.albums.len().checked_sub(1) else { return false };
                let column = self.selected % self.cols.max(1);
                let at_edge =
                    if delta < 0 { column == 0 } else { column + 1 == self.cols.max(1) || self.selected == last };
                if at_edge {
                    return false;
                }
                let target = if delta < 0 { self.selected - 1 } else { self.selected + 1 };
                self.select(target, clock, now)
            }
        }
    }

    /// Moves the track cursor to the nearest track in the column of the track list
    /// to the left (`-1`) or right (`1`). Returns `false` when there is none.
    fn step_track_column(&mut self, delta: isize, clock: &Clock, now: Time) -> bool {
        let width = self.panel_width();
        let Some(panel) = self.open_panel_mut() else { return false };
        let Some((_, geometry)) = panel.album_frame(width) else { return false };
        let Some(body) = panel.album_body_mut() else { return false };
        let Some(line) = body.cursor_line() else { return false };
        let (column, row) = geometry.place(line);
        let column = column as isize + delta;
        if column < 0 || column as usize >= geometry.columns {
            return false;
        }
        let lines = geometry.column(column as usize);
        if lines.is_empty() {
            return false;
        }
        // The track on the same row, or the nearest one below it, or above it.
        let wanted = (lines.start + row).min(lines.end - 1);
        let track_at = |line: &PanelLine| match line {
            PanelLine::Track(track) => Some(*track),
            PanelLine::Disc(_) => None,
        };
        let found = body.lines[wanted..lines.end]
            .iter()
            .find_map(track_at)
            .or_else(|| body.lines[lines.start..wanted].iter().rev().find_map(track_at));
        let Some(track) = found else { return false };
        body.cursor = track;
        self.reveal_track_cursor(clock, now);
        true
    }

    fn spring_scroll_to(&mut self, goal: f32, clock: &Clock, now: Time) {
        self.spring_scroll_with(goal, clock, now, Spring::SCROLL);
    }

    fn spring_scroll_with(&mut self, goal: f32, clock: &Clock, now: Time, stiffness: f32) {
        // Keep fractional row pitches from rounding the final cover
        // to a different pixel than the outline in flight.
        if self.focus() == GridFocus::Tiles {
            self.scroll_origin = goal;
        }
        let mut spring = match &self.scroll {
            ScrollMotion::Spring(spring) => *spring,
            ScrollMotion::Following { .. } | ScrollMotion::Tween(_) => Spring::rest(self.scroll.value(now)),
        };
        clock.spring_to_at(now, &mut spring, goal, stiffness);
        self.scroll = ScrollMotion::Spring(spring);
    }

    // ---- panels ---------------------------------------------------------------------

    /// Focus a tile without opening it when extending a selection.
    pub(super) fn focus_tile(&mut self, album: usize, clock: &Clock, now: Time) -> bool {
        let changed = self.focus != GridFocus::Tiles;
        self.focus = GridFocus::Tiles;
        self.select(album, clock, now) || changed
    }

    /// A click or Enter on a tile: opens it, or closes it if it is the open one.
    pub fn activate(&mut self, album: usize, clock: &Clock, now: Time) -> bool {
        let Some(key) = self.key_at(album) else { return false };
        self.close_notes();
        self.focus_tile(album, clock, now);
        if self.open_index() == Some(album) {
            self.close(clock, now);
        } else {
            self.events.push(GridEvent::OpenRequested(key));
        }
        true
    }

    /// A click or Enter on an album of the open group: opens it under the row, or
    /// closes it if it is the open one.
    pub fn activate_strip(&mut self, index: usize, clock: &Clock, now: Time) -> bool {
        let Some(panel) = self.open_panel_mut() else { return false };
        let group_key = panel.key;
        let Some(group) = panel.group_mut() else { return false };
        let Some(album) = group.details.albums.get(index).map(|album| album.key) else { return false };
        self.select_in_group(index, clock, now);
        let open = self.open_panel().and_then(Panel::group).and_then(|group| group.open.as_ref().map(|(i, _)| *i));
        if open == Some(index) {
            self.close_group_album(clock, now);
        } else {
            self.events.push(GridEvent::GroupAlbumOpenRequested { group: group_key, album });
        }
        true
    }

    /// A click picks a destination even if the keyboard cursor just passed
    /// over it. Start the tint along with the card, skipping the cursor delay.
    pub fn click_strip(&mut self, index: usize, clock: &Clock, now: Time) -> bool {
        if !self.activate_strip(index, clock, now) {
            return false;
        }
        if let Some(panel) = self.open_panel_mut()
            && let Some(album) = panel.group().and_then(|group| group.details.albums.get(index))
        {
            panel.tint.follow_panel(album.colors, now, clock.tween_at(now, 0.0, 1.0, Motion::PANEL));
        }
        true
    }

    /// Follows the link under the cursor in the line under the open album's title, or
    /// opens or folds the line on its chip.
    pub fn activate_meta(&mut self, clock: &Clock, now: Time) -> bool {
        match self.meta_cursor() {
            Some((album, MetaStop::Link(link))) => {
                self.events.push(GridEvent::LinkActivated { album, link });
                true
            }
            Some((album, MetaStop::More)) => self.toggle_meta(album, clock, now),
            None => false,
        }
    }

    /// Follows the link `link` of the line under the title of `album`, clicked.
    pub fn click_meta(&mut self, album: AlbumKey, link: u64) {
        if let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut).filter(|body| body.key == album)
            && let Some(place) = body.meta_stops().iter().position(|stop| *stop == MetaStop::Link(link))
        {
            body.link = place;
        }
        self.events.push(GridEvent::LinkActivated { album, link });
    }

    /// Opens the line under the title of `album` onto a second line for the parts
    /// that folded away, or folds them again; the panel glides to its new height and
    /// the cursor stays on the chip.
    pub fn toggle_meta(&mut self, album: AlbumKey, clock: &Clock, now: Time) -> bool {
        let (width, row_gap, viewport) = (self.panel_width(), self.metrics.row_gap, self.viewport.1);
        let Some(panel) = self.open_panel_mut() else { return false };
        let height = panel.heights(now, width, row_gap, viewport).0;
        let Some(body) = panel.album_body_mut().filter(|body| body.key == album) else { return false };
        body.meta_open = !body.meta_open;
        body.meta_room =
            clock.tween_at(now, body.meta_room.value(now), if body.meta_open { 1.0 } else { 0.0 }, Motion::PANEL);
        body.link = body.meta_stops().iter().position(|stop| *stop == MetaStop::More).unwrap_or(0);
        panel.from_height = height;
        panel.progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        true
    }

    /// Opens the panel of an album with its tracks.
    pub fn open(&mut self, key: AlbumKey, details: AlbumDetails, clock: &Clock, now: Time) -> bool {
        let content = Content::Album(Box::new(AlbumBody::new(key, details, now)));
        self.open_content(key, content, clock, now)
    }

    /// Opens the panel of a group with its albums.
    pub fn open_group(&mut self, key: AlbumKey, details: GroupDetails, clock: &Clock, now: Time) -> bool {
        let content = Content::Group(GroupBody::new(self.group_colors(details), self.metrics.cover));
        self.open_content(key, content, clock, now)
    }

    /// Opens an album of the open group `group` under its row of albums.
    pub fn open_group_album(
        &mut self,
        group: AlbumKey,
        album: AlbumKey,
        details: AlbumDetails,
        clock: &Clock,
        now: Time,
    ) -> bool {
        let (width, row_gap, viewport) = (self.panel_width(), self.metrics.row_gap, self.viewport.1);
        let Some(panel) = self.open_panel_mut().filter(|panel| panel.key == group) else { return false };
        let height = panel.heights(now, width, row_gap, viewport).0;
        let Some(body) = panel.group_mut() else { return false };
        let Some(index) = body.details.albums.iter().position(|candidate| candidate.key == album) else {
            return false;
        };
        match &mut body.open {
            Some((open, existing)) if existing.key == album => {
                *open = index;
                existing.refresh(details);
                return true;
            }
            open => *open = Some((index, Box::new(AlbumBody::new(album, details, now)))),
        }
        body.closing_card = None;
        body.card_motion = clock.tween_at(now, body.card_motion.value(now), 1.0, Motion::PANEL);
        if body.selected != index {
            body.selected = index;
            body.ring.0.snap(0.0);
            body.ring.1.snap(0.0);
        }
        body.entered = true;
        panel.from_height = height;
        panel.progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        self.open_ring = clock.tween_at(now, 0., OPEN_COVER_ALPHA, COVER_FADE);
        self.reveal_group_album(clock, now);
        true
    }

    /// Scrolls so that the album opened in the open group is in view below the row of
    /// albums, as much of it as fits with the row.
    fn reveal_group_album(&mut self, clock: &Clock, now: Time) {
        let width = self.panel_width();
        let Some(layout) = self.layout(now) else { return };
        let Some(panel) = self.open_panel() else { return };
        let Some(group) = panel.group() else { return };
        let geometry = group.geometry(width);
        let (Some(row), Some(card)) = (geometry.open_row, geometry.album) else { return };
        // The album's row and as much of its card as fits with it.
        let top = geometry.row_top(row);
        let room = layout.clear_height() - 2.0 * panel::PAD;
        let band = (geometry.album_top + card.height - top).min(room);
        self.reveal_in_panel(top, band, panel::PAD, clock, now);
    }

    /// Closes the album opened in the open group, keeping the group open.
    pub fn close_group_album(&mut self, clock: &Clock, now: Time) -> bool {
        let (width, row_gap, viewport) = (self.panel_width(), self.metrics.row_gap, self.viewport.1);
        let Some(panel) = self.open_panel_mut() else { return false };
        let height = panel.heights(now, width, row_gap, viewport).0;
        let Some(group) = panel.group_mut() else { return false };
        let Some((index, mut body)) = group.open.take() else { return false };
        body.notes_open = false;
        group.closing_card = Some((index, body));
        group.card_motion = clock.tween_at(now, group.card_motion.value(now), 0.0, Motion::PANEL);
        panel.from_height = height;
        panel.progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        if matches!(self.focus, GridFocus::Tracks | GridFocus::Meta) {
            self.focus = GridFocus::Strip;
        }
        true
    }

    /// Whether an album is open inside the open group.
    pub fn group_album_open(&self) -> bool {
        self.open_panel().and_then(Panel::group).is_some_and(|group| group.open.is_some())
    }

    /// Keep the cursor and the nested card attached to their albums when a
    /// scan or filter changes the contents of the group under the same key.
    pub fn refresh_group(&mut self, key: AlbumKey, details: GroupDetails, clock: &Clock, now: Time) -> bool {
        let details = self.group_colors(details);
        let (width, row_gap, viewport) = (self.panel_width(), self.metrics.row_gap, self.viewport.1);
        let Some(panel) = self.open_panel_mut().filter(|panel| panel.key == key) else { return false };
        let height = panel.heights(now, width, row_gap, viewport).0;
        let Some(group) = panel.group_mut() else { return false };
        if details == group.details {
            return false;
        }
        let index = |key| details.albums.iter().position(|album| album.key == key);
        let selected = group.details.albums.get(group.selected).and_then(|album| index(album.key));
        let next = selected.unwrap_or_else(|| group.selected.min(details.albums.len().saturating_sub(1)));
        let moved = group.selected != next;
        if moved {
            group.ring.0.snap(0.0);
            group.ring.1.snap(0.0);
        }
        group.selected = next;
        let had_open = group.open.is_some();
        group.open = group.open.take().and_then(|(_, body)| Some((index(body.key)?, body)));
        let closed = had_open && group.open.is_none();
        if closed || group.closing_card.is_some() {
            group.closing_card = None;
            group.card_motion = Tween::fixed(0.0);
        }
        let empty = details.albums.is_empty();
        group.has_reasons = details.has_reasons();
        group.details = details;
        panel.from_height = height;
        panel.progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        if empty {
            self.focus = GridFocus::Tiles;
        } else if closed && matches!(self.focus, GridFocus::Tracks | GridFocus::Meta) {
            self.focus = GridFocus::Strip;
        }
        self.ranges = None;
        if (moved || closed) && self.selection_on_screen && self.focus != GridFocus::Tiles {
            self.reveal_cursor(clock, now);
        }
        true
    }

    pub fn append_playlist_tracks(
        &mut self,
        key: AlbumKey,
        tracks: Vec<panel::AlbumTrack>,
        sources: Vec<panel::TrackSource>,
    ) -> bool {
        let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
        let panel::PanelLayout::Playlist(rows) = &mut body.details.layout else { return false };
        if body.key != key || tracks.len() != sources.len() {
            return false;
        }
        let start = body.details.tracks.len();
        body.details.tracks.extend(tracks);
        rows.extend(sources);
        panel::append_lines(&mut body.lines, &body.details.tracks, start);
        self.ranges = None;
        true
    }

    /// Gives an open album new details (a new filter marks other tracks, say)
    /// without opening it again. Returns whether the album is open.
    pub fn refresh(&mut self, album: AlbumKey, details: AlbumDetails, clock: &Clock) -> bool {
        let cursor = self.track_cursor();
        let mut found = false;
        for body in self.panels.iter_mut().filter_map(Panel::album_body_mut).filter(|body| body.key == album) {
            if matches!(details.layout, panel::PanelLayout::Playlist(_)) {
                body.reorder(&details, clock, clock.now());
            }
            body.refresh(details.clone());
            found = true;
        }
        if found && matches!(details.layout, panel::PanelLayout::Playlist(_)) {
            self.ranges = None;
        }
        if found && self.focus() == GridFocus::Tracks && self.selection_on_screen && cursor != self.track_cursor() {
            self.reveal_cursor(clock, clock.now());
        }
        found
    }

    /// Opens a panel with `content` under the tile `key`.
    ///
    /// There is never more than one panel under a row. A tile of a row whose panel
    /// is open takes that panel over, which glides to its new height; a panel that is
    /// closing turns back from wherever it is. Panels of other rows close meanwhile.
    fn open_content(&mut self, key: AlbumKey, content: Content, clock: &Clock, now: Time) -> bool {
        let Some(album) = self.index_of(key) else { return false };
        self.departing.panel = None;
        // Adjacent panels can have identical visible ranges but different covers.
        self.ranges = None;
        // The keyboard stays inside only when the same tile opens again.
        if self.open_album() != Some(key) {
            self.focus = GridFocus::Tiles;
            self.open_ring = clock.tween_at(now, 0., OPEN_COVER_ALPHA, COVER_FADE);
        }
        let motion = match &content {
            Content::Album(body) if content.is_playlist() => Motion::playlist_open(body.details.tracks.len()),
            _ => Motion::PANEL,
        };
        let progress = clock.tween_at(now, 0.0, 1.0, motion);
        let Some(before) = self.layout(now) else {
            // Not laid out yet: the panel is simply there on the first frame.
            let gone: Vec<AlbumKey> = self
                .panels
                .drain(..)
                .filter(|panel| !panel.closing && panel.key != key)
                .map(|panel| panel.key)
                .collect();
            self.events.extend(gone.into_iter().map(GridEvent::Closed));
            self.panels.push(Panel {
                key,
                album,
                content,
                tint: CoverGlide::new(self.albums[album].colors),
                from_height: 0.0,
                progress: Tween::fixed(1.0),
                closing: false,
                shown_at: Time(f64::MIN),
                notch: Tween::fixed(0.0),
            });
            self.reveal_pending = true;
            return true;
        };
        let (width, row_gap) = (self.panel_width(), self.metrics.row_gap);
        let row = before.row_of(album);
        let in_row = |panel: &Panel| panel.album / before.cols == row;
        let existing = self
            .panels
            .iter()
            .position(|panel| !panel.closing && in_row(panel))
            .or_else(|| self.panels.iter().position(in_row));
        match existing {
            Some(index) => {
                self.start_closing(now, clock, Some(index));
                let panel = &mut self.panels[index];
                let height = panel.heights(now, width, row_gap, self.viewport.1).0;
                let same = panel.key == key;
                if !same && !panel.closing {
                    self.events.push(GridEvent::Closed(panel.key));
                }
                if !same {
                    panel.shown_at = now;
                    // The new cover, notch and background start together.
                    panel.tint.follow_panel(self.albums[album].colors, now, progress);
                    let from = panel.notch_column(now, before.cols);
                    panel.notch = clock.tween_at(now, from, (album % before.cols) as f32, Motion::PANEL);
                }
                let previous = std::mem::replace(&mut panel.content, content);
                if same {
                    merge_content(&mut panel.content, previous);
                }
                panel.key = key;
                panel.album = album;
                panel.from_height = height;
                panel.progress = progress;
                panel.closing = false;
            }
            None => {
                self.start_closing(now, clock, None);
                self.panels.push(Panel {
                    key,
                    album,
                    content,
                    tint: CoverGlide::new(self.albums[album].colors),
                    from_height: 0.0,
                    progress,
                    closing: false,
                    shown_at: now,
                    notch: Tween::fixed(0.0),
                });
            }
        }

        // Scroll in step with the panel.
        if let Some(layout) = self.layout(now) {
            let scroll = self.scroll.value(now);
            let goal = Self::scroll_for_open_row(&layout, row, scroll);
            self.scroll = ScrollMotion::Tween(clock.tween_at(now, scroll, goal, motion));
        }
        true
    }

    /// Where to scroll when the panel under `row` opens: keep the row where it is
    /// on screen while panels above it close, then bring the whole panel into view,
    /// keeping the row visible as far as the panel's first track allows.
    pub fn scroll_for_open_row(layout: &GridLayout, row: usize, scroll: f32) -> f32 {
        let metrics = layout.metrics;
        let row_top = layout.row_top(row, true);
        let panel_bottom = layout.row_top(row + 1, true) - metrics.row_gap + metrics.pad_top;
        let mut goal = scroll + row_top - layout.row_top(row, false);
        if panel_bottom > goal + layout.clear_height() {
            goal = panel_bottom - layout.clear_height();
        }
        let header = panel::PAD + panel::TITLE + panel::META + panel::REASONS + panel::LIST_GAP + panel::LINE;
        let needed = (header + metrics.pad_top).min(layout.clear_height());
        let preview = layout.panel_top(row, true) + needed - layout.clear_height();
        goal = goal.min((row_top - metrics.pad_top).max(preview));
        goal.clamp(0.0, layout.max_scroll(true))
    }

    /// Closes the open panel.
    pub fn close(&mut self, clock: &Clock, now: Time) -> bool {
        let return_tile = (self.focus() != GridFocus::Tiles).then(|| self.open_index()).flatten();
        if let Some(index) = return_tile {
            self.select(index, clock, now);
        }
        self.focus = GridFocus::Tiles;
        let Some(before) = self.layout(now) else {
            let gone: Vec<AlbumKey> =
                self.panels.drain(..).filter(|panel| !panel.closing).map(|panel| panel.key).collect();
            let closed = !gone.is_empty();
            self.events.extend(gone.into_iter().map(GridEvent::Closed));
            return closed;
        };
        if !self.start_closing(now, clock, None) {
            return false;
        }
        // Keep the first fully visible row where it is while the panel folds.
        let scroll = self.scroll.value(now);
        let anchor = before.first_row_starting_at(scroll);
        if let Some(layout) = self.layout(now) {
            let goal = scroll + layout.row_top(anchor, true) - layout.row_top(anchor, false);
            let goal = return_tile.and_then(|tile| layout.scroll_to_reveal(layout.row_of(tile), goal)).unwrap_or(goal);
            let goal = goal.clamp(0.0, layout.max_scroll(true));
            self.scroll = ScrollMotion::Tween(clock.tween_at(now, scroll, goal, Motion::PANEL));
        }
        true
    }

    /// Starts the closing animation of every open panel but `except`. Returns whether
    /// there was one.
    fn start_closing(&mut self, now: Time, clock: &Clock, except: Option<usize>) -> bool {
        let (width, row_gap) = (self.panel_width(), self.metrics.row_gap);
        let progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        let mut closed = Vec::new();
        for (index, panel) in self.panels.iter_mut().enumerate() {
            if panel.closing || Some(index) == except {
                continue;
            }
            if let Some(body) = panel.album_body_mut() {
                body.notes_open = false;
            }
            panel.from_height = panel.heights(now, width, row_gap, self.viewport.1).0;
            panel.closing = true;
            panel.progress = progress;
            closed.push(panel.key);
        }
        let any = !closed.is_empty();
        self.events.extend(closed.into_iter().map(GridEvent::Closed));
        any
    }

    // ---- geometry -------------------------------------------------------------------

    pub fn panel_width(&self) -> f32 {
        self.viewport.0 - 2.0 * self.metrics.pad_x
    }

    /// The geometry at `now`, once the grid has been laid out at least once.
    pub fn layout(&self, now: Time) -> Option<GridLayout> {
        (self.cols > 0).then(|| self.layout_for(now, self.viewport.0, self.viewport.1, self.cols))
    }

    pub(super) fn layout_for(&self, now: Time, width: f32, height: f32, cols: usize) -> GridLayout {
        let panel_width = width - 2.0 * self.metrics.pad_x;
        let panels = self
            .panels
            .iter()
            .enumerate()
            .map(|(index, panel)| {
                let (height_now, height_rest) = panel.heights(now, panel_width, self.metrics.row_gap, height);
                PanelSlot { panel: index, row: panel.album / cols.max(1), height_now, height_rest }
            })
            .collect();
        GridLayout::new(self.metrics, self.albums.len(), cols, width, height, panels)
    }

    pub(super) fn update_playlists(
        &mut self,
        albums: Vec<GridAlbum>,
        target: Option<AlbumKey>,
        clock: &Clock,
        now: Time,
    ) {
        let inserted = target.is_some_and(|key| self.index_of(key).is_none());
        // The last tile creates a playlist. Don't animate from it on first load.
        let before = self.tile_snapshot(&albums, inserted || self.albums.len() > 1 || self.filtering_tiles, clock, now);
        self.replace_albums(albums, target, now);
        if let Some(before) = before {
            self.move_tiles(before, !inserted, clock, now);
        }
    }

    fn tile_snapshot(&mut self, albums: &[GridAlbum], animate: bool, clock: &Clock, now: Time) -> Option<TileSnapshot> {
        if !animate || clock.reduce_motion() || self.same_order(albums) {
            return None;
        }
        let layout = self.layout(now)?;
        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        let mut before = TileSnapshot::default();
        for (i, place, opacity) in self.tile_places(&layout, layout.visible_rows(scroll), scroll, now) {
            if place.visible_in(&layout) {
                before.cells.push(OldTile { album: self.albums[i].clone(), place, opacity, shift: 0.0 });
            }
        }
        // Backspace can bring back a tile that is still fading out. Use its
        // actual position and alpha. Keep at most one viewport of older cells.
        let progress = self.reflow.value(now);
        if progress < 1.0 {
            let limit = layout.cols * ((layout.height / layout.cell_height()).ceil() as usize + 1);
            for tile in self.departing.cells.iter().take(limit) {
                let (place, opacity) = tile.sample(progress);
                if opacity <= 0.0 || !place.visible_in(&layout) {
                    continue;
                }
                before.cells.push(OldTile { album: tile.album.clone(), place, opacity, shift: 0.0 });
            }
        }
        before.panel = self.take_filter_panel(albums, &layout, scroll, now);
        let tiles = before.cells.iter().map(|cell| &cell.album).chain(before.panel.iter().map(|last| &last.tile));
        for tile in tiles {
            for key in std::iter::once(&tile.key).chain(&tile.collage) {
                if let Some(cover) = self.tile_cover(key) {
                    before.covers.entry(*key).or_insert_with(|| cover.clone());
                }
            }
        }
        Some(before)
    }

    // Keep an excluded panel out of the new layout. It can still paint its
    // last visible area while the new results take focus and accept clicks.
    fn take_filter_panel(
        &mut self,
        albums: &[GridAlbum],
        layout: &GridLayout,
        scroll: f32,
        now: Time,
    ) -> Option<Box<FadingPanel>> {
        let index =
            self.panels.iter().position(|panel| !panel.closing && !albums.iter().any(|tile| tile.key == panel.key));
        let Some(index) = index else {
            let mut last = self.departing.panel.take()?;
            last.opacity *= 1.0 - self.reflow.value(now);
            return (last.opacity > 0.0).then_some(last);
        };
        let mut panel = self.panels.remove(index);
        self.events.push(GridEvent::Closed(panel.key));
        self.focus = GridFocus::Tiles;
        let slot = layout.panels.iter().find(|slot| slot.panel == index)?;
        let top = layout.panel_top(slot.row, false) - scroll;
        let shown = (slot.height_now - self.metrics.row_gap).max(0.0);
        if shown < 1.0 || top >= layout.height || top + shown <= 0.0 {
            return None;
        }
        let tile = self.albums[panel.album].clone();
        if let Some(body) = panel.album_body_mut() {
            body.notes_open = false;
        }
        // Group and playlist thumbnails can be missing from the tile's collage.
        let strip = panel.group().and_then(|group| group.details.albums.get(self.ranges.as_ref()?.2.clone()));
        let keys =
            strip.unwrap_or_default().iter().map(|album| album.key).chain(self.requested_track_art.iter().copied());
        let mut art: HashMap<_, _> =
            keys.filter_map(|key| self.covers.get(&key).map(|cover| (key, cover.clone()))).collect();
        if let Some((key, image)) = &self.large_cover
            && panel.album_body().is_some_and(|body| body.key == *key)
        {
            art.insert(*key, Cover { image: image.clone(), colors: None, since: None, reloading: false });
        }
        panel.closing = true;
        Some(Box::new(FadingPanel { panel, tile, top, shown, art, opacity: 1.0 }))
    }

    pub(super) fn panel_cover(&self, key: &AlbumKey) -> Option<&Cover> {
        self.departing.panel.as_ref().and_then(|last| last.art.get(key)).or_else(|| self.tile_cover(key))
    }

    pub(super) fn leaving_panel(&self, now: Time) -> Option<(&FadingPanel, f32)> {
        let last = self.departing.panel.as_deref()?;
        let opacity = last.opacity * (1.0 - self.reflow.value(now));
        (opacity > 0.0).then_some((last, opacity))
    }

    fn move_tiles(&mut self, mut before: TileSnapshot, filtering: bool, clock: &Clock, now: Time) {
        self.filtering_tiles = filtering;
        self.reflow_width = self.viewport.0;
        self.reflow_left = self.viewport_left;
        let motion = if filtering { Motion { seconds: 0.145, ..Motion::REFLOW } } else { Motion::REFLOW };
        self.reflow = clock.tween_at(now, 0.0, 1.0, motion);
        if !filtering {
            for tile in before.cells {
                if let Some(i) = self.index_of(tile.album.key) {
                    self.reflow_from.insert(i, (tile.place, tile.opacity));
                }
            }
        } else {
            self.separate_filter_tiles(&mut before, now);
            // A quick reversal can restore art that first loaded mid-filter.
            // Keep the live and departing cover sets disjoint.
            before.covers.retain(|key, cover| {
                if self.wants_cover(*key) {
                    self.covers.entry(*key).or_insert_with(|| cover.clone());
                    false
                } else {
                    true
                }
            });
            if !before.cells.is_empty() || before.panel.is_some() {
                self.departing = before;
            }
        }
    }

    pub(super) fn tile_cover(&self, key: &AlbumKey) -> Option<&Cover> {
        self.covers.get(key).or_else(|| self.departing.covers.get(key))
    }

    pub(super) fn leaving_tiles(&self, now: Time) -> impl Iterator<Item = (&GridAlbum, Place, f32)> {
        let progress = self.reflow.value(now);
        self.departing.cells.iter().map(move |tile| {
            let (place, opacity) = tile.sample(progress);
            (&tile.album, place, opacity)
        })
    }

    // Only slide neighbours that can move together. A change of rank can
    // otherwise teleport a cover over another title or into a different row.
    fn separate_filter_tiles(&mut self, before: &mut TileSnapshot, now: Time) {
        let Some(layout) = self.layout(now) else { return };
        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        let margin = self.metrics.row_gap / 3.0;
        let left = |i| layout.column_left(i % layout.cols);
        let mut origins = BTreeMap::<usize, (usize, f32)>::new();
        for (n, tile) in before.cells.iter().enumerate() {
            let Some(i) = self.index_of(tile.album.key) else { continue };
            let top = layout.row_top(layout.row_of(i), false) - scroll;
            let dx = tile.place.left - left(i);
            if (tile.place.top - top).abs() <= margin
                && dx.abs() <= layout.cover * 1.5
                && origins.get(&i).is_none_or(|(_, distance)| dx.abs() < distance.abs())
            {
                origins.insert(i, (n, dx));
            }
        }
        for row in layout.visible_rows(scroll) {
            let top = layout.row_top(row, false) - scroll;
            let cells = layout.albums_in(row..row + 1);
            let mut offsets = origins.range(cells.clone()).map(|(_, (_, dx))| *dx);
            let Some(first) = offsets.next() else { continue };
            let shift = if offsets.all(|dx| (first - dx).abs() < 0.5) { first } else { 0.0 };
            if shift.abs() >= 0.5 {
                for tile in &mut before.cells {
                    if (tile.place.top - top).abs() <= margin {
                        tile.shift = -shift;
                    }
                }
            }
            for i in cells {
                let mut from = Place { left: left(i) + shift, top, side: layout.cover };
                let mut opacity = 0.0;
                if let Some(&(n, dx)) = origins.get(&i) {
                    let tile = &mut before.cells[n];
                    let gap = self.metrics.column_gap / 3.0;
                    if (dx - shift).abs() <= gap {
                        from = tile.place;
                        opacity = std::mem::take(&mut tile.opacity);
                    } else {
                        // Crossfade in place, moving only within the gap.
                        from.left += dx.clamp(-gap, gap);
                    }
                }
                self.reflow_from.insert(i, (from, opacity));
            }
        }
        before.cells.retain(|tile| tile.opacity > 0.0);
    }

    /// Keep drawing tiles on their way out until they actually leave the viewport.
    /// A scroll can put the old and new ranges far apart. Skip the rows between them.
    pub(super) fn tile_places(
        &self,
        layout: &GridLayout,
        visible: Range<usize>,
        scroll: f32,
        now: Time,
    ) -> impl Iterator<Item = (usize, Place, f32)> {
        let visible = layout.albums_in(visible);
        let old = (!self.filtering_tiles && !self.reflow.done(now)).then_some(&self.reflow_from);
        let before = old.into_iter().flat_map(move |tiles| tiles.range(..visible.start)).map(|(&i, _)| i);
        let after = old.into_iter().flat_map(move |tiles| tiles.range(visible.end..)).map(|(&i, _)| i);
        before.chain(visible).chain(after).map(move |index| {
            let target = Place {
                left: layout.column_left(index % layout.cols),
                top: layout.row_top(layout.row_of(index), false) - scroll,
                side: layout.cover,
            };
            let (place, opacity) = self.reflow_place(index, target, now);
            (index, place, opacity)
        })
    }

    #[cfg(test)]
    fn visible_places(&self, now: Time) -> Vec<(usize, Place)> {
        let Some(layout) = self.layout(now) else { return Vec::new() };
        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        self.tile_places(&layout, layout.visible_rows(scroll), scroll, now)
            .map(|(index, place, _)| (index, place))
            .collect()
    }

    fn remember_places(&mut self, now: Time, clock: &Clock, motion: Motion) {
        let Some(layout) = self.layout(now) else { return };
        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        self.reflow_from = self
            .tile_places(&layout, layout.visible_rows(scroll), scroll, now)
            .filter(|(_, place, _)| place.visible_in(&layout))
            .map(|(index, place, opacity)| (index, (place, opacity)))
            .collect();
        self.departing = TileSnapshot::default();
        self.filtering_tiles = false;
        self.reflow_width = self.viewport.0;
        self.reflow_left = self.viewport_left;
        self.reflow = clock.tween_at(now, 0.0, 1.0, motion);
    }

    // When a panel gives up its space, keep the old tiles where they were in
    // the window. Only shrink the old columns when they no longer fit.
    fn fit_origin(&self, from: Place) -> Place {
        let extra = self.viewport.0 - self.reflow_width;
        if extra >= 0.0 {
            let shift = (self.reflow_left - self.viewport_left).clamp(0.0, extra);
            return Place { left: from.left + shift, ..from };
        }
        let pad = self.metrics.pad_x;
        let span = |width: f32| (width - 2.0 * pad).max(1.0);
        let ratio = span(self.viewport.0) / span(self.reflow_width);
        let side = from.side * ratio;
        // The caption and row gap keep their height as the covers shrink.
        let fixed = self.metrics.caption + self.metrics.row_gap;
        let top = self.metrics.pad_top + (from.top - self.metrics.pad_top) * (side + fixed) / (from.side + fixed);
        Place { left: pad + (from.left - pad) * ratio, top, side }
    }

    /// Where the cell of tile `index` is drawn while the columns change: between the
    /// place it had and `target`. Cells that were not on screen before fade in at their
    /// target instead; the second value is the cell's opacity.
    pub fn reflow_place(&self, index: usize, target: Place, now: Time) -> (Place, f32) {
        let progress = self.reflow.value(now);
        if progress >= 1.0 {
            return (target, 1.0);
        }
        if let Some((from, opacity)) = self.reflow_from.get(&index) {
            let from = self.fit_origin(*from);
            // Avoid sweeping across other results on every keystroke.
            if !self.filtering_tiles || (from.left - target.left).hypot(from.top - target.top) <= target.side * 1.5 {
                // A reversal can send a half-faded tile back off screen. Let it
                // fade out there, blending over the gap as its row approaches.
                let alpha = if *opacity < 1.0 {
                    let outside = (target.top - self.viewport.1).max(-target.top - target.side - self.metrics.caption);
                    let goal = 1.0 - (outside / self.metrics.row_gap.max(1.0)).clamp(0.0, 1.0);
                    lerp(*opacity, goal, progress)
                } else {
                    1.0
                };
                return (from.towards(target, progress), alpha);
            }
        }
        (target, progress)
    }

    /// The covers worth loading for the tiles in `tiles`: their own (a group's own is
    /// a picture that replaces its collage, such as an artist's), then those of their
    /// collages.
    fn cover_keys(&self, tiles: Range<usize>, now: Time) -> impl Iterator<Item = AlbumKey> + '_ {
        self.albums[tiles]
            .iter()
            .flat_map(move |album| std::iter::once(album.key).chain(self.visible_collage(album, now).iter().copied()))
    }

    pub fn visible_collage<'a>(&self, album: &'a GridAlbum, now: Time) -> &'a [AlbumKey] {
        if self.tile_cover(&album.key).is_some_and(|cover| cover.opacity(now) >= 1.0) { &[] } else { &album.collage }
    }

    pub fn top_tiles(&self, now: Time) -> Range<usize> {
        let Some(layout) = self.layout(now) else { return 0..0 };
        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        self.top_tiles_at(&layout, scroll)
    }

    fn top_tiles_at(&self, layout: &GridLayout, scroll: f32) -> Range<usize> {
        let top_row = layout.top_row(scroll);
        // Once the covers have passed, the open panel can fill several screens.
        // Keep its own initial until the next row is close to the top.
        layout
            .panels
            .iter()
            .find_map(|slot| {
                let panel = self.panels.get(slot.panel)?;
                let line = scroll + self.metrics.pad_top;
                let past_cover = line > layout.row_top(slot.row, false) + layout.cover / 2.0;
                let remaining = layout.panel_top(slot.row, false) + slot.height_now - line;
                (!panel.closing && past_cover && remaining > layout.cover / 2.0).then_some(panel.album..panel.album + 1)
            })
            .unwrap_or_else(|| layout.albums_in(top_row..top_row + 1))
    }

    /// Report after installing the first viewport's cached pictures. A fade can
    /// also finish without any change to the viewport.
    pub fn report_range(&mut self, frame: &Prepared, now: Time) {
        let ranges = &frame.ranges;
        let pictures = self.albums[ranges.1.clone()]
            .iter()
            .filter(|album| !album.collage.is_empty() && self.visible_collage(album, now).is_empty())
            .map(|album| album.key);
        if self.ranges.as_ref() != Some(ranges) || !pictures.clone().eq(self.reported_pictures.iter().copied()) {
            self.reported_pictures = pictures.collect();
            let (on_screen, around, strip_range, top) = ranges;
            let mut seen = HashSet::new();
            let strip_keys: Vec<AlbumKey> = self
                .open_panel()
                .and_then(Panel::group)
                .map(|group| group.details.albums[strip_range.clone()].iter().map(|album| album.key).collect())
                .unwrap_or_default();
            self.requested_track_art = self
                .open_panel()
                .and_then(Panel::album_body)
                .and_then(|body| match &body.details.layout {
                    panel::PanelLayout::Playlist(sources) => sources.get(strip_range.clone()),
                    _ => None,
                })
                .unwrap_or_default()
                .iter()
                .filter_map(|row| row.cover)
                .collect();
            let mut keys: Vec<_> = self
                .cover_keys(on_screen.clone(), now)
                .chain(strip_keys)
                .chain(self.requested_track_art.iter().copied())
                .filter(|key| seen.insert(*key))
                .collect();
            // Only named library views use stable album keys. Service pages
            // can reuse row numbers for different pictures after a refresh.
            if !self.view.is_empty() {
                // Bound the history even for tiny covers and large collages.
                const HISTORY: usize = 256;
                self.recent_covers.retain(|key| !seen.contains(key) && self.covers.contains_key(key));
                self.recent_covers.extend(keys.iter().copied().take(HISTORY));
                self.recent_covers.drain(..self.recent_covers.len().saturating_sub(HISTORY));
            }
            keys.extend(
                self.cover_keys(around.start..on_screen.start, now)
                    .chain(self.cover_keys(on_screen.end.max(around.start)..around.end, now))
                    .filter(|key| seen.insert(*key)),
            );
            self.events.push(GridEvent::RangeChanged { visible: on_screen.clone(), top: top.clone(), nearby: keys });
            self.ranges = Some(ranges.clone());
        }
    }

    #[cfg(test)]
    fn prepare(&mut self, now: Time, width: f32, height: f32, target_width: f32, clock: &Clock) -> Prepared {
        let frame = self.prepare_layout(now, width, height, target_width, 0.0, clock);
        self.report_range(&frame, now);
        frame
    }

    // Resizing changes the fractional part of every row's position. Round
    // only the travel since that resize, or the offset and anchored row can
    // round in opposite directions and make the row wobble by a pixel.
    pub fn device_scroll(&self, scroll: f32, scale: f32) -> f32 {
        let fraction = self.scroll_origin - layout::device_scroll(self.scroll_origin, scale);
        fraction + layout::device_scroll(scroll - fraction, scale)
    }

    /// Brings the state up to date for a frame of the given size and returns its
    /// geometry. `target_width` is the container's final width while it animates, or zero at rest.
    pub fn prepare_layout(
        &mut self,
        now: Time,
        width: f32,
        height: f32,
        target_width: f32,
        left: f32,
        clock: &Clock,
    ) -> Prepared {
        self.follow_notes();
        // Predict only the column count. Covers and open panels always use the
        // live width, even while the user holds or reverses a sidebar swipe.
        let first_layout = self.cols == 0;
        let cols = self.metrics.columns_for(if target_width > 0.0 { target_width } else { width });
        let reflowed = !first_layout && cols != self.cols;
        let resized = !first_layout && (width, height) != self.viewport;
        // A small pitch change accumulates over every preceding row. Keep the
        // cursor at the same relative height as the covers grow or shrink.
        let cursor_room = |layout: &GridLayout| {
            let margin = layout.scrolloff();
            (margin, (layout.clear_height() - layout.cell_height() - 2.0 * margin).max(0.0))
        };
        // A one-pixel resize can move a deep row by many pixels as every
        // preceding row changes height. Carry the focused tile or line with the new
        // layout immediately, including when a column is added or removed.
        let resize_band = |model: &Model, layout: &GridLayout| {
            if model.focus() == GridFocus::Tiles {
                Some((layout.row_top(layout.row_of(model.selected), true), layout.cell_height()))
            } else {
                model.cursor_band(layout)
            }
        };
        let tile_resize = target_width == 0.0
            && width != self.viewport.0
            && !self.albums.is_empty()
            && (self.scroll.target() > 0.0 || reflowed);
        let line_anchor = if resized
            && self.selection_on_screen
            && (self.focus() != GridFocus::Tiles || tile_resize)
            && !self.reveal_pending
            && self.restored_row.is_none()
            && self.pending_scroll.is_none()
            && !self.land_pending
        {
            self.layout(now).and_then(|layout| resize_band(self, &layout)).map(|(top, _)| top - self.scroll.target())
        } else {
            None
        };
        let anchor = if line_anchor.is_none()
            && !reflowed
            && width != self.viewport.0
            && self.selection_on_screen
            && self.focus() == GridFocus::Tiles
            && !self.albums.is_empty()
            && self.scroll.target() > 0.0
        {
            self.layout(now).map(|layout| {
                let y = layout.row_top(layout.row_of(self.selected), true) - self.scroll.target();
                let (margin, room) = cursor_room(&layout);
                (y - margin) / room.max(1.0)
            })
        } else {
            None
        };
        // Keep the row being browsed when a zoom, resize or panel toggle
        // changes the grid width while the cursor is elsewhere.
        let browsing = if (reflowed || width != self.viewport.0)
            && self.restored_row.is_none()
            && !self.reveal_pending
            && !self.selection_on_screen
            && !self.albums.is_empty()
        {
            self.layout(now).map(|layout| {
                let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
                let row = layout.top_row(scroll);
                let offset = layout.row_top(row, false) - scroll;
                ((row * layout.cols).min(self.albums.len() - 1), offset)
            })
        } else {
            None
        };
        if reflowed {
            self.remember_places(now, clock, if target_width > 0.0 { Motion::SIDEBAR } else { Motion::REFLOW });
        }
        self.viewport = (width, height);
        self.viewport_left = left;
        self.cols = cols;
        if first_layout || reflowed || resized {
            self.recent_covers.clear();
            let pitch = self.metrics.cover_for(width, cols) + self.metrics.caption + self.metrics.row_gap;
            let limit = hidden_budget(cols, height, pitch);
            let previous = std::mem::replace(&mut self.remembered_limit, limit);
            if limit < previous {
                self.trim_remembered();
            }
        }

        let panel_count = self.panels.len();
        self.panels.retain(|panel| !(panel.closing && panel.progress.done(now)));
        if panel_count != self.panels.len() {
            // Revisit cover eviction deferred while a closing panel still drew them.
            self.ranges = None;
        }
        if reflowed {
            // The rows are new: a closing panel could now share a row with the open one.
            self.panels.retain(|panel| !panel.closing);
        }
        let restored = self.restored_row.take();
        if let Some(y) = line_anchor {
            let layout = self.layout_for(now, width, height, cols);
            if let Some((top, height)) = resize_band(self, &layout) {
                // During resize keep the row in place until the caption would be cut off.
                let margin = if self.focus() == GridFocus::Tiles { layout.metrics.pad_top } else { 0.0 };
                let bottom = (layout.clear_height() - height - margin).max(margin);
                let goal = (top - y.clamp(margin, bottom)).clamp(0.0, layout.max_scroll(true));
                match &mut self.scroll {
                    ScrollMotion::Spring(spring) => spring.shift(goal - spring.target()),
                    ScrollMotion::Following { ring, page, .. } => {
                        ring.shift(goal - ring.target());
                        page.shift(goal - page.target());
                    }
                    ScrollMotion::Tween(_) => self.scroll = ScrollMotion::Spring(Spring::rest(goal)),
                }
            }
        } else if let Some((album, offset)) = browsing {
            let layout = self.layout_for(now, width, height, cols);
            let goal = layout.row_top(layout.row_of(album), false) - offset.max(-layout.cover * 0.5);
            self.scroll = ScrollMotion::Spring(Spring::rest(goal.clamp(0.0, layout.max_scroll(false))));
        } else if reflowed || self.reveal_pending {
            // Put the selection in view at once and let the new arrangement fade in.
            self.reveal_pending = false;
            self.ring = (Spring::rest(0.0), Spring::rest(0.0));
            let layout = self.layout_for(now, width, height, cols);
            let current = if first_layout { 0.0 } else { self.scroll.target() };
            let selected_row = layout.row_of(self.selected);
            let mut goal = layout.scroll_to_reveal(selected_row, current).unwrap_or(current);
            // An open album wins over the selection: its panel must be in view.
            if let Some(open) = self.open_index() {
                goal = Self::scroll_for_open_row(&layout, layout.row_of(open), goal);
            }
            // A focused track or group album may lie far below the parent tile.
            if std::mem::take(&mut self.land_pending) || self.focus() != GridFocus::Tiles {
                goal = self.jump_goal(&layout, goal).unwrap_or(goal);
            }
            // A place come back to shows as it was left.
            if let Some(scroll) = self.pending_scroll.take() {
                goal = scroll;
            }
            self.scroll = ScrollMotion::Spring(Spring::rest(goal.clamp(0.0, layout.max_scroll(true))));
        } else if resized
            && let Some((album, offset, target)) = restored
            && target == self.scroll.target()
        {
            // The letter index may have appeared or disappeared. Even with the
            // same column count each row now takes a different amount of space.
            let layout = self.layout_for(now, width, height, cols);
            let goal = layout.row_top(layout.row_of(album), false) - offset;
            self.scroll = ScrollMotion::Spring(Spring::rest(goal.clamp(0.0, layout.max_scroll(false))));
        } else if resized && self.focus() != GridFocus::Tiles {
            // Keep the focused track or group album in view as the action bar
            // opens. Revealing the parent tile would undo the cursor's scroll.
            if self.selection_on_screen {
                self.reveal_cursor(clock, now);
            }
        } else if resized && self.selection_on_screen && !self.albums.is_empty() {
            // A selection that was on screen stays there when the window changes size.
            let layout = self.layout_for(now, width, height, cols);
            let row = layout.row_of(self.selected);
            let current = anchor
                .map_or(self.scroll.target(), |fraction| {
                    let (margin, room) = cursor_room(&layout);
                    layout.row_top(row, true) - margin - fraction * room
                })
                .clamp(0.0, layout.max_scroll(true));
            let goal = layout.scroll_to_reveal(row, current).unwrap_or(current);
            if goal != self.scroll.target() {
                self.scroll = ScrollMotion::Spring(Spring::rest(goal));
            }
        }

        let layout = self.layout_for(now, width, height, cols);
        // A scroll that has come to rest beyond the content (the window grew taller)
        // is brought back, and a settled spring lands exactly on its target.
        let max_rest = layout.max_scroll(true);
        let rest = match &mut self.scroll {
            ScrollMotion::Spring(spring) => (!spring.settle(now) && spring.target() > max_rest).then_some(max_rest),
            ScrollMotion::Following { .. } => (!self.scroll.moving(now)).then(|| self.scroll.target().min(max_rest)),
            ScrollMotion::Tween(tween) => tween.done(now).then(|| tween.target().min(max_rest)),
        };
        if let Some(rest) = rest {
            self.scroll = ScrollMotion::Spring(Spring::rest(rest));
        }
        if clock.reduce_motion() && !self.reflow.done(now) {
            self.reflow = Tween::fixed(1.0);
        }
        if self.reflow.done(now)
            && (!self.reflow_from.is_empty() || !self.departing.cells.is_empty() || self.departing.panel.is_some())
        {
            self.departing = TileSnapshot::default();
            self.reflow_from.clear();
            if !self.filtering_tiles {
                // Retry cover eviction now that only the destination rows can be visible.
                self.ranges = None;
            }
        }
        // The panel of a group takes the colours of the album the cursor is on.
        let animate_strip = self.focus() == GridFocus::Strip && !clock.reduce_motion();
        let mut strip_moving = false;
        let mut tint_moving = false;
        let tiles = &self.albums;
        for panel in &mut self.panels {
            let Some(tile) = tiles.get(panel.album) else { continue };
            let mut wanted = tile.colors;
            let animate_ring = animate_strip && !panel.closing;
            if let Some(group) = panel.group_mut() {
                if group.card_motion.done(now) {
                    group.closing_card = None;
                } else {
                    strip_moving = true;
                }
                if animate_ring {
                    strip_moving |= group.ring.0.settle(now) | group.ring.1.settle(now);
                } else {
                    group.ring.0.snap(0.0);
                    group.ring.1.snap(0.0);
                }
                if group.entered
                    && let Some(album) = group.details.albums.get(group.selected)
                {
                    wanted = album.colors;
                }
            }
            panel.tint.head_for(wanted, clock, now);
            tint_moving |= panel.tint.moving(now);
        }
        self.hand_ring_over(clock, now);
        if let Some(offset) = self.page_offset {
            self.scroll = ScrollMotion::Spring(Spring::rest(offset));
        }
        let ring_moving = self.ring.0.settle(now) | self.ring.1.settle(now);
        let ring_fading = !self.ring_shown.done(now) || !self.inner_shown.done(now) || !self.open_ring.done(now);

        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        if resized || reflowed {
            self.scroll_origin = scroll;
        }
        let visible = layout.visible_rows(scroll);
        let nearby = visible.start.saturating_sub(NEARBY_ROWS)..(visible.end + NEARBY_ROWS).min(layout.rows);
        // The albums of an open group on screen, and a row more on either side.
        let panel_width = width - 2.0 * self.metrics.pad_x;
        let strip_nearby = self
            .open_panel()
            .and_then(|panel| {
                let slot = layout.panels.iter().find(|slot| self.panels.get(slot.panel).is_some_and(|p| !p.closing))?;
                let top = layout.panel_top(slot.row, false) - scroll;
                if let Content::Album(body) = &panel.content
                    && matches!(body.details.layout, panel::PanelLayout::Playlist(_))
                {
                    let geometry = body.geometry(panel_width);
                    let rows = geometry.visible_rows(top, slot.height_now, height);
                    return Some(rows.start.saturating_sub(3)..(rows.end + 3).min(geometry.rows));
                }
                let group = panel.group()?;
                let geometry = group.geometry(panel_width);
                let rows = geometry.visible_rows(top, slot.height_now, height, NEARBY_INNER_ROWS);
                Some((rows.start * geometry.cols).min(geometry.count)..(rows.end * geometry.cols).min(geometry.count))
            })
            .unwrap_or(0..0);
        let top = self.top_tiles_at(&layout, scroll);
        let ranges = (layout.albums_in(visible.clone()), layout.albums_in(nearby), strip_nearby, top);
        self.outgoing.retain(|key, picture| {
            let index = self.index[key];
            if !ranges.0.contains(&index) {
                return false;
            }
            if picture.fade_at > now
                && self.albums[index]
                    .collage
                    .iter()
                    .all(|piece| self.covers.get(piece).is_some_and(|cover| cover.opacity(now) >= 1.0))
            {
                picture.fade_at = now;
            }
            picture.opacity(now) > 0.0
        });
        self.selection_on_screen = self.cursor_band(&layout).map_or_else(
            || {
                // A held key can move the destination several rows beyond the current frame.
                let row = layout.row_of(self.selected);
                !self.albums.is_empty()
                    && (visible.contains(&row)
                        || (ring_moving && layout.visible_rows(self.scroll.target()).contains(&row)))
            },
            |(top, height)| top + height > self.scroll.target() && top < self.scroll.target() + layout.clear_height(),
        );

        let pulse = self.follow_pulse(now);
        let moving = self.scroll.moving(now)
            || !self.reflow.done(now)
            || strip_moving
            || ring_fading
            || tint_moving
            || self.panels.iter().any(|panel| !panel.progress.done(now));
        Prepared { ranges, layout, scroll, visible, moving, ring_moving, pulse }
    }

    /// Visibility when changing focus. The view moves the cursor between the laid-out
    /// shapes, using these fades when it has no previous shape.
    fn hand_ring_over(&mut self, clock: &Clock, now: Time) {
        let on_tiles = self.focus() == GridFocus::Tiles;
        if clock.reduce_motion() {
            self.open_ring = Tween::fixed(OPEN_COVER_ALPHA);
            self.ring_shown = Tween::fixed(1.);
            self.inner_shown = Tween::fixed(1.);
        }
        if on_tiles != self.ring_on_tiles {
            self.ring_on_tiles = on_tiles;
            if on_tiles {
                self.ring.0.snap(0.0);
                self.ring.1.snap(0.0);
                self.ring_shown = clock.tween_at(now, 0., 1., COVER_FADE);
                self.inner_shown = Tween::fixed(0.0);
            } else {
                self.ring_shown = Tween::fixed(0.0);
                self.inner_shown = clock.tween_at(now, 0., 1., COVER_FADE);
            }
        }
    }

    /// How much the grid's ring shows, 0 to 1: not at all while the cursor is inside
    /// a panel ([`Model::hand_ring_over`]).
    pub fn ring_shown(&self, now: Time) -> f32 {
        if self.focus() == GridFocus::Tiles { self.ring_shown.value(now) } else { 0.0 }
    }

    /// How much the cursor inside a panel shows, 0 to 1: it fades in as the cursor
    /// enters the panel.
    pub fn inner_shown(&self, now: Time) -> f32 {
        if self.focus() == GridFocus::Tiles { 0.0 } else { self.inner_shown.value(now) }
    }

    /// Brighten a clicked cover from its current opacity as the first key moves it.
    pub(super) fn resume_cover(&mut self, clock: &Clock, now: Time) {
        for shown in [&mut self.ring_shown, &mut self.inner_shown] {
            if shown.target() == OPEN_COVER_ALPHA {
                *shown = clock.tween_at(now, shown.value(now), 1., COVER_FADE);
            }
        }
    }

    /// Pointer input marks the open cover. Keep it as the starting shape for
    /// the first keyboard move only if the cursor is still on that cover.
    pub(super) fn cursor_frame(&mut self, keyboard_visible: bool, focused: bool, now: Time) -> CursorFrame {
        use super::cursor::Target;
        let focus = self.focus();
        let mut frame = CursorFrame::default();
        if keyboard_visible {
            self.open_ring = Tween::fixed(OPEN_COVER_ALPHA);
            if focused {
                frame.focus = Some(focus);
                frame.target = match focus {
                    GridFocus::Tiles => Some(Target::Tiles),
                    GridFocus::Strip => Some(Target::Strip),
                    GridFocus::Meta => Some(Target::Meta),
                    GridFocus::Tracks => self.track_cursor().map(|(album, track)| Target::Track(album, track)),
                };
            }
            if focus == GridFocus::Tiles && !self.albums.is_empty() {
                let pulse = self.ring_pulse(now);
                let opacity = if focused { 1. } else { OPEN_COVER_ALPHA + (1. - OPEN_COVER_ALPHA) * pulse }
                    * self.ring_shown(now);
                frame.tile = Some(TileRing { album: self.selected, opacity, pulse });
            }
            return frame;
        }

        // Stop the old selection's springs so even an immediate keyboard
        // step starts at the clicked cover.
        self.ring.0.snap(0.);
        self.ring.1.snap(0.);
        let fade = self.open_ring;
        if focus == GridFocus::Tiles {
            self.ring_shown = Tween::fixed(1.);
        } else if focus == GridFocus::Strip {
            self.inner_shown = Tween::fixed(1.);
        }
        let selected = self.selected;
        let Some(panel) = self.open_panel_mut() else { return frame };
        if let Some(group) = panel.group_mut() {
            group.ring.0.snap(0.);
            group.ring.1.snap(0.);
            if let Some((album, _)) = &group.open {
                frame.group_album = Some(TileRing { album: *album, opacity: fade.value(now), pulse: 0. });
                if focused && focus == GridFocus::Strip && *album == group.selected {
                    frame.target = Some(Target::Strip);
                    self.inner_shown = fade;
                }
                return frame;
            }
            // Closing the album leaves the cursor in the group.
            if focus != GridFocus::Tiles {
                return frame;
            }
        }
        frame.tile = Some(TileRing { album: panel.album, opacity: fade.value(now), pulse: 0. });
        if focused && focus == GridFocus::Tiles && panel.album == selected {
            frame.target = Some(Target::Tiles);
            // A sideways step or a step up keeps the same ring and its current opacity.
            self.ring_shown = fade;
        }
        frame
    }
}

#[derive(Default)]
pub(super) struct CursorFrame {
    /// Only keyboard focus enables marquees and cursors inside the panel.
    pub focus: Option<GridFocus>,
    /// The shape to remember for the next move, including a clicked cover.
    pub target: Option<super::cursor::Target>,
    pub tile: Option<TileRing>,
    pub group_album: Option<TileRing>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TileRing {
    pub album: usize,
    pub opacity: f32,
    pub pulse: f32,
}

impl TileRing {
    pub(super) fn steady(self) -> bool {
        self.pulse == 0. && (self.opacity == 1. || self.opacity == OPEN_COVER_ALPHA)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        album_grid::{
            AlbumTrack, GroupAlbum, MetaPart, TrackMark, cover_ring,
            cursor::{Morph, Shape, Target},
        },
        images,
        tint::{Palette, Rgb, mix},
    };

    const WIDTH: f32 = 776.0;
    const HEIGHT: f32 = 600.0;

    #[test]
    fn playing_titles_fade_independently_when_the_album_changes() {
        let clock = Clock::new();
        let (old, new, group) = (AlbumKey(1), AlbumKey(2), AlbumKey(3));
        let mut model = Model::new(vec![album(old.0), album(new.0), album(group.0)]);
        let plain = Palette::neutral().text;
        let green = Palette::tinted(CoverColors::single(Rgb::hex(0x20bb40))).accent_soft;
        let red = Palette::tinted(CoverColors::single(Rgb::hex(0xdd2230))).accent_soft;
        model.set_playing(Some(old), Some(group));
        assert!(model.update_playing_titles(plain, green, &clock, Time(0.0)));

        model.set_playing(Some(new), Some(group));
        let switch = Time(1.0);
        assert!(model.update_playing_titles(plain, red, &clock, switch));
        assert_eq!(model.title_color(new, plain, switch), plain);
        assert_eq!(model.title_color(old, plain, switch), green);
        assert_eq!(model.title_color(group, plain, switch), green);

        let halfway = switch.after(Motion::PLAYING_TITLE.seconds / 2.0);
        assert_eq!(model.title_color(new, plain, halfway), mix(plain, red, 0.5));
        assert_eq!(model.title_color(old, plain, halfway), mix(green, plain, 0.5));
        assert_eq!(model.title_color(group, plain, halfway), mix(green, red, 0.5));

        let end = switch.after(Motion::PLAYING_TITLE.seconds);
        assert!(!model.update_playing_titles(plain, red, &clock, end));
        assert_eq!(model.title_color(new, plain, end), red);
        assert_eq!(model.title_color(old, plain, end), plain);
        assert!(!model.playing_titles.contains_key(&old));
    }

    fn album(key: u64) -> GridAlbum {
        GridAlbum {
            missing_cover: false,
            key: AlbumKey(key),
            title: format!("Album {key}").into(),
            artist: "Artist".into(),
            colors: CoverColors::single(Rgb::hex(0x804020)),
            collage: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn albums(keys: impl IntoIterator<Item = u64>) -> Vec<GridAlbum> {
        keys.into_iter().map(album).collect()
    }

    fn details(tracks: usize) -> AlbumDetails {
        AlbumDetails {
            layout: Default::default(),
            meta: vec![MetaPart::link("Artist", 1), MetaPart::link("1991", 2), MetaPart::text("9 tracks")],
            tracks: (0..tracks)
                .map(|number| AlbumTrack {
                    explicit: false,
                    id: number as u128,
                    disc: 1,
                    number: number.to_string().into(),
                    title: "Track".into(),
                    duration: "3:00".into(),
                    mark: TrackMark::None,
                })
                .collect(),
            playing: None,
            reasons: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn group(albums: impl IntoIterator<Item = u64>) -> GroupDetails {
        GroupDetails {
            meta: "albums".into(),
            albums: albums
                .into_iter()
                .map(|key| GroupAlbum {
                    missing_cover: false,
                    key: AlbumKey(key),
                    title: "Album".into(),
                    detail: "1999".into(),
                    colors: CoverColors::single(Rgb::hex(0x204080)),
                    reasons: Vec::new(),
                })
                .collect(),
        }
    }

    #[test]
    fn filter_chips_change_the_whole_group_layout_on_refresh() {
        let (mut model, clock) = grid();
        let key = AlbumKey(0);
        let albums = || group(10..110);
        let mut matches = albums();
        matches.albums.last_mut().unwrap().reasons.push("title".into());
        model.open_group(key, matches.clone(), &clock, Time(1.0));
        let marked = |model: &Model| model.open_panel().unwrap().group().unwrap().has_reasons;
        assert!(marked(&model));
        assert!(model.refresh_group(key, albums(), &clock, Time(2.0)));
        assert!(!marked(&model));
        assert!(model.refresh_group(key, matches, &clock, Time(3.0)));
        assert!(marked(&model));
    }

    fn image() -> Arc<RenderImage> {
        images::render_image(1, 1, vec![1, 2, 3, 255]).expect("one pixel")
    }

    /// 50 albums keyed 0..50 in 5 columns, laid out once at time 0.
    fn grid() -> (Model, Clock) {
        let clock = Clock::new();
        let mut model = Model::new(albums(0..50));
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.cols, 5);
        model.take_events();
        (model, clock)
    }

    fn panel_height(model: &Model, now: Time) -> f32 {
        model.layout(now).expect("laid out").panels.iter().map(|slot| slot.height_now).sum()
    }

    #[test]
    fn tag_notes_open_on_their_tile_and_close_when_it_is_left() {
        let clock = Clock::new();
        let mut tiles = albums(0..10);
        tiles[2].notes = vec!["No MusicBrainz release ID".into()];
        let mut model = Model::new(tiles);
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);

        // A tile without notes has nothing to open.
        assert!(!model.toggle_notes(0));
        assert_eq!(model.notes_open(), None);

        // On the tile with notes: they open, and the same key closes them.
        model.select(2, &clock, Time(1.0));
        assert!(model.toggle_notes(2));
        assert_eq!(model.notes_open(), Some(2));
        assert!(model.toggle_notes(2));
        assert_eq!(model.notes_open(), None);

        // Moving away closes them, and coming back does not open them again.
        model.toggle_notes(2);
        model.select(3, &clock, Time(2.0));
        assert_eq!(model.notes_open(), None);
        model.prepare(Time(2.1), WIDTH, HEIGHT, 0.0, &clock);
        model.select(2, &clock, Time(3.0));
        model.prepare(Time(3.1), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.notes_open(), None);

        // Esc closes them.
        model.toggle_notes(2);
        assert!(model.close_notes());
        assert!(!model.close_notes(), "nothing left to close");

        // Notes hidden while open (`musicbrainz-warnings off`) take their card with them.
        model.toggle_notes(2);
        let mut hidden = albums(0..10);
        hidden[2].notes.clear();
        model.set_albums(hidden, Time(4.0));
        assert_eq!(model.notes_open(), None);
        // Two updates can arrive before another frame is painted.
        let mut restored = albums(0..10);
        restored[2].notes = vec!["No MusicBrainz release ID".into()];
        model.set_albums(restored, Time(4.0));
        assert_eq!(model.notes_open(), None);
    }

    #[test]
    fn panel_notes_stay_closed_after_repair_even_when_warnings_return() {
        let (mut model, clock) = grid();
        let key = AlbumKey(0);
        let mut warned = details(2);
        warned.notes.push("Missing track number".into());
        model.open(key, warned.clone(), &clock, Time(0.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.put_track_cursor(1, &clock, Time(1.0)));
        assert!(model.toggle_panel_notes());

        warned.notes.push("Missing release ID".into());
        assert!(model.refresh(key, warned.clone(), &clock));
        assert!(model.open_panel().unwrap().album_body().unwrap().notes_open);
        assert!(model.refresh(key, details(2), &clock));
        assert!(!model.toggle_panel_notes());
        assert!(model.refresh(key, warned, &clock));
        assert!(!model.close_panel_notes(), "restoring the badge must not reopen the card");
        assert!(model.toggle_panel_notes());
        assert!(model.close_panel_notes());
        assert_eq!(model.saved_cursor(), GridCursor::Track(1));
    }

    #[test]
    fn panel_notes_uncover_tracks_before_shortcuts_and_follow_navigation() {
        for reduce in [false, true] {
            let (mut model, mut clock) = grid();
            clock.set_reduce_motion(reduce);
            let key = AlbumKey(0);
            let mut warned = details(6);
            warned.notes.push("Missing track number".into());
            model.albums[0].notes = warned.notes.clone();
            model.open(key, warned, &clock, Time(0.0));
            let now = Time(1.0);
            model.prepare(now, WIDTH, HEIGHT, 0.0, &clock);
            assert!(model.put_track_cursor(0, &clock, now));
            model.take_events();

            assert!(model.click_notes(0, &clock, now));
            assert!(model.reveal_hidden_cursor(&clock, now));
            assert_eq!(model.saved_cursor(), GridCursor::Track(0));
            assert!(model.take_events().is_empty());
            assert!(!model.reveal_hidden_cursor(&clock, now), "a fresh shortcut can act");

            assert!(model.toggle_panel_notes());
            assert!(model.step(GridStep::Down, &clock, now));
            assert_eq!(model.saved_cursor(), GridCursor::Track(1));
            assert!(!model.reveal_hidden_cursor(&clock, now));
            assert!(model.toggle_panel_notes());
            assert!(model.counted_steps(GridStep::Right, 3, &clock));
            assert_eq!(model.saved_cursor(), GridCursor::Track(4));
            assert!(!model.close_panel_notes());
            assert!(model.toggle_panel_notes());
            assert!(model.move_track_cursor(isize::MAX, &clock, now));
            assert_eq!(model.saved_cursor(), GridCursor::Track(5));
            assert!(!model.close_panel_notes());
        }
    }

    #[test]
    fn clicking_a_tile_closes_its_notes_even_if_the_panel_reopens_during_the_fade() {
        let (mut model, clock) = grid();
        let key = AlbumKey(0);
        let mut warned = details(2);
        warned.notes.push("Missing release ID".into());
        model.albums[0].notes = warned.notes.clone();
        assert!(model.click_notes(0, &clock, Time(0.0)));
        assert_eq!(model.notes_open(), Some(0));
        model.activate(0, &clock, Time(0.1));
        assert_eq!(model.notes_open(), None);
        model.open(key, warned.clone(), &clock, Time(0.1));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.click_notes(0, &clock, Time(1.0)));
        assert!(model.open_panel().unwrap().album_body().unwrap().notes_open);
        model.activate(0, &clock, Time(1.1));
        assert_eq!(model.open_album(), None);
        model.open(key, warned, &clock, Time(1.15));
        assert!(!model.close_panel_notes());
    }

    #[test]
    fn reopening_a_closing_panel_turns_it_around() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        model.take_events();
        let full = panel_height(&model, Time(2.0));
        model.close(&clock, Time(2.0));
        assert_eq!(model.take_events(), vec![GridEvent::Closed(AlbumKey(1))]);

        // Halfway through closing, the same album is opened again.
        let midway = Time(2.1);
        let before = panel_height(&model, midway);
        assert!(before > 0.0 && before < full, "{before} of {full}");
        model.open(AlbumKey(1), details(8), &clock, midway);
        assert_eq!(model.panels.len(), 1, "one panel, not a closing and an opening one");
        assert!(!model.panels[0].closing);
        assert!((panel_height(&model, midway) - before).abs() < 1e-3, "no jump");
        assert!((panel_height(&model, Time(5.0)) - full).abs() < 1e-3, "it grows back to full height");
        assert!(model.take_events().is_empty(), "nothing new was closed");
    }

    #[test]
    fn a_neighbour_takes_over_a_closing_panel_of_its_row() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.close(&clock, Time(3.0));
        model.take_events();
        model.open(AlbumKey(2), details(3), &clock, Time(3.1));
        assert_eq!(model.panels.len(), 1);
        assert_eq!(model.open_album(), Some(AlbumKey(2)));
        assert!(model.take_events().is_empty(), "album 1 was already reported closed");
        // The slots of the layout name the panel they belong to.
        let layout = model.layout(Time(3.2)).expect("laid out");
        assert_eq!(layout.panels.len(), 1);
        assert_eq!(model.panels[layout.panels[0].panel].key, AlbumKey(2));

        // An open neighbour hands its panel over and is reported closed.
        model.open(AlbumKey(3), details(3), &clock, Time(3.2));
        assert_eq!(model.panels.len(), 1);
        assert_eq!(model.take_events(), vec![GridEvent::Closed(AlbumKey(2))]);
    }

    #[test]
    fn a_neighbour_tints_the_panel_immediately_and_reverses_from_the_drawn_colour() {
        let (mut model, mut clock) = grid();
        let red = CoverColors::single(Rgb::hex(0xdc3420));
        let blue = CoverColors::single(Rgb::hex(0x3074d8));
        model.set_colors(AlbumKey(1), red);
        model.set_colors(AlbumKey(2), blue);
        let tint = |model: &Model, now| model.open_panel().unwrap().tint.at(now);
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.open(AlbumKey(2), details(8), &clock, Time(2.0));
        model.prepare(Time(2.04), WIDTH, HEIGHT, 0.0, &clock);
        let middle = tint(&model, Time(2.04));
        assert_ne!(middle, red);
        assert_ne!(middle, blue);
        model.open(AlbumKey(1), details(8), &clock, Time(2.04));
        assert_eq!(tint(&model, Time(2.04)), middle);
        assert_eq!(tint(&model, Time(2.41)), red);
        clock.set_reduce_motion(true);
        model.open(AlbumKey(2), details(8), &clock, Time(3.0));
        assert_eq!(tint(&model, Time(3.0)), blue);
    }

    #[test]
    fn the_notch_glides_to_a_neighbour_of_the_same_row() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.panels[0].notch_column(Time(2.0), 5), 1.0, "a new panel's notch is on its tile");

        model.open(AlbumKey(3), details(3), &clock, Time(2.0));
        let midway = model.panels[0].notch_column(Time(2.05), 5);
        assert!(midway > 1.0 && midway < 3.0, "on its way: {midway}");
        assert_eq!(model.panels[0].notch_column(Time(3.0), 5), 3.0, "arrived");

        // Turned around halfway: it goes back from where it is, not from a tile.
        model.open(AlbumKey(3), details(3), &clock, Time(3.0));
        model.open(AlbumKey(4), details(3), &clock, Time(3.0));
        let turn = model.panels[0].notch_column(Time(3.05), 5);
        model.open(AlbumKey(0), details(3), &clock, Time(3.05));
        assert!((model.panels[0].notch_column(Time(3.05), 5) - turn).abs() < 1e-4, "no jump");

        // Another row: a panel of its own, its notch on its tile at once.
        model.open(AlbumKey(7), details(3), &clock, Time(5.0));
        let open = model.panels.iter().find(|panel| !panel.closing).expect("open");
        assert_eq!(open.notch_column(Time(5.0), 5), 2.0);
    }

    #[test]
    fn a_panel_elsewhere_closes_while_the_new_one_opens() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.open(AlbumKey(12), details(8), &clock, Time(3.0));
        assert_eq!(model.panels.len(), 2);
        assert_eq!(model.take_events(), vec![GridEvent::Closed(AlbumKey(1))]);
        assert_eq!(model.open_album(), Some(AlbumKey(12)));
        // Once closed, the old panel is gone.
        model.prepare(Time(5.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.panels.len(), 1);
    }

    #[test]
    fn a_wrapping_cover_only_hides_captions_in_its_path() {
        let tile = Place { left: 20.0, top: 0.0, side: 140.0 };
        let mut other = Place { left: 178.0, top: 80.0, side: 90.0 };
        assert_eq!(tile.caption_clearance(other, 42.0), 1.0);
        other.left = 166.0;
        assert_eq!(tile.caption_clearance(other, 42.0), 0.5);
        other.left = 120.0;
        assert_eq!(tile.caption_clearance(other, 42.0), 0.0);
        other.top = 188.0;
        assert_eq!(tile.caption_clearance(other, 42.0), 0.5);
        assert_eq!(other.caption_clearance(tile, 42.0), 1.0);
        other.top = 202.0;
        assert_eq!(tile.caption_clearance(other, 42.0), 1.0);
    }

    #[test]
    fn sidebar_preview_fills_the_live_width_and_reverses_without_reflow() {
        let (mut model, clock) = grid();
        for (frame, width) in [920.0, 1050.0, 914.5, WIDTH, 630.0, 507.0, WIDTH].into_iter().enumerate() {
            let now = Time(1.0).after(frame as f32 / 120.0);
            let layout = model.prepare(now, width, HEIGHT, WIDTH, &clock).layout;
            assert_eq!(layout.cols, 5);
            assert_eq!(layout.width, width);
            assert!(model.reflow.done(now));
            let right = layout.column_left(4) + layout.cover + model.metrics.pad_x;
            assert!((right - width).abs() < 0.001);
        }
    }

    #[test]
    fn sidebar_preview_keeps_the_selected_row_anchored_deep_in_the_grid() {
        let (mut model, clock) = grid();
        model.select(31, &clock, Time(0.1));
        let initial = model.prepare(Time(1.0), WIDTH, HEIGHT, WIDTH, &clock).layout;
        let row = initial.row_of(31);
        let fraction = |layout: &GridLayout, scroll: f32| {
            let margin = layout.scrolloff();
            (layout.row_top(row, true) - scroll - margin)
                / (layout.clear_height() - layout.cell_height() - 2.0 * margin)
        };
        let before = fraction(&initial, model.scroll.target());
        for width in [WIDTH + 140.0, WIDTH + 70.0, WIDTH] {
            let layout = model.prepare(Time(1.1), width, HEIGHT, WIDTH, &clock).layout;
            assert!((fraction(&layout, model.scroll.target()) - before).abs() < 0.01);
        }
    }

    #[test]
    fn sidebar_commit_keeps_moving_covers_inside_the_grid_even_on_reversal() {
        let (mut model, clock) = grid();
        model.prepare(Time(0.5), 715.0, HEIGHT, WIDTH, &clock);
        for (frame, (width, goal)) in
            [(715.0, 475.0), (600.0, 475.0), (475.0, 475.0), (480.0, WIDTH), (620.0, WIDTH)].into_iter().enumerate()
        {
            let now = Time(1.0).after(frame as f32 / 60.0);
            let layout = model.prepare(now, width, HEIGHT, goal, &clock).layout;
            assert_eq!(layout.cols, model.metrics.columns_for(goal));
            for index in 0..10 {
                let target = Place { left: layout.column_left(index % layout.cols), top: 0.0, side: layout.cover };
                let (place, _) = model.reflow_place(index, target, now);
                assert!(place.left >= model.metrics.pad_x - 0.001);
                assert!(place.left + place.side <= width - model.metrics.pad_x + 0.001);
            }
        }
    }

    fn drawn_tiles(model: &Model, frame: &Prepared, now: Time) -> BTreeMap<usize, (Place, f32)> {
        model
            .tile_places(&frame.layout, frame.visible.clone(), frame.scroll, now)
            .filter(|(_, place, opacity)| *opacity > 0.0 && place.visible_in(&frame.layout))
            .map(|(index, place, opacity)| (index, (place, opacity)))
            .collect()
    }

    #[test]
    fn opening_a_sidebar_keeps_the_old_rows_until_the_covers_leave() {
        let (mut model, clock) = grid();
        let start = Time(1.0);
        let height = 530.0;
        let before = model.prepare(start, WIDTH, height, 0.0, &clock);
        assert_eq!(before.ranges.0, 0..15);
        let width = clock.tween_at(start, WIDTH, 475.0, Motion::SIDEBAR);
        for frame in 0..=30 {
            let now = start.after(frame as f32 / 120.0);
            let next = model.prepare(now, width.value(now), height, width.target(), &clock);
            let drawn = drawn_tiles(&model, &next, now);
            if frame == 0 {
                assert_eq!(next.ranges.0, 0..6);
                assert_eq!(drawn.len(), 15);
            }
            // The final third row is briefly below the grid at its initial width.
            for index in 6..9 {
                assert_eq!(drawn[&index].1, 1.0, "frame {frame}, tile {index}");
            }
            if width.done(now) {
                assert_eq!(next.ranges.0, 0..9);
                assert_eq!(drawn.len(), 9);
                assert!(model.reflow_from.is_empty());
            }
        }
    }

    #[test]
    fn sidebar_reversal_keeps_the_position_and_opacity_of_incoming_tiles() {
        let clock = Clock::new();
        let mut model = Model::new(albums(0..50));
        model.prepare(Time(0.0), 475.0, HEIGHT, 0.0, &clock);
        model.prepare(Time(1.0), 475.0, HEIGHT, WIDTH, &clock);
        let turn = Time(1.09);
        let before = model.prepare(turn, 540.0, HEIGHT, WIDTH, &clock);
        let (place, opacity) = drawn_tiles(&model, &before, turn)[&11];
        assert!(opacity > 0.0 && opacity < 1.0);
        let reversed = model.prepare(turn, 540.0, HEIGHT, 475.0, &clock);
        assert!(!reversed.ranges.0.contains(&11));
        let (next, alpha) = drawn_tiles(&model, &reversed, turn)[&11];
        assert!((next.left - place.left).abs() < 0.001 && (next.top - place.top).abs() < 0.001);
        assert_eq!(next.side, place.side);
        assert_eq!(alpha, opacity);
        let later = turn.after(0.08);
        let leaving = model.prepare(later, 525.0, HEIGHT, 475.0, &clock);
        assert!(drawn_tiles(&model, &leaving, later)[&11].1 < opacity);
    }

    #[test]
    fn expanding_the_grid_preserves_the_old_tiles_in_window_coordinates() {
        let mut clock = Clock::new();
        let mut model = Model::new(albums(0..50));
        let left = WIDTH - 475.0;
        let before = model.prepare_layout(Time(0.0), 475.0, HEIGHT, 0.0, left, &clock);
        let original = drawn_tiles(&model, &before, Time(0.0));
        let now = Time(1.0);
        let wider = model.prepare(now, WIDTH, HEIGHT, 0.0, &clock);
        let drawn = drawn_tiles(&model, &wider, now);
        assert_eq!(drawn.len(), original.len());
        for (index, (place, opacity)) in original {
            assert_eq!(drawn[&index], (Place { left: left + place.left, ..place }, opacity));
        }

        clock.set_reduce_motion(true);
        let reduced = model.prepare(now, 475.0, HEIGHT, 0.0, &clock);
        assert!(model.reflow.done(now));
        assert_eq!(drawn_tiles(&model, &reduced, now).len(), reduced.ranges.0.len());
    }

    #[test]
    fn a_reflow_drops_closing_panels() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.open(AlbumKey(7), details(8), &clock, Time(3.0));
        assert_eq!(model.panels.len(), 2);
        // Ten columns: albums 1 and 7 now share a row.
        model.prepare(Time(3.05), 1800.0, HEIGHT, 0.0, &clock);
        assert_ne!(model.cols, 5);
        assert_eq!(model.panels.len(), 1);
        assert_eq!(model.open_album(), Some(AlbumKey(7)));
    }

    #[test]
    fn playlist_edits_move_survivors_by_entry_id_and_keep_the_cursor() {
        let clock = Clock::new();
        let mut next = details(4);
        next.layout = panel::PanelLayout::Playlist(Vec::new());
        let mut body = AlbumBody::new(AlbumKey(1), next.clone(), Time(0.0));
        body.cursor = 2;
        let removed = next.tracks.remove(1);
        body.reorder(&next, &clock, Time(1.0));
        body.refresh(next.clone());
        assert_eq!(body.cursor, 1);
        assert_eq!(body.row_offset(0, Time(1.0)), 0.0);
        assert_eq!(body.row_offset(1, Time(1.0)), 1.0);

        let now = Time(1.06);
        let remaining = body.row_offset(1, now);
        assert!((0.0..1.0).contains(&remaining));
        next.tracks.insert(2, removed);
        body.reorder(&next, &clock, now);
        assert_eq!(body.row_offset(1, now), remaining);
        assert_eq!(body.row_offset(2, now), 0.0);
        assert!((body.row_offset(3, now) - (remaining - 1.0)).abs() < 0.001);
        assert_eq!(body.row_offset(3, Time(2.0)), 0.0);
    }

    #[test]
    fn undo_waits_for_the_neighbour_to_clear_the_restored_entry() {
        let clock = Clock::new();
        let mut next = details(4);
        next.layout = panel::PanelLayout::Playlist(Vec::new());
        let mut body = AlbumBody::new(AlbumKey(1), next.clone(), Time(0.0));
        let removed = next.tracks.remove(1);
        body.reorder(&next, &clock, Time(1.0));
        body.refresh(next.clone());
        let now = Time(1.06);
        let bottom = body.extra_rows(now);
        assert!(bottom > 0.0 && bottom < 1.0);
        assert_eq!(body.row_offset(2, now), bottom);
        next.tracks.insert(1, removed);
        body.reorder(&next, &clock, now);
        body.refresh(next);
        assert!((1.0 + body.extra_rows(now) - bottom).abs() < 0.001);
        assert_eq!(body.row_opacity(1, now), 0.0);
        assert_eq!(body.row_opacity(2, now), 1.0);
        let mut fading = false;
        for frame in 0..30 {
            let now = Time(1.06 + frame as f64 * 0.01);
            let opacity = body.row_opacity(1, now);
            if body.row_offset(2, now) < -0.14 {
                assert_eq!(opacity, 0.0);
            }
            fading |= opacity > 0.0 && opacity < 1.0;
        }
        assert!(fading);
        assert_eq!(body.row_opacity(1, Time(2.0)), 1.0);
        assert_eq!(body.extra_rows(Time(2.0)), 0.0);
    }

    #[test]
    fn a_second_edit_keeps_the_fade_on_the_same_playlist_entry() {
        let mut clock = Clock::new();
        let mut next = details(4);
        let mut old = next.clone();
        old.tracks.remove(1);
        let mut body = AlbumBody::new(AlbumKey(1), old, Time(0.0));
        body.reorder(&next, &clock, Time(1.0));
        body.refresh(next.clone());
        let now = Time(1.14);
        let alpha = body.row_opacity(1, now);
        assert!(alpha > 0.0 && alpha < 1.0);
        next.tracks.swap(1, 2);
        body.reorder(&next, &clock, now);
        body.refresh(next.clone());
        assert_eq!(body.row_opacity(2, now), alpha);
        assert_eq!(body.row_opacity(1, now), 1.0);
        clock.set_reduce_motion(true);
        body.reorder(&next, &clock, now);
        assert_eq!(body.row_opacity(2, now), 1.0);
        assert_eq!(body.extra_rows(now), 0.0);
    }

    #[test]
    fn bulk_removal_limits_travel_to_the_extra_painted_rows() {
        let clock = Clock::new();
        let mut next = details(200);
        let mut body = AlbumBody::new(AlbumKey(1), next.clone(), Time(0.));
        next.tracks.drain(0..150);
        body.reorder(&next, &clock, Time(1.));
        assert_eq!(body.row_offset(0, Time(1.)), AlbumBody::EDIT_MARGIN as f32);
        assert_eq!(body.row_offset(0, Time(2.)), 0.);
    }

    #[test]
    fn playlist_paging_and_tail_removal_do_not_start_motion() {
        let clock = Clock::new();
        let mut body = AlbumBody::new(AlbumKey(1), details(20), Time(0.0));
        let now = Time(1.0);
        let page = details(200);
        body.reorder(&page, &clock, now);
        assert!(body.row_motion.done(now));
        body.refresh(page);
        body.reorder(&details(10), &clock, now);
        assert!(body.row_motion.done(now));
        assert!(body.row_offsets.is_empty());
    }

    #[test]
    fn playlist_moves_retarget_in_flight_and_respect_reduced_motion() {
        let mut clock = Clock::new();
        let mut body = AlbumBody::new(AlbumKey(1), details(4), Time(0.0));
        let mut next = details(4);
        next.tracks[..3].rotate_left(2);
        body.reorder(&next, &clock, Time(1.0));
        body.refresh(next.clone());
        assert_eq!(body.row_offset(0, Time(1.0)), 2.0);
        let now = Time(1.06);
        let y = 1.0 + body.row_offset(1, now);
        assert!((0.0..1.0).contains(&y));
        next.tracks[1..].rotate_left(2);
        body.reorder(&next, &clock, now);
        assert!((2.0 + body.row_offset(2, now) - y).abs() < 0.001);
        assert_eq!(body.row_offset(2, Time(2.0)), 0.0);
        clock.set_reduce_motion(true);
        body.reorder(&next, &clock, now);
        assert_eq!(body.row_offset(2, now), 0.0);
    }

    #[test]
    fn insertion_selects_the_new_tile_without_a_return_trip_from_the_action_tile() {
        let (mut model, clock) = grid();
        model.set_albums(albums([1, 2, 99]), Time(0.0));
        model.select(2, &clock, Time(1.0));
        model.update_playlists(albums([1, 2, 3, 99]), Some(AlbumKey(3)), &clock, Time(2.0));
        assert!(model.reflow_from.contains_key(&3));
        assert!(!model.reflow_from.contains_key(&2));
        assert_eq!(model.selected_key(), Some(AlbumKey(3)));
        assert_eq!(model.ring.0.value(Time(2.0)), 0.0);
        assert_eq!(model.ring.1.value(Time(2.0)), 0.0);
    }

    #[test]
    fn playlist_filter_moves_the_create_tile_without_stealing_selection() {
        let (mut model, clock) = grid();
        model.set_albums(albums([99]), Time(0.0));
        model.update_playlists(albums([1, 2, 99]), None, &clock, Time(1.0));
        assert!(model.reflow.done(Time(1.0)));
        model.select(1, &clock, Time(1.0));
        let now = Time(2.0);
        let old = model.visible_places(now);
        model.update_playlists(albums([2, 99]), None, &clock, now);
        assert_eq!(model.selected_key(), Some(AlbumKey(2)));
        assert_eq!(model.reflow_place(1, old[1].1, now).0.left, old[2].1.left);
        model.update_playlists(albums([2, 99]), None, &clock, Time(2.1));
        assert!(model.reflow.done(Time(2.15)));
    }

    #[test]
    fn new_albums_keep_what_belongs_to_the_old_ones() {
        let (mut model, clock) = grid();
        model.select(22, &clock, Time(1.0));
        model.open(AlbumKey(22), details(4), &clock, Time(1.0));
        for key in [3, 22, 40] {
            model.set_cover(AlbumKey(key), image(), Some(Time(1.0)));
        }
        model.set_playing(Some(AlbumKey(40)), None);
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let layout = model.layout(Time(2.0)).expect("laid out");
        let offset = layout.row_top(layout.row_of(22), false) - model.scroll.value(Time(2.0));
        model.take_events();

        // Ten albums are added in front and album 3 disappears.
        let keys: Vec<u64> = (100..110).chain((0..50).filter(|key| *key != 3)).collect();
        model.set_albums(albums(keys), Time(2.0));
        assert_eq!(model.selected, 31, "the selection follows its album");
        assert_eq!(model.selected_key(), Some(AlbumKey(22)));
        assert_eq!(model.open_album(), Some(AlbumKey(22)));
        assert_eq!(model.panels[0].album, 31);
        assert!(model.covers.contains_key(&AlbumKey(22)) && model.covers.contains_key(&AlbumKey(40)));
        assert!(!model.covers.contains_key(&AlbumKey(3)), "the cover of a gone album is let go");
        assert_eq!(model.playing, Some(AlbumKey(40)));
        assert!(model.take_events().is_empty(), "nothing the owner did not know about changed");
        // The selected row stays where it was on screen.
        let layout = model.layout(Time(2.0)).expect("laid out");
        let moved = layout.row_top(layout.row_of(31), false) - model.scroll.value(Time(2.0));
        assert!((moved - offset).abs() < 1e-3, "{moved} vs {offset}");
        // The next frame reports the albums around the viewport by their keys.
        model.prepare(Time(2.1), WIDTH, HEIGHT, 0.0, &clock);
        let ranged = model.take_events().into_iter().find_map(|event| match event {
            GridEvent::RangeChanged { nearby, .. } => Some(nearby),
            _ => None,
        });
        assert!(ranged.expect("a range is reported").contains(&AlbumKey(22)));
    }

    #[test]
    fn an_open_album_that_disappears_is_closed() {
        let (mut model, clock) = grid();
        model.select(6, &clock, Time(1.0));
        model.open(AlbumKey(6), details(4), &clock, Time(1.0));
        model.take_events();
        model.set_albums(albums((0..50).filter(|key| *key != 6)), Time(2.0));
        assert_eq!(model.open_album(), None);
        assert!(model.panels.is_empty());
        let events = model.take_events();
        assert!(events.contains(&GridEvent::Closed(AlbumKey(6))), "{events:?}");
        // The selection stays at its place, now on the album that moved up.
        assert_eq!(model.selected, 6);
        assert!(events.contains(&GridEvent::Selected(AlbumKey(7))), "{events:?}");
        // Calls naming the gone album do nothing.
        assert!(!model.open(AlbumKey(6), details(4), &clock, Time(3.0)));
        assert!(!model.set_cover(AlbumKey(6), image(), Some(Time(3.0))));
        // An empty grid is fine too.
        model.set_albums(Vec::new(), Time(4.0));
        assert_eq!(model.selected, 0);
        model.prepare(Time(4.1), WIDTH, HEIGHT, 0.0, &clock);
        assert!(!model.select(3, &clock, Time(4.2)));
    }

    #[test]
    fn the_same_cover_again_does_not_fade_in_again() {
        let (mut model, _) = grid();
        let cover = image();
        assert!(model.set_cover(AlbumKey(1), cover.clone(), Some(Time(1.0))));
        assert!(!model.set_cover(AlbumKey(1), cover, Some(Time(2.0))));
        assert_eq!(model.covers[&AlbumKey(1)].since, Some(Time(1.0)));
        assert!(model.set_cover(AlbumKey(1), image(), Some(Time(3.0))), "a new picture replaces the old one");
    }

    #[test]
    fn slow_resize_keeps_the_selected_tile_at_the_same_height_across_column_changes() {
        let clock = Clock::new();
        let mut model = Model::new(albums(0..600));
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        model.select(402, &clock, Time(0.1));
        // A jump leaves room for the cover to grow in either direction.
        model.land(false, &clock, Time(0.1));
        let before = model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        let y = before.layout.row_top(before.layout.row_of(402), true) - before.scroll;
        for (frame, delta) in (0..220).chain((0..220).rev()).enumerate() {
            let now = Time(2.0 + frame as f64 / 60.0);
            let next = model.prepare(now, WIDTH - delta as f32, HEIGHT, 0.0, &clock);
            let top = next.layout.row_top(next.layout.row_of(402), true) - next.scroll;
            assert!((top - y).abs() < 1.0, "frame {frame}: {top} instead of {y}");
            for scale in [1.0, 2.0] {
                let drawn =
                    next.layout.row_top(next.layout.row_of(402), true) - model.device_scroll(next.scroll, scale);
                assert_eq!((drawn * scale).round(), (y * scale).round(), "frame {frame}");
            }
        }
    }

    #[test]
    fn resizing_at_the_bottom_moves_only_enough_to_keep_the_caption_visible() {
        let clock = Clock::new();
        let mut model = Model::new(albums(0..600));
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        model.select(402, &clock, Time(0.1));
        let before = model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        let mut y = before.layout.row_top(before.layout.row_of(402), true) - before.scroll;
        for (frame, delta) in (0..220).chain((0..220).rev()).enumerate() {
            let now = Time(2.0 + frame as f64 / 60.0);
            let next = model.prepare(now, WIDTH - delta as f32, HEIGHT, 0.0, &clock);
            let top = next.layout.row_top(next.layout.row_of(402), true) - next.scroll;
            y = y.min(HEIGHT - next.layout.cell_height() - next.layout.metrics.pad_top);
            assert!((top - y).abs() < 0.1, "frame {frame}: {top} instead of {y}");
            assert!(top + next.layout.cell_height() <= HEIGHT);
        }
    }

    #[test]
    fn slow_resize_keeps_the_focused_track_in_place_deep_in_the_library() {
        let clock = Clock::new();
        let mut model = Model::new(albums(0..600));
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        model.select(402, &clock, Time(0.1));
        model.open(AlbumKey(402), details(11), &clock, Time(1.0));
        model.put_track_cursor(2, &clock, Time(2.0));
        let before = model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        let y = model.cursor_band(&before.layout).unwrap().0 - before.scroll;
        assert!(model.selection_on_screen);
        for (frame, delta) in (0..220).chain((0..220).rev()).enumerate() {
            let time = Time(4.0 + frame as f64 / 60.0);
            let next = model.prepare(time, WIDTH - delta as f32, HEIGHT, 0.0, &clock);
            let top = model.cursor_band(&next.layout).unwrap().0 - next.scroll;
            assert!((top - y).abs() < 1.0, "frame {frame}: {top} instead of {y}");
        }
    }

    #[test]
    fn single_steps_keep_the_normal_scroll_and_outline_speeds_in_both_directions() {
        for reduced in [false, true] {
            for down in [false, true] {
                let mut clock = Clock::new();
                clock.set_reduce_motion(true);
                let mut model = Model::new(albums(0..200));
                model.prepare(Time(0.), WIDTH, HEIGHT, 0., &clock);
                let col = model.cols;
                model.select_at_top(7 * col, &clock, Time(0.1));
                let (from, to) = if down { (11, 12) } else { (6, 5) };
                model.select(from * col, &clock, Time(0.2));
                let start = model.prepare(Time(1.), WIDTH, HEIGHT, 0., &clock);
                let goal = start.layout.scroll_to_reveal(to, start.scroll).unwrap();
                let mut page = Spring::rest(start.scroll);
                let mut ring = Spring::rest(start.layout.row_top(from, false));
                page.retarget(Time(1.), goal, Spring::SCROLL);
                ring.retarget(Time(1.), start.layout.row_top(to, false), Spring::RING);
                clock.set_reduce_motion(reduced);
                model.select(to * col, &clock, Time(1.));
                for step in 0..=120 {
                    let now = Time(1. + step as f64 / 120.);
                    let frame = model.prepare(now, WIDTH, HEIGHT, 0., &clock);
                    let top = frame.layout.row_top(to, false) + model.ring.1.value(now) - frame.scroll;
                    let expected = if reduced { ring.target() - goal } else { ring.value(now) - page.value(now) };
                    assert!((top - expected).abs() < 0.4, "step {step}, top {top}, expected {expected}");
                }
            }
        }
    }

    #[test]
    fn held_vertical_steps_scroll_under_the_tile_and_group_outlines() {
        for grouped in [false, true] {
            for interval in [0.016, 0.033, 0.051, 0.083, 0.100] {
                let width = WIDTH + 1.75;
                let clock = Clock::new();
                let mut model = Model::new(albums(0..520));
                model.prepare(Time(0.), width, HEIGHT, 0., &clock);
                if grouped {
                    assert!(model.open_group(AlbumKey(0), group(800..1320), &clock, Time(0.1)));
                    model.select_in_group(0, &clock, Time(1.));
                }
                let mut previous = None;
                for (step, row) in (0..35).chain((8..34).rev()).enumerate() {
                    let t = step as f64 * interval + 2.;
                    if grouped {
                        let selected = row * model.group_cursor().unwrap().0.cols;
                        model.select_in_group(selected, &clock, Time(t));
                    } else {
                        let selected = row * model.cols;
                        model.select(selected, &clock, Time(t));
                    }
                    if step == 35 {
                        previous = None;
                    }
                    for tick in 0..12 {
                        let now = Time(t + interval * tick as f64 / 12.);
                        let frame = model.prepare(now, width, HEIGHT, 0., &clock);
                        let top = if grouped {
                            let group = model.open_panel().unwrap().group().unwrap();
                            let geometry = group.geometry(model.panel_width());
                            frame.layout.panel_top(0, false) + group.cursor_cover_origin(&geometry, now).1
                        } else {
                            frame.layout.row_top(row, false) + model.ring.1.value(now)
                        } - frame.scroll;
                        if !grouped {
                            let visible =
                                top.min(frame.layout.clear_height() - top - frame.layout.cover) + frame.layout.cover;
                            assert!(visible > frame.layout.cover * 0.25, "{interval}s step {step}, y {top}");
                        }
                        if let Some(last) = previous {
                            let direction = if step < 35 { 1. } else { -1. };
                            assert!(
                                (top - last) * direction > -0.5,
                                "group {grouped}, {interval}s step {step}, y {last} to {top}"
                            );
                        }
                        previous = Some(top);
                    }
                }
                if !grouped {
                    let end = model.prepare(Time(10.), width, HEIGHT, 0., &clock);
                    let top = end.layout.row_top(8, false) - end.scroll;
                    assert!((top - end.layout.scrolloff()).abs() < 0.01);
                    assert!(!model.scroll.moving(Time(10.)));
                }
            }
        }
    }

    #[test]
    fn resizing_during_repeat_keeps_the_approaching_selection() {
        let clock = Clock::new();
        let mut model = Model::new(albums(0..500));
        model.prepare(Time(0.), WIDTH, HEIGHT, 0., &clock);
        for i in 1..28 {
            let time = Time(0.016 * i as f64);
            model.step(GridStep::Down, &clock, time);
            model.prepare(time, WIDTH, HEIGHT, 0., &clock);
        }
        let selected = model.selected;
        assert!(model.selection_on_screen);
        let frame = model.prepare(Time(0.45), WIDTH - 142., HEIGHT, 0., &clock);
        let top = frame.layout.row_top(frame.layout.row_of(selected), false) - model.scroll.target();
        assert!((0.0..HEIGHT - frame.layout.cover).contains(&top), "target at {top}");
        assert_eq!(model.selected, selected);
    }

    #[test]
    fn a_selection_on_screen_stays_on_screen_when_the_window_shrinks() {
        let (mut model, clock) = grid();
        // Row 2 is the last one fully on screen in a 600 px viewport.
        model.select(12, &clock, Time(0.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.selection_on_screen);
        model.prepare(Time(1.1), WIDTH, 300.0, 0.0, &clock);
        let layout = model.layout(Time(1.1)).expect("laid out");
        assert_eq!(layout.scroll_to_reveal(layout.row_of(12), model.scroll.target()), None, "still fully in view");

        // Scrolled far away from the selection, a resize does not drag it back.
        let mut model = grid().0;
        model.scroll_by(ScrollDelta::Lines(gpui::point(0.0, -100.0)), &clock, Time(0.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(!model.selection_on_screen);
        let scrolled = model.scroll.target();
        model.prepare(Time(1.1), WIDTH, 500.0, 0.0, &clock);
        assert!((model.scroll.target() - scrolled).abs() < 1.0 || model.scroll.target() <= scrolled);
    }

    #[test]
    fn changing_cover_size_keeps_the_browsed_row_when_the_cursor_is_off_screen() {
        let (mut model, clock) = grid();
        model.scroll_to(25, &clock, Time(0.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(!model.selection_on_screen);
        let before = model.scroll.target();
        model.set_metrics(GridMetrics { cover: 145.0, ..model.metrics });
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.scroll.target(), before, "column count unchanged");

        model.set_metrics(GridMetrics { cover: 210.0, ..model.metrics });
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.cols, 3);
        let layout = model.layout(Time(3.0)).unwrap();
        assert_eq!(layout.top_row(model.scroll.target()), layout.row_of(25));
        assert_eq!(model.selected, 0);

        model.prepare(Time(4.0), 520.0, HEIGHT, 0.0, &clock);
        let layout = model.layout(Time(4.0)).unwrap();
        assert_eq!(layout.top_row(model.scroll.target()), layout.row_of(24));
    }

    #[test]
    fn zoom_keeps_a_visible_cursor_deep_in_a_group_on_screen() {
        let (mut model, clock) = grid();
        model.open_group(AlbumKey(0), group(100..200), &clock, Time(0.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.select_in_group(74, &clock, Time(1.0)));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.selection_on_screen);
        model.set_metrics(GridMetrics { cover: 220.0, ..model.metrics });
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.selection_on_screen);
    }

    #[test]
    fn returning_from_a_cached_tile_starts_exactly_at_the_settled_endpoint() {
        for destination in [1, 5] {
            let (mut cached, clock) = grid();
            let (mut laid_out, _) = grid();
            for model in [&mut cached, &mut laid_out] {
                model.select(destination, &clock, Time(0.));
            }
            laid_out.prepare(Time(0.31), WIDTH, HEIGHT, 0., &clock);
            for model in [&mut cached, &mut laid_out] {
                model.select(0, &clock, Time(0.312));
            }
            for at in [Time(0.312), Time(0.329), Time(0.35)] {
                assert_eq!(cached.ring.0.value(at), laid_out.ring.0.value(at));
                assert_eq!(cached.ring.1.value(at), laid_out.ring.1.value(at));
            }
        }
    }

    #[test]
    fn a_step_in_one_row_moves_only_the_ring_until_another_step_or_scroll() {
        let (mut model, clock) = grid();
        model.select(1, &clock, Time(1.));
        let travel = model.prepare(Time(1.05), WIDTH, HEIGHT, 0., &clock);
        assert!(travel.ring_moving);
        assert!(!travel.moving);
        assert!(travel.pulse.is_none());
        model.select(0, &clock, Time(1.06));
        assert!(model.prepare(Time(1.10), WIDTH, HEIGHT, 0., &clock).ring_moving);
        assert!(!model.prepare(Time(2.), WIDTH, HEIGHT, 0., &clock).ring_moving);
        model.select(32, &clock, Time(2.1));
        assert!(model.prepare(Time(2.15), WIDTH, HEIGHT, 0., &clock).moving);
    }

    #[test]
    fn a_landing_places_the_view_and_pulses_the_ring_once_at_rest() {
        let (mut model, clock) = grid();
        // `gp` to a tile far down: selected, then landed on.
        model.select(32, &clock, Time(0.0));
        model.land(false, &clock, Time(0.0));
        let layout = model.layout(Time(0.0)).expect("laid out");
        let row = layout.row_of(32);
        let middle = layout.row_top(row, true) + layout.cell_height() / 2.0 - model.scroll.target();
        assert!((middle - layout.clear_height() / 2.0).abs() < 1e-3, "in the middle: {middle}");
        // No pulse while the view travels; one when it rests, then none.
        model.prepare(Time(0.05), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.ring_pulse(Time(0.05)), 0.0);
        let landed = model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(landed.pulse, Some(Time(3.0)));
        assert!(model.ring_pulse(Time(3.0 + f64::from(PULSE) * 0.3)) > 0.5);
        assert!(model.prepare(Time(3.0 + f64::from(PULSE) + 0.01), WIDTH, HEIGHT, 0.0, &clock).pulse.is_none());
        assert_eq!(model.ring_pulse(Time(3.6)), 0.0);
        // A step of the cursor neither centres nor pulses.
        model.land(false, &clock, Time(4.0));
        model.move_by_rows(1, &clock, Time(4.0));
        model.prepare(Time(8.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.ring_pulse(Time(8.1)), 0.0);
    }

    #[test]
    fn a_landing_before_the_first_layout_waits_for_it() {
        let clock = Clock::new();
        let mut model = Model::new(albums(0..50));
        model.select(40, &clock, Time(0.0));
        model.land(false, &clock, Time(0.0));
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        let layout = model.layout(Time(0.0)).expect("laid out");
        let goal = layout.scroll_for_jump(layout.row_of(40), false, None, 0.0).expect("row 8 is out of view");
        assert!((model.scroll.target() - goal).abs() < 1e-3);
    }

    #[test]
    fn the_latest_scroll_or_landing_wins_before_the_first_populated_layout() {
        let clock = Clock::new();
        let now = Time(0.0);
        for jump_last in [false, true] {
            let mut model = Model::new(Vec::new());
            model.prepare(now, WIDTH, HEIGHT, 0.0, &clock);
            model.set_albums(albums(0..50), now);
            model.select(40, &clock, now);
            if jump_last {
                model.restore_scroll(24.0, now);
                assert_eq!(model.scroll_offset(), 24.0);
                model.land(false, &clock, now);
            } else {
                model.land(false, &clock, now);
                model.restore_scroll(24.0, now);
            }
            let layout = model.prepare(now, WIDTH, HEIGHT, 0.0, &clock).layout;
            if jump_last {
                assert!(layout.visible_rows(model.scroll_offset()).contains(&layout.row_of(40)));
            } else {
                assert_eq!(model.scroll_offset(), 24.0);
            }
        }
    }

    #[test]
    fn scroll_beyond_the_content_is_brought_back() {
        let (mut model, clock) = grid();
        model.scroll_to(49, &clock, Time(0.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let bottom = model.scroll.target();
        // A taller window has less to scroll.
        model.prepare(Time(2.1), WIDTH, 1500.0, 0.0, &clock);
        let layout = model.layout(Time(2.1)).expect("laid out");
        assert!(model.scroll.target() <= layout.max_scroll(true) + 1e-3);
        assert!(model.scroll.target() < bottom);
    }

    #[test]
    fn the_track_cursor_follows_a_song_when_a_rescan_inserts_an_earlier_row() {
        let (mut model, clock) = grid();
        let key = AlbumKey(1);
        model.open(key, details(3), &clock, Time(1.0));
        model.move_track_cursor(1, &clock, Time(2.0));
        assert_eq!(model.track_cursor(), Some((key, 1)));
        let mut inserted = details(4);
        inserted.tracks.rotate_right(1);
        model.refresh(key, inserted, &clock);
        assert_eq!(model.track_cursor(), Some((key, 2)));
        model.refresh(key, details(3), &clock);
        assert_eq!(model.track_cursor(), Some((key, 1)));
        model.refresh(key, details(1), &clock);
        assert_eq!(model.track_cursor(), Some((key, 0)));
    }

    #[test]
    fn playlist_opening_time_grows_with_the_number_of_tracks() {
        for (count, seconds) in [(0, 0.14), (3, 0.215), (200, 0.44)] {
            let (mut model, clock) = grid();
            let mut playlist = details(count);
            playlist.layout = panel::PanelLayout::Playlist(Vec::new());
            model.open(AlbumKey(0), playlist, &clock, Time(1.0));
            let progress = model.open_panel().unwrap().progress;
            assert!(!progress.done(Time(1.0 + seconds - 0.01)));
            assert!(progress.done(Time(1.0 + seconds + 0.01)));
        }
    }

    #[test]
    fn switching_playlists_in_one_grid_row_requests_the_new_track_covers() {
        for reduced in [false, true] {
            let (mut model, mut clock) = grid();
            clock.set_reduce_motion(reduced);
            for (index, key) in [AlbumKey(101), AlbumKey(102)].into_iter().enumerate() {
                let mut page = details(3);
                let source = panel::TrackSource { artist: "Artist".into(), album: "".into(), cover: Some(key) };
                page.layout = panel::PanelLayout::Playlist(vec![source; 3]);
                let now = Time(1.0 + index as f64 * 2.0);
                model.activate(index, &clock, now);
                assert!(model.open(AlbumKey(index as u64), page, &clock, now));
                model.prepare(now.after(1.), WIDTH, HEIGHT, 0., &clock);
                assert!(
                    model
                        .take_events()
                        .iter()
                        .any(|e| { matches!(e, GridEvent::RangeChanged { nearby, .. } if nearby.contains(&key)) })
                );
                assert!(model.wants_cover(key));
            }
            assert!(!model.wants_cover(AlbumKey(101)));
        }
    }

    #[test]
    fn held_down_stays_on_the_playlist_until_more_tracks_arrive() {
        let (mut model, clock) = grid();
        let sources = vec![panel::TrackSource { artist: "Artist".into(), album: "".into(), cover: None }; 5];
        let mut page = details(10);
        let tracks = page.tracks.split_off(5);
        page.layout = panel::PanelLayout::Playlist(sources.clone());
        model.open(AlbumKey(0), page, &clock, Time(1.));
        model.put_track_cursor(4, &clock, Time(2.));
        for _ in 0..10 {
            assert!(!model.move_track_cursor(1, &clock, Time(2.)));
            assert!(model.in_tracks());
        }
        assert!(!model.append_playlist_tracks(AlbumKey(1), tracks.clone(), sources.clone()));
        assert!(model.append_playlist_tracks(AlbumKey(0), tracks, sources));
        assert_eq!(model.track_cursor(), Some((AlbumKey(0), 4)));
        assert!(model.move_track_cursor(1, &clock, Time(3.)));
        assert_eq!(model.track_cursor(), Some((AlbumKey(0), 5)));
    }

    #[test]
    fn track_outlines_follow_scrolling_without_bouncing_at_each_repeat() {
        for playlist in [false, true] {
            for interval in [0.016, 0.034, 0.051] {
                let (mut model, clock) = grid();
                let mut album = details(360);
                if playlist {
                    album.layout = panel::PanelLayout::Playlist(Vec::new());
                } else {
                    for (n, track) in album.tracks.iter_mut().enumerate() {
                        track.disc = (n / 20) as u32 + 1;
                    }
                }
                model.open(AlbumKey(0), album, &clock, Time(1.));
                model.put_track_cursor(0, &clock, Time(2.));
                for (start, direction) in [(3., GridStep::Down), (8., GridStep::Up)] {
                    let mut previous = None;
                    for i in 0..70 {
                        let time = Time(start + i as f64 * interval);
                        assert!(model.step(direction, &clock, time));
                        for now in [time, time.after(0.008), time.after(0.015)] {
                            let frame = model.prepare(now, WIDTH, HEIGHT, 0., &clock);
                            let (top, pitch) = model.cursor_band(&frame.layout).unwrap();
                            let offset = model.track_ring.map_or(0., |ring| ring.value(now));
                            let y = top + offset - frame.scroll;
                            assert!(y >= -0.5 && y + pitch < HEIGHT + 0.5, "step {i}, top {y}");
                            if let Some(last) = previous {
                                let forward = if direction == GridStep::Down { y - last } else { last - y };
                                assert!(forward > -0.5, "playlist {playlist}, {interval}s step {i}, y {last} to {y}");
                            }
                            previous = Some(y);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn playlist_key_repeat_scrolls_continuously_in_both_directions() {
        let (mut model, clock) = grid();
        let mut playlist = details(200);
        playlist.layout = panel::PanelLayout::Playlist(Vec::new());
        model.open(AlbumKey(0), playlist, &clock, Time(1.0));
        model.put_track_cursor(100, &clock, Time(2.0));
        for (start, direction, height) in [
            (3.0, GridStep::Up, HEIGHT),
            (5.0, GridStep::Down, HEIGHT),
            (7.0, GridStep::Up, 300.0),
            (9.0, GridStep::Down, 300.0),
        ] {
            model.prepare(Time(start - 0.5), WIDTH, height, 0.0, &clock);
            for i in 0..80 {
                let now = Time(start + i as f64 * 0.016);
                let before = model.scroll.value(now);
                assert!(model.step(direction, &clock, now));
                assert!((model.scroll.value(now) - before).abs() < 0.01, "jump at step {i}");
                let frame = model.prepare(now, WIDTH, height, 0.0, &clock);
                let (top, pitch) = model.cursor_band(&frame.layout).unwrap();
                assert!(top + pitch - frame.scroll <= height);
                assert!(top - frame.scroll >= PanelGeometry::playlist(WIDTH, 200).list_top());
            }
        }
    }

    #[test]
    fn playlist_key_repeat_keeps_the_row_below_the_pinned_header_on_every_frame() {
        let (mut model, clock) = grid();
        let mut playlist = details(200);
        playlist.layout = panel::PanelLayout::Playlist(Vec::new());
        model.open(AlbumKey(0), playlist, &clock, Time(1.0));
        let early = panel_height(&model, Time(1.1));
        assert!(early > 0.0 && early < HEIGHT);
        model.put_track_cursor(180, &clock, Time(2.0));
        let header = PanelGeometry::playlist(WIDTH, 200).list_top();
        for i in 0..180 {
            let now = Time(3.0 + i as f64 * 0.016);
            assert!(model.step(GridStep::Up, &clock, now));
            for frame in [now, now.after(0.008)] {
                let prepared = model.prepare(frame, WIDTH, HEIGHT, 0.0, &clock);
                let (top, _) = model.cursor_band(&prepared.layout).unwrap();
                assert!(top - prepared.scroll >= header, "step {i}");
            }
        }
    }

    #[test]
    fn the_track_cursor_moves_within_the_open_album() {
        let (mut model, clock) = grid();
        assert_eq!(model.track_cursor(), None, "no album is open");
        assert!(!model.move_track_cursor(1, &clock, Time(0.0)));
        let mut playing = details(40);
        playing.playing = Some(3);
        model.open(AlbumKey(1), playing, &clock, Time(1.0));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1), 3)), "it starts on the playing track");
        assert!(model.move_track_cursor(-10, &clock, Time(2.0)));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1), 0)), "it stops at the first track");
        assert!(!model.move_track_cursor(-1, &clock, Time(2.0)));
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        let before = model.scroll.target();
        // The panel lists 20 rows in two columns; row 18 lies below the viewport.
        assert!(model.move_track_cursor(18, &clock, Time(3.0)));
        assert!(model.scroll.target() > before, "the cursor is scrolled into view");
        assert!(model.move_track_cursor(isize::MAX, &clock, Time(3.0)));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1), 39)));

        // Another album starts afresh; the same album keeps its place.
        model.open(AlbumKey(2), details(5), &clock, Time(4.0));
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 0)));
        model.move_track_cursor(2, &clock, Time(4.0));
        model.open(AlbumKey(2), details(5), &clock, Time(4.5));
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 2)));
        model.close(&clock, Time(5.0));
        assert_eq!(model.track_cursor(), None);
    }

    #[test]
    fn counted_steps_cross_the_track_list_and_stop_at_edges() {
        let (mut model, clock) = grid();
        model.select(7, &clock, Time(1.0));
        model.open(AlbumKey(7), details(6), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.counted_steps(GridStep::Down, 3, &clock));
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 2)));
        assert!(model.counted_steps(GridStep::Right, 9999, &clock));
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 5)));
        assert!(!model.counted_steps(GridStep::Right, 9999, &clock));
        assert!(model.counted_steps(GridStep::Left, 9999, &clock));
        assert!(model.counted_steps(GridStep::Down, 2, &clock));
        assert_eq!(model.focus(), GridFocus::Tiles);
        assert_eq!(model.selected, 17);
    }

    #[test]
    fn returning_from_the_next_section_enters_the_open_album_from_below() {
        let (mut model, clock) = grid();
        let at = Time(2.);
        model.select(49, &clock, Time(1.));
        model.open(AlbumKey(49), details(1), &clock, Time(1.));
        model.prepare(at, WIDTH, HEIGHT, 0., &clock);
        assert!(model.step(GridStep::Down, &clock, at));
        assert!(!model.step(GridStep::Down, &clock, at));
        model.focus_tile(49, &clock, at);
        assert_eq!(model.open_index(), Some(49));
        assert!(model.enter_section_from_below(&clock, at));
        assert!(model.in_tracks());
        assert_eq!(model.track_cursor(), Some((AlbumKey(49), 0)));
    }

    #[test]
    fn steps_go_into_the_open_album_and_out_again() {
        let (mut model, clock) = grid();
        let at = Time(1.0);
        // Album 7 (row 1, column 2) is open with 6 tracks, track 4 playing.
        model.select(7, &clock, at);
        let mut playing = details(6);
        playing.playing = Some(4);
        model.open(AlbumKey(7), playing, &clock, at);
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(!model.in_tracks());

        // The 6 tracks list in two columns of three. Down from the open row lands on
        // the first track, whichever column is under the cursor, not on the playing one.
        assert!(model.step(GridStep::Down, &clock, at));
        assert!(model.in_tracks());
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 0)));
        assert!(model.step(GridStep::Down, &clock, at));
        assert!(model.step(GridStep::Down, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 2)));
        // Down from the last track goes to the cover below the selected one.
        assert!(model.step(GridStep::Down, &clock, at));
        assert!(!model.in_tracks());
        assert_eq!(model.selected, 12);
        // Up from the row below comes back into the bottom of that column.
        assert!(model.step(GridStep::Up, &clock, at));
        assert!(model.in_tracks());
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 5)));
        assert!(model.move_track_cursor(isize::MIN, &clock, at));
        // Up from the first track goes to the links under the title, then out.
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Meta);
        assert_eq!(model.meta_cursor(), Some((AlbumKey(7), MetaStop::Link(1))));
        assert!(model.step(GridStep::Right, &clock, at));
        assert_eq!(model.meta_cursor(), Some((AlbumKey(7), MetaStop::Link(2))));
        assert!(!model.step(GridStep::Right, &clock, at), "the plain text is no link");
        assert!(model.activate_meta(&clock, at));
        assert_eq!(model.take_events().last(), Some(&GridEvent::LinkActivated { album: AlbumKey(7), link: 2 }));
        // Out of the panel upwards lands on the open album's row, in the cursor's column.
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Tiles);
        assert_eq!(model.selected, 7);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.selected, 2, "and goes on up through the grid");
        model.select(6, &clock, at);
        assert!(model.step(GridStep::Down, &clock, at), "a neighbour in the open row also leads into the tracks");
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 0)), "column 1 of 5 is over the first column");
        assert!(model.step(GridStep::Up, &clock, at));
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.selected, 6);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.selected, 1);
        // Closing the album takes the cursor out of the tracks for good.
        model.select(7, &clock, at);
        model.step(GridStep::Down, &clock, at);
        model.close(&clock, Time(3.0));
        assert!(!model.in_tracks());
    }

    /// Walks into an open album's track list from below and from above, in grids
    /// whose panels list the tracks in one, two and three columns, and checks that the
    /// cursor goes through the panel and on, never back and forth.
    #[test]
    fn the_track_list_is_walked_through_from_below_and_from_above() {
        for (width, tracks, expected_columns) in [(520.0, 9, 1), (WIDTH, 12, 2), (1100.0, 24, 3)] {
            let clock = Clock::new();
            let mut model = Model::new(albums(0..60));
            model.prepare(Time(0.0), width, HEIGHT, 0.0, &clock);
            let cols = model.cols;
            let at = Time(1.0);
            // The album in row 1, column 1 is open.
            let open = cols + 1;
            model.select(open, &clock, at);
            model.open(AlbumKey(open as u64), details(tracks), &clock, at);
            model.prepare(Time(2.0), width, HEIGHT, 0.0, &clock);
            let geometry = PanelGeometry::new(model.panel_width(), &panel::lines(&details(tracks).tracks), false);
            assert_eq!(geometry.columns, expected_columns, "{width}");
            for column in 0..cols {
                let under = ((column as f32 + 0.5) / cols as f32 * geometry.columns as f32) as usize;
                let lines = geometry.column(under);

                // From the row below: into the bottom of the column above the cursor,
                // up through it, out over the links to the album's row, and on up.
                model.select(2 * cols + column, &clock, at);
                assert!(model.step(GridStep::Up, &clock, at));
                assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), lines.end - 1)), "{width} {column}");
                for track in (lines.start..lines.end - 1).rev() {
                    assert!(model.step(GridStep::Up, &clock, at));
                    assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), track)));
                }
                assert!(model.step(GridStep::Up, &clock, at));
                assert_eq!(model.focus(), GridFocus::Meta);
                assert!(model.step(GridStep::Up, &clock, at));
                assert_eq!((model.focus(), model.selected), (GridFocus::Tiles, cols + column), "the album's row");
                assert!(model.step(GridStep::Up, &clock, at));
                assert_eq!(model.selected, column, "on up through the grid");

                // From the album's row: onto the first track whatever the column,
                // down through the first column and out to the row below.
                let first = geometry.column(0);
                model.select(cols + column, &clock, at);
                assert!(model.step(GridStep::Down, &clock, at));
                assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), 0)), "{width} {column}");
                for track in first.start + 1..first.end {
                    assert!(model.step(GridStep::Down, &clock, at));
                    assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), track)));
                }
                assert!(model.step(GridStep::Down, &clock, at));
                assert_eq!((model.focus(), model.selected), (GridFocus::Tiles, 2 * cols + column), "the row below");
            }
            // Sideways steps go from column to column, keeping the row.
            if geometry.columns > 1 {
                model.select(cols, &clock, at);
                assert!(model.step(GridStep::Down, &clock, at));
                assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), 0)));
                for column in 1..geometry.columns {
                    assert!(model.step(GridStep::Right, &clock, at));
                    assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), geometry.column(column).start)));
                }
                assert!(!model.step(GridStep::Right, &clock, at), "the last column is the edge");
            }
        }
    }

    #[test]
    fn sideways_steps_stop_at_the_edges() {
        let (mut model, clock) = grid();
        let at = Time(1.0);
        model.select(5, &clock, at);
        assert!(!model.step(GridStep::Left, &clock, at), "column 0 is the left edge");
        assert!(model.step(GridStep::Right, &clock, at));
        assert_eq!(model.selected, 6);
        model.select(9, &clock, at);
        assert!(!model.step(GridStep::Right, &clock, at), "the last column is the right edge");
        model.select(49, &clock, at);
        assert!(!model.step(GridStep::Right, &clock, at), "so is the last album");

        // In the tracks, sideways steps change columns: 30 tracks list 15 per column.
        model.select(2, &clock, at);
        model.open(AlbumKey(2), details(30), &clock, at);
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        model.step(GridStep::Down, &clock, at);
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 0)), "the first track");
        model.move_track_cursor(3, &clock, at);
        assert!(!model.step(GridStep::Left, &clock, at));
        assert!(model.step(GridStep::Right, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 18)));
        assert!(!model.step(GridStep::Right, &clock, at), "two columns only");
        assert!(model.step(GridStep::Left, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 3)));
    }

    #[test]
    fn appending_a_page_keeps_the_ring_and_scroll_in_flight() {
        let (mut model, clock) = grid();
        model.select(45, &clock, Time(0.));
        model.select(46, &clock, Time(0.01));
        let now = Time(0.02);
        let x = model.ring.0.value(now);
        let target = model.scroll.target();
        assert_ne!(x, 0.);
        assert!(model.scroll.moving(now));
        model.append_tiles(albums(50..75));
        assert_eq!(model.index_of(AlbumKey(74)), Some(74));
        assert_eq!(model.selected, 46);
        assert_eq!(model.ring.0.value(now), x);
        assert_eq!(model.scroll.target(), target);
        assert!(model.scroll.moving(now));
    }

    #[test]
    fn the_page_owns_scroll_during_panel_animation_and_track_navigation() {
        let (mut model, clock) = grid();
        model.page_offset = Some(0.);
        model.open(AlbumKey(0), details(100), &clock, Time(0.));
        let opening = model.prepare(Time(0.05), WIDTH, HEIGHT, 0., &clock);
        assert!(opening.layout.total_height(false) < opening.layout.total_height(true));
        model.prepare(Time(1.), WIDTH, HEIGHT, 0., &clock);
        model.step(GridStep::Down, &clock, Time(1.));
        model.move_track_cursor(40, &clock, Time(1.));
        model.page_offset = Some(240.);
        let frame = model.prepare(Time(1.2), WIDTH, HEIGHT, 0., &clock);
        assert_eq!(frame.scroll, 240.);
        assert!(model.cursor_band(&frame.layout).is_some());
        model.close(&clock, Time(2.));
        let closing = model.prepare(Time(2.05), WIDTH, HEIGHT, 0., &clock);
        assert!(closing.layout.total_height(false) > closing.layout.total_height(true));
    }

    #[test]
    fn new_colours_for_the_same_albums_leave_a_scroll_alone() {
        let (mut model, clock) = grid();
        model.select(49, &clock, Time(0.0));
        let target = model.scroll.target();
        assert!(model.scroll.moving(Time(0.01)), "the scroll is under way");
        let mut recoloured = albums(0..50);
        recoloured[3].colors = CoverColors::single(Rgb::hex(0x2040a0));
        model.set_albums(recoloured, Time(0.01));
        assert_eq!(model.scroll.target(), target, "still heading for the selection");
        assert_eq!(model.albums[3].colors, CoverColors::single(Rgb::hex(0x2040a0)));
        assert_eq!(model.selected, 49);
    }

    #[test]
    fn a_page_is_the_rows_that_fit() {
        let (model, _) = grid();
        let pitch = model.layout(Time(0.0)).expect("laid out").row_pitch();
        assert_eq!(model.page(), (HEIGHT / pitch).floor() as isize);
        assert_eq!(model.half_page(), (model.page() / 2).max(1));
    }

    #[test]
    fn refreshing_a_group_follows_the_open_album_and_exits_a_removed_card() {
        let (mut model, clock) = grid();
        let key = AlbumKey(7);
        let album = AlbumKey(1001);
        model.select(7, &clock, Time(1.0));
        model.open_group(key, group(1000..1003), &clock, Time(1.0));
        model.open_group_album(key, album, details(5), &clock, Time(2.0));
        model.focus = GridFocus::Tracks;
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.refresh_group(key, group(999..1003), &clock, Time(4.0)));
        assert_eq!(model.strip_selection(), Some(album));
        assert_eq!(model.focus(), GridFocus::Tracks);
        let open = model.open_panel().unwrap().group().unwrap().open.as_ref().unwrap();
        assert_eq!((open.0, open.1.key), (2, album));
        assert!(model.ranges.is_none());
        assert!(model.refresh_group(key, group([999, 1000, 1002]), &clock, Time(5.0)));
        assert!(!model.group_album_open());
        assert_eq!(model.focus(), GridFocus::Strip);
        assert_eq!(model.strip_selection(), Some(AlbumKey(1002)));
        assert!(!model.refresh_group(key, group([999, 1000, 1002]), &clock, Time(6.0)));
    }

    #[test]
    fn a_group_album_sizes_its_cover_to_the_card_and_rejects_late_artwork() {
        let (mut model, clock) = grid();
        let key = AlbumKey(7);
        let first = AlbumKey(1000);
        let second = AlbumKey(1001);
        model.open_group(key, group(1000..1002), &clock, Time(1.0));
        assert!(model.open_group_album(key, first, details(1), &clock, Time(2.0)));
        let group = model.open_panel().unwrap().group().unwrap();
        for (width, cover) in [(680.0, 200.0), (480.0, 132.0), (479.0, 0.0)] {
            let card = group.geometry(width).album.unwrap();
            assert_eq!(card.cover, cover);
            assert!(card.height >= cover + 2.0 * panel::PAD);
        }
        assert!(model.set_large_cover(first, image()));
        assert!(model.open_group_album(key, second, details(1), &clock, Time(3.0)));
        assert!(model.set_large_cover(second, image()));
        assert!(!model.set_large_cover(first, image()));
        assert_eq!(model.large_cover.unwrap().0, second);
    }

    #[test]
    fn returning_from_the_playing_track_restores_the_cover_or_link_in_the_same_album() {
        let (mut model, clock) = grid();
        let at = Time(1.0);
        model.open(AlbumKey(0), details(5), &clock, at);
        let cover = model.saved_cursor();
        assert!(model.put_track_cursor(3, &clock, at));
        assert!(model.restore_cursor(cover, &clock, at));
        assert_eq!(model.focus(), GridFocus::Tiles);
        assert_eq!(model.open_album(), Some(AlbumKey(0)));
        assert!(model.enter_meta(&clock, at));
        assert!(model.step(GridStep::Right, &clock, at));
        let link = model.saved_cursor();
        assert_eq!(link, GridCursor::Meta(1));
        assert!(model.put_track_cursor(3, &clock, at));
        assert!(model.restore_cursor(link, &clock, at));
        assert_eq!(model.saved_cursor(), link);
    }

    #[test]
    fn returning_to_a_group_finds_the_album_by_key_after_reordering() {
        let (mut model, clock) = grid();
        let at = Time(1.0);
        model.open_group(AlbumKey(0), group(1000..1003), &clock, at);
        assert!(model.select_in_group(1, &clock, at));
        let cursor = model.saved_cursor();
        model.close(&clock, at);
        model.open_group(AlbumKey(0), group(1001..1004), &clock, Time(2.0));
        assert!(model.restore_cursor(cursor, &clock, Time(2.0)));
        assert_eq!(model.focus(), GridFocus::Strip);
        assert_eq!(model.strip_selection(), Some(AlbumKey(1001)));
    }

    #[test]
    fn a_group_opens_its_albums_and_an_album_among_them() {
        let (mut model, clock) = grid();
        let at = Time(1.0);
        model.select(7, &clock, at);
        model.open_group(AlbumKey(7), group(1000..1012), &clock, at);
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let closed_height = panel_height(&model, Time(2.0));
        // The covers of the albums on screen in the row are wanted.
        let ranged = model.take_events().into_iter().find_map(|event| match event {
            GridEvent::RangeChanged { nearby, .. } => Some(nearby),
            _ => None,
        });
        assert!(ranged.expect("a range is reported").contains(&AlbumKey(1000)));
        assert!(model.wants_cover(AlbumKey(1003)));

        // Down enters the row of albums, sideways walks it.
        assert!(model.step(GridStep::Down, &clock, at));
        assert_eq!(model.focus(), GridFocus::Strip);
        assert_eq!(model.strip_selection(), Some(AlbumKey(1000)));
        assert!(!model.step(GridStep::Left, &clock, at));
        assert!(model.step(GridStep::Right, &clock, at));
        assert_eq!(model.strip_selection(), Some(AlbumKey(1001)));
        // Enter asks for the album, which opens under the row.
        assert!(model.activate_strip(1, &clock, at));
        assert_eq!(
            model.take_events(),
            vec![GridEvent::GroupAlbumOpenRequested { group: AlbumKey(7), album: AlbumKey(1001) }]
        );
        assert!(model.open_group_album(AlbumKey(7), AlbumKey(1001), details(5), &clock, Time(2.0)));
        let group = model.open_panel().unwrap().group().unwrap();
        let row = |time| group.painted_geometry(model.panel_width(), Time(time)).row_top(1);
        assert!(row(2.0) < row(2.06) && row(2.06) < row(3.0));
        assert!(panel_height(&model, Time(4.0)) > closed_height, "the panel grows for the tracks");
        // Down goes into its tracks, up through the links back to the row.
        assert!(model.step(GridStep::Down, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1001), 0)));
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Meta);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Strip);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Tiles);
        // From the row below, up lands on the group's last row of albums, then the row
        // above it, then the bottom of the card opened under the first row.
        model.select(12, &clock, at);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!((model.focus(), model.strip_selection()), (GridFocus::Strip, Some(AlbumKey(1011))));
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.strip_selection(), Some(AlbumKey(1006)));
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1001), 2)), "the last track of the first column");
        assert_eq!(model.focus(), GridFocus::Tracks);
        // Down from the bottom of the card goes on to the row of albums below it.
        assert!(model.step(GridStep::Down, &clock, at));
        assert_eq!((model.focus(), model.strip_selection()), (GridFocus::Strip, Some(AlbumKey(1006))));
        // Sideways steps stay within a row.
        assert!(model.step(GridStep::Left, &clock, at));
        assert_eq!(model.strip_selection(), Some(AlbumKey(1005)));
        assert!(!model.step(GridStep::Left, &clock, at), "the row's first album is its edge");
        // Enter on the opened album again closes it; the group stays open.
        assert!(model.activate_strip(1, &clock, Time(5.0)));
        assert!(!model.group_album_open());
        assert_eq!(model.open_album(), Some(AlbumKey(7)));
        assert_eq!(model.focus(), GridFocus::Strip);
    }

    #[test]
    fn shrinking_the_view_keeps_the_group_cursor_instead_of_its_parent_tile() {
        let (mut model, clock) = grid();
        model.open_group(AlbumKey(0), group(1000..1030), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.select_in_group(14, &clock, Time(2.1)));
        for step in 1..=5 {
            let at = Time(2.1 + step as f64 * 0.02);
            model.prepare(at, WIDTH, HEIGHT - step as f32 * 8.0, 0.0, &clock);
            let layout = model.layout(at).unwrap();
            let (top, height) = model.cursor_band(&layout).unwrap();
            assert!(top + height <= model.scroll.target() + layout.clear_height() + 0.1);
        }
    }

    #[test]
    fn a_large_group_asks_only_for_the_covers_of_rows_on_screen() {
        let (mut model, clock) = grid();
        model.select(0, &clock, Time(0.5));
        model.open_group(AlbumKey(0), group(1000..1600), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let nearby = model
            .take_events()
            .into_iter()
            .filter_map(|event| match event {
                GridEvent::RangeChanged { nearby, .. } => Some(nearby),
                _ => None,
            })
            .next_back()
            .expect("a range is reported");
        let inner: Vec<&AlbumKey> = nearby.iter().filter(|key| key.0 >= 1000).collect();
        assert!(!inner.is_empty() && inner.len() < 60, "{} of 600", inner.len());
        assert!(model.wants_cover(AlbumKey(1599)), "covers of the whole group may still be given");
    }

    #[test]
    fn late_cover_colors_glide_into_an_open_album() {
        let (mut model, clock) = grid();
        let key = AlbumKey(0);
        let before = model.albums[0].colors;
        model.open(key, details(3), &clock, Time(1.));
        let target = CoverColors::single(Rgb::hex(0x20acab));
        model.set_colors(key, target);
        model.prepare(Time(2.), WIDTH, HEIGHT, 0., &clock);
        let tint = |model: &Model, now| model.open_panel().unwrap().tint.at(now);
        assert_eq!(tint(&model, Time(2.)), before);
        let middle = tint(&model, Time(2.4));
        assert_ne!(middle, before);
        assert_ne!(middle, target);
        model.set_colors(key, before);
        model.prepare(Time(2.4), WIDTH, HEIGHT, 0., &clock);
        assert_eq!(tint(&model, Time(2.4)), middle);
        assert_eq!(tint(&model, Time(3.2)), before);
    }

    #[test]
    fn the_panel_of_a_group_takes_the_colours_of_the_album_under_the_cursor() {
        let (mut model, clock) = grid();
        let mut details = group(1000..1004);
        details.albums[2].colors = CoverColors::single(Rgb::hex(0x10a040));
        model.select(0, &clock, Time(0.5));
        model.open_group(AlbumKey(0), details, &clock, Time(1.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        let tint = |model: &Model, now| model.open_panel().map(|panel| panel.tint.at(now));
        assert_eq!(tint(&model, Time(1.0)), Some(model.albums[0].colors), "the group's own at first");
        model.step(GridStep::Down, &clock, Time(2.0));
        model.step(GridStep::Right, &clock, Time(2.0));
        model.step(GridStep::Right, &clock, Time(2.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let waiting = tint(&model, Time(2.1)).expect("a group is open");
        assert_eq!(waiting, model.albums[0].colors, "it waits a moment first");
        let midway = tint(&model, Time(2.4)).expect("a group is open");
        assert_ne!(midway, CoverColors::single(Rgb::hex(0x10a040)), "it glides");
        assert_ne!(midway, model.albums[0].colors);
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(tint(&model, Time(3.0)), Some(CoverColors::single(Rgb::hex(0x10a040))));
    }

    #[test]
    fn a_group_click_skips_the_keyboard_delay_and_reverses_from_the_current_tint() {
        let (mut model, mut clock) = grid();
        let red = CoverColors::single(Rgb::hex(0xdc3420));
        let blue = CoverColors::single(Rgb::hex(0x3074d8));
        let mut albums = group(1000..1002);
        albums.albums[0].colors = red;
        albums.albums[1].colors = blue;
        model.open_group(AlbumKey(0), albums, &clock, Time(1.0));
        let tint = |model: &Model, now| model.open_panel().unwrap().tint.at(now);
        let original = tint(&model, Time(2.0));
        model.select_in_group(0, &clock, Time(2.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(tint(&model, Time(2.04)), original);
        assert!(model.click_strip(0, &clock, Time(2.04)));
        model.prepare(Time(2.08), WIDTH, HEIGHT, 0.0, &clock);
        let middle = tint(&model, Time(2.08));
        assert_ne!(middle, original);
        assert_ne!(middle, red);
        assert!(model.click_strip(1, &clock, Time(2.08)));
        assert_eq!(tint(&model, Time(2.08)), middle);
        assert_eq!(tint(&model, Time(2.5)), blue);
        clock.set_reduce_motion(true);
        assert!(model.click_strip(0, &clock, Time(3.0)));
        assert_eq!(tint(&model, Time(3.0)), red);
        assert!(!model.click_strip(2, &clock, Time(3.0)));
    }

    #[test]
    fn the_group_ring_follows_columns_and_rows_without_jumping_on_retarget() {
        let (mut model, mut clock) = grid();
        model.open_group(AlbumKey(0), group(1000..1030), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.step(GridStep::Down, &clock, Time(2.0)));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);

        let at = Time(3.0);
        assert!(!model.prepare(at, WIDTH, HEIGHT, 0.0, &clock).moving);
        let (geometry, _) = model.group_cursor().expect("an open group");
        let origin = |model: &Model, now| {
            let group = model.open_panel().and_then(Panel::group).expect("an open group");
            group.cursor_cover_origin(&geometry, now)
        };
        let assert_continuous = |before: (f32, f32), after: (f32, f32)| {
            assert!((before.0 - after.0).abs() < 0.01 && (before.1 - after.1).abs() < 0.01, "{before:?} -> {after:?}");
        };
        let first = origin(&model, at);
        assert!(model.step(GridStep::Right, &clock, at));
        assert_eq!(model.strip_selection(), Some(AlbumKey(1001)));
        assert_eq!(origin(&model, at), first);

        let midway = at.after(0.04);
        assert!(model.prepare(midway, WIDTH, HEIGHT, 0.0, &clock).moving);
        let across = origin(&model, midway);
        assert!(across.0 > first.0 && across.0 < geometry.cell_left(1));
        assert_eq!(across.1, first.1);

        assert!(model.step(GridStep::Down, &clock, midway));
        assert_eq!(model.strip_selection(), Some(AlbumKey(1001 + geometry.cols as u64)));
        assert_continuous(across, origin(&model, midway));
        let down = midway.after(0.04);
        let between_rows = origin(&model, down);
        assert!(between_rows.1 > first.1 && between_rows.1 < geometry.row_top(1));
        assert!(model.step(GridStep::Left, &clock, down));
        assert_eq!(model.strip_selection(), Some(AlbumKey(1000 + geometry.cols as u64)));
        assert_continuous(between_rows, origin(&model, down));

        let landed = Time(4.0);
        assert!(!model.prepare(landed, WIDTH, HEIGHT, 0.0, &clock).moving);
        assert_eq!(origin(&model, landed), (first.0, geometry.row_top(1)));
        assert!(model.step(GridStep::Up, &clock, landed));
        assert_eq!(origin(&model, landed), (first.0, geometry.row_top(1)));
        clock.set_reduce_motion(true);
        model.prepare(landed, WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(origin(&model, landed), first);
        assert!(model.step(GridStep::Right, &clock, landed));
        assert_eq!(origin(&model, landed), (geometry.cell_left(1), first.1));
    }

    #[test]
    fn a_click_outlines_only_the_open_cover_until_it_closes() {
        let (mut model, clock) = grid();
        let cover = |album, opacity| Some(TileRing { album, opacity, pulse: 0. });
        let closed = model.cursor_frame(false, true, Time(0.));
        assert_eq!(closed.tile, None);
        assert_eq!(closed.target, None);

        // Interrupt a keyboard step, switch along the row, then cross rows.
        model.step(GridStep::Right, &clock, Time(1.));
        for (album, now) in [(3, Time(1.02)), (2, Time(1.07)), (6, Time(1.12))] {
            model.activate(album, &clock, now);
            model.open(AlbumKey(album as u64), details(3), &clock, now);
            model.prepare(now, WIDTH, HEIGHT, 0., &clock);
            let frame = model.cursor_frame(false, true, now);
            assert_eq!(frame.tile, cover(album, 0.));
            assert_eq!(frame.focus, None);
            assert_eq!(frame.target, Some(Target::Tiles));
            assert_eq!(model.ring.0.value(now), 0.);
            assert_eq!(model.ring.1.value(now), 0.);
            let mut last = 0.;
            for delay in [0.016, 0.035] {
                let at = now.after(delay);
                assert!(model.prepare(at, WIDTH, HEIGHT, 0., &clock).moving);
                let ring = model.cursor_frame(false, true, at).tile.unwrap();
                assert_eq!(ring.album, album);
                assert!(last < ring.opacity && ring.opacity < 1.);
                assert_eq!((model.ring.0.value(at), model.ring.1.value(at)), (0., 0.));
                last = ring.opacity;
            }
        }

        let now = Time(2.);
        assert!(!model.prepare(now, WIDTH, HEIGHT, 0., &clock).moving);
        assert_eq!(model.cursor_frame(false, true, now).tile, cover(6, OPEN_COVER_ALPHA));
        model.open(AlbumKey(6), details(4), &clock, now);
        assert_eq!(model.cursor_frame(false, true, now).tile, cover(6, OPEN_COVER_ALPHA));
        model.focus_tile(7, &clock, now);
        assert_eq!(model.cursor_frame(false, false, now).tile, cover(6, OPEN_COVER_ALPHA));
        assert_eq!(model.cursor_frame(false, true, now).target, None);
        model.activate(6, &clock, now);
        let closing = model.cursor_frame(false, true, now);
        assert_eq!(closing.tile, None);
        assert_eq!(closing.target, None);
        assert_eq!(model.cursor_frame(true, true, now).tile, cover(6, 1.));
        assert_eq!(model.cursor_frame(true, false, now).tile.unwrap().opacity, 0.55);

        // Reopening during collapse keeps the tracks but starts a fresh outline.
        let reopen = now.after(0.04);
        model.activate(6, &clock, reopen);
        model.open(AlbumKey(6), details(4), &clock, reopen);
        assert_eq!(model.cursor_frame(false, true, reopen).tile, cover(6, 0.));
        assert_eq!(
            model.cursor_frame(false, true, reopen.after(Motion::FADE.seconds)).tile,
            cover(6, OPEN_COVER_ALPHA)
        );
    }

    #[test]
    fn a_click_in_a_group_outlines_the_open_album_until_the_card_closes() {
        let (mut model, clock) = grid();
        model.open_group(AlbumKey(0), group(1000..1004), &clock, Time(1.));
        model.prepare(Time(2.), WIDTH, HEIGHT, 0., &clock);
        for index in [1, 2] {
            let now = Time(2. + index as f64 * 0.05);
            model.activate_strip(index, &clock, now);
            model.open_group_album(AlbumKey(0), AlbumKey(1000 + index as u64), details(3), &clock, now);
            model.prepare(now, WIDTH, HEIGHT, 0., &clock);
            let frame = model.cursor_frame(false, true, now);
            assert_eq!(frame.tile, None);
            assert_eq!(frame.group_album, Some(TileRing { album: index, opacity: 0., pulse: 0. }));
            assert_eq!(frame.target, Some(Target::Strip));
            assert_eq!(frame.focus, None);
            let at = now.after(0.03);
            let ring = model.cursor_frame(false, true, at).group_album.unwrap();
            assert_eq!(ring.album, index);
            assert!(0. < ring.opacity && ring.opacity < 1.);
            let group = model.open_panel().unwrap().group().unwrap();
            assert_eq!((group.ring.0.value(at), group.ring.1.value(at)), (0., 0.));
        }
        model.open_group_album(AlbumKey(0), AlbumKey(1002), details(4), &clock, Time(3.));
        assert_eq!(model.cursor_frame(false, true, Time(3.)).group_album.unwrap().opacity, OPEN_COVER_ALPHA);
        model.activate_strip(2, &clock, Time(3.));
        let closing = model.cursor_frame(false, true, Time(3.));
        assert_eq!(closing.tile, None);
        assert_eq!(closing.group_album, None);
        assert_eq!(closing.target, None);
        assert_eq!(model.cursor_frame(true, true, Time(3.)).target, Some(Target::Strip));
        let reopen = Time(3.04);
        model.activate_strip(2, &clock, reopen);
        model.open_group_album(AlbumKey(0), AlbumKey(1002), details(4), &clock, reopen);
        assert_eq!(model.cursor_frame(false, true, reopen).group_album.unwrap().opacity, 0.);
        assert!(!model.prepare(Time(5.), WIDTH, HEIGHT, 0., &clock).moving);
        assert_eq!(model.cursor_frame(false, true, Time(5.)).group_album.unwrap().opacity, OPEN_COVER_ALPHA);
    }

    #[test]
    fn a_step_during_the_fade_carries_the_ring_from_the_clicked_tile() {
        for (step, target) in [(GridStep::Left, 5), (GridStep::Right, 7), (GridStep::Up, 1)] {
            let (mut model, clock) = grid();
            let click = Time(1.);
            model.activate(6, &clock, click);
            model.open(AlbumKey(6), details(3), &clock, click);
            model.prepare(click, WIDTH, HEIGHT, 0., &clock);
            let at = click.after(0.04);
            let clicked = model.cursor_frame(false, true, at).tile.unwrap();
            assert!(0. < clicked.opacity && clicked.opacity < OPEN_COVER_ALPHA);
            assert!(model.step(step, &clock, at));
            model.resume_cover(&clock, at);
            let layout = model.prepare(at, WIDTH, HEIGHT, 0., &clock).layout;
            let moved = model.cursor_frame(true, true, at).tile.unwrap();
            assert_eq!(moved.album, target);
            assert_eq!(moved.opacity, clicked.opacity);
            let x = layout.column_left(target % layout.cols) + model.ring.0.value(at);
            let y = layout.row_top(layout.row_of(target), false) + model.ring.1.value(at);
            assert!((x - layout.column_left(6 % layout.cols)).abs() < 0.001);
            assert!((y - layout.row_top(layout.row_of(6), false)).abs() < 0.001);
            let end = Time(2.);
            assert!(!model.prepare(end, WIDTH, HEIGHT, 0., &clock).moving);
            assert_eq!(model.cursor_frame(true, true, end).tile.unwrap().opacity, 1.);
            assert_eq!((model.ring.0.value(end), model.ring.1.value(end)), (0., 0.));
        }
    }

    #[test]
    fn a_group_cover_hands_its_fade_to_the_first_keyboard_step() {
        for reduce in [false, true] {
            let (mut model, mut clock) = grid();
            clock.set_reduce_motion(reduce);
            model.open_group(AlbumKey(0), group(1000..1004), &clock, Time(1.));
            let click = Time(2.);
            model.activate_strip(1, &clock, click);
            model.open_group_album(AlbumKey(0), AlbumKey(1001), details(3), &clock, click);
            model.prepare(click, WIDTH, HEIGHT, 0., &clock);
            let at = click.after(0.03);
            let frame = model.cursor_frame(false, true, at);
            let clicked = frame.group_album.unwrap();
            assert_eq!(frame.target, Some(Target::Strip));
            assert_eq!(clicked.opacity == OPEN_COVER_ALPHA, reduce);
            assert!(model.step(GridStep::Right, &clock, at));
            model.resume_cover(&clock, at);
            model.prepare(at, WIDTH, HEIGHT, 0., &clock);
            let moved = model.cursor_frame(true, true, at);
            assert_eq!(moved.target, Some(Target::Strip));
            assert_eq!(moved.group_album, None);
            assert_eq!(model.inner_shown(at), if reduce { 1. } else { clicked.opacity });
            let (geometry, selected) = model.group_cursor().unwrap();
            assert_eq!(selected, 2);
            let group = model.open_panel().unwrap().group().unwrap();
            let x = group.cursor_cover_origin(&geometry, at).0;
            assert!((x - geometry.cell_left(if reduce { 2 } else { 1 })).abs() < 0.001);
        }
    }

    #[test]
    fn the_first_keyboard_step_after_a_click_starts_at_the_open_cover() {
        for reduce in [false, true] {
            let (mut model, mut clock) = grid();
            clock.set_reduce_motion(reduce);
            model.open(AlbumKey(0), details(3), &clock, Time(1.));
            model.put_track_cursor(1, &clock, Time(2.));
            model.prepare(Time(2.), WIDTH, HEIGHT, 0., &clock);
            assert_eq!(model.cursor_frame(true, true, Time(2.)).tile, None);
            assert_eq!(model.cursor_frame(false, true, Time(2.)).tile.unwrap().album, 0);

            let click = Time(3.);
            model.activate(1, &clock, click);
            model.open(AlbumKey(1), details(3), &clock, click);
            model.prepare(click, WIDTH, HEIGHT, 0., &clock);
            let clicked = model.cursor_frame(false, true, click);
            let ring = clicked.tile.unwrap();
            assert_eq!(ring.album, 1);
            assert_eq!(ring.opacity, if reduce { OPEN_COVER_ALPHA } else { 0. });
            let from = clicked.target.unwrap();
            assert_eq!(from, Target::Tiles);

            let at = click.after(0.016);
            let opacity = model.cursor_frame(false, true, at).tile.unwrap().opacity;
            if !reduce {
                assert!(0. < opacity && opacity < 1.);
            }
            let down = click.after(0.032);
            assert!(!model.reveal_hidden_cursor(&clock, down));
            assert!(model.step(GridStep::Down, &clock, down));
            model.prepare(down, WIDTH, HEIGHT, 0., &clock);
            let moved = model.cursor_frame(true, true, down);
            let to = moved.target.unwrap();
            assert_eq!(to, Target::Track(AlbumKey(1), 0));
            assert_eq!(moved.tile, None);
            let cover = cover_ring(Default::default(), 12., Palette::neutral().text, opacity);
            assert_eq!(cover.border_alpha, opacity);
            assert_eq!(cover.glow_alpha, 0.3 * opacity);
            let row = Shape::ring(Default::default(), 6., 1., 0.72, 0.);
            let morph = Morph::retarget(None, from, to, cover, &clock, down).unwrap();
            assert_eq!(morph.moving(down), !reduce);
            assert_eq!(morph.at(&row, down), if reduce { row } else { cover });
            let next = morph.at(&row, down.after(0.016));
            if !reduce {
                assert!(row.radius < next.radius && next.radius < cover.radius);
            }
        }
    }

    #[test]
    fn one_cursor_shows_and_the_tile_ring_has_no_old_motion_after_leaving_a_panel() {
        let (mut model, clock) = grid();
        model.select(0, &clock, Time(0.5));
        model.open_group(AlbumKey(0), group(1000..1004), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.ring_shown(Time(2.0)), 1.0);
        // Into the group's row: the grid's ring is gone at once, the row's fades in.
        model.step(GridStep::Down, &clock, Time(3.0));
        model.step(GridStep::Right, &clock, Time(3.0));
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.focus(), GridFocus::Strip);
        assert_eq!(model.ring_shown(Time(3.0)), 0.0);
        assert!(model.inner_shown(Time(3.0)) < 0.5);
        assert_eq!(model.inner_shown(Time(4.0)), 1.0);
        // A prior tile move must not steer the destination during the handoff.
        model.ring.0.displace(Time(4.96), 150.0, Spring::RING);
        model.ring.1.displace(Time(4.96), 50.0, Spring::RING);
        model.step(GridStep::Up, &clock, Time(5.0));
        model.prepare(Time(5.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.focus(), GridFocus::Tiles);
        assert_eq!(model.inner_shown(Time(5.0)), 0.0);
        assert_eq!(model.ring.0.value(Time(5.0)), 0.0);
        assert_eq!(model.ring.1.value(Time(5.0)), 0.0);
        assert_eq!(model.ring_shown(Time(6.0)), 1.0);
    }

    #[test]
    fn closing_from_a_track_returns_to_its_album_even_after_entering_from_another_tile() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(7), details(12), &clock, Time(1.));
        model.select(6, &clock, Time(2.));
        assert!(model.step(GridStep::Down, &clock, Time(3.)));
        assert!(model.in_tracks());
        assert!(model.close(&clock, Time(4.)));
        assert_eq!(model.selected, 7);
        assert!(!model.in_tracks());
    }

    #[test]
    fn short_window_opens_on_the_panel_and_returns_to_the_tile() {
        let clock = Clock::new();
        let mut model = Model::new(albums(0..15));
        model.prepare(Time(0.0), 500.0, 250.0, 0.0, &clock);
        model.open(AlbumKey(0), details(8), &clock, Time(0.2));
        let layout = model.layout(Time(1.0)).unwrap();
        let top = layout.panel_top(0, true) - model.scroll.target();
        assert!(
            top >= 0.0
                && top + panel::PAD + panel::TITLE + panel::META + panel::LIST_GAP + panel::LINE
                    <= layout.clear_height(),
            "panel at {top}"
        );
        assert!(!model.reveal_hidden_cursor(&clock, Time(1.1)));
        model.close(&clock, Time(1.2));
        assert_eq!(model.scroll.target(), 0.0);
    }

    #[test]
    fn an_action_after_scrolling_away_reveals_the_tile_once() {
        let (mut model, clock) = grid();
        assert!(!model.reveal_hidden_cursor(&clock, Time(1.0)));
        model.restore_scroll(1200.0, Time(1.0));
        assert!(model.reveal_hidden_cursor(&clock, Time(1.1)));
        assert_eq!(model.selected, 0);
        assert!(!model.reveal_hidden_cursor(&clock, Time(1.2)));
        model.select(27, &clock, Time(1.3));
        assert!(!model.reveal_hidden_cursor(&clock, Time(1.31)));
    }

    #[test]
    fn jumping_to_the_same_tile_leaves_the_tracks_open() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(0), details(12), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.step(GridStep::Down, &clock, Time(2.0)));
        assert_eq!(model.focus(), GridFocus::Tracks);
        assert!(model.focus_tile(0, &clock, Time(3.0)));
        model.land(false, &clock, Time(3.0));
        assert_eq!(model.focus(), GridFocus::Tiles);
        assert_eq!(model.open_index(), Some(0));
    }

    #[test]
    fn the_wheel_scrolls_past_an_open_album_with_the_cursor_in_it() {
        let (mut model, clock) = grid();
        model.select(6, &clock, Time(0.5));
        model.open(AlbumKey(6), details(12), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.step(GridStep::Down, &clock, Time(2.0)));
        assert_eq!(model.focus(), GridFocus::Tracks);
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        let before = model.scroll.value(Time(3.0));
        let delta = ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-400.0)));
        assert!(model.scroll_by(delta, &clock, Time(3.0)));
        for frame in 1..30 {
            model.prepare(Time(3.0 + frame as f64 / 60.0), WIDTH, HEIGHT, 0.0, &clock);
        }
        let after = model.scroll.value(Time(3.5));
        assert!(after > before + 300.0, "{before} -> {after}: the view stays where the wheel took it");
        assert_eq!(model.focus(), GridFocus::Tracks, "and the cursor where it was");
        let layout = model.layout(Time(3.5)).unwrap();
        let (top, height) = model.cursor_band(&layout).unwrap();
        model.restore_scroll(top + height + 10.0, Time(3.55));
        assert!(model.scroll.target() >= top + height);
        assert!(model.reveal_hidden_cursor(&clock, Time(3.6)));
        assert!(!model.reveal_hidden_cursor(&clock, Time(3.7)));
    }

    #[test]
    fn a_letter_jump_puts_its_first_album_at_the_top() {
        let (mut model, clock) = grid();
        assert!(model.select_at_top(27, &clock, Time(1.0)));
        assert_eq!(model.selected, 27);
        let layout = model.layout(Time(5.0)).expect("laid out");
        let goal = layout.row_top(layout.row_of(27), true) - model.metrics.pad_top;
        assert!((model.scroll.target() - goal).abs() < 0.01, "row 5 at the top, not at the bottom");
    }

    #[test]
    fn a_letter_jump_moves_the_cursor_out_of_the_open_album() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(0), details(12), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.put_track_cursor(2, &clock, Time(2.0)));
        assert_eq!(model.focus(), GridFocus::Tracks);

        assert!(model.select_at_top(27, &clock, Time(3.0)));
        model.land(true, &clock, Time(3.0));
        model.prepare(Time(5.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.focus(), GridFocus::Tiles);
        assert_eq!(model.open_index(), Some(0));
        assert!(!model.reveal_hidden_cursor(&clock, Time(5.0)));
        assert!(model.step(GridStep::Right, &clock, Time(5.0)));
        assert_eq!(model.selected, 28);
    }

    #[test]
    fn the_letter_index_follows_the_open_tile_while_reading_its_tracks() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(3), details(100), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let layout = model.layout(Time(2.0)).unwrap();
        for (scroll, expected) in [(0.0, 0), (layout.panel_top(0, false) + 60.0, 3), (layout.row_top(1, false), 5)] {
            model.restore_scroll(scroll, Time(3.0));
            model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
            assert_eq!(model.first_visible(), expected);
        }
    }

    #[test]
    fn after_a_letter_jump_the_row_at_the_top_is_the_one_jumped_to() {
        let (mut model, clock) = grid();
        model.prepare(Time(0.5), WIDTH, HEIGHT, 0.0, &clock);
        model.take_events();
        // The first tile of a letter in the middle of a row: the row before it ends
        // just inside the padding at the top, but it is not the row at the top.
        assert!(model.select_at_top(27, &clock, Time(1.0)));
        model.prepare(Time(5.0), WIDTH, HEIGHT, 0.0, &clock);
        let layout = model.layout(Time(5.0)).expect("laid out");
        let row = layout.albums_in(layout.row_of(27)..layout.row_of(27) + 1);
        let top = model
            .take_events()
            .into_iter()
            .filter_map(|event| match event {
                GridEvent::RangeChanged { top, .. } => Some(top),
                _ => None,
            })
            .next_back()
            .expect("a range is reported");
        assert_eq!(top, row);
        assert!(top.contains(&27));
        assert_eq!(model.first_visible(), row.start);
    }

    #[test]
    fn collages_follow_cached_and_fading_pictures_and_keep_shared_covers() {
        let clock = Clock::new();
        let mut tiles = albums(0..10);
        tiles[0].collage = vec![AlbumKey(100), AlbumKey(101), AlbumKey(1000)];
        tiles[1].collage = vec![AlbumKey(101)];
        let mut model = Model::new(tiles);
        model.open_group(AlbumKey(0), group(1000..1010), &clock, Time(0.0));
        let frame = model.prepare_layout(Time(1.0), WIDTH, HEIGHT, 0.0, 0.0, &clock);
        model.set_cover(AlbumKey(0), image(), None);
        model.set_cover(AlbumKey(1), image(), Some(Time(1.0)));
        model.report_range(&frame, Time(1.0));
        let keys = requested_covers(&mut model);
        assert!(!keys.contains(&AlbumKey(100)));
        assert!(keys.contains(&AlbumKey(101)), "the other tile is still fading");
        assert!(keys.contains(&AlbumKey(1000)), "the open strip uses this cover");

        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let keys = requested_covers(&mut model);
        assert!(!keys.contains(&AlbumKey(101)));
        assert!(keys.contains(&AlbumKey(1000)));
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.take_events().is_empty());
    }

    fn requested_covers(model: &mut Model) -> Vec<AlbumKey> {
        model
            .take_events()
            .into_iter()
            .find_map(|event| match event {
                GridEvent::RangeChanged { nearby, .. } => Some(nearby),
                _ => None,
            })
            .expect("a range is reported")
    }

    #[test]
    fn collages_return_under_outgoing_pictures_even_when_artwork_is_missing() {
        let clock = Clock::new();
        let mut model = Model::new(groups());
        let artist = AlbumKey(1000);
        let other = AlbumKey(1001);
        model.set_cover(artist, image(), None);
        model.set_cover(other, image(), None);
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(!requested_covers(&mut model).contains(&AlbumKey(100)));

        model.hide_artist_pictures(Time(0.1));
        model.report_range_again();
        model.prepare(Time(0.2), WIDTH, HEIGHT, 0.0, &clock);
        assert!(requested_covers(&mut model).contains(&AlbumKey(100)));
        assert!(!model.covers.contains_key(&artist));
        model.set_cover(AlbumKey(100), image(), Some(Time(0.2)));
        model.prepare(Time(0.3), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.outgoing[&artist].opacity(Time(0.3)), 1.0);
        model.prepare(Time(0.5), WIDTH, HEIGHT, 0.0, &clock);
        assert!((0.0..1.0).contains(&model.outgoing[&artist].opacity(Time(0.6))));
        model.prepare(Time(0.8), WIDTH, HEIGHT, 0.0, &clock);
        assert!(!model.outgoing.contains_key(&artist));
        assert_eq!(model.outgoing[&other].opacity(Time(0.8)), 1.0);
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.outgoing.is_empty());
    }

    #[test]
    fn artist_without_a_collage_fades_out_as_soon_as_pictures_are_disabled() {
        let clock = Clock::new();
        let mut tiles = groups();
        tiles[0].collage.clear();
        tiles[0].missing_cover = true;
        let key = tiles[0].key;
        let mut model = Model::new(tiles);
        model.set_cover(key, image(), None);
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        model.hide_artist_pictures(Time(0.1));
        model.prepare(Time(0.1), WIDTH, HEIGHT, 0.0, &clock);
        let opacity = model.outgoing[&key].opacity(Time(0.2));
        assert!(opacity > 0.0 && opacity < 1.0);
        model.prepare(Time(0.6), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.outgoing.is_empty());
    }

    #[test]
    fn collages_ask_for_the_covers_they_show() {
        let clock = Clock::new();
        let mut tiles = albums(0..10);
        tiles[0].collage = vec![AlbumKey(100), AlbumKey(101)];
        let mut model = Model::new(tiles);
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        let nearby = requested_covers(&mut model);
        // The group's own picture first, then its collage.
        assert_eq!(&nearby[..4], &[AlbumKey(0), AlbumKey(100), AlbumKey(101), AlbumKey(1)]);
        assert!(model.set_cover(AlbumKey(101), image(), Some(Time(1.0))));
        assert!(model.set_cover(AlbumKey(0), image(), None), "the group's picture is already cached");
        assert_eq!(model.covers[&AlbumKey(0)].opacity(Time(1.0)), 1.0);
        assert_eq!(model.covers[&AlbumKey(101)].opacity(Time(1.0)), 0.0);
        assert!(!model.set_cover(AlbumKey(555), image(), Some(Time(1.0))), "nothing shows that one");
    }

    #[test]
    fn a_jump_to_the_first_tile_is_instant() {
        let (mut model, clock) = grid();
        model.select(40, &clock, Time(0.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        model.take_events();
        assert!(model.jump_to_first(Time(2.0)));
        assert_eq!(model.selected, 0);
        assert_eq!(model.scroll.value(Time(2.0)), 0.0);
        assert_eq!(model.take_events(), vec![GridEvent::Selected(AlbumKey(0))]);
    }

    /// The tiles of a view of groups: 40 of them keyed 1000.., each with a collage of
    /// one album that no album tile is.
    fn groups() -> Vec<GridAlbum> {
        (1000..1040).map(|key| GridAlbum { collage: vec![AlbumKey(key - 900)], ..album(key) }).collect()
    }

    /// A grid showing the view `albums` with the first tile selected.
    fn albums_view() -> (Model, Clock) {
        let (mut model, clock) = grid();
        model.set_view_albums("Albums", albums(0..50), Time(0.0));
        model.take_events();
        (model, clock)
    }

    #[test]
    fn counted_tile_moves_match_single_steps_and_emit_only_the_destination() {
        for step in [GridStep::Left, GridStep::Right, GridStep::Up, GridStep::Down] {
            for at in [0, 3, 5, 14, 17] {
                for count in [2, 4, 9999] {
                    let clock = Clock::new();
                    let mut single = Model::new(albums(0..18));
                    let mut counted = Model::new(albums(0..18));
                    for grid in [&mut single, &mut counted] {
                        grid.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
                        grid.select(at, &clock, Time(0.0));
                        grid.take_events();
                    }
                    for _ in 0..count {
                        if !single.step(step, &clock, Time(0.0)) {
                            break;
                        }
                    }
                    counted.counted_steps(step, count, &clock);
                    assert_eq!(single.selected, counted.selected, "{at} {step:?} {count}");
                    assert!(counted.take_events().len() <= 1);
                }
            }
        }
    }

    #[test]
    fn each_view_keeps_its_own_cursor_and_scroll() {
        let (mut model, clock) = albums_view();
        model.select(40, &clock, Time(1.0));
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        let albums_scroll = model.scroll.target();
        assert!(albums_scroll > 0.0);
        let albums_top = model.top_tiles(Time(3.0));
        assert!(albums_top.start > 0);

        // A view seen for the first time starts at its first tile, at the top.
        model.set_view_albums("Artists", groups(), Time(3.0));
        assert_eq!(model.top_tiles(Time(3.0)).start, 0);
        assert_eq!(model.selected_key(), Some(AlbumKey(1000)));
        assert_eq!(model.scroll.target(), 0.0);
        model.prepare(Time(3.1), WIDTH, HEIGHT, 0.0, &clock);
        model.select(33, &clock, Time(3.2));
        model.prepare(Time(5.0), WIDTH, HEIGHT, 0.0, &clock);
        let groups_scroll = model.scroll.target();
        assert!(groups_scroll > 0.0);

        // Moving in one view moved nothing in the other. The name is not case sensitive.
        model.set_view_albums("ALBUMS", albums(0..50), Time(5.0));
        assert_eq!(model.top_tiles(Time(5.0)), albums_top, "before the first range event");
        assert_eq!(model.selected_key(), Some(AlbumKey(40)));
        assert!((model.scroll.target() - albums_scroll).abs() < 1e-3);
        model.prepare(Time(5.1), WIDTH, HEIGHT, 0.0, &clock);
        assert!((model.scroll.value(Time(5.1)) - albums_scroll).abs() < 1e-3, "no scroll to reveal anything");
        model.select(24, &clock, Time(5.2));

        model.set_view_albums("artists", groups(), Time(6.0));
        assert_eq!(model.selected_key(), Some(AlbumKey(1033)));
        assert!((model.scroll.target() - groups_scroll).abs() < 1e-3);
        model.set_view_albums("albums", albums(0..50), Time(7.0));
        assert_eq!(model.selected_key(), Some(AlbumKey(24)));
    }

    #[test]
    fn returning_from_tracks_reveals_the_tile_even_during_opening() {
        for switch in [Time(1.05), Time(3.0)] {
            let (mut model, clock) = albums_view();
            model.select(15, &clock, Time(0.1));
            model.open(AlbumKey(15), details(80), &clock, Time(1.0));
            assert!(model.put_track_cursor(39, &clock, Time(1.01)));
            let layout = model.layout(switch).expect("laid out");
            assert!(model.scroll.target() > layout.panel_top(layout.row_of(15), true));

            model.set_view_albums("Artists", groups(), switch);
            model.set_view_albums("Albums", albums(0..50), Time(4.0));
            let frame = model.prepare(Time(5.0), WIDTH, HEIGHT, 0.0, &clock);
            assert_eq!(model.selected_key(), Some(AlbumKey(15)));
            assert_eq!(model.focus(), GridFocus::Tiles);
            assert!(frame.visible.contains(&frame.layout.row_of(15)));
            assert!(frame.layout.row_top(frame.layout.row_of(15), false) >= frame.scroll);
        }
    }

    #[test]
    fn returning_after_scrolling_past_a_panel_preserves_the_visible_albums() {
        let (mut model, clock) = albums_view();
        model.open(AlbumKey(0), details(12), &clock, Time(1.0));
        assert!(model.put_track_cursor(2, &clock, Time(2.0)));
        let layout = model.layout(Time(3.0)).expect("laid out");
        model.restore_scroll(layout.row_top(4, true), Time(3.0));
        model.set_view_albums("Artists", groups(), Time(4.0));
        model.set_view_albums("Albums", albums(0..50), Time(5.0));
        let frame = model.prepare(Time(6.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.selected_key(), Some(AlbumKey(0)));
        assert_eq!(frame.layout.row_top(4, false), frame.scroll);
    }

    #[test]
    fn new_tiles_of_the_view_shown_keep_the_place_as_before() {
        let (mut model, clock) = albums_view();
        model.select(22, &clock, Time(1.0));
        model.set_view_albums("albums", albums((0..50).filter(|key| *key != 3)), Time(2.0));
        assert_eq!(model.selected_key(), Some(AlbumKey(22)), "followed by its key, as set_albums does");
    }

    #[test]
    fn a_view_comes_back_to_the_tile_at_the_place_of_one_that_is_gone() {
        let (mut model, clock) = albums_view();
        model.select(30, &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let albums_scroll = model.scroll.target();
        assert!(albums_scroll > 0.0);
        model.set_view_albums("artists", groups(), Time(2.0));
        model.prepare(Time(2.1), WIDTH, HEIGHT, 0.0, &clock);
        model.select(39, &clock, Time(2.2));
        model.prepare(Time(4.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.scroll.target() > albums_scroll + 100.0, "the other view is scrolled further");

        model.set_view_albums("albums", albums((0..50).filter(|key| *key != 30)), Time(5.0));
        assert_eq!(model.selected, 30);
        assert_eq!(model.selected_key(), Some(AlbumKey(31)), "the tile that took its place");
        model.prepare(Time(5.1), WIDTH, HEIGHT, 0.0, &clock);
        assert!((model.scroll.value(Time(5.1)) - albums_scroll).abs() < 1e-3, "where the view was, not the other's");
        let layout = model.layout(Time(5.1)).expect("laid out");
        assert_eq!(layout.scroll_to_reveal(layout.row_of(30), model.scroll.target()), None, "in view");

        // Fewer tiles than before: the last one.
        model.set_view_albums("artists", groups(), Time(6.0));
        model.set_view_albums("albums", albums(0..10), Time(7.0));
        assert_eq!(model.selected_key(), Some(AlbumKey(9)));
    }

    #[test]
    fn a_view_seen_with_no_tiles_is_not_forgotten() {
        let (mut model, clock) = albums_view();
        model.set_view_albums("artists", groups(), Time(1.0));
        model.select(7, &clock, Time(1.0));
        model.set_view_albums("albums", albums(0..50), Time(2.0));
        // A filter that matches no artist: the view has nothing to put back, and its
        // memory stays for the next time.
        model.set_view_albums("artists", Vec::new(), Time(3.0));
        model.set_view_albums("albums", albums(0..50), Time(4.0));
        model.set_view_albums("artists", groups(), Time(5.0));
        assert_eq!(model.selected_key(), Some(AlbumKey(1007)));
    }

    #[test]
    fn excluding_an_open_panel_fades_it_once_even_if_the_filter_changes_again() {
        let (mut model, clock) = albums_view();
        let key = AlbumKey(0);
        model.open(key, details(12), &clock, Time(0.5));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        model.take_events();
        let start = Time(2.0);
        model.update_tiles("Albums", albums(1..10), 1, true, &clock, start);
        assert!(model.open_panel().is_none());
        assert_eq!(model.selected_key(), Some(AlbumKey(1)));
        let (last, alpha) = model.leaving_panel(start).unwrap();
        assert_eq!(last.tile.key, key);
        assert!(last.panel.closing && last.shown > 0.0);
        assert_eq!(alpha, 1.0);
        let at = Time(2.04);
        let partial = model.leaving_panel(at).unwrap().1;
        assert!(partial > 0.0 && partial < 1.0);
        model.update_tiles("Albums", Vec::new(), 1, true, &clock, at);
        assert_eq!(model.leaving_panel(at).unwrap().1, partial);
        assert_eq!(model.take_events().iter().filter(|e| matches!(e, GridEvent::Closed(k) if *k == key)).count(), 1);
        model.prepare(Time(2.5), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.departing.panel.is_none());
        model.update_tiles("Albums", albums(0..50), 1, false, &clock, Time(2.6));
        assert!(model.open_panel().is_none());
    }

    #[test]
    fn fading_group_paints_its_visible_strip_without_keeping_the_album_open() {
        let (mut model, clock) = albums_view();
        let key = AlbumKey(1000);
        model.open_group(AlbumKey(0), group(1000..1100), &clock, Time(0.1));
        let frame = model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        model.report_range(&frame, Time(1.0));
        assert!(model.set_cover(key, image(), None));
        assert!(model.set_cover(AlbumKey(1099), image(), None));
        model.update_tiles("Albums", Vec::new(), 1, true, &clock, Time(1.1));
        assert!(model.open_panel().is_none());
        assert!(!model.wants_cover(key));
        assert!(model.panel_cover(&key).is_some());
        assert!(model.panel_cover(&AlbumKey(1099)).is_none());
        model.retain_covers(|_| CoverChange::Remove);
        assert!(model.panel_cover(&key).is_none());
    }

    #[test]
    fn filter_removals_keep_the_visible_art_until_the_last_frame() {
        let (mut model, clock) = albums_view();
        let start = Time(1.0);
        let old = model.visible_places(start);
        let art = image();
        model.set_cover(AlbumKey(1), art.clone(), None);
        model.set_cover(AlbumKey(45), image(), None);
        model.update_tiles("Albums", Vec::new(), 1, true, &clock, start);
        assert!(model.selected_key().is_none());
        assert!(!model.wants_cover(AlbumKey(1)));
        assert!(Arc::ptr_eq(&model.tile_cover(&AlbumKey(1)).unwrap().image, &art));
        assert!(model.tile_cover(&AlbumKey(45)).is_none());
        let mut previous = 1.0;
        for frame in 0..=18 {
            let at = Time(1.0 + frame as f64 / 120.0);
            let (_, place, opacity) = model.leaving_tiles(at).find(|(album, _, _)| album.key == AlbumKey(1)).unwrap();
            assert_eq!(place, old[1].1);
            assert!(opacity <= previous && previous - opacity < 0.18);
            previous = opacity;
        }
        assert_eq!(previous, 0.0);
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.departing.cells.is_empty());
        assert!(model.departing.covers.is_empty());
        model.update_tiles("Albums", albums(0..50), 1, false, &clock, Time(2.0));
        assert_eq!(model.reflow_place(1, old[1].1, Time(2.0)).1, 0.0);
        assert_eq!(model.reflow_place(1, old[1].1, Time(2.16)).1, 1.0);
    }

    #[test]
    fn quick_backspace_recovers_the_departing_tile_without_a_brightness_jump() {
        let (mut model, clock) = albums_view();
        let start = Time(1.0);
        let first = model.visible_places(start)[0].1;
        model.update_tiles("Albums", albums(1..50), 1, true, &clock, start);
        let at = Time(1.04);
        let (_, outgoing, opacity) = model.leaving_tiles(at).find(|(a, _, _)| a.key == AlbumKey(0)).unwrap();
        assert!(outgoing.left < first.left && opacity > 0.0 && opacity < 1.0);
        model.update_tiles("Albums", albums(0..50), 1, false, &clock, at);
        assert_eq!(model.reflow_place(0, first, at), (outgoing, opacity));
        assert!(model.leaving_tiles(at).all(|(album, _, _)| album.key != AlbumKey(0)));
        assert_eq!(model.reflow_place(0, first, Time(1.3)), (first, 1.0));
    }

    #[test]
    fn departing_tiles_never_survive_a_tab_change_or_reduced_motion() {
        let (mut model, mut clock) = albums_view();
        let now = Time(1.0);
        model.update_tiles("Albums", albums([0]), 1, true, &clock, now);
        assert!(!model.departing.cells.is_empty());
        model.update_tiles("Artists", groups(), 1, false, &clock, now);
        assert!(model.departing.cells.is_empty());
        model.update_tiles("Artists", Vec::new(), 1, true, &clock, now);
        assert!(!model.departing.cells.is_empty());
        clock.set_reduce_motion(true);
        model.prepare(Time(1.02), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.departing.cells.is_empty());
        assert!(model.reflow.done(Time(1.02)));
    }

    #[test]
    fn filtering_moves_nearby_covers_from_their_current_positions() {
        let (mut model, clock) = albums_view();
        let start = Time(1.0);
        let old = model.visible_places(start);
        let first = old[0].1;
        let second = old[1].1;
        model.update_tiles("Albums", albums(1..20), 1, true, &clock, start);
        assert_eq!(model.reflow_place(0, first, start).0.left, second.left);
        let now = Time(1.04);
        let current = model.reflow_place(0, first, now).0.left;
        assert!(current > first.left && current < second.left);
        model.update_tiles("Albums", albums(1..20), 1, true, &clock, now);
        assert_eq!(model.reflow_place(0, first, now).0.left, current);
        model.update_tiles("Albums", albums(0..50), 1, false, &clock, now);
        assert_eq!(model.reflow_place(1, second, now).0.left, current);
        let returning = model.reflow_place(0, first, now).0;
        assert!(returning.left + returning.side < current);
        assert_eq!(model.reflow_place(1, second, Time(2.0)).0.left, second.left);
    }

    #[test]
    fn ranking_an_album_into_a_different_row_keeps_both_old_slots_until_the_fade() {
        let (mut model, clock) = albums_view();
        let now = Time(1.0);
        let old = model.visible_places(now);
        // The second match used to start the next row.
        model.update_tiles("Albums", albums([1, 5, 2, 6]), 1, true, &clock, now);
        let layout = model.layout(now).unwrap();
        let mut visible: Vec<_> = model
            .tile_places(&layout, layout.visible_rows(0.0), 0.0, now)
            .map(|(i, p, a)| (model.albums[i].key, p, a))
            .collect();
        visible.extend(model.leaving_tiles(now).map(|(album, p, a)| (album.key, p, a)));
        let destination = old[1].1;
        for (i, place) in old {
            if place.visible_in(&layout) {
                assert!(visible.contains(&(AlbumKey(i as u64), place, 1.0)), "slot {i} jumped");
            }
        }
        let at = Time(1.04);
        let arrival = model.reflow_place(1, destination, at);
        assert!(arrival.1 > 0.0 && arrival.1 < 1.0);
        assert!(model.leaving_tiles(at).any(|(album, _, alpha)| album.key == AlbumKey(5) && alpha > 0.0));
    }

    #[test]
    fn reranking_the_same_number_of_matches_tracks_each_album() {
        let (mut model, clock) = albums_view();
        model.update_tiles("Albums", albums([1, 2]), 1, true, &clock, Time(1.0));
        let now = Time(2.0);
        let old = model.visible_places(now);
        model.update_tiles("Albums", albums([2, 1]), 1, true, &clock, now);
        let first = model.reflow_place(0, old[0].1, now).0;
        let second = model.reflow_place(1, old[1].1, now).0;
        assert!(first.left > old[0].1.left && second.left < old[1].1.left);
        assert!(first.left + first.side < second.left);
        model.update_tiles("Other", albums([2, 1]), 1, false, &clock, now);
        assert!(model.reflow.done(now));
    }

    #[test]
    fn filter_captions_take_turns_even_when_typing_reverses_the_fade() {
        let (mut model, clock) = albums_view();
        model.update_tiles("Albums", albums([0]), 1, true, &clock, Time(1.0));
        let slot = model.visible_places(Time(2.0))[0].1;
        let mut previous = [1.0, 0.0];
        for frame in 0..=36 {
            let at = Time(2.0 + frame as f64 / 120.0);
            if matches!(frame, 0 | 6 | 12) {
                let key = u64::from(frame != 6);
                model.update_tiles("Albums", albums([key]), 1, true, &clock, at);
            }
            let mut labels = [0.0; 2];
            let (place, opacity) = model.reflow_place(0, slot, at);
            assert_eq!(place, slot);
            labels[model.albums[0].key.0 as usize] = opacity * filter_caption_alpha(opacity);
            for (album, place, opacity) in model.leaving_tiles(at) {
                assert_eq!(place, slot);
                labels[album.key.0 as usize] = opacity * filter_caption_alpha(opacity);
            }
            assert!(labels[0] == 0.0 || labels[1] == 0.0, "frame {frame}: {labels:?}");
            for i in 0..2 {
                assert!((labels[i] - previous[i]).abs() < 0.35, "frame {frame}: {labels:?}");
            }
            previous = labels;
        }
        assert_eq!(previous, [0.0, 1.0]);
    }

    #[test]
    fn new_filter_matches_leave_room_for_moving_captions_on_every_frame() {
        let (mut model, clock) = albums_view();
        model.update_tiles("Albums", albums([1, 2, 3]), 1, true, &clock, Time(1.0));
        model.update_tiles("Albums", albums([4, 5, 6, 7, 8, 1, 2, 3]), 1, true, &clock, Time(2.0));
        for frame in 0..=18 {
            let places = model.visible_places(Time(2.0 + frame as f64 / 120.0));
            for col in 0..3 {
                let above = places[col].1;
                let below = places[col + 5].1;
                assert!(above.top + above.side + model.metrics.caption < below.top);
            }
        }
    }

    #[test]
    fn filtering_never_sweeps_across_the_grid_or_into_a_different_view() {
        let (mut model, mut clock) = albums_view();
        let now = Time(1.0);
        let first = model.visible_places(now)[0].1;
        model.update_tiles("Albums", albums(4..20), 1, true, &clock, now);
        let (place, opacity) = model.reflow_place(0, first, now);
        assert_eq!(place.left, first.left);
        assert_eq!(opacity, 0.0);
        assert!(model.reflow_place(0, first, Time(1.05)).1 > opacity);
        model.update_tiles("Artists", groups(), 1, false, &clock, now);
        assert!(model.reflow.done(now));
        assert!(model.reflow_from.is_empty());
        clock.set_reduce_motion(true);
        model.update_tiles("Artists", albums(0..2), 1, true, &clock, now);
        assert!(model.reflow.done(now));
        assert_eq!(model.reflow_place(0, first, now).1, 1.0);
    }

    #[test]
    fn filtering_a_cyrillic_view_preserves_the_original_album_after_no_matches() {
        let (mut model, clock) = grid();
        model.set_view_albums("Альбомы", albums(0..50), Time(0.0));
        model.select(23, &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let scroll = model.scroll.target();
        model.update_tiles("Альбомы", albums(1..48), 1, true, &clock, Time(3.0));
        assert!(!model.reflow.done(Time(3.0)));
        model.jump_to_first(Time(3.0));
        model.update_tiles("Альбомы", vec![], 1, true, &clock, Time(4.0));
        model.update_tiles("АЛЬБОМЫ", albums(0..50), 1, false, &clock, Time(5.0));
        model.prepare(Time(5.1), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.selected_key(), Some(AlbumKey(23)));
        assert_eq!(model.scroll.target(), scroll);
    }

    #[test]
    fn clearing_a_filter_with_no_matches_returns_to_the_original_cursor() {
        let (mut model, clock) = albums_view();
        model.select(39, &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let scroll = model.scroll.target();
        model.update_tiles("Albums", albums(5..9), 1, true, &clock, Time(3.0));
        model.jump_to_first(Time(3.0));
        model.update_tiles("Albums", Vec::new(), 1, true, &clock, Time(4.0));
        model.prepare(Time(4.5), WIDTH + 20.0, HEIGHT, 0.0, &clock);
        model.update_tiles("Albums", albums(0..50), 1, false, &clock, Time(5.0));
        model.prepare(Time(5.1), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.selected_key(), Some(AlbumKey(39)));
        assert_eq!(model.scroll.target(), scroll);

        model.update_tiles("Albums", albums(5..9), 1, true, &clock, Time(6.0));
        model.jump_to_first(Time(6.0));
        model.update_tiles("Albums", albums(0..50), 1, false, &clock, Time(7.0));
        assert_eq!(model.selected_key(), Some(AlbumKey(5)), "keep the match when there is one");
    }

    #[test]
    fn clearing_an_empty_filter_restores_the_view_without_switching_away() {
        let (mut model, clock) = albums_view();
        model.set_view_albums("artists", groups(), Time(1.0));
        model.select(39, &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let scroll = model.scroll.target();
        assert!(scroll > 0.0);
        assert!(model.set_cover(AlbumKey(1039), image(), Some(Time(2.0))));
        model.set_view_albums("albums", albums(0..50), Time(3.0));
        model.update_tiles("albums", Vec::new(), 1, true, &clock, Time(4.0));
        model.update_tiles("artists", Vec::new(), 1, true, &clock, Time(5.0));

        model.update_tiles("artists", groups(), 1, false, &clock, Time(6.0));
        assert_eq!(model.selected_key(), Some(AlbumKey(1039)));
        assert_eq!(model.scroll.target(), scroll);
        assert_eq!(model.covers.get(&AlbumKey(1039)).expect("restored cover").since, None);
    }

    #[test]
    fn forgetting_artist_images_preserves_the_place_before_an_empty_filter() {
        let (mut model, clock) = albums_view();
        model.select(39, &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let scroll = model.scroll.target();
        model.set_cover(AlbumKey(39), image(), None);
        model.update_tiles("albums", Vec::new(), 1, true, &clock, Time(3.0));
        model.forget_remembered_covers();
        model.update_tiles("albums", albums(0..50), 1, false, &clock, Time(4.0));
        assert_eq!(model.selected_key(), Some(AlbumKey(39)));
        assert_eq!(model.scroll.target(), scroll);
        assert!(model.covers.is_empty());
    }

    #[test]
    fn hidden_view_budget_scales_with_the_visible_grid() {
        assert_eq!(hidden_budget(1, 200.0, 200.0), 16 << 20);
        assert_eq!(hidden_budget(8, 601.0, 200.0), 32 << 20);
        assert_eq!(hidden_budget(40, 2160.0, 120.0), REMEMBERED_BYTES);
    }

    #[test]
    fn library_thumbnails_restore_their_own_palette_until_a_rescan_replaces_them() {
        let clock = Clock::new();
        let mut model = Model::new(Vec::new());
        model.set_view_albums("Albums", albums(0..50), Time(0.0));
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        let key = AlbumKey(0);
        let measured = CoverColors::single(Rgb::hex(0x20a080));
        let placeholder = model.albums[0].colors;
        assert_ne!(measured, placeholder);
        assert!(model.set_thumbnail(key, image(), None, Some(measured)));

        model.set_view_albums("Artists", albums(100..110), Time(1.0));
        assert!(!model.has_cover(key));
        model.set_view_albums("Albums", albums(0..50), Time(2.0));
        assert!(model.has_cover(key));
        assert_eq!(model.albums[0].colors, measured);
        model.set_albums(albums((0..50).rev()), Time(3.0));
        assert_eq!(model.albums[49].colors, measured);

        model.retain_covers(|_| CoverChange::Reload);
        model.set_albums(albums(0..50), Time(4.0));
        assert_eq!(model.albums[0].colors, placeholder);
        let replacement = CoverColors::single(Rgb::hex(0x884433));
        assert!(model.set_thumbnail(key, image(), None, Some(replacement)));
        model.set_albums(albums((0..50).rev()), Time(5.0));
        assert_eq!(model.albums[49].colors, replacement);
        let mut renamed = albums((0..50).rev());
        renamed[49].title = "Renamed".into();
        model.set_albums(renamed.clone(), Time(6.0));
        assert_eq!(model.albums[49].colors, replacement);
        // With the caption unchanged this is a colour-only refresh.
        model.set_albums(renamed.clone(), Time(6.5));
        assert_eq!(model.albums[49].colors, placeholder);
        let explicit = CoverColors::single(Rgb::hex(0x413141));
        renamed[49].colors = explicit;
        model.set_albums(renamed, Time(7.0));
        assert_eq!(model.albums[49].colors, explicit);
    }

    #[test]
    fn a_collage_keeps_the_measured_album_colors_when_opened_and_refreshed() {
        let clock = Clock::new();
        let mut model = Model::new(Vec::new());
        model.set_view_albums("Albums", albums(100..110), Time(0.0));
        let measured = CoverColors::single(Rgb::hex(0x413141));
        assert!(model.set_thumbnail(AlbumKey(100), image(), None, Some(measured)));
        model.set_view_albums("Artists", groups(), Time(1.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.open_group(AlbumKey(1000), group(100..104), &clock, Time(2.0)));
        let colors = |m: &Model| m.open_panel().unwrap().group().unwrap().details.albums[0].colors;
        assert_eq!(colors(&model), measured);
        assert!(model.refresh_group(AlbumKey(1000), group(100..105), &clock, Time(3.0)));
        assert_eq!(colors(&model), measured);
        model.retain_covers(|_| CoverChange::Reload);
        assert!(model.refresh_group(AlbumKey(1000), group(100..104), &clock, Time(4.0)));
        assert_ne!(colors(&model), measured);
    }

    #[test]
    fn restoring_a_filter_does_not_overwrite_new_colors_on_an_existing_tile() {
        let (mut model, clock) = albums_view();
        let measured = CoverColors::single(Rgb::hex(0x413141));
        assert!(model.set_thumbnail(AlbumKey(0), image(), None, Some(measured)));
        model.update_tiles("albums", albums(0..10), 1, true, &clock, Time(1.0));
        let mut filtered = albums(0..10);
        let explicit = CoverColors::single(Rgb::hex(0x314131));
        filtered[0].colors = explicit;
        model.update_tiles("albums", filtered, 1, true, &clock, Time(2.0));
        assert_eq!(model.albums[0].colors, explicit);
    }

    #[test]
    fn positional_keys_do_not_get_a_scroll_history() {
        let (mut model, _) = grid();
        for key in 0..50 {
            model.set_cover(AlbumKey(key), image(), None);
        }
        assert!(model.trim_covers(&[AlbumKey(49)], None));
        assert_eq!(model.covers.len(), 1);
        assert!(model.has_cover(AlbumKey(49)));
    }

    #[test]
    fn reversing_scroll_reuses_the_most_recent_visible_covers_within_budget() {
        let clock = Clock::new();
        let mut model = Model::new(Vec::new());
        model.set_view_albums("Albums", albums(0..50), Time(0.0));
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        for key in 0..50 {
            model.set_cover(AlbumKey(key), image(), None);
        }
        let visible = model.ranges.as_ref().unwrap().0.clone();
        let latest = AlbumKey(visible.end as u64 - 1);
        let previous = AlbumKey(latest.0 - 1);
        model.retain_covers(|key| if key == previous { CoverChange::Reload } else { CoverChange::Keep });
        model.remembered_limit = image_bytes(&image());
        assert!(model.trim_covers(&[AlbumKey(49)], Some(AlbumKey(48))));
        assert_eq!(model.covers.len(), 5);
        for key in [latest, AlbumKey(latest.0 - 2), AlbumKey(latest.0 - 3), AlbumKey(48), AlbumKey(49)] {
            assert!(model.covers.contains_key(&key));
        }
        // Retaining the key never restores the pixels after invalidation.
        assert!(model.release_cover(latest));
        model.report_range_again();
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(requested_covers(&mut model).contains(&latest));
        assert!(!model.covers.contains_key(&latest));
    }

    #[test]
    fn shrinking_the_viewport_releases_far_covers_in_one_batch() {
        let (mut model, _) = albums_view();
        for key in 0..50 {
            model.set_cover(AlbumKey(key), image(), None);
        }
        let nearby: Vec<_> = (0..17).map(AlbumKey).collect();
        let playing = AlbumKey(49);
        assert!(!model.trim_covers(&nearby, Some(playing)));
        assert_eq!(model.covers.len(), 50);
        assert!(model.trim_covers(&nearby[..16], Some(playing)));
        assert_eq!(model.covers.len(), 17);
        assert!(nearby[..16].iter().chain([&playing]).all(|key| model.covers.contains_key(key)));
    }

    #[test]
    fn a_reflow_keeps_the_old_cover_until_it_leaves_the_viewport() {
        let (mut model, clock) = grid();
        for key in 0..50 {
            model.set_cover(AlbumKey(key), image(), None);
        }
        let now = Time(1.0);
        let frame = model.prepare(now, WIDTH, 530.0, 475.0, &clock);
        let nearby = requested_covers(&mut model);
        assert!(drawn_tiles(&model, &frame, now).contains_key(&14));
        assert!(!nearby.contains(&AlbumKey(14)));
        assert!(!model.trim_covers(&nearby, None));
        assert!(model.covers.contains_key(&AlbumKey(14)));
        model.prepare(Time(2.0), WIDTH, 530.0, 475.0, &clock);
        assert_eq!(requested_covers(&mut model), nearby);
        assert!(model.trim_covers(&nearby, None));
        assert!(!model.covers.contains_key(&AlbumKey(14)));
    }

    #[test]
    fn covers_that_were_shown_come_back_at_once_and_at_full_opacity() {
        let (mut model, _) = albums_view();
        model.set_cover(AlbumKey(3), image(), Some(Time(1.0)));
        model.set_cover(AlbumKey(40), image(), Some(Time(1.0)));
        let (_, nearby, _, _) = model.ranges.clone().expect("a range was reported");
        assert!(nearby.contains(&3) && !nearby.contains(&40), "{nearby:?}");

        // In the other view neither is held: the grid keeps only what it shows.
        model.set_view_albums("artists", groups(), Time(3.0));
        assert!(!model.covers.contains_key(&AlbumKey(3)));

        // Back: the one near the viewport is there before any frame, settled. The one
        // far away is let go as always, and fades in when it is loaded again.
        model.set_view_albums("albums", albums(0..50), Time(4.0));
        let cover = &model.covers[&AlbumKey(3)];
        assert_eq!(cover.since, None);
        assert_eq!(cover.opacity(Time(4.0)), 1.0);
        assert!(!model.covers.contains_key(&AlbumKey(40)));
        assert!(model.set_cover(AlbumKey(40), image(), Some(Time(4.0))));
        assert_eq!(model.covers[&AlbumKey(40)].opacity(Time(4.0)), 0.0);
    }

    #[test]
    fn cover_usage_counts_distinct_buffers_across_views_and_filters() {
        let (mut model, clock) = albums_view();
        let shared = image();
        assert!(model.set_cover(AlbumKey(0), shared.clone(), None));
        assert!(model.set_cover(AlbumKey(1), shared, None));
        assert!(model.set_cover(AlbumKey(2), image(), None));
        model.set_view_albums("second", albums(0..2), Time(1.0));
        assert!(model.set_cover(AlbumKey(1), image(), None));
        model.update_tiles("second", albums(0..1), 1, true, &clock, Time(2.0));
        assert!(model.set_large_cover(AlbumKey(0), image()));
        assert_eq!(model.cover_usage(), GridCoverUsage { active_bytes: 8, remembered_bytes: 12, shared_bytes: 4 });

        assert!(model.set_cover(AlbumKey(0), image(), None));
        assert_eq!(model.cover_usage().shared_bytes, 0, "matching keys can hold different buffers");
        model.forget_remembered_covers();
        assert_eq!(model.cover_usage(), GridCoverUsage { active_bytes: 8, ..Default::default() });
    }

    #[test]
    fn rescan_invalidates_changed_covers_across_filters_and_views() {
        let (mut model, clock) = albums_view();
        let kept = image();
        model.set_cover(AlbumKey(0), image(), None);
        model.set_cover(AlbumKey(1), kept.clone(), None);
        model.prepare(Time(0.5), WIDTH, HEIGHT, 0.0, &clock);
        model.set_view_albums("second", albums(0..2), Time(1.0));
        model.set_cover(AlbumKey(0), image(), None);
        model.update_tiles("second", albums(0..1), 1, true, &clock, Time(2.0));
        model.set_large_cover(AlbumKey(0), image());
        model.prepare(Time(2.1), WIDTH, HEIGHT, 0.0, &clock);
        model.retain_covers(|key| if key == AlbumKey(0) { CoverChange::Remove } else { CoverChange::Keep });
        assert!(model.ranges.is_none());
        assert!(model.large_cover.is_none());
        assert!(!model.covers.contains_key(&AlbumKey(0)));
        assert_eq!(model.cover_usage().remembered_bytes, image_bytes(&kept));
        model.update_tiles("second", albums(0..2), 1, false, &clock, Time(3.0));
        assert!(!model.covers.contains_key(&AlbumKey(0)));
    }

    #[test]
    fn rescan_keeps_the_tile_and_panel_covered_until_the_new_image_is_ready() {
        let (mut model, clock) = albums_view();
        let key = AlbumKey(0);
        let old = image();
        model.set_cover(key, old.clone(), None);
        model.open(key, details(4), &clock, Time(0.0));
        model.set_large_cover(key, image());
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        model.take_events();

        model.retain_covers(|_| CoverChange::Reload);
        model.set_albums(albums(0..50), Time(1.0));
        model.prepare(Time(1.1), WIDTH, HEIGHT, 0.0, &clock);
        assert!(requested_covers(&mut model).contains(&key));
        assert!(!model.has_cover(key), "the provider must request the new version");
        assert_eq!(model.open_album(), Some(key));
        assert!(model.large_cover.is_none(), "the panel follows the tile during the swap");
        assert!(Arc::ptr_eq(&model.covers[&key].image, &old));

        let ready = Time(6.0);
        model.prepare(ready, WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.covers[&key].opacity(ready), 1.0);
        let new = image();
        assert!(model.set_cover(key, new.clone(), Some(ready)));
        assert!(model.has_cover(key));
        assert!(Arc::ptr_eq(&model.covers[&key].image, &new));
        assert_eq!(model.covers[&key].opacity(ready), 1.0);
    }

    #[test]
    fn interrupted_rescans_can_reuse_the_original_image_but_never_save_a_stale_one() {
        let (mut model, _) = albums_view();
        let key = AlbumKey(0);
        let original = image();
        model.set_cover(key, original.clone(), None);
        model.retain_covers(|_| CoverChange::Reload);
        model.retain_covers(|_| CoverChange::Keep);
        assert!(!model.has_cover(key));
        assert!(model.remember(Time(1.0)).covers.is_empty());

        model.retain_covers(|_| CoverChange::Reload);
        assert!(model.set_cover(key, original, Some(Time(1.1))));
        assert!(model.has_cover(key));
        assert_eq!(model.covers[&key].opacity(Time(1.1)), 1.0);

        model.retain_covers(|_| CoverChange::Reload);
        model.retain_covers(|_| CoverChange::Remove);
        assert!(!model.covers.contains_key(&key));
    }

    #[test]
    fn returning_covers_are_outside_the_hidden_view_budget() {
        let (mut model, clock) = albums_view();
        model.remembered_limit = 8 * image_bytes(&image());
        for key in 0..6 {
            assert!(model.set_cover(AlbumKey(key), image(), None));
        }
        model.set_view_albums("artists", groups(), Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        for key in 1000..1006 {
            assert!(model.set_cover(AlbumKey(key), image(), None));
        }

        model.set_view_albums("albums", albums(0..50), Time(3.0));
        assert!((0..6).all(|key| model.covers.contains_key(&AlbumKey(key))));
        assert_eq!(model.remembered.len(), 1);
        assert_eq!(model.remembered[0].0, "artists");
        assert_eq!(model.remembered[0].1.covers.len(), 6);
    }

    #[test]
    fn clearing_a_filter_restores_nearby_covers_without_restarting_their_fade() {
        let (mut model, clock) = albums_view();
        let nearby = AlbumKey(3);
        let far = AlbumKey(40);
        let cover = image();
        model.set_cover(nearby, cover.clone(), Some(Time(1.0)));
        model.set_cover(far, image(), Some(Time(1.0)));

        model.update_tiles("Albums", albums(10..13), 1, true, &clock, Time(2.0));
        assert!(!model.covers.contains_key(&nearby));
        model.update_tiles("Albums", albums(3..13), 1, true, &clock, Time(2.5));
        assert!(Arc::ptr_eq(&model.covers[&nearby].image, &cover));
        assert_eq!(model.covers[&nearby].opacity(Time(2.5)), 1.0);
        model.update_tiles("Albums", Vec::new(), 1, true, &clock, Time(3.0));
        model.update_tiles("Albums", albums(0..50), 1, false, &clock, Time(4.0));

        assert!(Arc::ptr_eq(&model.covers[&nearby].image, &cover));
        assert_eq!(model.covers[&nearby].opacity(Time(4.0)), 1.0);
        assert!(!model.covers.contains_key(&far));
    }

    #[test]
    fn an_arrangement_change_discards_the_filter_cover_snapshot() {
        let (mut model, clock) = albums_view();
        let key = AlbumKey(3);
        model.set_cover(key, image(), None);
        model.update_tiles("Albums", albums(10..13), 1, true, &clock, Time(1.0));
        model.update_tiles("Albums", albums(0..50), 2, false, &clock, Time(2.0));
        assert!(!model.covers.contains_key(&key));
    }

    #[test]
    fn a_groups_picture_or_the_covers_of_its_collage_come_back_with_it() {
        let (mut model, _) = albums_view();
        model.set_view_albums("artists", groups(), Time(1.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &Clock::new());
        // Group 1001 shows its picture over its collage (album 101); 1002 shows its
        // collage (album 102).
        assert!(model.set_cover(AlbumKey(1001), image(), None));
        assert!(model.set_cover(AlbumKey(101), image(), Some(Time(1.0))));
        assert!(model.set_cover(AlbumKey(102), image(), Some(Time(1.0))));
        model.set_view_albums("albums", albums(0..50), Time(2.0));
        assert!(!model.covers.contains_key(&AlbumKey(1001)));

        model.set_view_albums("artists", groups(), Time(3.0));
        assert!(model.covers.contains_key(&AlbumKey(1001)), "no decoding for the first frame");
        assert_eq!(model.covers[&AlbumKey(1001)].opacity(Time(3.0)), 1.0);
        assert_eq!(model.covers[&AlbumKey(102)].opacity(Time(3.0)), 1.0);
        assert!(!model.covers.contains_key(&AlbumKey(101)), "a collage under a picture is not kept");
    }

    #[test]
    fn a_cover_shown_again_by_the_pool_does_not_fade_in_again() {
        let (mut model, _) = albums_view();
        model.set_cover(AlbumKey(3), image(), None);
        // Another decode of the same cover, delivered late.
        assert!(model.set_cover(AlbumKey(3), image(), Some(Time(5.0))));
        assert_eq!(model.covers[&AlbumKey(3)].opacity(Time(5.0)), 1.0);
    }

    #[test]
    fn covers_come_back_after_a_round_through_several_views() {
        let distinct =
            |side: u32| images::render_image(side, side, vec![0; (side * side * 4) as usize]).expect("image");
        let (mut model, clock) = albums_view();
        let bytes = image_bytes(&distinct(16));
        let shown: Vec<u64> = (0..50).collect();
        for key in &shown {
            model.set_cover(AlbumKey(*key), distinct(16), None);
        }
        let on_screen = {
            let (visible, _, _, _) = model.ranges.clone().expect("a range was reported");
            visible.map(|place| place as u64).collect::<Vec<_>>()
        };
        model.set_view_albums("artists", groups(), Time(1.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        for key in 1000..1040 {
            model.set_cover(AlbumKey(key), distinct(16), None);
        }
        // A view of collages: each tile shows four covers.
        let genres: Vec<GridAlbum> = (2000..2040)
            .map(|key| GridAlbum { collage: (0..4).map(|n| AlbumKey(3000 + key * 4 + n)).collect(), ..album(key) })
            .collect();
        model.set_view_albums("genres", genres.clone(), Time(2.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        for tile in &genres {
            for key in &tile.collage {
                model.set_cover(*key, distinct(16), None);
            }
        }
        // Room for less than the three views hold, beyond all the albums' nearby tiles:
        // the nearby tiles of the artists go too before any album that was on screen.
        let (_, nearby, _, _) = model.ranges.clone().expect("a range was reported");
        let held: usize = model.remembered.iter().map(|(_, remembered)| remembered.covers.len()).sum();
        let albums_nearby = model.remembered[0].1.covers.len() - model.remembered[0].1.on_screen;
        let artists_nearby = model.remembered[1].1.covers.len() - model.remembered[1].1.on_screen;
        assert!(albums_nearby > 0 && artists_nearby > 0);
        model.remembered_limit = (held + 4 * nearby.len() - albums_nearby - 1) * bytes;
        model.set_view_albums("albums", albums(0..50), Time(3.0));
        for key in on_screen {
            let cover = model.covers.get(&AlbumKey(key)).unwrap_or_else(|| panic!("album {key} is back"));
            assert_eq!(cover.opacity(Time(3.0)), 1.0);
        }
    }

    #[test]
    fn the_cover_of_a_tile_that_is_gone_is_not_put_back_nor_kept() {
        let (mut model, _) = albums_view();
        let kept = image();
        model.set_cover(AlbumKey(3), kept.clone(), Some(Time(1.0)));
        model.set_view_albums("artists", groups(), Time(2.0));
        // Album 3 left the library while the other view was shown.
        model.set_view_albums("albums", albums((0..50).filter(|key| *key != 3)), Time(3.0));
        assert!(!model.covers.contains_key(&AlbumKey(3)));
        assert_eq!(Arc::strong_count(&kept), 1, "only the test holds it: nothing is kept for gone tiles");
    }

    #[test]
    fn what_a_view_remembers_is_bounded_by_the_size_of_the_pixels() {
        let (mut model, _) = albums_view();
        let big = || images::render_image(64, 64, vec![0; 64 * 64 * 4]).expect("big");
        // Eight fit.
        model.remembered_limit = 8 * image_bytes(&big());
        for key in 0..20 {
            model.set_cover(AlbumKey(key), big(), None);
        }
        model.set_view_albums("artists", groups(), Time(1.0));
        let remembered = &model.remembered[0].1;
        let keys: Vec<u64> = remembered.covers.iter().map(|(key, _)| key.0).collect();
        assert_eq!(keys, (0..8).collect::<Vec<_>>(), "the tiles on screen come first");

        // Views left longer ago give up their images first, the farthest first; their
        // cursor stays. An image two views hold counts once.
        model.set_view_albums("albums", albums(0..50), Time(2.0));
        for key in 0..20 {
            model.set_cover(AlbumKey(key), big(), None);
        }
        model.set_view_albums("artists", groups(), Time(3.0));
        let shared = big();
        for key in 1000..1004 {
            model.set_cover(AlbumKey(key), shared.clone(), None);
        }
        model.set_view_albums("years", albums(100..140), Time(4.0));
        let held: Vec<(&str, Vec<u64>)> = model
            .remembered
            .iter()
            .map(|(view, remembered)| (view.as_str(), remembered.covers.iter().map(|(key, _)| key.0).collect()))
            .collect();
        assert_eq!(held, [("albums", (0..7).collect()), ("artists", (1000..1004).collect())]);
        assert_eq!(model.remembered[0].1.selected, Some(AlbumKey(0)));
    }

    #[test]
    fn pictures_switched_off_are_not_brought_back_by_a_view() {
        let (mut model, _) = albums_view();
        model.set_view_albums("artists", groups(), Time(1.0));
        model.set_cover(AlbumKey(1001), image(), None);
        model.set_view_albums("albums", albums(0..50), Time(2.0));
        model.forget_remembered_covers();
        model.set_view_albums("artists", groups(), Time(3.0));
        assert!(!model.covers.contains_key(&AlbumKey(1001)));
    }

    #[test]
    fn a_wheel_scroll_ends_smoothly_at_120_hz() {
        // Three notches of the wheel, then frames every 8.3 ms on a display with two
        // device pixels per pixel, as the grid draws them.
        let (mut model, clock) = grid();
        let scale = 2.0;
        let snap = |value: f32| (value * scale).round() / scale;
        for notch in 0..3 {
            model.scroll_by(ScrollDelta::Lines(gpui::point(0.0, -1.0)), &clock, Time(0.05 * f64::from(notch)));
        }
        let (mut last_scroll, mut last_top) = (0.0, f32::MAX);
        let mut gaps = HashSet::new();
        for frame in 12..150 {
            let prepared = model.prepare(Time(f64::from(frame) / 120.0), WIDTH, HEIGHT, 0.0, &clock);
            let scroll = model.device_scroll(prepared.scroll, scale);
            let layout = &prepared.layout;
            let (top, next) = (snap(layout.row_top(3, false) - scroll), snap(layout.row_top(4, false) - scroll));
            assert!(prepared.scroll >= last_scroll, "the offset never goes back (frame {frame})");
            assert!(top <= last_top, "the rows never go back (frame {frame})");
            gaps.insert(((next - top) * scale) as i32);
            (last_scroll, last_top) = (prepared.scroll, top);
        }
        assert_eq!(gaps.len(), 1, "the rows move together: {gaps:?}");
        assert_eq!(model.scroll.value(Time(2.0)), 3.0 * WHEEL_LINE, "and rest on the target");
    }
}
