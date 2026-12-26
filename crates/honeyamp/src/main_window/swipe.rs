//! Keep gesture previews, keyboard actions and committed panel visibility in sync.
use super::*;

impl MainWindow {
    pub(super) fn configure_panel_swipe(&mut self, window: &Window, cx: &mut Context<Self>) {
        use crate::platform::panel_swipe::{PanelSwipe, SwipeRect, SwipeSurfaces};

        let appearance = &app::state(cx).config.appearance;
        let enabled =
            appearance.trackpad_sidebar_swipes || appearance.trackpad_view_swipes || appearance.trackpad_track_swipes;
        self.interrupt_panel_swipe(cx);
        if !enabled {
            self.panel_swipe = None;
        } else if self.panel_swipe.is_none() {
            let grid = self.grid.read(cx).swipe_bounds();
            let page = self.center.read(cx).page_swipe.bounds();
            let player = self.player_bar.read(cx).swipe_bounds();
            let lyrics = self.screen.read(cx).swipe_bounds();
            let surfaces = move || {
                let rect = |bounds: Bounds<gpui::Pixels>| SwipeRect {
                    left: f64::from(f32::from(bounds.origin.x)),
                    top: f64::from(f32::from(bounds.origin.y)),
                    right: f64::from(f32::from(bounds.right())),
                    bottom: f64::from(f32::from(bounds.bottom())),
                };
                SwipeSurfaces {
                    views: page.get().or_else(|| grid.get()).map(rect),
                    player_track: player.get().map(rect),
                    fullscreen_track: lyrics.get().map(rect),
                }
            };
            #[cfg(not(target_os = "macos"))]
            {
                self.panel_swipe = PanelSwipe::install(window, surfaces);
            }
            #[cfg(target_os = "macos")]
            {
                let entity = cx.entity().downgrade();
                let context = window.to_async(cx);
                let epoch = self.panel_swipe_epoch.clone();
                self.panel_swipe = PanelSwipe::install(window, surfaces, move |action| {
                    let entity = entity.clone();
                    let expected = epoch.get();
                    context
                        .spawn(async move |cx| {
                            cx.update(|window, cx| {
                                entity
                                    .update(cx, |this, cx| {
                                        // The layout can change before the native event's deferred update runs.
                                        if this.panel_swipe_epoch.get() == expected {
                                            this.on_trackpad_swipe(action, window, cx);
                                        }
                                    })
                                    .ok();
                            })
                            .ok();
                        })
                        .detach();
                });
            }
        }
        self.update_panel_swipe_zones(window, cx);
    }

    pub(super) fn trackpad_swipe_allowed(&self, window: &Window, cx: &App) -> bool {
        window.is_window_active()
            && self.welcome.is_none()
            && self.settings.is_none()
            && !self.command_open
            && self.search.is_none()
            && !self.context_menu.as_ref().is_some_and(ContextMenu::is_open)
            && !self.title.read(cx).more_open()
            && !self.about
            && !self.cache_card.is_open()
            && !self.history_card_open()
            && !self.details.open()
            && !self.filter.read(cx).focus_handle(cx).is_focused(window)
    }

    fn navigation_swipe_allowed(&self, surface: crate::platform::panel_swipe::SwipeSurface, cx: &App) -> bool {
        use crate::platform::panel_swipe::SwipeSurface;

        let config = &app::state(cx).config;
        let appearance = &config.appearance;
        match surface {
            SwipeSurface::Views => {
                appearance.trackpad_view_swipes
                    && (if self.source.active {
                        self.title.read(cx).source_tabs.as_ref().is_some_and(|(tabs, _)| tabs.len() > 1)
                    } else {
                        config.views.len() > 1 || config.playlist_tab().is_some()
                    })
                    && !self.screen_shown
                    && self.shell.read(cx).takeover().is_none()
            }
            SwipeSurface::PlayerTrack => {
                appearance.trackpad_track_swipes && self.playing_album.is_some() && !self.screen_shown
            }
            SwipeSurface::FullscreenTrack => {
                appearance.trackpad_track_swipes && self.playing_album.is_some() && self.screen_shown
            }
        }
    }

