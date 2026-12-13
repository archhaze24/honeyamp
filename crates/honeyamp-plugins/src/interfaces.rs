//! Resolve declared plugin interfaces before activating any of the plugins.

use std::collections::{BTreeMap, BTreeSet};

use crate::Manifest;

const MAX_PLUGINS: usize = 256;
const MAX_DEPENDENCIES: usize = 2048;

#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum ResolveError {
    #[error("plugin dependency graph exceeds size limit")]
    TooLarge,
    #[error("invalid plugin manifest: {0}")]
    Invalid(String),
    #[error("duplicate plugin ID: {0}")]
    Duplicate(String),
    #[error("{caller} has no compatible provider for {interface}")]
    Missing { caller: String, interface: String },
    #[error("{caller} has multiple compatible providers for {interface}")]
    Ambiguous { caller: String, interface: String },
    #[error("required plugin dependency cycle through {caller} and {provider}")]
    Cycle { caller: String, provider: String },
}

#[derive(Debug, Default)]
pub struct Resolution {
    routes: BTreeMap<String, BTreeMap<String, String>>,
    order: Vec<String>,
}

impl Resolution {
    pub fn provider(&self, caller: &str, interface: &str) -> Option<&str> {
        self.routes.get(caller)?.get(interface).map(String::as_str)
    }

    /// Providers precede their callers, including resolved optional dependencies.
    pub fn activation_order(&self) -> &[String] {
        &self.order
    }

    fn reaches(&self, start: &str, target: &str) -> bool {
        let mut stack = vec![start];
        let mut visited = BTreeSet::new();
        while let Some(id) = stack.pop() {
            if id == target {
                return true;
            }
            if visited.insert(id)
                && let Some(routes) = self.routes.get(id)
            {
                stack.extend(routes.values().map(String::as_str));
            }
        }
        false
    }
}

