//! Plugins that run next to Mint as programs of their own (docs/plugins.md, second part).
//!
//! They are installed from a source (`installs.rs`). The launcher runs them like its other services
//! and tells mintd in `run/plugins.json` where they listen. Releases from before there were sources
//! brought some of their own in `plugins/<id>/`; after a rollback to one, those run again unless the
//! same plugin is installed.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::config;
use crate::deps::Toolset;
use crate::moved;
use crate::paths::{self, Home};
use crate::proc;
use crate::report::Reporter;
use crate::services::{Ctx, Svc, ORDER};

use mint_sources::Asks;
pub use mint_sources::{plain, Manifest, Use, FEATURE, IMPORT, PROTOCOL};

/// What `account expired` ends with when somebody has to sign in again.
const EXPIRED: i32 = 3;
/// Names of logs and pid files that are taken.
const TAKEN: [&str; 4] = ["build", "apps", "cobalt", "launcher-build"];

/// What a plugin may be told of mintd's settings: the ones mintd itself used before the download and
/// music code became a plugin, and how to reach the internet. Passwords and keys are not among them.
const SETTINGS: [&str; 21] = [
    "FFMPEG_PATH",
    "CATALOG_RS_YTMUSIC_SEARCH_ENABLED",
    "MINT_YTDL_MODE",
    "MINT_YTDL_CLIENTS",
    "MINT_YTDLP_TOOLS_DIR",
    "MINT_YTDLP_AUTO_UPDATE",
    "MINT_YTDLP_BIN",
    "MINT_YTDLP_JS_RUNTIME",
    "MINT_YOUTUBE_COOKIES",
    "MINT_ACQUISITION_SOURCE",
    "MINT_ACQUISITION_SCRATCH_DIR",
    "MINT_ACQUISITION_COBALT_ROOT",
    "PATH",
    "TMPDIR",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "RUST_LOG",
];

/// Proxies are also written in small letters.
fn is_setting(key: &str) -> bool {
    SETTINGS.contains(&key.to_ascii_uppercase().as_str())
}

fn read(dir: &Path) -> Result<Manifest> {
    let manifest = read_any(dir)?;
    ensure!(dir.ends_with(&manifest.id), "cannot use the plugin {}/plugin.json: its id must be the name of its folder", dir.display());
    Ok(manifest)
}

/// Reads one from a folder with any name.
pub fn read_any(dir: &Path) -> Result<Manifest> {
    let manifest = Manifest::read(dir)?;
    let id = manifest.id.as_str();
    ensure!(!TAKEN.contains(&id) && Svc::parse(id).is_none(), "cannot use the plugin {}/plugin.json: the id {id} is taken", dir.display());
    Ok(manifest)
}

/// The plugins in a folder `plugins`, by name. No such folder: none.
pub fn all_in(root: &Path) -> Vec<Result<Manifest>> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|dir| dir.join("plugin.json").exists())
        .collect();
    dirs.sort();
    dirs.iter().map(|dir| read(dir)).collect()
}

/// Those the current release brought.
pub fn bundled(home: &Home) -> Vec<Manifest> {
    brought_by(home.current_release())
}

fn brought_by(release: Option<PathBuf>) -> Vec<Manifest> {
    release.map(|release| all_in(&release.join("plugins"))).into_iter().flatten().flatten().collect()
}

/// Those installed from a source, by id. An error is one that this Mint can't run.
pub fn added(home: &Home) -> BTreeMap<String, Result<Manifest>> {
    let read = |id: &str| -> Result<Manifest> {
        // The real path, as a running program is compared with it.
        let dir = std::fs::canonicalize(home.plugins().join(id).join("current")).context("its files are missing")?;
        let manifest = read_any(&dir)?;
        ensure!(manifest.id == id, "it is another plugin");
        Ok(manifest)
    };
    std::fs::read_dir(home.plugins())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().join("current").is_symlink())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|id| plain(id))
        .map(|id| (id.clone(), read(&id)))
        .collect()
}

/// Every plugin this Mint can run, each once: one from a source replaces the release's own.
pub fn installed(home: &Home) -> Vec<Manifest> {
    let mut all: BTreeMap<String, Manifest> = bundled(home).into_iter().map(|plugin| (plugin.id.clone(), plugin)).collect();
    all.extend(added(home).into_iter().filter_map(|(id, plugin)| Some((id, plugin.ok()?))));
    all.into_values().collect()
}

/// Tells about installed plugins that are there but can't run.
pub fn unusable(home: &Home) -> Vec<String> {
    let why = |(id, plugin): (String, Result<Manifest>)| {
        Some(format!("The installed plugin {id} is not used: {}", plugin.err()?.root_cause()))
    };
    added(home).into_iter().filter_map(why).collect()
}

/// An entry of `run/plugins.json`, which mintd reads when it starts.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct Running {
    id: String,
    name: String,
    url: String,
    token: String,
    does: Vec<String>,
    /// What it hears and does, for a plugin that connects Mint with something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link: Option<Asks>,
    /// Where it says more about itself; mintd reads that of a feature again after an update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manifest: Option<PathBuf>,
    /// The source of a feature: one from another maker must not get what this server keeps for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    maker: Option<String>,
    #[serde(flatten)]
    places: Option<Places>,
}

