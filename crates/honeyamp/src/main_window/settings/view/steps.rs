use super::super::page::Step;
use super::*;
use honeyamp_core::net::account::SavedStatus;
use honeyamp_plugins::registry::Installed;

#[derive(Default)]
pub(in super::super) struct AccountMotion {
    heading: std::cell::RefCell<Heading>,
    height: Rc<Cell<gpui::Pixels>>,
    login: Rc<Cell<gpui::Pixels>>,
    open: Rc<Cell<gpui::Pixels>>,
    network: Rc<Cell<gpui::Pixels>>,
    sign_out: Rc<Cell<gpui::Pixels>>,
}

#[derive(Clone, PartialEq, Eq)]
struct Caption {
    status: &'static str,
    info: String,
    label: &'static str,
}

#[derive(Default)]
struct Heading {
    displayed: Option<Caption>,
    side: bool,
}

impl Heading {
    // Change the words only at the dimmest point. A second answer can
    // replace an unseen one or reverse the fade back to the same words.
    fn show(&mut self, next: Caption, amount: f32) -> (Caption, f32) {
        let side = amount >= 0.5;
        if self.side != side {
            self.side = side;
            self.displayed = None;
        }
        (self.displayed.get_or_insert(next).clone(), (2. * amount - 1.).abs())
    }

    fn destination(&self, next: &Caption) -> bool {
        self.side ^ self.displayed.as_ref().is_some_and(|shown| shown != next)
    }
}

fn primary_step(step: Step, index: Option<usize>) -> bool {
    match index {
        Some(0) => step != Step::Details,
        None => step == Step::SignIn,
        _ => false,
    }
}

