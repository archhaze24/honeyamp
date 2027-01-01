//! Show the permissions before the account choice and package metadata.
use honeyamp_plugins::{Manifest, Permission, Runtime, manifest::EventTopic};

use super::*;
use crate::main_window::settings::{Review, plugins::sign_in_effect};

fn purpose(manifest: &Manifest) -> String {
    if let Some(description) = &manifest.description {
        return description.clone();
    }
    let labels: Vec<_> = manifest
        .provides
        .keys()
        .filter_map(|id| super::super::rows::provider_labels(id).map(|(name, _)| name))
        .collect();
    if labels.is_empty() {
        manifest
            .actions
            .iter()
            .take(3)
            .map(|(key, a)| manifest.translated_action(honeyamp_i18n::locale(), key, &a.label))
            .collect::<Vec<_>>()
            .join(" · ")
    } else {
        labels.join(" · ")
    }
}

#[derive(Default)]
struct Access {
    new: Vec<String>,
    new_events: Vec<EventTopic>,
    events: Vec<EventTopic>,
    player: Vec<String>,
    library: Vec<String>,
    network: Vec<String>,
    web: Vec<String>,
    redirects: Vec<String>,
    links: Vec<String>,
    account_changed: bool,
    radio_added: bool,
}

fn event_name(topic: EventTopic) -> &'static str {
    tr(match topic {
        EventTopic::Player => "settings-section-playback",
        EventTopic::Library => "settings-section-library",
        EventTopic::Playlists => "settings-playlists",
    })
}

fn event_label(topic: EventTopic) -> String {
    tr(match topic {
        EventTopic::Player => "plugins-player-events",
        EventTopic::Library => "plugins-library-events",
        EventTopic::Playlists => "plugins-playlist-events",
    })
    .to_owned()
}

fn access(manifest: &Manifest, previous: Option<&Manifest>) -> Access {
    use Permission::*;
    let mut groups = Access::default();
    for permission in &manifest.permissions {
        let (group, label) = match permission {
            PlayerEvents => {
                // Compare what the host delivers, including the implicit player subscription.
                for topic in EventTopic::ALL.into_iter().filter(|&t| manifest.subscribes(t)) {
                    if previous.is_some_and(|p| !p.subscribes(topic)) {
                        groups.new_events.push(topic);
                    } else {
                        groups.events.push(topic);
                    }
                }
                continue;
            }
            PlayerRead => (&mut groups.player, tr("plugins-player-read").to_owned()),
            PlaybackControl => (&mut groups.player, tr("plugins-playback-control").to_owned()),
            Panel => (&mut groups.player, tr("plugins-panel").to_owned()),
            Input => (&mut groups.player, tr("plugins-input").to_owned()),
            Interface(name) => (&mut groups.player, format!("{} {name}", tr("plugins-interface"))),
            LibraryRead => (&mut groups.library, tr("plugins-library-read").to_owned()),
            HistoryRead => (&mut groups.library, tr("plugins-history-read").to_owned()),
            PlaylistRead => (&mut groups.library, tr("plugins-playlist-read").to_owned()),
            PlaylistWrite => (&mut groups.library, tr("plugins-playlist-write").to_owned()),
            Network(host) if manifest.permissions.contains(&WebRequest(host.clone())) => continue,
            WebRequest(host) => {
                if previous.is_some_and(|p| !p.permissions.contains(permission)) {
                    groups.new.push(format!("{} · {host}", tr("plugins-web-title")));
                }
                groups.web.push(host.clone());
                continue;
            }
            Session(_) | ReadSession => {
                if previous.is_some_and(|p| !p.permissions.contains(permission)) {
                    groups.new.push(
                        tr(if matches!(permission, ReadSession) { "plugins-web-read" } else { "plugins-web-session" })
                            .into(),
                    );
                }
                continue;
            }
            Network(host) => (&mut groups.network, host.clone()),
            AudioRedirect(parent) => (&mut groups.redirects, format!("*.{parent}")),
            OpenUrl(host) => (&mut groups.links, host.clone()),
            NativeCode => {
                if let Some(old) = previous.filter(|p| p.runtime != manifest.runtime) {
                    groups.new.push(format!("{} → {}", runtime_label(old.runtime), runtime_label(manifest.runtime)));
                }
                continue;
            }
        };
        if previous.is_some_and(|p| !p.permissions.contains(permission)) {
            groups.new.push(match permission {
                Network(host) => format!("{} {host}", tr("plugins-network")),
                AudioRedirect(_) => format!("{} {label}", tr("plugins-audio-redirect")),
                OpenUrl(host) => format!("{} {host}", tr("plugins-open-url")),
                _ => label,
            });
        } else {
            group.push(label);
        }
    }
    if let Some(account) = &manifest.account {
        let old = previous.and_then(|m| m.account.as_ref());
        groups.account_changed = previous.is_some()
            && old.is_none_or(|a| {
                a.api_host != account.api_host
                    || a.scope != account.scope
                    || a.authorization != account.authorization
                    || a.device_code_url != account.device_code_url
                    || a.token_url != account.token_url
                    || a.client_id != account.client_id
                    || a.port != account.port
                    || a.api_auth != account.api_auth
            });
        groups.radio_added = previous.is_some() && old.is_none_or(|a| !account.radio_post.is_subset(&a.radio_post));
    }
    for (id, action) in &manifest.actions {
        if let Some(key) = &action.start_when
            && manifest.settings.get(key).is_some_and(|s| s.default == true)
        {
            let label = manifest.translated_action(honeyamp_i18n::locale(), id, &action.label);
            groups.player.push(format!("{} · {label}", tr("plugins-autostart")));
        }
    }
    if manifest.permissions.is_empty() {
        groups.player.push(tr("plugins-none").into());
    }
    groups
}

