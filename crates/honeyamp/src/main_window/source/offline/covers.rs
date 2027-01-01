//! Thumbnails on the Offline tab use track IDs even while the service is online.
use super::{
    Arc, Context, HashMap, HashSet, Kind, Library, MainWindow, Request, State, Task, Window, api, key, player,
};
use crate::main_window::source::{Location, visible_rows};
use gpui::{App, AppContext, RenderImage};
use honeyamp_ui::{
    images::ImageStore,
    motion::{Clock, Motion, Tween},
};
use std::ops::Range;

#[derive(Default)]
pub(in crate::main_window::source) struct Images {
    folders: HashMap<String, String>,
    ready: HashMap<String, Option<(Arc<RenderImage>, Tween)>>,
    viewport: Option<(u64, Range<usize>)>,
    pending: Option<Task<()>>,
}

impl Images {
    pub(super) fn bind(&mut self, snapshot: Option<&Library>) {
        self.pending = None;
        self.viewport = None;
        self.folders.clear();
        let Some(lib) = snapshot else {
            self.ready.clear();
            return;
        };
        self.ready.retain(|id, image| image.is_some() && lib.covers.contains(id));
        for (pin, tracks) in &lib.lists {
            if pin.kind != Kind::Track
                && let Some(t) = tracks.iter().find(|t| lib.covers.contains(&t.id))
            {
                self.folders.insert(key(pin), t.id.clone());
            }
        }
    }

    pub(in crate::main_window::source) fn has(&self, id: &str) -> bool {
        self.folders.contains_key(id)
    }

    fn track<'a>(&'a self, id: &'a str) -> &'a str {
        self.folders.get(id).map_or(id, String::as_str)
    }

    pub(in crate::main_window::source) fn image(
        &self,
        id: &str,
        window: &Window,
        cx: &App,
    ) -> Option<(Arc<RenderImage>, f32)> {
        let (image, fade) = self.ready.get(self.track(id))?.as_ref()?;
        ImageStore::track(cx, image);
        let now = Clock::global(cx).now();
        if !fade.done(now) {
            honeyamp_ui::debug::animate(window, cx, "offline cover");
        }
        Some((image.clone(), fade.value(now)))
    }
}

impl State {
    pub(in crate::main_window::source) fn load_images(
        &mut self,
        source: Option<&api::SourceId>,
        loc: &Location,
        cx: &mut Context<MainWindow>,
    ) {
        let (Some(source), Some(library)) = (source, &self.library) else { return };
        let images = &mut self.images;
        let scroll = &loc.native.scroll;
        let rows = visible_rows(loc.rows(), -f32::from(scroll.offset().y), f32::from(scroll.bounds().size.height));
        let viewport = (loc.native.revision, loc.row_items(rows));
        if images.viewport.as_ref() == Some(&viewport) {
            return;
        }
        let Some(session) = api::active_session(source, cx) else { return };
        let heading = match &loc.request {
            Request::Detail { id, .. } => Some(id.as_str()),
            _ => None,
        };
        let mut wanted = HashSet::new();
        let mut missing = Vec::new();
        for row in heading.into_iter().chain(loc.page.items[viewport.1.clone()].iter().map(|i| i.id.as_str())) {
            let id = images.track(row);
            if library.covers.contains(id) && wanted.insert(id.to_owned()) && !images.ready.contains_key(id) {
                missing.push(id.to_owned());
            }
        }
        images.viewport = Some(viewport);
        images.pending = None;
        images.ready.retain(|id, _| wanted.contains(id));
        if missing.is_empty() {
            return;
        }
        let Some(media) = player::with(cx, |p, _| p.media_cache()) else { return };
        let source = source.clone();
        images.pending = Some(cx.spawn(async move |this, cx| {
            for ids in missing.chunks(8) {
                let (ids, media, provider) = (ids.to_vec(), media.clone(), source.clone());
                let batch = cx
                    .background_spawn(async move {
                        let keys: Vec<_> = ids.iter().map(String::as_str).collect();
                        let images = api::offline::thumbnails(&media, &provider, session, &keys, 160)?;
                        Some(ids.into_iter().zip(images).collect::<Vec<_>>())
                    })
                    .await;
                let Some(batch) = batch else { break };
                let result = this.update(cx, |main, cx| {
                    if main.source.selected.as_ref() != Some(&source)
                        || api::active_session(&source, cx) != Some(session)
                    {
                        return;
                    }
                    let clock = Clock::global(cx);
                    let fade = clock.tween_at(clock.now(), 0., 1., Motion::COVER);
                    let ready = &mut main.source.offline.images.ready;
                    for (id, image) in batch {
                        ready.insert(id, image.map(|image| (image, fade)));
                    }
                    if main.source.showing_offline() {
                        main.center.update(cx, |_, cx| cx.notify());
                    }
                });
                if result.is_err() {
                    break;
                }
            }
        }));
    }
}
