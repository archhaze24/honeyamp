//! The arithmetic of the album grid.
//!
//! Rows have one height, an open album adds a panel of known height under its row,
//! and the column count follows the width. With that, where every cell sits and which
//! rows are on screen are plain sums, so the view can build only what is visible.

use std::ops::Range;

/// Sizes of the grid, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridMetrics {
    /// The cover size the grid aims for; the real size varies with the width so that
    /// the columns fill the row.
    pub cover: f32,
    /// Space between columns.
    pub column_gap: f32,
    /// Space between rows, and between a row and the panel under it.
    pub row_gap: f32,
    /// Space left and right of the grid. The selection ring needs 5 pixels of it.
    pub pad_x: f32,
    /// Space above the first row.
    pub pad_top: f32,
    /// Space below the last row.
    pub pad_bottom: f32,
    /// Height of the title and artist lines under a cover, with the space above them.
    pub caption: f32,
    /// Height of a strip at the bottom of the viewport in which content is hard to
    /// see, because something fades or floats over it. The selection and an opened
    /// panel are kept above it.
    pub bottom_inset: f32,
}

impl Default for GridMetrics {
    fn default() -> Self {
        Self {
            cover: 150.0,
            column_gap: 18.0,
            row_gap: 20.0,
            pad_x: 6.0,
            pad_top: 6.0,
            pad_bottom: 24.0,
            caption: 42.0,
            bottom_inset: 0.0,
        }
    }
}

impl GridMetrics {
    /// How many columns a grid of this width has: as many as bring the covers
    /// closest to the size aimed for, at least one.
    pub fn columns_for(&self, width: f32) -> usize {
        let fitting = (width - 2.0 * self.pad_x + self.column_gap) / (self.cover + self.column_gap);
        if fitting.is_finite() { (fitting.round() as usize).max(1) } else { 1 }
    }

    /// The cover size at which `cols` columns fill a grid of this width.
    pub fn cover_for(&self, width: f32, cols: usize) -> f32 {
        let cols = cols.max(1) as f32;
        ((width - 2.0 * self.pad_x - (cols - 1.0) * self.column_gap) / cols).max(1.0)
    }
}

/// A panel under a row: where it is and how much room it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelSlot {
    /// Which panel of the grid this is: its index in the grid's own list.
    pub panel: usize,
    /// The row the panel hangs under.
    pub row: usize,
    /// The room the panel takes now, gap to the next row included.
    pub height_now: f32,
    /// The room it will take when its animation has finished.
    pub height_rest: f32,
}

impl PanelSlot {
    fn height(&self, at_rest: bool) -> f32 {
        if at_rest { self.height_rest } else { self.height_now }
    }
}

/// The geometry of one frame. Methods with an `at_rest` flag answer either for this
/// frame or for the state after all running panel animations.
#[derive(Clone, Debug, PartialEq)]
pub struct GridLayout {
    /// The sizes the layout was built from.
    pub metrics: GridMetrics,
    /// Number of albums.
    pub count: usize,
    /// Number of columns.
    pub cols: usize,
    /// Number of rows.
    pub rows: usize,
    /// The side of a cover.
    pub cover: f32,
    /// Width of the viewport.
    pub width: f32,
    /// Height of the viewport.
    pub height: f32,
    /// Open and closing panels, ordered by row.
    pub panels: Vec<PanelSlot>,
}

impl GridLayout {
    /// The layout of `count` albums in `cols` columns in a viewport.
    pub fn new(
        metrics: GridMetrics,
        count: usize,
        cols: usize,
        width: f32,
        height: f32,
        mut panels: Vec<PanelSlot>,
    ) -> Self {
        let cols = cols.max(1);
        panels.sort_by_key(|slot| slot.row);
        Self {
            metrics,
            count,
            cols,
            rows: count.div_ceil(cols),
            cover: metrics.cover_for(width, cols),
            width,
            height,
            panels,
        }
    }

    /// Height of a cell: the cover and its caption.
    pub fn cell_height(&self) -> f32 {
        self.cover + self.metrics.caption
    }

    /// Distance from the top of one row to the top of the next when no panel is between.
    pub fn row_pitch(&self) -> f32 {
        self.cell_height() + self.metrics.row_gap
    }

    /// The row an album is in.
    pub fn row_of(&self, album: usize) -> usize {
        album / self.cols
    }

    /// Left edge of a column, from the left edge of the viewport.
    pub fn column_left(&self, column: usize) -> f32 {
        self.metrics.pad_x + column as f32 * (self.cover + self.metrics.column_gap)
    }

