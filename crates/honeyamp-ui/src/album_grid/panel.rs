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
}

impl MetaPart {
    /// Plain text.
    pub fn text(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), link: None }
    }

    /// A link with the owner's id for it.
    pub fn link(text: impl Into<SharedString>, link: u64) -> Self {
        Self { text: text.into(), link: Some(link) }
    }
}

/// What the panel of an open album shows besides the album's title and cover.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumDetails {
    /// The line under the title, in pieces shown with ` · ` between them: artist,
    /// year, genres, track count, duration.
    pub meta: Vec<MetaPart>,
    /// The tracks in playing order.
    pub tracks: Vec<AlbumTrack>,
    /// The index in `tracks` of the track that is playing, if one of them is.
    pub playing: Option<usize>,
}

/// An album among those of an open group.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupAlbum {
    /// The album's key; its cover is asked for and given under it, and events about
    /// it name it.
    pub key: AlbumKey,
    /// The title under the cover.
    pub title: SharedString,
    /// The small line under the title, such as the year.
    pub detail: SharedString,
    /// The cover's colours, shown until the cover arrives.
    pub colors: CoverColors,
}

/// What the panel of an open group (an artist, a year, a genre) shows.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupDetails {
    /// The line under the group's name, such as `9 albums · 1993–2016`.
    pub meta: SharedString,
    /// The albums of the group in order.
    pub albums: Vec<GroupAlbum>,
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
    let multi_disc = tracks.first().is_some_and(|first| tracks.iter().any(|track| track.disc != first.disc));
    let mut lines = Vec::with_capacity(tracks.len() + 2);
    let mut disc = None;
    for (index, track) in tracks.iter().enumerate() {
        if multi_disc && disc != Some(track.disc) {
            disc = Some(track.disc);
            lines.push(PanelLine::Disc(format!("Disc {}", track.disc).into()));
        }
        lines.push(PanelLine::Track(index));
    }
    lines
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
/// Space between the columns of the track list.
pub(crate) const COLUMN_GAP: f32 = 18.0;
/// The narrowest list that is split into two columns.
const TWO_COLUMNS: f32 = 360.0;
/// The narrowest a column of a three-column list may get.
const THIRD_COLUMN: f32 = 190.0;
/// Albums with more lines than this get a third column where it fits.
const LONG_ALBUM: usize = 20;
/// Side of a cover among the albums of a group.
pub(crate) const STRIP_COVER: f32 = 128.0;
/// Space between those covers.
pub(crate) const STRIP_GAP: f32 = 16.0;
/// Height of the title and the detail under such a cover, with the space above them.
pub(crate) const STRIP_CAPTION: f32 = 42.0;
/// Space between the albums of a group and the card of the one opened among them.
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
}

