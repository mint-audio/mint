//! `mint source build`: for those who make plugins. Fills a folder that any web server can hand out.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

use crate::builder::now;
use crate::config;
use crate::installs::PROGRAM_LIMIT;
use crate::paths;
use crate::plugins::{self, Manifest};
use crate::proc;
use crate::report::Reporter;
use crate::sources::{self, fingerprint, List, Package, Plugin, Version, LIST, SIGNATURE};

/// Versions of each plugin that stay in the folder.
const KEEP: usize = 3;
/// What a package can be for: servers run Linux, volunteers' computers any of them.
const PLATFORMS: [&str; 5] = ["linux-x86_64", "linux-aarch64", "windows-x86_64", "macos-x86_64", "macos-aarch64"];

pub struct Job<'a> {
    pub folder: &'a Path,
    pub plugins: &'a [PathBuf],
    /// What the source is called; as before, or else like the folder.
    pub name: Option<String>,
    pub description: Option<String>,
    pub cargo: Option<PathBuf>,
    /// Holds the key that signs it.
    pub key: PathBuf,
}

pub fn key_file() -> PathBuf {
    std::env::var_os("MINT_PLUGIN_KEY")
        .filter(|path| !path.is_empty())
        .map_or_else(|| paths::home_dir().join(".config/mint/plugin-source.key"), PathBuf::from)
}

fn public(key: &SigningKey) -> String {
    STANDARD.encode(key.verifying_key().as_bytes())
}

/// The key that signs the folder. Made once, for a folder that isn't signed yet.
fn signing_key(file: &Path, signed: Option<&List>, reporter: &Reporter) -> Result<SigningKey> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Some(list) = signed {
                bail!(
                    "this folder was signed with the key {}, which is not in {}. Put your copy of it back there, or begin with another folder",
                    fingerprint(&list.key),
                    file.display()
                );
            }
            let text = STANDARD.encode(config::random_bytes(32)?);
            std::fs::create_dir_all(file.parent().context("bad key path")?)?;
            paths::write_private(file, format!("{text}\n").as_bytes(), 0o600).with_context(|| format!("cannot write {}", file.display()))?;
            reporter.line(format!(
                "Made the key that signs your plugins: {}\nKeep a copy in a safe place. Without it, nobody who added your source gets another update.",
                file.display()
            ));
            text
        }
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", file.display())),
    };
    let bytes: Option<[u8; 32]> = STANDARD.decode(text.trim()).ok().and_then(|bytes| bytes.try_into().ok());
    let key = SigningKey::from_bytes(&bytes.with_context(|| format!("{} holds no key", file.display()))?);
    if let Some(list) = signed.filter(|list| list.key != public(&key)) {
        bail!(
            "this folder was signed with another key ({}, yours is {}). Servers that know it would refuse the list. Use that key, or begin with another folder",
            fingerprint(&list.key),
            fingerprint(&public(&key))
        );
    }
    Ok(key)
}

/// The list the folder has now. One that was changed after signing must not be signed as it is.
fn existing(folder: &Path) -> Result<Option<List>> {
    let file = folder.join(LIST);
    if !file.exists() {
        return Ok(None);
    }
    let signature = std::fs::read(folder.join(SIGNATURE)).unwrap_or_default();
    sources::open(&std::fs::read(&file)?, &signature, None)
        .map(Some)
        .with_context(|| format!("{} was not written by the last build; put the right one back, or delete it to begin a new list", file.display()))
}

/// Its programs, by the kind of computer they are for: ready ones in `bin/<platform>/`, and the one for
/// this computer built if its source is there, or else the one in `bin/`.
fn programs(dir: &Path, manifest: &Manifest, cargo: Option<&Path>, reporter: &Reporter) -> Result<BTreeMap<String, PathBuf>> {
    let mut all = BTreeMap::new();
    let has_source = manifest.build.as_ref().is_some_and(|build| dir.join(&build.manifest).is_file());
    for entry in std::fs::read_dir(dir.join("bin")).into_iter().flatten().flatten().filter(|entry| entry.path().is_dir()) {
        let platform = entry.file_name().to_string_lossy().into_owned();
        ensure!(PLATFORMS.contains(&platform.as_str()), "{} is for no kind of computer Mint runs on ({})", entry.path().display(), PLATFORMS.join(", "));
        let program = entry.path().join(file_name(&platform, manifest.program()));
        // One left over from the last version would go out under the new number.
        let made = |file: &Path| file.metadata().and_then(|data| data.modified());
        if let (true, Ok(program_at), Ok(version_at)) = (has_source, made(&program), made(&dir.join("plugin.json"))) {
            ensure!(program_at >= version_at, "{} is older than plugin.json. Build it again, or delete it", program.display());
        }
        all.insert(platform, program);
    }
    let own = sources::platform();
    if !all.contains_key(&own) {
        if has_source || all.is_empty() || dir.join("bin").join(manifest.program()).exists() {
            all.insert(own, program(dir, manifest, cargo, reporter)?);
        }
    }
    Ok(all)
}

