//! The content of an open tile's panel and its geometry: the track list of an album,
//! or the albums of a group with the track list of the one opened among them.

use std::ops::Range;

use gpui::SharedString;

use super::AlbumKey;
use crate::tint::CoverColors;

/// How a track of an open album relates to what the live filter matched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrackMark {
    /// Nothing to mark: no filter, or the track did not match.
    #[default]
    None,
    /// The track's title or artist matched.
    Match,
    /// A line of the track's lyrics matched.
    Lyrics,
}

/// A track of an open album, as text ready to show.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumTrack {
    /// Whether to show the explicit content badge beside the title.
    pub explicit: bool,
    /// Identifies this song within the album when a rescan changes its row.
    pub id: u128,
    /// The disc the track is on. Albums whose tracks are on several discs get a
    /// separator before each disc.
    pub disc: u32,
    /// The track number as shown, or empty.
    pub number: SharedString,
    /// The title.
    pub title: SharedString,
    /// The duration as shown, or empty.
    pub duration: SharedString,
    /// Whether the live filter matched this track.
    pub mark: TrackMark,
}

/// A piece of the line under an album's title: plain text, or a link the user can
/// follow with a click or the keyboard, such as the artist, the year or a genre.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetaPart {
    /// The text.
    pub text: SharedString,
    /// The owner's id of where the link leads; [`super::GridEvent::LinkActivated`]
    /// names it. `None` for plain text.
    pub link: Option<u64>,
    /// Whether the part may fold away into a `+N` chip when the line is short of room,
    /// as genres do; the parts before and after the foldable ones always show.
    pub foldable: bool,
}

impl MetaPart {
    /// Plain text.
    pub fn text(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), link: None, foldable: false }
    }

    /// A link with the owner's id for it.
    pub fn link(text: impl Into<SharedString>, link: u64) -> Self {
        Self { text: text.into(), link: Some(link), foldable: false }
    }

    /// The part, marked as one that may fold into a `+N` chip when there is no room.
    pub fn foldable(self) -> Self {
        Self { foldable: true, ..self }
    }
}

/// A stop of the keyboard cursor on the line under an album's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MetaStop {
    /// A link, by the owner's id.
    Link(u64),
    /// The `+N` chip of the parts folded away, or the chip that folds them again.
    More,
}

/// How the line under an album's title is laid out: which parts show on it in order
/// (indices into the parts) with the chip among them, and which go on a second line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MetaLayout {
    /// The first line: parts, and `None` for the chip.
    pub first: Vec<Option<usize>>,
    /// The second line, while the line is open: the foldable parts.
    pub second: Vec<usize>,
}

/// Hide trailing genres until the row fits, accounting for the new chip
/// and its separator. Avoid rebuilding the entire layout for each genre.
pub(crate) fn fold_count(
    meta: &[MetaPart],
    widths: &[f32],
    separator: f32,
    room: f32,
    chip: impl Fn(usize) -> f32,
) -> usize {
    let mut width = widths.iter().sum::<f32>() + separator * meta.len().saturating_sub(1) as f32;
    if width <= room {
        return 0;
    }
    let mut folded = 0;
    for (part, size) in meta.iter().zip(widths).rev() {
        if !part.foldable {
            continue;
        }
        width -= size;
        if folded > 0 {
            width -= separator;
        }
        folded += 1;
        if width + chip(folded) <= room {
            break;
        }
    }
    folded
}

/// Share the available width between the longest labels. A short year or
/// duration keeps its full width even when a name is unusually long.
pub(crate) fn label_limit(widths: impl Iterator<Item = f32>, room: f32) -> f32 {
    let mut widths: Vec<_> = widths.collect();
    if widths.iter().sum::<f32>() <= room {
        return f32::INFINITY;
    }
    widths.sort_unstable_by(f32::total_cmp);
    let mut left = room.max(0.0);
    for (index, width) in widths.iter().enumerate() {
        let share = left / (widths.len() - index) as f32;
        if *width > share {
            return share;
        }
        left -= width;
    }
    f32::INFINITY
}

impl MetaLayout {
    /// Keep the chip under the pointer. Only the hidden genres need a second line.
    pub fn new(meta: &[MetaPart], folded: usize, open: bool) -> Self {
        let foldable: Vec<usize> = (0..meta.len()).filter(|index| meta[*index].foldable).collect();
        let hidden = folded.max(usize::from(open)).min(foldable.len());
        let shown = foldable.len() - hidden;
        let mut first = Vec::with_capacity(meta.len() + 1);
        let mut seen = 0;
        for (index, part) in meta.iter().enumerate() {
            if part.foldable {
                seen += 1;
                if seen > shown {
                    // The chip stands where the first folded part would.
                    if seen == shown + 1 {
                        first.push(None);
                    }
                    continue;
                }
            }
            first.push(Some(index));
        }
        Self { first, second: if open { foldable[shown..].to_vec() } else { Vec::new() } }
    }

