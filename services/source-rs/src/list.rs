use std::collections::BTreeMap;

use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Asks, PROTOCOL};

pub const LIST: &str = "mint-source.json";
pub const SIGNATURE: &str = "mint-source.json.sig";
pub const FORMAT: u32 = 1;
pub const PACKAGE_LIMIT: u64 = 256 << 20;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct List {
    pub format: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The maker's public key, base64.
    pub key: String,
    /// Grows with every build, so that nobody can show an old list again.
    pub serial: u64,
    pub plugins: Vec<Plugin>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub maker: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub does: Vec<String>,
    pub runs_for: Vec<String>,
    pub protocol: u32,
    /// Newest first.
    pub versions: Vec<Version>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Version {
    pub version: String,
    /// By platform, such as `linux-x86_64`.
    pub packages: BTreeMap<String, Package>,
    /// What a plugin that is a feature wants; see [`crate::feature::sentences`]. Older lists have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<String>,
    /// What it hears and does, when `asks` names `link`; see [`crate::link`]. One that can't be read is none, and then the
    /// package is refused, not the list.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "readable")]
    pub link: Option<Asks>,
}

fn readable<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Asks>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(from)?).ok())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Package {
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
}

pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// `1.2.0` as something that can be compared. Versions are also names of folders, so nothing else is one.
pub fn version_numbers(version: &str) -> Option<Vec<u64>> {
    let plain = version.len() <= 40 && version.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    plain.then(|| version.split('.').map(|part| part.parse().ok()).collect()).flatten()
}

pub fn newer(version: &str, than: &str) -> bool {
    version_numbers(version) > version_numbers(than)
}

/// Text from elsewhere that is shown on a terminal: no control characters, nothing that turns it around.
pub fn shows_well(text: &str, longest: usize) -> bool {
    text.chars().count() <= longest && !text.chars().any(odd)
}

