use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::address::Fetch;
use crate::feature::{new_asks, sentences};
use crate::list::{shows_well, List, Package, Plugin};
use crate::manifest::Manifest;
use crate::store::{pick, Answer, Source};
use crate::{link, web, write_private, Asks};

pub const PROGRAM_LIMIT: u64 = 512 << 20;
const MANIFEST_LIMIT: u64 = 64 << 10;

// ----- what is installed ----------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The key of its source, and how that was called. Updates only come from there.
    pub source: String,
    pub source_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Failed>,
}

/// A version that was undone.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Failed {
    pub version: String,
    pub at: u64,
    pub why: String,
}

pub fn read_records(file: &Path) -> Result<Vec<Record>> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("{} can't be read", file.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", file.display())),
    }
}

pub fn write_records(file: &Path, mut records: Vec<Record>) -> Result<()> {
    records.sort_by(|a, b| a.id.cmp(&b.id));
    write_private(file, &serde_json::to_vec_pretty(&records)?, 0o600).with_context(|| format!("cannot write {}", file.display()))
}

// ----- one package ----------------------------------------------------------------------

/// Unpacks a package that has been checked into the new folder `to`. It may hold nothing but
/// `plugin.json`, the program that names, and the `web` folder of its pages.
pub fn unpack(package: &Path, to: &Path, limit: u64) -> Result<Manifest> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(package)?).context("it is no zip file")?;
    // Most tools that make a zip of a folder add an entry for the folder.
    let pages: Vec<String> = zip.file_names().filter(|name| name.starts_with("web/") && !name.ends_with('/')).map(str::to_owned).collect();
    let files = zip.file_names().filter(|name| !name.ends_with('/') || !(*name == "bin/" || name.starts_with("web/"))).count();
    ensure!(files == 2 + pages.len(), "it must hold plugin.json, one program and the files of its pages, and nothing else");
    ensure!(pages.len() <= web::MOST && pages.iter().all(|name| web::kind(&name["web/".len()..]).is_some()), "its web folder holds something that no page can have");
    let mut take = |name: &str, to: &Path, limit: u64, _mode: u32| -> Result<u64> {
        let entry = zip.by_name(name).ok().with_context(|| format!("it has no {name}"))?;
        // Links are files of another kind.
        let plain = entry.is_file() && entry.unix_mode().is_none_or(|mode| mode & 0o170000 == 0o100000 || mode & 0o170000 == 0);
        ensure!(plain, "{name} is not a plain file");
        let mut file = std::fs::File::create(to)?;
        // Counted here, as the size a zip claims can be wrong.
        let written = std::io::copy(&mut std::io::Read::take(entry, limit + 1), &mut file)?;
        ensure!(written <= limit, "{name} is too large (up to {} MB)", limit.div_ceil(1 << 20));
        file.sync_all()?;
        #[cfg(unix)]
        std::fs::set_permissions(to, std::os::unix::fs::PermissionsExt::from_mode(_mode))?;
        Ok(written)
    };
    std::fs::create_dir_all(to.join("bin"))?;
    take("plugin.json", &to.join("plugin.json"), MANIFEST_LIMIT, 0o644)?;
    let manifest = Manifest::read(to)?;
    let name = format!("bin/{}{}", manifest.program(), std::env::consts::EXE_SUFFIX);
    take(&name, &manifest.path(), limit, 0o755)?;
    let mut size = 0;
    for page in &pages {
        let file = to.join(page);
        std::fs::create_dir_all(file.parent().context("a file without a folder")?)?;
        size += take(page, &file, web::LARGEST, 0o644)?;
        ensure!(size <= web::ALL, "its web folder is too large (up to {} MB)", web::ALL >> 20);
    }
    if let Some(feature) = manifest.feature() {
        web::complete(&feature, |name| pages.iter().any(|page| page == name))?;
    }
    Ok(manifest)
}

/// A version somebody can install, and the source it is from.
#[derive(Clone)]
pub struct Offer {
    pub source: Source,
    pub plugin: Plugin,
    pub version: String,
    /// What this version wants as a feature of Mint, as its list says.
    pub asks: Vec<String>,
    /// What it hears and does, as its list says.
    pub link: Option<Asks>,
    package: Package,
}

