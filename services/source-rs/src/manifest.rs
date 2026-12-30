use std::path::{Component, Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::{feature::Feature, link::{self, Asks}, Import, IMPORT};

/// What this Mint and its plugins speak; see `services/plugin-rs/README.md`.
pub const PROTOCOL: u32 = 2;
/// The word in `does` for a plugin that is a whole feature of Mint.
pub const FEATURE: &str = "feature";

/// A plugin's `plugin.json`.
#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// What it offers, in a sentence, and who made it.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub maker: String,
    /// A picture, from the plugin's folder.
    #[serde(default)]
    pub icon: Option<PathBuf>,
    pub protocol: u32,
    pub does: Vec<String>,
    /// It runs while mintd uses any of these.
    pub runs_for: Vec<Use>,
    /// How its program is made; one that is made in another way only has its name in `program`.
    #[serde(default)]
    pub build: Option<Build>,
    #[serde(default)]
    program: Option<String>,
    #[serde(default)]
    pub account: Option<Account>,
    /// What it adds to Mint as a whole feature, as written; see [`Manifest::feature`].
    #[serde(default)]
    feature: Option<serde_json::Value>,
    /// What it brings over from other services, as written; see [`Manifest::import`].
    #[serde(default)]
    import: Option<serde_json::Value>,
    /// What it hears of what happens in Mint, and does there; see [`crate::link`].
    #[serde(default)]
    link: Option<Asks>,
    /// Where it was read from.
    #[serde(skip)]
    dir: PathBuf,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Use {
    /// Music from any source, as a `catalog`.
    Plugins,
    Imports,
    MusicSearch,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Build {
    /// The Cargo manifest, from the plugin's folder.
    pub manifest: PathBuf,
    pub binary: String,
}

/// An account people can sign in to with the plugin's program: `account login|logout|status|expired`.
#[derive(Clone, Debug, Deserialize)]
pub struct Account {
    /// There while somebody is signed in, from the folder in `MINT_HOME`.
    pub file: PathBuf,
    /// What it is called, and why to sign in: for the launcher's Accounts page.
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub about: String,
    /// The plugin works without it too.
    #[serde(default)]
    pub optional: bool,
}

fn inside(path: &Path) -> bool {
    path.components().next().is_some() && path.components().all(|part| matches!(part, Component::Normal(_)))
}

/// The id of a plugin, or the name of its program.
pub fn plain(text: &str) -> bool {
    text.len() <= 64
        && text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl Manifest {
    /// Reads `plugin.json` from a folder with any name.
    pub fn read(dir: &Path) -> Result<Self> {
        let file = dir.join("plugin.json");
        let read = || -> Result<Self> {
            let mut manifest: Self = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
            ensure!(plain(&manifest.id), "its id is not valid");
            ensure!(manifest.protocol == PROTOCOL, "it needs protocol {}, this Mint speaks {PROTOCOL}", manifest.protocol);
            ensure!(manifest.build.as_ref().is_none_or(|build| inside(&build.manifest)), "its build is not valid");
            ensure!(plain(manifest.program()), "it doesn't name its program");
            ensure!(manifest.account.as_ref().is_none_or(|a| inside(&a.file)), "its account file is not valid");
            ensure!(manifest.icon.as_ref().is_none_or(|icon| inside(icon)), "its icon is not valid");
            match (&manifest.link, manifest.does.iter().any(|does| does == link::DOES)) {
                (None, false) => {}
                (None, true) => bail!("\"does\" names \"link\", but there is no \"link\" that says what it hears and does"),
                (Some(_), false) => bail!("\"link\" is there, but \"does\" doesn't name it"),
                (Some(asks), true) => {
                    if let Some(why) = link::obstacle(asks) {
                        bail!("it {why}");
                    }
                    asks.check().map_err(anyhow::Error::msg)?;
                }
            }
            manifest.dir = dir.to_path_buf();
            Ok(manifest)
        };
        read().map_err(crate::showable).with_context(|| format!("cannot use the plugin {}", file.display()))
    }

    /// What it adds to Mint, for a plugin that says it is a `feature`.
    pub fn feature(&self) -> Option<Feature> {
        self.does.iter().any(|does| does == FEATURE).then_some(())?;
        Some(Feature::read(self.feature.as_ref().unwrap_or(&serde_json::Value::Null)))
    }

    /// What it can bring over, for a plugin that says it does `import`.
    pub fn import(&self) -> Option<Import> {
        self.does.iter().any(|does| does == IMPORT).then(|| Import::read(self.import.as_ref().unwrap_or(&serde_json::Value::Null)))
    }

    /// What it hears and does, for a plugin that says it does `link`.
    pub fn link(&self) -> Option<&Asks> {
        self.link.as_ref()
    }

    /// Whether it has data of its own on this server.
    pub fn keeps_data(&self) -> bool {
        self.does.iter().any(|does| does == FEATURE || does == link::DOES)
    }

    /// The same for its maker, who can still put right what Mint would leave out.
    pub fn feature_strictly(&self) -> Result<Option<Feature>> {
        let feature = self.feature();
        let import = self.import();
        ensure!(import.is_some() || self.import.is_none(), "\"import\" is there, but \"does\" doesn't name it");
        if let Some(import) = &import {
            ensure!(self.runs_for.iter().any(|used| matches!(used, Use::Imports | Use::Plugins)), "\"import\" needs \"imports\" or \"plugins\" in \"runs_for\"");
            ensure!(import.troubles.is_empty(), "\"import\" can't stay like this: {}", import.troubles.join("; "));
            let fields = feature.as_ref().map(|feature| feature.server.as_slice()).unwrap_or_default();
            let missing = import.account.iter().flat_map(|account| &account.needs).find(|id| !fields.iter().any(|field| field.id == **id));
            ensure!(missing.is_none(), "\"import\" needs the setting {}, which \"feature\" doesn't have", missing.map_or("", |id| id));
        }
        ensure!(feature.is_some() || self.feature.is_none(), "\"feature\" is there, but \"does\" doesn't name it");
        if let Some(feature) = &feature {
            ensure!(self.runs_for.contains(&Use::Plugins), "a feature needs \"plugins\" in \"runs_for\"");
            ensure!(feature.contract <= crate::feature::CONTRACT, "\"feature\" is written for a newer Mint (contract {})", feature.contract);
            ensure!(feature.troubles.is_empty(), "\"feature\" can't stay like this: {}", feature.troubles.join("; "));
        }
        ensure!(self.link.is_none() || self.runs_for.contains(&Use::Plugins), "\"link\" needs \"plugins\" in \"runs_for\"");
        Ok(feature)
    }

    /// What people agree to before they install it; nothing for a plugin that only brings music. What the word `link`
    /// means is in [`Manifest::link`].
    pub fn asks(&self) -> Vec<String> {
        let feature = self.feature().map(|feature| {
            feature.asks().into_iter().chain(self.import().into_iter().flat_map(|import| import.asks())).collect::<Vec<_>>()
        });
        let mut asks = feature.unwrap_or_default();
        if self.link.is_some() {
            for word in ["data", link::DOES] {
                if !asks.iter().any(|ask| ask == word) {
                    asks.push(word.to_owned());
                }
            }
        }
        asks
    }

    /// The name of its program, without Windows' `.exe`.
    pub fn program(&self) -> &str {
        self.program.as_deref().or(self.build.as_ref().map(|build| build.binary.as_str())).unwrap_or_default()
    }

    /// The folder it was read from.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where its program is in the folder it was read from.
    pub fn path(&self) -> PathBuf {
        self.dir.join("bin").join(format!("{}{}", self.program(), std::env::consts::EXE_SUFFIX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn read(change: impl FnOnce(&mut Value)) -> Result<Manifest> {
        let mut file = json!({"id": "demo", "name": "Demo", "version": "1.0", "maker": "Ada", "description": "Tries things.", "protocol": 2, "does": ["link"],
            "runs_for": ["plugins"], "program": "demo", "link": {"version": 1, "hears": ["song.*"], "acts": ["player.pause"]}});
        change(&mut file);
        let dir = std::env::temp_dir().join(format!("mint-manifest-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("plugin.json"), file.to_string())?;
        let manifest = Manifest::read(&dir);
        std::fs::remove_dir_all(&dir)?;
        manifest
    }

    #[test]
    fn a_plugin_can_do_nothing_but_link() {
        let manifest = read(|_| {}).unwrap();
        assert_eq!(manifest.link().unwrap().acts, ["player.pause"]);
        assert_eq!(manifest.asks(), ["data", "link"]);
        assert!(manifest.keeps_data() && manifest.feature_strictly().unwrap().is_none());
        // Beside a feature, which has data anyway.
        let both = read(|file| (file["does"], file["feature"]) = (json!(["feature", "link"]), json!({"contract": 1, "home": true}))).unwrap();
        assert_eq!(both.asks().iter().filter(|ask| *ask == "data").count(), 1);
        assert!(both.asks().contains(&"link".into()));
        let none = read(|file| { file["does"] = json!(["catalog"]); file.as_object_mut().unwrap().remove("link"); }).unwrap();
        assert!(none.link().is_none() && none.asks().is_empty() && !none.keeps_data());
    }

    #[test]
    fn a_link_that_makes_no_sense_is_refused_with_a_sentence() {
        let refused = |change: fn(&mut Value)| format!("{:#}", read(change).unwrap_err());
        assert!(refused(|file| { file.as_object_mut().unwrap().remove("link"); }).contains("there is no \"link\" that says"));
        assert!(refused(|file| file["does"] = json!(["catalog"])).contains("\"does\" doesn't name it"));
        assert!(refused(|file| file["link"] = json!({"version": 1})).contains("asks for nothing"));
        assert!(refused(|file| file["link"]["hears"] = json!(["Songs!"])).contains("no name of an event or act"));
        assert!(refused(|file| file["link"]["version"] = json!(2)).contains("needs a newer Mint (link 2)"));
        let only_imports = read(|file| file["runs_for"] = json!(["imports"])).unwrap();
        assert!(only_imports.feature_strictly().unwrap_err().to_string().contains("runs_for"));
    }
}
