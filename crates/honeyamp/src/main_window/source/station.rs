use super::*;

pub(super) const HEIGHT: f32 = 144.;

impl Browser {
    pub(super) fn station_status(&self, id: &str, cx: &mut App) -> Option<(bool, String)> {
        let (provider, digest) = self.selected.as_ref()?;
        let state = player::with(cx, |p, _| p.snapshot())?.state;
        let now = state.now_playing.as_ref()?;
        let remote = now.remote.as_ref()?;
        if remote.provider != *provider || remote.digest != *digest || remote.station_id.as_deref() != Some(id) {
            return None;
        }
        Some((state.playback == honeyamp_core::player::Playback::Playing, format!("{} · {}", now.artist, now.title)))
    }
}

impl MainWindow {
    pub(in crate::main_window) fn refresh_station(&mut self, playing: Option<bool>, cx: &mut Context<Self>) {
        if let Some(playing) = playing {
            if self.source.station_playing == playing {
                return;
            }
            self.source.station_playing = playing;
        }
        if self.source.active
            && self.source.current.as_ref().is_some_and(|loc| loc.page.items.iter().any(|i| i.kind == Kind::Station))
        {
            self.center.update(cx, |_, cx| cx.notify());
        }
    }
}

pub(super) fn card(
    owner: &Entity<MainWindow>,
    source: &Browser,
    item: &Item,
    index: usize,
    frame: &Frame,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> impl IntoElement {
    let p = frame.palette;
    let selected = source.current.as_ref().is_some_and(|loc| loc.cursor == index && loc.native.navigation.is_none());
    let status = source.station_status(&item.id, cx);
    let playing = status.as_ref().is_some_and(|(playing, _)| *playing);
    let label = if source.resolving && selected {
        tr("source-loading").to_owned()
    } else if let Some((_, track)) = status {
        track
    } else {
        item.subtitle.clone().unwrap_or_else(|| tr("ui-play").into())
    };
    let pick = owner.clone();
    let menu = owner.clone();
    let ring =
        |size| div().flex_none().size(px(size)).rounded_full().flex().items_center().justify_center().bg(p.white(0.07));
    button_surface(("station", index), p.white(0.07), p.white(0.12), window, cx)
        .flex()
        .items_center()
        .gap_4()
        .w_full()
        .h(px(HEIGHT))
        .px_5()
        .rounded_xl()
        .border_1()
        .border_color(if selected { p.text_2 } else { p.line })
        .cursor_pointer()
        .child(ring(112.).child(ring(86.).child(ring(58.).bg(p.accent).child(icon(
            if playing { Icon::Pause } else { Icon::Play },
            24.,
            p.ink,
        )))))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .truncate()
                        .font_family(frame.display_font.clone())
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(text::HEADING.size))
                        .line_height(px(text::HEADING.line))
                        .mb_1()
                        .child(item.title.clone()),
                )
                .child(div().truncate().text_color(p.text_2).child(label)),
        )
        .on_mouse_down(MouseButton::Right, move |event, w, cx| {
            menu.update(cx, |m, cx| m.source_menu(index, event.position, w, cx))
        })
        .on_click(move |_, w, cx| pick.update(cx, |m, cx| m.source_pick(index, w, cx)))
}
