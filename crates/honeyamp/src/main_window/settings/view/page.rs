use super::*;

pub(super) fn state_label(enabled: bool) -> &'static str {
    tr(if enabled { "settings-plugin-enabled" } else { "settings-plugin-disabled" })
}

impl View<'_> {
    fn status(&self, id: &str, enabled: bool) -> Div {
        let on = self.effects.value(format!("installed-{id}"), enabled);
        row()
            .flex_none()
            .gap(px(7.))
            .child(div().size(px(7.)).rounded_full().bg(mix(white(0.26), self.palette.accent, on)))
            .child(small().text_color(mix(rgb(DIM), self.palette.accent_soft, on)).child(state_label(enabled)))
    }

    pub(super) fn page_title(&self, heading: String) -> Div {
        let detail = !self.searching && (self.section.starts_with("plugin:") || PLUGINS.contains(&self.section));
        let plugins = !self.searching && self.section == "plugins";
        let installed = self.state.rows.page_entry(self.section).filter(|_| detail);
        let mut title = column();
        if detail || (self.section == "network" && !self.state.history.is_empty() && !self.searching) {
            title = title.child(
                row().mb(px(6.)).child(
                    self.click("settings-back", 0, Event::Back)
                        .gap(px(4.))
                        .px(px(5.))
                        .py(px(3.))
                        .text_size(px(12.))
                        .text_color(self.palette.accent_soft)
                        .child("‹")
                        .child(tr("platform-back")),
                ),
            );
        }
        let line = row()
            .gap(px(9.))
            .flex_wrap()
            .child(
                bold().min_w_0().text_size(px(if self.narrow { 22. } else { 26. })).line_height(px(32.)).child(heading),
            )
            .when_some(installed, |line, p| line.child(small().child(p.manifest.version.to_string())))
            .child(div().flex_1())
            .when_some(installed, |line, p| line.child(self.status(&p.manifest.id, p.enabled)))
            .when(self.searching, |line| line.child(self.visible.len().to_string()))
            .when(plugins, |line| {
                let focused = self.focused(Focus::Row) && self.visible.get(self.state.index) == Some(&Item::AddPlugin);
                line.child(self.button("install-file", 0, Event::InstallFile, focused).child(tr("plugins-add")))
            });
        title.child(line).when_some(installed, |title, p| {
            let source = match p.source.as_str() {
                "local" => tr("plugins-local"),
                honeyamp_plugins::registry::OFFICIAL_ID => tr("plugins-official-name"),
                _ => &p.source,
            };
            title
                .child(
                    row()
                        .flex_wrap()
                        .mt(px(3.))
                        .gap(px(6.))
                        .children(self.author(&p.manifest, super::Author::Page))
                        .when(p.manifest.author.is_some(), |line| line.child(small().child("·")))
                        .child(small().truncate().child(source.to_owned())),
                )
                .children(
                    super::super::rows::provider_warnings(&p.manifest)
                        .map(|warning| small().mt(px(6.)).text_color(self.palette.accent_soft).child(warning)),
                )
        })
    }

    pub(super) fn plugin_tile(&self, index: usize, item: Item, focused: bool) -> Div {
        let (manifest, enabled, summary) = match item {
            Item::Plugin(i) => {
                let p = &self.state.rows.installed[i];
                let info = row()
                    .min_w_0()
                    .gap(px(6.))
                    .flex_wrap()
                    .children(self.author(&p.manifest, super::Author::Row(index)))
                    .when(p.manifest.author.is_some(), |r| r.child(small().child("·")))
                    .child(small().child(p.manifest.version.to_string()));
                (&p.manifest, p.enabled, info)
            }
            Item::Bundled(i) => {
                let Some(field) = self.state.rows.get(Item::Permission(i)) else { return div() };
                (honeyamp_core::net::bundled_provider(i == 1), field.checked(), small().child(field.info.clone()))
            }
            _ => return div(),
        };
        let bundled = item == Item::Bundled(0);
        let name = match item {
            Item::Bundled(i) => self.state.rows.title(PLUGINS[i]),
            _ => manifest.translated_name(honeyamp_i18n::locale()).to_owned(),
        };
        let tile = self
            .click("settings-package", index, Event::Activate(index))
            .w_full()
            .gap(px(9.))
            .mt(px(6.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(white(0.043))
            .border_1()
            .border_color(white(0.085))
            .when(focused, |line| line.child(self.effects.marker_in_pane(px(11.), true)))
            .child(column().flex_1().min_w_0().gap(px(3.)).child(bold().truncate().child(name)).child(summary))
            .child(self.status(&manifest.id, enabled))
            .child(icon(Icon::ChevronRight, 14., rgb(DIM)));
        div()
            .when(bundled, |block| {
                block.child(small().font_weight(FontWeight::SEMIBOLD).mt(px(16.)).child(tr("settings-built-ins")))
            })
            .child(tile)
    }

    pub(super) fn bundled_access(&self, index: usize, provider: usize, field: &Field, focused: bool) -> Div {
        let manifest = honeyamp_core::net::bundled_provider(provider == 1);
        let label = if field.checked() { "plugins-disable" } else { "plugins-enable" };
        let details = row()
            .flex_wrap()
            .gap(px(5.))
            .children(self.author(manifest, super::Author::Page))
            .child(small().child(format!("· {} · {}", tr("settings-bundled"), manifest.version)));
        column().gap(px(12.)).child(details).child(
            self.click("settings-access", index, Event::Activate(index))
                .gap(px(10.))
                .w_full()
                .p(px(12.))
                .rounded(px(12.))
                .border_1()
                .border_color(self.palette.accent_wash(0.22))
                .bg(self.palette.accent_wash(0.09))
                .when(focused, |line| line.child(self.effects.marker_in_pane(px(11.), true)))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(bold().child(state_label(field.checked())))
                        .child(small().child(field.info.clone())),
                )
                .child(
                    bold()
                        .px(px(12.))
                        .py(px(8.))
                        .text_size(px(12.))
                        .rounded(px(8.))
                        .bg(self.palette.accent)
                        .text_color(self.palette.ink)
                        .child(tr(label)),
                ),
        )
    }
}
