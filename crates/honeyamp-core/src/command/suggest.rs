//! Suggestions for the `:` command line: commands while the name is typed, argument values
//! after it.

use std::ops::Range;

use super::registry::{CommandSpec, commands, find};

/// What a [`Suggestion`] suggests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    /// A command.
    Command,
    /// A value for the argument of the command typed.
    Argument,
}

/// One suggestion for a partly typed command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// What is suggested: a command or an argument value.
    pub kind: SuggestionKind,
    /// The text shown: the command's name, or the argument value.
    pub label: String,
    /// The byte ranges of `label` that match what was typed, for highlighting.
    pub ranges: Vec<Range<usize>>,
    /// The command line once the suggestion is taken: the name and a space for a command
    /// that takes arguments (`seek `), the whole command otherwise (`next`,
    /// `toggle-panel left`).
    pub line: String,
    /// The usage line of the command: `seek <+SECS|-SECS|[H:]M:SS>`.
    pub usage: String,
    /// What the command does, in one line.
    pub description: &'static str,
}

/// Ranked suggestions for a command line as typed so far, best first.
///
/// While the first word is typed, the commands match by name and aliases (beginning,
/// initials of the parts as in `tp` for `toggle-panel`, anywhere, scattered letters) and by
/// the words of their descriptions; an empty line lists every command in help order. After
/// a command's name and a space, the values its argument takes are suggested where they are
/// known: choices such as `left|right`, the names of `views`, command names for `help`. A
/// command whose argument is free (a time, a folder) is suggested alone, for its usage
/// line. Text that names no command is matched against names and descriptions.
///
/// ```
/// use honeyamp_core::command::{SuggestionKind, suggest};
///
/// let found = suggest("tp", &[]);
/// assert_eq!(found[0].label, "toggle-panel");
/// assert_eq!(found[0].line, "toggle-panel ");
///
/// let found = suggest("view re", &["Albums", "Recently added", "Recently played"]);
/// assert_eq!(found.iter().map(|s| s.line.as_str()).collect::<Vec<_>>(), ["view Recently added", "view Recently played"]);
/// assert_eq!(found[0].kind, SuggestionKind::Argument);
/// ```
pub fn suggest(line: &str, views: &[&str]) -> Vec<Suggestion> {
    let line = line.trim_start();
    let (name, rest) = match line.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, Some(rest)),
        None => (line, None),
    };
    match (rest, find(name)) {
        (Some(rest), Some(spec)) => argument_suggestions(spec, rest.trim_start(), views),
        (Some(_), None) => command_suggestions(line),
        (None, _) => command_suggestions(name),
    }
}

/// The commands that match `typed`, best first.
fn command_suggestions(typed: &str) -> Vec<Suggestion> {
    let typed = typed.trim();
    let mut ranked: Vec<(u32, usize, Suggestion)> = commands()
        .iter()
        .enumerate()
        .filter_map(|(order, spec)| {
            let (score, ranges) = if typed.is_empty() { (0, Vec::new()) } else { command_score(spec, typed)? };
            Some((score, order, command_suggestion(spec, ranges)))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, suggestion)| suggestion).collect()
}

fn command_suggestion(spec: &CommandSpec, ranges: Vec<Range<usize>>) -> Suggestion {
    let line = if spec.args.is_empty() { spec.name.to_string() } else { format!("{} ", spec.name) };
    Suggestion {
        kind: SuggestionKind::Command,
        label: spec.name.to_string(),
        ranges,
        line,
        usage: spec.usage(),
        description: spec.description,
    }
}

/// How well `typed` matches a command: by its name, an alias (a little lower, nothing
/// highlighted) or the words of its description (lowest).
fn command_score(spec: &CommandSpec, typed: &str) -> Option<(u32, Vec<Range<usize>>)> {
    let word = typed.split_whitespace().next().unwrap_or(typed);
    let by_name = (!typed.contains(char::is_whitespace)).then(|| score(word, spec.name)).flatten();
    let by_alias = spec
        .aliases
        .iter()
        .filter_map(|alias| score(word, alias))
        .map(|(points, _)| (points.saturating_sub(20), Vec::new()))
        .max_by_key(|(points, _)| *points);
    let by_description = describes(typed, spec.description).then_some((DESCRIPTION, Vec::new()));
    [by_name, by_alias, by_description].into_iter().flatten().max_by_key(|(points, _)| *points)
}