impl PanelGeometry {
    /// The geometry of a panel `width` wide that lists `lines`, with its large cover
    /// beside the list where it fits (`with_cover`) or without one.
    pub fn new(width: f32, lines: &[PanelLine], with_cover: bool) -> Self {
        let cover = match width {
            _ if !with_cover => 0.0,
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
        let text = TITLE + META + LIST_GAP + rows as f32 * LINE;
        Self { columns, rows, starts, cover, height: 2.0 * PAD + text.max(cover), all_actions: width >= 520.0 }
    }

    /// Left edge of the text block, from the left edge of the panel.
    pub fn text_left(&self) -> f32 {
        if self.cover > 0.0 { PAD + self.cover + COVER_GAP } else { PAD }
    }

    /// Top edge of the track list, from the top edge of the panel.
    pub fn list_top(&self) -> f32 {
        PAD + TITLE + META + LIST_GAP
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
        let first = ((0.0 - list_top) / LINE).floor().max(0.0) as usize;
        let end = ((visible_bottom - list_top) / LINE).ceil().max(0.0) as usize;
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

/// How the panel of an open group is laid out: the header, a row of the group's
/// albums, and the card of the album opened among them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GroupGeometry {
    /// Top edge of the row of albums, from the top edge of the panel.
    pub strip_top: f32,
    /// Top edge of the card of the opened album.
    pub album_top: f32,
    /// The layout of that card, `width - 2 * PAD` wide, when an album is open.
    pub album: Option<PanelGeometry>,
    /// Height of the panel.
    pub height: f32,
}

impl GroupGeometry {
    /// The geometry of a group panel `width` wide, with the lines of the opened album
    /// if one is open.
    pub fn new(width: f32, open: Option<&[PanelLine]>) -> Self {
        let strip_top = PAD + TITLE + META + LIST_GAP;
        let strip_bottom = strip_top + STRIP_COVER + STRIP_CAPTION;
        let album = open.map(|lines| PanelGeometry::new(width - 2.0 * PAD, lines, false));
        let album_top = strip_bottom + INNER_GAP;
        let height = album.map_or(strip_bottom + PAD, |album| album_top + album.height + PAD);
        Self { strip_top, album_top, album, height }
    }

    /// The width of the row of albums in a panel `width` wide.
    pub fn strip_width(width: f32) -> f32 {
        (width - 2.0 * PAD).max(0.0)
    }

    /// Left edge of an album of the row, from the row's left edge before scrolling.
    pub fn strip_left(index: usize) -> f32 {
        index as f32 * (STRIP_COVER + STRIP_GAP)
    }

    /// How far the row of `count` albums can scroll in a row `strip` wide.
    pub fn strip_max_scroll(count: usize, strip: f32) -> f32 {
        let content = (count as f32 * (STRIP_COVER + STRIP_GAP) - STRIP_GAP).max(0.0);
        (content - strip).max(0.0)
    }

    /// The albums of the row that are on screen at a scroll offset, and `extra` on
    /// either side.
    pub fn strip_visible(count: usize, strip: f32, scroll: f32, extra: usize) -> Range<usize> {
        let pitch = STRIP_COVER + STRIP_GAP;
        let first = ((scroll / pitch).floor().max(0.0) as usize).saturating_sub(extra);
        let end = (((scroll + strip) / pitch).ceil().max(0.0) as usize + extra).min(count);
        first.min(end)..end
    }

    /// The scroll offset that brings album `index` of the row into view with the
    /// space of half a cover around it, or `None` if it is in view.
    pub fn strip_reveal(index: usize, count: usize, strip: f32, scroll: f32) -> Option<f32> {
        let left = Self::strip_left(index);
        let margin = STRIP_COVER / 2.0;
        let goal = if left - margin < scroll {
            left - margin
        } else if left + STRIP_COVER + margin > scroll + strip {
            left + STRIP_COVER + margin - strip
        } else {
            return None;
        };
        Some(goal.clamp(0.0, Self::strip_max_scroll(count, strip)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(disc: u32, number: u32) -> AlbumTrack {
        AlbumTrack {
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
        assert!(lines(&[]).is_empty());
    }

    #[test]
    fn panel_is_never_shorter_than_its_cover() {
        let empty = PanelGeometry::new(764.0, &[], true);
        assert_eq!(empty.height, 240.0);
        // Ten tracks in two columns are as high as the cover beside them.
        let ten = PanelGeometry::new(764.0, &plain(10), true);
        assert_eq!((ten.columns, ten.rows), (2, 5));
        assert!((ten.height - 242.0).abs() < 1.0);
        assert!(PanelGeometry::new(764.0, &plain(60), true).height > ten.height);
    }

    #[test]
    fn narrow_panels_use_one_column_and_drop_the_cover() {
        let medium = PanelGeometry::new(500.0, &plain(9), true);
        assert_eq!((medium.columns, medium.rows, medium.cover), (1, 9, 132.0));
        assert!(!medium.all_actions);
        let narrow = PanelGeometry::new(300.0, &plain(9), true);
        assert_eq!(narrow.cover, 0.0);
        assert_eq!(narrow.text_left(), PAD);
        // Without a cover the list takes the room.
        assert_eq!(PanelGeometry::new(500.0, &plain(9), false).columns, 2);
    }

    #[test]
    fn long_albums_get_three_columns_where_they_fit() {
        let wide = PanelGeometry::new(1000.0, &plain(30), true);
        assert_eq!((wide.columns, wide.rows), (3, 10));
        // Short albums keep two, and so do panels without the room.
        assert_eq!(PanelGeometry::new(1000.0, &plain(18), true).columns, 2);
        assert_eq!(PanelGeometry::new(780.0, &plain(30), true).columns, 2);
    }

    #[test]
    fn a_column_never_ends_on_a_disc_separator() {
        // Disc 1 with 4 tracks, disc 2 with 5: 11 lines in two columns of 6 would
        // leave "Disc 2" at the bottom of the first column.
        let tracks: Vec<AlbumTrack> = (1..=4).map(|n| track(1, n)).chain((1..=5).map(|n| track(2, n))).collect();
        let lines = lines(&tracks);
        assert_eq!(lines.len(), 11);
        let geometry = PanelGeometry::new(764.0, &lines, true);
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
        let geometry = PanelGeometry::new(764.0, &plain(176), true);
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
        let geometry = PanelGeometry::new(764.0, &plain(9), true);
        assert_eq!(geometry.rows, 5);
        assert_eq!(geometry.lines_in(0, 0..5), 0..5);
        assert_eq!(geometry.lines_in(1, 0..5), 5..9);
        assert_eq!(geometry.lines_in(1, 2..4), 7..9);
        assert_eq!(geometry.lines_in(1, 4..5), 9..9);
        assert_eq!(geometry.lines_in(0, 3..5), 3..5);
    }

    #[test]
    fn the_row_of_a_group_scrolls_to_show_its_selection() {
        let strip = 600.0;
        assert_eq!(GroupGeometry::strip_max_scroll(3, strip), 0.0);
        let max = GroupGeometry::strip_max_scroll(20, strip);
        assert!(max > 2000.0);
        assert_eq!(GroupGeometry::strip_reveal(1, 20, strip, 0.0), None);
        let goal = GroupGeometry::strip_reveal(10, 20, strip, 0.0).expect("album 10 is off to the right");
        let left = GroupGeometry::strip_left(10);
        assert!(left >= goal && left + STRIP_COVER <= goal + strip);
        assert_eq!(GroupGeometry::strip_reveal(19, 20, strip, 0.0), Some(max));
        // Only the covers on screen, and a few around them, are built.
        let visible = GroupGeometry::strip_visible(500, strip, 1440.0, 1);
        assert!(visible.len() <= 7, "{visible:?}");
        assert!(GroupGeometry::strip_visible(0, strip, 0.0, 2).is_empty());
        // An open album makes the panel taller.
        let closed = GroupGeometry::new(900.0, None);
        let open = GroupGeometry::new(900.0, Some(&plain(12)));
        assert!(open.height > closed.height + 6.0 * LINE);
    }
}
