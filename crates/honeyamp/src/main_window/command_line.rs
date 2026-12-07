//! Help while a `:` command is typed: the list of suggestions from the core with the
//! keys bound to each, the completion Tab takes, and a line about the command.

use honeyamp_core::command::{self, Command, Suggestion, SuggestionKind};
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeySequence};
use honeyamp_ui::command_line::Suggestion as Item;

use super::key_sheet::sequence_text;

/// The most suggestions listed.
const LISTED: usize = 40;
/// The most keys shown for a suggestion.
const KEYS_SHOWN: usize = 2;

/// What the command line offers for the text typed so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Assist {
    /// The rest of the selected (or the best) suggestion, shown dimmed after the text.
    pub completion: String,
    /// A line above the list: the usage of the command.
    pub hint: Option<String>,
}

/// The suggestions for `text`, the whole content of the command line, best first;
/// `views` are the names of the views, for `view`.
pub(crate) fn suggestions(text: &str, views: &[&str]) -> Vec<Suggestion> {
    let mut found = command::suggest(text, views);
    found.truncate(LISTED);
    found
}

/// The keys that run what `suggestion` stands for, as the key sheet names them, at most
/// [`KEYS_SHOWN`]: those of `context` (where the command line was opened) first, then
/// the global ones that key of `context` does not hide. A suggestion that is a whole
/// command (`next`, `view Albums`, `shuffle`) shows the keys of exactly that command;
/// one that still needs an argument (`seek`, `toggle-panel`) shows the keys of the
/// command with any argument, each command once (`Shift-→` and `Shift-←` for `seek`,
/// not two keys that both seek forward). The simplest keys come first: fewer keys in
/// the sequence, fewer modifiers.
pub(crate) fn shortcuts(keymap: &Keymap, context: Context, suggestion: &Suggestion) -> Vec<String> {
    let line = suggestion.line.trim();
    let exact = command::parse(line).ok();
    let name = line.split_whitespace().next().unwrap_or_default();
    let wanted = |bound: &Command| match &exact {
        Some(command) => bound == command,
        None => bound.name() == name,
    };
    // In a text field the keys are text: the keys of the window then are the global ones.
    let own_context = (context != Context::Global && !context.is_text_input()).then_some(context);
    let own: Vec<(&KeySequence, &Command)> =
        own_context.map(|context| keymap.bindings(context).collect()).unwrap_or_default();
    let hidden = |keys: &KeySequence| own.iter().any(|(own_keys, _)| *own_keys == keys);
    let mut found: Vec<(&KeySequence, &Command)> = own.iter().copied().filter(|(_, bound)| wanted(bound)).collect();
    found.sort_by_key(|(keys, _)| effort(keys));
    let mut global: Vec<(&KeySequence, &Command)> =
        keymap.bindings(Context::Global).filter(|(keys, bound)| wanted(bound) && !hidden(keys)).collect();
    global.sort_by_key(|(keys, _)| effort(keys));
    found.extend(global);

    let mut shown: Vec<(&KeySequence, &Command)> = Vec::new();
    for (keys, bound) in found {
        // With an exact command every key runs the same; without, one key per command.
        if exact.is_none() && shown.iter().any(|(_, seen)| *seen == bound) {
            continue;
        }
        shown.push((keys, bound));
        if shown.len() == KEYS_SHOWN {
            break;
        }
    }
    shown.into_iter().map(|(keys, _)| sequence_text(keys.strokes())).collect()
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

/// A suggestion as the list shows it, with the keys bound to it.
pub(crate) fn item(suggestion: &Suggestion, keys: Vec<String>) -> Item {
    let arguments = match suggestion.kind {
        // The usage without the name: what the command takes.
        SuggestionKind::Command => {
            suggestion.usage.strip_prefix(&suggestion.label).unwrap_or_default().trim().to_string()
        }
        SuggestionKind::Argument => String::new(),
    };
    Item {
        name: suggestion.label.clone().into(),
        arguments: arguments.into(),
        description: suggestion.description.into(),
        keys: keys.into_iter().map(Into::into).collect(),
    }
}

/// The completion and the hint for `text` with `suggestions`, of which `selected` is
/// chosen: the dimmed rest is that of the chosen one, or of the best one while none is
/// chosen, when it continues what is typed.
pub(crate) fn assist(text: &str, suggestions: &[Suggestion], selected: Option<usize>) -> Assist {
    let typed = text.trim_start();
    let chosen = selected.and_then(|index| suggestions.get(index)).or_else(|| suggestions.first());
    let Some(chosen) = chosen.filter(|_| !typed.is_empty()) else { return Assist::default() };
    let completion = chosen.line.strip_prefix(typed).unwrap_or_default().trim_end().to_string();
    let hint = (chosen.kind == SuggestionKind::Command || typed.contains(' '))
        .then(|| format!("{}   {}", chosen.usage, chosen.description));
    Assist { completion, hint }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_typed_lists_every_command_without_a_completion() {
        let found = suggestions("", &[]);
        assert!(found.len() > 10);
        assert_eq!(assist("", &found, None), Assist::default());
    }

    #[test]
    fn the_best_suggestion_completes_what_is_typed() {
        let found = suggestions("reload-c", &[]);
        let help = assist("reload-c", &found, None);
        assert_eq!(help.completion, "onfig");
        assert!(help.hint.is_some_and(|hint| hint.starts_with("reload-config")));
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
        shortcuts(keymap, context, suggestion)
    }

    #[test]
    fn suggestions_show_their_keys() {
        let keymap = Keymap::default();
        assert_eq!(keys_of(&keymap, Context::Grid, "next", "next"), ["]", "Cmd-→"]);
        assert_eq!(keys_of(&keymap, Context::Grid, "shuffle", "shuffle"), ["s"]);
        assert_eq!(keys_of(&keymap, Context::Grid, "view al", "Albums"), ["g a"]);
        // The simplest key first.
        assert_eq!(keys_of(&keymap, Context::Grid, "toggle-lyrics-f", "toggle-lyrics-fullscreen"), ["f", "g f"]);
        assert!(keys_of(&keymap, Context::Grid, "rescan", "rescan").iter().all(|key| key.starts_with(", ")));
        assert!(keys_of(&keymap, Context::Grid, "play", "play").is_empty(), "nothing is bound to it");
    }

    #[test]
    fn a_command_without_its_argument_shows_a_key_per_command() {
        let keymap = Keymap::default();
        let mut seek = keys_of(&keymap, Context::Grid, "seek", "seek");
        seek.sort();
        assert_eq!(seek, ["Shift-←", "Shift-→"], "not two keys that both seek forward");
        let mut panels = keys_of(&keymap, Context::Grid, "toggle-panel", "toggle-panel");
        panels.sort();
        assert_eq!(panels, [", h", ", l"]);
    }

    #[test]
    fn keys_follow_the_context_the_line_was_opened_from() {
        let keymap = Keymap::default();
        assert_eq!(keys_of(&keymap, Context::LyricsFullscreen, "lyrics-visual", "lyrics-visual"), ["v"]);
        assert!(keys_of(&keymap, Context::Grid, "lyrics-visual", "lyrics-visual").is_empty(), "v is the screen's own");
        // The volume keys are the same over the lyrics; `<` and `>` move the lyrics there.
        let volume = keys_of(&keymap, Context::Lyrics, "volume", "volume");
        assert!(volume.iter().any(|key| key == "+") && volume.iter().any(|key| key == "-"), "{volume:?}");
        let mut lyrics = keys_of(&keymap, Context::Lyrics, "lyrics-offset", "lyrics-offset");
        lyrics.sort();
        assert_eq!(lyrics, ["<", ">"]);
        assert!(keys_of(&keymap, Context::Grid, "lyrics-offset", "lyrics-offset").is_empty());
        // From a text field, the keys of the window.
        assert_eq!(keys_of(&keymap, Context::Filter, "shuffle", "shuffle"), ["s"]);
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
}
