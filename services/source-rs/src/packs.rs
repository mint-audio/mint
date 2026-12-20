//! Large files a feature needs, such as a model and what runs it: `packs` in its `plugin.json`. An
//! administrator chooses one with a setting, reads how large it is and lets Mint fetch it. Mint does the
//! downloading, so the plugin needs no internet, and every file is pinned by its SHA-256.
//!
//! ```text
//! <folder of the plugin>/<pack>/…            the files, as `to` says
//! <folder of the plugin>/<pack>/ready        written last; which files these are
//! <folder of the plugin>/downloads/<sha256>  while not everything is there
//! ```

use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::feature::{valid_id, Field, Kind};
use crate::shows_well;

/// More than any model that runs at somebody's home.
const LARGEST: u64 = 20 << 30;
const DOWNLOADS: &str = "downloads";

#[derive(Clone, Debug, PartialEq)]
pub struct Pack {
    pub id: String,
    pub name: String,
    pub about: String,
    /// The setting of the server and the value that choose this pack.
    pub setting: String,
    pub value: String,
    /// Empty for every processor.
    arch: Vec<String>,
    pub card: Option<Card>,
    files: Vec<File>,
}

/// An NVIDIA graphics card with at least this driver and so many megabytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    driver: u32,
    memory: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
    arch: Option<String>,
    /// Its place in the pack, or the folder for what comes out of it.
    to: PathBuf,
    unpack: Option<Unpack>,
}

/// Names of files in an archive, with `*` for anything.
#[derive(Clone, Debug, PartialEq)]
struct Unpack {
    zip: bool,
    take: Vec<String>,
    leave: Vec<String>,
}

const ARCHS: [&str; 2] = ["x86_64", "aarch64"];

fn line(given: &Value, longest: usize) -> Option<String> {
    let text = given.as_str()?.trim();
    (!text.is_empty() && shows_well(text, longest)).then(|| text.to_owned())
}

fn arch(given: &Value) -> Option<String> {
    given.as_str().filter(|arch| ARCHS.contains(arch)).map(str::to_owned)
}

impl File {
    fn read(given: &Value) -> Option<Self> {
        let url = given["url"].as_str().filter(|url| url.starts_with("https://") && url.len() <= 1000 && url.bytes().all(|b| b.is_ascii_graphic()))?;
        let sha256 = given["sha256"].as_str().filter(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))?;
        let to = PathBuf::from(given["to"].as_str()?);
        let inside = to.components().next().is_some() && to.components().all(|part| matches!(part, Component::Normal(_)));
        let names = |at: &str| -> Option<Vec<String>> {
            let all = given[at].as_array().map_or(&[][..], Vec::as_slice);
            all.iter().map(|name| name.as_str().filter(|name| (1..=100).contains(&name.len())).map(str::to_owned)).collect()
        };
        let unpack = match given["unpack"].as_str() {
            None if given["unpack"].is_null() => None,
            Some(kind @ ("tgz" | "zip")) => Some(Unpack { zip: kind == "zip", take: names("take").filter(|take| !take.is_empty())?, leave: names("leave")? }),
            _ => return None,
        };
        Some(Self {
            url: url.into(),
            sha256: sha256.into(),
            bytes: given["bytes"].as_u64().filter(|bytes| (1..=LARGEST).contains(bytes))?,
            arch: if given["arch"].is_null() { None } else { Some(arch(&given["arch"])?) },
            to: Some(to).filter(|to| inside && to != Path::new("ready"))?,
            unpack,
        })
    }
}

