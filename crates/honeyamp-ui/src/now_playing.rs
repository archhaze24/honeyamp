//! The left panel: the playing track with its cover, its artists and album as links,
//! its format, and the lyrics below.
//!
//! The panel lays itself out for the room it is given. As a side panel the cover
//! fills its top and dissolves into it, the track lying over that part. As the main
//! screen of a narrow window the cover stands beside the track in a header with the
//! lyrics below, and in a wide, short window the cover and the track make a column
//! beside the lyrics. A cover is never drawn larger than its image has pixels for.
//! When the track changes, a new cover fades in over the old one and each text that
//! differs fades out, then in ([`PanelFades`]); the same cover of the next track of an
//! album stays as it is. When the layout changes with the window, the old one fades
//! out, then the new one in.

mod credits;
mod focus;

use std::{cell::RefCell, rc::Rc, sync::Arc};

pub(crate) use focus::LinkFocus;
use gpui::{
    AnyElement, AnyView, App, Div, Entity, FontWeight, IntoElement, MouseButton, RenderImage, SharedString,
    StyleRefinement, Window, canvas, div, linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::{
    album_grid::MetaPart,
    controls::{Chip, palette},
    fades::{self, CoverPicture, Layers, Swap, cover_layer},
    icon::{Icon, icon},
    images::ImageStore,
    lyrics::{LyricsNote, LyricsStyle, LyricsView, PanelOverlay, instrumental, lyrics_note},
    marquee::{marquee, marquee_when},
    motion::{Clock, Easing, Motion, Time, Tween},
    sized::sized,
    theme::{self, TextSize, Theme, radius, size, text},
    tint::{CoverColors, Palette, placeholder},
};

/// Height of the cover area of a side panel, text included.
const HERO: f32 = 322.0;
/// From this width on the panel is the main screen of the window.
const WIDE: f32 = size::LEFT_PANEL + 60.0;
/// From this ratio of width to height on, the main screen shows two columns.
const COLUMNS_ASPECT: f32 = 1.2;
/// The largest cover of the header, and of the column.
const HEADER_COVER: f32 = 300.0;
const COLUMN_COVER: f32 = 360.0;
/// Space around the content of the main screen.
const MARGIN: f32 = 28.0;

/// How far the pill of a hovered or selected link reaches beyond its text.
pub const LINK_PAD: f32 = 4.0;

/// Metadata actions shared by the player bar, lyrics and playing track.
pub enum TrackLink {
    /// Follow the owner's id of a link ([`MetaPart::link`]).
    Follow(u64),
    /// Show every artist in the window that received the click.
    Artists(Box<crate::context_menu::ContextMenu>),
}

/// Called when a link or the artist count is clicked.
pub type LinkHandler = Rc<dyn Fn(TrackLink, &mut Window, &mut App)>;
type TitleHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Called with the address of a [`WebLink`] that was clicked.
pub type WebLinkHandler = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// A link of the playing track to a page elsewhere, such as its artist on a music
/// database: a small button under the track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebLink {
    /// What the button says: `Lyrics on Genius`.
    pub label: SharedString,
    /// Where it leads.
    pub url: SharedString,
}

/// The visual row each [`WebLink`] button stood in when the panel last laid them out:
/// they wrap onto more rows when the panel is narrow. The panel writes it as it lays
/// the buttons out ([`NowPlaying::web_link_rows`]); the view that moves the keyboard
/// cursor reads it, so that up and down go between the rows as they are on screen.
#[derive(Clone, Debug, Default)]
pub struct WebLinkRows(Rc<RefCell<Vec<usize>>>);

impl WebLinkRows {
    /// Rows not laid out yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The row of each of `count` buttons, the first row 0. All stand in one row until
    /// the panel has laid out as many buttons as that (and when it shows none).
    pub fn rows(&self, count: usize) -> Vec<usize> {
        let rows = self.0.borrow();
        if rows.len() == count { rows.clone() } else { vec![0; count] }
    }

    /// Notes the rows of buttons laid out with these tops.
    fn record(&self, tops: impl IntoIterator<Item = f32>) {
        *self.0.borrow_mut() = rows_of(tops);
    }
}

/// The links of a track as a keyboard cursor walks them: those of the track (its
/// artists, album and year, `track` of them), then the buttons of the config's
/// `[[links]]` under it, which wrap onto more rows where room is short (`web`: the row
/// each button stands in on screen, the first 0). Left and right go through all of
/// them in order; up and down go between the rows as they are laid out: the links of
/// the track, then each row of buttons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRows {
    track: [usize; 3],
    web: Vec<usize>,
}

impl LinkRows {
    /// `track` links of the track, then buttons in the rows `web`.
    pub fn new(track: usize, web: Vec<usize>) -> Self {
        Self { track: [track, 0, 0], web }
    }

    /// The sidebar puts the title, artists and album details on separate lines.
    pub fn sidebar(artists: usize, album: usize, web: Vec<usize>) -> Self {
        Self { track: [1, artists, album], web }
    }

    /// How many places the cursor has.
    pub fn total(&self) -> usize {
        self.track.iter().sum::<usize>() + self.web.len()
    }

    /// The rows from the top, each the range of the cursor's places in it.
    pub fn rows(&self) -> Vec<std::ops::Range<usize>> {
        let mut rows = Vec::new();
        let mut start = 0;
        for count in self.track.into_iter().filter(|&count| count > 0) {
            rows.push(start..start + count);
            start += count;
        }
        for (index, row) in self.web.iter().enumerate() {
            let at = start + index;
            let same_row = index > 0 && self.web[index - 1] == *row;
            match rows.last_mut() {
                Some(last) if same_row => last.end = at + 1,
                _ => rows.push(at..at + 1),
            }
        }
        rows
    }

    /// The first place of the row next to the row of `at`: below it (`down`) or above.
    fn next_row(&self, at: usize, down: bool) -> Option<usize> {
        let rows = self.rows();
        let row = rows.iter().position(|row| row.contains(&at))?;
        let next = if down { row.checked_add(1)? } else { row.checked_sub(1)? };
        rows.get(next).map(|row| row.start)
    }

    /// Where the cursor goes down from `at`: the first button of the row below.
    pub fn down(&self, at: usize) -> Option<usize> {
        self.next_row(at, true)
    }

    /// Where the cursor goes up from `at`: the first place of the row above.
    pub fn up(&self, at: usize) -> Option<usize> {
        self.next_row(at, false)
    }

    /// The first link of the lowest row, for the cursor coming up from below.
    pub fn last_row(&self) -> usize {
        self.rows().last().map_or(0, |row| row.start)
    }
}

