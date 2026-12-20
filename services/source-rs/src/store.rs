use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::address::{Address, Fetch};
use crate::list::{fingerprint, open, List, Package, LIST, SIGNATURE};
use crate::{now, write_private};

const LIST_LIMIT: u64 = 2 << 20;

/// Not `Debug`, as the address can hold a password.
#[derive(Clone, Deserialize, Serialize)]
pub struct Source {
    address: String,
    pub name: String,
    pub key: String,
    /// The highest one seen.
    pub serial: u64,
    /// Since when it has not worked, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failing: Option<Failing>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Failing {
    pub since: u64,
    pub why: String,
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    sources: Vec<Source>,
    /// Keys of built-in sources that somebody removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<String>,
}

impl Source {
    /// One that comes with a program instead of being added.
    pub fn built_in(address: &str, key: &str, name: &str) -> Self {
        Self { address: address.into(), name: name.into(), key: key.into(), serial: 0, failing: None }
    }

    pub fn shown(&self) -> String {
        // A folder may be gone, as on a drive that isn't plugged in.
        match self.address.contains("://") {
            true => Address::parse(&self.address).map_or("?".into(), |address| address.shown()),
            false => self.address.clone(),
        }
    }

    fn address(&self) -> Result<Address> {
        match self.address.contains("://") {
            true => Address::parse(&self.address),
            false => Ok(Address::Folder(self.address.clone().into())),
        }
    }

    fn check_serial(&self, list: &List) -> Result<()> {
        ensure!(
            list.serial >= self.serial,
            "its list is older than one that was there before, so nothing from it is used. Somebody may be showing an old copy again"
        );
        Ok(())
    }

    /// Writes a package to `to` if it is the one the list names.
    pub fn package(&self, web: &dyn Fetch, package: &Package, to: &Path) -> Result<()> {
        struct Hashing(std::fs::File, Sha256, u64);
        impl std::io::Write for Hashing {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                let count = self.0.write(bytes)?;
                self.1.update(&bytes[..count]);
                self.2 += count as u64;
                Ok(count)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.0.flush()
            }
        }
        let mut file = Hashing(std::fs::File::create(to)?, Sha256::new(), 0);
        self.address()?
            .fetch(web, &package.file, package.bytes, 1800, &mut file)
            .with_context(|| format!("the package could not be fetched from {}", self.name))?;
        let digest = format!("{:x}", file.1.finalize());
        ensure!(
            file.2 == package.bytes && digest.eq_ignore_ascii_case(&package.sha256),
            "the package from {} is not the one its maker signed, so it was not opened",
            self.name
        );
        Ok(())
    }
}

/// The signed list at an address, and its bytes.
fn read(address: &Address, web: &dyn Fetch, pinned: Option<&str>) -> Result<(List, Vec<u8>)> {
    let get = |file: &str, limit: u64| -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        address.fetch(web, file, limit, 30, &mut bytes)?;
        Ok(bytes)
    };
    let bytes = get(LIST, LIST_LIMIT)?;
    let signature = get(SIGNATURE, 1024).context("the signature of its list is missing")?;
    Ok((open(&bytes, &signature, pinned)?, bytes))
}

/// What a source answered just now.
pub struct Answer {
    pub source: Source,
    pub list: Result<List>,
    bytes: Vec<u8>,
}

/// Asks sources for their lists.
pub fn ask(sources: Vec<Source>, web: &dyn Fetch) -> Vec<Answer> {
    let ask = |source: Source| {
        let answer = source.address().and_then(|address| read(&address, web, Some(&source.key))).and_then(|(list, bytes)| {
            source.check_serial(&list)?;
            Ok((list, bytes))
        });
        match answer {
            Ok((list, bytes)) => Answer { source, list: Ok(list), bytes },
            Err(error) => Answer { source, list: Err(error), bytes: Vec::new() },
        }
    };
    sources.into_iter().map(ask).collect()
}