    /// Horizontal centre of the cell of an album.
    pub fn cell_center_x(&self, album: usize) -> f32 {
        self.column_left(album % self.cols) + self.cover / 2.0
    }

    /// Top edge of a row in content coordinates. `row` may be one past the last row.
    pub fn row_top(&self, row: usize, at_rest: bool) -> f32 {
        let panels_above: f32 = self.panels.iter().filter(|slot| slot.row < row).map(|slot| slot.height(at_rest)).sum();
        self.metrics.pad_top + row as f32 * self.row_pitch() + panels_above
    }

    /// Top edge of the panel under a row, in content coordinates.
    pub fn panel_top(&self, row: usize, at_rest: bool) -> f32 {
        self.row_top(row, at_rest) + self.row_pitch()
    }

    /// Height of all content.
    pub fn total_height(&self, at_rest: bool) -> f32 {
        let content = self.row_top(self.rows, at_rest);
        // The gap after the last row is replaced by the bottom padding, and the last
        // row must be able to rise above the inset.
        if self.rows == 0 {
            content
        } else {
            content - self.metrics.row_gap + self.metrics.pad_bottom + self.metrics.bottom_inset
        }
    }

    /// The largest scroll offset.
    pub fn max_scroll(&self, at_rest: bool) -> f32 {
        (self.total_height(at_rest) - self.height).max(0.0)
    }

