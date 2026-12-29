//! An export or a playable result alone gives no right to keep a local copy.
use super::{Host, Manifest, Registry, interface_request, json, provides_v1, source};

impl Manifest {
    pub fn provides_offline(&self) -> bool {
        provides_v1(self, source::SOURCE)
            && self.provides[source::SOURCE].minor >= 3
            && provides_v1(self, source::PLAYBACK)
            && provides_v1(self, source::OFFLINE)
    }
}

impl Registry {
    /// Ask the selected service to verify the current account and its storage rights.
    /// The caller can resume a previous grant locally until the service deadline.
    pub fn offline_access_at(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        host: &mut dyn Host,
    ) -> Result<source::offline::Access, String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        if package.digest() != digest || !package.manifest().provides_offline() {
            return Err("unavailable offline provider".into());
        }
        let params = interface_request(source::OFFLINE, "access", json!({}))?;
        let reply = self.invoke_package_at(
            &package,
            Some(session),
            "interface.call",
            params,
            Some((source::SOURCE, id)),
            host,
        )?;
        source::offline::Access::parse(reply).map_err(String::from)
    }
}
