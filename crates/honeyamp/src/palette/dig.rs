//! Whole releases with an optional time limit. History counts individual tracks, so
//! hearing even one track moves its album behind older and unplayed releases.
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{AppContext, Context};
use honeyamp_core::library::covers::{CoverCache, CoverSource, Variant};
use honeyamp_core::player::{AlbumQuery, AlbumSearch};
use honeyamp_core::{paths, store::UserStore};
use honeyamp_i18n::tr;
use honeyamp_search::Cancel;
use honeyamp_ui::album_grid::AlbumKey;
use honeyamp_ui::command_palette::AlbumCover;

use super::{Item, Palette};
use crate::{backend, player};

// Palette copies may share an edit. Workers hold only its cancellation flag,
// so closing the last copy stops a search even after its debounce.
#[derive(Debug)]
struct Edit(Cancel);

impl Drop for Edit {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Clone, Debug)]
pub(super) struct Dig {
    text: String,
    token: Arc<Edit>,
    status: Status,
    submit: Option<async_channel::Sender<()>>,
    preview: Vec<Item>,
    reserved: usize,
    pub(super) summary: &'static str,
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
    token: Arc<Edit>,
    result: ResultState,
}

enum ResultState {
    Slow,
    Finished(Option<Vec<(AlbumKey, Item)>>),
}

fn parse(text: &str) -> Option<(Option<u64>, String)> {
    let mut args = text.trim().splitn(2, char::is_whitespace);
    if args.next()? != "dig" {
        return None;
    }
    // Leave quoted field values intact, including a number at the end of an unfinished quote.
    let mut quoted = false;
    let mut escaped = false;
    let words = args.next().unwrap_or_default().split(|ch: char| {
        if ch == '"' && !escaped {
            quoted = !quoted;
        }
        escaped = quoted && ch == '\\' && !escaped;
        !quoted && ch.is_whitespace()
    });
    let mut limit = None;
    let mut filter = String::new();
    for word in words.filter(|word| !word.is_empty()) {
        let year = word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit());
        let number = word.strip_prefix(['+', '-']).unwrap_or(word);
        if !year && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            let minutes = word.parse::<u32>().ok().filter(|&n| n > 0)?;
            if limit.replace(u64::from(minutes) * 60_000).is_some() {
                return None;
            }
        } else {
            if !filter.is_empty() {
                filter.push(' ');
            }
            filter.push_str(word);
        }
    }
    Some((limit, filter))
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
    cancel: &Cancel,
) -> Option<Vec<(AlbumKey, Item)>> {
    let (limit, filter) = parse(text)?;
    let store = UserStore::open_with_patience(&paths::user_store_file()?, Duration::from_millis(500)).ok()?;
    if cancel.is_cancelled() {
        return None;
    }
    let history = store.albums_last_played().ok()?;
    drop(store);
    let library = snapshot.catalog.library();
    let current = snapshot.state.now_playing.as_ref().map(|track| track.album);
    let now = SystemTime::now();
    let query = AlbumQuery { text: &filter, limit_ms: limit, current, history: &history, now };
    let candidates = search.suggest_with_cancel(&snapshot.catalog, query, cancel)?;
    let mut rows = Vec::new();
    for honeyamp_core::player::AlbumSuggestion { id, last, detail } in candidates {
        if cancel.is_cancelled() {
            return None;
        }
        let album = library.album(id)?;
        let cover = CoverSource::of_album(library, id)
            .and_then(|source| cache.load(&source, Variant::Small).ok())
            .and_then(|loaded| backend::render_cover(loaded.image))
            .map(AlbumCover);
        let duration = honeyamp_ui::format::duration_seconds(album.duration_ms.div_ceil(1000));
        let mut description = detail.map_or_else(|| album.artist.clone(), |text| format!("{text} · {}", album.artist));
        if let Some(year) = album.year {
            description.push_str(&format!(" · {year}"));
        }
        let item = Item {
            cover,
            name: album.title.clone().into(),
            description: description.into(),
            state: Some(format!("{duration} · {}", reason(last, now)).into()),
            ..Item::default()
        };
        rows.push((backend::keys::grid_key(&album.key), item));
    }
    Some(rows)
}

