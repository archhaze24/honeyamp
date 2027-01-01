//! Suggestions for the `:` command line: commands while the name is typed, argument values
//! after it.

use std::ops::Range;

use super::registry::{CommandSpec, commands, find};
use super::sound;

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
    /// that requires arguments (`seek `), the whole command otherwise (`next`,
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
    suggest_scored(line, views).into_iter().map(|(_, suggestion)| suggestion).collect()
}

/// [`suggest`], with how well each suggestion matches: higher is better, and
/// [`EXACT_MATCH`] for exactly what is typed. Nothing typed scores 0 throughout, in help
/// order. For a caller that ranks by more than the match, such as how often each
/// command is used.
///
/// ```
/// use honeyamp_core::command::{EXACT_MATCH, suggest_scored};
///
/// let found = suggest_scored("next", &[]);
/// assert_eq!((found[0].0, found[0].1.label.as_str()), (EXACT_MATCH, "next"));
/// assert!(found[1].0 < EXACT_MATCH);
/// ```
pub fn suggest_scored(line: &str, views: &[&str]) -> Vec<(u32, Suggestion)> {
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

/// The score of a suggestion that is exactly what is typed.
pub const EXACT_MATCH: u32 = EXACT;

/// How well `typed` matches the command called `name` (with its aliases and description,
/// ranked as [`suggest`] ranks them) or `label`, a short name the interface shows for it
/// such as `grid: playing album`: higher is better, with the byte ranges of `label` that
/// match, to be marked (none when only the command's name or description matched).
/// `None` when nothing matches. For lists of bound keys searched by what the keys do.
/// Unlike [`suggest`], letters scattered over a name do not count: keys typed to look
/// them up (`gp`) would find half the list.
///
/// ```
/// use honeyamp_core::command::command_matches;
///
/// let (exact, _) = command_matches("next", "next", "next track").unwrap();
/// let (by_label, ranges) = command_matches("playing alb", "goto-playing", "grid: playing album").unwrap();
/// assert!(exact > by_label);
/// assert_eq!(ranges, [6..17]);
/// // Words that begin words of the label are marked where they are.
/// assert_eq!(command_matches("pla gr", "goto-playing", "grid: playing album").unwrap().1, [6..9, 0..2]);
/// assert_eq!(command_matches("zzz", "next", "next track"), None);
/// // `g`…`p` scattered over "toggle-panel" is not a match here.
/// assert_eq!(command_matches("gp", "toggle-panel", "Show or hide a side panel"), None);
/// ```
pub fn command_matches(typed: &str, name: &str, label: &str) -> Option<(u32, Vec<Range<usize>>)> {
    let typed = typed.trim();
    if typed.is_empty() {
        return None;
    }
    // A scattered match scores from SCATTERED - 120 up to SCATTERED; the words of a
    // description score exactly DESCRIPTION, below them.
    let counts = |points: &u32| *points > SCATTERED || *points == DESCRIPTION;
    let by_command = find(name).and_then(|spec| command_score(spec, typed)).map(|(points, _)| points).filter(counts);
    let by_label = score(typed, label).filter(|(points, _)| counts(points));
    let by_words = describes(typed, label).then(|| (DESCRIPTION, word_ranges(typed, label)));
    let points =
        [by_command, by_label.as_ref().map(|(points, _)| *points), by_words.as_ref().map(|(points, _)| *points)]
            .into_iter()
            .flatten()
            .max()?;
    // What is marked is what the label shows of the match, whatever ranked it.
    let ranges = by_label.or(by_words).map(|(_, ranges)| ranges).unwrap_or_default();
    Some((points, ranges))
}

/// Where each word of `typed` begins a word of `text`, ignoring case: the byte range of
/// that beginning, for the first such word.
fn word_ranges(typed: &str, text: &str) -> Vec<Range<usize>> {
    let mut words: Vec<(usize, &str)> = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                words.push((from, &text[from..at]));
                start = None;
            }
            _ => {}
        }
    }
    typed
        .split_whitespace()
        .filter_map(|wanted| {
            let wanted: Vec<char> = wanted.to_lowercase().chars().collect();
            words.iter().find_map(|(from, word)| {
                let mut chars = word.char_indices();
                let mut end = *from;
                for want in &wanted {
                    let (at, c) = chars.next()?;
                    if c.to_lowercase().next() != Some(*want) {
                        return None;
                    }
                    end = from + at + c.len_utf8();
                }
                Some(*from..end)
            })
        })
        .collect()
}

