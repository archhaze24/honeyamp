//! The `:` command palette's logic, shared by the main window and the search popup
//! (where a `:` typed first turns the popup into the palette): the suggestions from the
//! core with the keys bound to each and the current value of what each changes, the
//! commands run before, the completion Tab and the arrows walk through, and what
//! Return takes. [`honeyamp_ui::command_palette`] draws it.
//!
//! The current values come from the state the player publishes, the same the toasts
//! speak of: the backend [publishes](publish_state) it as a global, which an open
//! palette observes to stay live.
//!
//! The same palette looks up the keys (`?`, [`Palette::keys`]): its rows are then the
//! commands bound to keys, found by what is typed or by a key pressed
//! ([`key_sheet::key_rows`]).
//!
//! Both modes rank what fits by how well it matches, then by how often and how lately
//! it was run from a palette ([`CommandUsage`], kept by the player in the user data): a
//! command used a lot is lifted among those that match alike, and with nothing typed
//! the commands run most come first.

mod dig;
use std::collections::HashMap;
use std::time::SystemTime;

use gpui::{App, AppContext, Entity, Global, SharedString};
use honeyamp_core::command::{
    self, Animation, Command, CommandUsage, EXACT_MATCH, FrameRate, FrameRates, Suggestion, SuggestionKind, Switch,
};
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeySequence, KeyStroke};
use honeyamp_ui::command_palette::{PaletteContent, PaletteHint, PaletteMode, PaletteScroll, Suggestion as Item};

use crate::api::external::{self, DeviceCommands};
use crate::app;
use crate::dispatch::{self, Action, Origin, Outcome};
use crate::main_window::Watched;
use crate::main_window::feedback::{output_delay, seconds};
use crate::main_window::grid_keys::{GridKeys, GridShortcut};
use crate::main_window::key_sheet::{self, KeyAction, KeyLayer, KeyRow, ReadKey, keys_text, usage_lift};
use crate::platform::login::{self, LoginState};
use crate::player;

/// Limit dynamic argument lists without dropping commands added by the player.
const ARGUMENT_LIMIT: usize = 120;
/// The most keys shown for a suggestion or a row of the keys mode.
const KEYS_SHOWN: usize = 2;
const ROW_KEYS_SHOWN: usize = 3;
/// The most commands run before that an empty palette lists first, with their
/// arguments (`volume 30`).
const RECENT_SHOWN: usize = 5;

/// The state the player published last, for the current values in the palette.
#[derive(Default)]
pub(crate) struct LiveState(pub(crate) Option<Watched>);

impl Global for LiveState {}

pub(crate) fn building_caches(cx: &App) -> bool {
    cx.try_global::<LiveState>().and_then(|s| s.0.as_ref()).is_some_and(|s| s.cache_build.is_some())
}

/// Keeps the state the player published, for the palettes: those open take it up at
/// once (they observe [`LiveState`]).
pub(crate) fn publish_state(state: Watched, cx: &mut App) {
    if cx.try_global::<LiveState>().and_then(|live| live.0.as_ref()) != Some(&state) {
        cx.set_global(LiveState(Some(state)));
    }
}

/// How often and how lately each command was run from a palette, and whether what the
/// player kept from the runs before has been taken up.
#[derive(Default)]
struct Usage {
    usage: CommandUsage,
    loaded: bool,
}

impl Global for Usage {}

/// Takes up what the player kept of the commands run from the palettes before (with
/// every state it publishes; only the first counts).
pub(crate) fn load_usage(stored: &CommandUsage, cx: &mut App) {
    let current = cx.default_global::<Usage>();
    if current.loaded {
        return;
    }
    current.loaded = true;
    // A command run before the player answered is not lost for that.
    if current.usage.is_empty() {
        current.usage = stored.clone();
    }
}

/// Notes a command run from a palette, for the ranking of both palettes, and has the
/// player keep it.
pub(crate) fn remember(command: &Command, cx: &mut App) {
    let line = command.to_string();
    let usage = {
        let usage = &mut cx.default_global::<Usage>().usage;
        usage.record(&line, SystemTime::now());
        usage.clone()
    };
    player::with(cx, |player, cx| player.save_command_usage(usage, cx));
}

/// Let both palettes keep the typed line until an edit succeeds. Dispatch
/// after releasing the current window so commands can inspect it safely.
pub(crate) fn run_with_reply<T: 'static>(
    command: Command,
    origin: Origin,
    window: &gpui::Window,
    cx: &mut gpui::Context<T>,
    reply: impl FnOnce(&mut T, Outcome, &str, &mut gpui::Window, &mut gpui::Context<T>) + 'static,
) {
    let owner = cx.entity().downgrade();
    let handle = window.window_handle();
    let ran = command.to_string();
    cx.defer(move |cx| {
        dispatch::dispatch(Action::Command(command.clone()), origin, None, cx, move |outcome, cx| {
            if let Err(error) = &outcome {
                crate::log::info(error);
            } else {
                remember(&command, cx);
            }
            let _ = handle.update(cx, |_, window, cx| {
                let _ = owner.update(cx, |this, cx| reply(this, outcome, &ran, window, cx));
            });
        });
    });
}

pub(crate) fn reply_hint(outcome: Outcome, ran: &str) -> PaletteHint {
    use crate::main_window::feedback::sentence;
    match outcome {
        Err(error) => PaletteHint::Error(sentence(&error.to_string()).into()),
        Ok(Some(message)) => PaletteHint::Done(sentence(&message).into()),
        Ok(None) => PaletteHint::Done(honeyamp_i18n::format("app-ran", &[("command", ran.to_string().into())]).into()),
    }
}

/// Runs `f` with the commands run from the palettes.
fn with_usage<R>(cx: &App, f: impl FnOnce(&CommandUsage) -> R) -> R {
    match cx.try_global::<Usage>() {
        Some(usage) => f(&usage.usage),
        None => f(&CommandUsage::default()),
    }
}

/// What Return takes from the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Taken {
    Source(Option<String>),
    Play(honeyamp_ui::album_grid::AlbumKey),
    /// A command that needs an argument: its line goes into the field, to be completed.
    Fill(String),
    /// A command to run.
    Run(Command),
    Grid(GridKeys, GridShortcut),
    /// Nothing typed or chosen: the palette closes.
    Nothing,
    /// The line is no command; the palette says why.
    Invalid,
}

#[derive(Default)]
struct SourceActions {
    selected: bool,
    likes: bool,
    playing_like: bool,
    service: bool,
    building: bool,
}

/// The palette's suggestions, the one selected and its line of help.
#[derive(Clone, Debug)]
pub(crate) struct Palette {
    device: Option<DeviceCommands>,
    service_keys: Option<key_sheet::ServiceKeys>,
    grid_keys: Option<GridKeys>,
    hidden_actions: Vec<Command>,
    pub(crate) track_station: Option<crate::api::TrackStation>,
    dig: Option<dig::Dig>,
    scroll: Option<Entity<PaletteScroll>>,
    suggestions: Vec<Suggestion>,
    /// Plugin metadata is loaded at runtime, while core suggestions have static descriptions.
    action_descriptions: HashMap<String, String>,
    aliases: std::collections::BTreeMap<String, String>,
    /// How many of the suggestions at the top are commands run before.
    recent: usize,
    selected: Option<usize>,
    /// The keymap context the palette was opened from: its suggestions show the keys
    /// of that context.
    context: Context,
    /// A message for the line under the field, until the text changes: an error, or
    /// what a command answered. Without one the line shows the usage of the command.
    message: Option<PaletteHint>,
    /// The arguments typed after a name that is no command (`30` of `vol 30`): the
    /// command suggested for the name takes them.
    arguments: Option<String>,
    /// Whether the palette types commands or looks up the keys.
    mode: PaletteMode,
    /// In the keys mode: the rows, and the key pressed in place of text.
    rows: Vec<KeyRow>,
    chord: Option<ReadKey>,
}

impl Palette {
    /// A palette opened from `context`, listing every command.
    pub(crate) fn new(context: Context, cx: &mut App) -> Self {
        Self::with_mode(PaletteMode::Commands, context, None, cx)
    }

    /// The palette looking up the keys, opened from `context`: the commands run most
    /// and those of `context` until something is typed.
    pub(crate) fn keys(context: Context, grid_keys: Option<GridKeys>, cx: &mut App) -> Self {
        Self::with_mode(PaletteMode::Keys, context, grid_keys, cx)
    }

    fn with_mode(mode: PaletteMode, context: Context, grid_keys: Option<GridKeys>, cx: &mut App) -> Self {
        let mut palette = Self {
            grid_keys,
            device: None,
            service_keys: None,
            hidden_actions: Vec::new(),
            track_station: None,
            dig: None,
            scroll: Some(cx.new(|_| PaletteScroll::default())),
            suggestions: Vec::new(),
            action_descriptions: HashMap::new(),
            aliases: Default::default(),
            recent: 0,
            selected: None,
            context,
            message: None,
            arguments: None,
            mode,
            rows: Vec::new(),
            chord: None,
        };
        palette.refresh("", cx);
        palette
    }

    /// Whether the palette looks up the keys rather than typing commands.
    pub(crate) fn mode(&self) -> PaletteMode {
        self.mode
    }

    /// The keymap context the palette was opened from.
    pub(crate) fn context(&self) -> Context {
        self.context
    }

    /// In the keys mode: a key that types nothing was pressed; it is looked for in place
    /// of the text, which the owner clears.
    pub(crate) fn press(&mut self, key: ReadKey, cx: &mut App) {
        self.chord = Some(key);
        self.refresh("", cx);
    }

    /// Takes back the key pressed, if one was. Returns whether there was one.
    pub(crate) fn clear_chord(&mut self, cx: &mut App) -> bool {
        let had = self.chord.take().is_some();
        if had {
            self.refresh("", cx);
        }
        had
    }

    /// Whether a key pressed is looked for.
    pub(crate) fn has_chord(&self) -> bool {
        self.chord.is_some()
    }

    pub(crate) fn playlist_files(&mut self, available: &[Command], cx: &mut App) {
        let files = [Command::OpenFolder, Command::CopyFile, Command::CopyOriginal, Command::Download];
        self.hidden_actions.extend(files.into_iter().filter(|command| !available.contains(command)));
        self.refresh("", cx);
    }

    pub(crate) fn hide_download(&mut self) {
        self.hidden_actions.push(Command::Download);
    }

    pub(crate) fn hide_unavailable(&mut self, mut allowed: impl FnMut(&Command) -> bool) {
        use honeyamp_core::command::Facet;
        // Include unbound commands and the individual destinations of each navigation command.
        let facets = [Facet::Album, Facet::Artist, Facet::Year, Facet::Genre]
            .into_iter()
            .flat_map(|f| [Command::GotoPlayingIn(f), Command::GotoCursor(f), Command::ShowInWindow(Some(f))]);
        self.hidden_actions = command::commands()
            .iter()
            .filter_map(|s| command::parse(s.name).ok())
            .chain(facets)
            .filter(|cmd| !allowed(cmd))
            .collect();
    }

    /// Item actions have arguments and cannot be enumerated by the command registry.
    pub(crate) fn hide_actions(&mut self, actions: impl IntoIterator<Item = Command>) {
        self.hidden_actions.extend(actions);
    }

    pub(crate) fn service_keys(&mut self, keys: impl Into<key_sheet::ServiceKeys>, cx: &mut App) {
        self.service_keys = Some(keys.into());
        self.refresh("", cx);
    }

    pub(crate) fn refresh_search_keys(&mut self, keys: key_sheet::ServiceKeys, text: &str, cx: &mut App) {
        self.service_keys = Some(keys);
        self.refresh_selection(text, cx);
    }

    /// A receiver may stop reporting a control while the guide is open.
    /// Keep a manual choice by command, never by its old row number.
    pub(crate) fn refresh_device(&mut self, text: &str, cx: &mut App) {
        if self.device == external::snapshot(cx).map(external::Snapshot::commands) {
            return;
        }
        self.refresh_selection(text, cx);
    }

    fn refresh_selection(&mut self, text: &str, cx: &mut App) {
        let selected = self.selected.and_then(|i| self.suggestions.get(i)).map(|r| r.line.clone());
        let action = self.selected.and_then(|i| self.rows.get(i)).map(|r| (r.context, r.action.clone()));
        self.refresh(text, cx);
        if let Some(line) = selected {
            self.selected = self.suggestions.iter().position(|row| row.line == line);
        } else if let Some((context, action)) = action {
            self.selected = self.rows.iter().position(|row| row.context == context && row.action == action);
        }
    }