pub(super) fn permission_summary(manifest: &Manifest, bundled: bool) -> String {
    let groups = access(manifest, None);
    let mut parts = Vec::new();
    if !bundled {
        parts.push(runtime_label(manifest.runtime).to_owned());
    }
    if !groups.web.is_empty() {
        parts.push(tr("plugins-web-title").to_owned());
        parts.push(groups.web.join(", "));
    }
    if !groups.network.is_empty() {
        parts.push(tr("settings-section-network").to_owned());
        parts.push(groups.network.join(", "));
    }
    if !groups.redirects.is_empty() {
        parts.push(format!("{} {}", tr("plugins-audio-redirect"), groups.redirects.join(", ")));
    }
    if !groups.events.is_empty() {
        parts.push(tr("plugins-events-title").to_owned());
        parts.push(groups.events.into_iter().map(event_name).collect::<Vec<_>>().join(", "));
    }
    parts.extend(groups.player);
    parts.extend(groups.library);
    if !groups.links.is_empty() {
        parts.push(format!("{} {}", tr("plugins-open-url"), groups.links.join(", ")));
    }
    parts.join(" · ")
}

pub(super) fn bundled_hosts(manifest: &Manifest) -> Option<Div> {
    let hosts = access(manifest, None).network;
    // The lyrics consent text already names its single host.
    (hosts.len() > 1).then(|| pills(hosts))
}

fn pills(items: impl IntoIterator<Item = String>) -> Div {
    row().flex_wrap().gap(px(5.)).children(items.into_iter().map(|text| {
        div()
            .min_w_0()
            .max_w_full()
            .text_size(px(12.))
            .line_height(px(17.))
            .rounded(px(6.))
            .px(px(7.))
            .py(px(2.))
            .bg(white(0.075))
            .child(text)
    }))
}

fn external_warning() -> Div {
    let red = rgb(0xff8989);
    row()
        .w_full()
        .items_start()
        .gap(px(9.))
        .rounded(px(10.))
        .border_1()
        .border_color(Rgba { a: 0.38, ..red })
        .bg(Rgba { a: 0.15, ..rgb(0xff4545) })
        .p(px(11.))
        .child(div().mt(px(1.)).flex_none().child(icon(Icon::Warning, 17., red)))
        .child(
            column()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(bold().text_color(rgb(0xffb3b3)).child(tr("plugins-external-trust")))
                .child(div().text_color(rgb(0xffe6e6)).child(tr("plugins-external-warning"))),
        )
}