/// What a program is called in `bin/`.
fn file_name(platform: &str, program: &str) -> String {
    if platform.starts_with("windows-") { format!("{program}.exe") } else { program.to_owned() }
}

/// What kind of computer a program says it is for, by how it begins. Scripts don't, nor do programs
/// for several kinds of Mac.
fn made_for(start: &[u8]) -> Option<&'static str> {
    let at = |from: usize, count: usize| start.get(from..from.checked_add(count)?);
    if at(0, 4)? == b"\x7fELF" {
        return match at(18, 2)? {
            [62, 0] => Some("linux-x86_64"),
            [183, 0] => Some("linux-aarch64"),
            _ => Some("another kind"),
        };
    }
    if at(0, 4)? == [0xcf, 0xfa, 0xed, 0xfe] {
        return match at(4, 4)? {
            [7, 0, 0, 1] => Some("macos-x86_64"),
            [12, 0, 0, 1] => Some("macos-aarch64"),
            _ => Some("another kind"),
        };
    }
    if at(0, 2)? == b"MZ" {
        let header = u32::from_le_bytes(at(0x3c, 4)?.try_into().ok()?) as usize;
        return match (at(header, 4)?, at(header.checked_add(4)?, 2)?) {
            (b"PE\0\0", [0x64, 0x86]) => Some("windows-x86_64"),
            _ => Some("another kind"),
        };
    }
    None
}

/// The program for this computer, built if its source is there.
fn program(dir: &Path, manifest: &Manifest, cargo: Option<&Path>, reporter: &Reporter) -> Result<PathBuf> {
    let cargo_toml = manifest.build.as_ref().map(|build| dir.join(&build.manifest)).filter(|file| file.is_file());
    let Some(cargo_toml) = cargo_toml else {
        return Ok(dir.join("bin").join(manifest.program()));
    };
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let target = match set("MINT_CARGO_TARGET_DIR").or_else(|| set("CARGO_TARGET_DIR")) {
        Some(dir) => std::path::absolute(dir)?,
        None => dir.join("target"),
    };
    reporter.step(format!("Compiling {} (cargo build --release)", manifest.name));
    let mut cmd = Command::new(cargo.context("cargo not found; it comes with Rust (https://rustup.rs)")?);
    cmd.current_dir(dir)
        .env("CARGO_TARGET_DIR", &target)
        .env_remove("CARGO_BUILD_TARGET")
        .args(["build", "--release", "--locked", "--manifest-path"])
        .arg(&cargo_toml)
        .args(["--bin", manifest.program()]);
    proc::run_logged(&mut cmd, reporter, None)?;
    Ok(target.join("release").join(manifest.program()))
}

/// The same files always give the same package.
pub fn pack(to: &Path, manifest: &[u8], name: &str, mut program: impl Read, pages: &[(String, PathBuf)]) -> Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(to)?);
    let options = SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
    zip.start_file("plugin.json", options.unix_permissions(0o644))?;
    zip.write_all(manifest)?;
    zip.start_file(format!("bin/{name}"), options.unix_permissions(0o755))?;
    std::io::copy(&mut program, &mut zip)?;
    for (page, file) in pages {
        zip.start_file(page, options.unix_permissions(0o644))?;
        std::io::copy(&mut std::fs::File::open(file)?, &mut zip)?;
    }
    zip.finish()?.sync_all()?;
    Ok(())
}

