//! Storage rights for the current listener. Reply to `honeyamp.offline` v1
//! method `access` only after verifying the account with the service.
//! Explicitly revoke access with both `pin` and `cache` false. Report a
//! transient connection failure as an error so the last grant can expire normally.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    /// Stable, nonsecret account identifier. Never include a URL, cookie or credential.
    pub account: String,
    /// Exclusive Unix timestamp in seconds, independent of individual response expiry.
    pub expires: u64,
    /// Complete recordings in the ordinary cache may play without a connection.
    pub cache: bool,
    /// The listener can request downloads exempt from ordinary cache eviction.
    pub pin: bool,
    /// Locked copies can remain after sign-out until the same listener signs in.
    #[serde(default)]
    pub retain_on_logout: bool,
}

impl Access {
    pub fn parse(value: Value) -> Result<Self, &'static str> {
        const INVALID: &str = "invalid offline access";
        if !value.is_object() {
            return Err(INVALID);
        }
        let reply: Self = serde_json::from_value(value).map_err(|_| INVALID)?;
        if reply.account.trim().is_empty()
            || reply.account.trim() != reply.account
            || reply.account.chars().count() > 256
            || reply.account.contains("://")
            || reply.account.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
            || reply.expires > i64::MAX as u64
            || reply.retain_on_logout && !reply.pin
        {
            return Err(INVALID);
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn separate_rights_and_explicit_denial() {
        for (cache, pin) in [(true, true), (true, false), (false, true), (false, false)] {
            let value = json!({"account":"a1","expires":0,"cache":cache,"pin":pin});
            let access = Access::parse(value).unwrap();
            assert_eq!((access.cache, access.pin, access.retain_on_logout), (cache, pin, false));
        }
    }

    #[test]
    fn reject_invalid_identifiers_and_unknown_fields_without_echoing_input() {
        let valid = json!({"account":"a1","expires":654321,"cache":true,"pin":false});
        for account in ["", " a1", "a\nb", "a\u{2029}b", "https://example.test/1", &"a".repeat(257)] {
            let mut value = valid.clone();
            value["account"] = account.into();
            assert_eq!(Access::parse(value).err(), Some("invalid offline access"));
        }
        for (field, invalid) in [
            ("extra", json!(true)),
            ("expires", json!(-1)),
            ("expires", json!(u64::MAX)),
            ("pin", json!("yes")),
            ("retain_on_logout", json!(true)),
        ] {
            let mut value = valid.clone();
            value[field] = invalid;
            assert!(Access::parse(value).is_err());
        }
        assert!(Access::parse(json!(["a1", 654321, true, false, false])).is_err());
    }
}