    /// Lists what fits `text`, the whole content of the field, and clears the message.
    /// Select the suggestion Return would run. In keys mode, typed text replaces a pressed key.
    pub(crate) fn refresh(&mut self, text: &str, cx: &mut App) {
        self.device = external::snapshot(cx).map(external::Snapshot::commands);
        if let Some(scroll) = &self.scroll {
            scroll.update(cx, |state, _| state.reset_query());
        }
        self.message = None;
        let now = SystemTime::now();
        if self.mode == PaletteMode::Keys {
            if !text.is_empty() {
                self.chord = None;
            }
            let keymap = &app::state(cx).config.keymap;
            self.rows = with_usage(cx, |usage| {
                key_sheet::key_rows(
                    keymap,
                    KeyLayer { service: self.service_keys.as_ref(), grid: self.grid_keys, device: self.device },
                    self.context,
                    text,
                    self.chord.as_ref(),
                    usage,
                    now,
                )
            });
            if crate::api::active_library(cx).is_some() {
                let building = building_caches(cx);
                self.rows.retain(|row| {
                    row.action.command().is_some_and(|command| !crate::dispatch::needs_local_library(command, building))
                });
            } else {
                self.rows.retain(|row| {
                    !matches!(
                        row.action.command(),
                        Some(Command::Sync | Command::KeepOffline | Command::KeepListOffline)
                    )
                });
            }
            if self.track_station.is_none() {
                self.rows.retain(|row| row.action.command() != Some(&Command::TrackWave));
            }
            if !crate::api::supports_likes(cx) {
                self.rows.retain(|row| row.action.command() != Some(&Command::Like));
            }
            if !self.hidden_actions.is_empty() {
                self.rows.retain(|row| row.action.command().is_none_or(|cmd| !self.hidden_actions.contains(cmd)));
            }
            if !crate::api::supports_playing_like(cx) {
                self.rows.retain(|row| row.action.command() != Some(&Command::LikePlaying));
            }
            let searched = !text.is_empty() || self.chord.is_some();
            self.selected = (searched && !self.rows.is_empty()).then_some(0);
            return;
        }
        let local = crate::api::active_library(cx).is_none();
        self.dig = if local { dig::Dig::new(text, self.dig.as_ref()) } else { None };
        if self.dig.is_some() {
            self.suggestions.clear();
            self.selected = None;
            self.recent = 0;
            return;
        }
        let views = crate::platform::menu::active_views(cx);
        let names: Vec<&str> = views.iter().map(String::as_str).collect();
        let actions = crate::api::plugin_actions(cx);
        self.aliases = crate::api::plugin_aliases(cx);
        with_usage(cx, |usage| self.list_commands(text, &names, actions, usage, now));
        self.filter_source_commands(
            text,
            SourceActions {
                selected: crate::api::selected_source(cx).is_some(),
                likes: crate::api::supports_likes(cx),
                playing_like: crate::api::supports_playing_like(cx),
                service: !local,
                building: building_caches(cx),
            },
        );
        if let Some(query) = self.source_query(text) {
            self.list_sources(query, crate::api::music_sources(cx), crate::api::active_library(cx).map(|s| s.0));
        } else if let Some(("preset", query)) = eq_query(text) {
            self.list_presets(query, crate::sound::profiles(cx));
        } else if self.suggestions.iter().any(|row| row.line.starts_with("eq band "))
            && let Some(count) = crate::sound::band_count(cx)
        {
            self.list_bands(text, count);
        }
    }

    fn list_presets(&mut self, query: &str, presets: Vec<String>) {
        let folded = query.to_lowercase();
        let mut choices: Vec<_> = presets
            .into_iter()
            .filter_map(|name| {
                let (score, ranges) =
                    if query.is_empty() { (0, Vec::new()) } else { command::command_matches(query, "", &name)? };
                let exact = !query.is_empty() && name.to_lowercase() == folded;
                Some((
                    (exact, score),
                    Suggestion {
                        kind: SuggestionKind::Argument,
                        line: format!("eq preset {name}"),
                        label: name,
                        ranges,
                        usage: "eq preset [NAME]".into(),
                        description: honeyamp_i18n::tr("sound-presets"),
                    },
                ))
            })
            .collect();
        // A complete name wins even if a longer name happens to rank first.
        choices.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        self.suggestions = choices.into_iter().map(|(_, row)| row).collect();
        self.selected = (!query.is_empty() && !self.suggestions.is_empty()).then_some(0);
    }

    fn list_bands(&mut self, text: &str, count: usize) {
        let usage = if count == 1 { "eq band <on|off|1>".to_string() } else { format!("eq band <on|off|1..{count}>") };
        for row in &mut self.suggestions {
            if row.line.starts_with("eq band ") {
                row.usage.clone_from(&usage);
            }
        }
        if !matches!(eq_query(text), Some(("band", ""))) {
            return;
        }
        self.suggestions.retain(|row| row.kind == SuggestionKind::Argument);
        self.suggestions.extend((1..=count).map(|i| Suggestion {
            kind: SuggestionKind::Argument,
            line: format!("eq band {i}"),
            label: i.to_string(),
            ranges: Vec::new(),
            usage: usage.clone(),
            description: honeyamp_i18n::tr("sound-bands"),
        }));
        self.selected = None;
    }