/// Pass only enabled plugins whose permissions have been approved. Rebuild on
/// changes to grants, manifests or selections. Selections map interface to ID
/// and must agree with any provider restriction in the caller's manifest.
pub fn resolve(enabled: &[Manifest], selections: &BTreeMap<String, String>) -> Result<Resolution, ResolveError> {
    if enabled.len() > MAX_PLUGINS {
        return Err(ResolveError::TooLarge);
    }
    let mut budget = MAX_DEPENDENCIES;
    let mut plugins = BTreeMap::new();
    for plugin in enabled {
        budget = budget.checked_sub(plugin.requires.len()).ok_or(ResolveError::TooLarge)?;
        plugin.validate().map_err(ResolveError::Invalid)?;
        if plugins.insert(&plugin.id, plugin).is_some() {
            return Err(ResolveError::Duplicate(plugin.id.clone()));
        }
    }

    let mut result = Resolution { routes: BTreeMap::new(), order: Vec::new() };
    // Build the mandatory graph first. For competing optional edges, caller
    // and interface names break ties independently of discovery order.
    for optional in [false, true] {
        for (&caller, plugin) in &plugins {
            for (interface, dep) in &plugin.requires {
                if dep.optional != optional {
                    continue;
                }
                let mut candidates = plugins.values().filter(|p| {
                    dep.provider.as_ref().is_none_or(|id| id == &p.id)
                        && selections.get(interface).is_none_or(|id| id == &p.id)
                        && p.provides.get(interface).is_some_and(|version| dep.version.matches(version))
                });
                let provider = match (candidates.next(), candidates.next()) {
                    (Some(p), None) if !result.reaches(&p.id, caller) => &p.id,
                    _ if optional => continue,
                    (None, _) => {
                        return Err(ResolveError::Missing { caller: caller.clone(), interface: interface.clone() });
                    }
                    (_, Some(_)) => {
                        return Err(ResolveError::Ambiguous { caller: caller.clone(), interface: interface.clone() });
                    }
                    (Some(p), None) => {
                        return Err(ResolveError::Cycle { caller: caller.clone(), provider: p.id.clone() });
                    }
                };
                result.routes.entry(caller.clone()).or_default().insert(interface.clone(), provider.clone());
            }
        }
    }

    let mut active = BTreeSet::new();
    while let Some(id) = plugins.keys().copied().find(|id| {
        !active.contains(*id)
            && result.routes.get(*id).is_none_or(|routes| routes.values().all(|provider| active.contains(provider)))
    }) {
        active.insert(id);
        result.order.push(id.clone());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dependency, Permission};
    use serde_json::json;

    fn plugin(id: &str, interface: &str) -> Manifest {
        let value = json!({
            "api": 1, "id": id, "name": id, "runtime": "wasm", "version": "9.0.0",
            "provides": { (interface): "1.2.0" }
        });
        Manifest::parse(&serde_json::to_vec(&value).unwrap()).unwrap()
    }

    fn require(plugin: &mut Manifest, interface: &str, optional: bool) {
        plugin.permissions.insert(Permission::Interface(interface.into()));
        plugin
            .requires
            .insert(interface.into(), Dependency { version: "^1.1".parse().unwrap(), optional, provider: None });
    }

    #[test]
    fn resolves_only_declared_interfaces_with_compatible_interface_versions() {
        let mut caller = plugin("caller", "view");
        require(&mut caller, "lyrics", false);
        let mut other = plugin("other", "lyrics");
        other.provides.insert("lyrics".into(), "2.0.0".parse().unwrap());
        let mut plugins = vec![caller, other];
        assert!(matches!(resolve(&plugins, &BTreeMap::new()), Err(ResolveError::Missing { .. })));
        plugins.push(plugin("provider", "lyrics"));
        let graph = resolve(&plugins, &BTreeMap::new()).unwrap();
        assert_eq!(graph.provider("caller", "lyrics"), Some("provider"));
        assert_eq!(graph.provider("other", "lyrics"), None);
        assert_eq!(graph.provider("caller", "view"), None);
        let selected = BTreeMap::from([("lyrics".into(), "other".into())]);
        assert!(matches!(resolve(&plugins, &selected), Err(ResolveError::Missing { .. })));
    }

    #[test]
    fn ambiguous_providers_need_a_selection_or_pin_and_conflicts_fail_closed() {
        let mut caller = plugin("caller", "view");
        require(&mut caller, "lyrics", false);
        let mut plugins = [caller, plugin("one", "lyrics"), plugin("two", "lyrics")];
        let defaults = BTreeMap::new();
        assert!(matches!(resolve(&plugins, &defaults), Err(ResolveError::Ambiguous { .. })));
        let selected = BTreeMap::from([("lyrics".into(), "two".into())]);
        assert_eq!(resolve(&plugins, &selected).unwrap().provider("caller", "lyrics"), Some("two"));
        plugins[0].requires.get_mut("lyrics").unwrap().provider = Some("one".into());
        assert_eq!(resolve(&plugins, &defaults).unwrap().provider("caller", "lyrics"), Some("one"));
        assert!(matches!(resolve(&plugins, &selected), Err(ResolveError::Missing { .. })));
        require(&mut plugins[0], "lyrics", true);
        require(&mut plugins[0], "missing", true);
        let graph = resolve(&plugins, &defaults).unwrap();
        assert_eq!(graph.provider("caller", "lyrics"), None);
        assert_eq!(graph.provider("caller", "missing"), None);
    }

    #[test]
    fn optional_edges_yield_to_required_edges_regardless_of_discovery_order() {
        let mut plugins = [plugin("a", "x"), plugin("b", "y"), plugin("c", "z")];
        require(&mut plugins[0], "z", false);
        require(&mut plugins[1], "x", false);
        require(&mut plugins[2], "y", false);
        assert!(matches!(resolve(&plugins, &BTreeMap::new()), Err(ResolveError::Cycle { .. })));
        require(&mut plugins[0], "z", true);
        for _ in 0..2 {
            let graph = resolve(&plugins, &BTreeMap::new()).unwrap();
            assert_eq!(graph.activation_order(), ["a", "b", "c"]);
            assert_eq!(graph.provider("a", "z"), None);
            plugins.reverse();
        }
        require(&mut plugins[1], "x", true);
        let graph = resolve(&plugins, &BTreeMap::new()).unwrap();
        assert_eq!(graph.activation_order(), ["b", "c", "a"]);
        assert_eq!(graph.provider("a", "z"), Some("c"));
        assert_eq!(graph.provider("b", "x"), None);
    }

    #[test]
    fn rejects_duplicates_undeclared_permissions_and_oversized_graphs() {
        let mut caller = plugin("caller", "view");
        let defaults = BTreeMap::new();
        let duplicates = [caller.clone(), caller.clone()];
        assert!(matches!(resolve(&duplicates, &defaults), Err(ResolveError::Duplicate(_))));
        require(&mut caller, "lyrics", true);
        caller.permissions.clear();
        assert!(matches!(resolve(&[caller], &defaults), Err(ResolveError::Invalid(_))));
        let plugins = vec![plugin("provider", "lyrics"); MAX_PLUGINS + 1];
        assert!(matches!(resolve(&plugins, &defaults), Err(ResolveError::TooLarge)));
        let mut many = plugin("consumer", "view");
        for i in 0..=MAX_DEPENDENCIES {
            require(&mut many, &format!("interface{i}"), true);
        }
        assert!(matches!(resolve(&[many], &defaults), Err(ResolveError::TooLarge)));
    }
}
