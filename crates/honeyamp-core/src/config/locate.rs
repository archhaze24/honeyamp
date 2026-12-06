//! Finding where in the config file a key or value is written, for messages.

use std::fmt;
use std::ops::Range;
use std::path::PathBuf;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

/// A place in the config file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// The file, when the text came from one.
    pub file: Option<PathBuf>,
    /// The line, from 1.
    pub line: usize,
    /// The column in characters, from 1.
    pub column: usize,
}

impl Location {
    /// The location of byte `offset` of `text`.
    pub(super) fn of_offset(text: &str, offset: usize, file: Option<PathBuf>) -> Location {
        let mut offset = offset.min(text.len());
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        let before = &text[..offset];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        Location { file, line: before.matches('\n').count() + 1, column: before[line_start..].chars().count() + 1 }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.file {
            Some(file) => write!(f, "{}:{}:{}", file.display(), self.line, self.column),
            None => write!(f, "line {}, column {}", self.line, self.column),
        }
    }
}

/// One step of a path into the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Segment {
    /// A key of a table.
    Key(String),
    /// An element of an array.
    Index(usize),
}

impl Segment {
    pub(super) fn key(key: &str) -> Segment {
        Segment::Key(key.to_string())
    }
}

/// Writes a path as dotted keys: `playback.gain`, `views.2.name`.
pub(super) fn dotted(path: &[Segment]) -> String {
    path.iter()
        .map(|segment| match segment {
            Segment::Key(key) => key.clone(),
            Segment::Index(index) => index.to_string(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// Whether to point at a key or at its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Key,
    Value,
}

/// The byte range of the key or value at `path`.
pub(super) fn span(document: &DeTable<'_>, path: &[Segment], target: Target) -> Option<Range<usize>> {
    let (last, parents) = path.split_last()?;
    let mut value: Option<&Spanned<DeValue<'_>>> = None;
    for segment in parents {
        value = Some(step(document, value, segment)?.1);
    }
    let (key, value) = step(document, value, last)?;
    match (target, key) {
        (Target::Key, Some(key)) => Some(key),
        _ => Some(value.span()),
    }
}

/// Goes one step down from `from` (the document itself when `None`), returning the key's
/// span (for table keys) and the value.
fn step<'d, 'i>(
    document: &'d DeTable<'i>,
    from: Option<&'d Spanned<DeValue<'i>>>,
    segment: &Segment,
) -> Option<(Option<Range<usize>>, &'d Spanned<DeValue<'i>>)> {
    match (from.map(|value| value.get_ref()), segment) {
        (None, Segment::Key(key)) => in_table(document, key),
        (Some(DeValue::Table(table)), Segment::Key(key)) => in_table(table, key),
        (Some(DeValue::Array(array)), Segment::Index(index)) => array.get(*index).map(|value| (None, value)),
        _ => None,
    }
}

fn in_table<'d, 'i>(table: &'d DeTable<'i>, key: &str) -> Option<(Option<Range<usize>>, &'d Spanned<DeValue<'i>>)> {
    table.get_key_value(key).map(|(key, value)| (Some(key.span()), value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_become_lines_and_columns() {
        let text = "a = 1\nбв = 2\n";
        assert_eq!(Location::of_offset(text, 0, None).to_string(), "line 1, column 1");
        let offset = text.find("= 2").expect("found");
        let location = Location::of_offset(text, offset, Some(PathBuf::from("c.toml")));
        assert_eq!((location.line, location.column), (2, 4));
        assert_eq!(location.to_string(), "c.toml:2:4");
        // Offsets inside a character or past the end are clamped.
        assert_eq!(Location::of_offset(text, 7, None).line, 2);
        assert_eq!(Location::of_offset(text, 999, None).line, 3);
    }

    #[test]
    fn finds_keys_and_values() {
        let text = "[playback]\ngain = \"loud\"\n\n[[views]]\nname = \"A\"\n[[views]]\nname = \"B\"\n";
        let document = DeTable::parse(text).expect("parses");
        let path = [Segment::key("playback"), Segment::key("gain")];
        let key = span(document.get_ref(), &path, Target::Key).expect("found");
        assert_eq!(&text[key], "gain");
        let value = span(document.get_ref(), &path, Target::Value).expect("found");
        assert_eq!(&text[value], "\"loud\"");
        let name =
            span(document.get_ref(), &[Segment::key("views"), Segment::Index(1), Segment::key("name")], Target::Key)
                .expect("found");
        assert_eq!(Location::of_offset(text, name.start, None).line, 7);
        assert_eq!(span(document.get_ref(), &[Segment::key("nope")], Target::Key), None);
        assert_eq!(span(document.get_ref(), &[], Target::Key), None);
        assert_eq!(dotted(&path), "playback.gain");
    }
}