/// The visual row of each of the items of a wrapping row with these tops, in order: a
/// new row starts where an item stands lower than the one before it.
pub fn rows_of(tops: impl IntoIterator<Item = f32>) -> Vec<usize> {
    let mut row = 0;
    let mut last: Option<f32> = None;
    tops.into_iter()
        .map(|top| {
            if last.is_some_and(|last| top > last + 0.5) {
                row += 1;
            }
            last = Some(top);
            row
        })
        .collect()
}

/// What the panel shows of a track.
#[derive(Clone)]
pub struct PanelTrack {
    /// The title.
    pub title: SharedString,
    /// The artists, as text and links: `Artist feat. Guest`, each name a link.
    pub artists: Vec<MetaPart>,
    /// The line under them: the album and its year, as text and links.
    pub album: Vec<MetaPart>,
    /// The cover's colours, shown until the cover arrives.
    pub colors: CoverColors,
    /// The cover of the side panel, from [`crate::images::hero`]: square, dissolving
    /// towards its bottom edge, where the title lies over it.
    pub cover: Option<Arc<RenderImage>>,
    /// The cover as it is, as large as the library keeps it, for the main screen.
    pub full: Option<Arc<RenderImage>>,
    /// The format chip, such as `Opus 48 kHz 156 kbps`, when it is shown.
    pub format: Option<SharedString>,
}

impl PanelTrack {
    /// A track shown only by its title, without links, covers or format: `Nothing
    /// playing`.
    pub fn plain(title: impl Into<SharedString>, colors: CoverColors) -> Self {
        Self {
            title: title.into(),
            artists: Vec::new(),
            album: Vec::new(),
            colors,
            cover: None,
            full: None,
            format: None,
        }
    }
}

/// The covers of a track in the panel: the dissolving one of the side panel and the
/// whole one of the main screen, or the cover's colour while they are missing.
#[derive(Clone, Debug)]
pub struct PanelCover {
    /// A track without art has a mark. An empty player has just the fill.
    marked: bool,
    /// The cover of the side panel.
    pub hero: Option<Arc<RenderImage>>,
    /// The whole cover.
    pub full: Option<Arc<RenderImage>>,
    /// The cover's colour.
    pub color: crate::tint::Rgb,
}

impl PanelCover {
    fn of(track: &PanelTrack) -> Self {
        Self {
            marked: track.full.is_none() && (!track.artists.is_empty() || !track.album.is_empty()),
            hero: track.cover.clone(),
            full: track.full.clone(),
            color: track.colors.primary,
        }
    }

    /// The same images (the album's cover for its next track), or no images and the
    /// same colour.
    fn same(&self, other: &Self) -> bool {
        let same_image = |a: &Option<Arc<RenderImage>>, b: &Option<Arc<RenderImage>>| match (a, b) {
            // Offline tracks can decode the same cover under different track IDs.
            // Compare pixels only when a new image arrives, never while drawing frames.
            (Some(a), Some(b)) => {
                Arc::ptr_eq(a, b)
                    || a.id == b.id
                    || (a.size(0) == b.size(0) && a.as_bytes(0).is_some_and(|data| Some(data) == b.as_bytes(0)))
            }
            (None, None) => true,
            _ => false,
        };
        let missing = self.hero.is_none() && self.full.is_none();
        same_image(&self.hero, &other.hero)
            && same_image(&self.full, &other.full)
            && (!missing || (self.color == other.color && self.marked == other.marked))
    }
}

/// How the panel changes from one track to the next, kept by the view that shows it:
/// a new cover fades in over the old one (the same cover stays as it is), and the
/// title, the artists and the album line each fade out and then in when they differ.
#[derive(Default)]
pub struct PanelFades {
    covers: Layers<PanelCover>,
    title: Option<Swap<SharedString>>,
    artists: Option<Swap<Vec<MetaPart>>>,
    album: Option<Swap<Vec<MetaPart>>>,
}

/// One frame of [`PanelFades`]: what to draw, each with its opacity.
#[derive(Clone, Default)]
pub struct PanelFrame {
    covers: Vec<(PanelCover, f32)>,
    titles: Vec<Faded<SharedString>>,
    artists: Vec<Faded<Vec<MetaPart>>>,
    albums: Vec<Faded<Vec<MetaPart>>>,
}

/// A text of a [`PanelFrame`].
#[derive(Clone)]
struct Faded<T> {
    value: T,
    opacity: f32,
    key: usize,
    current: bool,
}

fn faded<T: Clone>(swap: &mut Option<Swap<T>>, now: Time) -> Vec<Faded<T>> {
    swap.as_mut().map_or_else(Vec::new, |swap| {
        swap.frame(now)
            .into_iter()
            .map(|text| Faded {
                value: text.value.clone(),
                opacity: text.opacity,
                key: text.key,
                current: text.current,
            })
            .collect()
    })
}

impl PanelFades {
    /// Fades that show `track` at once.
    pub fn new(track: &PanelTrack) -> Self {
        let mut covers = Layers::new();
        covers.snap(PanelCover::of(track));
        Self {
            covers,
            title: Some(Swap::new(track.title.clone())),
            artists: Some(Swap::new(track.artists.clone())),
            album: Some(Swap::new(track.album.clone())),
        }
    }

    /// Shows `track`: a new track, or the same one brought up to date (its cover
    /// arrived), which then changes only what differs.
    pub fn show(&mut self, track: &PanelTrack, clock: &Clock) {
        self.update(track, clock, false);
    }

    /// Keep visible text and its animation phase while the playing track gains tags or links.
    pub fn refresh(&mut self, track: &PanelTrack, clock: &Clock) {
        self.update(track, clock, true);
    }

    fn update(&mut self, track: &PanelTrack, clock: &Clock, refresh: bool) {
        let cover = PanelCover::of(track);
        let now = clock.now();
        // A queue image can arrive before its panel crop. Cancel any scheduled
        // placeholder and keep the previous crop until the worker finishes.
        let missing = cover.hero.is_none() && cover.full.is_none();
        if !missing {
            self.covers.discard_pending(now);
        }
        let has_crop = self.covers.top().is_some_and(|top| top.hero.is_some());
        if missing || cover.hero.is_some() || !has_crop {
            let start = if missing && self.covers.top().is_some() { now.after(fades::COVER_GRACE) } else { now };
            self.covers.show(cover, PanelCover::same, start, Motion::TRACK_CHANGE, clock);
        }
        let set = |swap: &mut Option<Swap<SharedString>>, value: SharedString| match swap {
            Some(swap) => swap.set(value, |a, b| a == b, clock),
            None => *swap = Some(Swap::new(value)),
        };
        set(&mut self.title, track.title.clone());
        let set_parts = |swap: &mut Option<Swap<Vec<MetaPart>>>, value: Vec<MetaPart>| match swap {
            Some(swap) => swap.set(value, |a, b| refresh || crate::player_bar::same_text(a, b), clock),
            None => *swap = Some(Swap::new(value)),
        };
        set_parts(&mut self.artists, track.artists.clone());
        set_parts(&mut self.album, track.album.clone());
    }

