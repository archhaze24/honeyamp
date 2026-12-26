//! Sign-in fields belong to the approved package. Their values never go in the manifest.

use super::{BTreeSet, Deserialize, Manifest, Permission, Runtime, Serialize, domain, identifier, valid_text};

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub struct SessionField {
    pub key: String,
    pub label: String,
    /// The one HTTPS host that may receive this value through substitution.
    pub host: String,
    #[serde(default)]
    pub optional: bool,
}

impl Manifest {
    pub fn session_fields(&self) -> Option<&[SessionField]> {
        self.permissions.iter().find_map(|p| match p {
            Permission::Session(fields) => Some(fields.as_slice()),
            _ => None,
        })
    }

    pub fn has_account(&self) -> bool {
        self.account.is_some() || self.session_fields().is_some()
    }

    pub(super) fn validate_web(&self) -> Result<(), String> {
        let mut session = false;
        for permission in &self.permissions {
            match permission {
                Permission::WebRequest(host) => {
                    if self.runtime != Runtime::Wasm
                        || !domain(host)
                        || !self.permissions.contains(&Permission::Network(host.clone()))
                    {
                        return Err("web_request requires WebAssembly and network access to the same host".into());
                    }
                }
                Permission::Session(fields) => {
                    if session
                        || self.account.is_some()
                        || !(1..=4).contains(&fields.len())
                        || fields.iter().all(|field| field.optional)
                    {
                        return Err(
                            "expected one sign-in form with at least one required field and no OAuth account".into()
                        );
                    }
                    session = true;
                    let mut keys = BTreeSet::new();
                    for field in fields {
                        if !identifier(&field.key)
                            || !keys.insert(&field.key)
                            || !valid_text(&field.label, 64)
                            || field.label.trim() != field.label
                            || field.label.contains([
                                '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}',
                                '\u{2068}', '\u{2069}',
                            ])
                            || !self.permissions.contains(&Permission::WebRequest(field.host.clone()))
                        {
                            return Err(
                                "each sign-in field needs a unique key, a label and an approved web_request host"
                                    .into(),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        if !session && self.permissions.contains(&Permission::ReadSession) {
            return Err("read_session requires a sign-in form".into());
        }
        Ok(())
    }
}
