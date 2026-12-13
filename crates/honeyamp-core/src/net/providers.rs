//! The host owns network policy, request pacing and binary downloads. A grant
//! revoked and reissued between two steps never revives a pending lookup.
use super::{Gate, HttpError, MAX_BODY, Service};
use honeyamp_plugins::{Host, Manifest, invoke_linked};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;

type Blob = Option<(String, Vec<u8>)>;

struct Lookup<'a> {
    gate: &'a Gate,
    service: Service,
    grant: u64,
    network: u64,
    blob: Blob,
}

impl<'a> Lookup<'a> {
    fn new(gate: &'a Gate, service: Service) -> Self {
        Self {
            gate,
            service,
            grant: gate.permissions.for_service(service).0.load(Ordering::Acquire),
            network: gate.switch.0.load(Ordering::Acquire),
            blob: None,
        }
    }

    fn allowed(&self) -> bool {
        self.grant % 2 == 1
            && self.gate.is_on()
            && self.network == self.gate.switch.0.load(Ordering::Acquire)
            && self.grant == self.gate.permissions.for_service(self.service).0.load(Ordering::Acquire)
    }

    fn run(
        &mut self,
        manifest: &[u8],
        handler: fn(&[u8]) -> Vec<u8>,
        interface: &str,
        params: Value,
    ) -> Result<Value, HttpError> {
        if !self.allowed() {
            return Err(HttpError::Offline);
        }
        let manifest = Manifest::parse(manifest).map_err(HttpError::Transport)?;
        let result = invoke_linked(&manifest, handler, interface, "lookup", params, self);
        if !self.allowed() {
            return Err(HttpError::Offline);
        }
        result.map_err(HttpError::Transport)
    }
}

impl Host for Lookup<'_> {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if !self.allowed() {
            return Err("offline".into());
        }
        let host = params["host"].as_str().ok_or("missing host")?;
        let path = params["path"].as_str().ok_or("missing path")?;
        if !path.starts_with('/') || path.starts_with("//") || path.len() > 8192 {
            return Err("invalid path".into());
        }
        let service = match host {
            "lrclib.net" => Service::Lrclib,
            "musicbrainz.org" => Service::MusicBrainz,
            "www.wikidata.org" => Service::Wikidata,
            "commons.wikimedia.org" | "upload.wikimedia.org" => Service::Commons,
            _ => return Err("unrecognized service".into()),
        };
        if (service == Service::Lrclib) != (self.service == Service::Lrclib) {
            return Err("wrong grant".into());
        }
        let response = self.gate.get(service, &format!("https://{host}{path}")).map_err(|e| e.to_string())?;
        if !self.allowed() {
            return Err("offline".into());
        }
        let status = response.status;
        match method {
            "http.get" if response.body.len() <= 256 * 1024 => {
                let text = String::from_utf8(response.body).map_err(|_| "invalid UTF-8")?;
                Ok(json!({"status":status,"text":text}))
            }
            "http.blob" if self.blob.is_none() && response.body.len() as u64 <= MAX_BODY => {
                let handle = "image-1";
                if status == 200 {
                    self.blob = Some((handle.to_owned(), response.body))
                }
                Ok(json!({"status":status,"blob":handle}))
            }
            _ => Err("unsupported or oversized response".into()),
        }
    }
}

pub(super) fn lyrics(gate: &Gate, params: Value) -> Result<Value, HttpError> {
    Lookup::new(gate, Service::Lrclib).run(
        honeyamp_lrclib::MANIFEST,
        honeyamp_lrclib::invoke,
        "honeyamp.lyrics",
        params,
    )
}

pub(super) fn picture(gate: &Gate, params: Value) -> Result<(Value, Blob), HttpError> {
    let mut lookup = Lookup::new(gate, Service::Commons);
    let response = lookup.run(
        honeyamp_artist_pictures::MANIFEST,
        honeyamp_artist_pictures::invoke,
        "honeyamp.artist-picture",
        params,
    )?;
    Ok((response, lookup.blob))
}