    /// The stops of the keyboard cursor in order: the links of the first line with
    /// the chip, then those of the second.
    pub fn stops(&self, meta: &[MetaPart]) -> Vec<MetaStop> {
        let link = |index: usize| meta.get(index).and_then(|part| part.link).map(MetaStop::Link);
        self.first
            .iter()
            .filter_map(|part| match part {
                Some(index) => link(*index),
                None => Some(MetaStop::More),
            })
            .chain(self.second.iter().filter_map(|index| link(*index)))
            .collect()
    }
}

/// The information shown below a track title and next to its artwork.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackSource {
    /// Artist on the second line.
    pub artist: SharedString,
    /// Album name shown in wide panels.
    pub album: SharedString,
    /// The key to request when this row approaches the viewport.
    pub cover: Option<AlbumKey>,
}

/// Albums share one cover. A playlist has one source per track, in playback order.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PanelLayout {
    /// Compact columns beside a shared cover.
    #[default]
    Album,
    /// A vertical list with a pinned header and individual covers.
    Playlist(Vec<TrackSource>),
}

/// What the panel of an open album shows besides the album's title and cover.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumDetails {
    /// How to arrange the tracks.
    pub layout: PanelLayout,
    /// The line under the title, in pieces shown with ` · ` between them: artist,
    /// year, genres, track count, duration.
    pub meta: Vec<MetaPart>,
    /// The tracks in playing order.
    pub tracks: Vec<AlbumTrack>,
    /// The index in `tracks` of the track that is playing, if one of them is.
    pub playing: Option<usize>,
    /// Why the live filter matched the album itself, each shown as a small chip
    /// under its title: `artist`, `year 2020`, `genre Math Rock`. Empty without a
    /// filter; matched tracks are marked on their own lines ([`TrackMark`]).
    pub reasons: Vec<SharedString>,
    /// Notes about the album's tags, a line each, as on its tile
    /// ([`super::GridAlbum::notes`]): a small warning at the end of the line under the
    /// title opens them. Empty for an album without any.
    pub notes: Vec<SharedString>,
}

/// An album among those of an open group.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupAlbum {
    /// No album artwork exists, as opposed to a thumbnail still loading.
    pub missing_cover: bool,
    /// The album's key; its cover is asked for and given under it, and events about
    /// it name it.
    pub key: AlbumKey,
    /// The title under the cover.
    pub title: SharedString,
    /// The small line under the title, such as the year.
    pub detail: SharedString,
    /// The cover's colours, shown until the cover arrives; the group's panel takes
    /// them while the keyboard cursor is on the album.
    pub colors: CoverColors,
    /// Why the live filter matched this album, each shown as a small chip under its
    /// cover: `title`, `track`, `lyrics`, `year 2020`. Empty when the album did not
    /// match by itself or nothing filters.
    pub reasons: Vec<SharedString>,
}

/// What the panel of an open group (an artist, a year, a genre) shows.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupDetails {
    /// The line under the group's name, such as `9 albums · 1993–2016`.
    pub meta: SharedString,
    /// The albums of the group in order.
    pub albums: Vec<GroupAlbum>,
}

impl GroupDetails {
    pub(super) fn has_reasons(&self) -> bool {
        self.albums.iter().any(|album| !album.reasons.is_empty())
    }
}

/// One line of the track list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PanelLine {
    /// A disc separator with its label.
    Disc(SharedString),
    /// The track with this index.
    Track(usize),
}

/// The lines of a track list: the tracks, with a separator before each disc of an
/// album that has more than one.
pub(crate) fn lines(tracks: &[AlbumTrack]) -> Vec<PanelLine> {
    let mut lines = Vec::with_capacity(tracks.len() + 2);
    append_lines(&mut lines, tracks, 0);
    lines
}

pub(super) fn append_lines(lines: &mut Vec<PanelLine>, tracks: &[AlbumTrack], start: usize) {
    let heading = |disc: u32| PanelLine::Disc(honeyamp_i18n::format("ui-disc", &[("number", disc.into())]).into());
    for (index, track) in tracks.iter().enumerate().skip(start) {
        if index > 0 && track.disc != tracks[index - 1].disc {
            // The first disc only needs a heading once a second disc arrives.
            if lines.len() == index {
                lines.insert(0, heading(tracks[0].disc));
            }
            lines.push(heading(track.disc));
        }
        lines.push(PanelLine::Track(index));
    }
}

