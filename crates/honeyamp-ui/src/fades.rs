//! Changes of what a place shows, without double images.
//!
//! Two pictures of the same kind on top of each other, both half there, read as a
//! glitch: two covers bleeding into each other, two titles overlapping.
//!
//! - [`Layers`]: a new picture (a cover) fades in over the old one, which stays fully
//!   opaque under it until the new one is fully there, and is then dropped. The same
//!   picture again changes nothing.
//! - [`Swap`]: a new text replaces the old one in two steps: the old one fades out,
//!   then the new one fades in. The two are never on screen together. The same text
//!   again changes nothing.
//! - [`ChangingLabel`]: live readings update immediately without dimming.
//!
//! Each is plain state that a view keeps and samples once per frame.

use std::sync::Arc;

mod label;
pub use label::ChangingLabel;
pub(crate) use label::LiveLabel;

use gpui::{Div, ObjectFit, Pixels, RenderImage, Rgba, div, img, linear_color_stop, linear_gradient, prelude::*, px};

use crate::{
    icon::{Icon, icon},
    motion::{Clock, Easing, Motion, Time, Tween},
    tint::{Rgb, placeholder},
};

/// Keep labels legible while a card crosses text in the window behind it.
/// Apply `surface` to the whole card and `content` to its children.
#[derive(Clone, Copy, Debug)]
pub struct CardFade {
    /// Opacity of the frame, background and shadow.
    pub surface: f32,
    /// Relative opacity of the contents inside the frame.
    pub content: f32,
}

impl CardFade {
    /// GPUI multiplies nested opacities. The surface covers the background
    /// early, but the labels still follow the original animation exactly.
    pub fn new(shown: f32) -> Self {
        let shown = shown.clamp(0.0, 1.0);
        let left = 1.0 - shown;
        // Factor 1 - (1 - shown)^3 so the ratio also works at zero.
        let gain = 1.0 + left + left * left;
        Self { surface: (shown * gain).min(1.0), content: gain.recip() }
    }
}

/// One half of a [`Swap`]: the old text fading out, or the new one fading in.
pub const SWAP_HALF: Motion = Motion { seconds: 0.16, easing: Easing::InOutCubic, moves: false };

/// A piece of a view that comes and goes with a room of its own: the status chip of
/// the player bar, the player bar's spectrum in the saver mode.
///
/// Going, it fades out and only then closes its room; coming, it opens its room and
/// only then fades in. So the neighbours never jump aside, and what fades is never
/// drawn over something that is moving into its place. With reduced motion the room
/// opens and closes at once ([`Motion::SIDEBAR`] moves things) and only the fade
/// remains.
///
/// Plain state that a view keeps and samples once per frame.
#[derive(Clone, Copy, Debug)]
pub struct Reveal {
    /// The room it takes, 0 to 1.
    room: Tween,
    /// Its opacity, 0 to 1.
    shown: Tween,
}

impl Reveal {
    /// A piece that is there (or not) from the start, with no transition.
    pub fn new(shown: bool) -> Self {
        let value = if shown { 1.0 } else { 0.0 };
        Self { room: Tween::fixed(value), shown: Tween::fixed(value) }
    }

    /// Whether the piece is wanted: it is there, or on its way.
    pub fn wanted(&self) -> bool {
        self.shown.target() > 0.0
    }

    /// Brings the piece or sends it away, from wherever it is. Asking for what is
    /// already wanted changes nothing, so a view may say it on every frame.
    pub fn set(&mut self, shown: bool, clock: &Clock) {
        let now = clock.now();
        if shown {
            if self.shown.target() < 1.0 {
                let room = clock.tween_at(now, self.room.value(now), 1.0, Motion::SIDEBAR);
                let fade_from = room.end().max_with(now);
                // A piece still partly visible comes back from where it is.
                let start = if self.shown.value(now) > 0.0 { now } else { fade_from };
                self.shown = clock.tween_at(start, self.shown.value(now), 1.0, Motion::FADE);
                self.room = room;
            }
        } else if self.shown.target() > 0.0 {
            self.shown = clock.tween_at(now, self.shown.value(now), 0.0, Motion::FADE);
            let close_from = self.shown.end();
            self.room = clock.tween_at(close_from, self.room.value(now), 0.0, Motion::SIDEBAR);
        }
    }