    /// Whether a change is running at `now`.
    pub fn is_animating(&self, now: Time) -> bool {
        self.covers.is_animating(now)
            || self.title.as_ref().is_some_and(|swap| swap.is_animating(now))
            || self.artists.as_ref().is_some_and(|swap| swap.is_animating(now))
            || self.album.as_ref().is_some_and(|swap| swap.is_animating(now))
    }

    /// What to draw at `now`, for [`NowPlaying::fades`].
    pub fn frame(&mut self, now: Time) -> PanelFrame {
        PanelFrame {
            covers: self.covers.frame(now).into_iter().map(|(cover, opacity)| (cover.clone(), opacity)).collect(),
            titles: faded(&mut self.title, now),
            artists: faded(&mut self.artists, now),
            albums: faded(&mut self.album, now),
        }
    }
}

impl PanelFrame {
    /// A frame that shows `track` as it is.
    fn still(track: &PanelTrack) -> Self {
        let text = |value| Faded { value, opacity: 1.0, key: 0, current: true };
        Self {
            covers: vec![(PanelCover::of(track), 1.0)],
            titles: vec![text(track.title.clone())],
            artists: vec![Faded { value: track.artists.clone(), opacity: 1.0, key: 0, current: true }],
            albums: vec![Faded { value: track.album.clone(), opacity: 1.0, key: 0, current: true }],
        }
    }
}

/// The content of the left panel.
#[derive(IntoElement)]
pub struct NowPlaying {
    track: PanelTrack,
    /// What the change of track shows of the old track and the new one.
    fades: Option<PanelFrame>,
    lyrics: Option<AnyView>,
    note: Option<LyricsNote>,
    overlay: Option<PanelOverlay>,
    credit: Option<SharedString>,
    link_cursor: Option<usize>,
    on_link: Option<LinkHandler>,
    on_title: Option<TitleHandler>,
    web_links: Vec<WebLink>,
    on_web_link: Option<WebLinkHandler>,
    web_link_rows: Option<WebLinkRows>,
}

impl NowPlaying {
    /// The panel for a track.
    pub fn new(track: PanelTrack) -> Self {
        Self {
            track,
            fades: None,
            lyrics: None,
            note: None,
            overlay: None,
            credit: None,
            link_cursor: None,
            on_link: None,
            on_title: None,
            web_links: Vec::new(),
            on_web_link: None,
            web_link_rows: None,
        }
    }

    /// Notes in `rows` which visual row each [web link](Self::web_links) button stands
    /// in, each time they are laid out.
    pub fn web_link_rows(mut self, rows: WebLinkRows) -> Self {
        self.web_link_rows = Some(rows);
        self
    }

    /// Shows the track's links to pages elsewhere as a row of small buttons under it;
    /// a click calls `handler` with the address.
    pub fn web_links(
        mut self,
        links: Vec<WebLink>,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.web_links = links;
        self.on_web_link = Some(Rc::new(handler));
        self
    }

    /// Shows the covers and texts of a change of track ([`PanelFades::frame`]) instead
    /// of the track as it is.
    pub fn fades(mut self, frame: PanelFrame) -> Self {
        self.fades = Some(frame);
        self
    }

    /// Shows a lyrics view in the rest of the panel.
    pub fn lyrics(mut self, lyrics: Option<AnyView>) -> Self {
        self.lyrics = lyrics;
        self
    }

    /// Reserve space for the shell to draw the lyrics or instrumental illustration.
    pub fn panel_lyrics(mut self, lyrics: &Entity<LyricsView>, overlay: PanelOverlay, cx: &App) -> Self {
        overlay.clear();
        let view = lyrics.read(cx);
        self.lyrics = view.has_content().then(|| AnyView::from(lyrics.clone()));
        // Keep the fading last lines inline so their final frame also
        // removes the empty viewport and its mouse handlers from this panel.
        if self.lyrics.is_none() || !view.is_empty() {
            self.overlay = Some(overlay);
        }
        self
    }

    /// A quiet line in place of the lyrics, such as `No lyrics`.
    pub fn note(mut self, note: Option<LyricsNote>) -> Self {
        self.note = note;
        self
    }

    /// Where the lyrics come from, such as `Lyrics from LRCLIB`: a small, faint line in
    /// the bottom corner of the lyrics, for lyrics that are not the track's own.
    pub fn credit(mut self, credit: Option<SharedString>) -> Self {
        self.credit = credit;
        self
    }

    /// Marks the link under the keyboard cursor, counted among the links of the
    /// artists, then those of the album line, then the buttons of the
    /// [web links](Self::web_links).
    pub fn link_cursor(mut self, cursor: Option<usize>) -> Self {
        self.link_cursor = cursor;
        self
    }

    /// Open the playing track in the library when its title is clicked.
    pub fn on_title(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_title = Some(Rc::new(handler));
        self
    }

    /// Calls `handler` when a link or the artist count is clicked.
    pub fn on_link(mut self, handler: impl Fn(TrackLink, &mut Window, &mut App) + 'static) -> Self {
        self.on_link = Some(Rc::new(handler));
        self
    }
}

/// How the panel is laid out for the room it has.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// A side panel: the cover at the top, the lyrics below.
    Panel,
    /// The main screen of a narrow window: the cover beside the track at the top, the
    /// lyrics below.
    Header,
    /// The main screen of a short, wide window: the cover over the track on the left,
    /// the lyrics on the right.
    Columns,
}

impl Shape {
    /// The layout for a panel `width` by `height`.
    fn of(width: f32, height: f32) -> Self {
        if width < WIDE {
            Shape::Panel
        } else if width > height * COLUMNS_ASPECT {
            Shape::Columns
        } else {
            Shape::Header
        }
    }
}

/// The side of the cover on the main screen: as large as the layout wants, up to its
/// cap, and never larger than the image has pixels for at the window's scale.
fn cover_side(shape: Shape, width: f32, height: f32, image: Option<&Arc<RenderImage>>, scale: f32) -> f32 {
    let wanted = match shape {
        Shape::Panel => size::LEFT_PANEL - 2.0,
        Shape::Header => (width * 0.4).min(HEADER_COVER),
        Shape::Columns => (height * 0.55).min(width * 0.4).min(COLUMN_COVER),
    };
    let pixels = image.map(|image| {
        let size = image.size(0);
        size.width.0.min(size.height.0).max(0) as f32 / scale.max(1.0)
    });
    match pixels {
        Some(pixels) if pixels >= 1.0 => wanted.min(pixels),
        _ => wanted,
    }
}

/// The layout and the change to it: the old one fades out, then the new one in.
struct LayoutState {
    /// The layout wanted now.
    shape: Shape,
    /// The layout drawn before the change.
    from: Shape,
    since: Time,
    credit: Credit,
}