impl Pack {
    pub(crate) fn read(given: &Value, settings: &[Field]) -> Result<Self, &'static str> {
        let id = given["id"].as_str().filter(|id| valid_id(id) && *id != DOWNLOADS).ok_or("its id is not valid")?;
        let when = given["when"].as_object().and_then(|when| when.iter().next()).and_then(|(setting, value)| Some((setting, value.as_str()?)));
        let chosen = when.filter(|(setting, value)| {
            settings.iter().any(|field| field.id == **setting && matches!(&field.kind, Kind::Choice(options) if options.iter().any(|(known, _)| known == value)))
        });
        let (setting, value) = chosen.ok_or("its \"when\" names no choice of the server's settings")?;
        let files: Option<Vec<File>> = given["files"].as_array().filter(|files| (1..=20).contains(&files.len())).and_then(|files| files.iter().map(File::read).collect());
        let card = match &given["card"] {
            Value::Null => None,
            card => {
                let number = |name: &str| card[name].as_u64().and_then(|number| u32::try_from(number).ok());
                Some(Card { driver: number("driver").ok_or("its card needs a driver and memory")?, memory: number("memory").ok_or("its card needs a driver and memory")? })
            }
        };
        let archs: Option<Vec<String>> = if given["arch"].is_null() { Some(Vec::new()) } else { given["arch"].as_array().and_then(|all| all.iter().map(arch).collect()) };
        Ok(Self {
            id: id.into(),
            name: line(&given["name"], 40).ok_or("it needs a name of up to 40 letters")?,
            about: line(&given["about"], 300).unwrap_or_default(),
            setting: setting.clone(),
            value: value.into(),
            arch: archs.ok_or("its arch is not known")?,
            card,
            files: files.ok_or("it needs 1 to 20 files, each with an https address, its sha256, bytes and a place")?,
        })
    }

    /// What this kind of computer needs of it; nothing where it doesn't run.
    pub fn files(&self, arch: &str) -> Vec<&File> {
        if !self.arch.is_empty() && !self.arch.iter().any(|known| known == arch) {
            return Vec::new();
        }
        self.files.iter().filter(|file| file.arch.as_deref().is_none_or(|only| only == arch)).collect()
    }

    pub fn bytes(&self, arch: &str) -> u64 {
        self.files(arch).iter().map(|file| file.bytes).sum()
    }

    /// Changes whenever any of its files does, so a newer plugin gets the new ones.
    fn version(&self, arch: &str) -> String {
        self.files(arch).iter().map(|file| &file.sha256[..12]).collect::<Vec<_>>().join("-")
    }

    /// Whether everything is in place below `root`, the folder for this plugin's packs.
    pub fn installed(&self, root: &Path, arch: &str) -> bool {
        let version = self.version(arch);
        !version.is_empty() && std::fs::read_to_string(root.join(&self.id).join("ready")).is_ok_and(|text| text.trim() == version)
    }

    /// Puts the files in place, once all of them are in `downloads`. Nobody sees half of a pack.
    pub fn put(&self, root: &Path, arch: &str) -> Result<()> {
        let files = self.files(arch);
        ensure!(!files.is_empty(), "{} does not run on {arch}", self.name);
        let new = root.join(format!(".new-{}", self.id));
        if new.exists() {
            std::fs::remove_dir_all(&new)?;
        }
        for file in files {
            let from = downloads(root).join(&file.sha256);
            let to = new.join(&file.to);
            let name = file.url.rsplit('/').next().unwrap_or_default();
            match &file.unpack {
                None => {
                    std::fs::create_dir_all(to.parent().unwrap_or(&new))?;
                    std::fs::hard_link(&from, &to).or_else(|_| std::fs::copy(&from, &to).map(drop))?;
                }
                Some(unpack) => {
                    std::fs::create_dir_all(&to)?;
                    unpack.run(&from, &to).with_context(|| format!("cannot unpack {name}"))?;
                }
            }
        }
        std::fs::write(new.join("ready"), self.version(arch))?;
        let dest = root.join(&self.id);
        if dest.exists() {
            std::fs::remove_dir_all(&dest)?;
        }
        std::fs::rename(&new, &dest)?;
        let _ = std::fs::remove_dir_all(downloads(root));
        Ok(())
    }
}

pub fn downloads(root: &Path) -> PathBuf {
    root.join(DOWNLOADS)
}

/// Removes every pack below `root` that isn't chosen any more.
pub fn forget(root: &Path, chosen: &[&Pack]) {
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        // What is being downloaded stays, so that it can carry on.
        if name != DOWNLOADS && !chosen.iter().any(|pack| name == *pack.id) {
            let _ = if entry.path().is_symlink() { std::fs::remove_file(entry.path()) } else { std::fs::remove_dir_all(entry.path()) };
        }
    }
    if chosen.is_empty() {
        let _ = std::fs::remove_dir_all(downloads(root));
    }
}

