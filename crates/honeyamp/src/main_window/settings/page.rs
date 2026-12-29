//! A plugin lives in the same pane as its settings. Keep the route back to
//! the result the listener opened, even if a directory refresh reorders it.

use super::{
    Action, Clock, Context, Focus, Item, MainWindow, PendingLogin, PluginTab, PreviousPage, Prompt, Review, Rows,
    SearchOrigin, Settings, TextInput, Window, plugins::Operation, rows::PLUGINS,
};
use gpui::AppContext;
use honeyamp_core::net::account::SavedStatus;
use honeyamp_i18n::tr;
use honeyamp_plugins::registry::Installed;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Step {
    Enable,
    FindUpdate,
    SignIn,
    Network,
    Open,
    Details,
    SignOut,
    Disable,
    Rollback,
    Uninstall,
}

pub(super) struct Origin {
    section: String,
    tab: PluginTab,
    query: String,
    search: Option<SearchOrigin>,
    position: SearchOrigin,
}

impl Rows {
    pub(super) fn page_entry(&self, section: &str) -> Option<&Installed> {
        let id = section.strip_prefix("plugin:")?;
        self.installed.iter().find(|p| p.manifest.id == id)
    }

    pub(super) fn page_items(&self, entry: &Installed) -> Vec<Item> {
        use Step::*;
        let id = &entry.manifest.id;
        let service =
            entry.manifest.provides.get("honeyamp.music-source").is_some_and(|v| v.major == 1 && v.pre.is_empty());
        let signed_in = self.displayed_account(id) == Some(SavedStatus::SignedIn);
        let mut items = Vec::new();
        if !entry.enabled {
            items.push(Item::Step(if self.unavailable.contains(id) { FindUpdate } else { Enable }));
        } else {
            let offline = self
                .get(Item::Scalar(honeyamp_core::config::Preference::Network))
                .is_some_and(|field| !field.checked());
            if entry.manifest.has_account() && !signed_in {
                items.push(Item::Step(if offline && entry.manifest.account.is_some() { Network } else { SignIn }));
            }
            if service {
                items.push(Item::Step(Open));
                if offline && (signed_in || entry.manifest.session_fields().is_some()) {
                    items.push(Item::Step(Network));
                }
            }
        }
        let section = format!("plugin:{id}");
        items.extend(self.fields.iter().filter(|f| f.category == section).map(|f| f.item));
        items.push(Item::Step(Details));
        if entry.enabled {
            if signed_in {
                items.push(Item::Step(SignOut));
            }
            items.push(Item::Step(Disable));
        }
        if entry.rollback.is_some() {
            items.push(Item::Step(Rollback));
        }
        items.push(Item::Step(Uninstall));
        items
    }
}

fn after_check(before: &[Item], after: &[Item], selected: usize) -> usize {
    // The first step is provisional until the keyring answers. A pending
    // Network step can remain in the list below Open service.
    if selected == 0 && matches!(before.first(), Some(Item::Step(Step::Network | Step::SignIn))) {
        return 0;
    }
    after.iter().position(|item| Some(item) == before.get(selected)).unwrap_or_default()
}

impl Settings {
    pub(in crate::main_window) fn close_for_service(&mut self, cx: &gpui::App) {
        self.prior = None;
        self.closing = Some(Clock::global(cx).now());
    }

    pub(super) fn refresh_steps(&mut self) {
        if self.history.is_empty() || !self.query.trim().is_empty() {
            return;
        }
        let visible = self.rows.visible(&self.section, "");
        if visible == self.visible {
            return;
        }
        self.index = after_check(&self.visible, &visible, self.index);
        self.visible = visible;
        if self.focus == Focus::Row {
            self.reveal();
        }
    }

    pub(super) fn menu_section(&self) -> &str {
        if self.section.starts_with("plugin:") || PLUGINS.contains(&self.section.as_str()) {
            "plugins"
        } else {
            &self.section
        }
    }

