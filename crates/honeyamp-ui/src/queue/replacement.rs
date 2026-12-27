//! A replacement keeps the last visible list in place while it fades.
//! The live queue accepts keyboard input as soon as the player changes it.
use super::*;
use crate::motion::Easing;
use std::mem;

// The sign chooses the list and the magnitude gives its opacity. There is
// never a frame with two sets of titles painted over one another.
const HALF: f32 = 0.095;

fn replace(phase: Tween, returning: bool, clock: &Clock, now: Time) -> Tween {
    let shown = phase.value(now);
    if shown < 0.0 && !returning && !clock.reduce_motion() {
        // A second replacement arrived before the new titles appeared.
        return phase;
    }
    let motion = Motion { seconds: HALF * (1.0 + shown), easing: Easing::Linear, moves: true };
    clock.tween_at(now, -shown, 1.0, motion)
}

pub(super) fn same_order(left: &[QueueAlbum], right: &[QueueAlbum]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| {
            a.id == b.id && a.whole == b.whole && a.tracks.iter().map(|t| t.id).eq(b.tracks.iter().map(|t| t.id))
        })
}

fn disjoint(left: &[QueueAlbum], right: &[QueueAlbum]) -> bool {
    if left.is_empty() || right.is_empty() {
        return true;
    }
    let count = |albums: &[QueueAlbum]| albums.iter().map(|album| album.tracks.len()).sum::<usize>();
    let (short, long) = if count(left) <= count(right) { (left, right) } else { (right, left) };
    let ids: HashSet<_> = short.iter().flat_map(|a| &a.tracks).map(|t| t.id).collect();
    !long.iter().flat_map(|a| &a.tracks).any(|t| ids.contains(&t.id))
}

impl QueueView {
    pub(super) fn replaced_by(&self, next: &[QueueAlbum]) -> bool {
        if next.iter().any(|a| self.positions.contains_key(&a.id)) {
            return false;
        }
        // Removing the first track can rename every block. A surviving
        // occurrence still belongs to the existing list, even after regrouping.
        disjoint(&self.albums, next)
    }

    /// Drop any previous queue when the window stops drawing frames.
    pub fn finish_replacement(&mut self) {
        self.outgoing = None;
        self.replacement = Tween::fixed(1.0);
    }

    // A passive list owns no timers, cover provider, marker overlay or previous transition.
    fn take_list(&mut self, now: Time) -> Self {
        Self {
            albums: mem::take(&mut self.albums),
            positions: mem::take(&mut self.positions),
            geometry: mem::take(&mut self.geometry),
            playlist_covers: mem::take(&mut self.playlist_covers),
            playlist_headers: mem::take(&mut self.playlist_headers),
            portraits: mem::take(&mut self.portraits),
            stations: mem::take(&mut self.stations),
            station_view: self.station_view.take(),
            likes: mem::take(&mut self.likes),
            playing: self.playing,
            remaining: self.remaining.clone(),
            playing_accent: self.playing_accent,
            marker_color: self.marker_color.take(),
            scroll: Spring::rest(self.scroll.value(now)),
            viewport: self.viewport,
            highlight: self.highlight,
            crossfade: self.crossfade,
            keyboard_focus: self.keyboard_focus,
            cursor: self.cursor,
            closed: mem::take(&mut self.closed),
            unfolded: mem::take(&mut self.unfolded),
            cursor_ring: self.cursor_ring.take(),
            visual: mem::take(&mut self.visual),
            reflow: self.reflow.take(),
            ..Self::empty(self.focus.clone())
        }
    }

    /// True if undo returned to the rows that are still on screen.
    pub(super) fn begin_replacement(
        &mut self,
        next: &[QueueAlbum],
        playing: Option<(u64, usize)>,
        visible: bool,
        clock: &Clock,
    ) -> bool {
        let now = clock.now();
        let phase = self.replacement.value(now);
        let mut resume = None;
        if !visible || self.viewport == 0.0 || clock.reduce_motion() {
            self.finish_replacement();
        } else {
            if phase > 0.0 {
                self.outgoing = Some(Box::new(self.take_list(now)));
            } else if phase < 0.0 {
                resume = self.outgoing.take_if(|old| {
                    old.playing == playing && old.keyboard_focus == self.keyboard_focus && same_order(&old.albums, next)
                });
            }
            self.replacement = replace(self.replacement, resume.is_some(), clock, now);
        }
        self.visual = visual::Visual::default();
        self.reflow = None;
        self.crossfade = false;
        self.hovered = None;
        self.hover_timer = None;
        if let Some(old) = resume {
            // Revealing the playing track here would jump away from a manual scroll.
            self.scroll = old.scroll;
            self.cursor = old.cursor;
            self.cursor_ring = old.cursor_ring;
            self.closed = old.closed;
            self.unfolded = old.unfolded;
            true
        } else {
            self.cursor = None;
            self.cursor_ring = None;
            self.scroll.snap(0.0);
            false
        }
    }

    pub(super) fn replacement_frame(&mut self, clock: &Clock, now: Time) -> f32 {
        if clock.reduce_motion() {
            self.finish_replacement();
        }
        let phase = self.replacement.value(now);
        if phase >= 0.0 {
            self.outgoing = None;
        }
        if phase < 1.0
            && let Some(marker) = &self.marker
        {
            marker.set(None);
        }
        phase
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_replacement_can_fade_away_a_list() {
        use crate::queue::tests::album;

        let old = [album(&[1, 2]), album(&[3, 4])];
        assert!(same_order(&old, &old));
        assert!(!same_order(&old, &[album(&[1, 4]), album(&[3, 2])]));
        assert!(!disjoint(&old, &[album(&[5, 2])]));
        assert!(!disjoint(&[album(&[4])], &old));
        assert!(disjoint(&old, &[album(&[5, 6])]));
        assert!(disjoint(&old, &[]));
        assert!(disjoint(&[], &old));
    }

    #[test]
    fn undo_while_the_old_list_is_visible_reverses_the_fade() {
        let clock = Clock::new();
        let start = Time(0.);
        let first = replace(Tween::fixed(1.), false, &clock, start);
        for delay in [0., HALF * 0.25, HALF * 0.96] {
            let at = start.after(delay);
            let back = replace(first, true, &clock, at);
            assert!((back.value(at) + first.value(at)).abs() < 0.0001);
            assert!(back.value(at.after(0.01)) >= back.value(at));
            assert!(back.done(at.after(delay + 0.001)));
        }
    }

    #[test]
    fn fast_replacements_keep_the_visible_list_and_its_opacity() {
        let clock = Clock::new();
        let phase = replace(Tween::fixed(1.0), false, &clock, Time(0.0));
        let before = Time(0.0).after(HALF * 0.45);
        assert!(phase.value(before) < 0.0);
        assert_eq!(replace(phase, false, &clock, before), phase);
        let after = Time(0.0).after(HALF * 1.35);
        let next = replace(phase, false, &clock, after);
        assert!((next.value(after) + phase.value(after)).abs() < 0.0001);
        assert!(next.value(after.after(HALF * 0.4)) > 0.0);
        assert!(next.done(after.after(HALF * 1.36)));
    }

    #[test]
    fn reduced_motion_always_shows_the_new_list() {
        let mut clock = Clock::new();
        let phase = replace(Tween::fixed(1.0), false, &clock, Time(0.0));
        clock.set_reduce_motion(true);
        for at in [0.0, HALF * 0.4, HALF * 1.55] {
            let at = Time(0.0).after(at);
            let next = replace(phase, false, &clock, at);
            assert_eq!(next.value(at), 1.0);
            assert!(next.done(at));
        }
    }
}
