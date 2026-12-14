//! Plugin contracts and isolated invocation. Host access is mediated by the player.

/// Maximum size of a serialized call or reply.
pub const MAX_MESSAGE: usize = 1024 * 1024;
/// Upper bound for an executable payload.
pub const MAX_MODULE: usize = 16 * 1024 * 1024;

pub mod manifest;
pub mod native;
pub mod oauth;
pub mod wasm;
pub use manifest::{Action, Dependency, Manifest, Permission, Runtime};
mod settings;
pub use settings::{PathPicker, Setting, SettingKind};
pub mod package;
pub use package::Package;
pub mod catalog;
pub mod interfaces;
pub mod registry;
pub mod source;
pub use registry::Registry;
pub mod broker;
pub use broker::{Host, invoke_linked};
