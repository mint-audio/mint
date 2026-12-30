//! Sources of plugins, for everything that installs some: the launcher on a server, and the program
//! of volunteers on their own computers. See `docs/plugins.md`.
//!
//! ```text
//! mint-source.json                               what it offers, with the maker's key
//! mint-source.json.sig                           signature over exactly those bytes, base64
//! <id>/<id>-<version>-<os>-<arch>.mintplugin     plugin.json and bin/<program>, zipped
//! ```
//!
//! The key is noted when a source is added. Later lists must be signed with it, and a list names the
//! SHA-256 of every package, so it doesn't matter who serves the files.

mod address;
pub mod feature;
mod import;
pub mod link;
mod list;
mod manifest;
mod package;
pub mod packs;
mod store;
pub mod web;

pub use address::{copy_up_to, Address, Fetch};
pub use feature::Feature;
pub use import::{Account as ImportAccount, Import, IMPORT};
pub use link::Asks;
pub use list::{
    fingerprint, key_from, newer, open, platform, showable, shows_well, version_numbers, List, Package, Plugin, Version, FORMAT, LIST,
    PACKAGE_LIMIT, SIGNATURE,
};
pub use manifest::{plain, Account, Build, Manifest, Use, FEATURE, PROTOCOL};
pub use package::{find, read_records, unpack, write_records, Failed, Offer, Record, PROGRAM_LIMIT};
pub use store::{ask, pick, Added, Answer, Failing, Look, Source, Store};

/// Seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |now| now.as_secs())
}

/// Writes a file at once or not at all, readable only by its user unless `mode` says otherwise.
/// Windows goes by the rights of the folder instead.
pub fn write_private(path: &std::path::Path, contents: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp-write");
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode);
    #[cfg(not(unix))]
    let _ = mode;
    let mut file = options.open(&tmp)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)
}