/// Whether the file is the one that was meant. Reads all of it.
pub fn is_right(file: &Path, sha256: &str) -> bool {
    let hash = || -> std::io::Result<String> {
        let mut hash = Sha256::new();
        std::io::copy(&mut std::fs::File::open(file)?, &mut hash)?;
        Ok(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
    };
    hash().is_ok_and(|hash| hash == sha256)
}

/// `lib*.so*` and the like.
fn fits(pattern: &str, name: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else { return pattern == name };
    let Some(mut left) = name.strip_prefix(start) else { return false };
    let mut parts: Vec<&str> = rest.split('*').collect();
    let end = parts.pop().unwrap_or_default();
    for part in parts {
        let Some((_, after)) = left.split_once(part) else { return false };
        left = after;
    }
    left.ends_with(end)
}

impl Unpack {
    /// The name something gets here, if it is wanted. Folders inside the archive don't matter.
    fn wants(&self, path: &str) -> Option<String> {
        let name = path.rsplit('/').next().filter(|name| !name.is_empty() && *name != "..")?;
        let any = |names: &[String]| names.iter().any(|pattern| fits(pattern, name));
        (any(&self.take) && !any(&self.leave)).then(|| name.to_owned())
    }

    fn run(&self, from: &Path, to: &Path) -> Result<()> {
        let archive = std::fs::File::open(from)?;
        let mut left = LARGEST;
        let mut write = |name: &str, entry: &mut dyn std::io::Read| -> Result<()> {
            let written = std::io::copy(&mut std::io::Read::take(entry, left + 1), &mut std::fs::File::create(to.join(name))?)?;
            left = left.checked_sub(written).context("it is larger than it may be")?;
            Ok(())
        };
        if self.zip {
            let mut archive = zip::ZipArchive::new(archive)?;
            for at in 0..archive.len() {
                let mut entry = archive.by_index(at)?;
                if let Some(name) = entry.is_file().then(|| self.wants(entry.name())).flatten() {
                    write(&name, &mut entry)?;
                }
            }
            return Ok(());
        }
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        for entry in archive.entries()? {
            let mut entry = entry?;
            let path = entry.path()?.to_string_lossy().into_owned();
            let Some(name) = self.wants(&path) else { continue };
            match entry.header().entry_type() {
                tar::EntryType::Regular => write(&name, &mut entry)?,
                // A library under its short name. Only beside itself.
                #[cfg(unix)]
                tar::EntryType::Symlink => {
                    let target = entry.link_name()?.unwrap_or_default().into_owned();
                    if target.components().count() == 1 && matches!(target.components().next(), Some(Component::Normal(_))) {
                        std::os::unix::fs::symlink(target, to.join(name))?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl Card {
    /// The graphics card's name if it can be used, or why not.
    pub fn look(self) -> Result<String, String> {
        let smi = ["/usr/lib/wsl/lib/nvidia-smi", "/usr/bin/nvidia-smi"].into_iter().find(|path| Path::new(path).exists());
        let asked = smi.and_then(|smi| {
            Command::new(smi).args(["--query-gpu=name,driver_version,memory.total", "--format=csv,noheader,nounits"]).stdin(Stdio::null()).output().ok()
        });
        let text = asked.filter(|out| out.status.success()).map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
        self.judge(text.as_deref().unwrap_or_default()).map_err(|error| error.to_string())
    }

    fn judge(self, text: &str) -> Result<String> {
        // Programs use the first card.
        let fields: Vec<_> = text.lines().next().unwrap_or_default().split(", ").map(str::trim).collect();
        let [name, driver, memory] = fields[..] else { bail!("This needs an NVIDIA graphics card, and Mint finds none here.") };
        let major = driver.split('.').next().and_then(|major| major.parse::<u32>().ok());
        ensure!(major.is_some_and(|major| major >= self.driver), "{name}: driver {driver} is too old. Install NVIDIA driver {} or newer (in Windows itself for WSL).", self.driver);
        ensure!(memory.parse::<u32>().is_ok_and(|memory| memory >= self.memory), "{name} has too little memory for this.");
        Ok(format!("{name}, driver {driver}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings() -> Vec<Field> {
        vec![Field::read(&json!({"id": "way", "kind": "choice", "label": "Way", "options": [{"value": "none", "label": "None"}, {"value": "big", "label": "Big"}]}), "default").unwrap()]
    }

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn pack(files: Value) -> Value {
        json!({"id": "big", "name": "Big", "when": {"way": "big"}, "files": files})
    }

    #[test]
    fn only_files_that_are_pinned_and_stay_inside_are_read() {
        let good = json!({"url": "https://example.test/a", "sha256": "a".repeat(64), "bytes": 5, "to": "lib/a"});
        assert!(Pack::read(&pack(json!([good])), &settings()).is_ok());
        for (at, value) in [
            ("url", json!("http://example.test/a")), ("sha256", json!("a")), ("sha256", json!("A".repeat(64))), ("bytes", json!(0)), ("to", json!("../a")), ("to", json!("/etc/a")),
            ("to", json!("")), ("to", json!("ready")), ("unpack", json!("rar")), ("unpack", json!("zip")), ("arch", json!("mips")),
        ] {
            let mut file = good.clone();
            file[at] = value.clone();
            assert!(Pack::read(&pack(json!([file])), &settings()).is_err(), "{at} {value}");
        }
        for (at, value) in [("when", json!({"way": "small"})), ("when", json!({"other": "big"})), ("id", json!("downloads")), ("files", json!([])), ("card", json!({"driver": 580}))] {
            let mut other = pack(json!([good]));
            other[at] = value.clone();
            assert!(Pack::read(&other, &settings()).is_err(), "{at} {value}");
        }
    }

    #[test]
    fn a_pack_is_in_place_only_when_it_is_complete() {
        let root = std::env::temp_dir().join(format!("mint-packs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(downloads(&root)).unwrap();
        let mut tgz = Vec::new();
        {
            let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(&mut tgz, flate2::Compression::fast()));
            for (name, bytes) in [("run-1/lib/librun.so.1", "run"), ("run-1/lib/librun_other.so", "other"), ("run-1/readme", "text")] {
                let mut header = tar::Header::new_gnu();
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                tar.append_data(&mut header, name, bytes.as_bytes()).unwrap();
            }
            for (name, target) in [("run-1/lib/librun.so", "librun.so.1"), ("run-1/lib/librun_out.so", "../../../../etc/passwd")] {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                tar.append_link(&mut header, name, target).unwrap();
            }
            tar.into_inner().unwrap().finish().unwrap();
        }
        let files = json!([
            {"url": "https://example.test/model", "sha256": sha(b"model"), "bytes": 5, "to": "big.onnx"},
            {"url": "https://example.test/run.tgz", "sha256": sha(&tgz), "bytes": tgz.len(), "to": "lib", "unpack": "tgz", "take": ["librun*"], "leave": ["*other*"], "arch": "x86_64"},
        ]);
        let pack = Pack::read(&pack(files), &settings()).unwrap();
        assert_eq!((pack.files("x86_64").len(), pack.files("aarch64").len(), pack.bytes("aarch64")), (2, 1, 5));
        std::fs::write(downloads(&root).join(sha(b"model")), "model").unwrap();
        assert!(pack.put(&root, "x86_64").is_err() && !root.join("big").exists());
        std::fs::write(downloads(&root).join(sha(&tgz)), &tgz).unwrap();
        pack.put(&root, "x86_64").unwrap();
        assert!(pack.installed(&root, "x86_64") && !pack.installed(&root, "aarch64") && !downloads(&root).exists());
        assert_eq!(std::fs::read_to_string(root.join("big/lib/librun.so")).unwrap(), "run", "by its short name");
        let mut names: Vec<_> = std::fs::read_dir(root.join("big/lib")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["librun.so", "librun.so.1"]);
        forget(&root, &[&pack]);
        assert!(pack.installed(&root, "x86_64"));
        forget(&root, &[]);
        assert!(!root.join("big").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_a_card_that_can_run_it_counts() {
        let judge = |text: &str| Card { driver: 580, memory: 5500 }.judge(text).map_err(|error| error.to_string());
        assert_eq!(judge("NVIDIA GeForce RTX 5080, 615.78, 16303\n").unwrap(), "NVIDIA GeForce RTX 5080, driver 615.78");
        assert!(judge("").unwrap_err().contains("needs an NVIDIA"));
        assert!(judge("NVIDIA GeForce RTX 3080, 535.10, 10240").unwrap_err().contains("too old"));
        assert!(judge("NVIDIA GeForce GTX 1050, 581.10, 2048").unwrap_err().contains("too little memory"));
    }

    #[test]
    fn names_are_matched_with_stars() {
        assert!(fits("lib*.so*", "libcublas.so.13") && fits("a", "a") && fits("*x*", "axb") && fits("*", "a"));
        assert!(!fits("lib*.so*", "readme.so") && !fits("lib*.so", "lib.so.1") && !fits("a", "ab"));
    }
}