/// The folders of a feature, which mintd sends files from and fills, and the socket where it asks mintd.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct Places {
    data: PathBuf,
    cache: PathBuf,
    packs: PathBuf,
    host: PathBuf,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    first: serde_json::Map<String, serde_json::Value>,
}

impl Places {
    fn of(home: &Home, settings: &config::Settings, id: &str) -> Result<Self> {
        Ok(Self {
            data: home.plugin_data().join(id),
            cache: home.plugin_cache(id),
            packs: moved::packs(home, id),
            host: moved::host(home, id)?,
            first: moved::first(settings, id),
        })
    }
}

impl Running {
    fn port(&self) -> Option<u16> {
        self.url.rsplit_once(':')?.1.parse().ok()
    }
}

fn is_feature(manifest: &Manifest) -> bool {
    manifest.does.iter().any(|does| does == FEATURE)
}

/// Whether mintd has something to do with its folders.
fn has_places(manifest: &Manifest) -> bool {
    manifest.does.iter().any(|does| does == FEATURE || does == IMPORT)
}

/// The `plugin.json` of one that says more there than mintd gets in its list. For an installed one by way of `current`: an update must not change
/// the list, or mintd would start again for it.
fn feature_file(home: &Home, manifest: &Manifest) -> Option<PathBuf> {
    (has_places(manifest) || manifest.link().is_some()).then(|| {
        let dir = home.plugins().join(&manifest.id).join("current");
        let installed = std::fs::canonicalize(&dir).is_ok_and(|real| real == manifest.dir());
        if installed { dir } else { manifest.dir().to_path_buf() }.join("plugin.json")
    })
}

