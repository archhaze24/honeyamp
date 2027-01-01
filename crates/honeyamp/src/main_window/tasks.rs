//! Work in the background as the main window shows it: the chip in the player bar that
//! says what runs, and the card that asks before the caches of the whole library are
//! built.
//!
//! `:cache-build` opens the card at once, saying that the library is being looked at;
//! a second later it says what is missing, how much room it takes, where it goes and
//! about how long it takes. Return (or its button) starts the build, Esc or a click
//! outside cancels. Playback controls remain available. Nothing missing, the card does not stay:
//! a toast says so.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Context, SharedString, Window, div, prelude::*, px};
use honeyamp_core::command::{CacheBuildAction, Command};
use honeyamp_core::keys::{Key, KeyStroke};
use honeyamp_core::player::CacheEstimate;
use honeyamp_core::task::{self, TaskKind, TaskProgress};
use honeyamp_i18n::tr;
use honeyamp_ui::confirm_card::{CardAction, ConfirmCard};
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};
use honeyamp_ui::task_chip::{ChipAction, TaskChip};
use honeyamp_ui::theme::size as sizes;
use honeyamp_ui::toast::ToastText;

use super::MainWindow;
use super::feedback::NOTE_TIME;
use crate::dispatch::{self, Action, Origin};

pub(super) fn progress_counts(done: u64, total: u64) -> String {
    honeyamp_i18n::format("card-progress", &[("done", task::count(done).into()), ("total", task::count(total).into())])
}

fn progress_units(progress: &TaskProgress) -> String {
    let count = progress.total.unwrap_or(progress.done);
    let text = progress.total.map_or_else(|| task::count(progress.done), |total| progress_counts(progress.done, total));
    let id = if progress.kind.is_scan() { "card-file-count" } else { "card-item-count" };
    honeyamp_i18n::format(id, &[("count", count.into()), ("text", text.into())])
}

fn time_left(eta: std::time::Duration) -> String {
    honeyamp_i18n::format("card-left", &[("time", task::rough_duration(eta).into())])
}

/// How far a task is, in a few words: `42% · 12 min left`, `3,412 files`, `starting`;
/// below one percent, the count: `37 of 12,688 · 2 h left`.
pub(crate) fn progress_text(progress: &TaskProgress) -> String {
    if let Some(online) = &progress.network {
        let local =
            progress.total.map(|total| format!("{} {} · ", tr("card-local"), progress_counts(progress.done, total)));
        return format!("{}{}", local.unwrap_or_default(), online_progress(online));
    }
    let left = |eta| format!(" · {}", time_left(eta));
    if let (Some(0), Some(total)) = (progress.percent(), progress.total) {
        let eta = progress.eta.map(left).unwrap_or_default();
        return format!("{}{eta}", progress_counts(progress.done, total));
    }
    match (progress.percent(), progress.eta) {
        (Some(percent), Some(eta)) => format!("{percent}% · {}", time_left(eta)),
        (Some(percent), None) => format!("{percent}%"),
        (None, _) if progress.done > 0 => progress_units(progress),
        (None, _) => tr("card-starting").to_string(),
    }
}

