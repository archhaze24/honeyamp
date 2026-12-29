//! Service playlists never go through the local playlist store. Keep the
//! original approval and account even when a menu outlives its source.
use std::sync::{Weak, atomic::Ordering};
use std::time::{Duration, Instant};

use gpui::App;
use honeyamp_plugins::{
    Host,
    manifest::Account,
    source::{
        Item,
        playlist::{Reply, Request},
    },
};
use serde_json::Value;

use super::{Directory, PlayerHost, SourceId, WebAccess, WebOperation, active_library, active_session, open_registry};

#[derive(Clone)]
pub(crate) struct ServiceTrack {
    pub source: SourceId,
    session: u64,
    pub item: Item,
}

impl ServiceTrack {
    pub(crate) fn selected(source: &SourceId, item: &Item, cx: &App) -> Option<Self> {
        item.playlist_edit.as_ref()?;
        let session = active_session(source, cx)?;
        Some(Self { source: source.clone(), session, item: item.clone() })
    }

    pub(crate) fn can_add(&self) -> bool {
        self.item.playlist_edit.as_deref().is_some_and(|edits| edits.add)
    }

    pub(crate) fn approved(&self, cx: &App) -> bool {
        active_session(&self.source, cx) == Some(self.session)
    }

    pub(crate) fn current(&self, cx: &App) -> bool {
        active_library(cx).as_ref() == Some(&self.source) && self.approved(cx)
    }

    /// Dropping the picker may cancel a read. Once confirmed, an edit gets
    /// exactly one invocation and a result even if the user leaves the page.
    pub(crate) fn request(
        &self,
        request: Request,
        picker: Option<Weak<()>>,
        cx: &mut App,
        done: impl FnOnce(Result<Reply, ()>, bool, &mut App) + 'static,
    ) -> Result<(), ()> {
        let editing = !matches!(request, Request::Choices { .. });
        if !self.current(cx) || editing == picker.is_some() {
            return Err(());
        }
        let mut host = PlaylistHost { player: PlayerHost::new(cx), picker, throttled: false };
        let directory = cx.default_global::<Directory>();
        if host.cancelled() || directory.running + directory.background.count() >= 8 {
            return Err(());
        }
        let track = self.clone();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("service-playlist".into())
            .spawn(move || {
                let result = open_registry().and_then(|registry| {
                    let (id, digest) = &track.source;
                    let reply =
                        registry.invoke_playlist_at(id, *digest, track.session, &track.item, &request, &mut host);
                    // The service may have accepted the request before losing the response.
                    if editing
                        && registry.session_epoch(id, *digest).ok() == Some(track.session)
                        && let Ok(key) = registry.account_key(id, *digest)
                    {
                        honeyamp_core::net::account::invalidate_reads(&key);
                    }
                    reply
                });
                let _ = tx.try_send((result.map_err(|_| ()), host.throttled));
            })
            .map_err(|_| ())?;
        directory.running += 1;
        let (source, session) = (self.source.clone(), self.session);
        cx.spawn(async move |cx| {
            let (result, throttled) = rx.recv().await.unwrap_or((Err(()), false));
            cx.update(|cx| {
                let directory = cx.default_global::<Directory>();
                directory.running -= 1;
                if editing
                    && directory.session(&source.0, source.1) == Some(session)
                    && directory.source.as_ref() == Some(&source)
                {
                    directory.invalidate_pages();
                    directory.search_revision = directory.search_revision.wrapping_add(1);
                }
                done(result, throttled, cx);
            });
        })
        .detach();
        Ok(())
    }
}

/// A playlist operation needs the provider's network access, never control
/// over playback, local playlists, or other player commands.
struct PlaylistHost {
    player: PlayerHost,
    picker: Option<Weak<()>>,
    throttled: bool,
}

impl Host for PlaylistHost {
    fn cancelled(&self) -> bool {
        self.player.scope.load(Ordering::Acquire)
            || !self.player.online.allowed()
            || self.picker.as_ref().is_some_and(|ticket| ticket.strong_count() == 0)
    }

    fn locale(&self) -> Option<&str> {
        Some(self.player.locale)
    }

    fn deadline(&self) -> Option<Instant> {
        self.player.deadline()
    }

    fn web_request(&mut self, access: &WebAccess<'_>, operation: WebOperation) -> Result<Value, String> {
        self.player.web_for(access, operation, || !self.cancelled())
    }

    fn http_get(&mut self, plugin: &str, params: Value) -> Result<Value, String> {
        self.player.get_for(plugin, params, || !self.cancelled())
    }

    fn account_request(
        &mut self,
        account: &Account,
        key: &str,
        params: Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        let reply = honeyamp_core::net::account::request(
            account,
            key,
            params,
            self.picker.is_some(),
            self.player.started + Duration::from_secs(6),
            || !self.cancelled() && current(),
        );
        self.throttled |= reply.as_ref().is_ok_and(|value| value["status"] == 429);
        reply
    }

    fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
        Err("operation unavailable during playlist editing".into())
    }
}
