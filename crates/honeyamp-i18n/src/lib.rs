//! Native language selection and localized interface text.

use fluent_bundle::{FluentArgs, FluentResource, FluentValue, concurrent::FluentBundle};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{
        LazyLock, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use unic_langid::LanguageIdentifier;

const SOURCES: &[&str] = include!(concat!(env!("OUT_DIR"), "/locales.rs"));

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Language(Option<usize>);

impl Language {
    pub fn parse(code: &str) -> Option<Self> {
        if code.eq_ignore_ascii_case("system") {
            return Some(Self::default());
        }
        catalogs().position(|c| c.code.eq_ignore_ascii_case(code)).map(|i| Self(Some(i)))
    }
    pub fn code(self) -> &'static str {
        self.0.map_or("system", |i| CATALOGS[i].code)
    }
    pub fn name(self) -> &'static str {
        self.0.map_or_else(|| tr("language-system"), |i| CATALOGS[i].name)
    }
    pub fn choices() -> impl Iterator<Item = Self> {
        std::iter::once(Self::default()).chain((0..CATALOGS.len()).map(|i| Self(Some(i))))
    }
}

impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let code = String::deserialize(d)?;
        Self::parse(&code).ok_or_else(|| serde::de::Error::custom(format!("unknown language {code}")))
    }
}

struct Catalog {
    code: &'static str,
    name: &'static str,
    locales: Vec<String>,
    source: &'static str,
    messages: OnceLock<Messages>,
}

struct Messages {
    bundle: FluentBundle<FluentResource>,
    labels: HashMap<&'static str, String>,
}

fn normalize(tag: &str) -> String {
    tag.split(['.', '@']).next().unwrap_or_default().replace('_', "-").to_ascii_lowercase()
}

impl Catalog {
    fn new(source: &'static str) -> Self {
        let field = |key: &str| {
            source.lines().find_map(|line| line.strip_prefix(key)).unwrap_or_else(|| panic!("missing {key}")).trim()
        };
        let code = field("# code:");
        let name = field("# name:");
        assert!(
            !name.is_empty()
                && !code.is_empty()
                && !code.eq_ignore_ascii_case("system")
                && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "invalid language {code}"
        );
        let locales = field("# locales:").split_whitespace().map(normalize).collect();
        Self { code, name, locales, source, messages: OnceLock::new() }
    }

    // Reading the language menu should not parse every translation into memory.
    fn messages(&self) -> &Messages {
        self.messages.get_or_init(|| Messages::load(self.source, self.code))
    }
}

fn ids(source: &str) -> impl Iterator<Item = &str> {
    source
        .lines()
        .filter(|l| l.starts_with(char::is_alphabetic))
        .filter_map(|l| l.split_once('=').map(|(key, _)| key.trim()))
}

impl Messages {
    fn load(source: &'static str, code: &str) -> Self {
        let plural: LanguageIdentifier = source
            .lines()
            .find_map(|line| line.strip_prefix("# plural:"))
            .expect("missing # plural:")
            .trim()
            .parse()
            .expect("invalid plural locale");
        let mut bundle = FluentBundle::new_concurrent(vec![plural]);
        bundle.set_use_isolating(false);
        let resource =
            FluentResource::try_new(source.to_owned()).unwrap_or_else(|(_, errors)| panic!("{code}: {errors:?}"));
        bundle.add_resource(resource).unwrap();
        let mut catalog = Self { bundle, labels: HashMap::new() };
        for id in ids(source) {
            if let Some(label) = catalog.render(id, None) {
                catalog.labels.insert(id, label);
            }
        }
        catalog
    }

    fn render(&self, id: &str, args: Option<&FluentArgs<'_>>) -> Option<String> {
        let pattern = self.bundle.get_message(id)?.value()?;
        let mut errors = vec![];
        let text = self.bundle.format_pattern(pattern, args, &mut errors);
        errors.is_empty().then(|| text.into_owned())
    }
}

static CATALOGS: LazyLock<Vec<Catalog>> = LazyLock::new(|| {
    let mut list = Vec::<Catalog>::new();
    for source in SOURCES {
        let c = Catalog::new(source);
        assert!(!list.iter().any(|other| other.code.eq_ignore_ascii_case(c.code)), "duplicate language {}", c.code);
        list.push(c);
    }
    list
});
fn catalogs() -> impl Iterator<Item = &'static Catalog> {
    CATALOGS.iter()
}
static EN: LazyLock<usize> = LazyLock::new(|| Language::parse("en").unwrap().0.unwrap());
static ACTIVE: AtomicUsize = AtomicUsize::new(usize::MAX);

