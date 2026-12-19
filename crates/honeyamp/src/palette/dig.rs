//! Whole releases that fit the time left. History counts individual tracks, so
//! hearing even one track moves its album behind older and unplayed releases.
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{AppContext, Context};
use honeyamp_core::library::covers::{CoverCache, CoverSource, Variant};
use honeyamp_core::player::AlbumSearch;
use honeyamp_core::{paths, store::UserStore};
use honeyamp_i18n::tr;
use honeyamp_ui::album_grid::AlbumKey;
use honeyamp_ui::command_palette::AlbumCover;

use super::{Item, Palette};
use crate::{backend, player};

#[derive(Clone, Debug)]
pub(super) struct Dig {
    text: String,
    token: Arc<()>,
    status: Status,
    submit: Option<async_channel::Sender<()>>,
    pub(super) reserved: usize,
    pub(super) rows: Vec<(AlbumKey, Item)>,
    pub(super) empty: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    New,
    Loading,
    Done,
}

pub(crate) struct Answer {
    token: Arc<()>,
    rows: Option<Vec<(AlbumKey, Item)>>,
}

fn parse(text: &str) -> Option<(u64, &str)> {
    let (name, args) = text.split_once(char::is_whitespace)?;
    if name != "dig" {
        return None;
    }
    let args = args.trim();
    let (minutes, filter) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let minutes = minutes.parse::<u32>().ok().filter(|&n| n > 0)?;
    Some((u64::from(minutes) * 60_000, filter.trim()))
}

fn reason(last: Option<SystemTime>, now: SystemTime) -> String {
    let Some(last) = last else { return tr("app-dig-new").into() };
    let days = now.duration_since(last).unwrap_or_default().as_secs() / 86_400;
    match days {
        0 => tr("app-dig-recent").into(),
        1..=59 => honeyamp_i18n::format("app-dig-days", &[("days", days.to_string().into())]),
        _ => honeyamp_i18n::format("app-dig-months", &[("months", (days / 30).to_string().into())]),
    }
}

fn load(
    text: &str,
    snapshot: player::Snapshot,
    search: AlbumSearch,
    cache: CoverCache,
) -> Option<Vec<(AlbumKey, Item)>> {
    let (limit, filter) = parse(text)?;
    let store = UserStore::open_with_patience(&paths::user_store_file()?, Duration::from_millis(500)).ok()?;
    let history = store.albums_last_played().ok()?;
    let library = snapshot.catalog.library();
    let current = snapshot.state.now_playing.as_ref().map(|track| track.album);
    let candidates = search.suggest(&snapshot.catalog, filter, limit, current, &history)?;
    let now = SystemTime::now();
    let mut rows = Vec::new();
    for (id, last) in candidates {
        let album = library.album(id)?;
        let cover = CoverSource::of_album(library, id)
            .and_then(|source| cache.load(&source, Variant::Small).ok())
            .and_then(|loaded| backend::render_cover(loaded.image))
            .map(AlbumCover);
        let duration = honeyamp_ui::format::duration_seconds(album.duration_ms.div_ceil(1000));
        let item = Item {
            cover,
            name: album.title.clone().into(),
            description: album.artist.clone().into(),
            state: Some(format!("{duration} · {}", reason(last, now)).into()),
            ..Item::default()
        };
        rows.push((backend::keys::grid_key(&album.key), item));
    }
    Some(rows)
}

impl Dig {
    pub(super) fn new(text: &str, previous: Option<&Self>) -> Option<Self> {
        let text = text.trim_start();
        if !text.split_once(char::is_whitespace).is_some_and(|(name, _)| name == "dig") {
            return None;
        }
        let valid = parse(text).is_some();
        Some(Self {
            text: text.into(),
            token: Arc::new(()),
            rows: Vec::new(),
            status: if valid { Status::New } else { Status::Done },
            submit: None,
            reserved: if valid { previous.map_or(0, |d| d.rows.len().max(d.reserved)) } else { 0 },
            empty: if valid { tr("ui-searching") } else { tr("app-dig-usage") },
        })
    }
}

impl Palette {
    pub(crate) fn cancel_dig(&mut self) {
        self.dig = None;
    }

