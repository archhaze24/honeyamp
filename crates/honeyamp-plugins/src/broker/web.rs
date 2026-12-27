//! Approved web operations are never delegated to another package.

use super::{ACCOUNT_CHANGED, Guest, Manifest, Permission, Registry, Session, Value, provides_v1, source};
use serde::Deserialize;

pub enum WebOperation {
    Request { host: String, params: Value },
    ProbeAudio { url: String },
    Status,
    Read { key: String },
    Set { key: String, host: String, value: String },
    Remove { key: String },
}

/// Contains an opaque keychain address only for a plugin with its own sign-in
/// form. OAuth credentials cannot be opened through these operations.
pub struct WebAccess<'a> {
    pub manifest: &'a Manifest,
    registry: &'a Registry,
    digest: [u8; 32],
    epoch: u64,
    key: Option<String>,
}

impl WebAccess<'_> {
    pub fn session_key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    pub fn current(&self) -> bool {
        let id = &self.manifest.id;
        if let Some(key) = &self.key {
            self.registry.account_key_at(id, self.digest, Some(self.epoch)).is_ok_and(|k| k == *key)
        } else {
            self.registry.session_epoch(id, self.digest).ok() == Some(self.epoch)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    key: String,
    host: String,
    value: String,
}

const INVALID: &str = "invalid secret parameters";
const DENIED: &str = "plugin permission denied";

// Host errors are strings. Only these complete codes can cross the probe boundary.
pub(super) fn probe_error(error: &str) -> (&str, &str) {
    const FAILED: &str = "Could not check audio seeking.";
    let http = error
        .strip_prefix("audio_http_")
        .is_some_and(|status| matches!(status.as_bytes(), [b'4' | b'5', b'0'..=b'9', b'0'..=b'9']));
    match error {
        "Network access denied." => ("network_disabled", error),
        "Account access cancelled." | "Web requests are unavailable during prefetch." => ("host_error", error),
        "audio_range_invalid"
        | "audio_range_status"
        | "audio_200_content_range"
        | "audio_200_encoding"
        | "audio_200_transfer"
        | "audio_200_transfer_length"
        | "audio_200_length"
        | "audio_206_encoding"
        | "audio_206_transfer"
        | "audio_206_no_range"
        | "audio_206_total"
        | "audio_206_bounds"
        | "audio_206_no_length"
        | "audio_206_length"
        | "audio_206_etag"
        | "audio_206_short_body"
        | "audio_206_long_body"
        | "audio_duplicate_length"
        | "audio_duplicate_range"
        | "audio_duplicate_encoding"
        | "audio_duplicate_transfer"
        | "audio_duplicate_etag"
        | "audio_redirect_denied"
        | "audio_redirect_invalid"
        | "audio_timeout"
        | "audio_network" => (error, FAILED),
        _ if http => (error, FAILED),
        _ => ("host_error", FAILED),
    }
}

impl Session<'_> {
    pub(super) fn web_operation<'a>(
        &self,
        guest: Guest<'a>,
        depth: usize,
        method: &str,
        params: Value,
    ) -> Result<(WebAccess<'a>, WebOperation), String> {
        let Guest::Installed { registry, package, epoch, .. } = guest else { return Err(DENIED.into()) };
        if depth != 1 {
            return Err("web operations cannot be delegated".into());
        }
        let manifest = package.manifest();
        let digest = package.digest();
        let fields = manifest.session_fields();
        let operation = match method {
            "http.request" => {
                let host = params["host"].as_str().ok_or("missing network host")?.to_owned();
                self.check(guest, Some(&Permission::WebRequest(host.clone())))?;
                WebOperation::Request { host, params }
            }
            "http.probe_audio" => {
                let url = params["url"].as_str().ok_or("missing audio URL")?;
                if !provides_v1(manifest, source::PLAYBACK)
                    || !provides_v1(manifest, source::SOURCE)
                    || params.as_object().is_none_or(|o| o.len() != 1)
                    || url.len() > 8192
                    || !crate::catalog::download_url(url)
                {
                    return Err("invalid audio probe".into());
                }
                let host = url["https://".len()..].split('/').next().ok_or("missing audio host")?;
                self.check(guest, Some(&Permission::Network(host.to_owned())))?;
                WebOperation::ProbeAudio { url: url.to_owned() }
            }
            _ => {
                let fields = fields.ok_or(DENIED)?;
                let editable =
                    |key: &str| crate::manifest::identifier(key) && fields.iter().all(|field| field.key != key);
                match method {
                    "secrets.status" if params.as_object().is_some_and(|o| o.is_empty()) => WebOperation::Status,
                    "secrets.get" => {
                        self.check(guest, Some(&Permission::ReadSession))?;
                        let Key { key } = serde_json::from_value(params).map_err(|_| INVALID)?;
                        if !crate::manifest::identifier(&key) {
                            return Err(INVALID.into());
                        }
                        WebOperation::Read { key }
                    }
                    "secrets.set" => {
                        let Entry { key, host, value } = serde_json::from_value(params).map_err(|_| INVALID)?;
                        if !editable(&key) || value.is_empty() || value.chars().any(char::is_control) {
                            return Err(INVALID.into());
                        }
                        self.check(guest, Some(&Permission::WebRequest(host.clone())))?;
                        WebOperation::Set { key, host, value }
                    }
                    "secrets.remove" => {
                        let Key { key } = serde_json::from_value(params).map_err(|_| INVALID)?;
                        if !editable(&key) {
                            return Err(INVALID.into());
                        }
                        WebOperation::Remove { key }
                    }
                    _ => return Err(INVALID.into()),
                }
            }
        };
        let epoch = match epoch {
            Some(epoch) => epoch,
            None => registry.session_epoch(&manifest.id, digest).map_err(|_| DENIED)?,
        };
        let key = fields
            .map(|_| registry.account_key_at(&manifest.id, digest, Some(epoch)))
            .transpose()
            .map_err(|_| ACCOUNT_CHANGED)?;
        Ok((WebAccess { manifest, registry, digest, epoch, key }, operation))
    }
}