struct Credit {
    label: Option<Swap<SharedString>>,
    shown: Tween,
}

impl Credit {
    fn new() -> Self {
        Self { label: None, shown: Tween::fixed(0.0) }
    }

    fn update(&mut self, label: Option<&SharedString>, now: Time, clock: &Clock) -> bool {
        let target = f32::from(label.is_some());
        if self.shown.target() != target {
            let from = self.shown.value(now);
            let motion = Motion { seconds: 0.32 * (target - from).abs(), easing: Easing::Linear, moves: false };
            self.shown = clock.tween_at(now, from, target, motion);
        }
        if let Some(text) = label {
            match &mut self.label {
                Some(swap) => swap.set(text.clone(), PartialEq::eq, clock),
                None => self.label = Some(Swap::new(text.clone())),
            }
        } else if self.shown.done(now) {
            self.label = None;
        }
        !self.shown.done(now) || self.label.as_ref().is_some_and(|swap| swap.is_animating(now))
    }

    fn frame(&mut self, now: Time, reduced: bool) -> Option<(SharedString, f32, f32)> {
        let swap = self.label.as_mut()?;
        // Reserve the footer before fading in the label. Reverse both phases
        // together so a source change mid-transition cannot clip the text.
        let amount = self.shown.value(now);
        let space = if reduced { 1.0 } else { Easing::InOutCubic.apply(amount / 0.35) };
        let alpha = Easing::InOutCubic.apply((amount - 0.35) / 0.65);
        if !swap.is_animating(now) {
            return Some((swap.current().clone(), alpha, space));
        }
        let frame = swap.frame(now);
        let text = frame.first();
        Some((
            text.map_or_else(SharedString::default, |text| text.value.clone()),
            text.map_or(0.0, |text| text.opacity * alpha),
            space,
        ))
    }
}

impl LayoutState {
    /// The layout to draw at `now` and its opacity.
    fn drawn(&self, now: Time) -> (Shape, f32) {
        let half = fades::SWAP_HALF;
        let t = now.since(self.since) / half.seconds;
        if t < 1.0 { (self.from, 1.0 - half.easing.apply(t)) } else { (self.shape, half.easing.apply(t - 1.0)) }
    }
}

/// The contents of one line of track metadata.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LinkLine {
    /// Artist credits, including collaborations.
    Artists,
    /// Album title and an optional year.
    Album,
    /// Artists followed by the album title.
    Bar,
}

/// A row of text and links: the links hover like those of an open album, the one
/// under the keyboard cursor is marked, and a click calls `on_link`. `first` is the
/// count of links before this row, for the cursor.
pub fn link_row(
    id: &'static str,
    kind: LinkLine,
    parts: &[MetaPart],
    first: usize,
    cursor: Option<usize>,
    on_link: Option<LinkHandler>,
    palette: &Palette,
) -> Div {
    focused_link_row(id, kind, parts, first, &LinkFocus::still(cursor), on_link, palette)
}

pub(crate) fn focused_link_row(
    id: &'static str,
    kind: LinkLine,
    parts: &[MetaPart],
    first: usize,
    focus: &LinkFocus,
    on_link: Option<LinkHandler>,
    palette: &Palette,
) -> Div {
    let links = LinkRow { id, focus: focus.clone(), on_link, palette: *palette };
    // Paint the end pills in the extra padding while keeping the text aligned.
    let mut row = link_strip();
    let artists = match kind {
        LinkLine::Artists => parts.len(),
        LinkLine::Bar => parts.iter().take_while(|part| part.foldable).count(),
        LinkLine::Album => 0,
    };
    if parts[..artists].iter().filter(|part| part.link.is_some()).nth(1).is_some() {
        return row.child(links.credits(parts, first, artists));
    }
    let has_album = artists > 0 && artists < parts.len();
    let mut link_index = first;
    for (index, part) in parts.iter().enumerate() {
        let fixed = part.text.trim() == "·" || kind == LinkLine::Album && index == 2;
        let limit = has_album && index == 0;
        row = row.child(links.part(index, part, link_index, fixed, limit));
        link_index += usize::from(part.link.is_some());
    }
    row
}

fn link_strip() -> Div {
    div().flex().items_center().overflow_hidden().whitespace_nowrap().px(px(LINK_PAD)).mx(px(-LINK_PAD))
}

#[derive(Clone)]
struct LinkRow {
    id: &'static str,
    focus: LinkFocus,
    on_link: Option<LinkHandler>,
    palette: Palette,
}

impl LinkRow {
    fn part(&self, index: usize, part: &MetaPart, link_index: usize, fixed: bool, limit: bool) -> AnyElement {
        let linked = part.link.zip(self.on_link.clone());
        let under_cursor = linked.is_some() && self.focus.index == Some(link_index);
        let name = crate::format::label(part.text.clone());
        let label = if fixed {
            div().flex_none().child(name)
        } else {
            div().min_w_0().flex_shrink(1.0).when(limit, |name| name.flex_none().max_w(gpui::relative(0.55))).child(
                div()
                    .relative()
                    .overflow_hidden()
                    .child(div().opacity(0.0).child(name.clone()))
                    .child(div().absolute().inset_0().child(marquee_when("link-label", name, under_cursor))),
            )
        };
        let label = label.id((self.id, index));
        let Some((target, handler)) = linked else {
            return label.into_any_element();
        };
        let link = label
            .px(px(LINK_PAD))
            .mx(px(-LINK_PAD))
            .rounded(px(5.0))
            .cursor_pointer()
            .when(under_cursor && !self.focus.moving(), |link| {
                link.bg(self.palette.white(0.2)).text_color(self.palette.text)
            })
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, window, cx| handler(TrackLink::Follow(target), window, cx));
        if under_cursor {
            link.children(self.focus.marker(false)).into_any_element()
        } else {
            crate::controls::HoverTint::new(link, self.palette.white(0.0), self.palette.white(0.12)).into_any_element()
        }
    }
}

/// The track's links to pages elsewhere: small quiet buttons with the arrow of a link,
/// wrapping onto a second line when they do not fit. The one under the keyboard cursor
/// (`cursor`, counted among the buttons) is lit as a link of the track is, with a ring.
/// Where the buttons wrap is noted in `rows`.
pub fn web_link_row(
    links: &[WebLink],
    cursor: Option<usize>,
    on_click: Option<WebLinkHandler>,
    rows: Option<WebLinkRows>,
    palette: &Palette,
) -> Div {
    focused_web_link_row(links, &LinkFocus::still(cursor), on_click, rows, palette)
}