/// The commands that match `typed`, best first, with their scores.
fn command_suggestions(typed: &str) -> Vec<(u32, Suggestion)> {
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
    ranked.into_iter().map(|(score, _, suggestion)| (score, suggestion)).collect()
}

fn command_suggestion(spec: &CommandSpec, ranges: Vec<Range<usize>>) -> Suggestion {
    let line = if spec.args.iter().all(|arg| arg.optional) { spec.name.to_string() } else { format!("{} ", spec.name) };
    Suggestion {
        kind: SuggestionKind::Command,
        label: spec.name.to_string(),
        ranges,
        line,
        usage: spec.usage(),
        description: spec.localized_description(),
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
    let by_description = (describes(typed, spec.description) || describes(typed, spec.localized_description()))
        .then_some((DESCRIPTION, Vec::new()));
    [by_name, by_alias, by_description].into_iter().flatten().max_by_key(|(points, _)| *points)
}

/// The values the argument of `spec` takes that match `typed`, with their scores.
fn argument_suggestions(spec: &'static CommandSpec, typed: &str, views: &[&str]) -> Vec<(u32, Suggestion)> {
    // The argument being typed: the last one, once the words before it are typed
    // (`fps spectrum 6` types the frame rate).
    let mut before = spec.name.to_string();
    let mut typed = typed;
    let mut index = 0;
    let mut action = None;
    while index + 1 < spec.args.len() {
        let Some((word, rest)) = typed.split_once(char::is_whitespace) else { break };
        action = Some(word);
        before = format!("{before} {word}");
        typed = rest.trim_start();
        index += 1;
    }
    let sound_action = action.filter(|_| spec.has_actions());
    let setting = sound_action.and_then(|action| sound::setting(spec.name, action));
    let arg = if sound_action.is_some() { setting } else { spec.args.get(index) };
    let values: Vec<String> = match arg {
        Some(arg) if spec.name == "lyrics-bars" => {
            words(arg.forms).chain(["12", "24", "36", "48"]).map(str::to_string).collect()
        }
        Some(_) if spec.name == "language" => {
            honeyamp_i18n::Language::choices().map(|l| l.code().to_string()).collect()
        }
        Some(_) if spec.name == "help" => commands().iter().map(|spec| spec.name.to_string()).collect(),
        Some(arg) if arg.forms == "NAME|N" => views.iter().map(|view| view.to_string()).collect(),
        Some(arg) => words(arg.forms).map(str::to_string).collect(),
        None => Vec::new(),
    };
    // What is typed as it is: for an argument with no words to offer, or one that also
    // takes a placeholder (`+MS`, `1-240`) when no word fits or nothing is typed yet.
    let alone = || {
        let mut alone = command_suggestion(spec, Vec::new());
        if let Some(setting) = setting {
            alone.usage = format!("{before} {setting}");
        } else if sound_action.is_some() {
            alone.usage.clone_from(&before);
        }
        alone.line = format!("{before} {typed}").trim_end().to_string();
        if typed.is_empty() && arg.is_some() {
            alone.line.push(' ');
        }
        (EXACT, alone)
    };
    let placeholders = arg.is_some_and(|arg| has_placeholder(arg.forms)) && spec.name != "help";
    if values.is_empty() {
        return vec![alone()];
    }
    let mut ranked: Vec<(u32, usize, Suggestion)> = values
        .into_iter()
        .enumerate()
        .filter_map(|(order, value)| {
            let (points, ranges) = if typed.is_empty() { (0, Vec::new()) } else { score(typed, &value)? };
            let mut line = format!("{before} {value}");
            let usage = if let Some(setting) = setting {
                format!("{before} {setting}")
            } else if action.is_none()
                && let Some(next) = sound::setting(spec.name, &value)
            {
                let usage = format!("{line} {next}");
                if !next.optional {
                    line.push(' ');
                }
                usage
            } else if spec.has_actions() {
                line.clone()
            } else {
                spec.usage()
            };
            let suggestion = Suggestion {
                kind: SuggestionKind::Argument,
                line,
                label: value.clone(),
                ranges,
                usage,
                description: honeyamp_i18n::Language::parse(&value)
                    .filter(|_| spec.name == "language")
                    .map_or_else(|| spec.localized_description(), |lang| lang.name()),
            };
            Some((points, order, suggestion))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut found: Vec<(u32, Suggestion)> =
        ranked.into_iter().map(|(points, _, suggestion)| (points, suggestion)).collect();
    if placeholders && (typed.is_empty() || found.is_empty()) {
        found.insert(0, alone());
    }
    found
}

/// The words of an argument's forms, `left|right` or the `default|vsync` of
/// `default|vsync|1-240`; nothing for placeholders such as `NAME` or `+SECS`.
fn words(forms: &'static str) -> impl Iterator<Item = &'static str> {
    forms.split('|').filter(|form| is_choice(form))
}

fn is_choice(form: &str) -> bool {
    !form.is_empty() && form.bytes().all(|b| b.is_ascii_lowercase() || b == b' ')
}

/// Whether an argument's forms take something other than its words: a number, a name.
fn has_placeholder(forms: &str) -> bool {
    forms.split('|').any(|form| !is_choice(form))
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
        let plugin = suggest("plugin org.example save-track", &[]);
        assert_eq!(plugin[0].line, "plugin org.example save-track");
        assert_eq!(plugin[0].usage, "plugin <ID> <ACTION>");
        let found = suggest("toggle-panel ", &[]);
        assert_eq!(
            found.iter().map(|s| s.line.as_str()).collect::<Vec<_>>(),
            ["toggle-panel left", "toggle-panel right"]
        );
        assert!(found.iter().all(|s| s.kind == SuggestionKind::Argument && s.usage == "toggle-panel <left|right>"));
        assert_eq!(labels("shuffle al"), ["albums"]);
        assert_eq!(labels("mono "), ["on", "off", "toggle"]);
        assert_eq!(labels("zoom r"), ["reset"]);
        assert_eq!(
            suggest("artist-pictures ", &[]).iter().map(|s| s.line.as_str()).collect::<Vec<_>>(),
            ["artist-pictures on", "artist-pictures off", "artist-pictures toggle"]
        );
        assert_eq!(labels("artist-pictures of"), ["off"]);
        assert_eq!(labels("view art"), ["Artists"]);
        assert_eq!(labels("view ra"), ["Recently added"], "by the initials of its words");
        assert_eq!(labels("help seek")[0], "seek");
        // A free argument: the command alone, for its usage.
        let seek = suggest("seek +1", &[]);
        assert_eq!(seek.len(), 1);
        assert_eq!((seek[0].line.as_str(), seek[0].usage.as_str()), ("seek +1", "seek <+SECS|-SECS|[H:]M:SS>"));
        assert_eq!(suggest("seek ", &[])[0].line, "seek ");
        assert_eq!(suggest("next ", &[])[0].line, "next");
        // A later argument, once the earlier ones are typed.
        assert_eq!(labels("fps spe"), ["spectrum"]);
        assert_eq!(labels("fps spectrum v"), ["vsync"]);
        let number = suggest("fps spectrum 60", &[]);
        assert_eq!(number.iter().map(|s| s.line.as_str()).collect::<Vec<_>>(), ["fps spectrum 60"]);
        let rates = suggest("fps spectrum ", &[]);
        assert_eq!(
            rates.iter().map(|s| s.line.as_str()).collect::<Vec<_>>(),
            ["fps spectrum ", "fps spectrum default", "fps spectrum vsync"]
        );
        // Words beside a placeholder: the word when it fits, what is typed otherwise.
        assert_eq!(labels("output-delay re"), ["reset"]);
        assert_eq!(suggest("output-delay +20", &[])[0].line, "output-delay +20");
    }

    #[test]
    fn words_are_only_plain_words() {
        assert_eq!(words("left|right").collect::<Vec<_>>(), ["left", "right"]);
        assert_eq!(words("default|vsync|1-240").collect::<Vec<_>>(), ["default", "vsync"]);
        assert_eq!(words("+SECS|-SECS|[H:]M:SS").count(), 0);
        assert_eq!(words("0-100|+N|-N").count(), 0);
        assert_eq!(words("NAME|N").count(), 0);
        assert!(has_placeholder("default|vsync|1-240"));
        assert!(!has_placeholder("left|right"));
    }
}