impl Dig {
    // Only finished rows have keys. A preview cannot be selected or played.
    pub(super) fn items(&self) -> Vec<Item> {
        if self.rows.is_empty() {
            self.preview.clone()
        } else {
            self.rows.iter().map(|(_, item)| item.clone()).collect()
        }
    }

    pub(super) fn preview_rows(&self) -> Option<usize> {
        (self.status != Status::Done).then_some(self.reserved)
    }

    pub(super) fn new(text: &str, previous: Option<&Self>) -> Option<Self> {
        let text = text.trim_start();
        if text.split_whitespace().next() != Some("dig") {
            return None;
        }
        let valid = parse(text).is_some();
        Some(Self {
            text: text.into(),
            token: Arc::new(Edit(Cancel::new())),
            rows: Vec::new(),
            status: if valid { Status::New } else { Status::Done },
            submit: None,
            preview: previous.filter(|_| valid).map(Self::items).unwrap_or_default(),
            reserved: previous.map_or(3, |d| d.preview_rows().unwrap_or(d.rows.len())),
            summary: "",
            empty: if valid { "" } else { tr("app-dig-usage") },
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
        let pending = Arc::downgrade(&dig.token);
        let cancel = dig.token.0.clone();
        let text = dig.text.clone();
        let Some((snapshot, (search, cache))) = player::with(cx, |p, _| p.snapshot().zip(p.album_search())) else {
            dig.empty = tr("app-unavailable");
            dig.status = Status::Done;
            dig.preview.clear();
            return;
        };
        let request = pending.clone();
        let slow = cx.background_executor().timer(Duration::from_millis(300));
        cx.spawn(async move |this, cx| {
            slow.await;
            if let Some(token) = request.upgrade() {
                this.update(cx, |this, cx| deliver(this, Answer { token, result: ResultState::Slow }, cx)).ok();
            }
        })
        .detach();
        let delay = cx.background_executor().timer(Duration::from_millis(85));
        cx.spawn(async move |this, cx| {
            delay.await;
            if cancel.is_cancelled() {
                return;
            }
            let rows = cx.background_spawn(async move { load(&text, snapshot, search, cache, &cancel) }).await;
            let Some(token) = pending.upgrade() else { return };
            this.update(cx, |this, cx| deliver(this, Answer { token, result: ResultState::Finished(rows) }, cx)).ok();
        })
        .detach();
    }

    pub(crate) fn finish_dig(&mut self, answer: Answer) -> bool {
        let Some(dig) = self.dig.as_mut().filter(|d| Arc::ptr_eq(&d.token, &answer.token)) else { return false };
        let ResultState::Finished(rows) = answer.result else {
            if dig.status != Status::Loading {
                return false;
            }
            if dig.preview.is_empty() {
                dig.empty = tr("ui-searching");
            } else {
                dig.summary = tr("ui-searching");
            }
            return true;
        };
        dig.empty = match &rows {
            None => tr("app-unavailable"),
            Some(_) if dig.text.trim() == "dig" => tr("app-dig-none"),
            Some(_) => tr("app-dig-empty"),
        };
        dig.rows = rows.unwrap_or_default();
        dig.status = Status::Done;
        dig.preview.clear();
        dig.summary = "";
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
    fn minutes_dates_and_filters_can_appear_in_any_order() {
        for args in [
            "70 90s post-rock",
            "90s 70 post-rock",
            "90s post-rock 70",
            "70 post-rock 90s",
            "post-rock 70 90s",
            "post-rock 90s 70",
        ] {
            let (limit, filter) = parse(&format!("dig {args}")).unwrap();
            assert_eq!(limit, Some(4_200_000), "{args}");
            let query = honeyamp_search::Query::parse_releases(&filter);
            assert_eq!(query.text(), "post-rock", "{args}");
            assert_eq!(query.filters(), honeyamp_search::Query::parse("year:1990s").filters(), "{args}");
        }
    }

    #[test]
    fn only_a_bare_number_other_than_a_year_limits_the_duration() {
        for text in ["dig", " dig  "] {
            assert_eq!(parse(text), Some((None, "".into())));
            assert_eq!(Dig::new(text, None).unwrap().status, Status::New);
        }
        assert_eq!(parse("dig 70"), Some((Some(4_200_000), "".into())));
        assert_eq!(parse("dig 40 post-rock"), Some((Some(2_400_000), "post-rock".into())));
        assert_eq!(parse("dig 40 90s post-rock"), Some((Some(2_400_000), "90s post-rock".into())));
        assert_eq!(parse("dig post-rock"), Some((None, "post-rock".into())));
        assert_eq!(parse("dig 1997"), Some((None, "1997".into())));
        assert_eq!(
            parse("dig 40 genre:shoegaze year:1990s"),
            Some((Some(2_400_000), "genre:shoegaze year:1990s".into()))
        );
        for text in [
            "dig 0",
            "dig -1",
            "dig 4.5",
            "dig 4294967296",
            "dig40",
            "dig rock 0",
            "dig 90s -1",
            "dig rock 3.5",
            "dig 70 rock 60",
        ] {
            assert_eq!(parse(text), None);
        }
        assert!(Dig::new("digital", None).is_none());
    }

    #[test]
    fn dates_use_release_years_and_combine_with_all_search_words() {
        use honeyamp_search::{Item, Kind, Query, SearchEngine};

        let engine = SearchEngine::new(1).unwrap();
        let names = engine
            .build_names(&[
                Item { year: Some(1990), genres: &["Emo"], ..Item::new(Kind::Album, 1, "First") },
                Item { year: Some(1997), genres: &["Post-Rock"], ..Item::new(Kind::Album, 2, "Second") },
                Item { year: Some(1999), genres: &["Emo", "Post-Hardcore"], ..Item::new(Kind::Album, 3, "Third") },
                Item { year: Some(2000), genres: &["Post-Rock"], ..Item::new(Kind::Album, 4, "1997") },
                Item { year: Some(2009), ..Item::new(Kind::Album, 5, "1990s") },
                Item { year: Some(2010), ..Item::new(Kind::Album, 6, "00s") },
                Item::new(Kind::Album, 7, "1997 90s"),
                Item { year: Some(1989), ..Item::new(Kind::Track, 8, "1997 1990s 90s 00s") },
            ])
            .unwrap();
        engine.set_snapshot(names, engine.lyrics());
        let albums = |line| {
            let (_, filter) = parse(line).unwrap();
            let query = Query::parse_releases(&filter);
            let hits = engine.match_names(&query, &Cancel::new()).unwrap();
            assert!(hits.tracks.is_empty(), "{line}");
            hits.albums
        };
        assert_eq!(albums("dig emo post-hardcore"), [3]);
        assert_eq!(albums("dig 1997"), [2]);
        assert_eq!(albums("dig 1990s"), [1, 2, 3]);
        assert_eq!(albums("dig 90s"), [1, 2, 3]);
        assert_eq!(albums("dig 00s"), [4, 5]);
        assert_eq!(albums("dig 40 90s post-rock"), [2]);
        assert_eq!(albums("dig post-rock 1997"), [2]);
        assert_eq!(albums(r#"dig 90s genre:"post hardcore""#), [3]);
        assert_eq!(albums("dig 00s album:1997"), [4]);
    }

    #[test]
    fn limits_leave_numbers_in_names_and_quoted_filters_alone() {
        for filter in [
            "album:70",
            "artist:54 1997",
            "U2 90s 4-17",
            r#"album:"Summer 70 Mix" artist:"Top 90 Hits""#,
            r#"artist:"A \"Club 70 Mix\"""#,
        ] {
            assert_eq!(parse(&format!("dig {filter} 50")), Some((Some(3_000_000), filter.into())));
        }
        let unfinished = r#"album:"Side 70"#;
        assert_eq!(parse(&format!("dig {unfinished}")), Some((None, unfinished.into())));
    }

    #[test]
    fn replacing_or_closing_a_dig_cancels_only_its_own_search() {
        let mut palette = super::super::tests::palette_for("");
        palette.dig = Dig::new("dig 30", None);
        let first = palette.dig.as_ref().unwrap().token.0.clone();
        palette.dig = Dig::new("dig 30 rock", palette.dig.as_ref());
        let second = palette.dig.as_ref().unwrap().token.0.clone();
        assert!(first.is_cancelled());
        assert!(!second.is_cancelled());
        palette.cancel_dig();
        assert!(second.is_cancelled());
    }

    #[test]
    fn finishing_wakes_a_quick_enter_only_when_an_album_can_play() {
        for found in [false, true] {
            let mut palette = super::super::tests::palette_for("");
            let mut dig = Dig::new("dig 40", None).unwrap();
            let (send, ready) = async_channel::bounded(1);
            dig.submit = Some(send);
            let rows = found.then(|| (AlbumKey(1), Item::default())).into_iter().collect();
            let answer = Answer { token: dig.token.clone(), result: ResultState::Finished(Some(rows)) };
            palette.dig = Some(dig);
            assert!(palette.finish_dig(answer));
            assert_eq!(ready.try_recv().is_ok(), found);
            assert_eq!(palette.selected, found.then_some(0));
        }
    }

    #[test]
    fn edits_keep_a_preview_without_playable_keys_until_the_latest_answer() {
        let mut palette = super::super::tests::palette_for("");
        let mut first = Dig::new("dig 50", None).unwrap();
        first.rows.push((AlbumKey(1), Item::default()));
        palette.dig = Some(first);
        for text in ["dig 50 e", "dig 50 em", "dig 50 emo", "dig 50 em"] {
            palette.dig = Dig::new(text, palette.dig.as_ref());
            assert_eq!(palette.dig.as_ref().unwrap().items().len(), 1);
            palette.select(0);
            assert_eq!(palette.take(text), super::super::Taken::Invalid);
        }
        let current = palette.dig.as_mut().unwrap();
        current.status = Status::Loading;
        let token = current.token.clone();
        let slow = || Answer { token: token.clone(), result: ResultState::Slow };
        assert!(palette.finish_dig(slow()));
        assert_eq!(palette.dig.as_ref().unwrap().summary, tr("ui-searching"));
        assert!(palette.finish_dig(Answer { token: token.clone(), result: ResultState::Finished(Some(vec![])) }));
        assert!(!palette.finish_dig(slow()));
        assert!(palette.dig.as_ref().unwrap().items().is_empty());
        palette.cancel_dig();
        assert!(!palette.finish_dig(slow()));
    }

    #[test]
    fn a_replaced_request_cannot_steal_the_selection_or_submit() {
        let mut palette = super::super::tests::palette_for("");
        let mut first = Dig::new("dig 30", None).unwrap();
        let (send, ready) = async_channel::bounded(1);
        first.submit = Some(send);
        let stale = Answer {
            token: first.token.clone(),
            result: ResultState::Finished(Some(vec![(AlbumKey(1), Item::default())])),
        };
        palette.dig = Some(first);
        let second = Dig::new("dig 40", palette.dig.as_ref()).unwrap();
        let answer = Answer {
            token: second.token.clone(),
            result: ResultState::Finished(Some(vec![(AlbumKey(2), Item::default())])),
        };
        palette.dig = Some(second);
        assert!(!palette.finish_dig(stale));
        assert!(ready.is_closed());
        assert!(palette.finish_dig(answer));
        assert_eq!(palette.take("dig 40"), super::super::Taken::Play(AlbumKey(2)));
    }
}