/// The values the argument of `spec` takes that match `typed`.
fn argument_suggestions(spec: &'static CommandSpec, typed: &str, views: &[&str]) -> Vec<Suggestion> {
    let values: Vec<String> = match spec.args.first() {
        Some(_) if spec.name == "help" => commands().iter().map(|spec| spec.name.to_string()).collect(),
        Some(arg) if arg.forms == "NAME|N" => views.iter().map(|view| view.to_string()).collect(),
        Some(arg) => choices(arg.forms).map(str::to_string).collect(),
        None => Vec::new(),
    };
    if values.is_empty() {
        let mut alone = command_suggestion(spec, Vec::new());
        alone.line = format!("{} {typed}", spec.name).trim_end().to_string();
        if typed.is_empty() && !spec.args.is_empty() {
            alone.line.push(' ');
        }
        return vec![alone];
    }
    let mut ranked: Vec<(u32, usize, Suggestion)> = values
        .into_iter()
        .enumerate()
        .filter_map(|(order, value)| {
            let (points, ranges) = if typed.is_empty() { (0, Vec::new()) } else { score(typed, &value)? };
            let suggestion = Suggestion {
                kind: SuggestionKind::Argument,
                line: format!("{} {value}", spec.name),
                label: value,
                ranges,
                usage: spec.usage(),
                description: spec.description,
            };
            Some((points, order, suggestion))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, suggestion)| suggestion).collect()
}