fn online_progress(online: &task::CacheNetworkProgress) -> String {
    if online.stopped {
        return tr("card-online-stopped").into();
    }
    let counts = |label, done, total| format!("{label} {}", progress_counts(done as u64, total as u64));
    [
        (online.pictures_total > 0).then(|| counts(tr("card-pictures"), online.pictures_done, online.pictures_total)),
        (online.lyrics_total > 0).then(|| counts(tr("card-lyrics"), online.lyrics_done, online.lyrics_total)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// The tooltip of a task's chip: the whole story, and how to stop it.
fn tooltip(progress: &TaskProgress) -> String {
    let done = progress_units(progress);
    let left = progress.eta.map(|eta| format!(", {}", time_left(eta))).unwrap_or_default();
    match progress.kind {
        TaskKind::Scan | TaskKind::Rescan => match (progress.total, progress.fraction) {
            (Some(_), _) => honeyamp_i18n::format("card-reading", &[("done", done.into()), ("left", left.into())]),
            (None, Some(_)) => tr("card-saving").into(),
            (None, None) => honeyamp_i18n::format("card-searching", &[("done", done.into())]),
        },
        TaskKind::CacheBuild => {
            let progress = if progress.network.is_some() {
                progress_text(progress)
            } else {
                honeyamp_i18n::format("card-waveforms", &[("done", done.into()), ("left", left.into())])
            };
            honeyamp_i18n::format("card-stop", &[("progress", progress.into())])
        }
    }
}

/// The chip for the work that runs: the cache build before a rescan, which comes and
/// goes in between.
fn chip(tasks: &[TaskProgress]) -> Option<TaskChip> {
    let progress = tasks
        .iter()
        .find(|task| task.kind == TaskKind::CacheBuild)
        .or_else(|| tasks.iter().find(|task| task.kind.is_scan()))?;
    let on_click = progress.kind.stop_command().map(|command| {
        Rc::new(move |_: &mut Window, cx: &mut App| {
            dispatch::post(Action::Command(command.clone()), Origin::Window, cx);
        }) as ChipAction
    });
    let label: SharedString = match (progress.kind, progress.fraction, progress.total) {
        // While it is not known how much there is, it is looking for it.
        (TaskKind::CacheBuild, None, _) => tr("card-preparing-caches").into(),
        (TaskKind::CacheBuild, _, Some(total)) if progress.network.is_some() => {
            honeyamp_i18n::format("card-local-percent", &[("percent", (progress.done * 100 / total.max(1)).into())])
                .into()
        }
        (kind, _, _) => kind.label().into(),
    };
    // Below a percent the count moves, and the time left would not fit beside it: the
    // tooltip has it.
    let detail = if let Some(online) = &progress.network {
        if online.stopped {
            online_progress(online)
        } else {
            let done = online.pictures_done + online.lyrics_done;
            let total = online.pictures_total + online.lyrics_total;
            format!("{} {}", tr("card-online"), progress_counts(done as u64, total as u64))
        }
    } else {
        match (progress.percent(), progress.total) {
            (Some(0), Some(total)) => progress_counts(progress.done, total),
            _ => progress_text(progress),
        }
    };
    Some(TaskChip {
        key: progress.kind as u64,
        label,
        detail: detail.into(),
        fraction: progress.fraction,
        tooltip: tooltip(progress).into(),
        on_click,
    })
}

/// The card that asks before the cache build.
pub(super) struct CacheCard {
    /// Whether it is up (or coming up).
    open: bool,
    choices: Option<super::setup::Choices>,
    /// Empty while the estimate is being calculated.
    estimate: Option<Arc<CacheEstimate>>,
    pub(super) shown: Tween,
    /// The facts fading in once the estimate is in.
    facts: Tween,
}

impl Default for CacheCard {
    fn default() -> Self {
        Self { open: false, choices: None, estimate: None, shown: Tween::fixed(0.0), facts: Tween::fixed(1.0) }
    }
}

impl CacheCard {
    /// Whether the card is up and takes Return and Esc.
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Whether it can be confirmed: something is missing.
    fn ready(&self) -> bool {
        self.choices.is_some() || self.estimate.as_ref().is_some_and(|estimate| !estimate.is_complete())
    }
}

impl MainWindow {
    pub(crate) fn set_scan_progress(&mut self, task: &TaskProgress, cx: &mut Context<Self>) {
        let before = self.scan.take();
        self.scan_finished = task.finished.then(|| Clock::global(cx).now());
        let fraction = if task.finished { Some(1.0) } else { task.fraction };
        let progress = fraction.map(|target| {
            let clock = Clock::global(cx);
            let start = before.as_ref().and_then(|(_, bar)| *bar).map_or(0.0, |bar| bar.value(clock.now()));
            clock.tween(start.min(target), target, Motion { seconds: 0.18, ..Motion::REFLOW })
        });
        let label = if task.finished { tr("card-scanned").to_string() } else { tooltip(task) };
        self.scan = Some((label, progress));
        cx.notify();
    }

    /// Show background work in the player bar, after the usual delay for short scans.
    pub(crate) fn set_tasks(&mut self, tasks: &[TaskProgress], cx: &mut Context<Self>) {
        let scanning = tasks.iter().any(|task| task.kind.is_scan());
        if self.center.read(cx).scanning != scanning {
            self.center.update(cx, |center, cx| {
                center.scanning = scanning;
                cx.notify();
            });
        }
        self.player_task = chip(tasks);
        self.refresh_task(cx);
    }

    pub(crate) fn refresh_task(&mut self, cx: &mut Context<Self>) {
        let chip =
            self.offline_chip(cx).or_else(|| crate::api::background_chip(cx)).or_else(|| self.player_task.clone());
        self.player_bar.update(cx, |bar, cx| bar.set_task(chip, cx));
    }

    /// The same scan can outlive setup and continue in the player bar.
    pub(super) fn scan_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (label, progress) = self.scan.as_ref()?;
        let clock = Clock::global(cx);
        let now = clock.now();
        let opacity =
            self.scan_finished.map_or(1.0, |time| clock.tween_at(time.after(1.5), 1.0, 0.0, Motion::FADE).value(now));
        if opacity <= 0.0 {
            return None;
        }
        let (left, width, animate) = match progress {
            Some(bar) => (0.0, bar.value(now).clamp(0.0, 1.0), !bar.done(now)),
            None if clock.reduce_motion() => (0.0, 1.0, false),
            None => (0.35 * (1.0 - (now.0 as f32 * 3.8).cos()), 0.3, true),
        };
        if animate || self.scan_finished.is_some() {
            honeyamp_ui::debug::animate(window, cx, "library-scan");
        }
        let fill = div()
            .absolute()
            .left(gpui::relative(left))
            .h_full()
            .w(gpui::relative(width))
            .rounded_full()
            .bg(gpui::rgb(0xf8bd55));
        Some(
            div()
                .opacity(opacity)
                .flex()
                .items_center()
                .w_full()
                .gap(px(12.0))
                .text_size(px(12.0))
                .text_color(gpui::rgb(0xbdb9b5))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w(px(45.0))
                        .h(px(3.0))
                        .rounded_full()
                        .bg(gpui::white().opacity(0.12))
                        .child(fill),
                )
                .child(div().min_w_0().truncate().child(label.clone())),
        )
    }

    pub(super) fn offer_upgrade_choices(&mut self, window: &Window, cx: &mut Context<Self>) {
        if window.is_window_active()
            && !self.dialog_open()
            && !self.confirming()
            && self.search.is_none()
            && !self.screen_shown
            && !self.command_open
            && !self.about
            && !self.details.open()
            && let Some(choices) = super::setup::take_offer(cx)
        {
            self.ask_cache_build(cx);
            self.cache_card.choices = Some(choices);
        }
    }

    /// Opens the card that asks before the cache build, saying that the estimate is
    /// being worked out; [`MainWindow::set_cache_estimate`] fills it in.
    pub(crate) fn ask_cache_build(&mut self, cx: &mut Context<Self>) {
        self.prepare_modal(cx);
        self.set_about(false, cx);
        self.history_card = None;
        let card = &mut self.cache_card;
        card.choices = None;
        card.estimate = None;
        card.facts = Tween::fixed(1.0);
        if !card.open {
            card.open = true;
            let clock = Clock::global(cx);
            let now = clock.now();
            card.shown = clock.tween_at(now, card.shown.value(now), 1.0, Motion::CARD_SHOW);
        }
        cx.notify();
    }

    /// Only keep the card open if there is something to build.
    pub(crate) fn set_cache_estimate(&mut self, result: Result<Arc<CacheEstimate>, String>, cx: &mut Context<Self>) {
        if !self.cache_card.open || self.cache_card.choices.is_some() {
            return;
        }
        let estimate = match result {
            Ok(estimate) => estimate,
            Err(error) => {
                self.close_cache_card(cx);
                self.notify_error(error, cx);
                return;
            }
        };
        if estimate.is_complete() {
            let text = if estimate.tracks == 0 {
                tr("card-empty").to_string()
            } else {
                honeyamp_i18n::format("card-complete", &[("totals", estimate.totals().into())])
            };
            self.close_cache_card(cx);
            self.show_toast(ToastText::Note(text.into()), NOTE_TIME, cx);
            return;
        }
        // The line that said it was looking goes, and the facts fade in where it was.
        self.cache_card.estimate = Some(estimate);
        self.cache_card.facts = Clock::global(cx).tween(0.0, 1.0, Motion::FADE);
        cx.notify();
    }

    /// Takes the card away; it fades.
    pub(super) fn close_cache_card(&mut self, cx: &mut Context<Self>) {
        self.answer_cache_card(false, cx);
    }

    fn answer_cache_card(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let card = &mut self.cache_card;
        if !card.open {
            return;
        }
        card.open = false;
        if let Some(choices) = card.choices {
            super::setup::answer_offer(choices, enabled, cx);
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        card.shown = clock.tween_at(now, card.shown.value(now), 0.0, Motion::CARD_HIDE);
        cx.notify();
    }

    /// Starts the build from the card, and takes the card away.
    fn confirm_cache_build(&mut self, cx: &mut Context<Self>) {
        if !self.cache_card.open || !self.cache_card.ready() {
            return;
        }
        if self.cache_card.choices.is_some() {
            self.answer_cache_card(true, cx);
            return;
        }
        self.close_cache_card(cx);
        dispatch::post(Action::Command(Command::CacheBuild(CacheBuildAction::Start)), Origin::Window, cx);
    }

    fn toggle_choice(&mut self, key: char, cx: &mut Context<Self>) -> bool {
        if !self.cache_card.open {
            return false;
        }
        let Some(choices) = self.cache_card.choices.as_mut() else { return false };
        let option = match key {
            'a' => &mut choices.caches,
            'u' if super::setup::plugin_network(cx).allowed() => &mut choices.updates,
            _ => return false,
        };
        let Some(on) = option else { return false };
        *on ^= true;
        cx.notify();
        true
    }

    fn choice_rows(&self, choices: super::setup::Choices, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        use honeyamp_ui::controls::{Kbd, button_surface, palette};
        let palette = palette(window, cx);
        let online = super::setup::plugin_network(cx).allowed();
        let mut rows = div().flex().flex_col().gap(px(5.0));
        for (key, choice, title, info, enabled) in [
            (
                'a',
                choices.caches,
                "settings-build-caches-automatically",
                "settings-build-caches-automatically-info",
                true,
            ),
            ('u', choices.updates, "settings-check-for-updates", "settings-check-for-updates-info", online),
        ] {
            let Some(on) = choice else { continue };
            let on = on && enabled;
            let tick = div()
                .size(px(17.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .border_1()
                .border_color(if on { palette.accent } else { palette.white(0.42) })
                .bg(if on { palette.accent } else { palette.white(0.06) })
                .text_color(palette.black(0.9))
                .when(on, |tick| tick.child("✓"));
            let row = if enabled {
                button_surface(title, palette.white(0.035), palette.white(0.09), window, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.toggle_choice(key, cx);
                    },
                ))
            } else {
                div().id(title).opacity(0.65)
            };
            let label = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(div().text_color(palette.text).font_weight(gpui::FontWeight::MEDIUM).child(tr(title)))
                .child(
                    div().text_size(px(12.0)).line_height(px(16.0)).text_color(palette.text_2).child(tr(if enabled {
                        info
                    } else {
                        "plugins-source-offline"
                    })),
                );
            rows = rows.child(
                row.w_full()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .child(tick)
                    .child(label)
                    .when(enabled, |row| row.child(Kbd::new(key.to_string()))),
            );
        }
        rows
    }

    /// Takes the keys the card answers to while it is up: Return starts the build, Esc
    /// leaves it. Returns whether the key was taken; the window handles playback shortcuts.
    pub(super) fn cache_card_key(&mut self, stroke: KeyStroke, pressed: &str, cx: &mut Context<Self>) -> bool {
        if !self.cache_card.open {
            return false;
        }
        if let Key::Char(key) = stroke.key
            && stroke == KeyStroke::plain(stroke.key)
            && self.toggle_choice(key, cx)
        {
            cx.default_global::<crate::keyseq::ShortcutPress>().capture(pressed);
            return true;
        }
        if stroke == KeyStroke::plain(Key::Enter) {
            // Before the estimate is in, Return waits with the card rather than act.
            self.confirm_cache_build(cx);
            return true;
        }
        if stroke == KeyStroke::plain(Key::Escape) {
            self.close_cache_card(cx);
            return true;
        }
        false
    }

    /// The card while it is up or fading, where the toast floats.
    pub(super) fn cache_card_element(
        &mut self,
        now: Time,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let card = &self.cache_card;
        let shown = card.shown.value(now);
        if !card.shown.done(now) {
            honeyamp_ui::debug::animate(window, cx, "cache build card");
        }
        if !card.open && shown <= 0.0 {
            return None;
        }
        let entity = cx.entity().downgrade();
        let confirm: CardAction = {
            let entity = entity.clone();
            Rc::new(move |_, cx| {
                entity.update(cx, |this, cx| this.confirm_cache_build(cx)).ok();
            })
        };
        let cancel: CardAction = Rc::new(move |_, cx| {
            entity.update(cx, |this, cx| this.close_cache_card(cx)).ok();
        });
        if !card.facts.done(now) {
            honeyamp_ui::debug::animate(window, cx, "cache build card");
        }
        let (title, start) =
            if card.choices.is_some() { ("update-choices", "settings-apply") } else { ("card-build", "card-start") };
        let mut element = ConfirmCard::new(tr(title), tr(start))
            .ready(card.ready())
            .shown(shown)
            .facts_shown(card.facts.value(now))
            .on_confirm(confirm)
            .on_cancel(cancel);
        if let Some(choices) = card.choices {
            element = element.body(self.choice_rows(choices, window, cx));
        } else {
            for line in card_lines(card.estimate.as_deref()) {
                element = element.line(line);
            }
            let online = card.estimate.as_ref().is_some_and(|e| e.pictures_missing > 0 || e.lyrics_missing > 0);
            if card.estimate.as_ref().is_some_and(|estimate| estimate.waiting_for_power) {
                element = element.note(tr("cache-waiting-for-power"));
            }
            element = element.note(if online { tr("card-online-note") } else { tr("card-stop-note") });
        }
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(sizes::PLAYER_BAR + sizes::GAP * 2.0 + 6.0))
                .px(px(16.0))
                .flex()
                .justify_center()
                .child(element),
        )
    }
}