    /// The share of its room that the piece takes at `now`, from 0 to 1.
    pub fn room(&self, now: Time) -> f32 {
        self.room.value(now)
    }

    /// The piece's opacity at `now`, from 0 to 1.
    pub fn opacity(&self, now: Time) -> f32 {
        self.shown.value(now)
    }

    /// Whether the piece is gone at `now` and stays so: no room, nothing to draw.
    pub fn is_closed(&self, now: Time) -> bool {
        self.room.value(now) <= 0.0 && self.room.target() <= 0.0
    }

    /// Whether the piece is coming or going at `now`, its room or its fade.
    pub fn is_animating(&self, now: Time) -> bool {
        !self.room.done(now) || !self.shown.done(now)
    }

    /// Whether the fade alone is running at `now`, for a piece that takes no room.
    pub fn is_fading(&self, now: Time) -> bool {
        !self.shown.done(now)
    }
}

/// How long a missing cover waits before its placeholder starts to show: the cover
/// usually arrives within it, and then there is one fade from the old cover to the new
/// one instead of two (old cover, placeholder, new cover).
pub const COVER_GRACE: f32 = 0.25;

/// The pictures of a place: the newest on top, fading in over the ones it replaces.
#[derive(Clone, Debug)]
pub struct Layers<T> {
    layers: Vec<Layer<T>>,
}

#[derive(Clone, Debug)]
struct Layer<T> {
    value: T,
    opacity: Tween,
}

impl<T> Default for Layers<T> {
    fn default() -> Self {
        Self { layers: Vec::new() }
    }
}

impl<T> Layers<T> {
    /// A place that shows nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// The picture shown last (or about to show).
    pub fn top(&self) -> Option<&T> {
        self.layers.last().map(|layer| &layer.value)
    }

    /// The top picture, to bring it up to date in place (a sharper image of the same
    /// cover, say) without a transition.
    pub fn top_mut(&mut self) -> Option<&mut T> {
        self.layers.last_mut().map(|layer| &mut layer.value)
    }

    /// Shows `value`, starting at `start` (now, or later for a delay).
    ///
    /// When `same` says it is the picture on top, the top takes it in place, with no
    /// transition. A top that has not begun to show yet is replaced. Otherwise the new
    /// picture fades in over the others (from nothing, if nothing showed).
    pub fn show(&mut self, value: T, same: impl Fn(&T, &T) -> bool, start: Time, motion: Motion, clock: &Clock) {
        // A minimized window can receive new covers for hours without drawing.
        // Prune at the current time, not the possibly delayed start of the fade.
        self.prune(clock.now());
        if let Some(top) = self.layers.last_mut()
            && same(&top.value, &value)
            && top.opacity.target() > 0.0
        {
            top.value = value;
            return;
        }
        self.discard_pending(start);
        self.layers.push(Layer { value, opacity: clock.tween_at(start, 0.0, 1.0, motion) });
    }

    /// Withdraw a delayed replacement before its first visible frame.
    pub(crate) fn discard_pending(&mut self, now: Time) {
        if let Some(top) = self.layers.last()
            && top.opacity.target() > 0.0
            && top.opacity.value(now) <= 0.0
        {
            self.layers.pop();
        }
    }

    /// Shows `value` at once, without a transition, in place of everything.
    pub fn snap(&mut self, value: T) {
        self.layers = vec![Layer { value, opacity: Tween::fixed(1.0) }];
    }

    /// Settle the most recent request, including a clear or a delayed cover.
    pub(crate) fn finish(&mut self) {
        let top = self.layers.pop().filter(|layer| layer.opacity.target() > 0.0);
        self.layers.clear();
        if let Some(top) = top {
            self.snap(top.value);
        }
    }

    /// How much of the place is covered at `now`, from 0 to 1: the most opaque
    /// picture's opacity. A view that draws something around the pictures (a shadow)
    /// draws it at this opacity, and each picture at its own opacity divided by it, so
    /// that the shadow does not darken while one picture fades in over another.
    pub fn presence(&self, now: Time) -> f32 {
        self.layers.iter().map(|layer| layer.opacity.value(now)).fold(0.0, f32::max)
    }

    /// Fades everything out, from where it is.
    pub fn clear(&mut self, now: Time, motion: Motion, clock: &Clock) {
        for layer in &mut self.layers {
            if layer.opacity.target() > 0.0 {
                layer.opacity = clock.tween_at(now, layer.opacity.value(now), 0.0, motion);
            }
        }
    }

