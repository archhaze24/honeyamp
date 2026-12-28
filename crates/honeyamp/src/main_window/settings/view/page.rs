use super::super::page::Step;
use super::*;
use honeyamp_core::net::account::SavedStatus;

fn state_label(enabled: bool) -> &'static str {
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

    pub(super) fn permissions_row(
        &self,
        index: usize,
        manifest: &honeyamp_plugins::Manifest,
        bundled: bool,
        focused: bool,
    ) -> Div {
        let label = if bundled { "settings-permissions" } else { "plugins-permissions-details" };
        let target = self
            .step_target(index, focused, false)
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(bold().child(tr(label)))
                    .child(small().truncate().child(review::permission_summary(manifest, bundled))),
            )
            .when(!self.controller && !self.state.has_path_picker(), |line| line.child(key_hint("p")))
            .child(icon(Icon::ChevronRight, 14., rgb(DIM)));
        div().mt(px(if index == 0 { 0. } else { 14. })).child(target)
    }

    fn step_target(&self, index: usize, focused: bool, primary: bool) -> Stateful<Div> {
        self.click("plugin-step", index, Event::Activate(index))
            .w_full()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(if primary { self.palette.accent_wash(0.22) } else { white(0.085) })
            .bg(if primary { self.palette.accent_wash(0.09) } else { white(0.043) })
            .when(focused, |line| line.child(self.effects.marker_in_pane(px(11.), true)))
    }

    pub(super) fn page_step(&self, index: usize, step: Step, focused: bool) -> Div {
        let Some(entry) = self.state.rows.page_entry(self.section) else { return div() };
        let id = &entry.manifest.id;
        let account = self.state.rows.account(id);
        let pending = self.state.account_jobs.contains_key(id) || self.state.signing_out(entry.digest);
        let primary = index == 0;
        let connected = self.state.rows.sources.iter().any(|s| s.id == entry.source);
        let info = match step {
            Step::Network => tr("plugins-source-offline"),
            Step::SignIn if account.is_none() && !pending => tr("plugins-account-check"),
            Step::SignIn if matches!(account, Some(Ok(SavedStatus::NeedsClient))) => tr("plugins-registration-info"),
            Step::SignIn if entry.manifest.session_fields().is_some() => tr("plugins-form-info"),
            Step::SignIn if entry.manifest.account.as_ref().is_some_and(|a| a.device_code_url.is_some()) => {
                tr("plugins-code-info")
            }
            Step::SignIn => tr("plugins-browser-info"),
            Step::Open => tr("plugins-open-info"),
            Step::Enable => tr("plugins-enable-info"),
            Step::FindUpdate if connected => tr("plugins-revoked-info"),
            Step::FindUpdate => tr("plugins-disconnected-info"),
            _ => "",
        };
        let label = match step {
            Step::SignIn if pending => "plugins-busy",
            Step::SignIn if account.is_none() => "card-checking",
            Step::SignIn if account.is_some_and(Result::is_err) => "playlist-retry",
            Step::SignIn => "plugins-login",
            Step::Network => "settings-enabled",
            Step::SignOut => "plugins-logout",
            Step::Open => "plugins-open-service",
            Step::Enable => "plugins-enable",
            Step::FindUpdate if self.state.rows.update_target(id, &entry.source).0 == super::PluginTab::Catalog => {
                "settings-catalog"
            }
            Step::FindUpdate => "settings-sources",
            Step::Details => return self.permissions_row(index, &entry.manifest, false, focused),
            Step::Disable => "plugins-disable",
            Step::Rollback => "plugins-rollback",
            Step::Uninstall => "plugins-remove",
        };
        let target = self.step_target(index, focused, primary);
        let target = if primary {
            let status = match step {
                Step::SignIn => tr("plugins-account-title"),
                Step::Network => tr("plugins-login"),
                Step::Open if self.state.rows.displayed_account(id) == Some(SavedStatus::SignedIn) => {
                    tr("plugins-signed-in")
                }
                Step::Open => tr("plugins-music-source"),
                _ => state_label(false),
            };
            let info = if let Step::SignIn = step
                && let Some(Err(message)) = account
            {
                message.as_str()
            } else {
                info
            };
            target
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(bold().child(status))
                        .child(small().child(info.to_owned())),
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
                )
        } else {
            target
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().child(tr(label)))
                        .when(step == Step::Network, |text| text.child(small().child(tr("settings-offline"))))
                        .when(step == Step::SignOut, |text| {
                            let busy = self.effects.value(format!("sign-out-{id}"), pending || account.is_none());
                            let note = if busy < 0.5 { "plugins-signed-in" } else { "plugins-busy" };
                            text.child(small().opacity(0.65 + 0.35 * (2.0 * busy - 1.0).abs()).child(tr(note)))
                        }),
                )
                .child(icon(Icon::ChevronRight, 14., rgb(DIM)))
        };
        div().mt(px(if index == 0 { 0. } else { 6. })).child(target)
    }
}