    // Only the visible half of an interrupted transition can become the new
    // outgoing page. The other half could be a selection never drawn at all.
    pub(super) fn navigate(&mut self, section: String, tab: PluginTab, query: String, direction: f32, cx: &gpui::App) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let phase = self.previous.as_ref().map_or(1., |old| old.progress(now));
        let mut restore = None;
        if clock.reduce_motion() {
            self.previous = None;
        } else if let Some(old) = &mut self.previous
            && phase < 0.
        {
            if old.section == section && old.tab == tab && old.query == query {
                restore = Some((std::mem::take(&mut old.scroll), std::mem::take(&mut old.account_motion)));
                old.start_offset = old.offset(phase);
                old.from = -phase;
                old.started = now;
                old.direction = direction;
            }
        } else {
            self.previous = Some(PreviousPage {
                section: std::mem::take(&mut self.section),
                query: std::mem::take(&mut self.query),
                tab: self.rows.plugin_tab,
                visible: std::mem::take(&mut self.visible),
                scroll: std::mem::take(&mut self.scroll),
                // The destination may select another row before this one fades out.
                motion: self.motion.snapshot(),
                account_motion: std::mem::take(&mut self.account_motion),
                direction,
                started: now,
                from: -phase,
                start_offset: self.previous.as_ref().map_or(0., |old| old.offset(phase)),
            });
        }
        self.hovered.set(None);
        self.section = section;
        self.query = query;
        self.rows.plugin_tab = tab;
        self.update_list();
        if let Some((scroll, account_motion)) = restore {
            self.scroll = scroll;
            self.account_motion = account_motion;
        } else if clock.reduce_motion() {
            self.account_motion = Default::default();
        }
    }

    pub(super) fn show_page(&mut self, section: String, cx: &mut Context<MainWindow>) {
        if self.section != section || self.before_search.is_some() {
            let origin = self.page_origin();
            self.enter_page(section, origin, cx);
        }
        self.select(0);
        self.check_account(cx);
    }

    pub(super) fn page_origin(&mut self) -> Origin {
        Origin {
            section: self.section.clone(),
            tab: self.rows.plugin_tab,
            query: self.query.clone(),
            search: self.before_search.take(),
            position: SearchOrigin {
                focus: self.focus,
                cursor: self.rows.cursor(&self.visible, self.index),
                index: self.index,
                scroll: self.scroll.clone(),
            },
        }
    }

    pub(super) fn enter_page(&mut self, section: String, origin: Origin, cx: &gpui::App) {
        let mut origin = origin;
        if origin.section == "plugins"
            && origin.tab == PluginTab::Installed
            && origin.query.is_empty()
            && let Some(id) = section.strip_prefix("plugin:")
            && self.rows.page_entry(&section).is_some()
        {
            // A file install has no selected package until it succeeds.
            origin.position.cursor = Some(super::RowKey::Plugin(id.to_owned()));
            origin.position.focus = Focus::Row;
        }
        self.history.push(origin);
        self.navigate(section, PluginTab::Installed, String::new(), 1., cx);
        self.sidebar.follow(self.section_index());
        self.motion.jump();
    }

    pub(super) fn back(&mut self, cx: Option<&gpui::App>) {
        while let Some(origin) = self.history.pop() {
            if !self.rows.sections.contains(&origin.section)
                && !PLUGINS.contains(&origin.section.as_str())
                && self.rows.page_entry(&origin.section).is_none()
            {
                continue;
            }
            if let Some(cx) = cx {
                self.navigate(origin.section, origin.tab, origin.query, -1., cx);
            } else {
                // A package disappeared while this page was open. Its old
                // row indices no longer refer to the displayed directory.
                self.previous = None;
                self.section = origin.section;
                self.query = origin.query;
                self.rows.plugin_tab = origin.tab;
                self.update_list();
            }
            self.before_search = origin.search;
            let from_network = matches!(origin.position.cursor, Some(super::RowKey::Fixed(Item::Step(Step::Network))));
            (self.focus, self.index, self.scroll) = origin.position.restore(
                &self.rows,
                &self.visible,
                self.section == "plugins" && self.query.trim().is_empty(),
            );
            if from_network && !self.visible.contains(&Item::Step(Step::Network)) {
                self.select(0);
            }
            self.sidebar.follow(self.section_index());
            self.motion.jump();
            return;
        }
    }

    pub(super) fn step(&mut self, step: Step, window: &mut Window, cx: &mut Context<MainWindow>) -> Option<Action> {
        let entry = self.rows.page_entry(&self.section)?;
        let id = &entry.manifest.id;
        let op = match step {
            Step::Details => Operation::Details,
            Step::Network => {
                self.show_page("network".into(), cx);
                if let Some(index) = self
                    .visible
                    .iter()
                    .position(|item| *item == Item::Scalar(honeyamp_core::config::Preference::Network))
                {
                    self.select(index);
                }
                return None;
            }
            Step::Open => {
                let source = (id.clone(), entry.digest);
                if crate::api::active_session(&source, cx).is_none() {
                    self.error = Some(tr("plugins-stream-unavailable").into());
                    return Some(Action::ReloadPlugins);
                }
                return Some(Action::OpenService(id.clone()));
            }
            Step::SignIn | Step::SignOut => return self.account_action(entry.manifest.id.clone(), step, window, cx),
            Step::Enable => Operation::Enable,
            Step::FindUpdate => {
                let (tab, target) = self.rows.update_target(id, &entry.source);
                self.history.clear();
                self.navigate("plugins".into(), tab, String::new(), -1., cx);
                if let Some(index) = self.visible.iter().position(|item| *item == target) {
                    self.select(index);
                } else {
                    self.focus = Focus::Sidebar;
                }
                self.motion.jump();
                return None;
            }
            Step::Disable => Operation::Disable,
            Step::Rollback => Operation::Rollback(entry.rollback.clone()?),
            Step::Uninstall => Operation::Uninstall,
        };
        let review = Review::installed(entry, op);
        self.review_plugin(review);
        None
    }

    fn account_action(
        &mut self,
        id: String,
        step: Step,
        window: &mut Window,
        cx: &mut Context<MainWindow>,
    ) -> Option<Action> {
        if self.account_jobs.contains_key(&id) {
            return None;
        }
        let entry = self.rows.page_entry(&self.section)?;
        let digest = entry.digest;
        let Ok(status) = self.rows.account(&id)? else {
            self.rows.recheck_account(&id);
            return Some(Action::ReloadPlugins);
        };
        let sign_in = step == Step::SignIn;
        // Use the same offline decision for Sign out here and in the command palette.
        if entry.manifest.session_fields().is_some() && (sign_in || !entry.manifest.provides_offline()) {
            return self.session_action(id, sign_in, window, cx);
        }
        if sign_in && *status == SavedStatus::NeedsClient {
            let prompt = Prompt::Client {
                id,
                digest,
                endpoint: entry.manifest.account.as_ref()?.token_url.clone(),
                secret: cx.new(|cx| TextInput::new_secret(window, cx)),
                login: Some(PendingLogin { action: None, close_settings: false }),
            };
            self.prompt(prompt, 0);
            self.edit_input("", window, cx);
        } else {
            self.start_account((id, digest), sign_in, cx);
        }
        None
    }

    pub(super) fn start_account(&mut self, source: crate::api::SourceId, sign_in: bool, cx: &mut Context<MainWindow>) {
        // Starting a job can synchronously refresh the main window.
        let handle = self.handle.clone();
        let session = self.rows.page_entry(&self.section).and_then(|entry| entry.session);
        let entity = cx.weak_entity();
        cx.defer(move |cx| {
            let Some(main) = entity.upgrade() else { return };
            if !main.read(cx).settings.as_ref().is_some_and(|s| {
                s.handle == handle
                    && s.closing.is_none()
                    && s.query.is_empty()
                    && s.rows
                        .page_entry(&s.section)
                        .is_some_and(|p| p.enabled && p.manifest.id == source.0 && p.digest == source.1)
            }) {
                return;
            }
            let result = if !sign_in && (session.is_none() || crate::api::active_session(&source, cx) != session) {
                Err(tr("plugins-stream-unavailable").into())
            } else {
                crate::api::start_account(&source, sign_in, cx)
            };
            let _ = entity.update(cx, |main, cx| {
                if let Some(view) = main.settings.as_mut().filter(|v| v.handle == handle) {
                    match result {
                        Ok(chip) => {
                            view.account_jobs.insert(source.0, chip);
                        }
                        Err(error) => view.error = Some(error),
                    }
                    cx.notify();
                }
            });
        });
    }
}

