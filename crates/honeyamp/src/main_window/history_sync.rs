//! Confirm the exact library folder that will receive listening history.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{Context, Div, FontWeight, ScrollHandle, Window, div, point, prelude::*, px};
use honeyamp_core::keys::{Key, KeyStroke};
use honeyamp_core::player::HistorySync;
use honeyamp_ui::confirm_card::{CardAction, ConfirmCard};
use honeyamp_ui::controls::{Button, palette};
use honeyamp_ui::motion::{Clock, Motion, Spring, Time, Tween};
use honeyamp_ui::theme::size as sizes;

use super::MainWindow;
use crate::player;

pub(super) struct HistoryCard {
    roots: Vec<PathBuf>,
    selected: usize,
    labels: [honeyamp_ui::fades::ChangingLabel; 4],
    status: HistorySync,
    scroll: ScrollHandle,
    glide: Option<Spring>,
    facts_height: Option<Spring>,
    pub(super) shown: Tween,
}

const LINE: f32 = honeyamp_ui::theme::text::SMALL.line + 2.0;

/// Reserve the disclosure, folder chooser and both buttons before sizing the path.
fn card_layout(height: f32, choosing: bool) -> (f32, f32) {
    let bottom = (sizes::PLAYER_BAR + sizes::GAP * 2.0 + 6.0).min((height - 308.0).max(8.0));
    // Four lines of disclosure plus the title, controls, padding and a top margin.
    let room = height - bottom - 140.0 - 4.0 * LINE - if choosing { 36.0 } else { 0.0 };
    (bottom, (room / LINE).floor().max(2.0) * LINE)
}

impl HistoryCard {
    fn root(&self) -> &std::path::Path {
        self.status.root.as_deref().unwrap_or_else(|| &self.roots[self.selected])
    }

    fn choosing(&self) -> bool {
        self.status.root.is_none() && self.roots.len() > 1
    }

    fn step(&mut self, forward: bool) {
        if self.choosing() {
            let count = self.roots.len();
            self.selected = (self.selected + if forward { 1 } else { count - 1 }) % count;
            self.glide = None;
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
    }
}

impl MainWindow {
    pub(crate) fn ask_history_sync(&mut self, roots: Vec<PathBuf>, status: HistorySync, cx: &mut Context<Self>) {
        if status.root.is_none() && roots.is_empty() {
            return;
        }
        self.prepare_modal(cx);
        self.cache_card = Default::default();
        self.set_about(false, cx);
        self.history_card = Some(HistoryCard {
            roots,
            selected: 0,
            labels: Default::default(),
            status,
            scroll: ScrollHandle::new(),
            glide: None,
            facts_height: None,
            shown: Clock::global(cx).tween(0.0, 1.0, Motion::POPUP_SHOW),
        });
        cx.notify();
    }

    pub(super) fn history_card_open(&self) -> bool {
        self.history_card.as_ref().is_some_and(|card| card.shown.target() > 0.0)
    }

    pub(super) fn update_history_card(&mut self, status: &HistorySync, cx: &mut Context<Self>) {
        let Some(card) = self.history_card.as_mut() else { return };
        if &card.status == status || card.shown.target() == 0.0 {
            return;
        }
        // A command from another window or a folder removal can invalidate the action.
        if card.status.root != status.root {
            self.finish_history_card(false, cx);
        } else {
            card.status.clone_from(status);
            cx.notify();
        }
    }

    pub(super) fn finish_history_card(&mut self, confirm: bool, cx: &mut Context<Self>) {
        let Some(card) = self.history_card.as_mut().filter(|card| card.shown.target() > 0.0) else { return };
        let clock = Clock::global(cx);
        let now = clock.now();
        card.shown = clock.tween_at(now, card.shown.value(now), 0.0, Motion::POPUP_HIDE);
        if confirm {
            let root = card.status.root.is_none().then(|| card.root().to_owned());
            player::with(cx, |player, _| player.set_history_sync(root));
        }
        cx.notify();
    }