/// Padding inside the panel.
pub(crate) const PAD: f32 = 20.0;
/// Space between the cover and the text.
pub(crate) const COVER_GAP: f32 = 24.0;
/// Height of the title line.
pub(crate) const TITLE: f32 = 30.0;
/// Height of the line under the title, with the space above it.
pub(crate) const META: f32 = 20.0;
/// Space between the header and the track list.
pub(crate) const LIST_GAP: f32 = 12.0;
/// Height of a line of the track list.
pub(crate) const LINE: f32 = 28.0;
/// Align the heading with the track title after the number, gaps and thumbnail.
const PLAYLIST_TITLE_INSET: f32 = -8.0 + 1.0 + 9.0 + 16.0 + 9.0 + 36.0 + 10.0;
/// Space between the columns of the track list.
pub(crate) const COLUMN_GAP: f32 = 18.0;
/// The narrowest list that is split into two columns.
const TWO_COLUMNS: f32 = 360.0;
/// The narrowest a column of a three-column list may get.
const THIRD_COLUMN: f32 = 190.0;
/// Albums with more lines than this get a third column where it fits.
const LONG_ALBUM: usize = 20;
/// Height of the row of chips that say why the filter matched an album.
pub(crate) const REASONS: f32 = 24.0;
/// The cover size the albums of a group aim for, as a share of the grid's own, and
/// the smallest and largest it gets.
const INNER_COVER_SHARE: f32 = 0.86;
const INNER_COVER_RANGE: (f32, f32) = (96.0, 180.0);
/// Space between the columns of a group's albums.
pub(crate) const INNER_COLUMN_GAP: f32 = 16.0;
/// Space between the rows of a group's albums.
pub(crate) const INNER_ROW_GAP: f32 = 16.0;
/// Height of the title and the detail under such a cover, with the space above them.
pub(crate) const INNER_CAPTION: f32 = 42.0;
/// Height of the chips under that caption that say why the filter matched.
pub(crate) const INNER_REASONS: f32 = 22.0;
/// Space between a row of a group's albums and the card of the one opened under it.
pub(crate) const INNER_GAP: f32 = 12.0;

/// Opacities of the white text on the panel. Each keeps its contrast whatever the
/// cover's colours (see the tests): 4.5 for the line under the title, 3 for the
/// small figures and labels.
pub(crate) mod ink {
    /// The line under the title.
    pub const META: f32 = 0.84;
    /// Track numbers.
    pub const NUMBER: f32 = 0.62;
    /// Disc separators.
    pub const DISC: f32 = 0.62;
    /// Durations.
    pub const DURATION: f32 = 0.66;
}

/// How the track list of an album panel of a given width is laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PanelGeometry {
    /// Columns of the track list: one, two where there is room, three for a long
    /// album where there is room for that.
    pub columns: usize,
    pub pitch: f32,
    pub playlist: bool,
    /// Lines in the longest column.
    pub rows: usize,
    /// The first line of each column, and the number of lines after the last one.
    starts: [usize; 4],
    /// Side of the large cover; zero when the panel is too narrow for one or shows
    /// none.
    pub cover: f32,
    /// Height of the panel.
    pub height: f32,
    /// Whether all three action buttons fit, or only the main one.
    pub all_actions: bool,
    /// Whether the row of chips that say why the filter matched is shown.
    pub reasons: bool,
    /// Whether the line under the title has a second line, for its folded parts.
    pub meta_open: bool,
}

impl PanelGeometry {
    /// The geometry of a panel `width` wide that lists `lines`, with its large cover
    /// beside the list where it fits, and the row of
    /// the filter's reasons under the title when there are `reasons`.
    pub fn new(width: f32, lines: &[PanelLine], reasons: bool) -> Self {
        let cover = match width {
            width if width >= 640.0 => 200.0,
            width if width >= 440.0 => 132.0,
            _ => 0.0,
        };
        let text_left = if cover > 0.0 { PAD + cover + COVER_GAP } else { PAD };
        let list = width - text_left - PAD;
        let columns = if lines.len() > LONG_ALBUM && list >= 3.0 * THIRD_COLUMN + 2.0 * COLUMN_GAP {
            3
        } else if list >= TWO_COLUMNS {
            2
        } else {
            1
        };
        let (rows, starts) = column_breaks(lines, columns);
        let reasons_height = if reasons { REASONS } else { 0.0 };
        let text = TITLE + META + reasons_height + LIST_GAP + rows as f32 * LINE;
        Self {
            columns,
            pitch: LINE,
            playlist: false,
            rows,
            starts,
            cover,
            height: 2.0 * PAD + text.max(cover),
            all_actions: width >= 520.0,
            reasons,
            meta_open: false,
        }
    }

    pub fn playlist(width: f32, rows: usize) -> Self {
        let pitch = 50.0;
        Self {
            columns: 1,
            rows,
            pitch,
            playlist: true,
            starts: [0, rows, rows, rows],
            cover: TITLE + META,
            height: 2.0 * PAD + TITLE + META + LIST_GAP + rows as f32 * pitch,
            all_actions: width >= 560.0,
            reasons: false,
            meta_open: false,
        }
    }