#[cfg(test)]
pub(super) fn web_music() -> Installed {
    Installed {
        manifest: honeyamp_plugins::Manifest::parse(include_bytes!(
            "../../../../honeyamp-plugin-sdk/examples/web_music.json"
        ))
        .unwrap(),
        digest: [3; 32],
        enabled: true,
        session: Some(5),
        settings: Default::default(),
        source: "example.store".into(),
        rollback: None,
        queue_predecessors: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::config::Config;

    #[test]
    fn steps_follow_grants_and_sessions_even_without_any_settings() {
        use Step::*;
        let mut config = Config::default();
        config.network.enabled = true;
        let mut rows = Rows::new(&config, Some([false; 2]), vec![]);
        let mut entry = web_music();
        let id = entry.manifest.id.clone();
        let key = format!("plugin:{id}");
        let steps = |items: &[Step]| items.iter().copied().map(Item::Step).collect::<Vec<_>>();
        rows.set_plugins(vec![entry.clone()]);
        assert!(!rows.sections.contains(&key));
        let guest = steps(&[SignIn, Open, Details, Disable, Uninstall]);
        assert_eq!(rows.visible(&key, ""), guest);
        rows.set_account(id.clone(), Ok(SavedStatus::SignedIn));
        rows.set_plugins(vec![entry.clone()]);
        let saved = steps(&[Open, Details, SignOut, Disable, Uninstall]);
        assert_eq!(rows.visible(&key, ""), saved);
        assert_eq!(after_check(&guest, &saved, 0), 0);
        assert_eq!(after_check(&guest, &saved, 2), 1);
        assert_eq!(after_check(&saved, &guest, 2), 0);

        entry.session = Some(6);
        rows.set_plugins(vec![entry.clone()]);
        assert_eq!(rows.visible(&key, ""), guest);
        rows.set_account(id.clone(), Ok(SavedStatus::SignedIn));
        entry.digest = [4; 32];
        rows.set_plugins(vec![entry.clone()]);
        assert!(rows.account(&id).is_none());
        entry.enabled = false;
        rows.set_plugins(vec![entry]);
        assert_eq!(rows.visible(&key, ""), steps(&[Enable, Details, Uninstall]));
        rows.unavailable.insert(id);
        assert_eq!(rows.visible(&key, ""), steps(&[FindUpdate, Details, Uninstall]));
    }

    #[test]
    fn failed_reload_offers_retry_again_and_leaves_other_accounts_alone() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        rows.set_account("first".into(), Ok(SavedStatus::SignedIn));
        rows.set_account("second".into(), Ok(SavedStatus::SignedOut));
        for error in ["offline", "still offline"] {
            rows.recheck_account("first");
            assert!(rows.account("first").is_none());
            rows.fail_account_checks(error);
            assert_eq!(rows.account("first"), Some(&Err(error.to_owned())));
            assert_eq!(rows.displayed_account("first"), None);
            assert_eq!(rows.account("second"), Some(&Ok(SavedStatus::SignedOut)));
        }
    }

    #[test]
    fn rechecking_the_keyring_preserves_the_page_but_blocks_account_actions() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let mut entry = web_music();
        let id = entry.manifest.id.clone();
        let key = format!("plugin:{id}");
        rows.set_plugins(vec![entry.clone()]);
        for status in [SavedStatus::SignedIn, SavedStatus::SignedOut] {
            rows.set_account(id.clone(), Ok(status));
            let steps = rows.visible(&key, "");
            rows.recheck_account(&id);
            rows.recheck_account(&id);
            entry.session = entry.session.map(|s| s + 1);
            rows.set_plugins(vec![entry.clone()]);
            assert_eq!(rows.visible(&key, ""), steps);
            assert_eq!(rows.displayed_account(&id), Some(status));
            assert!(rows.account(&id).is_none());
        }
        rows.set_account(id.clone(), Err("unavailable".into()));
        assert_eq!(rows.displayed_account(&id), None);
        assert!(rows.account(&id).is_some_and(Result::is_err));
        rows.set_account(id.clone(), Ok(SavedStatus::SignedIn));
        rows.recheck_account(&id);
        entry.digest = [4; 32];
        rows.set_plugins(vec![entry]);
        assert_eq!(rows.displayed_account(&id), None);
    }

    #[test]
    fn a_late_credential_read_keeps_open_service_first_without_stealing_focus() {
        use Step::*;
        let pending = [Item::Step(Network), Item::Step(Open), Item::Step(Details)];
        let saved = [Item::Step(Open), Item::Step(Network), Item::Step(Details), Item::Step(SignOut)];
        assert_eq!(after_check(&pending, &saved, 0), 0);
        assert_eq!(after_check(&pending, &saved, 1), 0);
        assert_eq!(after_check(&pending, &saved, 2), 2);
    }

    #[test]
    fn track_and_station_interfaces_never_offer_independent_provider_choices() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let mut entry = web_music();
        for interface in ["honeyamp.playback", "honeyamp.radio", "honeyamp.playback-events"] {
            entry.manifest.provides.insert(interface.into(), "1.0.0".parse().unwrap());
            rows.selections.insert(interface.into(), entry.manifest.id.clone());
        }
        rows.set_plugins(vec![entry]);
        assert_eq!(rows.visible("plugins", "").into_iter().filter(|item| matches!(item, Item::Provider(_))).count(), 1);
        assert_eq!(rows.get(Item::Provider(0)).unwrap().name.as_ref(), tr("plugins-music-source"));
        rows.set_plugins(vec![]);
        assert!(rows.get(Item::Provider(0)).is_none());
    }

    #[test]
    fn only_a_stable_music_source_gets_an_open_button() {
        let rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let mut entry = web_music();
        entry.manifest.provides.remove("honeyamp.playback");
        assert!(rows.page_items(&entry).contains(&Item::Step(Step::Open)));
        for version in ["1.0.0-beta.1", "2.0.0"] {
            entry.manifest.provides.insert("honeyamp.music-source".into(), version.parse().unwrap());
            assert!(!rows.page_items(&entry).contains(&Item::Step(Step::Open)));
        }
        entry.manifest.provides.clear();
        assert!(!rows.page_items(&entry).contains(&Item::Step(Step::Open)));
    }
}