/// Puts one plugin into the folder and returns its entry without earlier versions.
fn add(folder: &Path, dir: &Path, before: Option<&Plugin>, cargo: Option<&Path>, reporter: &Reporter) -> Result<Plugin> {
    let dir = std::fs::canonicalize(dir).with_context(|| format!("{} is not there", dir.display()))?;
    let manifest = plugins::read_any(&dir)?;
    let (id, version) = (manifest.id.clone(), manifest.version.clone());
    let wrong = |what: &str| format!("{}/plugin.json {what}", dir.display());
    ensure!(sources::version_numbers(&version).is_some(), wrong("needs a \"version\" of numbers and dots, such as 1.2.0"));
    for (field, text, longest) in [("name", &manifest.name, 80), ("maker", &manifest.maker, 80), ("description", &manifest.description, 500)] {
        ensure!(!text.trim().is_empty() && sources::shows_well(text, longest), wrong(&format!("needs a {field:?} of up to {longest} letters: people see it before they install the plugin")));
    }
    let feature = manifest.feature_strictly().with_context(|| wrong("can't be used"))?;
    let pages = mint_sources::web::files(&dir)?;
    ensure!(pages.is_empty() || feature.is_some(), "{} has a web folder, but only a feature has pages", dir.display());
    if let Some(feature) = &feature {
        mint_sources::web::complete(feature, |name| pages.iter().any(|(page, _)| page == name)).with_context(|| wrong("can't be used"))?;
    }
    let asks = feature.map(|feature| feature.asks()).unwrap_or_default();
    std::fs::create_dir_all(folder.join(&id))?;
    let json = std::fs::read(dir.join("plugin.json"))?;
    let mut packages = BTreeMap::new();
    for (platform, program) in programs(&dir, &manifest, cargo, reporter)? {
        let mut source = std::fs::File::open(&program).with_context(|| format!("the program {} is not there", program.display()))?;
        ensure!(source.metadata()?.len() <= PROGRAM_LIMIT, "{} is too large (up to {} MB)", program.display(), PROGRAM_LIMIT >> 20);
        let mut start = Vec::new();
        Read::by_ref(&mut source).take(4096).read_to_end(&mut start)?;
        let made = made_for(&start);
        if let Some(other) = made.filter(|other| *other != platform) {
            bail!("{} was made for {other}, not for {platform}", program.display());
        }
        ensure!(made.is_some() || !platform.starts_with("windows-"), "{} is not a program that Windows can run", program.display());
        let file = format!("{id}/{id}-{version}-{platform}.mintplugin");
        let new = folder.join(format!("{file}.new"));
        pack(&new, &json, &file_name(&platform, manifest.program()), start.as_slice().chain(source), &pages)?;
        let bytes = std::fs::read(&new)?;
        let package = Package { file: file.clone(), bytes: bytes.len() as u64, sha256: format!("{:x}", Sha256::digest(&bytes)) };
        let known = before
            .and_then(|plugin| plugin.versions.iter().find(|known| known.version == version))
            .and_then(|version| version.packages.get(&platform));
        if known.is_some_and(|known| *known != package) && folder.join(&file).exists() {
            std::fs::remove_file(&new)?;
            bail!(
                "version {version} of {id} is in the folder already, and this one is different. Servers that have it would never notice: \
                 raise \"version\" in plugin.json. If nobody has it yet, delete {} and build again",
                folder.join(&file).display()
            );
        }
        std::fs::rename(&new, folder.join(&file))?;
        reporter.line(format!("{} {version} for {platform}: {} KB", manifest.name, package.bytes.div_ceil(1024)));
        packages.insert(platform, package);
    }
    let icon = match &manifest.icon {
        Some(icon) => {
            let ending = icon.extension().and_then(|ending| ending.to_str()).filter(|ending| ["png", "jpg", "svg", "webp"].contains(ending));
            let name = format!("{id}/icon.{}", ending.with_context(|| wrong("has an icon that is no png, jpg, svg or webp"))?);
            std::fs::copy(dir.join(icon), folder.join(&name)).with_context(|| wrong("names an icon that can't be copied"))?;
            Some(name)
        }
        None => None,
    };
    Ok(Plugin {
        id,
        name: manifest.name,
        description: manifest.description,
        maker: manifest.maker,
        icon,
        does: manifest.does,
        runs_for: serde_json::from_value(serde_json::to_value(&manifest.runs_for)?)?,
        protocol: manifest.protocol,
        versions: vec![Version { version, packages, asks }],
    })
}

/// Adds the versions from before, newest first. Returns the files of those that are too many.
fn merge(new: &mut Plugin, before: Plugin) -> Vec<String> {
    if before.protocol == new.protocol {
        for old in before.versions {
            match new.versions.iter_mut().find(|version| version.version == old.version) {
                // Built on another kind of computer.
                Some(same) => {
                    for (platform, package) in old.packages {
                        same.packages.entry(platform).or_insert(package);
                    }
                }
                None => new.versions.push(old),
            }
        }
    }
    new.versions.sort_by_key(|version| std::cmp::Reverse(sources::version_numbers(&version.version)));
    let extra = new.versions.drain(KEEP.min(new.versions.len())..);
    extra.flat_map(|old| old.packages.into_values().map(|package| package.file)).collect()
}