pub(crate) fn focused_web_link_row(
    links: &[WebLink],
    focus: &LinkFocus,
    on_click: Option<WebLinkHandler>,
    rows: Option<WebLinkRows>,
    palette: &Palette,
) -> Div {
    let hover = palette.white(0.12);
    let hover_text = palette.text_2;
    let row = div().flex().flex_wrap().flex_none().gap(px(6.0)).pt(px(10.0));
    let row = match rows {
        Some(rows) => row.on_children_prepainted(move |bounds, _, _| {
            rows.record(bounds.iter().map(|bounds| f32::from(bounds.origin.y)));
        }),
        None => row,
    };
    row.children(links.iter().enumerate().map(|(index, link)| {
        let url = link.url.clone();
        let on_click = on_click.clone();
        let under_cursor = focus.index == Some(index);
        let lit = under_cursor && !focus.moving();
        let (fill, ink) = if lit { (palette.white(0.2), palette.text) } else { (palette.white(0.06), palette.text_3) };
        let button = div()
            .id(("web-link", index))
            .h(px(22.0))
            .px(px(9.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.0))
            .rounded_full()
            .bg(fill)
            .border_1()
            .border_color(palette.white(if lit { 0.32 } else { 0.0 }))
            .text_size(px(11.0))
            .line_height(px(text::TINY.line))
            .text_color(ink)
            .cursor_pointer()
            .when_some(on_click, |button, on_click| button.on_click(move |_, window, cx| on_click(&url, window, cx)))
            .child(icon(Icon::Link, 10.0, if lit { palette.text_2 } else { palette.text_3 }))
            .child(link.label.clone());
        if under_cursor {
            button.children(focus.marker(true)).into_any_element()
        } else {
            crate::controls::HoverTint::new(button, fill, hover).ink(ink, hover_text).into_any_element()
        }
    }))
}

/// The type of the track's text in each layout: the title, and the lines under it.
fn type_of(shape: Shape) -> (TextSize, TextSize) {
    match shape {
        Shape::Panel => (text::HERO, text::BODY),
        Shape::Header | Shape::Columns => (text::DISPLAY, text::TITLE),
    }
}

impl RenderOnce for NowPlaying {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let fades = self.fades.clone().unwrap_or_else(|| PanelFrame::still(&self.track));
        for (cover, _) in &fades.covers {
            ImageStore::track_option(cx, cover.hero.as_ref());
            ImageStore::track_option(cx, cover.full.as_ref());
        }
        let theme = Theme::global(cx);
        let (font, display) = (theme.font_family(), theme.display_font_family());
        sized(move |bounds, window, cx| {
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            // A new layout replaces the old one in two steps, so that a resize across a
            // breakpoint does not jump: the old layout fades out, then the new one in.
            let clock = Clock::global(cx);
            let now = clock.now();
            let wanted = Shape::of(width, height);
            let state = window.use_keyed_state("now-playing-layout", cx, |_, _| LayoutState {
                shape: wanted,
                from: wanted,
                since: Time(f64::MIN),
                credit: Credit::new(),
            });
            let ((shape, arrival), credit, changing) = state.update(cx, |state, cx| {
                if state.shape != wanted {
                    state.from = state.drawn(now).0;
                    state.shape = wanted;
                    state.since = now;
                }
                let clock = Clock::global(cx);
                let changing = state.credit.update(self.credit.as_ref(), now, clock);
                (state.drawn(now), state.credit.frame(now, clock.reduce_motion()), changing)
            });
            if changing {
                crate::debug::animate(window, cx, "lyrics credit");
            }
            if arrival < 1.0 {
                crate::debug::animate(window, cx, "left panel layout");
            }
            let scale = window.scale_factor();
            let focus = LinkFocus::frame("playing-links", self.link_cursor, now, window, cx);
            let links = (&focus, self.on_link.clone());
            // The outgoing lyrics view stays mounted after its last line fades.
            // Draw the note in the same area so neither fade waits for unmount.
            let state = window.use_keyed_state("now-playing-note", cx, |_, _| Swap::new(None));
            let note = state.update(cx, |swap, cx| {
                swap.set(self.note.clone(), PartialEq::eq, Clock::global(cx));
                if !swap.is_animating(now) {
                    return swap.current().clone().map(|text| (text, 1.0));
                }
                crate::debug::animate(window, cx, "left panel note");
                swap.frame(now).into_iter().find_map(|part| part.value.clone().map(|text| (text, part.opacity)))
            });
            let lyrics = |area: Div| {
                if self.lyrics.is_none() && note.is_none() && credit.is_none() {
                    return None;
                }
                let view = self.lyrics.clone().map(|view| {
                    // Keep the words behind a fading note and inside the layout fade.
                    if let Some(overlay) = &self.overlay
                        && note.is_none()
                        && arrival == 1.0
                    {
                        overlay.words()
                    } else {
                        view.cached(StyleRefinement::default().size_full()).into_any_element()
                    }
                });
                // Keep the footer outside the scrolling viewport, even on a wrapped line.
                Some(
                    area.relative()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(div().flex_1().min_h_0().overflow_hidden().children(view))
                        .when_some(credit.clone(), |area, (credit, alpha, space)| {
                            area.child(
                                div()
                                    .flex_none()
                                    .h(px(22.0 * space))
                                    .overflow_hidden()
                                    .px(px(12.0))
                                    .pt(px(4.0 * space))
                                    .text_right()
                                    .truncate()
                                    .text_size(px(10.0))
                                    .line_height(px(14.0))
                                    .text_color(palette.white(0.3 * alpha))
                                    .child(credit),
                            )
                        })
                        .when_some(note.clone(), |area, (text, opacity)| {
                            let text = match text {
                                LyricsNote::Missing(text) => text,
                                LyricsNote::Illustrated(label, style) => {
                                    return area.child(
                                        instrumental::panel(
                                            label,
                                            palette.accent_soft,
                                            style,
                                            self.overlay.as_ref(),
                                            opacity * arrival,
                                        )
                                        .opacity(opacity),
                                    );
                                }
                            };
                            area.child(
                                lyrics_note(
                                    text,
                                    LyricsStyle::panel(),
                                    width,
                                    palette.text,
                                    (font.clone(), display.clone()),
                                )
                                .opacity(opacity),
                            )
                        }),
                )
            };
            let format = |width: Option<f32>| {
                self.track.format.clone().map(|format| {
                    div()
                        .flex()
                        .flex_none()
                        .pt(px(12.0))
                        .when_some(width, |row, width| row.w(px(width)))
                        .child(Chip::new(format))
                })
            };
            // The links go with the format chip: quiet, under the track, in its column.
            // The cursor reaches them after the links of the track.
            let track_links =
                self.track.artists.iter().chain(&self.track.album).filter(|part| part.link.is_some()).count();
            let title = usize::from(self.on_title.is_some());
            let web_cursor = focus.after(title + track_links);
            let web_links = |width: Option<f32>| {
                (!self.web_links.is_empty()).then(|| {
                    let rows = self.web_link_rows.clone();
                    focused_web_link_row(&self.web_links, &web_cursor, self.on_web_link.clone(), rows, &palette)
                        .when_some(width, |row, width| row.w(px(width)))
                })
            };
            let root = div().w(px(width)).h(px(height)).font_family(font.clone()).opacity(arrival);

            match shape {
                Shape::Panel => {
                    let side = cover_side(shape, width, height, None, scale);
                    // Let the cover give way to the lyrics after the format and
                    // wrapped buttons have taken their actual height.
                    let text = track_text(&fades, shape, &display, links, self.on_title.clone(), &palette);
                    let hero = div().w(px(side)).h(px(HERO)).min_h(px(100.0)).flex_shrink(6.0);
                    let hero = hero.child(sized(move |bounds, _, _| {
                        let height = f32::from(bounds.size.height);
                        let cover_height = panel_cover(side, height);
                        let mut hero = div().w(px(side)).h(px(height)).relative();
                        // The side panel's cover dissolves towards its bottom, so the cover
                        // under a new one shows through that part: it fades out over the
                        // last part of the new one's fade instead of vanishing at its end.
                        let top = fades.covers.last().map_or(1.0, |(_, opacity)| *opacity);
                        let under = 1.0 - Easing::InOutCubic.apply((top - 0.6) / 0.4);
                        let count = fades.covers.len();
                        for (index, (cover, opacity)) in fades.covers.iter().enumerate() {
                            let opacity = if index + 1 < count { opacity * under } else { *opacity };
                            hero = hero.child(hero_cover(cover, side, cover_height, opacity));
                        }
                        hero.child(text.absolute().left(px(20.0)).right(px(20.0)).bottom_0()).into_any_element()
                    }));
                    root.flex()
                        .flex_col()
                        .items_center()
                        .child(hero)
                        .children(format(Some(side)).map(|row| row.px(px(20.0))))
                        .children(web_links(Some(side)).map(|row| row.px(px(20.0))))
                        .children(lyrics(div().w_full().h(px(134.0)).flex_grow_1().min_h_0().mt(px(14.0))))
                        .children(focus.overlay())
                        .into_any_element()
                }
                Shape::Header => {
                    let image = self.track.full.as_ref();
                    let side = cover_side(shape, width, height, image, scale);
                    let covers = full_covers(&fades.covers, side);
                    let texts = div().flex_1().min_w_0().h(px(side)).child(track_text(
                        &fades,
                        shape,
                        &display,
                        links,
                        self.on_title.clone(),
                        &palette,
                    ));
                    root.flex()
                        .flex_col()
                        .px(px(MARGIN))
                        .pt(px(MARGIN))
                        .child(div().flex().flex_none().gap(px(24.0)).child(covers).child(texts.pt(px(4.0))))
                        .children(format(None))
                        .children(web_links(None))
                        .children(lyrics(div().w_full().flex_1().min_h_0().mt(px(18.0))))
                        .children(focus.overlay())
                        .into_any_element()
                }
                Shape::Columns => {
                    let image = self.track.full.as_ref();
                    let side = cover_side(shape, width, height, image, scale);
                    let covers = full_covers(&fades.covers, side);
                    let (title, line) = type_of(shape);
                    let text_height = title.line + 2.0 * (line.line + 1.0) + 8.0;
                    let texts = div().w(px(side)).h(px(text_height)).flex_none().mt(px(18.0)).child(track_text(
                        &fades,
                        shape,
                        &display,
                        links,
                        self.on_title.clone(),
                        &palette,
                    ));
                    root.flex()
                        .items_center()
                        .gap(px(40.0))
                        .px(px(MARGIN + 12.0))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .child(covers)
                                .child(texts)
                                .children(format(Some(side)))
                                .children(web_links(Some(side))),
                        )
                        .children(lyrics(div().flex_1().min_w_0().h_full().py(px(24.0))))
                        .children(focus.overlay())
                        .into_any_element()
                }
            }
        })
    }
}