fn running(home: &Home) -> Vec<Running> {
    std::fs::read_to_string(home.local_plugins())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn find(home: &Home, id: &str) -> Option<Running> {
    running(home).into_iter().find(|entry| entry.id == id)
}

/// Services are small values that are copied around; the few plugin names there are live on.
pub fn service(id: &str) -> Svc {
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap();
    let name = names.get(id).copied().unwrap_or_else(|| {
        let name: &'static str = Box::leak(id.to_owned().into_boxed_str());
        names.insert(name);
        name
    });
    Svc::Plugin(name)
}

/// The plugins of the current release, and any an earlier one left running.
pub fn services(home: &Home) -> Vec<Svc> {
    let ids: BTreeSet<String> = installed(home)
        .into_iter()
        .map(|manifest| manifest.id)
        .chain(running(home).into_iter().map(|entry| entry.id))
        .collect();
    ids.iter().map(|id| service(id)).collect()
}

/// A free port below those the system gives to outgoing connections (32768 and up), so that it is
/// still free when the plugin starts again.
pub fn free_port(taken: &[u16]) -> Result<u16> {
    for _ in 0..200 {
        let random = config::random_bytes(2)?;
        let port = 20_000 + u16::from_be_bytes([random[0], random[1]]) % 12_000;
        if !taken.contains(&port) && !proc::port_open(port) {
            return Ok(port);
        }
    }
    bail!("no free port was found for a plugin")
}

impl Ctx {
    /// Plugins of the current release that mintd has a use for.
    pub fn wanted_plugins(&self) -> Vec<Svc> {
        self.wanted().iter().map(|manifest| service(&manifest.id)).collect()
    }

    fn wanted(&self) -> Vec<Manifest> {
        let (Some(release), found) = (self.release(), installed(&self.home)) else {
            return Vec::new();
        };
        if found.is_empty() {
            return found;
        }
        // mint.env has the last word, for mintd as for its plugins.
        let env = self.mintd_env(&release).unwrap_or_default();
        let value = |key: &str| env.iter().find(|(name, _)| name == key).map_or("", |(_, value)| value);
        let used = |what: &Use| match what {
            // As mintd reads it.
            Use::Plugins => value("MINT_PLUGINS") != "false",
            Use::Imports => {
                self.settings.features.imports
                    || value("MINTD_ROLES").split(',').any(|role| role.trim() == "acquisition")
            }
            Use::MusicSearch => value("CATALOG_RS_YTMUSIC_SEARCH_ENABLED").eq_ignore_ascii_case("true"),
        };
        found.into_iter().filter(|manifest| manifest.runs_for.iter().any(used)).collect()
    }

    /// Decides where each plugin listens and writes it down for mintd. Both read that once, so it
    /// stays while one of them runs, unless another program took the port of a plugin that died.
    pub fn place_plugins(&self, reporter: &Reporter) -> Result<()> {
        let before = running(&self.home);
        let wanted = self.wanted();
        for gone in before.iter().filter(|entry| !wanted.iter().any(|manifest| manifest.id == entry.id)) {
            self.stop(service(&gone.id), reporter)?;
        }
        let mintd = self.pid(Svc::Mintd).is_some();
        let mut taken = self.settings.ports.all();
        taken.push(self.settings.server.port);
        let mut entries = Vec::new();
        for manifest in wanted {
            let keep = before
                .iter()
                .filter(|entry| entry.id == manifest.id)
                .find(|entry| {
                    let Some(port) = entry.port() else { return false };
                    self.pid(service(&manifest.id)).is_some() || (mintd && !proc::port_open(port))
                });
            let (url, token) = match keep {
                Some(entry) => (entry.url.clone(), entry.token.clone()),
                None => {
                    let port = free_port(&taken)?;
                    taken.push(port);
                    (format!("http://127.0.0.1:{port}"), config::random_hex(32)?)
                }
            };
            let file = feature_file(&self.home, &manifest);
            let maker = file.as_ref().and_then(|_| std::fs::read_to_string(self.home.plugin_maker(&manifest.id)).ok());
            let places = if has_places(&manifest) { Some(Places::of(&self.home, &self.settings, &manifest.id)?) } else { None };
            let link = manifest.link().cloned();
            entries.push(Running { manifest: file, maker, places, link, id: manifest.id, name: manifest.name, url, token, does: manifest.does });
        }
        paths::write_private(&self.home.local_plugins(), &serde_json::to_vec(&entries)?, 0o600)?;
        Ok(())
    }

    /// What a service read when it started: a plugin its settings, mintd the list of plugins.
    fn reads(&self, svc: Svc) -> String {
        if svc == Svc::Mintd {
            return std::fs::read_to_string(self.home.local_plugins()).unwrap_or_default();
        }
        let mut settings = self.plugin_settings().unwrap_or_default();
        settings.sort();
        settings.iter().map(|(key, value)| format!("{key}={value}\n")).collect()
    }

    /// The program file of a plugin. The kernel knows a script only by what runs it.
    fn program(&self, id: &str) -> String {
        installed(&self.home).iter().find(|manifest| manifest.id == id).map_or_else(String::new, |manifest| manifest.path().display().to_string())
    }

    fn start_note(&self, svc: Svc, pid: u32) -> String {
        match svc {
            Svc::Plugin(id) => format!("{pid}\n{}\n{}", self.program(id), self.reads(svc)),
            _ => format!("{pid}\n{}", self.reads(svc)),
        }
    }

    /// Keeps that for the process `pid`, to see later whether it has changed since.
    pub fn note_start(&self, svc: Svc, pid: u32) -> Result<()> {
        Ok(paths::write_private(&self.home.started(svc.name()), self.start_note(svc, pid).as_bytes(), 0o600)?)
    }

    fn reads_the_same(&self, svc: Svc, pid: u32) -> bool {
        std::fs::read_to_string(self.home.started(svc.name())).is_ok_and(|noted| noted == self.start_note(svc, pid))
    }

    /// Whether mintd runs without knowing where its plugins are now. One that an older launcher
    /// started knows of none.
    pub fn mintd_is_outdated(&self) -> bool {
        let Some(pid) = self.pid(Svc::Mintd).filter(|pid| !self.reads_the_same(Svc::Mintd, *pid)) else {
            return false;
        };
        let noted = std::fs::read_to_string(self.home.started(Svc::Mintd.name()))
            .is_ok_and(|noted| noted.starts_with(&format!("{pid}\n")));
        noted || !self.wanted().is_empty()
    }

    /// Runs what is installed now in place of what was: starts the plugin or ends it, and tells mintd.
    pub fn refresh_plugin(&self, id: &str, reporter: &Reporter) -> Result<()> {
        let svc = service(id);
        if self.is_enabled(svc) {
            return self.bring_up(&[svc], reporter);
        }
        self.stop(svc, reporter)?;
        self.place_plugins(reporter)?;
        if self.mintd_is_outdated() {
            self.start(Svc::Mintd, reporter)?;
        }
        Ok(())
    }

    /// Whether the running one belongs to another release, its port and token are lost, or it has
    /// other settings than the mintd that is about to start.
    pub fn plugin_is_outdated(&self, id: &str, pid: u32) -> bool {
        if self.pid(Svc::Mintd).is_none() && !self.reads_the_same(service(id), pid) {
            return true;
        }
        let same = std::fs::read_to_string(self.home.started(id))
            .is_ok_and(|noted| noted.starts_with(&format!("{pid}\n{}\n", self.program(id))));
        find(&self.home, id).is_none() || !same
    }

    pub fn plugin_port(&self, id: &str) -> Option<u16> {
        find(&self.home, id)?.port()
    }

    pub fn plugin_ready(&self, id: &str) -> bool {
        let Some((entry, port)) = find(&self.home, id).and_then(|entry| entry.port().map(|port| (entry, port))) else {
            return false;
        };
        let headers = format!("Authorization: Bearer {}\r\nx-mint-plugin-protocol: {PROTOCOL}\r\n", entry.token);
        proc::http_status_with(([127, 0, 0, 1], port).into(), "/v2/about", "127.0.0.1", &headers) == Some(200)
    }

    fn plugin_settings(&self) -> Result<Vec<(String, String)>> {
        let release = self.release().context("no release installed")?;
        let env = self.mintd_env(&release)?;
        let sells = self.settings.billing.enabled || env.iter().any(|(key, value)| key == "MINT_BILLING" && value == "true");
        let mut settings: Vec<_> = env.into_iter().filter(|(key, _)| is_setting(key)).collect();
        if sells {
            settings.push(("MINT_COMMERCIAL".into(), "true".into()));
        }
        Ok(settings)
    }

    pub fn plugin_command(&self, id: &str) -> Result<Command> {
        let manifest = installed(&self.home)
            .into_iter()
            .find(|manifest| manifest.id == id)
            .with_context(|| format!("there is no plugin {id}"))?;
        let entry = find(&self.home, id).context("it has no port yet")?;
        let port = entry.port().context("it has no port yet")?;
        let mut cmd = self.base_command(&manifest.path());
        cmd.current_dir(self.home.run())
            .arg("serve")
            .envs(self.plugin_settings()?)
            .env("MINT_PLUGIN_PORT", port.to_string())
            .env("MINT_PLUGIN_TOKEN", &entry.token);
        let (catalog, feature) = (manifest.does.iter().any(|does| does == "catalog"), is_feature(&manifest));
        if catalog && (!feature || manifest.account.is_some()) {
            // Where its account is.
            cmd.env("MINT_HOME", &self.home.root);
        }
        if catalog || manifest.keeps_data() {
            // Where it may keep what it can fetch again.
            cmd.env("MINT_PLUGIN_CACHE", self.home.plugin_cache(id));
        }
        if manifest.keeps_data() {
            let data = self.home.plugin_data().join(id);
            std::fs::create_dir_all(&data).and_then(|()| paths::set_mode(&data, 0o700)).with_context(|| format!("cannot use {}", data.display()))?;
            cmd.env("MINT_PLUGIN_DATA", data);
            crate::services::in_local_time(&mut cmd);
        }
        if feature {
            cmd.env("MINT_PLUGIN_PACKS", moved::packs(&self.home, id)).env("MINT_PLUGIN_HOST", moved::host(&self.home, id)?);
        }
        Ok(cmd)
    }

    /// Starts everything for a release that has to prove itself: unlike later on, a plugin that
    /// doesn't work fails it.
    /// Installed plugins in `down` were out of order before and don't count.
    pub fn start_release(&self, down: &str, reporter: &Reporter) -> Result<()> {
        let here = installed(&self.home);
        for gone in brought_by(self.home.previous_release()).iter().filter(|old| !here.iter().any(|plugin| plugin.id == old.id)) {
            reporter.line(format!("The plugin {} doesn't come with Mint any more. To keep it, add its maker's source (mint source add), then: mint plugins install {}", gone.name, gone.id));
        }
        // Whoever uses what is a plugin now keeps it, or this update doesn't happen.
        moved::bring(self, reporter)?;
        let started = self.start_all(reporter).and_then(|()| self.plugins_work(down));
        if started.is_err() {
            // The launcher that asked may be an older one, which would leave them running.
            let _ = self.stop_many(&services(&self.home), reporter);
        }
        started
    }

    fn plugins_work(&self, down: &str) -> Result<()> {
        let before = tolerated(down);
        for svc in self.wanted_plugins() {
            if before.contains(svc.name()) {
                continue;
            }
            ensure!(self.ready(svc), "{} is not healthy{}", svc.name(), self.log_excerpt(svc));
        }
        Ok(())
    }
}

/// Installed plugins that were out of order before an update of Mint, for the launcher that starts
/// the new release: a plugin Mint doesn't come with must not keep it from being updated for ever.
pub const DOWN: &str = "MINT_PLUGINS_DOWN";

pub fn tolerated(names: &str) -> BTreeSet<String> {
    names.split(',').filter(|name| !name.is_empty()).map(str::to_owned).collect()
}

/// Every service this installation knows, plugins included, in the order they start.
pub fn with_plugins(home: &Home, base: &[Svc]) -> Vec<Svc> {
    let mut all = base.to_vec();
    all.extend(services(home));
    crate::services::ordered(&all, false)
}

pub fn parse(home: &Home, name: &str) -> Result<Svc> {
    let all = with_plugins(home, &ORDER);
    all.iter().copied().find(|svc| svc.name() == name).with_context(|| {
        let names: Vec<_> = all.iter().map(|svc| svc.name()).collect();
        format!("unknown service {name:?} ({})", names.join(", "))
    })
}

// ----- accounts ---------------------------------------------------------------------

/// The plugins with an account.
pub fn with_accounts(home: &Home) -> Vec<Manifest> {
    installed(home).into_iter().filter(|manifest| manifest.account.is_some()).collect()
}

pub fn signed_in(home: &Home, manifest: &Manifest) -> bool {
    manifest.account.as_ref().is_some_and(|account| home.root.join(&account.file).is_file())
}

/// Runs the plugin's own sign-in program on this terminal. True when it went well; if not, it has
/// already said why.
pub fn account(home: &Home, id: &str, args: &[&OsStr]) -> Result<bool> {
    let manifest = installed(home)
        .into_iter()
        .find(|manifest| manifest.id == id && manifest.account.is_some())
        .with_context(|| format!("there is no such plugin with an account here ({id}); `mint plugins status` lists those there are"))?;
    let mut cmd = account_command(home, &manifest)?;
    let tools = Toolset::resolve(home, &config::Settings::load_or_default(home)?);
    match tools.node() {
        Some(node) => cmd.env("MINT_YTDLP_JS_RUNTIME", format!("node:{}", node.display())),
        None => cmd.env_remove("MINT_YTDLP_JS_RUNTIME"),
    };
    let status = cmd.args(args).status().context("cannot run the plugin")?;
    Ok(status.success())
}

/// What each plugin last said about its account, when, and how old the account's file was.
pub type Asked = BTreeMap<String, (bool, u64, Option<SystemTime>)>;

/// Plugins whose account has to be signed in again. The supervisor wants to know all the time, so
/// a plugin is only asked after its account's file changed, or once an hour.
pub fn expired(home: &Home, asked: &mut Asked) -> Vec<String> {
    let now = crate::builder::now();
    let mut expired = Vec::new();
    for manifest in installed(home) {
        let Some(account) = manifest.account.as_ref().filter(|_| signed_in(home, &manifest)) else {
            continue;
        };
        let changed = std::fs::metadata(home.root.join(&account.file)).and_then(|file| file.modified()).ok();
        let answer = match asked.get(&manifest.id) {
            Some((answer, at, file)) if *file == changed && now.abs_diff(*at) < 3600 => *answer,
            _ => {
                let answer = says_expired(home, &manifest).unwrap_or(false);
                asked.insert(manifest.id.clone(), (answer, now, changed));
                answer
            }
        };
        if answer {
            expired.push(manifest.id);
        }
    }
    expired
}

/// Doesn't wait long, as nothing is restarted meanwhile.
fn says_expired(home: &Home, manifest: &Manifest) -> Result<bool> {
    let quiet = Stdio::null;
    let mut child = account_command(home, manifest)?
        .arg("expired")
        .stdin(quiet())
        .stdout(quiet())
        .stderr(quiet())
        .spawn()?;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code() == Some(EXPIRED));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill()?;
    child.wait()?;
    bail!("the plugin {} did not answer", manifest.id)
}