/// The values of a choice argument written as `left|right`; nothing for forms with
/// placeholders such as `NAME` or `+SECS`.
fn choices(forms: &'static str) -> impl Iterator<Item = &'static str> {
    let all_words = forms.split('|').all(|form| !form.is_empty() && form.bytes().all(|b| b.is_ascii_lowercase()));
    forms.split('|').filter(move |_| all_words)
}

const EXACT: u32 = 1000;
const PREFIX: u32 = 900;
const INITIALS: u32 = 700;
const INSIDE: u32 = 600;
const SCATTERED: u32 = 400;
const DESCRIPTION: u32 = 200;

/// How well `typed` matches `candidate`, ignoring case, with the matched byte ranges of
/// `candidate`; `None` when it does not.
fn score(typed: &str, candidate: &str) -> Option<(u32, Vec<Range<usize>>)> {
    let lower = |text: &str| -> Vec<(usize, char)> {
        text.char_indices().map(|(at, c)| (at, c.to_lowercase().next().unwrap_or(c))).collect()
    };
    let wanted: Vec<char> = lower(typed).into_iter().map(|(_, c)| c).collect();
    let chars = lower(candidate);
    if wanted.is_empty() || wanted.len() > chars.len() {
        return None;
    }
    let end_of = |index: usize| chars.get(index).map_or(candidate.len(), |(at, _)| *at);
    let span = |from: usize, to: usize| -> Vec<Range<usize>> { std::iter::once(chars[from].0..end_of(to)).collect() };
    let text: Vec<char> = chars.iter().map(|(_, c)| *c).collect();
    let shorter_first = |points: u32| points.saturating_sub((chars.len() - wanted.len()).min(50) as u32);
    if text == wanted {
        return Some((EXACT, span(0, chars.len())));
    }
    if text.starts_with(&wanted) {
        return Some((shorter_first(PREFIX), span(0, wanted.len())));
    }
    if let Some(ranges) = initials(&wanted, &text) {
        let ranges = ranges.into_iter().map(|(from, to)| chars[from].0..end_of(to)).collect();
        return Some((shorter_first(INITIALS), ranges));
    }
    if let Some(start) = text.windows(wanted.len()).position(|window| window == wanted.as_slice()) {
        return Some((shorter_first(INSIDE), span(start, start + wanted.len())));
    }
    let mut positions = Vec::with_capacity(wanted.len());
    let mut from = 0;
    for &c in &wanted {
        let found = text[from..].iter().position(|&t| t == c)? + from;
        positions.push(found);
        from = found + 1;
    }
    let spread = (positions[positions.len() - 1] - positions[0]).min(100) as u32;
    let ranges = positions.iter().map(|&at| chars[at].0..end_of(at + 1)).collect();
    Some((SCATTERED.saturating_sub(spread), ranges))
}

/// Matches `wanted` as runs of characters that each begin a part of `text` (parts are
/// separated by `-` and spaces): `tp` and `togpan` both match `toggle-panel`. Returns the
/// runs as character ranges.
fn initials(wanted: &[char], text: &[char]) -> Option<Vec<(usize, usize)>> {
    let starts: Vec<usize> = (0..text.len())
        .filter(|&i| i == 0 || matches!(text[i - 1], '-' | ' ') && !matches!(text[i], '-' | ' '))
        .collect();
    let mut runs = Vec::new();
    let mut next = 0;
    let mut part = 0;
    while next < wanted.len() {
        let &start = starts.get(part)?;
        part += 1;
        let mut length = 0;
        while next + length < wanted.len()
            && start + length < text.len()
            && text[start + length] == wanted[next + length]
            && !matches!(text[start + length], '-' | ' ')
        {
            length += 1;
        }
        if length > 0 {
            runs.push((start, start + length));
            next += length;
        }
    }
    (runs.len() > 1 || runs.first().is_some_and(|&(start, _)| start > 0)).then_some(runs)
}

/// Whether every word of `typed` begins a word of `description`, ignoring case.
fn describes(typed: &str, description: &str) -> bool {
    let description = description.to_lowercase();
    let words: Vec<&str> = description.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let typed = typed.to_lowercase();
    let mut wanted = typed.split_whitespace().peekable();
    wanted.peek().is_some() && wanted.all(|word| words.iter().any(|candidate| candidate.starts_with(word)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(line: &str) -> Vec<String> {
        suggest(line, &["Albums", "Artists", "Recently added"]).into_iter().map(|s| s.label).collect()
    }

    #[test]
    fn an_empty_line_lists_every_command_in_help_order() {
        let all = suggest("", &[]);
        assert_eq!(all.len(), commands().len());
        assert_eq!(all[0].label, "play-pause");
        assert_eq!(all[0].line, "play-pause");
        assert_eq!(all[0].kind, SuggestionKind::Command);
    }

    #[test]
    fn names_rank_by_how_they_match() {
        let found = labels("next");
        assert_eq!(found[0], "next", "the exact name first");
        assert_eq!(found[1], "next-view", "then names it begins, shorter first");
        assert_eq!(labels("tp")[0], "toggle-panel", "initials");
        assert_eq!(labels("togspec")[0], "toggle-spectrum", "beginnings of the parts");
        assert_eq!(labels("Spectrum")[0], "toggle-spectrum", "an alias, ignoring case");
        assert_eq!(labels("full").first().map(String::as_str), Some("toggle-fullscreen"));
        let ranged = suggest("tp", &[]);
        assert_eq!(ranged[0].ranges, [0..1, 7..8]);
        assert!(labels("zzzzz").is_empty());
    }

    #[test]
    fn descriptions_match_by_their_words() {
        // `hide` is a command; "Show or hide a side panel" also says it.
        let found = labels("hide");
        assert_eq!(found[0], "hide");
        assert!(found.contains(&"toggle-panel".to_string()));
        let found = labels("side panel");
        assert_eq!(found, ["focus", "toggle-panel"], "several words that name no command");
    }

    #[test]
    fn arguments_after_the_name() {
        let found = suggest("toggle-panel ", &[]);
        assert_eq!(
            found.iter().map(|s| s.line.as_str()).collect::<Vec<_>>(),
            ["toggle-panel left", "toggle-panel right"]
        );
        assert!(found.iter().all(|s| s.kind == SuggestionKind::Argument && s.usage == "toggle-panel <left|right>"));
        assert_eq!(labels("shuffle al"), ["albums"]);
        assert_eq!(labels("zoom r"), ["reset"]);
        assert_eq!(labels("view art"), ["Artists"]);
        assert_eq!(labels("view ra"), ["Recently added"], "by the initials of its words");
        assert_eq!(labels("help seek")[0], "seek");
        // A free argument: the command alone, for its usage.
        let seek = suggest("seek +1", &[]);
        assert_eq!(seek.len(), 1);
        assert_eq!((seek[0].line.as_str(), seek[0].usage.as_str()), ("seek +1", "seek <+SECS|-SECS|[H:]M:SS>"));
        assert_eq!(suggest("seek ", &[])[0].line, "seek ");
        assert_eq!(suggest("next ", &[])[0].line, "next");
    }

    #[test]
    fn choices_are_only_plain_words() {
        assert_eq!(choices("left|right").collect::<Vec<_>>(), ["left", "right"]);
        assert_eq!(choices("+SECS|-SECS|[H:]M:SS").count(), 0);
        assert_eq!(choices("0-100|+N|-N").count(), 0);
        assert_eq!(choices("NAME|N").count(), 0);
    }
}