impl View<'_> {
    pub(super) fn review(&self, review: &Review, dialog: &Dialog) -> Div {
        let manifest = &review.manifest;
        let installed = self.state.rows.installed.iter().find(|e| e.manifest.id == manifest.id);
        let old = installed.map(|e| &e.manifest);
        let source = if review.source == "local" {
            tr("plugins-local").to_owned()
        } else {
            format!("{} · {}", tr("plugins-source-signed"), review.source)
        };
        let version = if let Some(previous) = old.filter(|_| review.updating()) {
            format!("{} → {}", previous.version, manifest.version)
        } else {
            review.version()
        };
        let version =
            if review.shows_access() { format!("{version} · {}", runtime_label(manifest.runtime)) } else { version };
        let purpose = purpose(manifest);
        let accent = self.palette.accent_soft;
        let mut body = column()
            .flex_none()
            .gap(px(8.))
            .child(
                row()
                    .flex_wrap()
                    .gap(px(9.))
                    .child(
                        bold()
                            .min_w_0()
                            .text_size(px(21.))
                            .line_height(px(26.))
                            .child(manifest.translated_name(honeyamp_i18n::locale()).to_owned()),
                    )
                    .child(small().px(px(7.)).rounded(px(5.)).bg(white(0.07)).child(version)),
            )
            .when(review.shows_access() && manifest.runtime == Runtime::Native, |body| body.child(external_warning()))
            .when(!purpose.is_empty(), |body| body.child(small().child(purpose)))
            .child(row().flex_wrap().gap(px(12.)).children(self.author(manifest, super::Author::Dialog(dialog))).when(
                review.shows_access(),
                |line| {
                    line.child(
                        row()
                            .gap(px(5.))
                            .when(review.source == "local", |tag| {
                                tag.child(icon(Icon::Warning, 14., accent)).text_color(accent)
                            })
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(source),
                    )
                },
            ))
            .when(review.missing_source(), |body| body.child(bold().text_color(accent).child(tr("plugins-closed"))))
            .when(review.shows_access(), |body| {
                body.children(
                    super::super::rows::provider_warnings(manifest)
                        .map(|warning| bold().text_color(accent).child(warning)),
                )
            });
        let group = |symbol: &str, label: &'static str, content: Div, highlight: bool| {
            let stacked = self.viewport.0 < 545.;
            let amount = if label == "plugins-unchecked" {
                review.install_choice().map_or(0., |(key, checked)| 1.0 - self.effects.value(key, checked))
            } else {
                f32::from(highlight)
            };
            let color = mix(rgb(0xdcd9d6), accent, amount);
            div()
                .flex()
                .flex_none()
                .w_full()
                .gap(px(if stacked { 6. } else { 12. }))
                .when(stacked, |block| block.flex_col())
                .rounded(px(10.))
                .p(px(11.))
                .bg(mix(white(0.042), self.palette.accent_wash(0.11), amount))
                .child(
                    row()
                        .flex_none()
                        .items_start()
                        .gap(px(7.))
                        .when(!stacked, |head| head.w(px(136.)))
                        .child(section_icon(symbol, color))
                        .child(bold().min_w_0().text_color(color).child(tr(label))),
                )
                .child(content.min_w_0().when(!stacked, |content| content.flex_1()))
        };
        let list = |lines: Vec<String>| {
            column().gap(px(5.)).children(lines.into_iter().map(|line| {
                row()
                    .items_start()
                    .gap(px(8.))
                    .child(div().mt(px(7.)).size(px(4.)).flex_none().rounded_full().bg(white(0.6)))
                    .child(div().min_w_0().child(line))
            }))
        };
        if !review.shows_access() || review.updating() {
            let mut effects = Vec::new();
            if review.updating() {
                effects.push(tr("plugins-update-disabled").to_owned());
            } else if review.disabling() {
                effects.push(tr("plugins-stop-info").to_owned());
            } else if review.restoring() {
                effects.push(tr("plugins-rollback-info").to_owned());
            } else if review.removing() {
                effects.push(
                    tr(if installed.is_some_and(|p| p.rollback.is_some()) {
                        "plugins-removed"
                    } else {
                        "plugins-remove-single"
                    })
                    .to_owned(),
                );
                effects.push(
                    tr(if manifest.runtime == Runtime::Native {
                        "plugins-remove-native"
                    } else {
                        "plugins-remove-data"
                    })
                    .to_owned(),
                );
                if manifest.provides.contains_key("honeyamp.playlist-rules") {
                    effects.push(tr("plugins-remove-rules").to_owned());
                }
            }
            if let Some(info) =
                installed.filter(|entry| entry.enabled).and_then(|entry| sign_in_effect(&entry.manifest))
            {
                effects.push(info);
            }
            if review.account_update.is_some() {
                // Keep the checkbox stationary when the user changes their mind.
                let mut consequences = list(effects);
                if !review.affected.is_empty() {
                    consequences = consequences
                        .child(bold().child(tr("plugins-also-disabled")))
                        .child(list(review.affected.clone()));
                }
                body = body.child(group("plugins", "plugins-unchecked", consequences, !review.keep_account));
            } else if !effects.is_empty() {
                body = body.child(group("plugins", review.label(), list(effects), true));
            }
            if review.account_update.is_none() && !review.affected.is_empty() {
                body = body.child(group("plugins", "plugins-also-disabled", list(review.affected.clone()), true));
            }
        }
        if !review.shows_access() {
            return body;
        }
        let groups = access(manifest, old.filter(|_| review.updating()));
        let events = |topics: Vec<EventTopic>| list(topics.into_iter().map(event_label).collect());
        if !groups.new.is_empty() || !groups.new_events.is_empty() {
            let added = list(groups.new).when(!groups.new_events.is_empty(), |content| {
                content.child(bold().child(tr("plugins-events-title"))).child(events(groups.new_events))
            });
            body = body.child(group("modified", "plugins-new-access", added, true));
        }
        if !groups.web.is_empty() {
            let info = column().gap(px(6.)).child(div().child(tr("plugins-web-warning"))).child(pills(groups.web));
            body = body.child(group("network", "plugins-web-title", info, true));
        }
        if let Some(fields) = manifest.session_fields() {
            let raw = manifest.permissions.contains(&Permission::ReadSession);
            let destinations = fields.iter().map(|field| {
                row()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(small().min_w_0().child(field.label.clone()))
                    .child(bold().min_w_0().child(field.host.clone()))
            });
            let info = column()
                .gap(px(6.))
                .when(raw, |info| info.child(bold().text_color(accent).child(tr("plugins-web-read"))))
                .child(div().child(tr("plugins-web-session")))
                .children(destinations);
            body = body.child(group("account", "plugins-account-title", info, raw));
        }
        if let Some(account) = &manifest.account {
            let mut account_info = column().gap(px(4.)).child(bold().child(account.api_host.clone())).child(
                div().child(if account.scope.is_empty() {
                    tr("plugins-client-scope").to_owned()
                } else {
                    account.scope.clone()
                }),
            );
            if groups.account_changed {
                account_info = account_info.child(small().text_color(accent).child(tr("plugins-new-access")));
            }
            body = body.child(group("account", "plugins-account-title", account_info, groups.account_changed));
            if !account.radio_post.is_empty() {
                let info = column()
                    .gap(px(6.))
                    .when(groups.radio_added, |line| {
                        line.child(bold().text_color(accent).child(tr("plugins-new-access")))
                    })
                    .child(div().child(honeyamp_i18n::format(
                        "plugins-radio-post",
                        &[("host", account.api_host.as_str().into())],
                    )))
                    .child(pills(account.radio_post.iter().map(|path| format!("POST {path}"))));
                body = body.child(group("radio", "plugins-radio-title", info, groups.radio_added));
            }
        }
        if !groups.network.is_empty() {
            body = body.child(group("network", "plugins-network", pills(groups.network), false));
        }
        if !groups.redirects.is_empty() {
            body = body.child(group("redirects", "plugins-audio-redirect", pills(groups.redirects), false));
        }
        if !groups.links.is_empty() {
            body = body.child(group("links", "plugins-open-url", pills(groups.links), false));
        }
        if !groups.library.is_empty() {
            body = body.child(group("library", "settings-section-library", list(groups.library), false));
        }
        if !groups.events.is_empty() {
            body = body.child(group("radio", "plugins-events-title", events(groups.events), false));
        }
        if !groups.player.is_empty() {
            body = body.child(group("general", "settings-permissions", list(groups.player), false));
        }
        use honeyamp_plugins::manifest::ActionMode;
        let mut actions = manifest
            .actions
            .iter()
            .filter(|(_, action)| {
                manifest.session_fields().is_none()
                    || !matches!(action.mode, Some(ActionMode::Login | ActionMode::Logout))
            })
            .peekable();
        if actions.peek().is_some() {
            let labels =
                actions.map(|(key, a)| manifest.translated_action(honeyamp_i18n::locale(), key, &a.label).to_owned());
            body = body.child(group("playback", "plugins-actions", pills(labels), false));
        }
        body
    }

    pub(super) fn install_choice(&self, review: &Review, dialog: &Dialog) -> Option<Stateful<Div>> {
        let (label, enabled) = review.install_choice()?;
        let index = dialog.cancel() - 1;
        let checked = self.effects.value(label, enabled);
        Some(
            self.click("plugin-consent", 0, Event::Dialog(index))
                .flex_none()
                .w_full()
                .gap(px(10.))
                .p(px(9.))
                .rounded(px(9.))
                .bg(self.palette.accent_wash(0.06 + 0.08 * checked))
                .when(dialog.index == index, |line| line.child(self.effects.marker_with_radius(px(9.))))
                .child(
                    row()
                        .flex_none()
                        .justify_center()
                        .size(px(17.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(self.palette.accent_soft)
                        .child(div().opacity(checked).child("✓")),
                )
                .child(div().min_w_0().flex_1().child(tr(label))),
        )
    }

    pub(super) fn package_info(&self, review: &Review, dialog: &Dialog) -> Div {
        let mut body = column().flex_none().gap(px(3.)).pt(px(9.)).border_t_1().border_color(white(0.12));
        let m = &review.manifest;
        let mut lines = vec![m.id.clone()];
        lines.extend(m.license.iter().chain(&m.repository).chain(&m.author_link).cloned());
        if let Some(account) = &m.account {
            lines.extend([account.authorization.clone(), account.token_url.clone()]);
            lines.extend(account.device_code_url.iter().cloned());
        }
        let lines = lines.into_iter().map(|line| small().child(line));
        if !review.is_details() {
            return body
                .child(small().font_weight(FontWeight::SEMIBOLD).child(tr("plugins-package-title")))
                .children(lines);
        }

        let index = dialog.cancel() - 1;
        let amount = self.effects.disclosure(dialog.technical);
        let toggle =
            self.button("plugin-technical", index, Event::Dialog(index), dialog.index == index)
                .child(dialog.scroll.control(1))
                .child(icon(Icon::ChevronRight, 12., rgb(INK)).with_transformation(gpui::Transformation::rotate(
                    gpui::radians(std::f32::consts::FRAC_PI_2 * amount),
                )))
                .child(tr("plugins-technical"));

        // Measure the unclipped column even when collapsed. Long URLs can wrap
        // differently after the window is resized.
        let measured = dialog.technical_bounds.clone();
        let height = measured.get().map_or(0., |bounds| f32::from(bounds.size.height)) * amount;
        let motion = self.effects.clone();
        let focused = dialog.index == index;
        let details = column().relative().flex_none().w_full().pt(px(3.)).gap(px(3.)).children(lines).child(
            gpui::canvas(
                move |bounds, window, _| {
                    let previous = measured.replace(Some(bounds));
                    // The centered dialog moves as it expands. Carry the ring
                    // with the button without stopping a glide from another control.
                    if focused && let Some(previous) = previous {
                        motion.scroll_by(bounds.top() - previous.top());
                    }
                    if previous.map(|b| b.size.height) != Some(bounds.size.height) && amount > 0. {
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        body = body.gap_0().pb(px(4.)).child(row().child(toggle));
        body.child(column().flex_none().h(px(height)).overflow_hidden().opacity(amount).child(details))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EventTopic::{Library, Player, Playlists};

    fn listener() -> Manifest {
        Manifest::parse(
            br#"{
                "api":1, "id":"listener", "version":"1.0.0", "name":"Listener", "runtime":"wasm",
                "permissions":["player_events", "library_read", "playlist_read"]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn install_details_and_enable_show_each_requested_notification_once() {
        use crate::main_window::settings::plugins::Operation;
        use honeyamp_plugins::{Package, Registry};

        let mut manifest = listener();
        manifest.subscriptions.extend([Library, Playlists]);
        let package = Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap();
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        registry.install(&package, "local").unwrap();
        let entry = registry.get(&manifest.id).unwrap();
        assert!(!entry.enabled);
        for review in [
            Review::install(package, &[]),
            Review::installed(&entry, Operation::Details),
            Review::installed(&entry, Operation::Enable),
        ] {
            assert!(review.shows_access());
            let groups = access(&review.manifest, None);
            assert_eq!(groups.events, [Player, Library, Playlists]);
            assert!(groups.new_events.is_empty());
            assert_eq!(groups.library, [tr("plugins-library-read"), tr("plugins-playlist-read")]);
            let summary = permission_summary(&review.manifest, false);
            let descriptions = ["plugins-player-events", "plugins-library-events", "plugins-playlist-events"];
            for (topic, key) in groups.events.into_iter().zip(descriptions) {
                assert!(summary.contains(event_name(topic)));
                assert!(!summary.contains(topic.method()));
                assert_eq!(event_label(topic), tr(key));
            }
        }
    }

    #[test]
    fn reading_a_topic_does_not_subscribe_to_its_notifications() {
        let mut manifest = listener();
        assert_eq!(access(&manifest, None).events, [Player]);
        manifest.permissions.remove(&Permission::PlayerEvents);
        manifest.permissions.insert(Permission::PlayerRead);
        assert!(access(&manifest, None).events.is_empty());
        assert!(!permission_summary(&manifest, false).contains(tr("plugins-events-title")));
        assert_eq!(access(&listener(), Some(&manifest)).new_events, [Player]);
    }

    #[test]
    fn updates_highlight_only_new_subscriptions_even_when_read_access_is_unchanged() {
        let old = listener();
        let mut next = old.clone();
        next.subscriptions.extend([Player, Library]);
        let added = access(&next, Some(&old));
        assert!(added.new.is_empty());
        assert_eq!(added.new_events, [Library]);
        assert_eq!(added.events, [Player]);

        let mut changed = next.clone();
        changed.subscriptions = [Playlists].into();
        let replaced = access(&changed, Some(&next));
        assert_eq!(replaced.new_events, [Playlists]);
        assert_eq!(replaced.events, [Player]);
        assert!(access(&old, Some(&changed)).new_events.is_empty());
        assert!(access(&changed, Some(&changed)).new_events.is_empty());

        let mut both = next.clone();
        both.subscriptions.insert(Playlists);
        let extended = access(&both, Some(&next));
        assert_eq!(extended.events, [Player, Library]);
        assert_eq!(extended.new_events, [Playlists]);
    }

    #[test]
    fn review_uses_the_same_action_label_for_purpose_and_autostart() {
        let package = serde_json::json!({
            "api":1, "id":"example", "version":"1.0.0", "name":"Test", "runtime":"native",
            "permissions":["native_code"],
            "actions":{"run":{"mode":"service","label":"Run","description":"Run service","start_when":"auto"}},
            "settings":{"auto":{"kind":{"type":"bool"},"label":"Auto","description":"Start at launch","default":true}},
            "translations":{(honeyamp_i18n::locale()):{"actions":{"run":"Start service"}}}
        });
        let manifest = Manifest::parse(&serde_json::to_vec(&package).unwrap()).unwrap();
        assert_eq!(purpose(&manifest), "Start service");
        assert!(access(&manifest, None).player.iter().any(|label| label.ends_with("Start service")));
    }

    #[test]
    fn leaving_the_sandbox_is_listed_as_new_access() {
        let old = Manifest::parse(include_bytes!("../../../../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        let mut new = old.clone();
        new.runtime = Runtime::Native;
        new.permissions.insert(Permission::NativeCode);
        assert_eq!(access(&new, Some(&old)).new, [format!("{} → {}", tr("plugins-sandboxed"), tr("plugins-external"))]);
        assert!(access(&new, Some(&new)).new.is_empty());
    }

    #[test]
    fn new_radio_paths_and_changed_account_scope_are_distinct() {
        let mut old = Manifest::parse(include_bytes!("../../../../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        old.account = Some(
            serde_json::from_value(serde_json::json!({
                "authorization": "https://auth.example.org/authorize",
                "token_url": "https://auth.example.org/token",
                "api_host": "music.example.org",
                "scope": "read"
            }))
            .unwrap(),
        );
        let mut next = old.clone();
        next.account.as_mut().unwrap().radio_post.insert("/radio/play".to_owned());
        let groups = access(&next, Some(&old));
        assert!(groups.radio_added);
        assert!(!groups.account_changed);
        next.account.as_mut().unwrap().scope = "read write".into();
        assert!(access(&next, Some(&old)).account_changed);
        assert!(!access(&old, Some(&next)).radio_added);
    }

    #[test]
    fn updates_separate_new_domains_from_existing_access() {
        let mut old = Manifest::parse(include_bytes!("../../../../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        old.permissions.insert(Permission::Network("music.example.org".into()));
        let mut next = old.clone();
        next.permissions.insert(Permission::Network("images.example.org".into()));
        next.permissions.insert(Permission::HistoryRead);
        next.permissions.insert(Permission::AudioRedirect("cdn.example.org".into()));
        let groups = access(&next, Some(&old));
        assert_eq!(groups.new.len(), 3);
        assert!(groups.new.iter().any(|label| label.contains("*.cdn.example.org")));
        assert_eq!(access(&next, None).redirects, ["*.cdn.example.org"]);
        assert!(groups.new.iter().any(|label| label.contains("images.example.org")));
        assert_eq!(groups.network.len(), 1);
        assert!(groups.network[0].contains("music.example.org"));
        assert!(access(&next, None).new.is_empty());
    }
}
