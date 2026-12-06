//! Link templates: URLs built from the tags of the playing track, such as a search on a
//! music database or a lyrics site.
//!
//! A template is a URL with placeholders in braces, `{artist}` or `{title}`; each value is
//! percent-encoded as a URL component, so spaces, `&` and non-ASCII letters are safe. `{{`
//! and `}}` stand for literal braces.
//!
//! ```
//! use honeyamp_core::config::{Tag, UrlTemplate};
//!
//! let template: UrlTemplate = "https://example.org/search?q={artist}%20{title}".parse().unwrap();
//! let url = template.expand(|tag| match tag {
//!     Tag::Artist => Some("Simon & Garfunkel"),
//!     Tag::Title => Some("The Boxer"),
//!     _ => None,
//! });
//! assert_eq!(url.as_deref(), Some("https://example.org/search?q=Simon%20%26%20Garfunkel%20The%20Boxer"));
//! ```

use std::fmt;
use std::str::FromStr;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;

/// Everything but the unreserved characters of RFC 3986 is encoded.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// A tag a template can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tag {
    /// `{artist}`: the track artist.
    Artist,
    /// `{album_artist}`: the album artist.
    AlbumArtist,
    /// `{album}`: the album title.
    Album,
    /// `{title}`: the track title.
    Title,
    /// `{year}`: the album's (original) release year.
    Year,
    /// `{genre}`: the first genre.
    Genre,
}

impl Tag {
    /// Every tag.
    pub const ALL: [Tag; 6] = [Tag::Artist, Tag::AlbumArtist, Tag::Album, Tag::Title, Tag::Year, Tag::Genre];

    /// The placeholder name, without braces.
    pub fn name(self) -> &'static str {
        match self {
            Tag::Artist => "artist",
            Tag::AlbumArtist => "album_artist",
            Tag::Album => "album",
            Tag::Title => "title",
            Tag::Year => "year",
            Tag::Genre => "genre",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Tag(Tag),
}

/// A URL with tag placeholders.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct UrlTemplate {
    source: String,
    parts: Vec<Part>,
}

/// A template that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    /// A placeholder that names no tag.
    #[error("unknown placeholder `{{{0}}}`; the known ones are {known}", known = known_placeholders())]
    UnknownPlaceholder(String),
    /// A `{` without its `}`.
    #[error("`{{` without a closing `}}`; write `{{{{` for a literal brace")]
    Unclosed,
    /// A `}` that closes nothing.
    #[error("`}}` without an opening `{{`; write `}}}}` for a literal brace")]
    StrayClose,
    /// An empty template.
    #[error("the URL template is empty")]
    Empty,
}

fn known_placeholders() -> String {
    Tag::ALL.iter().map(|tag| format!("{{{}}}", tag.name())).collect::<Vec<_>>().join(", ")
}

impl FromStr for UrlTemplate {
    type Err = TemplateError;

    fn from_str(source: &str) -> Result<UrlTemplate, TemplateError> {
        if source.trim().is_empty() {
            return Err(TemplateError::Empty);
        }
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut chars = source.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '{' if chars.peek() == Some(&'{') => {
                    chars.next();
                    text.push('{');
                }
                '}' if chars.peek() == Some(&'}') => {
                    chars.next();
                    text.push('}');
                }
                '}' => return Err(TemplateError::StrayClose),
                '{' => {
                    let mut name = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(c) => name.push(c),
                            None => return Err(TemplateError::Unclosed),
                        }
                    }
                    let tag = Tag::ALL
                        .into_iter()
                        .find(|tag| tag.name() == name)
                        .ok_or(TemplateError::UnknownPlaceholder(name))?;
                    if !text.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                    }
                    parts.push(Part::Tag(tag));
                }
                c => text.push(c),
            }
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        Ok(UrlTemplate { source: source.to_string(), parts })
    }
}

impl TryFrom<String> for UrlTemplate {
    type Error = TemplateError;

    fn try_from(source: String) -> Result<UrlTemplate, TemplateError> {
        source.parse()
    }
}

impl UrlTemplate {
    /// The template as written.
    pub fn as_str(&self) -> &str {
        &self.source
    }

