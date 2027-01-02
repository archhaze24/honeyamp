//! Use the same slot as library scans and cache builds. Cancellation belongs to
//! a specific transfer, even if the player is still fading out the previous one.
use super::{App, Arc, AtomicBool, Change, Context, Duration, MainWindow, Window, tr};
use crate::{api::offline::Progress, main_window::tasks::progress_counts};
use honeyamp_ui::task_chip::{ChipAction, TaskChip};
use std::{
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) struct Chip {
    key: u64,
    job: Arc<AtomicBool>,
    title: Option<String>,
    counts: Option<Progress>,
    finished: bool,
}

impl Chip {
    pub(super) fn new(job: &Arc<AtomicBool>, title: Option<String>) -> Self {
        // The previous job can still be showing its completion when the next
        // one starts. Give each phase its own progress range.
        static NEXT: AtomicU64 = AtomicU64::new(u64::MAX);
        Self { key: NEXT.fetch_sub(3, Ordering::Relaxed), job: job.clone(), title, counts: None, finished: false }
    }

    fn progress_key(&self) -> u64 {
        self.key
            - match self.counts {
                Some(Progress::Lyrics { .. }) => 2,
                Some(Progress::Covers { .. }) => 1,
                _ => 0,
            }
    }

    fn title(&self) -> &str {
        self.title.as_deref().unwrap_or_else(|| tr("offline-tab"))
    }

    fn detail(&self) -> (String, Option<f32>) {
        if self.finished {
            return (self.title().into(), Some(1.));
        }
        let Some(counts) = self.counts else { return (self.title().into(), None) };
        let (ready, total) = match counts {
            Progress::Tracks { ready, total } => (ready, total),
            Progress::Covers { done, total } | Progress::Lyrics { done, total } => (done, total),
        };
        let fraction = ready.min(total) as f32 / total.max(1) as f32;
        (progress_counts(ready as u64, total as u64), Some(fraction))
    }
}

#[test]
fn progress_keeps_the_title_until_the_totals_arrive_and_after_completion() {
    let mut chip = Chip::new(&Arc::new(AtomicBool::new(false)), Some("Blue".into()));
    assert_eq!(chip.detail(), ("Blue".into(), None));
    let download = chip.progress_key();
    chip.counts = Some(Progress::Tracks { ready: 3, total: 4 });
    assert_eq!(chip.progress_key(), download);
    assert_eq!(chip.detail(), (progress_counts(3, 4), Some(0.75)));
    chip.counts = Some(Progress::Covers { done: 1, total: 2 });
    assert_eq!(chip.detail(), (progress_counts(1, 2), Some(0.5)));
    let covers = chip.progress_key();
    assert_ne!(covers, download);
    chip.counts = Some(Progress::Lyrics { done: 2, total: 5 });
    assert_eq!(chip.detail(), (progress_counts(2, 5), Some(0.4)));
    let lyrics = chip.progress_key();
    assert_ne!(lyrics, covers);
    assert_ne!(lyrics, download);
    chip.finished = true;
    assert_eq!(chip.progress_key(), lyrics);
    assert_eq!(chip.detail(), ("Blue".into(), Some(1.0)));
    let next = Chip::new(&Arc::new(AtomicBool::new(false)), None);
    assert_ne!(next.progress_key(), lyrics);
    assert_ne!(next.progress_key(), covers);
    assert_ne!(next.progress_key(), download);
}

impl MainWindow {
    pub(in crate::main_window) fn offline_chip(&self, cx: &mut Context<Self>) -> Option<TaskChip> {
        let offline = &self.source.offline;
        let progress = offline.progress.as_ref()?;
        let (detail, fraction) = progress.detail();
        let label = tr(if progress.finished {
            if progress.title.is_some() { "offline-saved" } else { "offline-updated" }
        } else {
            match progress.counts {
                Some(Progress::Covers { .. }) => "offline-covers",
                Some(Progress::Lyrics { .. }) => "offline-lyrics",
                _ => "offline-working",
            }
        });
        let mut tooltip = format!("{label} · {}", progress.title());
        if progress.counts.is_some() && !progress.finished {
            tooltip.push_str(&format!(" · {detail}"));
        }
        let on_click = (!progress.finished).then(|| {
            tooltip.push_str(&format!(" · {}", tr("plugins-task-stop")));
            let owner = cx.weak_entity();
            let job = progress.job.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = owner.update(cx, |this, cx| {
                    if this.source.offline.job.as_ref().is_some_and(|active| Arc::ptr_eq(active, &job)) {
                        this.stop_offline(cx);
                    }
                });
            }) as ChipAction
        });
        let queued = offline.queued.iter().filter(|change| matches!(change, Change::Keep(_))).count();
        let detail = if queued > 0 { format!("{detail} · +{queued}") } else { detail };
        Some(TaskChip {
            key: progress.progress_key(),
            label: label.into(),
            detail: detail.into(),
            fraction,
            tooltip: tooltip.into(),
            on_click,
        })
    }

    pub(super) fn offline_progress(&mut self, job: &Arc<AtomicBool>, counts: Progress, cx: &mut Context<Self>) {
        let state = &mut self.source.offline;
        if !job.load(Ordering::Acquire) && state.job.as_ref().is_some_and(|current| Arc::ptr_eq(current, job)) {
            let started = state.progress.is_none();
            let progress = state.progress.get_or_insert_with(|| Chip::new(job, None));
            let audio_ready =
                matches!(counts, Progress::Lyrics { .. }) && !matches!(progress.counts, Some(Progress::Lyrics { .. }));
            progress.counts = Some(counts);
            self.refresh_task(cx);
            // The recording and cover are usable while optional lyrics are still pending.
            if audio_ready && let Some(id) = self.source.selected.clone() {
                self.reload_offline(&id, cx);
            } else if started && self.source.showing_offline() {
                // A background transfer now has a Stop button in the title bar.
                self.center.update(cx, |_, cx| cx.notify());
            }
        }
    }

    pub(super) fn finish_download(&mut self, success: bool, cx: &mut Context<Self>) {
        let state = &mut self.source.offline;
        if let Some(chip) = state.progress.as_mut().filter(|_| success && state.queued.is_empty()) {
            chip.finished = true;
            let job = chip.job.clone();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.source.offline;
                    if state.progress.as_ref().is_some_and(|chip| Arc::ptr_eq(&chip.job, &job)) {
                        state.progress = None;
                        this.refresh_task(cx);
                    }
                });
            })
            .detach();
        } else {
            state.progress = None;
        }
        self.refresh_task(cx);
    }
}