pub fn build(job: &Job, reporter: &Reporter) -> Result<List> {
    std::fs::create_dir_all(job.folder).with_context(|| format!("cannot create {}", job.folder.display()))?;
    let folder = std::fs::canonicalize(job.folder)?;
    let before = existing(&folder)?;
    let key = signing_key(&job.key, before.as_ref(), reporter)?;
    let usual = || folder.file_name().map_or_else(|| "Plugins".into(), |name| name.to_string_lossy().into_owned());
    let mut list = before.unwrap_or_else(|| List {
        format: sources::FORMAT,
        name: usual(),
        description: String::new(),
        key: public(&key),
        serial: 0,
        plugins: Vec::new(),
    });
    list.name = job.name.clone().unwrap_or(list.name);
    list.description = job.description.clone().unwrap_or(list.description);
    let mut extra = Vec::new();
    for dir in job.plugins {
        let id = plugins::read_any(dir)?.id;
        let at = list.plugins.iter().position(|plugin| plugin.id == id);
        let mut new = add(&folder, dir, at.map(|at| &list.plugins[at]), job.cargo.as_deref(), reporter)?;
        match at {
            Some(at) => {
                extra.extend(merge(&mut new, list.plugins[at].clone()));
                list.plugins[at] = new;
            }
            None => list.plugins.push(new),
        }
    }
    // The time, so that it also grows when somebody begins again with an empty folder.
    list.serial = now().max(list.serial + 1);
    let bytes = serde_json::to_vec_pretty(&list)?;
    let signature = format!("{}\n", STANDARD.encode(key.sign(&bytes).to_bytes()));
    sources::open(&bytes, signature.as_bytes(), Some(&public(&key))).context("the list would not be valid")?;
    paths::write_private(&folder.join(LIST), &bytes, 0o644)?;
    paths::write_private(&folder.join(SIGNATURE), signature.as_bytes(), 0o644)?;
    for file in extra {
        let _ = std::fs::remove_file(folder.join(file));
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_tells_what_it_was_made_for() {
        let elf = |machine: u8| [&b"\x7fELF"[..], &[0; 14], &[machine, 0]].concat();
        let mac = |processor: u8| [&[0xcf, 0xfa, 0xed, 0xfe][..], &[processor, 0, 0, 1]].concat();
        let windows = |machine: [u8; 2]| [&b"MZ"[..], &[0; 0x3a], &[0x40, 0, 0, 0], b"PE\0\0", &machine].concat();
        for (program, platform) in [
            (elf(62), Some("linux-x86_64")),
            (elf(183), Some("linux-aarch64")),
            (elf(3), Some("another kind")),
            (mac(7), Some("macos-x86_64")),
            (mac(12), Some("macos-aarch64")),
            (windows([0x64, 0x86]), Some("windows-x86_64")),
            (windows([0x4c, 1]), Some("another kind")),
            (b"#!/bin/sh\n".to_vec(), None),
            (b"MZ".to_vec(), None),
            ([&b"MZ"[..], &[0; 0x3a], &[0xff; 4]].concat(), None),
            (Vec::new(), None),
        ] {
            assert_eq!(made_for(&program), platform, "{program:?}");
        }
        assert_eq!((file_name("windows-x86_64", "demo"), file_name("macos-x86_64", "demo")), ("demo.exe".into(), "demo".into()));
    }

    #[test]
    fn ready_programs_for_volunteers_are_taken_as_they_are() {
        let root = std::env::temp_dir().join(format!("mint-source-build-{}", std::process::id()));
        let (dir, folder) = (root.join("demo"), root.join("out"));
        let windows = dir.join("bin/windows-x86_64");
        std::fs::create_dir_all(&windows).unwrap();
        let json = r#"{"id":"demo","name":"Demo","version":"1.0","maker":"Ada","description":"Shows how it works.",
            "protocol":2,"does":["catalog"],"runs_for":["plugins"],"program":"demo"}"#;
        std::fs::write(dir.join("plugin.json"), json).unwrap();
        let build = || build(&Job { folder: &folder, plugins: std::slice::from_ref(&dir), name: Some("Ada".into()), description: None, cargo: None, key: root.join("key") }, &Reporter::Quiet);
        std::fs::write(windows.join("demo.exe"), "#!/bin/sh\n").unwrap();
        assert!(format!("{:#}", build().unwrap_err()).contains("not a program that Windows can run"));
        std::fs::write(windows.join("demo.exe"), [&b"MZ"[..], &[0; 0x3a], &[0x40, 0, 0, 0], b"PE\0\0\x64\x86"].concat()).unwrap();
        let list = build().unwrap();
        let package = &list.plugins[0].versions[0].packages["windows-x86_64"];
        let zip = zip::ZipArchive::new(std::fs::File::open(folder.join(&package.file)).unwrap()).unwrap();
        assert_eq!(zip.file_names().collect::<Vec<_>>(), ["plugin.json", "bin/demo.exe"]);

        // With its source there, one from before plugin.json was changed is left over.
        std::fs::write(dir.join("plugin.json"), json.replace(r#""program":"demo""#, r#""build":{"manifest":"Cargo.toml","binary":"demo"}"#).replace("1.0", "1.1")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().append(true).open(windows.join("demo.exe")).unwrap().set_modified(old).unwrap();
        assert!(format!("{:#}", build().unwrap_err()).contains("older than plugin.json"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