    pub(super) fn update_panel_swipe_zones(&mut self, window: &Window, cx: &mut Context<Self>) {
        use crate::platform::panel_swipe::{PanelSwipeZone, PanelSwipeZones, SwipeSurface};

        if self.panel_swipe.is_none() {
            return;
        }
        if !self.trackpad_swipe_allowed(window, cx) {
            self.interrupt_panel_swipe(cx);
            return;
        }
        let shell = self.shell.read(cx);
        let sidebars = app::state(cx).config.appearance.trackpad_sidebar_swipes && !self.lyrics_fullscreen;
        let width = f64::from(f32::from(shell::content_size(window).width));
        let zone = |side, visible, panel_width| match shell.takeover() {
            Some(active) if active == side => {
                Some(PanelSwipeZone { width: (width * 0.24).clamp(112.0, 160.0), open: true })
            }
            Some(_) => None,
            None if visible => Some(PanelSwipeZone { width: f64::from(panel_width + sizes::GAP), open: true }),
            None => Some(PanelSwipeZone { width: (width * 0.08).clamp(56.0, 88.0), open: false }),
        };
        let zones = PanelSwipeZones {
            left: sidebars.then(|| zone(ShellSide::Left, shell.left_visible(), sizes::LEFT_PANEL)).flatten(),
            right: sidebars.then(|| zone(ShellSide::Right, shell.right_visible(), sizes::RIGHT_PANEL)).flatten(),
            skip_top: f64::from(shell.panel_swipe_top_inset(window)),
            skip_bottom: f64::from(sizes::PLAYER_BAR + sizes::GAP + self.share_room.value(Clock::global(cx).now())),
            views: self.navigation_swipe_allowed(SwipeSurface::Views, cx),
            player_track: self.navigation_swipe_allowed(SwipeSurface::PlayerTrack, cx),
            fullscreen_track: self.navigation_swipe_allowed(SwipeSurface::FullscreenTrack, cx),
        };
        if self.panel_swipe.as_mut().is_some_and(|monitor| monitor.set_zones(zones)) {
            self.cancel_trackpad_swipe_preview(cx);
        }
    }

    pub(super) fn interrupt_panel_swipe(&mut self, cx: &mut Context<Self>) {
        if let Some(monitor) = &mut self.panel_swipe {
            monitor.set_zones(Default::default());
        }
        self.cancel_trackpad_swipe_preview(cx);
    }

    fn cancel_trackpad_swipe_preview(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        self.panel_swipe_epoch.set(self.panel_swipe_epoch.get().wrapping_add(1));
        if self.panel_swipe_preview.take().is_some() {
            self.shell.update(cx, |shell, cx| shell.cancel_panel_swipe(cx));
        }
        if let Some(surface) = self.navigation_swipe_preview.take() {
            self.set_navigation_swipe_progress(surface, None, cx);
        }
    }

    fn set_navigation_swipe_progress(
        &mut self,
        surface: crate::platform::panel_swipe::SwipeSurface,
        progress: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        use crate::platform::panel_swipe::SwipeSurface;

        match surface {
            SwipeSurface::Views if self.center.read(cx).page_swipe.bounds().get().is_some() => {
                self.center.update(cx, |center, cx| {
                    if center.page_swipe.set_progress(progress, Clock::global(cx)) {
                        cx.notify();
                    }
                })
            }
            SwipeSurface::Views => self.grid.update(cx, |view, cx| view.set_swipe_progress(progress, cx)),
            SwipeSurface::PlayerTrack => self.player_bar.update(cx, |view, cx| view.set_swipe_progress(progress, cx)),
            SwipeSurface::FullscreenTrack => self.screen.update(cx, |view, cx| view.set_swipe_progress(progress, cx)),
        }
    }