/// Keep the fade aligned with the title. Crop the top instead of shrinking the artwork horizontally.
fn panel_cover(width: f32, height: f32) -> f32 {
    (width - (HERO - height)).clamp(0.0, width)
}

/// The dissolving cover of a side panel, at `opacity`: the cover itself, or a wash of
/// its colour fading down while it is missing. The panel clips to a rectangle, so the
/// cover rounds its own top corners.
fn hero_cover(cover: &PanelCover, side: f32, height: f32, opacity: f32) -> AnyElement {
    let corner = px(radius::CARD - 1.0);
    match &cover.hero {
        Some(image) => {
            let image = image.clone();
            // The texture has its own fade at the bottom. Round the visible
            // corners of the crop, not the hidden corners of the square.
            let art = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let mut square = bounds;
                    square.origin.y += bounds.size.height - bounds.size.width;
                    square.size.height = bounds.size.width;
                    let radii = gpui::Corners { top_left: corner, top_right: corner, ..Default::default() };
                    let _ = window.paint_image(bounds, square, radii, image, 0, false);
                },
            );
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(px(side))
                .h(px(height))
                .opacity(opacity)
                .child(art.size_full())
                .into_any_element()
        }
        None => {
            let tint = placeholder(cover.color);
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(px(side))
                .h(px(height))
                .rounded_t(corner)
                .opacity(opacity)
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(tint, 0.3),
                    linear_color_stop(gpui::Rgba { a: 0.0, ..tint }, 1.0),
                ))
                .flex()
                .justify_center()
                .when(cover.marked, |layer| layer.pt(px(height * 0.21)).child(fades::cover_mark(height)))
                .into_any_element()
        }
    }
}

/// The whole covers of the main screen, rounded and lifted off the ground, each at
/// its opacity (its colour while it is missing). The shadow is drawn once around
/// them, so that it does not darken while one cover fades in over another.
fn full_covers(covers: &[(PanelCover, f32)], side: f32) -> Div {
    let corner = px(radius::CARD);
    let presence = covers.iter().map(|(_, opacity)| *opacity).fold(0.0, f32::max);
    let mut place = div()
        .size(px(side))
        .flex_none()
        .relative()
        .rounded(corner)
        .shadow(theme::drop_shadow(24.0, 60.0, -20.0, 0.8))
        .opacity(presence);
    for (cover, opacity) in covers {
        let alpha = opacity / presence.max(1e-3);
        let layer = if cover.full.is_none() && !cover.marked {
            div().absolute().inset_0().rounded(corner).opacity(alpha).bg(placeholder(cover.color))
        } else {
            cover_layer(&CoverPicture::new(cover.full.clone(), cover.color), side, corner, alpha)
        };
        place = place.child(layer);
    }
    place
}