    /// The first row whose bottom edge, the panel under it included, lies below `y`.
    pub fn first_row_ending_after(&self, y: f32) -> usize {
        let (mut low, mut high) = (0, self.rows);
        while low < high {
            let middle = (low + high) / 2;
            if self.row_top(middle + 1, false) > y {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        low
    }

    /// The row at the top of the view at a scroll offset: the first whose covers show
    /// at least half below the padding at the top. A row scrolled mostly out of view,
    /// or only the panel under it, does not count; after a jump that put a row at the
    /// top ([`GridLayout::row_top`] minus the padding), it is that row.
    pub fn top_row(&self, scroll: f32) -> usize {
        let line = scroll + self.metrics.pad_top;
        let row = self.first_row_ending_after(line);
        if row + 1 < self.rows && self.row_top(row, false) + self.cover / 2.0 < line { row + 1 } else { row }
    }

    /// The first row that starts at or below `y`.
    pub fn first_row_starting_at(&self, y: f32) -> usize {
        let row = self.first_row_ending_after(y);
        if row + 1 < self.rows && self.row_top(row, false) < y { row + 1 } else { row }
    }

    /// The rows that intersect the viewport at a scroll offset, panels included.
    pub fn visible_rows(&self, scroll: f32) -> Range<usize> {
        let first = self.first_row_ending_after(scroll);
        let mut end = first;
        while end < self.rows && self.row_top(end, false) < scroll + self.height {
            end += 1;
        }
        first..end
    }

    /// The albums of a range of rows.
    pub fn albums_in(&self, rows: Range<usize>) -> Range<usize> {
        (rows.start * self.cols).min(self.count)..(rows.end * self.cols).min(self.count)
    }

    /// The scroll offset that brings a row fully into view from `current`, or `None`
    /// if it already is. Answers for the state at rest.
    pub fn scroll_to_reveal(&self, row: usize, current: f32) -> Option<f32> {
        let top = self.row_top(row, true) - self.metrics.pad_top;
        let bottom = self.row_top(row, true) + self.cell_height() + self.metrics.pad_top;
        let clear = self.clear_height();
        let goal = if top < current {
            top
        } else if bottom > current + clear {
            bottom - clear
        } else {
            return None;
        };
        Some(goal.clamp(0.0, self.max_scroll(true)))
    }

    /// Height of the part of the viewport above the bottom inset.
    pub fn clear_height(&self) -> f32 {
        (self.height - self.metrics.bottom_inset).max(self.height / 2.0)
    }
}

/// The album a move of `rows` rows up or down lands on, or `None` when there is
/// nowhere to go. Stepping down into a shorter last row lands on its last album.
pub fn move_rows(selected: usize, rows: isize, cols: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let cols = cols.max(1) as isize;
    let last = count as isize - 1;
    let selected = (selected as isize).min(last);
    let target = selected + rows * cols;
    let target = if target > last {
        if selected / cols == last / cols {
            return None;
        }
        last
    } else if target < 0 {
        if selected / cols == 0 {
            return None;
        }
        selected % cols
    } else {
        target
    };
    Some(target as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 50 albums in 5 columns in a 776 x 600 viewport, with panels given as
    /// `(row, height now, height at rest)`.
    fn layout(panels: &[(usize, f32, f32)]) -> GridLayout {
        let panels = panels
            .iter()
            .enumerate()
            .map(|(panel, &(row, height_now, height_rest))| PanelSlot { panel, row, height_now, height_rest })
            .collect();
        GridLayout::new(GridMetrics::default(), 50, 5, 776.0, 600.0, panels)
    }

    #[test]
    fn columns_follow_the_width() {
        let metrics = GridMetrics::default();
        assert_eq!(metrics.columns_for(100.0), 1);
        assert_eq!(metrics.columns_for(-5.0), 1);
        assert_eq!(metrics.columns_for(f32::NAN), 1);
        assert_eq!(metrics.columns_for(776.0), 5, "the main window with both panels open");
        assert_eq!(metrics.columns_for(1384.0), 8, "the main window with both panels hidden");
        let mut previous = 1;
        for width in (100..3000).step_by(7) {
            let cols = metrics.columns_for(width as f32);
            assert!(cols >= previous, "columns never decrease as the grid widens");
            previous = cols;
        }
    }

    #[test]
    fn covers_fill_the_row() {
        let metrics = GridMetrics::default();
        for width in [320.0, 776.0, 1384.0, 2400.0] {
            let cols = metrics.columns_for(width);
            let cover = metrics.cover_for(width, cols);
            let used = 2.0 * metrics.pad_x + cols as f32 * cover + (cols - 1) as f32 * metrics.column_gap;
            assert!((used - width).abs() < 1e-3);
            assert!(cover > 100.0 && cover < 240.0, "{width}: {cover}");
        }
        assert!(metrics.cover_for(0.0, 3) >= 1.0);
        assert!(metrics.cover_for(500.0, 0) > 1.0);
    }

    #[test]
    fn rows_and_cells() {
        let grid = layout(&[]);
        assert_eq!(grid.rows, 10);
        assert_eq!(grid.row_of(4), 0);
        assert_eq!(grid.row_of(5), 1);
        assert_eq!(grid.column_left(0), 6.0);
        assert!((grid.column_left(4) + grid.cover + 6.0 - 776.0).abs() < 1e-3, "the last column ends at the padding");
        assert_eq!(GridLayout::new(GridMetrics::default(), 51, 5, 776.0, 600.0, Vec::new()).rows, 11);
        let empty = GridLayout::new(GridMetrics::default(), 0, 5, 776.0, 600.0, Vec::new());
        assert_eq!((empty.rows, empty.max_scroll(true)), (0, 0.0));
        assert_eq!(empty.visible_rows(0.0), 0..0);
    }

    #[test]
    fn rows_below_a_panel_are_pushed_down() {
        let closed = layout(&[]);
        let open = layout(&[(2, 100.0, 300.0)]);
        assert_eq!(open.row_top(2, false), closed.row_top(2, false));
        assert_eq!(open.row_top(3, false), closed.row_top(3, false) + 100.0);
        assert_eq!(open.row_top(3, true), closed.row_top(3, true) + 300.0);
        assert_eq!(open.total_height(true), closed.total_height(true) + 300.0);
        assert_eq!(open.panel_top(2, false), closed.row_top(3, false));
        assert!(open.max_scroll(true) > open.max_scroll(false));
    }

    #[test]
    fn first_visible_row_accounts_for_panels() {
        let closed = layout(&[]);
        let pitch = closed.row_pitch();
        assert_eq!(closed.first_row_ending_after(0.0), 0);
        assert_eq!(closed.first_row_ending_after(6.0 + pitch - 1.0), 0);
        assert_eq!(closed.first_row_ending_after(6.0 + pitch), 1);
        assert_eq!(closed.first_row_ending_after(1.0e9), closed.rows);

        // Scrolled into the panel under row 0: row 0 still counts as the first row.
        let open = layout(&[(0, 400.0, 400.0)]);
        assert_eq!(open.first_row_ending_after(6.0 + pitch + 200.0), 0);
        assert_eq!(open.first_row_starting_at(6.0 + pitch + 200.0), 1);
        assert_eq!(open.first_row_starting_at(open.row_top(1, false)), 1);
    }

    #[test]
    fn the_top_row_is_the_one_mostly_in_view() {
        let closed = layout(&[]);
        let pad = closed.metrics.pad_top;
        assert_eq!(closed.top_row(0.0), 0);
        // A jump puts row 3 at the top: the row above still ends just inside the
        // padding, but row 3 is the one at the top.
        assert_eq!(closed.top_row(closed.row_top(3, false) - pad), 3);
        // Scrolled a little further, row 3 still counts while half its cover shows.
        assert_eq!(closed.top_row(closed.row_top(3, false) - pad + closed.cover * 0.4), 3);
        assert_eq!(closed.top_row(closed.row_top(3, false) - pad + closed.cover * 0.6), 4);
        // Scrolled into the panel under row 0, the next row is at the top.
        let open = layout(&[(0, 400.0, 400.0)]);
        assert_eq!(open.top_row(open.row_top(0, false) + open.row_pitch() + 200.0 - pad), 1);
    }

    #[test]
    fn visible_range_with_an_open_panel() {
        let closed = layout(&[]);
        let pitch = closed.row_pitch();
        // 600 px of viewport over rows of about 200 px: three rows at the top.
        assert_eq!(closed.visible_rows(0.0), 0..(600.0 / pitch).ceil() as usize);
        assert_eq!(closed.albums_in(closed.visible_rows(0.0)), 0..15);
        assert_eq!(closed.visible_rows(closed.max_scroll(true)).end, 10);

        // A 500 px panel under row 0 leaves room for less below it.
        let open = layout(&[(0, 500.0, 500.0)]);
        assert_eq!(open.visible_rows(0.0), 0..1);
        assert_eq!(open.visible_rows(pitch + 300.0), 0..3);
        // Half-open, the panel has pushed the rows only half as far.
        let opening = layout(&[(0, 250.0, 500.0)]);
        assert_eq!(opening.visible_rows(0.0), 0..2);
        assert_eq!(opening.albums_in(8..12), 40..50);
    }

    #[test]
    fn reveals_rows_outside_the_viewport() {
        let grid = layout(&[]);
        assert_eq!(grid.scroll_to_reveal(0, 0.0), None);
        assert_eq!(grid.scroll_to_reveal(0, 300.0), Some(0.0));
        let goal = grid.scroll_to_reveal(5, 0.0).expect("row 5 is below the viewport");
        assert!((goal + grid.height - (grid.row_top(5, true) + grid.cell_height() + 6.0)).abs() < 1e-3);
        let last = grid.scroll_to_reveal(9, 0.0).expect("the last row is below the viewport");
        assert!(last <= grid.max_scroll(true));
        assert_eq!(grid.visible_rows(last).end, 10);
        assert_eq!(grid.scroll_to_reveal(9, 1.0e9), Some(grid.max_scroll(true)), "the goal never exceeds the content");
    }

    #[test]
    fn revealed_rows_stay_above_the_bottom_inset() {
        let metrics = GridMetrics { bottom_inset: 80.0, ..GridMetrics::default() };
        let grid = GridLayout::new(metrics, 50, 5, 776.0, 600.0, Vec::new());
        let plain = layout(&[]);
        assert_eq!(grid.clear_height(), 520.0);
        let goal = grid.scroll_to_reveal(5, 0.0).expect("row 5 is below the viewport");
        assert_eq!(goal, plain.scroll_to_reveal(5, 0.0).expect("row 5 is below the viewport") + 80.0);
        // The last row can be scrolled clear of the inset.
        assert_eq!(grid.max_scroll(true), plain.max_scroll(true) + 80.0);
        let last = grid.scroll_to_reveal(9, 0.0).expect("the last row is below the viewport");
        assert!(grid.row_top(9, true) + grid.cell_height() <= last + grid.clear_height());
        // An inset taller than the viewport does not turn the arithmetic upside down.
        let silly = GridMetrics { bottom_inset: 5000.0, ..GridMetrics::default() };
        assert_eq!(GridLayout::new(silly, 50, 5, 776.0, 600.0, Vec::new()).clear_height(), 300.0);
    }

    #[test]
    fn moving_by_rows() {
        // 13 albums in 5 columns: rows of 5, 5 and 3.
        assert_eq!(move_rows(1, 1, 5, 13), Some(6));
        assert_eq!(move_rows(6, 1, 5, 13), Some(11));
        assert_eq!(move_rows(9, 1, 5, 13), Some(12), "a shorter last row takes the step on its last album");
        assert_eq!(move_rows(11, 1, 5, 13), None);
        assert_eq!(move_rows(7, -1, 5, 13), Some(2));
        assert_eq!(move_rows(2, -1, 5, 13), None);
        assert_eq!(move_rows(12, -5, 5, 13), Some(2));
        assert_eq!(move_rows(0, 1, 5, 0), None);
        assert_eq!(move_rows(99, -1, 5, 13), Some(7), "a selection past the end counts as the last album");
    }
}