    pub fn pinned_header(&self, top: f32) -> f32 {
        if !self.playlist {
            return 0.0;
        }
        (-top).clamp(0.0, (self.height - self.list_top() - PAD).max(0.0))
    }

    /// The geometry with a second line under the title for the parts that fold away
    /// (`open`), or without.
    pub fn with_meta_open(self, open: bool) -> Self {
        let extra = if open && !self.meta_open { META } else { 0.0 };
        let text = self.list_top() - PAD + extra + self.rows as f32 * LINE;
        Self { meta_open: open || self.meta_open, height: 2.0 * PAD + text.max(self.cover), ..self }
    }

    /// Left edge of the text block, from the left edge of the panel.
    pub fn text_left(&self) -> f32 {
        if self.playlist {
            PAD + PLAYLIST_TITLE_INSET
        } else if self.cover > 0.0 {
            PAD + self.cover + COVER_GAP
        } else {
            PAD
        }
    }

    /// Top edge of the track list, from the top edge of the panel.
    pub fn list_top(&self) -> f32 {
        let meta = if self.meta_open { 2.0 * META } else { META };
        PAD + TITLE + meta + if self.reasons { REASONS } else { 0.0 } + LIST_GAP
    }

    /// The lines of a column, as indices into the list of lines.
    pub fn column(&self, column: usize) -> Range<usize> {
        let column = column.min(self.columns - 1);
        self.starts[column]..self.starts[column + 1]
    }

    /// The column and the row a line is in.
    pub fn place(&self, line: usize) -> (usize, usize) {
        let column = (0..self.columns).rfind(|column| self.starts[*column] <= line).unwrap_or(0);
        (column, line - self.starts[column])
    }

    /// The rows of the track list that are on screen. `panel_top` is the top edge of
    /// the panel from the top of the viewport, `shown` how much of the panel's height
    /// is currently unfolded.
    pub fn visible_rows(&self, panel_top: f32, shown: f32, viewport: f32) -> Range<usize> {
        let list_top = panel_top + self.list_top();
        let visible_bottom = (panel_top + shown).min(viewport);
        let first =
            ((if self.playlist { self.list_top() } else { 0.0 } - list_top) / self.pitch).floor().max(0.0) as usize;
        let end = ((visible_bottom - list_top) / self.pitch).ceil().max(0.0) as usize;
        first.min(self.rows)..end.min(self.rows)
    }

    /// The lines of a column that fall into a range of rows, as indices into the
    /// list of lines.
    pub fn lines_in(&self, column: usize, rows: Range<usize>) -> Range<usize> {
        let lines = self.column(column);
        let start = (lines.start + rows.start).min(lines.end);
        let end = (lines.start + rows.end).min(lines.end);
        start..end.max(start)
    }
}

/// Where the columns of a track list start, filled one after the other: the rows of
/// the longest column and the first line of each column (with the end after them).
///
/// A column never ends on a disc separator: the separator moves to the top of the
/// next column, with its tracks.
fn column_breaks(lines: &[PanelLine], columns: usize) -> (usize, [usize; 4]) {
    let count = lines.len();
    let columns = columns.clamp(1, 3);
    let mut rows = count.div_ceil(columns).max(1);
    loop {
        let mut starts = [count; 4];
        starts[0] = 0;
        let mut at = 0;
        for start in &mut starts[1..columns] {
            let mut end = (at + rows).min(count);
            if end < count && end > at + 1 && matches!(lines[end - 1], PanelLine::Disc(_)) {
                end -= 1;
            }
            *start = end;
            at = end;
        }
        if count - at <= rows {
            let longest = (0..columns).map(|column| starts[column + 1] - starts[column]).max().unwrap_or(0);
            return (longest, starts);
        }
        rows += 1;
    }
}

/// How the panel of an open group is laid out: the header, the group's albums in
/// rows of cells like the grid's own, and the card of the album opened among them
/// under its row, which pushes the rows below it down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GroupGeometry {
    /// Top edge of the first row of albums, from the top edge of the panel.
    pub grid_top: f32,
    /// Number of albums.
    pub count: usize,
    /// Columns and rows of albums.
    pub cols: usize,
    pub rows: usize,
    /// Side of a cover.
    pub cover: f32,
    /// Height of a cell: the cover, its caption and the row of reasons if any.
    pub cell: f32,
    /// The row the opened album hangs under.
    pub open_row: Option<usize>,
    /// Top edge of the card of the opened album.
    pub album_top: f32,
    /// The layout of that card, [`GroupGeometry::card_width`] wide.
    pub album: Option<PanelGeometry>,
    card_fraction: f32,
    /// Height of the panel.
    pub height: f32,
}