    /// Fills in the placeholders with the values `value` gives, percent-encoded. `None`
    /// when a placeholder has no value or an empty one: the link does not apply.
    pub fn expand<'a>(&self, value: impl Fn(Tag) -> Option<&'a str>) -> Option<String> {
        let mut url = String::with_capacity(self.source.len());
        for part in &self.parts {
            match part {
                Part::Text(text) => url.push_str(text),
                Part::Tag(tag) => {
                    let value = value(*tag).map(str::trim).filter(|v| !v.is_empty())?;
                    url.extend(utf8_percent_encode(value, COMPONENT));
                }
            }
        }
        Some(url)
    }
}

impl fmt::Display for UrlTemplate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

/// A link of the config file: `[[links]]` with a label and a URL template.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct LinkTemplate {
    /// What the link is called in the UI.
    pub label: String,
    /// The URL to open.
    pub url: UrlTemplate,
}

#[cfg(test)]
mod tests {
    use super::*;

    const RYM: &str = "https://rateyourmusic.com/search?searchtype=a&searchterm={artist}";
    const GENIUS: &str = "https://genius.com/search?q={artist}%20{title}";

    fn tags<'a>(artist: &'a str, title: &'a str) -> impl Fn(Tag) -> Option<&'a str> {
        move |tag| match tag {
            Tag::Artist => Some(artist),
            Tag::Title => Some(title),
            _ => None,
        }
    }

    #[test]
    fn values_are_url_encoded() {
        let rym: UrlTemplate = RYM.parse().expect("valid");
        assert_eq!(
            rym.expand(tags("Кино", "")).as_deref(),
            Some("https://rateyourmusic.com/search?searchtype=a&searchterm=%D0%9A%D0%B8%D0%BD%D0%BE")
        );
        let genius: UrlTemplate = GENIUS.parse().expect("valid");
        assert_eq!(
            genius.expand(tags("Simon & Garfunkel", "The Sound of Silence")).as_deref(),
            Some("https://genius.com/search?q=Simon%20%26%20Garfunkel%20The%20Sound%20of%20Silence")
        );
        assert_eq!(
            genius.expand(tags("a/b?c=d#e+f", "x_y-z.w~")).as_deref(),
            Some("https://genius.com/search?q=a%2Fb%3Fc%3Dd%23e%2Bf%20x_y-z.w~")
        );
    }

    #[test]
    fn missing_values_make_no_link() {
        let genius: UrlTemplate = GENIUS.parse().expect("valid");
        assert_eq!(genius.expand(tags("Artist", "")), None);
        assert_eq!(genius.expand(tags("Artist", "   ")), None);
        assert_eq!(genius.expand(|_| None), None);
        let plain: UrlTemplate = "https://example.org/".parse().expect("valid");
        assert_eq!(plain.expand(|_| None).as_deref(), Some("https://example.org/"));
    }

    #[test]
    fn every_placeholder_and_escapes() {
        let template: UrlTemplate =
            "{{x}}/{artist}/{album_artist}/{album}/{title}/{year}/{genre}".parse().expect("valid");
        let url = template.expand(|tag| Some(tag.name()));
        assert_eq!(url.as_deref(), Some("{x}/artist/album_artist/album/title/year/genre"));
        assert_eq!(template.as_str(), "{{x}}/{artist}/{album_artist}/{album}/{title}/{year}/{genre}");
    }

    #[test]
    fn bad_templates() {
        assert_eq!("https://x/{artst}".parse::<UrlTemplate>(), Err(TemplateError::UnknownPlaceholder("artst".into())));
        assert_eq!("https://x/{artist".parse::<UrlTemplate>(), Err(TemplateError::Unclosed));
        assert_eq!("https://x/}".parse::<UrlTemplate>(), Err(TemplateError::StrayClose));
        assert_eq!(" ".parse::<UrlTemplate>(), Err(TemplateError::Empty));
        let message = TemplateError::UnknownPlaceholder("x".into()).to_string();
        assert!(message.starts_with("unknown placeholder `{x}`; the known ones are {artist}, "), "{message}");
    }
}
