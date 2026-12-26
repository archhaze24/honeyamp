//! Fit whole credits before shortening a name. The words between two names
//! travel with them, so a line never ends in a loose comma or "feat.".

use std::ops::Range;

use gpui::{AnyElement, App, Div, MouseButton, SharedString, Window, div, prelude::*, px};

use super::{LinkRow, MetaPart, TrackLink, link_strip};
use crate::{
    context_menu::{ContextMenu, MenuItem},
    controls::HoverTint,
    format::label,
    motion::{Clock, Easing, Motion, Time, Tween},
    sized::sized,
};

const GAP: f32 = 7.0;
const PAD: f32 = 4.0;

#[derive(Clone, Debug, PartialEq)]
struct Fit {
    parts: Range<usize>,
    skip: usize,
    hidden: usize,
}

/// Keep the longest prefix that fits. When the keyboard moves off the end,
/// make the selected name the first visible one. A name that is too long
/// even on its own still gets the normal marquee.
fn fit(parts: &[MetaPart], widths: &[f32], available: f32, chip: f32, cursor: Option<usize>) -> Fit {
    let count = parts.iter().filter(|part| part.link.is_some()).count();
    if widths.iter().sum::<f32>() <= available || count < 2 {
        return Fit { parts: 0..parts.len(), skip: 0, hidden: 0 };
    }
    let names = || parts.iter().enumerate().filter(|(_, part)| part.link.is_some()).map(|(i, _)| i);
    let prefix = |skip: usize| {
        let start = if skip == 0 { 0 } else { names().nth(skip).unwrap_or(0) };
        let mut end = start;
        let mut shown = 0;
        let mut left = available - chip;
        for i in names().skip(skip) {
            left -= widths[end..=i].iter().sum::<f32>();
            if shown > 0 && left < 0.0 {
                break;
            }
            shown += 1;
            end = i + 1;
        }
        Fit { parts: start..end, skip, hidden: count - shown }
    };
    let initial = prefix(0);
    match cursor {
        Some(i) if i < count && i >= count - initial.hidden => prefix(i),
        _ => initial,
    }
}

// Keep a single transition when the keyboard crosses a fold. The playing
// track already fades when it changes, and a resize only changes the fit.
struct Pages {
    current: Fit,
    previous: Option<Fit>,
    reveal: Tween,
}

impl Pages {
    fn new(current: Fit) -> Self {
        Self { current, previous: None, reveal: Tween::fixed(1.0) }
    }

    fn show(&mut self, next: &Fit, now: Time, clock: &Clock) -> f32 {
        if self.current.skip != next.skip && !clock.reduce_motion() {
            let at = self.reveal.value(now);
            let back = self.previous.as_ref() == Some(next);
            let start = if back { 1.0 - at } else { at.min(1.0 - at) };
            if back || at >= 0.5 {
                self.previous = Some(self.current.clone());
            }
            self.reveal = clock.tween_at(
                now,
                start,
                1.0,
                Motion { seconds: 0.16 * (1.0 - start), easing: Easing::Linear, moves: false },
            );
            self.current = next.clone();
        } else if &self.current != next || clock.reduce_motion() {
            *self = Self::new(next.clone());
        }
        if self.reveal.done(now) {
            self.previous = None;
        }
        self.reveal.value(now)
    }
}

// Finish fading the outgoing names before drawing the next ones. The focus
// highlight can move the whole time, even while the label changes under it.
fn page_opacity(progress: f32) -> f32 {
    Easing::OutCubic.apply((progress * 2.0 - 1.0).max(0.0))
}