    /// Whether a fade is running at `now`.
    pub fn is_animating(&self, now: Time) -> bool {
        self.layers.iter().any(|layer| !layer.opacity.done(now))
    }

    fn prune(&mut self, now: Time) {
        self.layers.retain(|layer| !(layer.opacity.done(now) && layer.opacity.target() <= 0.0));
        if let Some(top_opaque) =
            self.layers.iter().rposition(|layer| layer.opacity.done(now) && layer.opacity.target() >= 1.0)
        {
            self.layers.drain(..top_opaque);
        }
    }

    /// The pictures to draw at `now`, bottom first, each with its opacity. Pictures
    /// fully covered or faded out are forgotten first.
    pub fn frame(&mut self, now: Time) -> Vec<(&T, f32)> {
        self.prune(now);
        self.layers
            .iter()
            .map(|layer| (&layer.value, layer.opacity.value(now)))
            .filter(|(_, opacity)| *opacity > 0.0)
            .collect()
    }
}

/// A text that changes in two steps: the old one fades out, then the new one fades
/// in.
///
/// Each text has a key of its own that stays with it while it fades out: a view
/// names the element state of the text with it (a scrolling title's place in its
/// cycle), so the text fading out goes on as it was instead of starting over.
#[derive(Clone, Debug)]
pub struct Swap<T> {
    current: T,
    key: usize,
    shown: Tween,
    /// The text before, fading out, with its key.
    previous: Option<(T, usize, Tween)>,
}

/// A text of a [`Swap`] as one frame shows it.
#[derive(Debug, PartialEq)]
pub struct Swapped<'a, T> {
    /// The text.
    pub value: &'a T,
    /// Its opacity.
    pub opacity: f32,
    /// Its key, the same for as long as it is on screen.
    pub key: usize,
    /// Whether it is the current text (the one that stays), not the one fading out.
    pub current: bool,
}

impl<T> Swap<T> {
    /// A text shown at once.
    pub fn new(value: T) -> Self {
        Self { current: value, key: 0, shown: Tween::fixed(1.0), previous: None }
    }

    /// Show the current value now, keeping its element key.
    pub(crate) fn finish(&mut self) {
        self.previous = None;
        self.shown = Tween::fixed(1.0);
    }

    /// The text shown, or about to show.
    pub fn current(&self) -> &T {
        &self.current
    }

    /// Changes the text. The same text again (by `same`) is taken in place without a
    /// transition. A text that has not begun to show yet is replaced without one; a
    /// text that shows fades out from where it is, then the new one fades in.
    pub fn set(&mut self, value: T, same: impl Fn(&T, &T) -> bool, clock: &Clock) {
        if same(&self.current, &value) {
            self.current = value;
            return;
        }
        let now = clock.now();
        let shown = self.shown.value(now);
        let key = self.key.wrapping_add(1);
        let start = if shown > 0.0 {
            // A text half faded in fades out in half the time.
            let out = Motion { seconds: SWAP_HALF.seconds * shown, ..SWAP_HALF };
            let fade = clock.tween_at(now, shown, 0.0, out);
            let old = std::mem::replace(&mut self.current, value);
            self.previous = Some((old, self.key, fade));
            now.after(out.seconds)
        } else {
            // Not visible yet: whatever fades out still does, and this one waits for it.
            self.current = value;
            self.previous.as_ref().map_or(now, |(_, _, fade)| fade.end().max_with(now))
        };
        self.key = key;
        self.shown = clock.tween_at(start, 0.0, 1.0, SWAP_HALF);
    }

    /// Whether a change is running at `now`.
    pub fn is_animating(&self, now: Time) -> bool {
        !self.shown.done(now) || self.previous.as_ref().is_some_and(|(_, _, fade)| !fade.done(now))
    }

    /// The texts to draw at `now`: the one fading out, if any, then the current one.
    /// At most one of them is partly visible; texts that are not visible at all are
    /// left out.
    pub fn frame(&mut self, now: Time) -> Vec<Swapped<'_, T>> {
        if self.previous.as_ref().is_some_and(|(_, _, fade)| fade.done(now)) {
            self.previous = None;
        }
        let previous = self.previous.as_ref().map(|(value, key, fade)| Swapped {
            value,
            opacity: fade.value(now),
            key: *key,
            current: false,
        });
        let current = Swapped { value: &self.current, opacity: self.shown.value(now), key: self.key, current: true };
        previous.into_iter().chain([current]).filter(|text| text.opacity > 0.0).collect()
    }
}

