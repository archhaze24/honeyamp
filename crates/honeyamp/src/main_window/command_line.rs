//! Help while a `:` command is typed: the list of suggestions from the core, the
//! completion Tab takes, and a line about the command.

use honeyamp_core::command::{self, Suggestion, SuggestionKind};
use honeyamp_ui::command_line::Suggestion as Item;

/// The most suggestions listed.
const LISTED: usize = 40;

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

/// A suggestion as the list shows it.
pub(crate) fn item(suggestion: &Suggestion) -> Item {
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

    #[test]
    fn arguments_are_suggested_after_the_name() {
        let found = suggestions("view re", &["Albums", "Recently added"]);
        assert_eq!(found.first().map(|suggestion| suggestion.line.as_str()), Some("view Recently added"));
        assert_eq!(item(&found[0]).arguments.as_ref(), "");
        let seek = suggestions("seek", &[]);
        assert!(item(&seek[0]).arguments.starts_with('<'), "{:?}", item(&seek[0]));
    }
}