impl View<'_> {
    pub(super) fn permissions_row(
        &self,
        index: usize,
        manifest: &honeyamp_plugins::Manifest,
        bundled: bool,
        focused: bool,
    ) -> Div {
        let label = if bundled { "settings-permissions" } else { "plugins-permissions-details" };
        let target = self
            .step_target(Some(index), Step::Details, focused)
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
        div().mt(px(self.step_gap(index))).child(target)
    }

    fn step_target(&self, index: Option<usize>, step: Step, focused: bool) -> Stateful<Div> {
        let primary = primary_step(step, index);
        let target = match index {
            Some(index) => self.click("plugin-step", index, Event::Activate(index)),
            None => row().id(("departing-step", step as u32)),
        };
        target
            .w_full()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(if primary { self.palette.accent_wash(0.22) } else { white(0.085) })
            .bg(if primary { self.palette.accent_wash(0.09) } else { white(0.043) })
            .when(focused, |line| line.child(self.effects.marker_in_pane(px(11.), true)))
    }

    fn has_open_action(&self) -> bool {
        self.visible.iter().take(2).any(|s| *s == Item::Step(Step::Open))
    }

    pub(super) fn step_gap(&self, index: usize) -> f32 {
        // A standalone login row already includes this space in its height.
        if index == 0 || (index == 1 && self.has_login_row() && !self.has_open_action()) { 0. } else { 14. }
    }

    fn has_login_row(&self) -> bool {
        matches!(self.visible.first(), Some(Item::Step(Step::SignIn | Step::Network)))
    }

    // Without a music source, Sign in disappears entirely after login.
    // The following row can be a setting, not necessarily another action.
    pub(super) fn standalone_login(&self, line: Div) -> Div {
        if self.searching || self.has_open_action() {
            return line;
        }
        let Some(entry) = self.state.rows.page_entry(self.section) else { return line };
        if !entry.enabled || !entry.manifest.has_account() {
            return line;
        }
        let login = self.has_login_row();
        let amount = 1. - self.effects.visibility(&format!("login-{}", self.section), !login);
        let height = &self.account_motion.login;
        // Keep the focus target still while the rows under it move.
        if login {
            // The first frame has no height. Its marker is outside the clip.
            if amount < 1. && self.focused(Focus::Row) && self.state.index == 0 {
                self.effects.keep_target();
            }
            return reveal_from_top(height, amount, line.flex_none(), 14.);
        }
        if amount > 0. {
            let ghost = self.render_step(entry, None, Step::SignIn, false);
            return column().flex_none().child(reveal_from_top(height, amount, ghost.flex_none(), 14.)).child(line);
        }
        line
    }

    pub(super) fn page_step(&self, index: usize, step: Step, focused: bool) -> Div {
        let Some(entry) = self.state.rows.page_entry(self.section) else { return div() };
        let mut line = self.render_step(entry, Some(index), step, focused);
        if !entry.enabled || !entry.manifest.has_account() {
            return line;
        }
        let motion = self.account_motion;
        let service_heading = index == 0 && self.has_open_action();
        for (slot, height, anchor) in [
            (Step::Open, &motion.open, service_heading),
            (Step::Network, &motion.network, service_heading),
            (Step::SignOut, &motion.sign_out, step == Step::Details),
        ] {
            let present = index > 0 && step == slot;
            if !anchor && !present {
                continue;
            }
            let shown = self.visible[1..].contains(&Item::Step(slot));
            // Open service trades places with Sign out. Run both heights on
            // the same curve so the controls beneath them never bounce.
            let key = format!("slot-{}-{slot:?}", self.section);
            let amount = if slot == Step::Open {
                1. - self.effects.visibility(&key, !shown)
            } else {
                self.effects.visibility(&key, shown)
            };
            if present {
                if focused && amount < 1. {
                    self.effects.keep_target();
                }
                line = reveal(height, amount, line.flex_none(), 0.);
            } else if !shown && amount > 0. {
                // Keep one list child per live keyboard index. A closing
                // row below its neighbour is paint only and has no handler.
                let ghost = self.render_step(entry, None, slot, false);
                line = column().flex_none().child(line).child(reveal(height, amount, ghost.flex_none(), 0.));
            }
        }
        line
    }

    fn heading(&self, id: &str, next: Caption, account: bool) -> Div {
        let (caption, opacity) = if account {
            let mut heading = self.account_motion.heading.borrow_mut();
            let amount = self.effects.visibility(&format!("heading-{id}"), heading.destination(&next));
            heading.show(next, amount)
        } else {
            (next, 1.)
        };
        let content = row()
            .w_full()
            .flex_none()
            .gap(px(10.))
            .opacity(opacity)
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(bold().child(caption.status))
                    .child(small().child(caption.info)),
            )
            .child(
                bold()
                    .px(px(12.))
                    .py(px(8.))
                    .text_size(px(12.))
                    .rounded(px(8.))
                    .bg(self.palette.accent)
                    .text_color(self.palette.ink)
                    .child(caption.label),
            );
        if !account || self.reduced {
            return content;
        }

        // At narrow widths the sign-in instructions take an extra line.
        // Measure at the natural height. Clip the text, never the focus ring.
        let height = self.account_motion.height.clone();
        let measured = height.get();
        column()
            .flex_1()
            .min_w_0()
            .justify_center()
            .when(measured > px(0.), |area| {
                area.overflow_hidden().h(px(self.effects.reflow(format!("heading-height-{id}"), measured.into())))
            })
            .child(content)
            .on_children_prepainted(move |children, window, _| {
                if let Some(bounds) = children.first()
                    && height.replace(bounds.size.height) != bounds.size.height
                {
                    window.request_animation_frame();
                }
            })
    }

    fn render_step(&self, entry: &Installed, index: Option<usize>, step: Step, focused: bool) -> Div {
        let id = &entry.manifest.id;
        let account = self.state.rows.account(id);
        let pending = self.state.account_jobs.contains_key(id) || self.state.signing_out(entry.digest);
        let primary = primary_step(step, index);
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
            Step::Details => {
                return index.map_or_else(div, |i| self.permissions_row(i, &entry.manifest, false, focused));
            }
            Step::Disable => "plugins-disable",
            Step::Rollback => "plugins-rollback",
            Step::Uninstall => "plugins-remove",
        };
        let target = self.step_target(index, step, focused);
        let target = if primary {
            let status = match step {
                Step::SignIn => tr("plugins-account-title"),
                Step::Network => tr("plugins-login"),
                Step::Open if self.state.rows.displayed_account(id) == Some(SavedStatus::SignedIn) => {
                    tr("plugins-signed-in")
                }
                Step::Open => tr("plugins-music-source"),
                _ => page::state_label(false),
            };
            let info = if let Step::SignIn = step
                && let Some(Err(message)) = account
            {
                message.as_str()
            } else {
                info
            };
            let next = Caption { status, info: info.to_owned(), label: tr(label) };
            let next = if index.is_none() {
                self.account_motion.heading.borrow().displayed.clone().unwrap_or(next)
            } else {
                next
            };
            target.child(self.heading(id, next, entry.manifest.has_account() && entry.enabled))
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
                            let busy = self
                                .effects
                                .value(format!("sign-out-{id}"), index.is_none() || pending || account.is_none());
                            let note = if busy < 0.5 { "plugins-signed-in" } else { "plugins-busy" };
                            text.child(small().opacity((2.0 * busy - 1.0).abs()).child(tr(note)))
                        }),
                )
                .child(icon(Icon::ChevronRight, 14., rgb(DIM)))
        };
        div().pt(px(if primary { 0. } else { 6. })).child(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caption(label: &'static str) -> Caption {
        Caption { status: "Account", info: String::new(), label }
    }

    #[test]
    fn fast_replies_replace_only_unseen_account_labels() {
        let mut heading = Heading::default();
        assert_eq!(heading.show(caption("Checking"), 0.).0.label, "Checking");
        assert!(heading.destination(&caption("Sign in")));
        assert_eq!(heading.show(caption("Sign in"), 0.3).0.label, "Checking");
        assert!(!heading.destination(&caption("Checking")));
        assert_eq!(heading.show(caption("Checking"), 0.1).0.label, "Checking");

        assert!(heading.destination(&caption("Retry")));
        assert_eq!(heading.show(caption("Retry"), 0.5).1, 0.);
        assert_eq!(heading.show(caption("Retry"), 0.8).0.label, "Retry");
        assert!(!heading.destination(&caption("Sign in")));
        assert_eq!(heading.show(caption("Sign in"), 0.7).0.label, "Retry");
        assert!(heading.destination(&caption("Retry")));
        assert_eq!(heading.show(caption("Retry"), 1.).1, 1.);
    }

    #[test]
    fn reduced_motion_shows_the_new_label_and_message_on_the_same_frame() {
        let mut heading = Heading::default();
        for message in ["Checking", "Locked", "Offline", "Checking"] {
            let mut next = caption("Sign in");
            next.info = message.into();
            let amount = f32::from(heading.destination(&next));
            let (shown, opacity) = heading.show(next, amount);
            assert_eq!(shown.info, message);
            assert_eq!(opacity, 1.);
        }
    }
}