impl LinkRow {
    pub(super) fn credits(&self, parts: &[MetaPart], first: usize, artists: usize) -> Div {
        let links = self.clone();
        let parts = parts.to_vec();
        let full = label(parts.iter().map(|p| p.text.as_ref()).collect::<String>().into());
        // The invisible label supplies the intrinsic size and baseline even
        // inside a centred line. Decide which links fit after flex layout.
        div().relative().min_w_0().child(div().opacity(0.0).child(full)).child(
            sized(move |bounds, window, cx| {
                let style = window.text_style();
                let size = style.font_size.to_pixels(window.rem_size());
                let measure = |text: SharedString| {
                    let run = style.to_run(text.len());
                    f32::from(window.text_system().shape_line(text, size, &[run], None).width)
                };
                let widths: Vec<_> = parts.iter().map(|p| measure(label(p.text.clone()))).collect();
                let names = &parts[..artists];
                let count = names.iter().filter(|part| part.link.is_some()).count();
                let chip = measure(format!("+{}", count - 1).into()).ceil() + GAP + PAD * 2.0;
                let cursor = links.on_link.as_ref().and(links.focus.index).and_then(|i| i.checked_sub(first));
                let width = f32::from(bounds.size.width);
                // Fold before laying out the album. It can use every pixel
                // left over after the last complete artist and the count.
                let available = (width - widths[artists..].iter().sum::<f32>()).max(width * 0.55);
                let layout = fit(names, &widths[..artists], available + 0.5, chip, cursor);
                let mut row = div().relative().size_full();
                let mut progress = 1.0;
                if artists == parts.len() && links.on_link.is_some() {
                    let state =
                        window.use_keyed_state(links.id, cx, |_, _| (names.to_vec(), Pages::new(layout.clone())));
                    state.update(cx, |(text, pages), cx| {
                        if text.as_slice() != names {
                            names.clone_into(text);
                            *pages = Pages::new(layout.clone());
                        }
                        let clock = Clock::global(cx);
                        progress = pages.show(&layout, clock.now(), clock);
                    });
                    if let Some(old) = &state.read(cx).1.previous {
                        crate::debug::animate(window, cx, "artist links");
                        if progress < 0.5 {
                            let previous = LinkRow { on_link: None, ..links.clone() };
                            let strip = previous.strip(names, first, old);
                            row = row
                                .child(div().absolute().inset_0().opacity(page_opacity(1.0 - progress)).child(strip));
                        }
                    }
                }
                let mut strip = links.strip(names, first, &layout);
                if artists < parts.len() {
                    let group = div().flex_none().max_w(px(available)).child(strip);
                    strip = link_strip().child(group);
                    for (i, part) in parts.iter().enumerate().skip(artists) {
                        strip = strip.child(links.part(i, part, first + count, part.link.is_none(), false));
                    }
                }
                row.child(strip.opacity(page_opacity(progress)))
                    .when(progress < 0.5, |row| row.child(div().absolute().inset_0().occlude()))
                    .into_any_element()
            })
            .absolute()
            .inset_0(),
        )
    }

    fn strip(&self, names: &[MetaPart], first: usize, layout: &Fit) -> Div {
        let mut strip = link_strip();
        let mut link = first + layout.skip;
        for i in layout.parts.clone() {
            let part = &names[i];
            strip = strip.child(self.part(i, part, link, part.link.is_none(), false));
            link += usize::from(part.link.is_some());
        }
        if layout.hidden > 0 {
            strip = strip.child(self.more(names.to_vec(), layout.hidden));
        }
        strip
    }

