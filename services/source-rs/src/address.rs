use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};

use crate::LIST;

/// How files come from the internet. It follows redirects from `https` only to `https`, writes at most
/// `limit` bytes, and leaves the address out of its errors.
pub trait Fetch {
    fn get(&self, url: &str, limit: u64, seconds: u32, to: &mut dyn Write) -> Result<()>;
}

/// Where a source is. An address can hold a password or a secret path, so this has no `Debug` and is
/// only ever shown without them.
#[derive(Clone, PartialEq)]
pub enum Address {
    Folder(PathBuf),
    /// Ends with `/`.
    Web(String),
}

impl Address {
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        let Some((scheme, rest)) = text.split_once("://") else {
            let path = match (text.strip_prefix("~/"), std::env::home_dir()) {
                (Some(rest), Some(home)) => home.join(rest),
                _ => PathBuf::from(text),
            };
            return folder(&path)
                .map(Self::Folder)
                .context("there is no such folder here; an address on the internet starts with https://");
        };
        ensure!(
            text.bytes().all(|b| b.is_ascii_graphic() && !b"\"\\<>^`{|}?#".contains(&b)),
            "this address has characters in it that don't belong there"
        );
        let host = host_of(rest);
        let name = match host.strip_prefix('[') {
            Some(rest) => rest.split(']').next().unwrap_or_default(),
            None => host.split(':').next().unwrap_or_default(),
        };
        ensure!(!name.is_empty(), "this address names no server");
        match scheme.to_ascii_lowercase().as_str() {
            "https" => {}
            "http" if name == "127.0.0.1" || (name == "::1" && host.starts_with('[')) => {}
            "http" => bail!("only https:// addresses are safe enough for programs (http:// works for 127.0.0.1)"),
            _ => bail!("a source is an https:// address or a folder"),
        }
        let base = text.strip_suffix(LIST).filter(|base| base.ends_with('/')).unwrap_or(text);
        let slash = if base.ends_with('/') { "" } else { "/" };
        Ok(Self::Web(format!("{}://{}{slash}", scheme.to_ascii_lowercase(), &base[scheme.len() + 3..])))
    }

    /// For the settings file only.
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Folder(path) => path.display().to_string(),
            Self::Web(url) => url.clone(),
        }
    }

    /// For people: without name, password and path.
    pub fn shown(&self) -> String {
        match self {
            Self::Folder(path) => path.display().to_string(),
            Self::Web(url) => {
                let (scheme, rest) = url.split_once("://").unwrap_or_default();
                let more = rest.split_once('/').is_some_and(|(_, path)| !path.is_empty());
                format!("{scheme}://{}/{}", host_of(rest), if more { "…" } else { "" })
            }
        }
    }

    /// Writes one of its files to `to`, at most `limit` bytes of it.
    pub(crate) fn fetch(&self, web: &dyn Fetch, file: &str, limit: u64, seconds: u32, to: &mut dyn Write) -> Result<()> {
        match self {
            Self::Folder(folder) => {
                let path = folder.join(file);
                let mut options = std::fs::OpenOptions::new();
                options.read(true);
                // Opening a pipe would wait for somebody to write to it.
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
                let file = options.open(&path).with_context(|| format!("{} can't be read", path.display()))?;
                ensure!(file.metadata()?.is_file(), "{} is not a file", path.display());
                copy_up_to(file, limit, to)
            }
            Self::Web(base) => web.get(&format!("{base}{file}"), limit, seconds, to),
        }
    }
}

fn folder(path: &Path) -> Option<PathBuf> {
    // Windows' own full form of a path looks odd to people.
    let full = if cfg!(windows) { std::path::absolute(path) } else { std::fs::canonicalize(path) };
    full.ok().filter(|path| path.is_dir())
}

/// `host[:port]` of what follows `://`.
fn host_of(rest: &str) -> &str {
    let authority = rest.split('/').next().unwrap_or_default();
    authority.rsplit('@').next().unwrap_or_default()
}

pub fn copy_up_to(from: impl Read, limit: u64, to: &mut dyn Write) -> Result<()> {
    let copied = std::io::copy(&mut from.take(limit + 1), to)?;
    ensure!(copied <= limit, "a file there is larger than it may be");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_shown_without_their_secrets() {
        for (text, shown) in [
            ("https://plugins.example.org", "https://plugins.example.org/"),
            ("HTTPS://ada:pass%40@plugins.example.org:8443/k3y/mint-source.json", "https://plugins.example.org:8443/…"),
            ("http://127.0.0.1:8000/x", "http://127.0.0.1:8000/…"),
            ("http://[::1]:8000", "http://[::1]:8000/"),
        ] {
            let address = Address::parse(text).unwrap();
            assert_eq!(address.shown(), shown);
            assert!(matches!(address, Address::Web(url) if url.ends_with('/') && !url.contains(LIST)));
        }
        for bad in [
            "http://plugins.example.org", "http://127.0.0.1.example.org", "http://127.0.0.1@example.org", "http://::1", "ftp://127.0.0.1",
            "file:///etc", "https://", "https://a b", "https://x/\"\nurl=file:///etc/passwd", "https://x\\@127.0.0.1", "https://x/?key=1",
            "plugins.example.org", "/no/such/folder",
        ] {
            assert!(Address::parse(bad).is_err(), "{bad}");
        }
        let here = std::env::temp_dir();
        assert!(matches!(Address::parse(&here.display().to_string()).unwrap(), Address::Folder(path) if path.is_dir()));
    }
}
