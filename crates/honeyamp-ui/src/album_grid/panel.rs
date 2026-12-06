//! The content of an open album's panel and its geometry.

use std::ops::Range;

use gpui::SharedString;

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
}

/// What the panel of an open album shows besides the album's title and cover.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumDetails {
    /// The line under the title: artist, year, genre, track count, duration.
    pub meta: SharedString,
    /// The tracks in playing order.
    pub tracks: Vec<AlbumTrack>,
    /// The index in `tracks` of the track that is playing, if one of them is.
    pub playing: Option<usize>,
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
/// Space between the two columns of the track list.
pub(crate) const COLUMN_GAP: f32 = 18.0;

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

/// How a panel of a given width is laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PanelGeometry {
    /// Columns of the track list: two where there is room, otherwise one.
    pub columns: usize,
    /// Lines per column.
    pub rows: usize,
    /// Side of the large cover; zero when the panel is too narrow for one.
    pub cover: f32,
    /// Height of the panel.
    pub height: f32,
    /// Whether all three action buttons fit, or only the main one.
    pub all_actions: bool,
}

impl PanelGeometry {
    /// The geometry of a panel `width` wide that lists `lines` lines.
    pub fn new(width: f32, lines: usize) -> Self {
        let (columns, cover) = if width >= 640.0 {
            (2, 200.0)
        } else if width >= 440.0 {
            (1, 132.0)
        } else {
            (1, 0.0)
        };
        let rows = lines.div_ceil(columns);
        let text = TITLE + META + LIST_GAP + rows as f32 * LINE;
        Self { columns, rows, cover, height: 2.0 * PAD + text.max(cover), all_actions: width >= 520.0 }
    }

    /// Left edge of the text block, from the left edge of the panel.
    pub fn text_left(&self) -> f32 {
        if self.cover > 0.0 { PAD + self.cover + COVER_GAP } else { PAD }
    }

    /// Top edge of the track list, from the top edge of the panel.
    pub fn list_top(&self) -> f32 {
        PAD + TITLE + META + LIST_GAP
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
    /// list of lines. Columns are filled one after the other.
    pub fn lines_in(&self, column: usize, rows: Range<usize>, lines: usize) -> Range<usize> {
        let start = (column * self.rows + rows.start).min(lines);
        let end = (column * self.rows + rows.end).min((column + 1) * self.rows).min(lines);
        start..end.max(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(disc: u32, number: u32) -> AlbumTrack {
        AlbumTrack { disc, number: number.to_string().into(), title: "Title".into(), duration: "3:00".into() }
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
        let empty = PanelGeometry::new(764.0, 0);
        assert_eq!(empty.height, 240.0);
        // Ten tracks in two columns are as high as the cover beside them.
        let ten = PanelGeometry::new(764.0, 10);
        assert_eq!((ten.columns, ten.rows), (2, 5));
        assert!((ten.height - 242.0).abs() < 1.0);
        assert!(PanelGeometry::new(764.0, 60).height > ten.height);
    }

    #[test]
    fn narrow_panels_use_one_column_and_drop_the_cover() {
        let medium = PanelGeometry::new(500.0, 9);
        assert_eq!((medium.columns, medium.rows, medium.cover), (1, 9, 132.0));
        assert!(!medium.all_actions);
        let narrow = PanelGeometry::new(300.0, 9);
        assert_eq!(narrow.cover, 0.0);
        assert_eq!(narrow.text_left(), PAD);
    }

    #[test]
    fn only_rows_on_screen_are_listed() {
        // 176 lines in two columns: 88 rows, 2464 px of list.
        let geometry = PanelGeometry::new(764.0, 176);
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
        let geometry = PanelGeometry::new(764.0, 9);
        assert_eq!(geometry.rows, 5);
        assert_eq!(geometry.lines_in(0, 0..5, 9), 0..5);
        assert_eq!(geometry.lines_in(1, 0..5, 9), 5..9);
        assert_eq!(geometry.lines_in(1, 2..4, 9), 7..9);
        assert_eq!(geometry.lines_in(1, 4..5, 9), 9..9);
        assert_eq!(geometry.lines_in(0, 3..5, 9), 3..5);
    }
}
