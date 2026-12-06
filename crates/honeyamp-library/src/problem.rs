//! Things a scan could not use. A scan never fails because of them: it reports them.

use std::fmt;
use std::path::PathBuf;

/// One file or folder the library could not use, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The file or folder.
    pub path: PathBuf,
    /// What is wrong with it.
    pub kind: ProblemKind,
}

/// The reason a file or folder was left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProblemKind {
    /// A library root does not exist, cannot be listed, or is completely empty (an
    /// unmounted drive looks like that). What is known about its albums is kept.
    RootUnavailable(String),
    /// A root lies inside another root (or is the same folder) and was skipped.
    NestedRoot,
    /// A folder could not be listed.
    UnreadableDir(String),
    /// A file's size and modification time could not be read.
    UnreadableEntry(String),
    /// An audio file could not be read: damaged, half written, or not what its extension
    /// says.
    UnreadableAudio(String),
    /// An `.lrc` file could not be read or is not text in a known encoding.
    UnreadableLyrics(String),
    /// The name is not valid Unicode.
    NameNotUnicode,
    /// The folder is nested deeper than the scanner goes.
    TooDeep,
    /// The entry has the name of an audio, lyrics or cover file but is not a regular
    /// file (a named pipe, a socket, a device), so it is not opened.
    NotAFile,
}

impl fmt::Display for ProblemKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProblemKind::RootUnavailable(reason) => write!(f, "library folder is not available: {reason}"),
            ProblemKind::NestedRoot => f.write_str("library folder lies inside another library folder"),
            ProblemKind::UnreadableDir(reason) => write!(f, "cannot list the folder: {reason}"),
            ProblemKind::UnreadableEntry(reason) => write!(f, "cannot read the file's attributes: {reason}"),
            ProblemKind::UnreadableAudio(reason) => f.write_str(reason),
            ProblemKind::UnreadableLyrics(reason) => write!(f, "cannot use the lyrics: {reason}"),
            ProblemKind::NameNotUnicode => f.write_str("the name is not valid Unicode"),
            ProblemKind::TooDeep => f.write_str("the folder is nested too deeply"),
            ProblemKind::NotAFile => f.write_str("not a regular file, so it is not opened"),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.kind)
    }
}