    fn source_query<'a>(&self, text: &'a str) -> Option<&'a str> {
        let typed = text.trim_start();
        if typed == "source" {
            return Some("");
        }
        let (name, query) = typed.split_once(char::is_whitespace)?;
        // Before filtering, the best row is "source ". Afterwards it names
        // a source, or there are no rows if the query matched nothing.
        let source_first = self.suggestions.first().is_none_or(|row| row.line.starts_with("source "));
        (name == "source" || ("source".starts_with(name) && source_first)).then_some(query)
    }

    fn filter_source_commands(&mut self, text: &str, actions: SourceActions) {
        let SourceActions { selected, likes, playing_like, service, building } = actions;
        let local = !service;
        let recent = self.recent;
        let mut index = 0;
        self.suggestions.retain_mut(|row| {
            let name = row.line.split_whitespace().next().unwrap_or_default();
            let visible = match name {
                // The palette replaces the result list. Only search shortcuts
                // have a row to pick or open. Use show-window for the window alone.
                "pick-result" | "open-in-window" | "show-in-window" => false,
                "resume-library" => selected,
                "sync" | "keep-offline" | "keep-list-offline" => !local,
                "like" => likes,
                "like-playing" => playing_like,
                "track-wave" => self.track_station.is_some(),
                "dig" => local,
                "build-caches" if !local => building && matches!(row.line.trim(), "build-caches" | "build-caches stop"),
                _ => local || !crate::dispatch::local_library_command(name),
            };
            let visible = visible
                && (self.hidden_actions.is_empty()
                    || !command::parse(&row.line).is_ok_and(|cmd| self.hidden_actions.contains(&cmd)));
            let visible = visible && self.device.is_none_or(|device| device_suggestion(device, row, index < recent));
            if !visible && index < recent {
                self.recent -= 1;
            }
            index += 1;
            visible
        });
        self.selected = first_selected(text, &self.suggestions);
    }

    fn list_sources(
        &mut self,
        query: &str,
        sources: std::collections::BTreeMap<String, String>,
        current: Option<String>,
    ) {
        self.arguments = None;
        self.recent = 0;
        self.action_descriptions.clear();
        let query = query.trim().to_lowercase();
        let local = (String::new(), honeyamp_i18n::tr("source-local").to_owned());
        let mut counts = HashMap::new();
        for name in sources.values().chain(std::iter::once(&local.1)) {
            *counts.entry(name.to_lowercase()).or_insert(0) += 1;
        }
        self.suggestions = std::iter::once(local)
            .chain(sources)
            .filter_map(|(id, label)| {
                let arg = if id.is_empty() { "local".to_owned() } else { format!("plugin {id}") };
                if !label.to_lowercase().contains(&query) && !arg.to_lowercase().contains(&query) {
                    return None;
                }
                let line = format!("source {arg}");
                if !id.is_empty() && counts[&label.to_lowercase()] > 1 {
                    self.action_descriptions.insert(line.clone(), id);
                }
                Some(Suggestion {
                    kind: SuggestionKind::Argument,
                    label,
                    line,
                    ranges: Vec::new(),
                    usage: String::new(),
                    description: "",
                })
            })
            .collect();
        // Prefer an explicit destination. Keep the current source for ties and
        // when opening the picker without a query.
        self.selected = self
            .suggestions
            .iter()
            .enumerate()
            .min_by_key(|(_, row)| {
                let id = row.line.strip_prefix("source plugin ");
                let arg = row.line.strip_prefix("source ").unwrap_or_default().to_lowercase();
                let label = row.label.to_lowercase();
                let rank = if query.is_empty() || arg == query {
                    0
                } else if label == query || arg.strip_prefix("plugin ") == Some(query.as_str()) {
                    1
                } else if arg.starts_with(&query) || label.starts_with(&query) {
                    2
                } else {
                    3
                };
                (rank, id != current.as_deref())
            })
            .map(|(index, _)| index);
    }

    fn list_commands(
        &mut self,
        text: &str,
        views: &[&str],
        actions: Vec<(String, String, String)>,
        usage: &CommandUsage,
        now: SystemTime,
    ) {
        let (mut found, arguments) = matching(text, views);
        self.action_descriptions.clear();
        let typed = text.trim_start();
        let plugin_args = typed.starts_with("plugin ");
        // A label like "seek" or "vol 30" must not displace a built-in
        // command, including an abbreviation with valid arguments.
        let native = !plugin_args
            && (typed.split_whitespace().next().and_then(command::find).is_some()
                || arguments.as_ref().is_some_and(|args| {
                    found.first().is_some_and(|(_, best)| command::parse(&format!("{} {args}", best.label)).is_ok())
                }));
        let mut counts = HashMap::new();
        for alias in self.aliases.values() {
            *counts.entry(alias.as_str()).or_insert(0) += 1;
        }
        // A plugin owns its ID suffix only while no other plugin or command claims it.
        let mut names = HashMap::new();
        for (line, _, _) in &actions {
            let Some((id, _)) = plugin_action(line) else { continue };
            let name = id.rsplit('.').next().unwrap_or(id);
            if matches!(name, "source" | "dig") || command::find(name).is_some() {
                continue;
            }
            let owner = names.entry(name.to_owned()).or_insert_with(|| Some(id.to_owned()));
            if owner.as_deref() != Some(id) || counts.contains_key(name) {
                *owner = None;
            }
        }
        let (name, prefix) = typed.split_once(char::is_whitespace).unwrap_or((typed, ""));
        let scoped = !native && names.contains_key(name) && (typed != name || !counts.contains_key(name));
        let completing_name = !typed.is_empty() && !counts.contains_key(typed);
        let query = if scoped {
            // Never fall back to a label match for a mistyped action or ambiguous ID.
            found.clear();
            names[name].as_ref().map(|id| format!("plugin {id} {}", prefix.trim_start()))
        } else {
            None
        };
        let query = query.as_deref().unwrap_or(typed);
        for (line, label, mut description) in actions {
            let Some((id, action)) = plugin_action(&line) else { continue };
            let short = id.rsplit('.').next().unwrap_or(id);
            let unique = names.get(short).and_then(Option::as_deref) == Some(id);
            if scoped && (!unique || short != name) {
                continue;
            }
            let shorthand = (scoped || (unique && completing_name && short.starts_with(typed)))
                .then(|| format!("{short} {action}"));
            let alias = shorthand.as_ref().or_else(|| {
                self.aliases.get(&line).filter(|name| counts[name.as_str()] == 1 && command::find(name).is_none())
            });
            if alias.is_some() {
                description = if description.is_empty() { label.clone() } else { format!("{label} · {description}") };
            }
            if let Some((score, action)) = action_match(query, line, label, alias.map(String::as_str)) {
                if plugin_args && self.action_descriptions.is_empty() {
                    // Replace the free-form argument placeholder with actual commands.
                    found.clear();
                }
                self.action_descriptions.insert(action.line.clone(), description);
                found.push((if native { 0 } else { score }, action));
            }
        }
        let mut found = rank(found, usage, now);
        let recent = if text.trim().is_empty() { recent(usage, now, &found) } else { Vec::new() };
        found.retain(|suggestion| !recent.iter().any(|known| known.line == suggestion.line));
        self.recent = recent.len();
        self.suggestions = recent.into_iter().chain(found).collect();
        for row in &mut self.suggestions {
            if let Some(args) = row.line.strip_prefix("eq ")
                && let Some(action) = args.split_whitespace().next()
            {
                row.description = crate::sound::palette::describe_eq(action);
            }
        }
        self.arguments = arguments;
        self.selected = first_selected(text, &self.suggestions);
    }

    /// How many rows the palette lists.
    fn len(&self) -> usize {
        match self.mode {
            PaletteMode::Commands => self.dig.as_ref().map_or(self.suggestions.len(), |d| d.rows.len()),
            PaletteMode::Keys => self.rows.len(),
        }
    }

    /// Selects the next suggestion (`down`) or the previous one, round at the ends;
    /// with none selected, the first or the last.
    pub(crate) fn step(&mut self, down: bool) {
        let count = self.len();
        if count == 0 {
            return;
        }
        self.selected = Some(match (self.selected, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        });
    }

    /// Selects the suggestion at `index` (a click on it).
    pub(crate) fn select(&mut self, index: usize) {
        if index < self.len() {
            self.selected = Some(index);
        }
    }

    /// Shows `message` under the field until the text changes.
    pub(crate) fn set_message(&mut self, message: PaletteHint) {
        self.message = Some(message);
    }

    /// The dimmed rest of the selected (or the best) suggestion after `text`, when it
    /// continues it.
    pub(crate) fn completion(&self, text: &str) -> String {
        match self.mode {
            PaletteMode::Commands => assist(text, &self.suggestions, self.selected).completion,
            PaletteMode::Keys => String::new(),
        }
    }

    /// What Return takes for `typed`: the selected suggestion, or the text. Text that is no
    /// command yet but that the best suggestion continues (its rest shown dimmed in the
    /// field) takes that suggestion, as what is seen is what runs. Arguments typed after
    /// a name that is no command go with the command taken (`vol 30` runs
    /// `volume 30`).
    pub(crate) fn take(&mut self, typed: &str) -> Taken {
        self.resolve(typed).unwrap_or_else(|error| {
            self.message = Some(PaletteHint::Error(error.into()));
            Taken::Invalid
        })
    }

    fn key_hint(&self) -> Option<PaletteHint> {
        let command = self.rows.get(self.selected?)?.action.command()?;
        let reason = match command {
            Command::ShowInWindow(_) | Command::PickResult { .. } => "app-result",
            _ => self.device?.blocked(command)?,
        };
        Some(PaletteHint::Usage(honeyamp_i18n::tr(reason).into()))
    }

    // The same command can mean different things in the queue, the search
    // popup and the grid. A shortcut listed for another area is reference only.
    fn reference_only(&self) -> bool {
        self.mode == PaletteMode::Keys
            && self.selected.and_then(|index| self.rows.get(index)).is_some_and(|row| match row.action {
                KeyAction::Grid(edit) => self.grid_keys.is_none_or(|keys| !keys.enabled(edit)),
                KeyAction::Run(_) => {
                    row.context != Context::Global && row.context != self.context || self.key_hint().is_some()
                }
            })
    }

    /// Keep the footer and the action in sync even for partial names and arguments.
    fn resolve(&self, typed: &str) -> Result<Taken, String> {
        if let Some(dig) = &self.dig {
            return Ok(self
                .selected
                .and_then(|i| dig.rows.get(i))
                .map_or(Taken::Invalid, |row| Taken::Play(crate::backend::keys::grid_key(&row.0))));
        }
        // The keys mode runs the row chosen, or the best one; nothing chosen closes it.
        if self.mode == PaletteMode::Keys {
            return Ok(match self.selected.and_then(|index| self.rows.get(index)) {
                Some(_) if self.reference_only() => Taken::Invalid,
                Some(row) => match &row.action {
                    KeyAction::Run(command) => Taken::Run(command.clone()),
                    KeyAction::Grid(edit) => self.grid_keys.map_or(Taken::Invalid, |keys| Taken::Grid(keys, *edit)),
                },
                None => Taken::Nothing,
            });
        }
        if self.source_query(typed).is_some() {
            let Some(row) = self.selected.and_then(|i| self.suggestions.get(i)) else { return Ok(Taken::Invalid) };
            return Ok(Taken::Source(row.line.strip_prefix("source plugin ").map(str::to_owned)));
        }
        let completed = self.suggestions.first().filter(|best| {
            if needs_value(typed) {
                return false;
            }
            let typed = typed.trim_start();
            !typed.is_empty() && best.line != typed && best.line.starts_with(typed) && command::parse(typed).is_err()
        });
        let line = match self.selected.and_then(|index| self.suggestions.get(index)).or(completed) {
            Some(suggestion) if suggestion.kind == SuggestionKind::Command && self.arguments.is_some() => {
                let arguments = self.arguments.as_deref().unwrap_or_default();
                format!("{} {arguments}", suggestion.line.trim_end())
            }
            Some(suggestion) if suggestion.line.ends_with(' ') => return Ok(Taken::Fill(suggestion.line.clone())),
            Some(suggestion) => suggestion.line.clone(),
            None => typed.to_string(),
        };
        if line.trim().is_empty() {
            return Ok(Taken::Nothing);
        }
        match command::parse(&line) {
            // Keep the search shortcut hint visible without running or recording the line.
            Ok(Command::ShowInWindow(Some(_)) | Command::PickResult { .. }) => Ok(Taken::Invalid),
            // The action list fits neither a toast nor a single usage line.
            Ok(Command::Help(Some(name))) if command::find(&name).is_some_and(|spec| spec.has_actions()) => {
                Ok(Taken::Fill(format!("{name} ")))
            }
            Ok(command) => Ok(Taken::Run(command)),
            Err(mut error) => {
                if let command::ParseError::MissingArgument { command: "eq", argument: "bands", usage } = &mut error
                    && let Some(row) = self.suggestions.first()
                    && row.line.starts_with("eq band ")
                {
                    usage.clone_from(&row.usage);
                }
                let name = line.split_whitespace().next().unwrap_or_default();
                // Nothing fits the name: say so, without guesses of another matcher
                // than the palette's own (which found nothing).
                let error = match command::find(name) {
                    None if self.suggestions.is_empty() => {
                        honeyamp_i18n::format("key-unknown", &[("name", name.into())])
                    }
                    _ => error.to_string(),
                };
                Err(error)
            }
        }
    }

    fn enter_hint(&self, text: &str) -> (&'static str, bool) {
        match self.resolve(text) {
            Ok(Taken::Source(_) | Taken::Grid(..)) => (honeyamp_i18n::tr("app-run"), false),
            Ok(Taken::Play(_)) => (honeyamp_i18n::tr("app-play"), false),
            Ok(Taken::Run(command)) => (honeyamp_i18n::tr("app-run"), crate::dispatch::keeps_palette(&command)),
            Ok(Taken::Fill(_)) => (honeyamp_i18n::tr("app-complete"), false),
            Ok(Taken::Nothing) => (honeyamp_i18n::tr("app-close"), false),
            Ok(Taken::Invalid) | Err(_) => (honeyamp_i18n::tr("app-run"), false),
        }
    }

    /// What the palette shows for `text`: the suggestions with their keys and current
    /// values, the line of help, what Return does and how many match.
    pub(crate) fn content(&self, text: &str, cx: &App) -> PaletteContent {
        let keymap = self.service_keys.as_ref().map_or(&app::state(cx).config.keymap, |s| &s.map);
        let controller = crate::controller::active(cx).then_some(cx);
        let mut shortcuts = crate::popup::field_shortcuts(keymap, Context::CommandLine, controller);
        if let Some(dig) = &self.dig {
            let items = dig.items();
            let selected = self.selected.or_else(|| dig.preview_selection());
            if selected.is_none() && dig.preview_rows().unwrap_or(0) == 0 {
                shortcuts.activate = None;
            }
            return PaletteContent {
                items,
                dig: Some(dig.controls(keymap)),
                preview_rows: dig.preview_rows(),
                summary: dig.summary.into(),
                scroll: self.scroll.clone(),
                selected,
                empty: dig.empty.into(),
                enter: honeyamp_i18n::tr("app-play").into(),
                shortcuts,
                ..PaletteContent::default()
            };
        }
        if self.mode == PaletteMode::Keys {
            let mut content = self.keys_content(text, controller);
            // Keys mode handles Escape before command-line bindings, even when rebound.
            let escape = match controller {
                Some(cx) => crate::controller::hint(cx, Context::CommandLine, &[KeyStroke::plain(Key::Escape)]),
                None => Some("esc".into()),
            };
            shortcuts.close = escape.map(|key| honeyamp_ui::search_popup::SearchShortcutHint {
                keys: vec![key],
                modifiers: Default::default(),
            });
            content.shortcuts = shortcuts;
            if self.reference_only() {
                content.shortcuts.activate = None;
            }
            return content;
        }
        let live = cx.try_global::<LiveState>().and_then(|live| live.0.as_ref());
        let login = login::state();
        let data_saver = app::state(cx).config.network.data_saver;
        let sound = crate::sound::palette::Values::new(cx);
        let argument_list =
            self.message.is_none() && self.suggestions.iter().all(|s| s.kind == SuggestionKind::Argument);
        let items = self
            .suggestions
            .iter()
            .map(|suggestion| {
                let keys = suggestion_shortcuts(keymap, self.context, suggestion, controller);
                let mut item = item(suggestion, keys);
                if self.context == Context::Search
                    && let Some(keys) = &self.service_keys
                    && matches!(suggestion.line.as_str(), "activate" | "play-from-line")
                    && let Ok(command) = command::parse(&suggestion.line)
                    && let Some(label) = keys.search_label(&command)
                {
                    item.description = label.clone();
                } else if let Some(description) = self.action_descriptions.get(&suggestion.line) {
                    item.description = description.clone().into();
                } else if argument_list && !suggestion.line.starts_with("language ") {
                    item.description = SharedString::default();
                }
                item.state = sound
                    .as_ref()
                    .and_then(|s| s.state(&suggestion.line))
                    .or_else(|| state_of(suggestion, live, login, data_saver))
                    .map(Into::into);
                if suggestion.kind == SuggestionKind::Argument
                    && suggestion.line.starts_with("source ")
                    && suggestion.line.strip_prefix("source plugin ")
                        == crate::api::active_library(cx).as_ref().map(|s| s.0.as_str())
                {
                    item.state = Some("✓".into());
                }
                if let Some((id, _)) = plugin_action(&suggestion.line) {
                    item.state = Some(crate::api::plugin_name(id, cx).into());
                }
                // The overlay is the app's, not the player's: its state is not in `live`.
                if suggestion.kind == SuggestionKind::Command && suggestion.label == "debug" {
                    item.state = Some(if crate::profile::overlay_shown(cx) { "on" } else { "off" }.into());
                }
                item
            })
            .collect();
        let assist = assist(text, &self.suggestions, self.selected);
        let hint = self.message.clone().or_else(|| {
            if self.suggestions.is_empty()
                && let Some(command) = result_command(text)
            {
                if command == Command::ShowInWindow(None) {
                    return Some(PaletteHint::Usage(honeyamp_i18n::tr("command-show-window").into()));
                }
                shortcuts.activate = None;
                return Some(result_hint(keymap, &command, controller));
            }
            if self.device.is_some()
                && self.suggestions.is_empty()
                && let Some(name) = text.split_whitespace().next()
                && matches!(name, "shuffle" | "repeat")
            {
                return Some(PaletteHint::Usage(honeyamp_i18n::tr("external-no-mode").into()));
            }
            assist.hint.map(|hint| PaletteHint::Usage(hint.into()))
        });
        let (enter, stay_open) = self.enter_hint(text);
        let found = self.suggestions.len() - self.recent;
        let summary: SharedString = if text.trim().is_empty() {
            let count = self.suggestions.len();
            honeyamp_i18n::format("app-commands", &[("count", count.into())]).into()
        } else {
            match found {
                0 => SharedString::default(),
                found => honeyamp_i18n::format("app-matches", &[("count", found.into())]).into(),
            }
        };
        PaletteContent {
            scroll: self.scroll.clone(),
            items,
            selected: self.selected,
            hint,
            enter: enter.into(),
            stay_open: stay_open && controller.is_none(),
            summary,
            shortcuts,
            ..PaletteContent::default()
        }
    }

    /// What the keys mode shows: a row per command with its keys (those found lit and
    /// first) and where they work, unless everywhere.
    fn keys_content(&self, text: &str, controller: Option<&App>) -> PaletteContent {
        let items = self
            .rows
            .iter()
            .map(|row| {
                let mut keys: Vec<(String, bool)> = row
                    .keys
                    .iter()
                    .enumerate()
                    .filter_map(|(index, strokes)| {
                        Some((shortcut_text(row.context, strokes, controller)?, row.hits.contains(&index)))
                    })
                    .collect();
                // The keys found first (the sort is stable), then the simplest.
                keys.sort_by_key(|(_, lit)| !*lit);
                keys.truncate(ROW_KEYS_SHOWN);
                Item {
                    cover: None,
                    name: row.label.clone().into(),
                    matches: row.matches.clone(),
                    arguments: SharedString::default(),
                    description: row.action.line().into(),
                    state: match &row.action {
                        KeyAction::Run(_) => key_sheet::context_name(row.context),
                        KeyAction::Grid(edit) => Some(edit.scope()),
                    }
                    .map(Into::into),
                    keys_lit: keys.iter().enumerate().filter(|(_, (_, lit))| *lit).map(|(index, _)| index).collect(),
                    keys: keys.into_iter().map(|(text, _)| text.into()).collect(),
                }
            })
            .collect();
        let searched = !text.is_empty() || self.chord.is_some();
        let (enter, stay_open) = self.enter_hint(text);
        let summary: SharedString = match (searched, self.rows.len()) {
            _ if self.reference_only() => honeyamp_i18n::tr("app-unavailable").into(),
            (false, _) => honeyamp_i18n::tr("app-type").into(),
            (true, 0) => SharedString::default(),
            (true, found) => honeyamp_i18n::format("app-found", &[("count", found.into())]).into(),
        };
        PaletteContent {
            scroll: self.scroll.clone(),
            items,
            selected: self.selected,
            hint: self.message.clone().or_else(|| self.key_hint()),
            enter: enter.into(),
            stay_open: stay_open && controller.is_none(),
            summary,
            shortcuts: Default::default(),
            mode: PaletteMode::Keys,
            dig: None,
            preview_rows: None,
            chord: self.chord.as_ref().map(|(key, _)| key_sheet::chord_text(key)),
            empty: if self.chord.is_some() {
                honeyamp_i18n::tr("app-unbound")
            } else {
                honeyamp_i18n::tr("app-no-key")
            }
            .into(),
        }
    }
}