/// The sources somebody agreed to. What changes the file is for whoever holds its owner's lock.
pub struct Store {
    /// The file that names them, readable only by its user.
    pub file: PathBuf,
    /// The folder with the last list of each.
    pub lists: PathBuf,
    /// The source nobody has to add.
    pub built_in: Option<Source>,
    /// What people type before `source` and `plugins`, for messages that tell them to.
    pub command: &'static str,
}

impl Store {
    fn read(&self) -> Result<File> {
        match std::fs::read(&self.file) {
            // The error would quote the file.
            Ok(bytes) => serde_json::from_slice(&bytes).ok().with_context(|| format!("{} can't be read", self.file.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(File::default()),
            Err(error) => Err(error).with_context(|| format!("cannot read {}", self.file.display())),
        }
    }

    pub fn load(&self) -> Result<Vec<Source>> {
        let File { mut sources, removed } = self.read()?;
        let own = self.built_in.iter().filter(|own| !removed.contains(&own.key) && !sources.iter().any(|source| source.key == own.key));
        let own: Vec<Source> = own.cloned().collect();
        sources.extend(own);
        Ok(sources)
    }

    fn save(&self, sources: Vec<Source>) -> Result<()> {
        let mut removed = self.read().unwrap_or_default().removed;
        removed.extend(self.built_in.iter().map(|own| own.key.clone()).filter(|key| !removed.contains(key)).collect::<Vec<_>>());
        removed.retain(|key| !sources.iter().any(|source| source.key == *key));
        write_private(&self.file, &serde_json::to_vec_pretty(&File { sources, removed })?, 0o600)
            .with_context(|| format!("cannot write {}", self.file.display()))
    }

    /// The sources here and those of a backup, to put into the file.
    pub fn with_those_of(&self, backup: &[u8]) -> Result<Vec<u8>> {
        let mut file = self.read()?;
        let theirs: File = serde_json::from_slice(backup).ok().context("the plugin sources in the backup can't be read")?;
        let new = theirs.sources.into_iter().filter(|their| !file.sources.iter().any(|source| source.key == their.key));
        let new: Vec<Source> = new.collect();
        file.sources.extend(new);
        Ok(serde_json::to_vec_pretty(&file)?)
    }

    fn list_file(&self, source: &Source) -> PathBuf {
        self.lists.join(format!("{}.json", fingerprint(&source.key).replace(' ', "")))
    }

    /// What a source offered when it was last asked.
    pub fn last(&self, source: &Source) -> Option<List> {
        List::parse(&std::fs::read(self.list_file(source)).ok()?).ok()
    }

    /// Remembers answers.
    pub fn note(&self, answers: &[Answer]) -> Result<()> {
        if answers.is_empty() {
            return Ok(());
        }
        let mut sources = self.load()?;
        for answer in answers {
            // It may have been removed or changed in the meantime.
            let Some(source) = sources.iter_mut().find(|source| source.key == answer.source.key) else {
                continue;
            };
            match &answer.list {
                Ok(list) if list.serial >= source.serial => {
                    source.serial = list.serial;
                    source.name = list.name.clone();
                    source.failing = None;
                    std::fs::create_dir_all(&self.lists)?;
                    write_private(&self.list_file(source), &answer.bytes, 0o600)?;
                }
                Ok(_) => {}
                Err(error) => {
                    let since = source.failing.as_ref().map_or_else(now, |failing| failing.since);
                    source.failing = Some(Failing { since, why: format!("{error:#}") });
                }
            }
        }
        self.save(sources)
    }

    /// Looks at what is at an address, before somebody agrees to it.
    pub fn look(&self, address: &str, web: &dyn Fetch) -> Result<Look> {
        let address = Address::parse(address)?;
        let pinned = self.built_in.as_ref().filter(|own| own.address == address.text()).map(|own| own.key.as_str());
        let (list, bytes) = read(&address, web, pinned).with_context(|| format!("{} can't be added", address.shown()))?;
        let moved = |source: &&Source| source.key == list.key && source.address != address.text();
        let replaces = self.load()?.iter().find(moved).map(Source::shown);
        Ok(Look { address, list, bytes, replaces })
    }

    /// Adds a source, or gives the one with this key its new address.
    pub fn add(&self, look: Look) -> Result<Added> {
        let mut sources = self.load()?;
        let text = look.address.text();
        let added = match sources.iter_mut().find(|source| source.key == look.list.key) {
            Some(source) => {
                source.check_serial(&look.list)?;
                match std::mem::replace(&mut source.address, text.clone()) == text {
                    true => Added::Known,
                    false => Added::Moved,
                }
            }
            None => {
                if let Some(other) = sources.iter().find(|source| source.address == text) {
                    bail!(
                        "{} is there already, with another key ({}, now {}). If the maker confirms the new key, remove it first: {} source remove {:?}",
                        other.name,
                        fingerprint(&other.key),
                        fingerprint(&look.list.key),
                        self.command,
                        other.name
                    );
                }
                let (name, key, serial) = (look.list.name.clone(), look.list.key.clone(), look.list.serial);
                sources.push(Source { address: text, name, key, serial, failing: None });
                Added::New
            }
        };
        let source = sources.iter().find(|source| source.key == look.list.key).cloned().context("just added")?;
        self.save(sources)?;
        self.note(&[Answer { source, list: Ok(look.list), bytes: look.bytes }])?;
        Ok(added)
    }

    /// Forgets a source. Plugins from it stay, without updates.
    pub fn remove(&self, which: &str) -> Result<Source> {
        let mut sources = self.load()?;
        let gone = sources.remove(pick(&sources, which, self.command)?);
        self.save(sources)?;
        let _ = std::fs::remove_file(self.list_file(&gone));
        Ok(gone)
    }
}

/// A source somebody is looking at, not yet agreed to.
pub struct Look {
    address: Address,
    pub list: List,
    bytes: Vec<u8>,
    /// Where the source with this key is until now, if that is another address.
    replaces: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Added {
    New,
    Moved,
    Known,
}

impl Look {
    /// What somebody sees who looks at this address, for tests of how that is shown.
    pub fn pretend(address: Address, list: List) -> Self {
        Self { address, list, bytes: Vec::new(), replaces: None }
    }

    pub fn question(&self) -> &'static str {
        if self.replaces.is_some() { "Use this address instead?" } else { "Add this source?" }
    }

    /// One line for each thing to know before agreeing.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("Name:     {}", self.list.name),
            format!("Address:  {}", self.address.shown()),
            format!("Key:      {}", fingerprint(&self.list.key)),
        ];
        if !self.list.description.is_empty() {
            lines.insert(1, format!("          {}", self.list.description));
        }
        lines.push(if self.list.plugins.is_empty() { "It offers nothing yet." } else { "It offers:" }.into());
        for plugin in &self.list.plugins {
            let version = plugin.obstacle().unwrap_or_else(|| plugin.newest().map_or_else(String::new, |(version, _)| version.into()));
            lines.push(format!("  {:<14} {} · {version}", plugin.id, plugin.name));
        }
        if let Some(old) = &self.replaces {
            lines.insert(0, format!("You have this source already, from {old}. That address would be forgotten, with any password in it."));
        }
        lines
    }
}

/// The source with this key, or the one somebody means by its number in the list or its name. Makers
/// choose the names, so a number is never one.
pub fn pick(sources: &[Source], which: &str, command: &str) -> Result<usize> {
    if let Some(index) = sources.iter().position(|source| source.key == which) {
        return Ok(index);
    }
    if let Ok(number) = which.parse::<usize>() {
        ensure!((1..=sources.len()).contains(&number), "there is no source number {number}; `{command} source` lists them");
        return Ok(number - 1);
    }
    let named: Vec<usize> = (0..sources.len()).filter(|index| sources[*index].name.eq_ignore_ascii_case(which)).collect();
    match named[..] {
        [one] => Ok(one),
        [] => bail!("there is no source {which:?}; `{command} source` lists them"),
        _ => bail!("more than one source has this name; use its number from `{command} source`"),
    }
}
