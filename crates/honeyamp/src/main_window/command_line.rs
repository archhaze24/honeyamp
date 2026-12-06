//! Help while a `:` command is typed: the completion Tab takes, and a line about the
//! command.

use honeyamp_core::command;

/// The most command names listed while a name is typed.
const LISTED: usize = 6;

/// What the command line offers for the text typed so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Assist {
    /// The rest of the command name, shown dimmed after the text; Tab takes it.
    pub completion: String,
    /// A line above the command line: the names that fit what is typed, or the usage
    /// of the command.
    pub hint: Option<String>,
}

/// The help for `text`, the whole content of the command line.
///
/// While the command name is typed, the completion runs to the longest prefix all
/// fitting names share, or else to the first of them, and the hint lists them. Once
/// the name is complete, the hint shows its usage and description.
pub(crate) fn assist(text: &str) -> Assist {
    let typed = text.trim_start();
    if typed.is_empty() {
        return Assist::default();
    }
    let (name, arguments) = match typed.split_once(char::is_whitespace) {
        Some((name, _)) => (name, true),
        None => (typed, false),
    };
    if arguments {
        return Assist { completion: String::new(), hint: command::find(name).map(usage) };
    }
    let names = command::complete(name);
    let completion = match names.as_slice() {
        [] => String::new(),
        [first, ..] => {
            let shared = names.iter().fold(*first, |shared, name| common_prefix(shared, name));
            let target = if shared.len() > name.len() { shared } else { first };
            target.get(name.len()..).unwrap_or_default().to_string()
        }
    };
    let hint = match names.as_slice() {
        [] => None,
        [only] => command::find(only).map(usage),
        // A complete name that also starts longer ones: say what it does.
        [first, ..] if *first == name => command::find(name).map(usage),
        many => {
            let mut listed = many.iter().take(LISTED).copied().collect::<Vec<_>>().join("   ");
            if many.len() > LISTED {
                listed.push_str("   …");
            }
            Some(listed)
        }
    };
    Assist { completion, hint }
}

fn usage(spec: &command::CommandSpec) -> String {
    format!("{}   {}", spec.usage(), spec.description)
}

/// The longest prefix of `a` that `b` starts with, ending on a character boundary.
fn common_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let end = a
        .char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| x != y)
        .map_or_else(|| a.len().min(b.len()), |((index, _), _)| index);
    &a[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_typed_offers_nothing() {
        assert_eq!(assist(""), Assist::default());
        assert_eq!(assist("   "), Assist::default());
    }

    #[test]
    fn a_unique_prefix_completes_to_the_command() {
        let help = assist("reload-c");
        assert_eq!(help.completion, "onfig");
        assert!(help.hint.is_some_and(|hint| hint.starts_with("reload-config")));
    }

    #[test]
    fn a_shared_prefix_completes_as_far_as_the_names_agree() {
        // `reload` is an alias of `reload-config`.
        assert_eq!(assist("reloa").completion, "d");
        let help = assist("que");
        assert_eq!(help.completion, "ue-");
        let hint = help.hint.expect("names listed");
        assert!(hint.contains("queue-add") && hint.contains("queue-clear"), "{hint}");
    }

    #[test]
    fn an_ambiguous_prefix_completes_to_the_first_name() {
        // `queue-random-album` and `queue-remove` share only `queue-r`.
        let help = assist("queue-r");
        assert_eq!(help.completion, "andom-album");
        assert!(help.hint.is_some_and(|hint| hint.contains("queue-random-album") && hint.contains("queue-remove")));
        let help = assist("se");
        assert_eq!(help.completion, "arch");
    }

    #[test]
    fn a_complete_name_shows_its_usage() {
        let help = assist("seek ");
        assert_eq!(help.completion, "");
        assert!(help.hint.is_some_and(|hint| hint.starts_with("seek <")));
        let help = assist("q");
        assert_eq!(help.completion, "");
        assert!(help.hint.is_some_and(|hint| hint.starts_with("quit")), "the alias `q` is quit");
    }

    #[test]
    fn unknown_names_offer_nothing() {
        assert_eq!(assist("zz"), Assist::default());
        assert_eq!(assist("zz top"), Assist::default());
    }

    #[test]
    fn prefixes_respect_characters() {
        assert_eq!(common_prefix("queue-add", "queue-clear"), "queue-");
        assert_eq!(common_prefix("ab", "abc"), "ab");
        assert_eq!(common_prefix("é", "è"), "");
    }
}