fn odd(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// An error that may quote such a text, as one that can be shown.
pub fn showable(error: anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!(format!("{error:#}").replace(odd, "\u{fffd}"))
}

fn safe_file(file: &str) -> bool {
    file.split('/').all(|part| {
        !part.is_empty() && !part.starts_with('.') && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
}

impl List {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Any {
            format: u32,
        }
        let any: Any = serde_json::from_slice(bytes).context("its list can't be read")?;
        ensure!(any.format == FORMAT, "its list is made for another version of Mint (format {})", any.format);
        let list: Self = serde_json::from_slice(bytes).context("its list can't be read")?;
        ensure!(!list.name.trim().is_empty() && shows_well(&list.name, 80) && shows_well(&list.description, 500), "its name is not valid");
        // Sources are also chosen by their number.
        ensure!(list.name.trim().parse::<usize>().is_err(), "its name is only a number");
        for (index, plugin) in list.plugins.iter().enumerate() {
            let words = plugin.does.iter().chain(&plugin.runs_for);
            let valid = crate::plain(&plugin.id)
                && !list.plugins[..index].iter().any(|other| other.id == plugin.id)
                && !plugin.name.trim().is_empty()
                && shows_well(&plugin.name, 80)
                && shows_well(&plugin.maker, 80)
                && shows_well(&plugin.description, 500)
                && words.clone().count() <= 40
                && words.into_iter().all(|word| shows_well(word, 40))
                && plugin.icon.as_ref().is_none_or(|icon| safe_file(icon))
                && plugin.versions.iter().all(|version| {
                    version_numbers(&version.version).is_some()
                        && version.asks.len() <= 60
                        && version.asks.iter().all(|ask| shows_well(ask, 60))
                        && version.link.iter().flat_map(|link| link.hears.iter().chain(&link.acts)).all(|name| shows_well(name, 90))
                        && version.packages.values().all(|package| safe_file(&package.file) && package.bytes <= PACKAGE_LIMIT)
                });
            ensure!(valid, "its list has an entry that makes no sense (number {})", index + 1);
        }
        Ok(list)
    }
}

impl Plugin {
    /// The versions made for this computer.
    pub fn here(&self) -> impl Iterator<Item = (&str, &Package)> {
        self.versions.iter().filter_map(|version| Some((version.version.as_str(), version.packages.get(&platform())?)))
    }

    pub fn newest(&self) -> Option<(&str, &Package)> {
        self.here().max_by_key(|(version, _)| version_numbers(version))
    }

    /// Why none of its versions can be installed here, if so.
    pub fn obstacle(&self) -> Option<String> {
        if self.protocol != PROTOCOL {
            return Some(format!("needs {} Mint (protocol {})", if self.protocol > PROTOCOL { "a newer" } else { "an older" }, self.protocol));
        }
        self.newest().is_none().then(|| format!("not made for this computer ({})", platform()))
    }
}

pub fn key_from(text: &str) -> Result<VerifyingKey> {
    let bytes: [u8; 32] = STANDARD.decode(text.trim())?.try_into().ok().context("a key has 32 bytes")?;
    Ok(VerifyingKey::from_bytes(&bytes)?)
}

/// What people compare: the first half of the key's SHA-256.
pub fn fingerprint(key: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(STANDARD.decode(key.trim()).unwrap_or_default()));
    let groups: Vec<&str> = (0..8).map(|index| &digest[index * 4..index * 4 + 4]).collect();
    groups.join(" ")
}

/// Reads a list signed with the key `pinned`, or with the one it names when none is known yet.
pub fn open(bytes: &[u8], signature: &[u8], pinned: Option<&str>) -> Result<List> {
    // Nothing in here counts before the signature has been checked, except to explain a failure.
    #[derive(Deserialize)]
    struct Named {
        key: String,
    }
    let named = serde_json::from_slice::<Named>(bytes).map(|list| list.key).context("there is something else than a list of plugins there")?;
    let key = pinned.unwrap_or(&named);
    let signed = || -> Result<()> {
        // `base64` breaks it into two lines.
        let signature: Vec<u8> = signature.iter().copied().filter(|byte| !byte.is_ascii_whitespace()).collect();
        let signature: [u8; 64] = STANDARD.decode(signature)?.try_into().ok().context("a signature has 64 bytes")?;
        Ok(key_from(key)?.verify_strict(bytes, &Signature::from_bytes(&signature))?)
    };
    if named.trim() != key {
        bail!(
            "its list is signed with another key than the one you agreed to when you added it (then {}, now {}), so nothing from it is used. \
             If the maker confirms a new key, remove the source and add it again",
            fingerprint(key),
            fingerprint(&named)
        );
    }
    ensure!(signed().is_ok(), "the signature doesn't belong to its list: the list was changed, or is being uploaded right now. Nothing from it is used");
    List::parse(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("1.10.0", "1.9.3") && !newer("1.0", "1.0") && newer("0.1", "garbage"));
        for bad in ["", "1..2", "v1", "1.0-beta", "..", "1/2", "+1"] {
            assert_eq!(version_numbers(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_list_must_make_sense() {
        let list = serde_json::json!({"format": 1, "name": "Demo", "key": "", "serial": 1, "new_field": true, "plugins": [{
            "id": "demo", "name": "Demo", "does": ["music"], "runs_for": ["something_new"], "protocol": 9,
            "versions": [{"version": "1.0", "packages": {"linux-x86_64": {"file": "demo/demo-1.0.mintplugin", "bytes": 5, "sha256": "00"}}}],
        }]});
        let parse = |list: &serde_json::Value| List::parse(list.to_string().as_bytes());
        let ok = parse(&list).unwrap();
        assert!(ok.plugins[0].obstacle().unwrap().contains("a newer Mint"));
        let package = "/plugins/0/versions/0/packages/linux-x86_64";
        for (path, value) in [
            ("/format".to_string(), serde_json::json!(2)),
            ("/name".into(), "\u{1b}[2Jx".into()),
            ("/name".into(), "1".into()),
            ("/plugins/0/id".into(), "../x".into()),
            ("/plugins/0/maker".into(), "\u{202e}x".into()),
            ("/plugins/0/versions/0/version".into(), "../1".into()),
            (format!("{package}/file"), "../x".into()),
            (format!("{package}/file"), "a//b".into()),
            (format!("{package}/bytes"), (PACKAGE_LIMIT + 1).into()),
        ] {
            let mut bad = list.clone();
            if path.ends_with("maker") {
                bad["plugins"][0]["maker"] = value;
            } else {
                *bad.pointer_mut(&path).unwrap() = value;
            }
            assert!(parse(&bad).is_err(), "{path}");
        }
        let mut wants = list.clone();
        wants["plugins"][0]["versions"][0]["asks"] = serde_json::json!(["data", "shows:page"]);
        assert_eq!(parse(&wants).unwrap().plugins[0].versions[0].asks, ["data", "shows:page"]);
        let same = serde_json::to_string(&ok).unwrap();
        assert!(!same.contains("asks") && !same.contains("link"), "other lists stay as they are");
        // What a Mint from before features reads of it.
        #[derive(Deserialize)]
        struct Before {
            version: String,
            packages: BTreeMap<String, Package>,
        }
        let before: Before = serde_json::from_value(wants["plugins"][0]["versions"][0].clone()).unwrap();
        assert_eq!((before.version.as_str(), before.packages.len()), ("1.0", 1));
        wants["plugins"][0]["versions"][0]["asks"] = serde_json::json!(["\u{1b}[2J"]);
        assert!(parse(&wants).is_err());
        let mut links = list.clone();
        links["plugins"][0]["versions"][0]["link"] = serde_json::json!({"version": 1, "hears": ["song.*"], "acts": []});
        assert_eq!(parse(&links).unwrap().plugins[0].versions[0].link.as_ref().unwrap().hears, ["song.*"]);
        links["plugins"][0]["versions"][0]["link"] = serde_json::json!("something of tomorrow");
        assert_eq!(parse(&links).unwrap().plugins[0].versions[0].link, None, "the rest of the list still counts");
        links["plugins"][0]["versions"][0]["link"] = serde_json::json!({"version": 1, "hears": ["\u{1b}[2J"]});
        assert!(parse(&links).is_err());
        let mut twice = list.clone();
        twice["plugins"] = serde_json::json!([list["plugins"][0], list["plugins"][0]]);
        assert!(parse(&twice).is_err());
    }
}
