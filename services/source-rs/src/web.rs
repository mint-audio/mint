//! The `web` folder of a plugin: pages with code of their own, and what they need. `docs/feature-plugins.md` says where
//! Mint shows them. A package may hold nothing but plain files of these kinds, with plain names.
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};

pub const FOLDER: &str = "web";
pub const MOST: usize = 300;
pub const LARGEST: u64 = 32 << 20;
pub const ALL: u64 = 128 << 20;
const DEEP: usize = 4;

const KINDS: [(&str, &str); 18] = [
    ("html", "text/html; charset=utf-8"), ("js", "text/javascript; charset=utf-8"), ("css", "text/css; charset=utf-8"), ("json", "application/json"),
    ("txt", "text/plain; charset=utf-8"), ("wasm", "application/wasm"), ("woff2", "font/woff2"), ("svg", "image/svg+xml"), ("png", "image/png"),
    ("jpg", "image/jpeg"), ("webp", "image/webp"), ("mp3", "audio/mpeg"), ("m4a", "audio/mp4"), ("ogg", "audio/ogg"), ("opus", "audio/ogg"),
    ("flac", "audio/flac"), ("wav", "audio/wav"), ("bin", "application/octet-stream"),
];

/// A name of a file or a folder that means the same everywhere.
pub fn plain(name: &str) -> bool {
    (1..=100).contains(&name.len()) && !name.starts_with('.') && !name.ends_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// What an app is told this file is; nothing for a path that can't be in a package.
pub fn kind(path: &str) -> Option<&'static str> {
    let parts: Vec<&str> = path.split('/').collect();
    let ending = parts.last()?.rsplit_once('.')?.1;
    (parts.len() <= DEEP && parts.iter().all(|part| plain(part))).then(|| KINDS.iter().find(|(known, _)| *known == ending).map(|(_, kind)| *kind)).flatten()
}

/// Every file of the folder, as `web/…` and where it is, sorted. Nothing without such a folder.
pub fn files(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    let mut open = vec![(String::new(), dir.join(FOLDER))];
    if std::fs::symlink_metadata(&open[0].1).is_err() {
        return Ok(found);
    }
    let mut size = 0;
    while let Some((path, folder)) = open.pop() {
        for entry in std::fs::read_dir(&folder).with_context(|| format!("cannot read {}", folder.display()))? {
            let entry = entry?;
            let name = entry.file_name().into_string().ok().filter(|name| plain(name)).with_context(|| format!("{} has a name that doesn't work everywhere", entry.path().display()))?;
            let path = if path.is_empty() { name } else { format!("{path}/{name}") };
            let kind_of = entry.file_type()?;
            if kind_of.is_dir() {
                ensure!(path.split('/').count() < DEEP, "{FOLDER}/{path} is too deep");
                open.push((path, entry.path()));
            } else if kind_of.is_file() {
                ensure!(kind(&path).is_some(), "{FOLDER}/{path} is no kind of file that a page can have");
                let long = entry.metadata()?.len();
                size += long;
                ensure!(long <= LARGEST && size <= ALL, "{FOLDER}/{path} is too large (up to {} MB, and {} MB in all)", LARGEST >> 20, ALL >> 20);
                found.push((format!("{FOLDER}/{path}"), entry.path()));
            } else {
                bail!("{FOLDER}/{path} is not a plain file");
            }
        }
    }
    ensure!(found.len() <= MOST, "{FOLDER} has more than {MOST} files");
    found.sort();
    Ok(found)
}

/// Whether every page that names a file of the folder has it.
pub fn complete(feature: &crate::feature::Feature, has: impl Fn(&str) -> bool) -> Result<()> {
    for page in &feature.pages {
        if let Some(app) = &page.app {
            ensure!(has(&format!("{FOLDER}/{app}")), "the page {} shows {FOLDER}/{app}, which isn't there", page.id);
        }
    }
    if let Some(voices) = feature.host.as_ref().and_then(|host| host.voices.as_ref()) {
        ensure!(has(&format!("{FOLDER}/{}", voices.app)), "its voices are in {FOLDER}/{}, which isn't there", voices.app);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_paths_to_files_a_page_can_have() {
        assert_eq!(kind("index.html"), Some("text/html; charset=utf-8"));
        assert_eq!(kind("a/b/c.js"), Some("text/javascript; charset=utf-8"));
        for path in ["", "..", "../x.js", "a/../x.js", "/x.js", "a//x.js", "a\\x.js", ".x.js", "x", "x.exe", "x.php", "a/b/c/d/e.js", "x.js.", "%2e%2e/x.js", "a b.js"] {
            assert_eq!(kind(path), None, "{path}");
        }
    }
}