    /// Keep a quick Enter tied to this exact edit, even during the debounce.
    /// Closing or editing the field drops the request and its sender.
    pub(crate) fn defer_dig<T: 'static>(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<T>,
        play: fn(&mut T, &mut gpui::Window, &mut Context<T>),
    ) -> bool {
        let Some(dig) = self.dig.as_mut().filter(|d| d.status == Status::Loading) else { return false };
        if dig.submit.is_none() {
            let (send, ready) = async_channel::bounded(1);
            dig.submit = Some(send);
            let request = Arc::downgrade(&dig.token);
            cx.spawn_in(window, async move |this, cx| {
                if ready.recv().await.is_ok() && request.upgrade().is_some() {
                    this.update_in(cx, play).ok();
                }
            })
            .detach();
        }
        true
    }

    pub(crate) fn start_dig<T: 'static>(&mut self, cx: &mut Context<T>, deliver: fn(&mut T, Answer, &mut Context<T>)) {
        let Some(dig) = self.dig.as_mut().filter(|d| d.status == Status::New) else { return };
        dig.status = Status::Loading;
        let token = dig.token.clone();
        let text = dig.text.clone();
        let Some((snapshot, (search, cache))) = player::with(cx, |p, _| p.snapshot().zip(p.album_search())) else {
            dig.empty = tr("app-unavailable");
            dig.status = Status::Done;
            dig.reserved = 0;
            return;
        };
        let delay = cx.background_executor().timer(Duration::from_millis(85));
        cx.spawn(async move |this, cx| {
            delay.await;
            if Arc::strong_count(&token) == 1 {
                return;
            }
            let rows = cx.background_spawn(async move { load(&text, snapshot, search, cache) }).await;
            this.update(cx, |this, cx| deliver(this, Answer { token, rows }, cx)).ok();
        })
        .detach();
    }

    pub(crate) fn finish_dig(&mut self, answer: Answer) -> bool {
        let Some(dig) = self.dig.as_mut().filter(|d| Arc::ptr_eq(&d.token, &answer.token)) else { return false };
        dig.empty = if answer.rows.is_some() { tr("app-dig-empty") } else { tr("app-unavailable") };
        dig.rows = answer.rows.unwrap_or_default();
        dig.status = Status::Done;
        dig.reserved = 0;
        self.selected = (!dig.rows.is_empty()).then_some(0);
        if let Some(submit) = dig.submit.take()
            && self.selected.is_some()
        {
            let _ = submit.try_send(());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minutes_are_required_and_filter_syntax_survives() {
        assert_eq!(parse("dig 40 genre:shoegaze year:1990s"), Some((2_400_000, "genre:shoegaze year:1990s")));
        for text in ["dig", "dig 0", "dig -1", "dig 4.5", "dig 4294967296", "dig40"] {
            assert_eq!(parse(text), None);
        }
        assert!(Dig::new("digital", None).is_none());
    }

    #[test]
    fn finishing_wakes_a_quick_enter_only_when_an_album_can_play() {
        for found in [false, true] {
            let mut palette = super::super::tests::palette_for("");
            let mut dig = Dig::new("dig 40", None).unwrap();
            let (send, ready) = async_channel::bounded(1);
            dig.submit = Some(send);
            let rows = found.then(|| (AlbumKey(1), Item::default())).into_iter().collect();
            let answer = Answer { token: dig.token.clone(), rows: Some(rows) };
            palette.dig = Some(dig);
            assert!(palette.finish_dig(answer));
            assert_eq!(ready.try_recv().is_ok(), found);
            assert_eq!(palette.selected, found.then_some(0));
        }
    }

    #[test]
    fn a_replaced_request_cannot_steal_the_selection_or_submit() {
        let mut palette = super::super::tests::palette_for("");
        let mut first = Dig::new("dig 30", None).unwrap();
        let (send, ready) = async_channel::bounded(1);
        first.submit = Some(send);
        let stale = Answer { token: first.token.clone(), rows: Some(vec![(AlbumKey(1), Item::default())]) };
        palette.dig = Some(first);
        let second = Dig::new("dig 40", palette.dig.as_ref()).unwrap();
        let answer = Answer { token: second.token.clone(), rows: Some(vec![(AlbumKey(2), Item::default())]) };
        palette.dig = Some(second);
        assert!(!palette.finish_dig(stale));
        assert!(ready.is_closed());
        assert!(palette.finish_dig(answer));
        assert_eq!(palette.take("dig 40"), super::super::Taken::Play(AlbumKey(2)));
    }
}