fn preferred(locales: impl IntoIterator<Item = impl AsRef<str>>) -> usize {
    for locale in locales {
        let mut tag = normalize(locale.as_ref());
        loop {
            if let Some(i) = catalogs().position(|c| c.locales.contains(&tag)) {
                return i;
            }
            let Some(pos) = tag.rfind('-') else { break };
            tag.truncate(pos);
        }
    }
    *EN
}
static SYSTEM: LazyLock<usize> = LazyLock::new(|| preferred(sys_locale::get_locales()));
pub fn view_name(name: &str) -> &str {
    match name {
        "Albums" => tr("app-albums"),
        "Playlists" => tr("app-playlists"),
        "Artists" => tr("app-artists"),
        "Years" => tr("app-years"),
        "Genres" => tr("app-genres"),
        "Recently added" => tr("app-added"),
        "Recently played" => tr("app-played"),
        _ => name,
    }
}
static PREFERENCE: AtomicUsize = AtomicUsize::new(usize::MAX);
pub fn selected() -> Language {
    let id = PREFERENCE.load(Ordering::Relaxed);
    Language((id != usize::MAX).then_some(id))
}
pub fn select(language: Language) -> bool {
    let preference = language.0.unwrap_or(usize::MAX);
    let changed = PREFERENCE.swap(preference, Ordering::Relaxed) != preference;
    let index = language.0.unwrap_or_else(|| *SYSTEM);
    ACTIVE.swap(index, Ordering::Relaxed) != index || changed
}
/// Language of the active catalog, including the resolved system preference.
pub fn locale() -> &'static str {
    CATALOGS.get(ACTIVE.load(Ordering::Relaxed)).map_or("en", |catalog| catalog.code)
}
fn current() -> &'static Messages {
    CATALOGS.get(ACTIVE.load(Ordering::Relaxed)).unwrap_or_else(|| &CATALOGS[*EN]).messages()
}
pub fn lookup(id: &str) -> Option<&'static str> {
    current().labels.get(id).or_else(|| CATALOGS[*EN].messages().labels.get(id)).map(String::as_str)
}
pub fn tr(id: &'static str) -> &'static str {
    lookup(id).unwrap_or(id)
}
pub fn format(id: &str, values: &[(&str, FluentValue<'_>)]) -> String {
    let mut args = FluentArgs::new();
    for (name, value) in values {
        args.set(*name, value.clone());
    }
    current()
        .render(id, Some(&args))
        .or_else(|| CATALOGS[*EN].messages().render(id, Some(&args)))
        .unwrap_or_else(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regional_fallback_and_manual_only() {
        assert_eq!(CATALOGS[preferred(["ru_RU.UTF-8"])].code, "ru");
        assert_eq!(CATALOGS[preferred(["zz-QQ"])].code, "en");
        let c = Catalog::new("# code: pirate\n# name: Pirate\n# locales:\n# plural: en\nhello = Ahoy!");
        assert!(c.locales.is_empty());
        assert_eq!(c.messages().labels["hello"], "Ahoy!");
    }
    fn variables(source: &str) -> HashMap<&str, std::collections::BTreeSet<&str>> {
        let mut messages = HashMap::new();
        let mut current = None;
        for line in source.lines() {
            if line.starts_with(char::is_alphabetic) {
                let (id, _) = line.split_once('=').unwrap();
                current = Some(messages.entry(id.trim()).or_insert_with(std::collections::BTreeSet::new));
            }
            if let Some(vars) = &mut current {
                for part in line.split('$').skip(1) {
                    let var =
                        part.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_').next().unwrap();
                    if !var.is_empty() {
                        vars.insert(var);
                    }
                }
            }
        }
        messages
    }

    #[test]
    fn catalogs_render_with_the_same_arguments() {
        let english = &CATALOGS[*EN];
        let reference = variables(english.source);
        for catalog in catalogs() {
            let actual = variables(catalog.source);
            let messages = catalog.messages();
            for id in ids(english.source) {
                assert!(messages.bundle.has_message(id), "{}: missing {id}", catalog.code);
                assert_eq!(actual.get(id), reference.get(id), "{}: {id}", catalog.code);
                if reference[id].is_empty() {
                    assert!(messages.labels.contains_key(id), "{}: invalid {id}", catalog.code);
                } else {
                    for count in [0, 1, 2, 5, 21] {
                        let mut args = FluentArgs::new();
                        for name in &reference[id] {
                            args.set(*name, count);
                        }
                        assert!(messages.render(id, Some(&args)).is_some(), "{}: invalid {id} ({count})", catalog.code);
                    }
                }
            }
        }
        let ru = CATALOGS[Language::parse("ru").unwrap().0.unwrap()].messages();
        for (n, expected) in [(1, "1 трек"), (2, "2 трека"), (5, "5 треков"), (11, "11 треков"), (21, "21 трек")]
        {
            let mut args = FluentArgs::new();
            args.set("count", n);
            assert_eq!(ru.render("ui-tracks", Some(&args)).as_deref(), Some(expected));
        }
    }
}