    pub(super) fn history_card_key(&mut self, stroke: KeyStroke, cx: &mut Context<Self>) -> bool {
        let Some(card) = self.history_card.as_mut().filter(|card| card.shown.target() > 0.0) else { return false };
        if stroke != KeyStroke::plain(stroke.key) {
            return false;
        }
        match stroke.key {
            Key::Enter => self.finish_history_card(true, cx),
            Key::Escape => self.finish_history_card(false, cx),
            Key::Up | Key::Down if card.scroll.max_offset().y > px(0.0) => {
                let dy = if stroke.key == Key::Up { -2.0 * LINE } else { 2.0 * LINE };
                let at = -f32::from(card.scroll.offset().y);
                let glide = card.glide.get_or_insert_with(|| Spring::rest(at));
                let goal = (glide.target() + dy).clamp(0.0, f32::from(card.scroll.max_offset().y));
                Clock::global(cx).spring_to(glide, goal, Spring::SCROLL);
                cx.notify();
            }
            Key::Left | Key::Right | Key::Up | Key::Down if card.choosing() => {
                card.step(matches!(stroke.key, Key::Right | Key::Down));
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    pub(super) fn history_card_element(
        &mut self,
        now: Time,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let owner = cx.entity().downgrade();
        let card = self.history_card.as_mut()?;
        if !card.shown.done(now) {
            honeyamp_ui::debug::animate(window, cx, "history sync card");
        } else if card.shown.target() == 0.0 {
            self.history_card = None;
            return None;
        }
        let colors = palette(window, cx);
        let (title, action, detail, note) = match &card.status.root {
            Some(_) => (
                format!("Listening history sync · {}", card.status.status),
                "Pause sync",
                if card.status.problem.is_some() {
                    "Honeyamp will retry automatically."
                } else {
                    "Check your folder sync tool for delivery to other devices."
                },
                "Pause on this device and keep your history and the shared files.",
            ),
            None => (
                "Sync listening history through this folder?".into(),
                "Enable sync",
                "Share future plays from your entire library. Import all plays already shared here and any added later.",
                "Anyone with access can read and add plays. Sync this folder between trusted devices.",
            ),
        };
        let path = honeyamp_core::paths::display(&card.root().join(".honeyamp").join("history"));
        let clock = Clock::global(cx);
        card.labels[0].set(path.into(), clock);
        card.labels[1].set(format!("Folder {} of {}", card.selected + 1, card.roots.len()).into(), clock);
        card.labels[2].set(detail.into(), clock);
        card.labels[3].set(card.status.problem.clone().unwrap_or_default().into(), clock);
        if card.labels.iter().any(|label| label.is_animating(now)) {
            honeyamp_ui::debug::animate(window, cx, "history folder");
        }
        let height = f32::from(window.viewport_size().height);
        let (bottom, limit) = card_layout(height, card.choosing());
        if let Some(glide) = &mut card.glide {
            let moving = glide.settle(now);
            card.scroll.set_offset(point(px(0.0), px(-glide.value(now))));
            if moving {
                honeyamp_ui::debug::animate(window, cx, "history folder scroll");
            } else {
                card.glide = None;
            }
        }
        // Measure the natural height of the one scrolling child. Retarget
        // from the visible height when switching folders in quick succession.
        let mut view = None;
        if let Some(bounds) = card.scroll.bounds_for_item(0) {
            let content = f32::from(bounds.size.height);
            let wanted = content.clamp(LINE, limit);
            let size = card.facts_height.get_or_insert_with(|| Spring::rest(wanted));
            if size.target() != wanted {
                clock.spring_to_at(now, size, wanted, Spring::SCROLL);
            }
            if size.settle(now) {
                honeyamp_ui::debug::animate(window, cx, "history folder height");
            }
            if !clock.reduce_motion() {
                view = Some(size.value(now).clamp(LINE, limit));
            }
        }
        let visible = f32::from(card.scroll.bounds().size.height);
        let total = visible + f32::from(card.scroll.max_offset().y);
        let thumb = honeyamp_ui::scrollbar::thumb(visible, total, -f32::from(card.scroll.offset().y));
        let facts = div()
            .id("history-sync-facts")
            .max_h(px(limit))
            .when_some(view, |facts, height| facts.h(px(height)))
            .overflow_y_scroll()
            .track_scroll(&card.scroll)
            .on_scroll(move |_, _, cx| {
                owner
                    .update(cx, |this, _| {
                        if let Some(card) = this.history_card.as_mut() {
                            card.glide = None;
                        }
                    })
                    .ok();
            })
            .child(
                div()
                    .pr(px(10.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.accent_soft)
                            .child(card.labels[0].element(now)),
                    )
                    .when(card.status.problem.is_some(), |facts| {
                        facts.child(div().pt(px(6.0)).text_color(colors.text).child(card.labels[3].element(now)))
                    }),
            );
        let mut body = div()
            .child(
                div()
                    .relative()
                    .child(facts)
                    .when_some(thumb, |area, thumb| area.child(honeyamp_ui::scrollbar::bar(thumb, colors.white(0.24)))),
            )
            .child(div().pt(px(6.0)).text_color(colors.text_2).child(card.labels[2].element(now)))
            .child(div().pt(px(4.0)).text_color(colors.text_3).child(note));
        if card.choosing() {
            let step = |forward| {
                cx.listener(move |this, _, _, cx| {
                    if let Some(card) = this.history_card.as_mut().filter(|c| c.shown.target() > 0.0) {
                        card.step(forward);
                        cx.notify();
                    }
                })
            };
            body = body.child(
                div()
                    .pt(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(Button::new("history-previous", "←").on_click(step(false)))
                    .child(card.labels[1].element(now))
                    .child(Button::new("history-next", "→").on_click(step(true))),
            );
        }
        let finish = |confirm| -> CardAction {
            let entity = cx.entity().downgrade();
            Rc::new(move |_, cx| {
                entity.update(cx, |this, cx| this.finish_history_card(confirm, cx)).ok();
            })
        };
        let element = ConfirmCard::new(title, action)
            .body(body)
            .shown(card.shown.value(now))
            .on_confirm(finish(true))
            .on_cancel(finish(false));
        Some(div().absolute().left_0().right_0().bottom(px(bottom)).px(px(16.0)).flex().justify_center().child(element))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_window_keeps_the_disclosure_outside_the_scroll_area() {
        let (bottom, limit) = card_layout(420.0, true);
        assert!(bottom > sizes::PLAYER_BAR + sizes::GAP);
        assert_eq!(limit, 3.0 * LINE);
        assert_eq!(card_layout(420.0, false).1, limit + 2.0 * LINE);
        assert!(card_layout(780.0, true).1 > limit);
    }

    #[test]
    fn folder_selection_wraps_and_an_enabled_folder_stays_fixed() {
        let mut card = HistoryCard {
            roots: vec!["First/Music".into(), "Second/Music".into(), "Third/Music".into()],
            selected: 0,
            labels: Default::default(),
            status: HistorySync::default(),
            scroll: ScrollHandle::new(),
            glide: None,
            facts_height: None,
            shown: Tween::fixed(1.0),
        };
        card.step(false);
        assert_eq!(card.root(), card.roots[2]);
        card.step(true);
        assert_eq!(card.root(), card.roots[0]);
        card.step(true);
        assert_eq!(card.root(), card.roots[1]);
        card.status.root = Some("Offline/Music".into());
        assert!(!card.choosing());
        card.step(true);
        assert_eq!(card.root(), std::path::Path::new("Offline/Music"));
    }
}