/// What a cover's place shows: the image, or the colour of a cover still missing.
#[derive(Clone, Debug)]
pub struct CoverPicture {
    /// The image.
    pub image: Option<Arc<RenderImage>>,
    /// The cover's colour, shown while the image is missing.
    pub color: Rgb,
}

impl CoverPicture {
    /// The picture of a cover.
    pub fn new(image: Option<Arc<RenderImage>>, color: Rgb) -> Self {
        Self { image, color }
    }

    /// Whether two pictures look the same: the same image, or both missing with the
    /// same colour. The same cover of another track of the album is the same picture.
    pub fn same(&self, other: &Self) -> bool {
        match (&self.image, &other.image) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a.id == b.id,
            (None, None) => self.color == other.color,
            _ => false,
        }
    }
}

/// A visible row keeps its own transition. A recycled row starts with the
/// picture already available, without replaying the fade on every scroll.
#[derive(Default)]
struct Thumbnail(Layers<Option<CoverPicture>>);

impl Thumbnail {
    fn update(&mut self, next: Option<CoverPicture>, clock: &Clock) {
        let Some(previous) = self.0.top() else {
            self.0.snap(next);
            return;
        };
        let same = |a: &Option<CoverPicture>, b: &Option<CoverPicture>| match (a, b) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        };
        if same(previous, &next) {
            return;
        }
        // While a replacement loads, keep the old artwork for a short grace
        // period. A known missing cover has its own mark and needs no delay.
        let now = clock.now();
        let start = if next.is_none() { now.after(COVER_GRACE) } else { now };
        self.0.show(next, same, start, Motion::COVER, clock);
    }
}

pub(crate) fn thumbnail(
    id: impl Into<gpui::ElementId>,
    picture: Option<CoverPicture>,
    fill: Rgb,
    side: f32,
    corner: Pixels,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Div {
    let state = window.use_keyed_state(id, cx, |_, _| Thumbnail::default());
    state.update(cx, |state, cx| {
        let clock = Clock::global(cx);
        state.update(picture, clock);
        let now = clock.now();
        let layers = &mut state.0;
        if layers.is_animating(now) {
            crate::debug::animate(window, cx, "thumbnail");
        }
        layers.prune(now);
        let mut tile = div().relative().size(px(side)).flex_none().rounded(corner).bg(placeholder(fill));
        for layer in &layers.layers {
            let opacity = layer.opacity.value(now);
            if opacity <= 0.0 {
                continue;
            }
            if let Some(picture) = &layer.value {
                tile = tile.child(cover_layer(picture, side, corner, opacity));
            } else {
                tile = tile.child(div().absolute().inset_0().rounded(corner).bg(placeholder(fill)).opacity(opacity));
            }
        }
        tile
    })
}

/// The same quiet three bars as the tray panel, scaled to the cover.
pub(crate) fn cover_mark(side: f32) -> impl IntoElement {
    icon(Icon::Playing, (side * 0.34).min(118.0), Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.24 })
}

/// Use only when the album has no artwork. Loading thumbnails keep their
/// plain fill until the image is ready.
pub(crate) fn missing_art(layer: Div, side: f32, color: Rgb) -> Div {
    let base = placeholder(color);
    let stop = |offset, scale| {
        linear_color_stop(Rgba { r: base.r * scale, g: base.g * scale, b: base.b * scale, a: 1.0 }, offset)
    };
    layer
        .bg(linear_gradient(150.0, stop(0.0, 1.16), stop(1.0, 0.78)))
        .flex()
        .items_center()
        .justify_center()
        .child(cover_mark(side))
}

/// One picture of a cover's place, `side` wide, at `opacity`: the image, or a fill of
/// its colour while it is missing. It fills its parent, which should be `relative`.
pub fn cover_layer(picture: &CoverPicture, side: f32, corner: Pixels, opacity: f32) -> Div {
    let layer = div().absolute().inset_0().rounded(corner).opacity(opacity);
    match &picture.image {
        Some(image) => layer.child(img(image.clone()).size(px(side)).rounded(corner).object_fit(ObjectFit::Cover)),
        None => missing_art(layer, side, picture.color),
    }
}