impl GroupGeometry {
    /// The geometry of a group panel `width` wide holding `count` albums whose covers
    /// aim for `aim` (the grid's own cover size; the group's are a little smaller).
    /// `reasons` gives every cell a row of chips under its caption. `open` is the
    /// opened album's index with the layout of its card.
    pub fn new(width: f32, aim: f32, count: usize, reasons: bool, open: Option<(usize, PanelGeometry)>) -> Self {
        let grid_top = PAD + TITLE + META + LIST_GAP;
        let inner = (width - 2.0 * PAD).max(1.0);
        let aim = (aim * INNER_COVER_SHARE).clamp(INNER_COVER_RANGE.0, INNER_COVER_RANGE.1);
        let fitting = (inner + INNER_COLUMN_GAP) / (aim + INNER_COLUMN_GAP);
        let cols = if fitting.is_finite() { (fitting.round() as usize).max(1) } else { 1 };
        let cover = ((inner - (cols as f32 - 1.0) * INNER_COLUMN_GAP) / cols as f32).max(1.0);
        let cell = cover + INNER_CAPTION + if reasons { INNER_REASONS } else { 0.0 };
        let rows = count.div_ceil(cols);
        let open = open.filter(|(index, _)| *index < count);
        let mut geometry = Self {
            grid_top,
            count,
            cols,
            rows,
            cover,
            cell,
            open_row: open.map(|(index, _)| index / cols),
            album_top: 0.0,
            album: open.map(|(_, album)| album),
            card_fraction: 1.0,
            height: 0.0,
        };
        if let Some(row) = geometry.open_row {
            geometry.album_top = geometry.row_top(row) + cell + INNER_GAP;
        }
        geometry.height = match rows.checked_sub(1) {
            None => grid_top + PAD,
            Some(last) => {
                let below = if geometry.open_row == Some(last) { geometry.card_room() } else { 0.0 };
                geometry.row_top(last) + cell + below + PAD
            }
        };
        geometry
    }

    /// The width of the card of an album opened in a panel `width` wide.
    pub fn card_width(width: f32) -> f32 {
        (width - 2.0 * PAD).max(0.0)
    }

    /// The room the card of the opened album takes under its row.
    fn card_room(&self) -> f32 {
        self.album.map_or(0.0, |album| INNER_GAP * self.card_fraction + album.height)
    }

    /// Grow the gap and card together so later rows follow the exposed edge.
    pub fn reveal_card(&mut self, fraction: f32) {
        if let Some(album) = &mut self.album {
            let hidden = (1.0 - fraction) * (INNER_GAP + album.height);
            self.height -= hidden;
            self.card_fraction = fraction;
            self.album_top -= (1.0 - fraction) * INNER_GAP;
            album.height *= fraction;
            if fraction <= 0.0 {
                self.open_row = None;
                self.album = None;
            }
        }
    }

    /// Distance from the top of one row to the top of the next without a card between.
    pub fn row_pitch(&self) -> f32 {
        self.cell + INNER_ROW_GAP
    }

    /// Top edge of a row, from the top edge of the panel. `row` may be one past the
    /// last.
    pub fn row_top(&self, row: usize) -> f32 {
        let card = if self.open_row.is_some_and(|open| open < row) { self.card_room() } else { 0.0 };
        self.grid_top + row as f32 * self.row_pitch() + card
    }

    /// The row an album is in.
    pub fn row_of(&self, index: usize) -> usize {
        index / self.cols
    }

    /// Left edge of the cell of an album, from the left edge of the panel.
    pub fn cell_left(&self, index: usize) -> f32 {
        PAD + (index % self.cols) as f32 * (self.cover + INNER_COLUMN_GAP)
    }

    /// The rows that intersect the viewport, and `extra` more on either side.
    /// `panel_top` is the top edge of the panel from the top of the viewport, `shown`
    /// how much of the panel's height is unfolded.
    pub fn visible_rows(&self, panel_top: f32, shown: f32, viewport: f32, extra: usize) -> Range<usize> {
        let top = -panel_top;
        let bottom = shown.min(viewport - panel_top);
        let first = (0..self.rows).find(|row| self.row_top(*row) + self.cell > top).unwrap_or(self.rows);
        let end = (first..self.rows).find(|row| self.row_top(*row) >= bottom).unwrap_or(self.rows);
        first.saturating_sub(extra)..(end + extra).min(self.rows)
    }

    /// A range stays within its group. A page or count past the boundary
    /// lands in the last reachable row, as repeated single steps would.
    pub fn clamped_step_rows(&self, index: usize, rows: isize) -> Option<usize> {
        let last = self.rows.checked_sub(1)?;
        let from = self.row_of(index);
        let to = from.saturating_add_signed(rows).min(last);
        (from != to).then(|| (to * self.cols + index % self.cols).min(self.count - 1))
    }