    fn more(&self, parts: Vec<MetaPart>, hidden: usize) -> AnyElement {
        let fill = self.palette.white(0.1);
        let button = div()
            .id((self.id, parts.len()))
            .flex_none()
            .ml(px(GAP))
            .px(px(PAD))
            .rounded(px(5.0))
            .child(format!("+{hidden}"));
        let Some(handler) = self.on_link.clone() else {
            return button.bg(fill).into_any_element();
        };
        let button = button
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                let items = parts
                    .iter()
                    .filter_map(|part| {
                        let target = part.link?;
                        let follow = handler.clone();
                        Some(MenuItem::new(label(part.text.clone()), None, move |window, cx| {
                            follow(TrackLink::Follow(target), window, cx);
                        }))
                    })
                    .collect();
                let title = label(parts.iter().map(|p| p.text.as_ref()).collect::<String>().into());
                let menu = ContextMenu::new(window.mouse_position(), items)
                    .with_title(title, honeyamp_i18n::tr("app-artists"));
                handler(TrackLink::Artists(Box::new(menu)), window, cx);
            });
        HoverTint::new(button, fill, self.palette.white(0.2)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artists() -> Vec<MetaPart> {
        vec![
            MetaPart::link("Juniper", 5),
            MetaPart::text(" feat. "),
            MetaPart::link("Bluebell", 3),
            MetaPart::text(", "),
            MetaPart::link("橙", 9),
            MetaPart::text(" & "),
            MetaPart::link("Orchestra", 2),
        ]
    }

    const WIDTHS: [f32; 7] = [41.0, 29.0, 45.0, 6.0, 14.0, 16.0, 68.0];

    #[test]
    fn credits_never_end_at_a_joiner_or_cut_each_name_to_make_room() {
        let parts = artists();
        let layout = |width| fit(&parts, &WIDTHS, width, 30.0, None);
        assert_eq!(layout(219.0), Fit { parts: 0..7, skip: 0, hidden: 0 });
        assert_eq!(layout(165.0), Fit { parts: 0..5, skip: 0, hidden: 1 });
        assert_eq!(layout(164.9), Fit { parts: 0..3, skip: 0, hidden: 2 });
        assert_eq!(layout(144.9), Fit { parts: 0..1, skip: 0, hidden: 3 });
        assert_eq!(layout(60.0), Fit { parts: 0..1, skip: 0, hidden: 3 });
    }

    #[test]
    fn any_artist_can_be_selected_even_if_a_previous_name_fills_the_row() {
        let parts = artists();
        for width in 55..225 {
            for cursor in 0..4 {
                let layout = fit(&parts, &WIDTHS, width as f32, 30.0, Some(cursor));
                let visible = &parts[layout.parts];
                let links: Vec<_> = visible.iter().filter_map(|p| p.link).collect();
                assert_eq!(links.len() + layout.hidden, 4);
                assert_eq!(Some(links[cursor - layout.skip]), parts[cursor * 2].link);
                assert!(visible.first().unwrap().link.is_some() && visible.last().unwrap().link.is_some());
            }
        }
        // A cursor on the next row must leave the primary artist visible.
        assert_eq!(fit(&parts, &WIDTHS, 96.0, 30.0, Some(4)).skip, 0);
    }

    #[test]
    fn names_on_different_pages_never_overlap() {
        for ms in 0..=160 {
            let at = ms as f32 / 160.0;
            assert_eq!(page_opacity(at) * page_opacity(1.0 - at), 0.0);
        }
    }

    #[test]
    fn changing_direction_keeps_both_groups_at_their_current_brightness() {
        let mut clock = Clock::new();
        let a = fit(&artists(), &WIDTHS, 110.0, 30.0, None);
        let b = fit(&artists(), &WIDTHS, 110.0, 30.0, Some(2));
        let mut pages = Pages::new(a.clone());
        let start = Time(0.0);
        assert_eq!(pages.show(&b, start, &clock), 0.0);
        let at = start.after(0.055);
        let before = pages.show(&b, at, &clock);
        assert!(before > 0.0 && before < 0.5);
        let back = pages.show(&a, at, &clock);
        assert!((back + before - 1.0).abs() < 0.001);
        assert_eq!(pages.previous.as_ref(), Some(&b));
        assert_eq!(pages.show(&a, at.after(0.06), &clock), 1.0);
        assert!(pages.previous.is_none());
        clock.set_reduce_motion(true);
        assert_eq!(pages.show(&b, at.after(0.2), &clock), 1.0);
        assert!(pages.previous.is_none());
    }
}
