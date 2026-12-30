//! What Mint and its plugins of the second kind say to each other. Such a plugin is a program of
//! its own on the same machine; Mint asks it over HTTP on loopback. README.md has the wire format.

pub mod catalog;
pub mod download;
pub mod feature;
pub mod import;
#[cfg(feature = "fake")]
pub mod fake;
mod files;
mod frames;
mod local;
pub mod music;
pub mod server;
mod wire;

pub use import::IMPORT;
pub use local::{Audio, Local, Places, Plugin, Reply, Unreachable, LOCAL_PLUGINS};
pub use wire::{About, Trouble, PROTOCOL, PROTOCOL_HEADER};

/// What a plugin can do, as written in `does`.
pub const MUSIC: &str = "music";
pub const DOWNLOAD: &str = "download";
pub const VIDEO: &str = "video";
/// Music from any source, answered the way a plugin on the web does.
pub const CATALOG: &str = "catalog";
/// Pages and other places in Mint of its own: `docs/feature-plugins.md`.
pub const FEATURE: &str = "feature";
/// Hears what happens in Mint and does things in it, to connect it with other apps: `docs/link-plugins.md`. Mint speaks
/// this part with `services/link-rs`, not with [`Plugin`].
pub const LINK: &str = "link";

pub fn valid_video_id(value: &str) -> bool {
    value.len() == 11
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