/// Shows a cover's picture in `layers`: a new image fades in over the old one at once;
/// a missing one waits [`COVER_GRACE`] for its image before its colour shows. The same
/// picture again changes nothing.
pub fn show_cover(layers: &mut Layers<CoverPicture>, picture: CoverPicture, clock: &Clock) {
    let now = clock.now();
    let start = if picture.image.is_none() && layers.top().is_some() { now.after(COVER_GRACE) } else { now };
    layers.show(picture, CoverPicture::same, start, Motion::TRACK_CHANGE, clock);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fading_a_card_preserves_label_opacity_and_covers_the_text_behind_it() {
        let mut previous = 0.0;
        for i in 0..=120 {
            let shown = i as f32 / 120.0;
            let fade = CardFade::new(shown);
            assert!((previous..=1.0).contains(&fade.surface));
            assert!((fade.surface * fade.content - shown).abs() < 0.00001);
            previous = fade.surface;
        }
        assert_eq!(CardFade::new(0.0).surface, 0.0);
        assert_eq!(CardFade::new(0.5).surface, 0.875);
        assert_eq!(CardFade::new(1.0).content, 1.0);
    }

    #[test]
    fn cards_never_reveal_half_the_background_in_a_single_frame() {
        let clock = Clock::new();
        let start = Time(0.0);
        for (from, to, motion) in [(0., 1., Motion::CARD_SHOW), (1., 0., Motion::CARD_HIDE)] {
            let fade = clock.tween_at(start, from, to, motion);
            for ms in 0..=180 {
                let t = start.after(ms as f32 / 1000.);
                let frame = |now| CardFade::new(fade.value(now)).surface;
                for hz in [30., 60., 120.] {
                    assert!((frame(t.after(1. / hz)) - frame(t)).abs() < 15. / hz);
                }
            }
        }
    }

    fn same(a: &u32, b: &u32) -> bool {
        a == b
    }

    #[test]
    fn a_new_picture_fades_in_over_the_old_one_which_stays_opaque() {
        let clock = Clock::new();
        let mut layers = Layers::new();
        let start = Time(1.0);
        layers.snap(1);
        assert_eq!(layers.frame(start), vec![(&1, 1.0)]);
        layers.show(2, same, start, Motion::TRACK_CHANGE, &clock);
        let middle = layers.frame(start.after(Motion::TRACK_CHANGE.seconds / 2.0));
        assert_eq!(middle.len(), 2);
        assert_eq!(middle[0], (&1, 1.0), "the old picture is fully there under the new one");
        assert!(middle[1].1 > 0.0 && middle[1].1 < 1.0);
        let end = start.after(Motion::TRACK_CHANGE.seconds + 0.01);
        assert_eq!(layers.frame(end), vec![(&2, 1.0)], "then it is gone");
    }

    #[test]
    fn the_same_picture_again_changes_nothing() {
        let clock = Clock::new();
        let mut layers = Layers::new();
        layers.show(1, same, Time(1.0), Motion::TRACK_CHANGE, &clock);
        layers.show(1, same, Time(2.0), Motion::TRACK_CHANGE, &clock);
        assert!(!layers.is_animating(Time(2.0)));
        assert_eq!(layers.frame(Time(2.0)), vec![(&1, 1.0)]);
    }

    #[test]
    fn a_picture_that_has_not_begun_to_show_is_replaced() {
        let clock = Clock::new();
        let mut layers = Layers::new();
        layers.show(1, same, Time(1.0), Motion::TRACK_CHANGE, &clock);
        // A missing cover waits; its image comes before it shows.
        layers.show(2, same, Time(5.0), Motion::TRACK_CHANGE, &clock);
        layers.show(3, same, Time(4.9), Motion::TRACK_CHANGE, &clock);
        let frame = layers.frame(Time(4.9).after(0.1));
        assert_eq!(frame.iter().map(|(value, _)| **value).collect::<Vec<_>>(), vec![1, 3], "2 never showed");
    }

    #[test]
    fn replacing_finished_pictures_without_drawing_keeps_only_the_last_transition() {
        let clock = Clock::new();
        let mut layers = Layers::new();
        for picture in 0..100 {
            layers.show(picture, same, Time(-1.0), Motion::TRACK_CHANGE, &clock);
            assert!(layers.layers.len() <= 2);
        }
        assert_eq!(layers.frame(clock.now()), vec![(&99, 1.0)]);
    }

    #[test]
    fn cleared_pictures_fade_out() {
        let clock = Clock::new();
        let mut layers = Layers::new();
        layers.show(1, same, Time(1.0), Motion::TRACK_CHANGE, &clock);
        layers.clear(Time(2.0), Motion::TRACK_CHANGE, &clock);
        let middle = layers.frame(Time(2.1));
        assert!(middle[0].1 < 1.0 && middle[0].1 > 0.0);
        assert!(layers.frame(Time(3.0)).is_empty());
        assert!(layers.top().is_none());
    }

    #[test]
    fn restored_track_is_visible_at_once_and_the_next_change_still_fades() {
        let clock = Clock::new();
        let now = clock.now();
        let mut title = Swap::new("idle");
        let mut covers = Layers::new();
        covers.snap(1);
        covers.show(2, same, now.after(COVER_GRACE), Motion::TRACK_CHANGE, &clock);
        title.set("playing", |a, b| a == b, &clock);
        title.finish();
        covers.finish();
        assert_eq!(covers.frame(now), vec![(&2, 1.0)]);
        let frame = title.frame(now);
        assert_eq!(frame.len(), 1);
        assert_eq!((*frame[0].value, frame[0].current, frame[0].opacity), ("playing", true, 1.0));
        assert!(!title.is_animating(now));
        assert!(!covers.is_animating(now));

        title.set("next", |a, b| a == b, &clock);
        covers.show(3, same, now, Motion::TRACK_CHANGE, &clock);
        assert!(title.is_animating(now));
        assert!(covers.is_animating(now));
        covers.clear(now, Motion::TRACK_CHANGE, &clock);
        covers.finish();
        assert!(covers.frame(now).is_empty());
    }

    #[test]
    fn a_swap_never_shows_both_texts_partly() {
        let clock = Clock::new();
        let mut swap = Swap::new("old");
        swap.set("old", |a, b| a == b, &clock);
        assert!(!swap.is_animating(clock.now()), "the same text changes nothing");
        let old_key = swap.frame(clock.now())[0].key;
        swap.set("new", |a, b| a == b, &clock);
        let start = clock.now();
        let total = 2.0 * SWAP_HALF.seconds;
        for step in 0..=40 {
            let now = start.after(total * step as f32 / 40.0);
            let shown = swap.frame(now);
            assert_eq!(shown.len(), 1, "one text at a time at {step}");
            let text = &shown[0];
            assert_eq!(text.key == old_key, !text.current, "the old text keeps its key");
        }
        let end = swap.frame(start.after(total + 0.05));
        assert_eq!(end.len(), 1);
        assert_eq!((end[0].value, end[0].opacity, end[0].current), (&"new", 1.0, true));
    }

    #[test]
    fn a_text_not_shown_yet_is_replaced_quietly() {
        let clock = Clock::new();
        let mut swap = Swap::new(1);
        swap.set(2, same, &clock);
        // Still fading out the first: the second has not shown, the third takes its turn.
        swap.set(3, same, &clock);
        let shown = swap.frame(clock.now());
        assert_eq!(shown.iter().map(|text| *text.value).collect::<Vec<_>>(), vec![1]);
        assert_eq!(*swap.current(), 3);
    }

    #[test]
    fn a_piece_that_goes_fades_out_and_then_closes_its_room() {
        let clock = Clock::new();
        let mut reveal = Reveal::new(true);
        assert!(!reveal.is_animating(clock.now()));
        reveal.set(false, &clock);
        let start = clock.now();
        assert!(!reveal.wanted());
        // While it fades its room stays, so that nothing beside it moves yet.
        let fading = start.after(Motion::FADE.seconds / 2.0);
        assert_eq!(reveal.room(fading), 1.0);
        assert!(reveal.opacity(fading) > 0.0 && reveal.opacity(fading) < 1.0);
        // Then the room closes, with nothing left to draw in it.
        let closing = start.after(Motion::FADE.seconds + Motion::SIDEBAR.seconds / 2.0);
        assert_eq!(reveal.opacity(closing), 0.0);
        assert!(reveal.room(closing) > 0.0 && reveal.room(closing) < 1.0);
        assert!(!reveal.is_closed(closing));
        let end = start.after(Motion::FADE.seconds + Motion::SIDEBAR.seconds + 0.01);
        assert!(reveal.is_closed(end) && !reveal.is_animating(end));
    }

    #[test]
    fn a_piece_that_comes_opens_its_room_and_then_fades_in() {
        let clock = Clock::new();
        let mut reveal = Reveal::new(false);
        assert!(reveal.is_closed(clock.now()));
        reveal.set(true, &clock);
        let start = clock.now();
        assert!(reveal.wanted());
        let opening = start.after(Motion::SIDEBAR.seconds / 2.0);
        assert!(reveal.room(opening) > 0.0 && reveal.room(opening) < 1.0);
        assert_eq!(reveal.opacity(opening), 0.0, "nothing shows in a room that is still opening");
        let end = start.after(Motion::SIDEBAR.seconds + Motion::FADE.seconds + 0.01);
        assert_eq!((reveal.room(end), reveal.opacity(end)), (1.0, 1.0));
        assert!(!reveal.is_animating(end));
    }

    #[test]
    fn asking_for_what_is_wanted_changes_nothing_and_a_change_of_mind_comes_back() {
        let clock = Clock::new();
        let mut reveal = Reveal::new(true);
        reveal.set(true, &clock);
        assert!(!reveal.is_animating(clock.now()), "said again on every frame");
        reveal.set(false, &clock);
        reveal.set(false, &clock);
        reveal.set(true, &clock);
        let start = clock.now();
        assert!(reveal.wanted());
        let end = start.after(Motion::SIDEBAR.seconds + Motion::FADE.seconds + 0.01);
        assert_eq!((reveal.room(end), reveal.opacity(end)), (1.0, 1.0));
        assert!(!reveal.is_animating(end));
    }

    #[test]
    fn with_reduced_motion_the_room_changes_at_once_and_the_fade_remains() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let mut reveal = Reveal::new(true);
        reveal.set(false, &clock);
        let start = clock.now();
        let fading = start.after(Motion::FADE.seconds / 2.0);
        assert!(reveal.opacity(fading) > 0.0 && reveal.opacity(fading) < 1.0, "the fade stays");
        assert_eq!(reveal.room(fading), 1.0);
        let end = start.after(Motion::FADE.seconds + 0.001);
        assert!(reveal.is_closed(end), "the room closes in one step once it has faded");
    }

    #[test]
    fn visible_thumbnails_replace_art_without_restarting_or_flashing_a_loading_fill() {
        let clock = Clock::new();
        let image = || {
            let pixels = crate::images::render_image(1, 1, vec![0; 4]).unwrap();
            Some(CoverPicture::new(Some(pixels), Rgb::new(0, 0, 0)))
        };
        let mut tile = Thumbnail::default();
        tile.update(image(), &clock);
        assert!(!tile.0.is_animating(clock.now()));
        tile.update(None, &clock);
        assert_eq!(tile.0.layers.len(), 2);
        let replacement = image();
        tile.update(replacement.clone(), &clock);
        tile.update(replacement, &clock);
        assert_eq!(tile.0.layers.len(), 2);
        assert!(tile.0.layers.iter().all(|layer| layer.value.is_some()));
        let end = clock.now().after(Motion::COVER.seconds);
        assert_eq!(tile.0.frame(end).len(), 1);
    }

    #[test]
    fn a_thumbnail_that_arrives_after_its_row_fades_in() {
        let clock = Clock::new();
        let mut tile = Thumbnail::default();
        tile.update(None, &clock);
        tile.update(None, &clock);
        assert_eq!(tile.0.layers.len(), 1);
        tile.update(Some(CoverPicture::new(None, Rgb::new(1, 2, 3))), &clock);
        assert_eq!(tile.0.layers.len(), 2);
        assert!(tile.0.layers.last().unwrap().opacity.target() > 0.0);
    }

    #[test]
    fn covers_compare_by_image_or_colour() {
        let image = crate::images::render_image(2, 2, vec![0; 16]).expect("an image");
        let red = Rgb::new(200, 0, 0);
        let a = CoverPicture::new(Some(image.clone()), red);
        let b = CoverPicture::new(Some(image), Rgb::new(0, 0, 200));
        assert!(a.same(&b), "the same image, whatever colour was measured");
        assert!(CoverPicture::new(None, red).same(&CoverPicture::new(None, red)));
        assert!(!a.same(&CoverPicture::new(None, red)));
    }
}