    /// The album a step of `rows` rows from `index` lands on: the same column, or the
    /// last album when the row below is shorter. `None` past the first or last row.
    pub fn step_rows(&self, index: usize, rows: isize) -> Option<usize> {
        let row = self.row_of(index) as isize + rows;
        if row < 0 || row as usize >= self.rows {
            return None;
        }
        Some((row as usize * self.cols + index % self.cols).min(self.count.saturating_sub(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanding_genres_keeps_the_same_first_row_and_links() {
        let meta = [
            MetaPart::link("Artist", 0),
            MetaPart::link("Rock", 1).foldable(),
            MetaPart::link("Jazz", 2).foldable(),
            MetaPart::text("9 tracks"),
        ];
        let closed = MetaLayout::new(&meta, 1, false);
        let open = MetaLayout::new(&meta, 1, true);
        assert_eq!(open.first, closed.first);
        assert_eq!(open.second, [2]);
        assert_eq!(open.stops(&meta), [MetaStop::Link(0), MetaStop::Link(1), MetaStop::More, MetaStop::Link(2)]);
    }

    #[test]
    fn short_facts_keep_their_width_next_to_long_names() {
        assert_eq!(label_limit([410.0, 28.0, 48.0, 30.0].into_iter(), 210.0), 104.0);
        assert_eq!(label_limit([200.0, 20.0, 120.0].into_iter(), 100.0), 40.0);
        assert_eq!(label_limit([14.0, 26.0].into_iter(), 40.0), f32::INFINITY);
        assert_eq!(label_limit([14.0].into_iter(), -5.0), 0.0);
    }

    #[test]
    fn folding_accounts_for_the_chip_replacing_the_last_visible_genre() {
        let meta = [
            MetaPart::text("artist"),
            MetaPart::text("rock").foldable(),
            MetaPart::text("jazz").foldable(),
            MetaPart::text("time"),
        ];
        let count = |room| fold_count(&meta, &[60.0, 50.0, 40.0, 30.0], 10.0, room, |_| 20.0);
        assert_eq!(count(210.0), 0);
        assert_eq!(count(190.0), 1);
        assert_eq!(count(189.0), 2);
        assert_eq!(count(20.0), 2);
    }

    fn track(disc: u32, number: u32) -> AlbumTrack {
        AlbumTrack {
            explicit: false,
            id: u128::from(number),
            disc,
            number: number.to_string().into(),
            title: "Title".into(),
            duration: "3:00".into(),
            mark: TrackMark::None,
        }
    }

    fn plain(count: usize) -> Vec<PanelLine> {
        (0..count).map(PanelLine::Track).collect()
    }

    #[test]
    fn disc_separators_only_on_multi_disc_albums() {
        let single = lines(&[track(1, 1), track(1, 2)]);
        assert_eq!(single, vec![PanelLine::Track(0), PanelLine::Track(1)]);

        let double = lines(&[track(1, 1), track(2, 1), track(2, 2)]);
        assert_eq!(double.len(), 5);
        assert_eq!(double[0], PanelLine::Disc("Disc 1".into()));
        assert_eq!(double[2], PanelLine::Disc("Disc 2".into()));
        assert_eq!(double[4], PanelLine::Track(2));
        let tracks = [track(1, 1), track(2, 1), track(2, 2)];
        let mut paged = lines(&tracks[..1]);
        append_lines(&mut paged, &tracks[..2], 1);
        append_lines(&mut paged, &tracks, 2);
        assert_eq!(paged, double);
        assert!(lines(&[]).is_empty());
    }

    #[test]
    fn playlist_rows_scroll_below_the_pinned_header_at_any_width() {
        for width in [360., 800., 1600.] {
            let g = PanelGeometry::playlist(width, 120);
            assert_eq!(g.columns, 1);
            assert_eq!(g.place(119), (0, 119));
            assert_eq!(g.pinned_header(10.), 0.);
            let scroll = 31. * g.pitch;
            assert_eq!(g.pinned_header(-scroll), scroll);
            assert_eq!(g.visible_rows(-scroll, g.height, g.list_top() + 5. * g.pitch), 31..36);
            assert_eq!(g.visible_rows(-g.height, g.height, 500.), 120..120);
        }
    }

    #[test]
    fn panel_is_never_shorter_than_its_cover() {
        let empty = PanelGeometry::new(764.0, &[], false);
        assert_eq!(empty.height, 240.0);
        // Ten tracks in two columns are as high as the cover beside them.
        let ten = PanelGeometry::new(764.0, &plain(10), false);
        assert_eq!((ten.columns, ten.rows), (2, 5));
        assert!((ten.height - 242.0).abs() < 1.0);
        assert!(PanelGeometry::new(764.0, &plain(60), false).height > ten.height);
    }

    #[test]
    fn narrow_panels_use_one_column_and_drop_the_cover() {
        let medium = PanelGeometry::new(500.0, &plain(9), false);
        assert_eq!((medium.columns, medium.rows, medium.cover), (1, 9, 132.0));
        assert!(!medium.all_actions);
        let narrow = PanelGeometry::new(300.0, &plain(9), false);
        assert_eq!(narrow.cover, 0.0);
        assert_eq!(narrow.text_left(), PAD);
    }

    #[test]
    fn long_albums_get_three_columns_where_they_fit() {
        let wide = PanelGeometry::new(1000.0, &plain(30), false);
        assert_eq!((wide.columns, wide.rows), (3, 10));
        // Short albums keep two, and so do panels without the room.
        assert_eq!(PanelGeometry::new(1000.0, &plain(18), false).columns, 2);
        assert_eq!(PanelGeometry::new(780.0, &plain(30), false).columns, 2);
    }

    #[test]
    fn a_column_never_ends_on_a_disc_separator() {
        // Disc 1 with 4 tracks, disc 2 with 5: 11 lines in two columns of 6 would
        // leave "Disc 2" at the bottom of the first column.
        let tracks: Vec<AlbumTrack> = (1..=4).map(|n| track(1, n)).chain((1..=5).map(|n| track(2, n))).collect();
        let lines = lines(&tracks);
        assert_eq!(lines.len(), 11);
        let geometry = PanelGeometry::new(764.0, &lines, false);
        assert_eq!(geometry.columns, 2);
        let second = geometry.column(1);
        assert_eq!(lines[second.start], PanelLine::Disc("Disc 2".into()), "the separator opens the column");
        assert_eq!(geometry.rows, 6);
        assert_eq!(geometry.column(0), 0..5);
        assert_eq!(geometry.place(7), (1, 2));
    }

    #[test]
    fn only_rows_on_screen_are_listed() {
        // 176 lines in two columns: 88 rows, 2464 px of list.
        let geometry = PanelGeometry::new(764.0, &plain(176), false);
        assert_eq!(geometry.rows, 88);
        let list_top = geometry.list_top();
        // Panel starts 100 px below the top of a 600 px viewport.
        let rows = geometry.visible_rows(100.0, geometry.height, 600.0);
        assert_eq!(rows.start, 0);
        assert_eq!(rows.end, ((600.0 - 100.0 - list_top) / LINE).ceil() as usize);
        // Scrolled far into the list.
        let rows = geometry.visible_rows(-1000.0, geometry.height, 600.0);
        assert_eq!(rows.start, ((1000.0 - list_top) / LINE).floor() as usize);
        assert!(rows.len() <= (600.0 / LINE) as usize + 2);
        // Panel below or above the viewport, or barely unfolded.
        assert!(geometry.visible_rows(700.0, geometry.height, 600.0).is_empty());
        assert!(geometry.visible_rows(-5000.0, geometry.height, 600.0).is_empty());
        assert!(geometry.visible_rows(100.0, 40.0, 600.0).is_empty());
    }

    #[test]
    fn text_on_the_panel_is_readable_for_any_cover() {
        use crate::tint::{
            BACKDROP_MAX_LUMINANCE, CoverColors, Palette, PanelColors, Rgb, contrast, grey_of_luminance, over,
        };
        let white = |alpha: f32| gpui::Rgba { r: 1.0, g: 1.0, b: 1.0, a: alpha };
        let mut covers = vec![Rgb::hex(0xffffff), Rgb::hex(0x000000), Rgb::hex(0x808080), Rgb::hex(0xf4f1ea)];
        for hue in (0..360).step_by(10) {
            for saturation in [0.2, 0.4, 0.7, 1.0] {
                for lightness in [0.1, 0.3, 0.5, 0.7, 0.9, 0.97] {
                    covers.push(Rgb::from_hsl(hue as f32, saturation, lightness));
                }
            }
        }
        let grounds = [Palette::neutral().ground, grey_of_luminance(BACKDROP_MAX_LUMINANCE)];
        for (index, primary) in covers.iter().enumerate() {
            // Pair every colour with another, so that both ends of the gradient vary.
            let secondary = covers[(index * 7 + 3) % covers.len()];
            let panel = PanelColors::of(CoverColors { primary: *primary, secondary });
            for x in [0.0, 0.5, 1.0] {
                for ground in grounds {
                    let surface = over(panel.at(x), ground);
                    let on = |alpha: f32| contrast(over(white(alpha), surface), surface);
                    assert!(on(1.0) >= 4.5, "titles on {primary:?}");
                    assert!(on(ink::META) >= 4.5, "meta on {primary:?}: {}", on(ink::META));
                    for (what, alpha) in [("number", ink::NUMBER), ("disc", ink::DISC), ("duration", ink::DURATION)] {
                        assert!(on(alpha) >= 3.0, "{what} on {primary:?}: {}", on(alpha));
                    }
                }
            }
        }
    }

    #[test]
    fn columns_are_filled_one_after_the_other() {
        // Nine lines in two columns: five and four.
        let geometry = PanelGeometry::new(764.0, &plain(9), false);
        assert_eq!(geometry.rows, 5);
        assert_eq!(geometry.lines_in(0, 0..5), 0..5);
        assert_eq!(geometry.lines_in(1, 0..5), 5..9);
        assert_eq!(geometry.lines_in(1, 2..4), 7..9);
        assert_eq!(geometry.lines_in(1, 4..5), 9..9);
        assert_eq!(geometry.lines_in(0, 3..5), 3..5);
    }

    #[test]
    fn the_albums_of_a_group_wrap_into_rows() {
        let geometry = GroupGeometry::new(900.0, 150.0, 20, false, None);
        assert!(geometry.cols >= 5, "{}", geometry.cols);
        assert_eq!(geometry.rows, 20usize.div_ceil(geometry.cols));
        // The covers fill the row.
        let right = geometry.cell_left(geometry.cols - 1) + geometry.cover;
        assert!((right - (900.0 - PAD)).abs() < 0.01, "{right}");
        assert_eq!(geometry.row_top(1) - geometry.row_top(0), geometry.row_pitch());
        assert!((geometry.height - (geometry.row_top(geometry.rows - 1) + geometry.cell + PAD)).abs() < 0.01);
        // Steps between rows keep the column and stop at the ends.
        assert_eq!(geometry.step_rows(1, 1), Some(1 + geometry.cols));
        assert_eq!(geometry.step_rows(1, -1), None);
        assert_eq!(geometry.step_rows(19, 1), None);
        assert_eq!(geometry.step_rows(geometry.cols * (geometry.rows - 2) + geometry.cols - 1, 1), Some(19));
        assert_eq!(geometry.clamped_step_rows(0, 9999), Some((geometry.rows - 1) * geometry.cols));
        assert_eq!(geometry.clamped_step_rows(19, -9999), Some(19 % geometry.cols));
        assert_eq!(geometry.clamped_step_rows(19, 9999), None);
        // Nothing for a group without albums.
        let empty = GroupGeometry::new(900.0, 150.0, 0, false, None);
        assert_eq!((empty.rows, empty.visible_rows(0.0, 500.0, 800.0, 1)), (0, 0..0));
    }

    #[test]
    fn an_opened_album_pushes_the_rows_below_it_down() {
        let card = PanelGeometry::new(GroupGeometry::card_width(900.0), &plain(12), false);
        let closed = GroupGeometry::new(900.0, 150.0, 20, false, None);
        let open = GroupGeometry::new(900.0, 150.0, 20, false, Some((closed.cols + 1, card)));
        assert_eq!(open.open_row, Some(1));
        assert_eq!(open.row_top(1), closed.row_top(1), "rows above and its own row stay");
        assert!((open.row_top(2) - closed.row_top(2) - (card.height + INNER_GAP)).abs() < 0.01);
        assert!((open.album_top - (open.row_top(1) + open.cell + INNER_GAP)).abs() < 0.01);
        assert!((open.height - closed.height - (card.height + INNER_GAP)).abs() < 0.01);
        // Under the last row the card makes the panel end below it.
        let last = GroupGeometry::new(900.0, 150.0, 20, false, Some((19, card)));
        assert!((last.height - (last.album_top + card.height + PAD)).abs() < 0.01);
    }

    #[test]
    fn only_rows_of_a_group_on_screen_are_built() {
        // Hundreds of albums: a panel thousands of pixels high.
        let geometry = GroupGeometry::new(900.0, 150.0, 600, true, None);
        assert!(geometry.height > 10_000.0);
        let visible = geometry.visible_rows(-5000.0, geometry.height, 800.0, 0);
        assert!(!visible.is_empty() && visible.len() <= 5, "{visible:?}");
        assert!(geometry.row_top(visible.start) + geometry.cell > 5000.0);
        assert!(geometry.row_top(visible.end - 1) < 5800.0);
        // Below the viewport, or barely unfolded.
        assert!(geometry.visible_rows(900.0, geometry.height, 800.0, 0).is_empty());
        assert!(geometry.visible_rows(100.0, 40.0, 800.0, 0).is_empty());
        // The extra rows around.
        assert_eq!(geometry.visible_rows(-5000.0, geometry.height, 800.0, 1).len(), visible.len() + 2);
    }
}
