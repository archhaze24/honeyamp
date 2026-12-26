//! Playback moves independently of the keyboard outline. Keep positions
//! relative to the list so a panel can open or scroll during a track change.
use crate::motion::{Clock, Motion, Spring, Time, Tween, follow_track};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Row {
    pub column: usize,
    pub index: usize,
}

struct Fill {
    row: Row,
    top: Spring,
    opacity: Tween,
}

#[derive(Default)]
pub(super) struct Highlight {
    // At rest there is one fill. A distant jump keeps the outgoing fill
    // only until its fade ends, including when another jump interrupts it.
    fills: Vec<Fill>,
    layout: Option<(usize, usize)>,
}

impl Highlight {
    pub fn draw(
        &mut self,
        playing: Option<Row>,
        layout: (usize, usize),
        pitch: f32,
        now: Time,
        clock: &Clock,
        mut paint: impl FnMut(Row, f32, f32),
    ) -> bool {
        let snap = self.layout.replace(layout) != Some(layout) || clock.reduce_motion();
        if snap {
            self.fills.clear();
        }
        let current = self.fills.iter().position(|fill| fill.opacity.target() == 1.0);
        let mut next = playing.and_then(|row| self.fills.iter().position(|fill| fill.row == row));
        if let Some(row) = playing
            && next.is_none()
        {
            let top = row.index as f32 * pitch;
            if let Some(index) = current.filter(|&index| {
                let from = self.fills[index].row;
                from.column == row.column && from.index.abs_diff(row.index) == 1
            }) {
                let fill = &mut self.fills[index];
                follow_track(&mut fill.top, top, pitch, now, clock);
                fill.row = row;
                next = current;
            } else {
                next = Some(self.fills.len());
                self.fills.push(Fill { row, top: Spring::rest(top), opacity: Tween::fixed(f32::from(snap)) });
            }
        }
        let mut animating = false;
        for (index, fill) in self.fills.iter_mut().enumerate() {
            let target = f32::from(next == Some(index));
            if fill.opacity.target() != target {
                fill.opacity = clock.tween_at(now, fill.opacity.value(now), target, Motion::PLAYING_ROW);
            }
            animating |= fill.top.settle(now) || !fill.opacity.done(now);
            let alpha = fill.opacity.value(now);
            if alpha > 0.0 {
                paint(fill.row, fill.top.value(now) - fill.top.target(), alpha);
            }
        }
        self.fills.retain(|fill| fill.opacity.target() > 0.0 || !fill.opacity.done(now));
        animating
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f32 = 28.0;
    const A: Row = Row { column: 0, index: 0 };
    const B: Row = Row { column: 0, index: 1 };
    const C: Row = Row { column: 1, index: 0 };

    fn sample(light: &mut Highlight, track: Option<Row>, t: f64, clock: &Clock) -> Vec<(usize, f32, f32)> {
        let mut rows = vec![];
        light.draw(track, (2, 6), STEP, Time(t), clock, |row, offset, alpha| {
            rows.push((row.column, row.index as f32 * STEP + offset, alpha));
        });
        rows
    }

    #[test]
    fn reversing_an_adjacent_skip_keeps_the_current_position() {
        let clock = Clock::new();
        let mut light = Highlight::default();
        assert_eq!(sample(&mut light, Some(A), 0.0, &clock), [(0, 0.0, 1.0)]);
        sample(&mut light, Some(B), 0.1, &clock);
        let before = sample(&mut light, Some(B), 0.16, &clock);
        assert!(before[0].1 > 0.0 && before[0].1 < STEP);
        let after = sample(&mut light, Some(A), 0.16, &clock);
        assert!((before[0].1 - after[0].1).abs() < 0.001);
        assert_eq!(sample(&mut light, Some(A), 0.55, &clock), [(0, 0.0, 1.0)]);
    }

    #[test]
    fn jumps_between_columns_and_across_disc_headings_only_light_the_endpoints() {
        let clock = Clock::new();
        for dest in [C, Row { column: 0, index: 3 }] {
            let mut light = Highlight::default();
            sample(&mut light, Some(B), 0.0, &clock);
            sample(&mut light, Some(dest), 0.1, &clock);
            let mid = sample(&mut light, Some(dest), 0.19, &clock);
            assert_eq!(mid.len(), 2);
            assert_eq!(mid[0].1, STEP);
            assert_eq!(mid[1].1, dest.index as f32 * STEP);
            assert!(mid.iter().all(|row| (row.2 - 0.5).abs() < 0.001));
            assert_eq!(sample(&mut light, Some(B), 0.19, &clock), mid);
            assert_eq!(sample(&mut light, Some(B), 0.4, &clock), [(0, STEP, 1.0)]);
        }
    }

    #[test]
    fn a_rewrap_or_reduced_motion_never_leaves_a_second_highlight() {
        let mut clock = Clock::new();
        let mut light = Highlight::default();
        sample(&mut light, Some(B), 0.0, &clock);
        sample(&mut light, Some(C), 0.1, &clock);
        let mut rows = vec![];
        assert!(!light.draw(Some(A), (1, 12), STEP, Time(0.13), &clock, |r, y, a| rows.push((r.column, y, a))));
        assert_eq!(rows, [(0, 0.0, 1.0)]);
        sample(&mut light, Some(B), 0.15, &clock);
        sample(&mut light, Some(C), 0.2, &clock);
        clock.set_reduce_motion(true);
        assert_eq!(sample(&mut light, Some(C), 0.21, &clock), [(1, 0.0, 1.0)]);
        assert!(sample(&mut light, None, 0.22, &clock).is_empty());
    }
}