fn account_command(home: &Home, manifest: &Manifest) -> Result<Command> {
    let mut cmd = Command::new(manifest.path());
    cmd.arg("account").env("MINT_HOME", &home.root).env("MINT_PLUGIN_CACHE", home.plugin_cache(&manifest.id));
    Ok(cmd)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::config::{Secrets, Settings};
    use crate::services::{State, APP};
    use crate::update::{RealOps, UpdateOps};

    /// Mint's home with a release that brings the plugin `demo`. Stops it and goes away at the end.
    pub struct Mint(pub Ctx);

    impl Mint {
        pub fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("mint-plugins-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let home = Home { root };
            home.ensure_layout().unwrap();
            let tools = Toolset {
                ffmpeg: Some("/usr/bin/ffmpeg".into()),
                ffprobe: Some("/usr/bin/ffprobe".into()),
                ..Toolset::default()
            };
            let secrets = Secrets::parse("MINT_SIGNING_SECRET=s\nENCRYPTION_KEY=k\n").unwrap();
            let mint = Self(Ctx { home, settings: Settings::default(), secrets, tools });
            mint.release("one", true);
            mint
        }

        pub fn release(&self, name: &str, plugin: bool) {
            let dir = self.0.home.releases().join(name).join("plugins");
            std::fs::create_dir_all(&dir).unwrap();
            if plugin {
                write(&dir, "demo", r#""imports", "music_search""#);
                std::fs::create_dir_all(dir.join("demo/bin")).unwrap();
                // Not copied here: a program another test starts right now would hold the new file open.
                proc::capture(Command::new("cp").arg(fake()).arg(dir.join("demo/bin/mint-plugin-demo"))).unwrap();
            }
            paths::switch_symlink(&self.0.home.current(), &Path::new("releases").join(name)).unwrap();
        }

        /// Until `forget_mintd`, another process passes for mintd. It knows of no plugins yet.
        fn pretend_mintd(&self) -> u32 {
            let home = &self.0.home;
            proc::spawn_service(Command::new("sleep").arg("60"), &home.log("mintd"), &home.pid_file("mintd")).unwrap()
        }

        fn forget_mintd(&self) {
            self.0.stop(Svc::Mintd, &Reporter::Quiet).unwrap();
        }
    }

    impl Drop for Mint {
        fn drop(&mut self) {
            let _ = self.0.stop_many(&with_plugins(&self.0.home, &[Svc::Mintd]), &Reporter::Quiet);
            let _ = std::fs::remove_dir_all(&self.0.home.root);
        }
    }

    /// A small program that answers like a plugin, or like mintd. Cargo builds it along with the
    /// tests; how far up depends on its version.
    pub fn fake() -> PathBuf {
        let test = std::env::current_exe().unwrap();
        let fake = test.ancestors().map(|dir| dir.join("examples/fake-plugin")).find(|file| file.is_file());
        fake.expect("run `cargo test` without --lib once")
    }

    /// A folder `id` with a valid manifest below `dir`.
    pub fn write(dir: &Path, id: &str, runs_for: &str) {
        std::fs::create_dir_all(dir.join(id)).unwrap();
        let json = format!(
            r#"{{"id":"{id}","name":"Demo","version":"1","protocol":2,"does":["music"],"runs_for":[{runs_for}],
                "build":{{"manifest":"Cargo.toml","binary":"mint-plugin-{id}"}},
                "account":{{"label":"Demo account","file":"config/{id}-account"}}}}"#
        );
        std::fs::write(dir.join(id).join("plugin.json"), json).unwrap();
    }

    const DEMO: Svc = Svc::Plugin("demo");

    #[test]
    fn manifests_are_found_in_order_and_checked() {
        let dir = std::env::temp_dir().join(format!("mint-plugin-manifests-{}", std::process::id()));
        assert!(all_in(&dir).is_empty(), "no folder, no plugins");
        write(&dir, "two", r#""imports""#);
        write(&dir, "one", "");
        std::fs::create_dir_all(dir.join("notes")).unwrap();
        let names: Vec<_> = all_in(&dir).into_iter().map(|plugin| plugin.unwrap().id).collect();
        assert_eq!(names, ["one", "two"]);

        let broken = |change: (&str, &str)| {
            write(&dir, "one", "");
            let file = dir.join("one/plugin.json");
            let text = std::fs::read_to_string(&file).unwrap();
            assert!(text.contains(change.0), "{}", change.0);
            std::fs::write(&file, text.replace(change.0, change.1)).unwrap();
            let error = format!("{:#}", all_in(&dir).remove(0).unwrap_err());
            assert!(error.contains("one/plugin.json"), "{error}");
        };
        broken((r#""id":"one""#, r#""id":"other""#));
        broken((r#""protocol":2"#, r#""protocol":3"#));
        broken((r#""runs_for":[]"#, r#""runs_for":["something"]"#));
        broken(("mint-plugin-one", "../mintd"));
        broken(("\"Cargo.toml\"", "\"../../Cargo.toml\""));
        broken(("config/one-account", "/etc/passwd"));
        broken(("{", ""));
        for taken in ["mintd", "build"] {
            write(&dir, taken, "");
            assert!(all_in(&dir).iter().any(|plugin| plugin.as_ref().is_err_and(|e| format!("{e:#}").contains("is taken"))));
            std::fs::remove_dir_all(dir.join(taken)).unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_plugin_starts_before_mintd_and_only_while_it_is_needed() {
        let mut mint = Mint::new("order");
        assert_eq!(
            mint.0.enabled_services(),
            [Svc::Postgres, Svc::Redis, Svc::Media, DEMO, Svc::Mintd, Svc::Caddy]
        );
        let stop = crate::services::ordered(&with_plugins(&mint.0.home, &APP), true);
        assert_eq!(stop, [Svc::Caddy, Svc::Mintd, DEMO, Svc::Media]);
        assert_eq!(parse(&mint.0.home, "demo").unwrap(), DEMO);
        assert!(parse(&mint.0.home, "other").unwrap_err().to_string().contains("media, demo, mintd"));

        mint.0.settings.features.imports = false;
        assert!(mint.0.is_enabled(DEMO), "for the music search");
        mint.0.secrets.values.insert("CATALOG_RS_YTMUSIC_SEARCH_ENABLED".into(), "false".into());
        assert!(!mint.0.is_enabled(DEMO));
        assert_eq!(mint.0.status(DEMO).state, State::Off);
        assert!(mint.0.start(DEMO, &Reporter::Quiet).unwrap_err().to_string().contains("isn't needed"));
        mint.0.settings.features.imports = true;
        assert!(mint.0.is_enabled(DEMO));
        mint.release("two", false);
        assert!(!mint.0.enabled_services().contains(&DEMO));
    }

    #[test]
    fn a_plugin_keeps_its_port_and_token_while_mintd_runs() {
        use std::os::unix::fs::PermissionsExt;
        let mint = Mint::new("restart");
        let (ctx, quiet) = (&mint.0, Reporter::Quiet);
        ctx.start(DEMO, &quiet).unwrap();
        let file = ctx.home.local_plugins();
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        let entry = || find(&ctx.home, "demo").unwrap();
        let first = entry();
        assert_eq!((first.token.len(), &first.does[..]), (64, &["music".to_string()][..]));
        assert!(first.port().unwrap() < 32_768);
        assert_eq!(ctx.status(DEMO).endpoint, first.url.trim_start_matches("http://"));
        assert!(ctx.ready(DEMO));

        // It died on its own; mintd read the file before.
        mint.pretend_mintd();
        let pid = ctx.pid(DEMO).unwrap();
        assert!(proc::terminate(pid, std::time::Duration::from_secs(5)));
        assert_eq!(ctx.status(DEMO).state, State::Down, "what the supervisor restarts");
        ctx.start(DEMO, &quiet).unwrap();
        assert_ne!(ctx.pid(DEMO), Some(pid));
        assert_eq!(entry(), first);

        // Only mintd starts again: the plugin runs on.
        mint.forget_mintd();
        ctx.place_plugins(&quiet).unwrap();
        assert_eq!(entry(), first);
        ctx.stop(DEMO, &quiet).unwrap();
        ctx.place_plugins(&quiet).unwrap();
        assert_ne!(entry().token, first.token, "both start again");
    }

    #[test]
    fn a_plugin_gets_new_settings_together_with_mintd() {
        let mut mint = Mint::new("settings");
        let quiet = Reporter::Quiet;
        mint.0.settings.features.imports = false;
        mint.0.start(DEMO, &quiet).unwrap();
        mint.pretend_mintd();
        let old = mint.0.pid(DEMO).unwrap();
        mint.0.settings.features.imports = true;
        mint.0.start(DEMO, &quiet).unwrap();
        assert_eq!(mint.0.pid(DEMO), Some(old), "mintd has the old settings too");

        // `mint restart mintd`. There is no program for mintd here, so that part fails.
        mint.forget_mintd();
        assert!(mint.0.bring_up(&[Svc::Mintd], &quiet).is_err());
        let new = mint.0.pid(DEMO).unwrap();
        assert_ne!(new, old);
        assert!(mint.0.bring_up(&[Svc::Mintd], &quiet).is_err());
        assert_eq!(mint.0.pid(DEMO), Some(new), "nothing changed");

        mint.0.settings.features.imports = false;
        mint.0.secrets.values.insert("CATALOG_RS_YTMUSIC_SEARCH_ENABLED".into(), "false".into());
        assert!(mint.0.bring_up(&[Svc::Mintd], &quiet).is_err());
        assert_eq!(mint.0.status(DEMO).state, State::Off, "nobody needs it any more");

        // Whether somebody pays for the music decides what may be in it.
        mint.0.settings.features.imports = true;
        assert!(mint.0.bring_up(&[Svc::Mintd], &quiet).is_err());
        let free = mint.0.pid(DEMO).unwrap();
        let sells = |ctx: &Ctx| ctx.plugin_command("demo").unwrap().get_envs().any(|(key, value)| key == "MINT_COMMERCIAL" && value == Some("true".as_ref()));
        assert!(!sells(&mint.0));
        mint.0.settings.billing.enabled = true;
        assert!(sells(&mint.0));
        assert!(mint.0.bring_up(&[Svc::Mintd], &quiet).is_err());
        assert_ne!(mint.0.pid(DEMO), Some(free), "it starts again to hear of it");
    }

    #[test]
    fn only_a_catalog_learns_where_mint_lives() {
        let mint = Mint::new("catalog");
        let ctx = &mint.0;
        ctx.place_plugins(&Reporter::Quiet).unwrap();
        let told = || {
            let cmd = ctx.plugin_command("demo").unwrap();
            ["MINT_HOME", "MINT_PLUGIN_CACHE"].map(|name| cmd.get_envs().find(|(key, _)| *key == name).and_then(|(_, value)| value.map(PathBuf::from)))
        };
        assert_eq!(told(), [None, None]);
        let manifest = ctx.home.current_release().unwrap().join("plugins/demo/plugin.json");
        let text = std::fs::read_to_string(&manifest).unwrap().replace(r#"["music"]"#, r#"["catalog"]"#);
        std::fs::write(manifest, text).unwrap();
        assert_eq!(told(), [Some(ctx.home.root.clone()), Some(ctx.home.join("cache/plugins/demo"))]);
    }

    #[test]
    fn a_feature_gets_a_folder_for_its_data_and_mintd_its_manifest() {
        use std::os::unix::fs::PermissionsExt;
        let mint = Mint::new("feature");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let manifest = home.current_release().unwrap().join("plugins/demo/plugin.json");
        let plain = std::fs::read_to_string(&manifest).unwrap();
        let becomes = |does: &str, account: bool| {
            let mut json: serde_json::Value = serde_json::from_str(&plain).unwrap();
            json["does"] = serde_json::from_str(does).unwrap();
            if !account {
                json.as_object_mut().unwrap().remove("account");
            }
            std::fs::write(&manifest, json.to_string()).unwrap();
            ctx.place_plugins(&Reporter::Quiet).unwrap();
            let cmd = ctx.plugin_command("demo").unwrap();
            ["MINT_HOME", "MINT_PLUGIN_CACHE", "MINT_PLUGIN_DATA"].map(|name| cmd.get_envs().any(|(key, value)| key == name && value.is_some()))
        };
        assert_eq!(becomes(r#"["catalog"]"#, false), [true, true, false]);
        assert!(find(home, "demo").unwrap().manifest.is_none() && !home.plugin_data().join("demo").exists());
        assert_eq!(becomes(r#"["feature"]"#, true), [false, true, true]);
        assert_eq!(becomes(r#"["catalog","feature"]"#, false), [false, true, true], "it has nothing to look for there");
        assert_eq!(becomes(r#"["catalog","feature"]"#, true), [true, true, true], "its account is there");
        let zone = |cmd: Command| cmd.get_envs().find(|(key, _)| *key == "TZ").and_then(|(_, value)| value.map(|value| value.to_owned()));
        assert_eq!(zone(ctx.plugin_command("demo").unwrap()), std::env::var_os("TZ"), "its clock is the one on the wall");
        assert_eq!(std::fs::metadata(home.plugin_data().join("demo")).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(find(home, "demo").unwrap().manifest, Some(manifest));
    }

    #[test]
    fn a_mintd_that_does_not_know_its_plugins_starts_again() {
        let mint = Mint::new("unknown");
        let (ctx, quiet) = (&mint.0, Reporter::Quiet);
        // As after the update from a launcher that knew no plugins.
        mint.release("old", false);
        let old = mint.pretend_mintd();
        assert!(!ctx.mintd_is_outdated(), "there is nothing to know");
        mint.release("one", true);
        assert!(ctx.bring_up(&[Svc::Mintd], &quiet).is_err());
        assert!(!proc::process_alive(old) && ctx.ready(DEMO));

        let knows = mint.pretend_mintd();
        ctx.note_start(Svc::Mintd, knows).unwrap();
        ctx.stop(DEMO, &quiet).unwrap();
        ctx.bring_up(&[DEMO], &quiet).unwrap();
        assert!(!ctx.mintd_is_outdated() && proc::process_alive(knows));

        // The plugin died and something else listens there now: it moves, and mintd hears of it.
        let before = find(&ctx.home, "demo").unwrap();
        ctx.stop(DEMO, &quiet).unwrap();
        let _thief = std::net::TcpListener::bind(("127.0.0.1", before.port().unwrap())).unwrap();
        assert!(ctx.bring_up(&[DEMO], &quiet).is_err());
        assert!(!proc::process_alive(knows) && ctx.ready(DEMO));
        let after = find(&ctx.home, "demo").unwrap();
        assert!(after.url != before.url && after.token != before.token);
    }

    #[test]
    fn another_release_replaces_or_ends_the_running_plugin() {
        let mint = Mint::new("release");
        let (ctx, quiet) = (&mint.0, Reporter::Quiet);
        ctx.start(DEMO, &quiet).unwrap();
        let old = ctx.pid(DEMO).unwrap();
        mint.release("two", true);
        ctx.start(DEMO, &quiet).unwrap();
        let new = ctx.pid(DEMO).unwrap();
        assert!(new != old && !proc::process_alive(old));
        assert!(proc::proc_info(new).exe.unwrap().to_string_lossy().contains("releases/two/"));

        mint.release("old", false);
        assert!(services(&ctx.home).contains(&DEMO), "still known, so that it can be stopped");
        ctx.place_plugins(&quiet).unwrap();
        assert!(ctx.pid(DEMO).is_none() && !proc::process_alive(new));
        assert_eq!(std::fs::read_to_string(ctx.home.local_plugins()).unwrap(), "[]");
        assert!(services(&ctx.home).is_empty());
        ctx.plugins_work("").unwrap();
    }

    #[test]
    fn a_broken_plugin_fails_an_update() {
        let mut mint = Mint::new("broken");
        mint.0.secrets.values.insert("MINT_YTDL_MODE".into(), "broken".into());
        let error = format!("{:#}", mint.0.start(DEMO, &Reporter::Quiet).unwrap_err());
        assert!(error.contains("exited during startup") && error.contains("invalid MINT_YTDL_MODE"), "{error}");
        assert!(find(&mint.0.home, "demo").is_some(), "mintd knows where it will be once it works");
        assert!(format!("{:#}", mint.0.plugins_work("").unwrap_err()).contains("demo is not healthy"));
        mint.0.plugins_work("demo").unwrap(); // It was installed and out of order before.

        let manifest = mint.0.home.current_release().unwrap().join("plugins/demo/plugin.json");
        std::fs::write(manifest, "{").unwrap();
        // Mint runs without one it can't read.
        assert!(!mint.0.enabled_services().contains(&DEMO));

        // Nothing is asked of plugins while Mint is meant to be stopped.
        RealOps::new(&mint.0, &Reporter::Quiet).healthy().unwrap();
    }

    #[test]
    fn the_account_is_the_plugins_own() {
        let mint = Mint::new("account");
        let home = &mint.0.home;
        let plugin = with_accounts(home).remove(0);
        let export = home.join("exported.txt");
        std::fs::write(&export, "old").unwrap();
        let asked = &mut Asked::new();
        assert!(!signed_in(home, &plugin) && expired(home, asked).is_empty());
        assert!(account(home, "demo", &["login".as_ref(), "--cookies".as_ref(), export.as_ref()]).unwrap());
        assert!(signed_in(home, &plugin));
        assert_eq!(expired(home, asked), ["demo"]);
        // The Health page learns the plugin's name with it.
        let mut health = crate::health::Health::default();
        health.look(home, &crate::config::Settings::default());
        assert_eq!(health.sign_ins, ["demo"]);
        assert_eq!(health.accounts, [crate::health::Account { id: "demo".into(), name: "Demo".into() }]);
        let file = home.join("config/demo-account");
        std::fs::write(&file, "new").unwrap();
        // The clock of files is too coarse to tell the two apart this quickly.
        std::fs::File::open(&file).unwrap().set_modified(SystemTime::now() + Duration::from_secs(1)).unwrap();
        assert!(expired(home, asked).is_empty());
        // Asked again an hour later, not each time.
        asked.get_mut("demo").unwrap().0 = true;
        assert_eq!(expired(home, asked), ["demo"]);
        asked.get_mut("demo").unwrap().1 -= 3600;
        assert!(expired(home, asked).is_empty());
        std::fs::write(&file, "hangs").unwrap();
        let started = Instant::now();
        assert!(expired(home, asked).is_empty());
        assert!(started.elapsed() < Duration::from_secs(20));
        std::fs::write(&file, "new").unwrap();
        assert!(account(home, "demo", &["status".as_ref()]).unwrap());
        assert!(account(home, "demo", &["logout".as_ref()]).unwrap());
        assert!(!signed_in(home, &plugin));
        assert!(!account(home, "demo", &["dance".as_ref()]).unwrap());

        assert!(account(home, "other", &[]).unwrap_err().to_string().contains("no such plugin"));
        mint.release("two", false);
        assert!(with_accounts(home).is_empty());
        assert!(account(home, "demo", &["status".as_ref()]).is_err());
    }
}