/// The title, artists and album line; each row shows the text fading out and the one
/// fading in of a change. The scrolling title of each keeps its state while it
/// fades. `links` is the cursor among the links and what a click on one calls, for
/// the texts that stay.
fn track_text(
    fades: &PanelFrame,
    shape: Shape,
    display: &SharedString,
    links: (&LinkFocus, Option<LinkHandler>),
    on_title: Option<TitleHandler>,
    palette: &Palette,
) -> Div {
    let (title, line) = type_of(shape);
    let (focus, on_link) = links;
    let title_selected = on_title.is_some() && focus.index == Some(0);
    let cursor = focus.after(usize::from(on_title.is_some()));
    let mut titles = div()
        .mx(px(-LINK_PAD))
        .h(px(title.line))
        .relative()
        .font_family(display.clone())
        .font_weight(FontWeight::BOLD)
        .text_size(px(title.size))
        .line_height(px(title.line))
        .text_color(palette.text);
    for text in &fades.titles {
        // Size the link to the title, leaving the marquee the full line only on overflow.
        let link_height = px(title.line + 4.0);
        let title = div()
            .absolute()
            .left_0()
            .top(px(-2.0))
            .h(link_height)
            .px(px(LINK_PAD))
            .py(px(2.0))
            .max_w_full()
            .whitespace_nowrap()
            .overflow_hidden()
            .opacity(text.opacity)
            .child(div().opacity(0.0).child(text.value.clone()))
            .child(
                div()
                    .absolute()
                    .left(px(LINK_PAD))
                    .right(px(LINK_PAD))
                    // Let the marquee use the link's vertical padding for descenders.
                    // Centering the line in the taller mask keeps its baseline in place.
                    .top_0()
                    .bottom_0()
                    .line_height(link_height)
                    .child(marquee(("title", text.key), text.value.clone())),
            );
        titles = if let Some(handler) = on_title.clone().filter(|_| text.current) {
            let link = title
                .id("playing-title")
                .cursor_pointer()
                .rounded(px(5.0))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, window, cx| handler(window, cx));
            if title_selected {
                titles
                    .child(link.when(!focus.moving(), |link| link.bg(palette.white(0.2))).children(focus.marker(false)))
            } else {
                titles.child(crate::controls::HoverTint::new(link, palette.white(0.0), palette.white(0.1)))
            }
        } else {
            titles.child(title)
        };
    }
    let artist_links = fades
        .artists
        .iter()
        .find(|text| text.current)
        .map_or(0, |text| text.value.iter().filter(|part| part.link.is_some()).count());
    let row = |texts: &[Faded<Vec<MetaPart>>], kind, id: &'static str, first: usize| {
        let mut row = div().h(px(line.line + 1.0)).relative();
        for text in texts {
            let on_link = on_link.clone().filter(|_| text.current);
            row = row.child(
                focused_link_row(id, kind, &text.value, first, &cursor, on_link, palette)
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .opacity(text.opacity),
            );
        }
        row.text_size(px(line.size)).line_height(px(line.line + 1.0))
    };
    div()
        .child(titles)
        .child(
            row(&fades.artists, LinkLine::Artists, "artist-link", 0)
                .mt(px(if shape == Shape::Panel { 5.0 } else { 8.0 }))
                .text_color(palette.text_2),
        )
        .child(row(&fades.albums, LinkLine::Album, "album-link", artist_links).text_color(palette.text_3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track_with_cover(shade: u8) -> PanelTrack {
        let mut track = PanelTrack::plain("Song", CoverColors::single(crate::tint::Rgb::hex(0x232323)));
        track.album = vec![MetaPart::text("Album")];
        let pixels = [shade, 0, 0, 255].repeat(4);
        track.cover = crate::images::hero(2, 2, &pixels);
        track.full = crate::images::render_image(2, 2, pixels);
        track
    }

    #[test]
    fn a_saved_cover_stays_still_while_the_next_track_prepares_the_same_art() {
        for reduced in [false, true] {
            let mut clock = Clock::new();
            clock.set_reduce_motion(reduced);
            let first = track_with_cover(123);
            let mut fades = PanelFades::new(&first);
            let mut next = track_with_cover(123);
            next.title = "Next".into();
            let ready = next.cover.take();
            let full = next.full.take();
            fades.show(&next, &clock);
            next.full = full;
            fades.refresh(&next, &clock);
            // Even a slow crop must not expose the scheduled missing-art mark.
            let waiting = fades.frame(clock.now().after(1.));
            assert_eq!(waiting.titles[0].value, "Next");
            assert_eq!(waiting.covers.len(), 1);
            assert!(waiting.covers[0].0.same(&PanelCover::of(&first)));
            next.cover = ready;
            fades.refresh(&next, &clock);
            assert!(!fades.covers.is_animating(clock.now()));
            assert_eq!(fades.frame(clock.now()).covers.len(), 1);
        }
    }

    #[test]
    fn different_art_crossfades_and_a_real_gap_still_shows_the_mark() {
        let clock = Clock::new();
        let mut fades = PanelFades::new(&track_with_cover(5));
        let mut next = track_with_cover(80);
        let ready = next.cover.take();
        fades.show(&next, &clock);
        assert!(!PanelCover::of(&next).marked);
        next.cover = ready;
        fades.refresh(&next, &clock);
        let halfway = fades.frame(clock.now().after(0.1));
        assert_eq!(halfway.covers.len(), 2);
        assert!(halfway.covers.iter().all(|(layer, _)| layer.hero.is_some()));
        assert!(fades.frame(clock.now().after(1.)).covers[0].0.same(&PanelCover::of(&next)));
        next.cover = None;
        next.full = None;
        fades.show(&next, &clock);
        assert!(!fades.frame(clock.now()).covers[0].0.marked);
        let missing = fades.frame(clock.now().after(1.));
        assert_eq!(missing.covers.len(), 1);
        assert!(missing.covers[0].0.marked);
    }

    #[test]
    fn late_year_keeps_the_album_visible_in_every_frame() {
        for reduced in [false, true] {
            let mut clock = Clock::new();
            clock.set_reduce_motion(reduced);
            let mut track = PanelTrack::plain("Song", CoverColors::single(crate::tint::Rgb::hex(0x232323)));
            track.album = vec![MetaPart::text("Night")];
            let mut fades = PanelFades::new(&track);
            let key = fades.frame(clock.now()).albums[0].key;
            track.album[0].link = Some(42);
            track.album.extend([MetaPart::text(" · "), MetaPart::text("2024")]);
            fades.refresh(&track, &clock);
            for frame in 0..30 {
                let albums = fades.frame(clock.now().after(frame as f32 / 60.)).albums;
                assert_eq!(albums.len(), 1);
                assert_eq!((albums[0].key, albums[0].opacity), (key, 1.));
                assert_eq!(albums[0].value[0].link, Some(42));
                assert_eq!(albums[0].value[2].text, "2024");
            }
            track.album = vec![MetaPart::text("Morning")];
            fades.show(&track, &clock);
            assert_ne!(fades.frame(clock.now().after(1.)).albums[0].key, key);
        }
    }

    #[test]
    fn reversing_a_credit_fade_keeps_the_label_until_it_is_invisible() {
        let clock = Clock::new();
        let mut credit = Credit::new();
        let label = SharedString::from("LRCLIB");
        assert!(credit.update(Some(&label), Time(0.0), &clock));
        let mid = Time(0.21);
        let before = credit.frame(mid, false).unwrap();
        assert!(before.1 > 0.0 && before.1 < 1.0);
        assert!(credit.update(None, mid, &clock));
        assert_eq!(credit.frame(mid, false).unwrap(), before);
        for i in 0..21 {
            let now = mid.after(i as f32 * 0.01);
            let (text, alpha, space) = credit.frame(now, false).unwrap();
            assert_eq!(text, label);
            assert!(alpha == 0.0 || space == 1.0);
            assert_eq!(credit.frame(now, true).unwrap().2, 1.0);
        }
        assert!(!credit.update(None, Time(0.5), &clock));
        assert!(credit.frame(Time(0.5), false).is_none());
    }

    #[test]
    fn the_layout_follows_the_room() {
        assert_eq!(Shape::of(size::LEFT_PANEL, 900.0), Shape::Panel);
        assert_eq!(Shape::of(720.0, 900.0), Shape::Header);
        assert_eq!(Shape::of(730.0, 520.0), Shape::Columns);
    }

    #[test]
    fn sidebar_cursor_follows_the_visible_lines_and_skips_empty_ones() {
        let rows = LinkRows::sidebar(2, 2, vec![0, 0, 1]);
        assert_eq!(rows.rows(), [0..1, 1..3, 3..5, 5..7, 7..8]);
        assert_eq!(rows.up(3), Some(1));
        assert_eq!(rows.down(2), Some(3));
        assert_eq!(rows.last_row(), 7);
        let no_artist = LinkRows::sidebar(0, 2, vec![]);
        assert_eq!(no_artist.down(0), Some(1));
        assert_eq!(no_artist.up(2), Some(0));
        assert_eq!(no_artist.total(), 3);
    }

    #[test]
    fn the_link_cursor_walks_the_links_then_the_buttons() {
        let rows = LinkRows::new(3, vec![0, 0]);
        assert_eq!(rows.total(), 5);
        // Down from any link of the track: the first button; from a button, nothing.
        assert_eq!(rows.down(1), Some(3));
        assert_eq!(rows.down(4), None);
        // Up from a button: the first link of the track; from a link, nothing above.
        assert_eq!(rows.up(4), Some(0));
        assert_eq!(rows.up(2), None);
        assert_eq!(rows.last_row(), 3, "coming up from below");
        // Only buttons (nothing plays a track with links), or only links.
        let buttons = LinkRows::new(0, vec![0, 0]);
        assert_eq!((buttons.up(1), buttons.last_row()), (None, 0));
        let links = LinkRows::new(2, Vec::new());
        assert_eq!((links.down(0), links.last_row()), (None, 0));
    }

    #[test]
    fn up_and_down_follow_the_buttons_where_they_wrap() {
        // Two links of the track, then one button per row in a narrow place.
        let narrow = LinkRows::new(2, vec![0, 1]);
        assert_eq!(narrow.rows(), [0..2, 2..3, 3..4]);
        assert_eq!(narrow.down(0), Some(2), "to the first row of buttons");
        assert_eq!(narrow.down(2), Some(3), "on to the second");
        assert_eq!(narrow.down(3), None, "then below them");
        assert_eq!(narrow.up(3), Some(2));
        assert_eq!(narrow.up(2), Some(0));
        assert_eq!(narrow.last_row(), 3, "coming up from below: the lowest row");
        // Three buttons, two in the first row, one in the second.
        let wrapped = LinkRows::new(1, vec![0, 0, 1]);
        assert_eq!(wrapped.rows(), [0..1, 1..3, 3..4]);
        assert_eq!(wrapped.down(2), Some(3), "from either button of the first row");
        assert_eq!(wrapped.up(3), Some(1), "to the first button of the row above");
        // Without links of the track, the buttons' rows alone.
        let buttons = LinkRows::new(0, vec![0, 1, 1]);
        assert_eq!(buttons.rows(), [0..1, 1..3]);
        assert_eq!((buttons.down(0), buttons.up(2), buttons.up(0)), (Some(1), Some(0), None));
        // Left and right still walk every place in order: the rows only group them.
        assert_eq!(wrapped.rows().iter().map(|row| row.len()).sum::<usize>(), wrapped.total());
    }

    #[test]
    fn wrapped_buttons_are_counted_by_row() {
        assert_eq!(rows_of([10.0, 10.0, 38.0, 38.0, 66.0]), [0, 0, 1, 1, 2]);
        assert_eq!(rows_of([10.0, 38.0]), [0, 1], "one button per row");
        assert_eq!(rows_of([10.0, 10.2]), [0, 0], "a fraction of a pixel is the same row");
        assert!(rows_of([]).is_empty());
        // Until the panel lays the buttons out, they count as one row.
        let rows = WebLinkRows::new();
        assert_eq!(rows.rows(2), [0, 0]);
        rows.record([10.0, 38.0]);
        assert_eq!(rows.rows(2), [0, 1]);
        assert_eq!(rows.rows(3), [0, 0, 0], "a button more than were laid out: not known yet");
    }

    #[test]
    fn a_short_side_panel_keeps_the_fade_aligned_with_the_title() {
        let width = size::LEFT_PANEL - 2.0;
        assert_eq!(panel_cover(width, HERO), width);
        for height in [110.0, 180.0, 240.0] {
            assert_eq!(height - panel_cover(width, height), HERO - width);
        }
    }

    #[test]
    fn a_cover_is_never_drawn_larger_than_its_pixels() {
        // Without an image the layout decides alone, up to its cap.
        assert_eq!(cover_side(Shape::Header, 720.0, 900.0, None, 2.0), 288.0);
        assert_eq!(cover_side(Shape::Header, 2000.0, 2400.0, None, 2.0), HEADER_COVER);
        assert!(cover_side(Shape::Columns, 1400.0, 900.0, None, 2.0) <= COLUMN_COVER);
        // A 400-pixel cover on a screen of two device pixels per point: 200 points.
        let image = crate::images::render_image(400, 400, vec![0; 400 * 400 * 4]).expect("an image");
        assert_eq!(cover_side(Shape::Header, 720.0, 900.0, Some(&image), 2.0), 200.0);
        assert_eq!(cover_side(Shape::Header, 720.0, 900.0, Some(&image), 1.0), 288.0);
    }
}