impl Offer {
    /// Its newest version, or the one that was asked for.
    pub fn new(source: &Source, list: &List, id: &str, version: Option<&str>) -> Result<Option<Self>> {
        let Some(plugin) = list.plugins.iter().find(|plugin| plugin.id == id) else {
            return Ok(None);
        };
        if let Some(why) = plugin.obstacle() {
            bail!("{} from {} can't be installed: {why}", plugin.name, source.name);
        }
        let (version, package) = match version {
            None => plugin.newest().context("it has no version")?,
            Some(wanted) => plugin.here().find(|(version, _)| *version == wanted).with_context(|| {
                let there: Vec<&str> = plugin.here().map(|(version, _)| version).collect();
                format!("{} doesn't offer {} {wanted}, only {}", source.name, plugin.name, there.join(", "))
            })?,
        };
        let known = plugin.versions.iter().find(|known| known.version == version);
        let (asks, link) = known.map(|known| (known.asks.clone(), known.link.clone())).unwrap_or_default();
        if let Some(why) = link.as_ref().and_then(link::obstacle) {
            bail!("{} {version} from {} can't be installed: it {why}", plugin.name, source.name);
        }
        Ok(Some(Self { source: source.clone(), version: version.into(), asks, link, package: package.clone(), plugin: plugin.clone() }))
    }

    /// What it is and who made it, to know before agreeing.
    pub fn about(&self) -> Vec<String> {
        let plugin = &self.plugin;
        let maker = if plugin.maker.is_empty() { "somebody who gives no name" } else { &plugin.maker };
        let mut lines = vec![format!("{} {} by {maker}, from {}", plugin.name, self.version, self.source.name)];
        if !plugin.description.is_empty() {
            lines.push(plugin.description.clone());
        }
        lines.push(format!("Offers: {}", plugin.does.join(", ")));
        lines.extend(self.says());
        lines
    }

    /// What it wants, in sentences.
    pub fn says(&self) -> Vec<String> {
        sentences(&self.asks).into_iter().chain(self.link.iter().flat_map(link::sentences)).collect()
    }

    /// Downloads the package to the new file `package`, checks it and unpacks it into `files`.
    pub fn fetch(&self, web: &dyn Fetch, package: &Path, files: &Path) -> Result<Manifest> {
        self.source.package(web, &self.package, package)?;
        let manifest = unpack(package, files, PROGRAM_LIMIT).context("the package was refused")?;
        ensure!(
            manifest.id == self.plugin.id && manifest.version == self.version && manifest.protocol == self.plugin.protocol,
            "the package was refused: it holds {} {:?}, but the list says {} {}",
            manifest.id,
            manifest.version,
            self.plugin.id,
            self.version
        );
        ensure!(
            new_asks(&self.asks, &manifest.asks()).is_empty() && link::beyond(self.link.as_ref(), manifest.link()).is_empty(),
            "the package was refused: it asks for more than its source says. Its maker has to build the source again with a newer Mint"
        );
        ensure!(shows_well(&manifest.name, 80), "the package was refused: its name is not valid");
        Ok(manifest)
    }
}

/// What can be installed under this id, from one source or the only one that has it. Without a
/// `version` the newest. `command` is what people type before `source` and `plugins`.
pub fn find(answers: &[Answer], id: &str, from: Option<&str>, version: Option<&str>, command: &str) -> Result<Offer> {
    let sources: Vec<Source> = answers.iter().map(|answer| answer.source.clone()).collect();
    ensure!(!sources.is_empty(), "there is no source yet; add one first: {command} source add ADDRESS");
    let only = from.map(|which| pick(&sources, which, command)).transpose()?;
    let (mut found, mut problems) = (Vec::new(), Vec::new());
    for (_, answer) in answers.iter().enumerate().filter(|(index, _)| only.is_none_or(|only| only == *index)) {
        match &answer.list {
            Ok(list) => match Offer::new(&answer.source, list, id, version) {
                Ok(offer) => found.extend(offer),
                Err(error) => problems.push(format!("{error:#}")),
            },
            Err(error) => problems.push(format!("{}: {error:#}", answer.source.name)),
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 if problems.is_empty() => bail!("no source offers {id:?}; `{command} plugins` lists what there is"),
        0 => bail!("{id:?} was not found. {}", problems.join(". ")),
        _ => {
            let names: Vec<_> = found.iter().map(|offer| offer.source.name.as_str()).collect();
            bail!("more than one source offers {id}: {}. Say which: --from {:?}", names.join(", "), names[0])
        }
    }
}
