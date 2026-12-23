//! Device authorization maps host-owned values to service field names.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub type Fields = BTreeMap<String, String>;

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DeviceFlow {
    pub request: Fields,
    pub poll: Fields,
    pub grant: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preflight: Option<Preflight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<Fields>,
    #[serde(default, skip_serializing_if = "Fields::is_empty")]
    pub codes: Fields,
    #[serde(default, skip_serializing_if = "Fields::is_empty")]
    pub tokens: Fields,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Preflight {
    pub path: String,
    pub request: Fields,
    pub field: String,
}

pub const CODE_FIELDS: &[&str] = &["device_code", "user_code", "interval", "expires_in"];
pub const TOKEN_FIELDS: &[&str] = &["access_token", "refresh_token", "expires_in", "token_type"];
const PUBLIC: &[&str] = &["client_id", "device_id", "device_name", "scope"];

fn name(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn form(fields: &Fields, required: &[&str], optional: &[&str]) -> bool {
    let mut seen = BTreeSet::new();
    required.iter().all(|key| fields.contains_key(*key))
        && fields.iter().all(|(key, wire)| {
            (required.contains(&key.as_str()) || optional.contains(&key.as_str())) && name(wire) && seen.insert(wire)
        })
}

fn response(fields: &Fields, keys: &[&str], error: &str) -> bool {
    // Include implicit names so renaming just one field cannot alias another.
    let mut seen = BTreeSet::from([error]);
    fields.keys().all(|key| keys.contains(&key.as_str()))
        && keys.iter().all(|key| {
            let wire = fields.get(*key).map_or(*key, String::as_str);
            name(wire) && seen.insert(wire)
        })
}

impl DeviceFlow {
    pub fn validate(&self) -> Result<(), String> {
        let error = self.error.as_deref().unwrap_or("error");
        if !(1..=256).contains(&self.grant.len())
            || !self.grant.bytes().all(|b| b.is_ascii_alphanumeric() || b":/._-".contains(&b))
            || !name(error)
            || !form(&self.request, &["client_id"], &["device_id", "device_name", "scope", "challenge"])
            || !form(
                &self.poll,
                &["grant_type", "device_code", "client_id"],
                &["client_secret", "device_id", "device_name", "scope"],
            )
            || self.refresh.as_ref().is_some_and(|fields| {
                !form(fields, &["grant_type", "refresh_token", "client_id"], &["client_secret", "scope"])
            })
            || !response(&self.codes, CODE_FIELDS, error)
            || !response(&self.tokens, TOKEN_FIELDS, error)
            || self.request.contains_key("challenge") != self.preflight.is_some()
        {
            return Err("Invalid device authorization fields.".into());
        }
        if let Some(step) = &self.preflight
            && (!step.path.starts_with('/')
                || step.path.len() > 1024
                || !step.path[1..].split('/').all(|s| name(s) && !matches!(s, "." | ".."))
                || !name(&step.field)
                || step.field == error
                || !form(&step.request, &["client_id"], PUBLIC))
        {
            return Err("Invalid device authorization preflight.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preflight_accepts_only_a_relative_endpoint_and_public_inputs() {
        let mut flow: DeviceFlow = serde_json::from_value(json!({
            "request":{"client_id":"app","challenge":"nonce"},
            "preflight":{"path":"/device/challenge","request":{"client_id":"app"},"field":"nonce"},
            "poll":{"grant_type":"kind","device_code":"code","client_id":"app"},
            "grant":"device"
        }))
        .unwrap();
        flow.validate().unwrap();
        for path in ["https://other.example/path", "//host/path", "/../path", "/a%2fb", "/path?key=value"] {
            flow.preflight.as_mut().unwrap().path = path.into();
            assert!(flow.validate().is_err());
        }
        let step = flow.preflight.as_mut().unwrap();
        step.path = "/challenge".into();
        step.request.insert("client_secret".into(), "secret".into());
        assert!(flow.validate().is_err());
    }

    #[test]
    fn reject_ambiguous_mappings_and_private_values_in_public_forms() {
        let base = json!({
            "request":{"client_id":"app"},
            "poll":{"grant_type":"kind","device_code":"code","client_id":"app"},
            "grant":"urn:ietf:params:oauth:grant-type:device_code"
        });
        for patch in [
            json!({"request":{"client_id":"app","client_secret":"password"}}),
            json!({"request":{"client_id":"app","device_id":"app"}}),
            json!({"request":{"client_id":"app&extra"}}),
            json!({"poll":{"client_id":"app"}}),
            json!({"grant":"a&b"}),
            json!({"codes":{"user_code":"device_code"}}),
            json!({"tokens":{"refresh_token":"access_token"}}),
            json!({"error":"user_code"}),
            json!({"request":{"client_id":"app","challenge":"nonce"}}),
        ] {
            let mut value = base.clone();
            value.as_object_mut().unwrap().extend(patch.as_object().unwrap().clone());
            assert!(serde_json::from_value::<DeviceFlow>(value).unwrap().validate().is_err());
        }
    }
}