    fn on_trackpad_swipe(
        &mut self,
        action: crate::platform::panel_swipe::PanelSwipeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::platform::panel_swipe::{PanelSwipeAction, PanelSwipeSide, SwipeDirection, SwipeSurface};

        if !self.trackpad_swipe_allowed(window, cx) {
            self.interrupt_panel_swipe(cx);
            return;
        }
        let (side, open) = match action {
            PanelSwipeAction::Progress { side, open, .. } | PanelSwipeAction::Finish { side, open, .. } => (side, open),
            PanelSwipeAction::NavigationProgress { surface, progress } => {
                if self.navigation_swipe_allowed(surface, cx) {
                    if let Some(previous) = self.navigation_swipe_preview.replace(surface)
                        && previous != surface
                    {
                        self.set_navigation_swipe_progress(previous, None, cx);
                    }
                    self.set_navigation_swipe_progress(surface, Some(progress), cx);
                }
                return;
            }
            PanelSwipeAction::NavigationFinish { surface, direction } => {
                if self.navigation_swipe_preview == Some(surface) {
                    self.navigation_swipe_preview = None;
                    self.set_navigation_swipe_progress(surface, None, cx);
                    if let Some(direction) = direction
                        && self.navigation_swipe_allowed(surface, cx)
                    {
                        let command = match (surface, direction) {
                            (SwipeSurface::Views, SwipeDirection::Next) => Command::NextView,
                            (SwipeSurface::Views, SwipeDirection::Previous) => Command::PreviousView,
                            (_, SwipeDirection::Next) => Command::Next,
                            (_, SwipeDirection::Previous) => Command::Previous,
                        };
                        dispatch::post(Action::Command(command), Origin::Window, cx);
                    }
                }
                return;
            }
        };
        let (side, panel) = match side {
            PanelSwipeSide::Left => (ShellSide::Left, Panel::Left),
            PanelSwipeSide::Right => (ShellSide::Right, Panel::Right),
        };
        if self.lyrics_fullscreen || !app::state(cx).config.appearance.trackpad_sidebar_swipes {
            self.interrupt_panel_swipe(cx);
            return;
        }
        let shell = self.shell.read(cx);
        let takeover = shell.takeover();
        let allowed_side = takeover.is_none_or(|visible| visible == side);
        let shown = takeover == Some(side)
            || match side {
                ShellSide::Left => shell.left_visible(),
                ShellSide::Right => shell.right_visible(),
            };
        match action {
            PanelSwipeAction::Progress { progress, .. } if allowed_side && shown != open => {
                let first = self.panel_swipe_preview.replace((side, open)) != Some((side, open));
                let narrow_left = side == ShellSide::Left && !shell.left_fits();
                if first && narrow_left && open {
                    self.prepare_lyrics_screen(true, cx);
                }
                let view = narrow_left.then(|| gpui::AnyView::from(self.screen.clone()));
                self.shell.update(cx, |shell, cx| shell.preview_panel_swipe(side, open, progress, view, cx));
            }
            PanelSwipeAction::Finish { commit, .. } if self.panel_swipe_preview == Some((side, open)) => {
                let commit = commit && allowed_side && shown != open;
                self.shell.update(cx, |shell, cx| shell.finish_panel_swipe(side, open, commit, cx));
                if commit {
                    self.run(Command::TogglePanel(panel), window, cx).ok();
                    // A fully dragged panel can commit without changing bounds.
                    // The cached grid still needs to read its new column target.
                    self.grid.update(cx, |_, cx| cx.notify());
                }
                self.panel_swipe_preview = None;
            }
            _ => {}
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl MainWindow {
    pub(super) fn cancel_pointer_swipe(&mut self, cx: &mut Context<Self>) {
        if self.panel_swipe.as_mut().is_some_and(|swipe| swipe.cancel()) {
            self.cancel_trackpad_swipe_preview(cx);
        }
    }

    pub(super) fn pointer_swipe(
        &mut self,
        event: &ScrollEvent,
        area: Bounds<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.trackpad_swipe_allowed(window, cx) {
            self.interrupt_panel_swipe(cx);
            return false;
        }
        let Some(swipe) = self.panel_swipe.as_mut() else { return false };
        let update = swipe.scroll(event, area, Instant::now());
        for action in update.previous.into_iter().chain(update.progress) {
            self.on_trackpad_swipe(action, window, cx);
        }
        if let Some(wait) = update.schedule {
            if wait.is_zero() {
                let entity = cx.entity().downgrade();
                // on_next_frame schedules the frame itself. There is no current
                // view to invalidate from a precision touchpad input callback.
                window.on_next_frame(move |window, cx| {
                    entity.update(cx, |this, cx| this.release_pointer_swipe(window, cx)).ok();
                });
            } else {
                // A single sleeping timer follows the end of the burst. No
                // per-packet timers or idle animation frames.
                cx.spawn_in(window, async move |this, cx| {
                    let mut delay = wait;
                    loop {
                        cx.background_executor().timer(delay).await;
                        let next = cx.update(|window, cx| {
                            this.update(cx, |this, cx| this.release_pointer_swipe(window, cx)).ok().flatten()
                        });
                        let Ok(Some(wait)) = next else { break };
                        delay = wait;
                    }
                })
                .detach();
            }
        }
        update.captured
    }

    fn release_pointer_swipe(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Duration> {
        self.update_panel_swipe_zones(window, cx);
        match self.panel_swipe.as_mut()?.release(Instant::now()) {
            Ok(Some(action)) => self.on_trackpad_swipe(action, window, cx),
            Ok(None) => {}
            Err(wait) => return Some(wait),
        }
        None
    }
}