/// `found` (each with how well it matches) in the order the palette lists them: what
/// is exactly typed first, then by the match lifted by how often and how lately it was
/// run (a command with any arguments, an argument value as that whole line), then as
/// found.
fn rank(found: Vec<(u32, Suggestion)>, usage: &CommandUsage, now: SystemTime) -> Vec<Suggestion> {
    let mut ranked: Vec<(bool, u32, usize, Suggestion)> = found
        .into_iter()
        .enumerate()
        .map(|(order, (points, suggestion))| {
            let used = match suggestion.kind {
                SuggestionKind::Command => usage.name_score(&suggestion.label, now),
                SuggestionKind::Argument => usage.line_score(&suggestion.line, now),
            };
            (points >= EXACT_MATCH, points + usage_lift(used), order, suggestion)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    ranked.into_iter().map(|(_, _, _, suggestion)| suggestion).collect()
}

/// The commands run most and lately, as suggestions of an empty palette.
fn recent(usage: &CommandUsage, now: SystemTime, available: &[Suggestion]) -> Vec<Suggestion> {
    usage
        .top(RECENT_SHOWN, now)
        .into_iter()
        .filter_map(|line| {
            let command = command::parse(line).ok()?;
            if matches!(command, Command::Plugin { .. }) {
                return available.iter().find(|action| action.line == line).cloned();
            }
            let spec = command::find(command.name())?;
            Some(Suggestion {
                kind: SuggestionKind::Command,
                label: line.to_string(),
                ranges: Vec::new(),
                line: line.to_string(),
                usage: spec.usage(),
                description: spec.localized_description(),
            })
        })
        .take(RECENT_SHOWN)
        .collect()
}

/// The frame rates changed with `fps`, short enough for the palette's chip:
/// `spectrum vsync · gap 5`, or `defaults` while none is.
fn rates_changed(fps: FrameRates) -> String {
    let changed: Vec<String> = Animation::ALL
        .into_iter()
        .filter(|animation| fps.get(*animation) != FrameRate::Default)
        .map(|animation| format!("{} {}", animation.name(), fps.get(animation).name()))
        .collect();
    if changed.is_empty() { "defaults".to_string() } else { changed.join(" · ") }
}

/// The current value of what `suggestion` changes, as the palette shows it beside it:
/// `45%` for `volume`, `on` for `toggle-waveform`; for an argument value (`shuffle
/// albums`), `current` when that is the value now. `None` for what changes no state,
/// and before the player has published any.
fn state_of(suggestion: &Suggestion, live: Option<&Watched>, login: LoginState, data_saver: bool) -> Option<String> {
    use crate::main_window::feedback;
    use honeyamp_i18n::tr;
    let on_off = |on: bool| tr(if on { "card-on" } else { "card-off" }).to_string();
    if let Some(device) = live.and_then(|state| state.device)
        && device.unavailable(suggestion.line.split_whitespace().next()?).is_some()
    {
        return None;
    }
    if suggestion.kind == SuggestionKind::Argument {
        let current = match command::parse(&suggestion.line).ok()? {
            Command::LaunchAtLogin(Switch::On) => login.is_set(),
            Command::LaunchAtLogin(Switch::Off) => !login.is_set(),
            Command::DataSaver(Switch::On) => data_saver,
            Command::DataSaver(Switch::Off) => !data_saver,
            Command::LyricsSource(choice) => {
                live?.lyrics_local? == (choice == honeyamp_core::command::LyricsChoice::Local)
            }
            Command::Shuffle(Some(mode)) => live?.shuffle == mode,
            Command::Repeat(Some(mode)) => live?.repeat == mode,
            Command::LyricsVisual(Some(visual)) => live?.ui.lyrics_visual == visual,
            Command::LyricsSync(Some(sync)) => live?.ui.lyrics_sync == sync,
            Command::Instrumental(Some(style)) => live?.ui.instrumental == style,
            Command::FilterOrder(Some(order)) => live?.ui.filter_order == order,
            Command::Power(Some(setting)) => live?.ui.power == setting,
            Command::Fps(Some((animation, rate))) => live?.ui.fps.get(animation) == rate,
            Command::Network(Switch::On) => live?.ui.network,
            Command::Network(Switch::Off) => !live?.ui.network,
            Command::MusicbrainzWarnings(Switch::On) => live?.ui.musicbrainz_warnings,
            Command::MusicbrainzWarnings(Switch::Off) => !live?.ui.musicbrainz_warnings,
            Command::ArtistPictures(Switch::On) => live?.ui.artist_pictures,
            Command::ArtistPictures(Switch::Off) => !live?.ui.artist_pictures,
            _ => false,
        };
        return current.then(|| "✓".to_string());
    }
    let name = suggestion.line.split_whitespace().next()?;
    // Not the player's: kept by the system.
    if command::find(name)?.name == "launch-at-login" {
        return Some(login.text().to_string());
    }
    if name == "data-saver" {
        return Some(on_off(data_saver));
    }
    let live = live?;
    Some(match command::find(name)?.name {
        "volume" if live.muted => tr("card-muted").to_string(),
        "volume" => format!("{}%", live.volume),
        "mute" => on_off(live.muted),
        "shuffle" => feedback::shuffle_label(live.shuffle).to_string(),
        "repeat" => feedback::repeat_label(live.repeat).to_string(),
        "lyrics-source" => match live.lyrics_local {
            Some(true) => tr("card-local").to_string(),
            Some(false) => tr("card-auto").to_string(),
            None => honeyamp_i18n::tr("app-no-local").to_string(),
        },
        "lyrics-offset" => match live.lyrics_offset {
            Some(offset) => format!("{} · {}", seconds(offset), tr("app-track")),
            None => honeyamp_i18n::tr("app-no-sync").to_string(),
        },
        "output-delay" => output_delay(&live.output, false),
        "lyrics-bars" if live.ui.lyrics_bars => live.ui.lyrics_bar_count.to_string(),
        "lyrics-bars" => on_off(false),
        "language" => live.ui.language.name().to_owned(),
        "ui-scale" => format!("{}%", live.ui.ui_scale),
        "zoom" => format!("{}%", live.ui.zoom),
        "toggle-waveform" => on_off(live.ui.waveform),
        "toggle-spectrum" => on_off(live.ui.spectrum),
        "toggle-format-info" => on_off(live.ui.format_info),
        "lyrics-visual" => feedback::lyrics_visual_label(live.ui.lyrics_visual).to_string(),
        "lyrics-sync" => feedback::lyrics_sync_label(live.ui.lyrics_sync).to_string(),
        "instrumental" => live.ui.instrumental.name().to_owned(),
        "filter-order" => feedback::filter_order_label(live.ui.filter_order).to_string(),
        "power-mode" => feedback::power_label(live.ui.power).to_string(),
        "fps" => rates_changed(live.ui.fps),
        "network" => on_off(live.ui.network),
        "musicbrainz-warnings" => on_off(live.ui.musicbrainz_warnings),
        "artist-pictures" => on_off(live.ui.artist_pictures),
        "history-sync" => live.history_sync.status.clone(),
        "build-caches" => format!(
            "{} · {}",
            honeyamp_i18n::tr("card-building"),
            crate::main_window::tasks::progress_text(live.cache_build.as_ref()?)
        ),
        _ => return None,
    })
}

/// What the palette offers for the text typed so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Assist {
    /// The rest of the selected (or the best) suggestion, shown dimmed after the text.
    completion: String,
    /// The line under the field: the usage of the command.
    hint: Option<String>,
}

/// The suggestions for `text`, the whole content of the field, best first, each with
/// how well it matches; `views` are the names of the views, for `view`.
fn scored(text: &str, views: &[&str]) -> Vec<(u32, Suggestion)> {
    let mut found = command::suggest_scored(text, views);
    let typed = text.trim_start();
    if "source".starts_with(typed) {
        let (score, ranges) = command::command_matches(typed, "", "source").unwrap_or_default();
        found.push((
            score,
            Suggestion {
                kind: SuggestionKind::Command,
                label: "source".into(),
                line: "source ".into(),
                ranges,
                usage: "source".into(),
                description: honeyamp_i18n::tr("plugins-music-source-info"),
            },
        ));
    }
    if "dig".starts_with(typed) {
        let (score, ranges) = command::command_matches(typed, "", "dig").unwrap_or_default();
        found.push((
            score,
            Suggestion {
                kind: SuggestionKind::Command,
                label: "dig".into(),
                line: "dig ".into(),
                ranges,
                usage: honeyamp_i18n::tr("app-dig-usage").into(),
                description: "",
            },
        ));
    }
    if found.first().is_some_and(|(_, item)| item.kind == SuggestionKind::Argument) {
        found.truncate(ARGUMENT_LIMIT);
    }
    found
}

/// [`scored`] without the scores.
#[cfg(test)]
fn suggestions(text: &str, views: &[&str]) -> Vec<Suggestion> {
    scored(text, views).into_iter().map(|(_, suggestion)| suggestion).collect()
}

/// The suggestions for `text` with their scores, and the arguments typed after its
/// first word when that word is no command: then the commands that fit the word are
/// suggested, and the one taken gets the arguments (`vol 30`: `volume`, with `30`).
fn matching(text: &str, views: &[&str]) -> (Vec<(u32, Suggestion)>, Option<String>) {
    let typed = text.trim_start();
    if let Some((name, rest)) = typed.split_once(char::is_whitespace)
        && command::find(name).is_none()
        && !rest.trim().is_empty()
    {
        let mut found = scored(name, views);
        found.retain(|(_, suggestion)| suggestion.kind == SuggestionKind::Command);
        if !found.is_empty() {
            return (found, Some(rest.trim().to_string()));
        }
    }
    (scored(text, views), None)
}

fn plugin_action(line: &str) -> Option<(&str, &str)> {
    line.strip_prefix("plugin ")?.split_once(' ')
}

/// An action supplies all its arguments, even if a multi-word search would
/// normally pass everything after the first word on to the chosen command.
fn action_match(typed: &str, line: String, label: String, alias: Option<&str>) -> Option<(u32, Suggestion)> {
    let args = line.strip_prefix("plugin ")?;
    args.split_once(' ')?;
    let (score, ranges) = if let Some(prefix) = typed.strip_prefix("plugin ") {
        // Once the command is explicit, never substitute another plugin
        // based on a matching display label.
        let prefix = prefix.trim_start();
        if !args.starts_with(prefix) {
            return None;
        }
        let points = if args == prefix { EXACT_MATCH } else { 0 };
        (points, Vec::new())
    } else if typed.is_empty() {
        (0, Vec::new())
    } else {
        let by_name = command::command_matches(typed, "", alias.unwrap_or(&label));
        let by_line = command::command_matches(typed, "", args)
            .or_else(|| command::command_matches(typed, "", &line))
            .or_else(|| command::command_matches(typed, "", &label));
        match (by_name, by_line) {
            (Some((points, ranges)), other) => (points.max(other.map_or(0, |hit| hit.0)), ranges),
            (None, Some((points, _))) => (points, Vec::new()),
            (None, None) => return None,
        }
    };
    let suggestion = Suggestion {
        kind: SuggestionKind::Argument,
        label: alias.unwrap_or(&label).to_owned(),
        ranges,
        usage: line.clone(),
        line,
        description: "",
    };
    Some((score, suggestion))
}

fn eq_query(text: &str) -> Option<(&str, &str)> {
    let (name, args) = text.trim_start().split_once(char::is_whitespace)?;
    if name != "eq" {
        return None;
    }
    let (action, query) = args.trim_start().split_once(char::is_whitespace)?;
    Some((action, query.trim()))
}

// History can put "off" first. Never remove an output profile just by
// submitting "eq assign ", or guess a value the listener hasn't entered.
fn needs_value(text: &str) -> bool {
    if let Some(("assign", value)) = eq_query(text) {
        return !matches!(value, "on" | "off");
    }
    text.ends_with(char::is_whitespace)
        && matches!(
            command::parse(text),
            Err(command::ParseError::MissingArgument {
                command: "eq" | "compressor" | "dsp" | "pitch" | "tempo" | "rate" | "speed",
                ..
            })
        )
}

/// Keep the highlight when the last keystroke completes the selected command.
/// A valid line that differs from the suggestion still runs exactly as typed.
fn first_selected(text: &str, suggestions: &[Suggestion]) -> Option<usize> {
    let typed = text.trim();
    if needs_value(text) {
        return None;
    }
    let best = suggestions.first()?;
    // A partial action name already parses as a valid identifier.
    let completing_action = best.line.starts_with("plugin ") && best.line != typed && best.line.starts_with(typed);
    (!typed.is_empty() && (best.line == typed || command::parse(typed).is_err() || completing_action)).then_some(0)
}

/// A typed search binding has no target after the palette replaces the results.
fn result_command(text: &str) -> Option<Command> {
    match text.split_whitespace().next()? {
        "open-in-window" | "show-in-window" | "pick-result" => command::parse(text).ok(),
        _ => None,
    }
}

fn result_hint(keymap: &Keymap, command: &Command, controller: Option<&App>) -> PaletteHint {
    let mut bindings = keymap.effective_bindings(Context::Search).filter(|(_, bound)| *bound == command).peekable();
    if bindings.peek().is_none() {
        return PaletteHint::Usage(honeyamp_i18n::tr("app-bind-result").into());
    }
    let label = bindings
        .filter_map(|(keys, _)| Some((effort(keys), shortcut_text(Context::Search, keys.strokes(), controller)?)))
        .min_by_key(|(effort, _)| *effort);
    let reason = honeyamp_i18n::tr("app-result");
    PaletteHint::Usage(label.map_or_else(|| reason.into(), |(_, keys)| format!("{keys} · {reason}").into()))
}

/// The keys that run what `suggestion` stands for, as the keys mode names them, at most
/// [`KEYS_SHOWN`]: those of `context` (where the palette was opened) first, then the
/// global ones that key of `context` does not hide. A suggestion that is a whole command
/// (`next`, `view Albums`, `shuffle`) shows the keys of exactly that command; one that
/// still needs an argument (`seek`, `toggle-panel`) shows the keys of the command with
/// any argument, each command once (`w` and `e` for `seek`). Prefer shorter
/// sequences, then fewer modifiers.
fn suggestion_shortcuts(
    keymap: &Keymap,
    context: Context,
    suggestion: &Suggestion,
    controller: Option<&App>,
) -> Vec<String> {
    let line = suggestion.line.trim();
    let exact = command::parse(line).ok();
    let name = line.split_whitespace().next().unwrap_or_default();
    // Opening the EQ or AutoEq is not a shortcut for a partial action like "eq gain ".
    if exact.is_none() && command::find(name).is_some_and(|spec| spec.has_actions()) {
        return Vec::new();
    }
    let wanted = |bound: &Command| match &exact {
        Some(command) => bound == command,
        None => bound.name() == name,
    };
    let mut found: Vec<_> = keymap.effective_bindings(context).filter(|(_, bound)| wanted(bound)).collect();
    found.sort_by_key(|(keys, _)| effort(keys));

    let mut shown: Vec<(String, &Command)> = Vec::new();
    for (keys, bound) in found {
        // With an exact command every key runs the same; without, one key per command.
        if exact.is_none() && shown.iter().any(|(_, seen)| *seen == bound) {
            continue;
        }
        let Some(label) = shortcut_text(context, keys.strokes(), controller) else { continue };
        shown.push((label, bound));
        if shown.len() == KEYS_SHOWN {
            break;
        }
    }
    shown.into_iter().map(|(label, _)| label).collect()
}

fn shortcut_text(context: Context, strokes: &[KeyStroke], controller: Option<&App>) -> Option<String> {
    match controller {
        Some(cx) => crate::controller::hint(cx, context, strokes).map(|label| label.to_string()),
        None => Some(keys_text(strokes)),
    }
}

/// How much typing a key sequence takes: its keys and the modifiers held, a shifted
/// letter (a capital) counted as one key.
fn effort(keys: &KeySequence) -> usize {
    keys.strokes()
        .iter()
        .map(|stroke| {
            let held = stroke.modifiers;
            let shift = held.shift && !matches!(stroke.key, Key::Char(c) if c.is_alphabetic());
            1 + usize::from(held.ctrl) + usize::from(held.alt) + usize::from(held.cmd) + usize::from(shift)
        })
        .sum()
}

/// Keep the command visible with a reason, but do not offer invalid arguments or repeat them from history.
fn device_suggestion(device: DeviceCommands, row: &mut Suggestion, recent: bool) -> bool {
    let name = row.line.split_whitespace().next().unwrap_or_default();
    let Some(description) = device.description(name) else { return true };
    if (row.kind == SuggestionKind::Argument || recent)
        && let Ok(command) = command::parse(&row.line)
        && device.blocked(&command).is_some()
    {
        return false;
    }
    row.description = description;
    if device.unavailable(name).is_some() {
        row.usage.clear();
    } else {
        match name {
            "shuffle" => row.usage = "shuffle [off|tracks]".into(),
            "repeat" => row.usage = "repeat [off|all|one]".into(),
            _ => {}
        }
    }
    true
}

/// A suggestion as the list shows it, with the keys bound to it.
fn item(suggestion: &Suggestion, keys: Vec<String>) -> Item {
    let arguments = match suggestion.kind {
        SuggestionKind::Command if suggestion.line == "eq" => String::new(),
        // The usage without the name: what the command takes.
        SuggestionKind::Command => {
            suggestion.usage.strip_prefix(&suggestion.label).unwrap_or_default().trim().to_string()
        }
        SuggestionKind::Argument => String::new(),
    };
    Item {
        cover: None,
        name: suggestion.label.clone().into(),
        matches: suggestion.ranges.clone(),
        arguments: arguments.into(),
        description: suggestion.description.into(),
        state: None,
        keys: keys.into_iter().map(Into::into).collect(),
        keys_lit: Vec::new(),
    }
}

/// The completion and the hint for `text` with `suggestions`, of which `selected` is
/// chosen: the dimmed rest is that of the chosen one, or of the best one while none is
/// chosen, when it continues what is typed.
fn assist(text: &str, suggestions: &[Suggestion], selected: Option<usize>) -> Assist {
    let typed = text.trim_start();
    let chosen = selected.and_then(|index| suggestions.get(index)).or_else(|| suggestions.first());
    let Some(chosen) = chosen.filter(|_| !typed.is_empty()) else { return Assist::default() };
    if chosen.kind == SuggestionKind::Argument && chosen.line.starts_with("source ") {
        return Assist::default();
    }
    if chosen.line.starts_with("plugin ") && !typed.starts_with("plugin ") {
        return Assist { completion: chosen.label.strip_prefix(typed).unwrap_or_default().to_owned(), hint: None };
    }
    // A space lists actions. Enter still opens Sound until the user picks one.
    if selected.is_none()
        && chosen.kind == SuggestionKind::Argument
        && let Some(spec) = command::find(typed.trim_end()).filter(|spec| spec.has_actions())
    {
        return Assist {
            completion: String::new(),
            hint: Some(format!("{}   {}", spec.name, spec.localized_description())),
        };
    }
    let completion = if selected.is_none() && (needs_value(text) || matches!(eq_query(text), Some(("preset", "")))) {
        String::new()
    } else {
        chosen.line.strip_prefix(typed).unwrap_or_default().trim_end().to_string()
    };
    // Command rows already give the full usage and description. Keep the
    // syntax above argument choices, where the row only names the value.
    let hint = (chosen.kind == SuggestionKind::Argument).then(|| {
        if chosen.description.is_empty() {
            chosen.usage.clone()
        } else {
            format!("{}   {}", chosen.usage, chosen.description)
        }
    });
    Assist { completion, hint }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_describes_what_enter_does_and_when_shift_can_keep_it_open() {
        for (text, expected) in [
            ("", ("Close", false)),
            ("hist", ("Run", false)),
            ("shuf", ("Run", true)),
            ("vol 30", ("Run", true)),
            ("see", ("Complete", false)),
            ("open-folder", ("Run", false)),
        ] {
            assert_eq!(palette_for(text).enter_hint(text), expected, "{text}");
        }
    }

    fn for_device(text: &str, device: DeviceCommands) -> Palette {
        let mut palette = palette_for(text);
        palette.device = Some(device);
        palette.filter_source_commands(text, SourceActions { selected: true, ..Default::default() });
        palette
    }

    #[test]
    fn a_device_offers_only_track_shuffle_and_supported_repeat_modes() {
        let device = DeviceCommands { shuffle: true, repeat: true, ..Default::default() };
        for (text, modes) in [("shuffle ", &["off", "tracks"][..]), ("repeat ", &["off", "all", "one"][..])] {
            let palette = for_device(text, device);
            assert_eq!(palette.suggestions.len(), modes.len());
            assert!(palette.suggestions.iter().all(|row| modes.contains(&row.label.as_str())));
            assert!(
                palette.suggestions.iter().all(|row| !row.usage.contains("albums") && !row.usage.contains("block"))
            );
            assert!(for_device(text, DeviceCommands::default()).suggestions.is_empty());
        }
        for line in ["repeat block", "shuffle albums"] {
            let mut palette = for_device(line, device);
            assert_eq!(palette.take(line), Taken::Run(command::parse(line).unwrap()));
            assert!(device.blocked(&command::parse(line).unwrap()).is_some());
        }
    }

    #[test]
    fn an_unknown_device_volume_is_not_zero_or_muted() {
        let device = DeviceCommands::default();
        for name in ["volume", "mute", "shuffle", "repeat", "seek", "queue-clear", "resume-library"] {
            let palette = for_device(name, device);
            let row = palette.suggestions.iter().find(|row| row.label == name).unwrap();
            assert_eq!(row.description, device.description(name).unwrap());
            let state = Watched { device: Some(device), ..Watched::default() };
            assert_eq!(state_of(row, Some(&state), LoginState::Off, false), None);
        }
    }

    #[test]
    fn result_shortcuts_are_not_palette_commands_or_recent_suggestions() {
        let mut usage = CommandUsage::default();
        for line in ["pick-result 2 queue", "open-in-window artist", "show-in-window genre", "show-window"] {
            usage.record(line, SystemTime::now());
        }
        for service in [false, true] {
            for typed in [
                "",
                "pick-res",
                "open-in-window ",
                "show-in-window a",
                "pick-result 2 queue",
                "open-in-window artist",
                "show-in-window genre",
            ] {
                let mut palette = palette_used(typed, &usage);
                palette.filter_source_commands(typed, SourceActions { service, ..Default::default() });
                assert!(
                    !palette.suggestions.iter().any(|row| matches!(
                        row.line.split_whitespace().next(),
                        Some("pick-result" | "open-in-window" | "show-in-window")
                    )),
                    "{typed}"
                );
                if typed.is_empty() {
                    assert_eq!(palette.recent, 1);
                    assert_eq!(palette.suggestions[0].line, "show-window");
                } else if command::parse(typed).is_ok_and(|cmd| !matches!(cmd, Command::ShowInWindow(None))) {
                    assert_eq!(palette.take(typed), Taken::Invalid, "{typed}");
                    assert!(palette.message.is_none());
                    assert!(result_command(typed).is_some());
                }
            }
        }
        for typed in ["open-in-window", "show-in-window"] {
            let mut palette = palette_for(typed);
            palette.filter_source_commands(typed, SourceActions::default());
            assert_eq!(palette.take(typed), Taken::Run(Command::ShowInWindow(None)));
        }
    }

    #[test]
    fn typed_result_commands_show_the_search_binding_or_explain_the_missing_key() {
        let config = honeyamp_core::config::Config::from_toml("[keymap.search]\n\"<C-t>\" = \"pick-result 12\"\n")
            .unwrap()
            .config;
        let hint = |typed| result_hint(&config.keymap, &result_command(typed).unwrap(), None);
        let reason = honeyamp_i18n::tr("app-result");
        assert_eq!(hint("pick-result 12"), PaletteHint::Usage(format!("{} · {reason}", cap("<C-t>")).into()));
        assert_eq!(hint("pick-result 13"), PaletteHint::Usage(honeyamp_i18n::tr("app-bind-result").into()));
        assert_eq!(hint("show-in-window artist"), hint("open-in-window artist"));
        assert_eq!(result_command("play"), None);
    }

    #[test]
    fn result_shortcuts_stay_in_the_key_guide_without_targeting_hidden_rows() {
        let mut palette = palette_for("");
        palette.mode = PaletteMode::Keys;
        palette.context = Context::Search;
        palette.rows = key_sheet::key_rows(
            &Keymap::default(),
            KeyLayer::default(),
            Context::Search,
            "",
            None,
            &CommandUsage::default(),
            SystemTime::now(),
        );
        for line in ["pick-result 1", "pick-result 2 queue", "open-in-window", "open-in-window artist"] {
            let command = command::parse(line).unwrap();
            palette.selected =
                Some(palette.rows.iter().position(|row| row.action.command() == Some(&command)).unwrap());
            assert_eq!(palette.take(""), Taken::Invalid, "{line}");
            assert_eq!(
                palette.keys_content("", None).hint,
                Some(PaletteHint::Usage(honeyamp_i18n::tr("app-result").into()))
            );
        }
    }

    #[test]
    fn only_a_source_with_like_actions_lists_the_toggle() {
        for (selected, likes, playing) in
            [(false, false, false), (true, false, true), (true, true, false), (true, true, true)]
        {
            let mut palette = palette_for("");
            palette.filter_source_commands(
                "",
                SourceActions { selected, likes, playing_like: playing, ..Default::default() },
            );
            assert!(!palette.suggestions.iter().any(|row| row.line == "sync"));
            assert_eq!(palette.suggestions.iter().any(|row| row.line == "like"), likes);
            assert_eq!(palette.suggestions.iter().any(|row| row.line == "like-playing"), playing);
            assert_eq!(palette.suggestions.iter().any(|row| row.line == "resume-library"), selected);
        }
    }

    #[test]
    fn streaming_palette_keeps_switching_and_transport_but_drops_local_actions() {
        let mut palette = palette_for("");
        palette.hide_unavailable(|cmd| !matches!(cmd, Command::OpenFolder | Command::CopyFile | Command::SearchNext));
        palette.filter_source_commands("", SourceActions { selected: true, service: true, ..Default::default() });
        let listed = |name: &str| palette.suggestions.iter().any(|row| row.line.trim() == name);
        assert!(listed("source") && listed("next") && listed("view"));
        assert!(listed("sync") && listed("data-saver"));
        assert!(!listed("dig") && !listed("queue-random-album") && !listed("rescan-library"));
        assert!(!listed("open-folder") && !listed("copy-file") && !listed("filter-next"));
    }

    #[test]
    fn streaming_palette_keeps_only_the_running_library_build_and_its_stop_action() {
        for building in [false, true] {
            let actions = || SourceActions { service: true, selected: true, building, ..Default::default() };
            let mut status = palette_for("build-caches");
            status.hide_unavailable(|cmd| !crate::dispatch::needs_local_library(cmd, building));
            status.filter_source_commands("build-caches", actions());
            assert_eq!(status.suggestions.iter().any(|row| row.line == "build-caches"), building);
            let mut palette = palette_for("build-caches ");
            palette.hide_unavailable(|cmd| !crate::dispatch::needs_local_library(cmd, building));
            palette.filter_source_commands("build-caches ", actions());
            let visible: Vec<_> = palette.suggestions.iter().map(|row| row.line.as_str()).collect();
            if building {
                assert_eq!(visible, ["build-caches stop"]);
                assert_eq!(palette.take("build-caches stop"), Taken::Run(command::parse("build-caches stop").unwrap()));
            } else {
                assert!(visible.is_empty());
            }
        }
    }

    #[test]
    fn nothing_typed_lists_every_command_without_a_completion() {
        let found = suggestions("", &[]);
        assert_eq!(found.len(), command::commands().len() + 2, "every command plus dig and source");
        assert!(found.iter().any(|s| s.line == "dig "));
        assert_eq!(assist("", &found, None), Assist::default());
    }

    #[test]
    fn the_best_suggestion_completes_what_is_typed() {
        let found = suggestions("reload-c", &[]);
        let help = assist("reload-c", &found, None);
        assert_eq!(help.completion, "onfig");
        assert!(help.hint.is_none());
        let values = suggestions("network ", &[]);
        assert!(assist("network ", &values, None).hint.is_some_and(|hint| hint.starts_with(&values[0].usage)));
    }

    #[test]
    fn a_chosen_suggestion_completes_instead() {
        let found = suggestions("queue", &[]);
        let at = found.iter().position(|suggestion| suggestion.label == "queue-clear").expect("listed");
        assert_eq!(assist("queue", &found, Some(at)).completion, "-clear");
    }

    /// The keys shown for the suggestion with `label` among those for `text`.
    fn keys_of(keymap: &Keymap, context: Context, text: &str, label: &str) -> Vec<String> {
        let found = suggestions(text, &["Albums", "Artists"]);
        let suggestion = found.iter().find(|suggestion| suggestion.label == label).expect("suggested");
        suggestion_shortcuts(keymap, context, suggestion, None)
    }

    /// A key as the palette names it on this system (`⌘→`, `Alt+→`).
    fn cap(keys: &str) -> String {
        let sequence: KeySequence = keys
            .parse::<honeyamp_core::keys::KeyTokens>()
            .expect("valid keys")
            .resolve(honeyamp_core::keys::KeyStroke::plain(Key::Char(',')));
        keys_text(sequence.strokes())
    }

    #[test]
    fn suggestions_show_their_keys() {
        let keymap = Keymap::default();
        let next = if cfg!(target_os = "macos") { "<D-Right>" } else { "<A-Right>" };
        assert_eq!(keys_of(&keymap, Context::Grid, "next", "next"), ["]".to_string(), cap(next)]);
        assert_eq!(keys_of(&keymap, Context::Grid, "shuffle", "shuffle"), ["s"]);
        assert_eq!(keys_of(&keymap, Context::Grid, "view al", "Albums"), ["g a"]);
        assert_eq!(keys_of(&keymap, Context::Grid, "toggle-lyrics-f", "toggle-lyrics-fullscreen"), ["f"]);
        assert_eq!(keys_of(&keymap, Context::Grid, "rescan", "rescan-library"), [", R"]);
        assert!(keys_of(&keymap, Context::Grid, "play", "play").is_empty(), "nothing is bound to it");
    }

    #[test]
    fn a_command_without_its_argument_shows_a_key_per_command() {
        let keymap = Keymap::default();
        let mut seek = keys_of(&keymap, Context::Grid, "seek", "seek");
        seek.sort();
        assert_eq!(seek, ["e", "w"]);
        let mut panels = keys_of(&keymap, Context::Grid, "toggle-panel", "toggle-panel");
        panels.sort();
        assert_eq!(panels, [", h", ", l"]);
    }

    #[test]
    fn keys_follow_the_context_the_palette_was_opened_from() {
        let keymap = Keymap::default();
        assert_eq!(keys_of(&keymap, Context::LyricsFullscreen, "lyrics-visual", "lyrics-visual"), ["v"]);
        assert!(keys_of(&keymap, Context::Grid, "lyrics-visual", "lyrics-visual").is_empty(), "v is the screen's own");
        // The volume keys are the same over the lyrics; `<` and `>` move the lyrics there.
        let volume = keys_of(&keymap, Context::Lyrics, "volume", "volume");
        assert!(volume.iter().any(|key| key == "+") && volume.iter().any(|key| key == "-"), "{volume:?}");
        let mut lyrics = keys_of(&keymap, Context::Lyrics, "lyrics-offset", "lyrics-offset");
        lyrics.sort();
        assert_eq!(lyrics, ["<", ">"]);
        let mut grid = keys_of(&keymap, Context::Grid, "lyrics-offset", "lyrics-offset");
        grid.sort();
        assert_eq!(grid, lyrics);
        // Text entry keeps plain letters; its own bindings are still shown.
        assert!(keys_of(&keymap, Context::Filter, "shuffle", "shuffle").is_empty());
        assert!(keys_of(&keymap, Context::Search, "shuffle", "shuffle").is_empty());
        assert_eq!(keys_of(&keymap, Context::Search, "play-next", "play-next"), [cap("<C-Enter>")]);
    }

    #[test]
    fn keys_the_user_bound_are_shown() {
        let config = honeyamp_core::config::Config::from_toml("[keymap.global]\ns = \"\"\nS = \"shuffle\"\n")
            .expect("valid config")
            .config;
        assert_eq!(keys_of(&config.keymap, Context::Grid, "shuffle", "shuffle"), ["S"]);
    }

    #[test]
    fn arguments_are_suggested_after_the_name() {
        let found = suggestions("view re", &["Albums", "Recently added"]);
        assert_eq!(found.first().map(|suggestion| suggestion.line.as_str()), Some("view Recently added"));
        assert_eq!(item(&found[0], Vec::new()).arguments.as_ref(), "");
        let seek = suggestions("seek", &[]);
        assert!(item(&seek[0], Vec::new()).arguments.starts_with('<'), "{:?}", item(&seek[0], Vec::new()));
    }

    #[test]
    fn abbreviated_source_filters_sources_when_it_ranks_first() {
        let text = "sou ya";
        let mut palette = palette_for(text);
        let query = palette.source_query(text).unwrap();
        assert_eq!(query, "ya");
        let sources = std::collections::BTreeMap::from([("music".into(), "Yard Music".into())]);
        palette.list_sources(query, sources, None);
        assert_eq!(palette.take(text), Taken::Source(Some("music".into())));
        palette.list_sources("missing", Default::default(), None);
        assert_eq!(palette.take("sou missing"), Taken::Invalid);
        assert!(palette.message.is_none());
        assert_eq!(palette_for("sou").source_query("sou"), None);
        assert_eq!(palette_for("s ya").source_query("s ya"), None);
    }

    #[test]
    fn source_picker_prefers_a_typed_destination_to_a_partial_current_match() {
        let sources = std::collections::BTreeMap::from([
            ("radio".to_owned(), "Radio".to_owned()),
            ("radio-plus".to_owned(), "Radio Plus".to_owned()),
            ("sky".to_owned(), "Music".to_owned()),
            ("sky-plus".to_owned(), "Music Plus".to_owned()),
            ("local".to_owned(), "Cloud".to_owned()),
        ]);
        for (query, current, expected) in [
            ("Radio", "radio-plus", Some("radio")),
            ("plugin radio", "radio-plus", Some("radio")),
            ("sky", "sky-plus", Some("sky")),
            ("local", "local", None),
            ("lo", "local", None),
            ("plugin local", "radio", Some("local")),
            ("rad", "radio-plus", Some("radio-plus")),
        ] {
            let text = format!("sou {query}");
            let mut palette = palette_for(&text);
            palette.list_sources(query, sources.clone(), Some(current.into()));
            assert_eq!(palette.take(&text), Taken::Source(expected.map(str::to_owned)), "{query}");
        }
    }

    #[test]
    fn source_picker_matches_names_and_keeps_plugin_ids_distinct() {
        let mut palette = palette_for("sourc");
        assert_eq!(palette.take("sourc"), Taken::Fill("source ".into()));
        let sources =
            std::collections::BTreeMap::from([("local".into(), "Radio".into()), ("other".into(), "Radio".into())]);
        palette.list_sources("", sources.clone(), Some("other".into()));
        assert_eq!(palette.take("source"), Taken::Source(Some("other".into())));
        assert!(palette.completion("source").is_empty());
        assert_eq!(palette.action_descriptions.len(), 2);
        palette.selected = Some(0);
        assert_eq!(palette.take("source "), Taken::Source(None));
        palette.list_sources("RAD", sources.clone(), None);
        assert_eq!(palette.take("source RAD"), Taken::Source(Some("local".into())));
        palette.list_sources("missing", sources, None);
        assert_eq!(palette.take("source missing"), Taken::Invalid);
    }

    /// A palette as it would be with `text` typed, outside a running app.
    pub(super) fn palette_for(text: &str) -> Palette {
        palette_used(text, &CommandUsage::default())
    }

    /// A palette with `text` typed after the commands of `usage` were run.
    fn palette_used(text: &str, usage: &CommandUsage) -> Palette {
        let mut palette = Palette {
            device: None,
            service_keys: None,
            grid_keys: None,
            hidden_actions: Vec::new(),
            track_station: None,
            dig: None,
            scroll: None,
            suggestions: Vec::new(),
            action_descriptions: HashMap::new(),
            aliases: Default::default(),
            recent: 0,
            selected: None,
            context: Context::Grid,
            message: None,
            arguments: None,
            mode: PaletteMode::Commands,
            rows: Vec::new(),
            chord: None,
        };
        palette.list_commands(text, &[], Vec::new(), usage, SystemTime::now());
        palette
    }

    #[test]
    fn service_palette_filters_item_actions_and_their_aliases_by_owner() {
        let mut palette = palette_for("");
        palette.context = Context::Search;
        let blocked = "plugin music radio";
        let other = "plugin other radio";
        palette.hide_actions([command::parse(blocked).unwrap()]);
        palette.aliases.insert(blocked.into(), "track-wave".into());
        let mut usage = CommandUsage::default();
        let now = SystemTime::now();
        usage.record(blocked, now);
        for typed in ["", "track-wave", "plugin music", "plugin "] {
            let actions = vec![
                (blocked.into(), "Track radio".into(), String::new()),
                (other.into(), "Radio".into(), String::new()),
            ];
            palette.list_commands(typed, &[], actions, &usage, now);
            palette.filter_source_commands(typed, SourceActions { service: true, ..Default::default() });
            assert!(!palette.suggestions.iter().any(|row| row.line == blocked));
            if typed == "plugin " {
                assert!(palette.suggestions.iter().any(|row| row.line == other));
            }
        }
    }

    #[test]
    fn plugin_actions_run_by_label_or_command_without_appending_search_words() {
        let mut palette = palette_for("");
        let line = "plugin example.echo hello";
        let expected = Taken::Run(command::parse(line).unwrap());
        for text in ["plugin ", "plugin example.echo he", line, "example.echo", "hello", "Show greeting"] {
            let actions = vec![(line.into(), "Show greeting".into(), "Say hello".into())];
            palette.list_commands(text, &[], actions, &CommandUsage::default(), SystemTime::now());
            assert_eq!(palette.suggestions[0].label, "Show greeting", "{text}");
            assert_eq!(palette.action_descriptions[line], "Say hello");
            assert_eq!(palette.take(text), expected, "{text}");
        }
    }

    #[test]
    fn plugin_alias_runs_the_canonical_action_and_cannot_override_play() {
        let line = "plugin example.pad listen";
        let mut palette = palette_for("");
        let actions = vec![(line.to_owned(), "Controller".to_owned(), "Switch controller".to_owned())];
        for alias in ["toggle-gamepad", "play"] {
            palette.aliases.insert(line.into(), alias.into());
            palette.list_commands(alias, &[], actions.clone(), &CommandUsage::default(), SystemTime::now());
            if alias == "toggle-gamepad" {
                let hint = assist("toggle-g", &palette.suggestions, Some(0));
                assert_eq!(hint.completion, "amepad");
                assert!(hint.hint.is_none());
            }
            let expected = if alias == "play" { "play" } else { line };
            assert_eq!(palette.take(alias), Taken::Run(command::parse(expected).unwrap()));
        }
        palette.aliases.insert(line.into(), "toggle-gamepad".into());
        palette.aliases.insert("plugin other listen".into(), "toggle-gamepad".into());
        palette.list_commands("", &[], actions, &CommandUsage::default(), SystemTime::now());
        assert!(!palette.suggestions.iter().any(|s| s.label == "toggle-gamepad"));
    }

    #[test]
    fn plugin_short_names_complete_and_run_only_the_named_plugins_actions() {
        let mut palette = palette_for("");
        let login = "plugin example.music login";
        let status = "plugin example.music soloist-status";
        let actions = vec![
            (login.into(), "Connect".into(), "Start sign-in".into()),
            (status.into(), "Check device".into(), String::new()),
            ("plugin other.player login".into(), "music login".into(), String::new()),
        ];
        let mut usage = CommandUsage::default();
        let now = SystemTime::now();
        usage.record("plugin other.player login", now);
        for (text, completion, expected) in [
            ("music lo", "gin", login),
            ("music login", "", login),
            ("music soloist-", "status", status),
            ("music soloist-status", "", status),
        ] {
            palette.list_commands(text, &[], actions.clone(), &usage, now);
            assert_eq!(palette.suggestions.len(), 1, "{text}");
            assert_eq!(palette.completion(text), completion);
            assert_eq!(palette.take(text), Taken::Run(command::parse(expected).unwrap()));
        }
        palette.list_commands("music ", &[], actions.clone(), &usage, now);
        assert_eq!(palette.suggestions.len(), 2);
        palette.list_commands("music missing", &[], actions, &usage, now);
        assert_eq!(palette.take("music missing"), Taken::Invalid);
    }

    #[test]
    fn plugin_short_names_respect_existing_action_aliases() {
        let mut palette = palette_for("");
        let line = "plugin example.other open";
        palette.aliases.insert(line.into(), "music".into());
        let actions = vec![
            ("plugin example.music login".into(), "Connect".into(), String::new()),
            (line.into(), "Open".into(), String::new()),
        ];
        for (text, expected) in [("music", Taken::Run(command::parse(line).unwrap())), ("music login", Taken::Invalid)]
        {
            palette.list_commands(text, &[], actions.clone(), &CommandUsage::default(), SystemTime::now());
            assert_eq!(palette.take(text), expected, "{text}");
        }
    }

    #[test]
    fn duplicate_plugin_suffixes_require_full_commands_and_builtins_keep_priority() {
        let mut palette = palette_for("");
        let actions = vec![
            ("plugin one.music login".into(), "Connect".into(), String::new()),
            ("plugin two.music save".into(), "Save".into(), String::new()),
            ("plugin one.volume up".into(), "Volume".into(), String::new()),
        ];
        for (text, expected) in [
            ("music login", Taken::Invalid),
            ("plugin one.music login", Taken::Run(command::parse("plugin one.music login").unwrap())),
            ("volume 30", Taken::Run(command::parse("volume 30").unwrap())),
        ] {
            palette.list_commands(text, &[], actions.clone(), &CommandUsage::default(), SystemTime::now());
            assert_eq!(palette.take(text), expected, "{text}");
        }
    }

    #[test]
    fn plugin_labels_cannot_redirect_commands() {
        let mut palette = palette_for("");
        let mut usage = CommandUsage::default();
        let line = "plugin example.other run";
        let now = SystemTime::now();
        usage.record(line, now);
        for text in ["seek", "vol 30", "plugin example.echo"] {
            let expected = palette_for(text).take(text);
            let actions = vec![(line.into(), text.into(), String::new())];
            palette.list_commands(text, &[], actions, &usage, now);
            assert_eq!(palette.take(text), expected, "{text}");
        }
    }

    #[test]
    fn plugin_history_uses_the_current_label_and_drops_unavailable_actions() {
        let mut palette = palette_for("");
        let mut usage = CommandUsage::default();
        let line = "plugin example.echo hello";
        let now = SystemTime::now();
        usage.record(line, now);
        let actions = vec![(line.into(), "Greeting".into(), String::new())];
        palette.list_commands("", &[], actions, &usage, now);
        assert_eq!(palette.suggestions[0].label, "Greeting");
        assert_eq!(palette.suggestions.iter().filter(|s| s.line == line).count(), 1);
        palette.list_commands("", &[], Vec::new(), &usage, now);
        assert!(palette.suggestions.iter().all(|s| s.line != line));
    }

    #[test]
    fn looking_up_a_key_from_another_area_cannot_act_on_the_current_selection() {
        let mut palette = palette_for("");
        palette.mode = PaletteMode::Keys;
        let keymap = Keymap::default();
        for (text, here, elsewhere) in
            [("open-folder", Context::Grid, Context::Queue), ("copy-selection", Context::Global, Context::Search)]
        {
            palette.rows = key_sheet::key_rows(
                &keymap,
                KeyLayer::default(),
                Context::Grid,
                text,
                None,
                &CommandUsage::default(),
                SystemTime::now(),
            );
            let find = |context| palette.rows.iter().position(|row| row.context == context).unwrap();
            palette.selected = Some(find(elsewhere));
            assert_eq!(palette.take(text), Taken::Invalid);
            assert_eq!(palette.keys_content(text, None).summary.as_ref(), "Not available here");
            palette.selected = palette.rows.iter().position(|row| row.context == here);
            assert_eq!(palette.take(text), Taken::Run(command::parse(text).unwrap()));
        }
        let done = PaletteHint::Done("Shuffle on".into());
        palette.set_message(done.clone());
        assert_eq!(palette.keys_content("", None).hint, Some(done));
    }

    #[test]
    fn commands_run_often_rank_first_among_matches_alike() {
        let mut usage = CommandUsage::default();
        let labels = |palette: &Palette| -> Vec<String> {
            palette.suggestions.iter().map(|suggestion| suggestion.label.clone()).collect()
        };
        // Unused, the shortest name that the text begins comes first.
        assert_eq!(palette_for("toggle-").suggestions[0].label, "toggle-panel");
        for _ in 0..3 {
            usage.record("toggle-waveform", SystemTime::now());
        }
        let after = palette_used("toggle-", &usage);
        assert_eq!(after.suggestions[0].label, "toggle-waveform", "{:?}", labels(&after));
        assert_eq!(after.selected, Some(0), "the best is selected: Enter runs it");
        // Nothing typed: the commands used first, then the rest in help order.
        assert_eq!(palette_used("", &usage).suggestions[0].label, "toggle-waveform");
        // What is typed exactly stays first, however much another is used.
        let mut used = CommandUsage::default();
        for _ in 0..20 {
            used.record("play-pause", SystemTime::now());
        }
        assert_eq!(palette_used("play", &used).suggestions[0].label, "play");
        // A better kind of match is not overtaken: a prefix beats a scattered match.
        let mut scattered = CommandUsage::default();
        for _ in 0..50 {
            scattered.record("toggle-panel left", SystemTime::now());
        }
        assert_eq!(palette_used("tog", &scattered).suggestions[0].label.split('-').next(), Some("toggle"));
    }

    #[test]
    fn eq_opens_the_editor_and_lists_its_actions_only_after_a_space() {
        let prefix = palette_for("e");
        assert_eq!(prefix.selected, Some(0));
        assert_eq!(prefix.suggestions[0].line, "eq");
        let mut bare = palette_for("eq");
        assert_eq!(bare.selected, Some(0));
        assert_eq!(bare.completion("eq"), "");
        let row = item(&bare.suggestions[0], Vec::new());
        assert!(row.arguments.is_empty());
        assert_eq!(row.description.as_ref(), honeyamp_i18n::tr("command-eq"));
        assert_eq!(bare.take("eq"), Taken::Run(Command::OPEN_SOUND));

        let keymap = Keymap::default();
        assert_eq!(keys_of(&keymap, Context::Grid, "eq", "eq"), ["g e"]);
        assert!(keys_of(&keymap, Context::Grid, "eq ", "gain").is_empty());
        for text in ["eq ", "dsp ", "speed ", "compressor "] {
            let help = format!("help {}", text.trim());
            assert_eq!(palette_for(&help).take(&help), Taken::Fill(text.into()));
            let mut list = palette_for(text);
            assert_eq!(list.selected, None);
            assert!(list.len() > 1);
            assert!(assist(text, &list.suggestions, None).hint.is_some());
            assert_eq!(list.completion(text), "");
            assert_eq!(list.take(text), Taken::Run(command::parse(text).unwrap()));
            list.step(true);
            assert!(!list.completion(text).is_empty());
        }
        let eq = palette_for("eq ");
        assert!(eq.suggestions.iter().all(|row| !row.description.is_empty() && !row.usage.contains("ACTION")));
        let gain = palette_for("eq gain ");
        let row = item(&gain.suggestions[0], Vec::new());
        assert_eq!(row.arguments.as_ref(), "gain <-12..12>");
        assert_eq!(row.description.as_ref(), honeyamp_i18n::tr("sound-gain"));
    }

    #[test]
    fn sound_values_require_typing_or_an_explicit_choice_even_with_history() {
        let mut history = CommandUsage::default();
        history.record("eq assign off", SystemTime::now());
        for text in [
            "eq assign ",
            " eq  assign  ",
            "eq assign o",
            "eq gain ",
            "eq band ",
            "speed link ",
            "rate ",
            "compressor ratio ",
        ] {
            let mut palette = palette_used(text, &history);
            assert_eq!(palette.selected, None, "{text}");
            assert_eq!(palette.completion(text), "");
            assert_eq!(palette.take(text), Taken::Invalid, "{text}");
            assert!(palette.message.is_some());
        }
        let text = "eq assign ";
        let mut palette = palette_used(text, &history);
        palette.step(true);
        assert_eq!(palette.take(text), Taken::Run(command::parse("eq assign off").unwrap()));
        assert_eq!(palette_for("eq assign").take("eq assign"), Taken::Fill(text.into()));
        assert_eq!(palette_for("eq gai").take("eq gai"), Taken::Fill("eq gain ".into()));
    }

    #[test]
    fn preset_choices_keep_the_bare_picker_and_complete_names_with_spaces() {
        for (query, expected) in [
            ("", "eq preset"),
            ("Warm b", "eq preset Warm bass"),
            ("Warm", "eq preset Warm"),
            ("warm", "eq preset Warm"),
            ("missing", "eq preset missing"),
        ] {
            let text = format!("eq preset {query}");
            let mut palette = palette_for(&text);
            palette.list_presets(query, vec!["Warm bass".into(), "Warm".into()]);
            assert_eq!(palette.selected, (!query.is_empty() && query != "missing").then_some(0));
            assert_eq!(palette.take(&text), Taken::Run(command::parse(expected).unwrap()));
        }
        let mut actions = palette_for("eq ");
        let count = actions.len();
        actions.list_bands("eq ", 3);
        assert_eq!(actions.len(), count);
        assert!(actions.suggestions.iter().any(|row| row.usage == "eq band <on|off|1..3>"));
        let text = "eq band ";
        let mut palette = palette_for(text);
        palette.list_bands(text, 3);
        assert!(palette.suggestions.iter().all(|row| row.usage == "eq band <on|off|1..3>"));
        assert_eq!(palette.suggestions.len(), 5);
        assert_eq!(palette.take(text), Taken::Invalid);
        palette.step(false);
        assert_eq!(palette.take(text), Taken::Run(command::parse("eq band 3").unwrap()));
    }

    #[test]
    fn completing_the_selected_row_keeps_it_selected_without_adding_arguments() {
        for text in ["play", "network off", "eq", "eq on", "eq gain 4", "volume 30"] {
            let mut list = palette_for(text);
            assert_eq!(list.selected, Some(0), "{text}");
            assert_eq!(list.completion(text), "");
            assert_eq!(list.take(text), Taken::Run(command::parse(text).unwrap()), "{text}");
        }
        let mut default = palette_for("eq ");
        assert_eq!(default.selected, None);
        assert_eq!(default.take("eq "), Taken::Run(Command::OPEN_SOUND));
    }

    #[test]
    fn the_best_suggestion_is_selected_and_return_runs_it() {
        // Not a command: the best suggestion is selected and runs, no error.
        let mut typed = palette_for("pp");
        assert_eq!(typed.selected, Some(0));
        let best = typed.suggestions[0].line.clone();
        assert_eq!(typed.take("pp"), Taken::Run(command::parse(&best).expect("a command")));
        assert!(typed.message.is_none());
        // Arguments typed after the name go with the command taken.
        let mut volume = palette_for("vol 30");
        assert_eq!(volume.suggestions[0].label, "volume");
        assert_eq!(volume.take("vol 30"), Taken::Run(Command::Volume(command::Change::To(30))));
        // A complete command keeps its own row highlighted.
        assert_eq!(palette_for("play").selected, Some(0));
        assert_eq!(palette_for("").selected, None);
        // The arrows still move the selection; an edit puts it back on the first row.
        let mut moved = palette_for("togg");
        assert_eq!(moved.selected, Some(0));
        moved.step(true);
        assert_eq!(moved.selected, Some(1));
        assert_eq!(palette_for("toggl").selected, Some(0));
        // Nothing fits: the palette says so, without guesses.
        let mut nothing = palette_for("zzqqxx");
        assert!(nothing.suggestions.is_empty());
        assert_eq!(nothing.take("zzqqxx"), Taken::Invalid);
        assert_eq!(nothing.message, Some(PaletteHint::Error("unknown command `zzqqxx`".into())));
    }

    #[test]
    fn return_runs_optional_arguments_by_default_and_respects_explicit_choices() {
        for input in ["hist", "history-sync", "history-sync "] {
            assert_eq!(palette_for(input).take(input), Taken::Run(Command::HistorySync));
        }
        let mut options = palette_for("history-sync ");
        options.step(true);
        assert_eq!(options.take("history-sync "), Taken::Run(Command::HistorySyncOff));
        assert_eq!(palette_for("hist off").take("hist off"), Taken::Run(Command::HistorySyncOff));
        assert_eq!(palette_for("shuf").take("shuf"), Taken::Run(command::parse("shuffle").unwrap()));
    }

    #[test]
    fn return_takes_what_the_field_shows() {
        // The rest of `toggle-waveform` is shown dimmed: Return runs it.
        assert_eq!(palette_for("toggle-wave").take("toggle-wave"), Taken::Run(Command::ToggleWaveform));
        // A command that needs an argument goes into the field instead.
        assert_eq!(palette_for("see").take("see"), Taken::Fill("seek ".into()));
        // A whole command runs as typed, even when a longer one starts with it.
        assert_eq!(palette_for("play").take("play"), Taken::Run(Command::Play));
        assert_eq!(palette_for("volume 30").take("volume 30"), Taken::Run(Command::Volume(command::Change::To(30))));
        // Nothing continues it: the error is shown.
        let mut wrong = palette_for("nonsense");
        assert_eq!(wrong.take("nonsense"), Taken::Invalid);
        assert!(matches!(wrong.message, Some(PaletteHint::Error(_))));
        assert_eq!(palette_for("").take("  "), Taken::Nothing);
        // A chosen suggestion wins over the text.
        let mut chosen = palette_for("queue");
        let at = chosen.suggestions.iter().position(|suggestion| suggestion.label == "queue-clear").expect("listed");
        chosen.select(at);
        assert_eq!(chosen.take("queue"), Taken::Run(Command::QueueClear));
    }

    /// The value shown beside the suggestion with `label` among those for `text`.
    fn state_shown(text: &str, label: &str, live: &Watched) -> Option<String> {
        let found = suggestions(text, &[]);
        let suggestion = found.iter().find(|suggestion| suggestion.label == label).expect("suggested");
        state_of(suggestion, Some(live), LoginState::Off, false)
    }

    #[test]
    fn lyrics_source_marks_only_the_remembered_choice() {
        let mut live = Watched::default();
        assert_eq!(state_shown("lyrics-source", "lyrics-source", &live).as_deref(), Some("no local lyrics"));
        for (local, current, other) in [(true, "local", "auto"), (false, "auto", "local")] {
            live.lyrics_local = Some(local);
            assert_eq!(
                state_shown("lyrics-source", "lyrics-source", &live).as_deref(),
                Some(if local { "Local" } else { "auto" })
            );
            assert_eq!(state_shown("lyrics-source ", current, &live).as_deref(), Some("✓"));
            assert_eq!(state_shown("lyrics-source ", other, &live), None);
        }
    }

    #[test]
    fn commands_that_change_a_state_show_its_value() {
        use honeyamp_core::command::{LyricsSync, LyricsVisual};
        use honeyamp_core::queue::Shuffle;
        let mut live = Watched { volume: 45, shuffle: Shuffle::Albums, lyrics_offset: Some(200), ..Watched::default() };
        live.ui.zoom = 110;
        live.ui.waveform = true;
        live.ui.lyrics_visual = LyricsVisual::Glow;
        live.ui.lyrics_sync = LyricsSync::Lines;
        assert_eq!(state_shown("volume", "volume", &live).as_deref(), Some("45%"));
        assert_eq!(state_shown("shuffle", "shuffle", &live).as_deref(), Some("albums"));
        assert_eq!(state_shown("lyrics-offset", "lyrics-offset", &live).as_deref(), Some("+0.2 s · Track"));
        assert_eq!(state_shown("zoom", "zoom", &live).as_deref(), Some("110%"));
        assert_eq!(state_shown("toggle-waveform", "toggle-waveform", &live).as_deref(), Some("on"));
        assert_eq!(state_shown("lyrics-visual", "lyrics-visual", &live).as_deref(), Some("glow"));
        assert_eq!(state_shown("lyrics-sync", "lyrics-sync", &live).as_deref(), Some("by line"));
        assert_eq!(state_shown("lyrics-sync ", "lines", &live).as_deref(), Some("✓"));
        assert_eq!(state_shown("lyrics-sync ", "words", &live), None);
        assert_eq!(state_shown("launch-at-login", "launch-at-login", &live).as_deref(), Some("off"));
        assert_eq!(state_shown("data-saver", "data-saver", &live).as_deref(), Some("off"));
        assert_eq!(state_shown("data-saver ", "off", &live).as_deref(), Some("✓"));
        // An argument that is the value now.
        assert_eq!(state_shown("shuffle ", "albums", &live).as_deref(), Some("✓"));
        assert_eq!(state_shown("shuffle ", "tracks", &live), None);
        // Muted, the volume says so.
        let muted = Watched { muted: true, ..live.clone() };
        assert_eq!(state_shown("volume", "volume", &muted).as_deref(), Some("Muted"));
        // The cache build, while it runs.
        assert_eq!(state_shown("build-caches", "build-caches", &live), None);
        let mut progress = honeyamp_core::task::TaskProgress::started(honeyamp_core::task::TaskKind::CacheBuild);
        progress.fraction = Some(0.42);
        progress.eta = Some(std::time::Duration::from_secs(12 * 60));
        let building = Watched { cache_build: Some(progress), ..live.clone() };
        assert_eq!(
            state_shown("build-caches", "build-caches", &building).as_deref(),
            Some("Building caches · 42% · 12 min left")
        );
        // Commands without a state show nothing.
        assert_eq!(state_shown("next", "next", &live), None);
        assert_eq!(state_shown("goto-playing", "goto-playing", &live), None);
    }
}