/// What the card says for an estimate (`None` while it is worked out).
fn card_lines(estimate: Option<&CacheEstimate>) -> [SharedString; 4] {
    match estimate {
        None => [tr("card-estimate").into(), "".into(), "".into(), "".into()],
        Some(estimate) if estimate.tracks_missing + estimate.covers_missing == 0 => {
            [tr("card-cached").into(), estimate.network_summary().unwrap_or_default().into(), "".into(), "".into()]
        }
        Some(estimate) => [
            honeyamp_i18n::format("card-missing-cache", &[("items", estimate.missing().into())]).into(),
            honeyamp_i18n::format(
                "card-local-files",
                &[
                    ("size", task::size(estimate.bytes).into()),
                    ("path", honeyamp_core::paths::display(&estimate.dir).into()),
                ],
            )
            .into(),
            honeyamp_i18n::format("card-local-build", &[("time", task::rough_duration(estimate.time).into())]).into(),
            estimate.network_summary().unwrap_or_default().into(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn progress_reads_in_a_few_words() {
        let mut progress = TaskProgress::started(TaskKind::CacheBuild);
        assert_eq!(progress_text(&progress), "starting");
        progress.done = 3_412;
        assert_eq!(progress_text(&progress), "3,412 items");
        progress.total = Some(1_000_000);
        progress.fraction = Some(0.003);
        assert_eq!(progress_text(&progress), "3,412 of 1,000,000", "below a percent, the count moves");
        progress.fraction = Some(0.425);
        assert_eq!(progress_text(&progress), "42%");
        progress.eta = Some(Duration::from_secs(30));
        assert_eq!(progress_text(&progress), "42% · under a minute left");
        progress.done = 4;
        progress.total = Some(8);
        progress.network = Some(task::CacheNetworkProgress {
            pictures_done: 1,
            pictures_total: 3,
            lyrics_done: 2,
            lyrics_total: 9,
            stopped: false,
        });
        assert_eq!(progress_text(&progress), "Local 4 of 8 · Pictures 1 of 3 · Lyrics 2 of 9");
    }

    #[test]
    fn the_first_scan_has_its_own_label() {
        let mut scan = TaskProgress { done: 10, ..TaskProgress::started(TaskKind::Scan) };
        let first = chip(&[scan.clone()]).expect("a chip");
        assert_eq!(first.label.as_ref(), "Scanning");
        assert!(first.on_click.is_none());
        assert_eq!(first.tooltip.as_ref(), "Searching for music: 10 files found");
        scan.total = Some(20);
        assert_eq!(tooltip(&scan), "Reading track information: 10 of 20 files checked");
        scan.total = None;
        scan.fraction = Some(1.0);
        assert_eq!(tooltip(&scan), "Saving the library");
    }

    #[test]
    fn the_cache_build_wins_the_chip_and_can_be_stopped() {
        let rescan = TaskProgress { done: 10, ..TaskProgress::started(TaskKind::Rescan) };
        let build = TaskProgress { fraction: Some(0.5), ..TaskProgress::started(TaskKind::CacheBuild) };
        let shown = chip(&[rescan.clone(), build]).expect("a chip");
        assert_eq!(shown.label.as_ref(), "Building caches");
        assert!(shown.on_click.is_some());
        let alone = chip(&[rescan]).expect("a chip");
        assert_eq!(alone.label.as_ref(), "Rescanning");
        assert!(alone.on_click.is_none(), "a rescan cannot be stopped");
        assert!(chip(&[]).is_none());
    }

    #[test]
    fn the_card_says_what_it_will_cost() {
        let estimate = CacheEstimate {
            waiting_for_power: false,
            tracks: 11_234,
            tracks_missing: 9_120,
            covers: 1_020,
            covers_missing: 40,
            bytes: 120_000_000,
            time: Duration::from_secs(25 * 60),
            pictures_missing: 3,
            lyrics_missing: 120,
            dir: "/var/cache/honeyamp".into(),
        };
        let lines = card_lines(Some(&estimate));
        assert_eq!(lines[0].as_ref(), "Missing: 9,120 waveforms and 40 covers.");
        assert_eq!(lines[1].as_ref(), "Local files · about 120 MB in /var/cache/honeyamp");
        assert_eq!(lines[2].as_ref(), "Local build · 25 min");
        assert_eq!(lines[3].as_ref(), "Online lookups · pictures for 3 artists, lyrics for 120 tracks · 4 min");
        assert_eq!(card_lines(None).len(), 4, "as many lines while it is worked out");
    }
}
