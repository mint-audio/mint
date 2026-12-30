//! The plugins a volunteer installed on this computer, and the commands that change them. Where they
//! come from is checked like on a server: `services/source-rs`.
//!
//! A plugin lives in `plugins/<id>/<version>/`; `plugins.json` says which version counts. A worker that
//! runs meanwhile looks at these files and starts or ends what has changed (`host.rs`).

use std::collections::BTreeMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use mint_sources::{Added, Address, Answer, Manifest, Offer, Record, Source, Store};
use reqwest::redirect::Policy;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::{host, limits};

/// What people type before `source` and `plugins`.
const COMMAND: &str = "mint-worker";

/// Where everything is kept.
#[derive(Clone)]
pub struct Dirs {
    pub config: PathBuf,
    pub data: PathBuf,
}

impl Dirs {
    pub fn of_this_user() -> Result<Self> {
        // Plugins get these, and may run in another folder.
        let full = |path: PathBuf| std::path::absolute(&path).with_context(|| format!("cannot use {}", path.display()));
        Ok(Self { config: full(crate::config::config_dir())?, data: full(crate::config::data_dir())? })
    }
    pub fn limits(&self) -> PathBuf {
        self.config.join("limits.json")
    }
    pub fn used(&self) -> PathBuf {
        self.data.join("used.json")
    }
    fn settings(&self) -> PathBuf {
        self.config.join("plugin-settings.json")
    }
    fn records(&self) -> PathBuf {
        self.config.join("plugins.json")
    }
    fn programs(&self) -> PathBuf {
        self.data.join("plugins")
    }
    /// The plugin's own folder, with its sign-in. It leaves this computer only as part of a backup.
    pub fn home(&self, id: &str) -> PathBuf {
        self.data.join("plugin-data").join(id)
    }
    pub fn cache(&self, id: &str) -> PathBuf {
        self.data.join("plugin-cache").join(id)
    }
    pub fn log(&self, id: &str) -> PathBuf {
        self.data.join("logs").join(format!("{id}.log"))
    }
    /// What the running worker says about its plugins.
    pub fn states(&self) -> PathBuf {
        self.data.join("plugin-states.json")
    }
    /// What the server would like to have.
    pub fn suggested(&self) -> PathBuf {
        self.data.join("suggested-plugins.json")
    }

    pub fn store(&self) -> Store {
        Store { file: self.config.join("plugin-sources.json"), lists: self.data.join("plugin-sources"), built_in: None, command: COMMAND }
    }

    /// Two commands at the same time would undo each other's changes.
    fn lock(&self) -> Result<std::fs::File> {
        std::fs::create_dir_all(&self.config)?;
        std::fs::create_dir_all(&self.data)?;
        let file = std::fs::File::create(self.data.join("plugins.lock"))?;
        ensure!(file.try_lock().is_ok(), "another mint-worker command is changing the plugins right now; try again when it is done");
        Ok(file)
    }
}

fn read<T: DeserializeOwned + Default>(file: &Path) -> T {
    std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn write(file: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    mint_sources::write_private(file, &serde_json::to_vec_pretty(value)?, 0o600).with_context(|| format!("cannot write {}", file.display()))
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Settings {
    /// Whether a plugin may help the server, where the volunteer has said so.
    help: BTreeMap<String, bool>,
    /// Newer versions are installed without asking.
    auto_update: bool,
}

/// A plugin on this computer.
#[derive(Clone)]
pub struct Installed {
    pub record: Record,
    pub manifest: Manifest,
    /// The volunteer lets it help the server. One with an account only after they said so.
    pub allowed: bool,
    /// None without an account, or while one that it can do without isn’t used.
    pub signed_in: Option<bool>,
}

/// A plugin that is a whole feature of Mint, or hears what happens in it, keeps what members do, and that belongs on
/// their server.
fn for_servers(does: &[String]) -> bool {
    does.iter().any(|does| does == mint_sources::FEATURE || does == mint_sources::link::DOES)
}
const FOR_SERVERS: &str = "works inside a Mint server and keeps its data there, so it doesn't run on other computers";

/// Every installed plugin, or why it can't be used.
pub fn installed(dirs: &Dirs) -> Result<Vec<(Record, Result<Installed>)>> {
    let settings: Settings = read(&dirs.settings());
    let one = |record: &Record| -> Result<Installed> {
        ensure!(mint_sources::plain(&record.id) && mint_sources::version_numbers(&record.version).is_some(), "its entry makes no sense");
        let manifest = Manifest::read(&dirs.programs().join(&record.id).join(&record.version))?;
        ensure!(manifest.id == record.id, "it is another plugin");
        ensure!(!for_servers(&manifest.does), "it {FOR_SERVERS}");
        let signed_in = manifest.account.as_ref().map(|account| (account, dirs.home(&record.id).join(&account.file).is_file()))
            .filter(|(account, there)| *there || !account.optional).map(|(_, there)| there);
        let allowed = settings.help.get(&record.id).copied().unwrap_or(manifest.account.is_none());
        Ok(Installed { record: record.clone(), manifest, allowed, signed_in })
    };
    Ok(mint_sources::read_records(&dirs.records())?.into_iter().map(|record| (record.clone(), one(&record))).collect())
}

fn find(dirs: &Dirs, id: &str) -> Result<Installed> {
    let found = installed(dirs)?.into_iter().find(|(record, _)| record.id == id);
    found.with_context(|| format!("no plugin {id:?} is installed; `{COMMAND} plugins` lists them"))?.1
}

/// Downloads with the rules the launcher has for curl.
pub struct Web;

impl mint_sources::Fetch for Web {
    fn get(&self, url: &str, limit: u64, seconds: u32, to: &mut dyn Write) -> Result<()> {
        let client = reqwest::blocking::Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(seconds.into()));
        let client = match url.starts_with("https://") {
            true => client.https_only(true).redirect(Policy::limited(5)),
            false => client.no_proxy().redirect(Policy::none()),
        };
        // An error of the client would quote the address, and that can hold a password.
        let answer = client.build().ok().context("no connection can be made")?.get(url).send();
        let answer = answer.map_err(|error| {
            anyhow::anyhow!(if error.is_timeout() {
                "the server there took too long"
            } else if error.is_redirect() {
                "it leads to an address that isn't https, or from one to the next without end"
            } else if error.is_connect() {
                "no server answers there, or no safe connection could be made"
            } else {
                "it can't be reached"
            })
        })?;
        match answer.status().as_u16() {
            200 => {}
            code @ (401 | 403) => bail!("the server there refused ({code}); the address may need another name and password"),
            404 => bail!("the server there has no such file (404)"),
            code => bail!("the server there answered with {code}"),
        }
        mint_sources::copy_up_to(Plain(answer), limit, to)
    }
}

/// Its errors leave the address out too.
struct Plain(reqwest::blocking::Response);

impl std::io::Read for Plain {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(into).map_err(|_| std::io::Error::other("the connection was lost on the way"))
    }
}

// ----- installing ---------------------------------------------------------------------------

/// Asks all sources, and remembers what they say.
fn ask(dirs: &Dirs) -> Result<Vec<Answer>> {
    let answers = mint_sources::ask(dirs.store().load()?, &Web);
    if let Ok(_lock) = dirs.lock() {
        dirs.store().note(&answers)?;
    }
    Ok(answers)
}

/// Fetches a version, sees whether its program starts, and puts it in place. If not, nothing changes.
fn install(dirs: &Dirs, offer: &Offer) -> Result<()> {
    let _lock = dirs.lock()?;
    let id = &offer.plugin.id;
    ensure!(!for_servers(&offer.plugin.does), "{} {FOR_SERVERS}", offer.plugin.name);
    let mut records = mint_sources::read_records(&dirs.records())?;
    let before = records.iter().find(|record| record.id == *id);
    if before.is_some_and(|record| record.version == offer.version) && find(dirs, id).is_ok() {
        bail!("version {} of {id} is installed already; to get it anew, remove it first: {COMMAND} plugins remove {id}", offer.version);
    }
    let staging = dirs.programs().join(format!(".new-{id}"));
    let _ = std::fs::remove_dir_all(&staging);
    let files = staging.join("files");
    std::fs::create_dir_all(&files)?;
    let done = (|| -> Result<()> {
        println!("Fetching {} {}…", offer.plugin.name, offer.version);
        let manifest = offer.fetch(&Web, &staging.join("package"), &files)?;
        ensure!(!for_servers(&manifest.does), "{} {FOR_SERVERS}", manifest.name);
        host::try_out(dirs, &manifest).with_context(|| format!("{} {} doesn't work here, so nothing was changed", manifest.name, offer.version))?;
        let place = dirs.programs().join(id);
        std::fs::create_dir_all(&place)?;
        let to = place.join(&offer.version);
        if to.exists() {
            std::fs::remove_dir_all(&to)?;
        }
        std::fs::rename(&files, &to).with_context(|| format!("cannot write {}", to.display()))?;
        records.retain(|record| record.id != *id);
        records.push(Record {
            id: id.clone(),
            name: offer.plugin.name.clone(),
            version: offer.version.clone(),
            source: offer.source.key.clone(),
            source_name: offer.source.name.clone(),
            failed: None,
        });
        mint_sources::write_records(&dirs.records(), records)?;
        // Windows keeps one that still runs; the next update takes it away.
        for old in std::fs::read_dir(&place)?.flatten().filter(|old| old.file_name() != *offer.version) {
            let _ = std::fs::remove_dir_all(old.path());
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&staging);
    done
}

/// Newer versions of what is installed, each from its own source, and what there is to say about the rest.
fn newer(dirs: &Dirs, answers: &[Answer], only: Option<&str>) -> Result<(Vec<Offer>, Vec<String>)> {
    let records = mint_sources::read_records(&dirs.records())?;
    if let Some(id) = only {
        ensure!(records.iter().any(|record| record.id == id), "no plugin {id:?} is installed; `{COMMAND} plugins` lists them");
    }
    let (mut offers, mut lines) = (Vec::new(), Vec::new());
    for record in records.iter().filter(|record| only.is_none_or(|id| id == record.id)) {
        let name = &record.name;
        let Some(answer) = answers.iter().find(|answer| answer.source.key == record.source) else {
            lines.push(format!("{name}: its source ({}) is not there any more, so there are no updates.", record.source_name));
            continue;
        };
        match answer.list.as_ref().map(|list| Offer::new(&answer.source, list, &record.id, None)) {
            Ok(Ok(Some(offer))) if mint_sources::newer(&offer.version, &record.version) => offers.push(offer),
            Ok(Err(error)) => lines.push(format!("{error:#}")),
            Err(error) => lines.push(format!("{name}: {error:#}")),
            _ => lines.push(format!("{name} {} is the newest.", record.version)),
        }
    }
    Ok((offers, lines))
}

/// Once a day while the worker runs: installs newer versions if the volunteer wants that, or says that
/// there are some.
pub fn look_for_updates(dirs: &Dirs) -> Result<()> {
    if mint_sources::read_records(&dirs.records())?.is_empty() {
        return Ok(());
    }
    let auto = read::<Settings>(&dirs.settings()).auto_update;
    for offer in newer(dirs, &ask(dirs)?, None)?.0 {
        let (name, version) = (&offer.plugin.name, &offer.version);
        if !auto {
            println!("{name} {version} is there: {COMMAND} plugins update");
        } else if let Err(error) = install(dirs, &offer) {
            println!("{name}: {error:#}");
        } else {
            println!("{name} was updated to {version}.");
        }
    }
    Ok(())
}

fn remove(dirs: &Dirs, id: &str) -> Result<()> {
    let _lock = dirs.lock()?;
    let mut records = mint_sources::read_records(&dirs.records())?;
    let gone = records.iter().position(|record| record.id == id).with_context(|| format!("no plugin {id:?} is installed; `{COMMAND} plugins` lists them"))?;
    let gone = records.remove(gone);
    ensure!(mint_sources::plain(id), "its entry makes no sense");
    let signed_in = find(dirs, id).is_ok_and(|plugin| plugin.signed_in == Some(true));
    mint_sources::write_records(&dirs.records(), records)?;
    let mut settings: Settings = read(&dirs.settings());
    settings.help.remove(id);
    write(&dirs.settings(), &settings)?;
    // It can hold names of what is in somebody's account.
    let _ = std::fs::remove_dir_all(dirs.cache(id));
    // A worker that runs needs a moment to end it, and until then Windows keeps the file.
    let programs = dirs.programs().join(id);
    for _ in 0..50 {
        if !programs.exists() || std::fs::remove_dir_all(&programs).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    println!("Removed {}.", gone.name);
    if programs.exists() {
        println!("It is out of use, but {} can't be deleted; do that when the worker is stopped.", programs.display());
    }
    if signed_in {
        println!("Its sign-in is kept in {}; delete the folder if you don't need it any more.", dirs.home(id).display());
    }
    Ok(())
}

// ----- commands -------------------------------------------------------------------------------

fn agreed(question: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    ensure!(std::io::stdin().is_terminal(), "nobody can answer here; add --yes if you agree");
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(["y", "yes"].contains(&line.trim().to_lowercase().as_str()))
}

/// Takes `--name value` or `--name=value` out of the arguments.
fn option(args: &mut Vec<String>, name: &str) -> Result<Option<String>> {
    if let Some(at) = args.iter().position(|arg| arg == name) {
        ensure!(at + 1 < args.len(), "{name} needs a value");
        args.remove(at);
        return Ok(Some(args.remove(at)));
    }
    let at = args.iter().position(|arg| arg.strip_prefix(name).is_some_and(|rest| rest.starts_with('=')));
    Ok(at.map(|at| args.remove(at)[name.len() + 1..].to_owned()))
}

fn flag(args: &mut Vec<String>, name: &str) -> bool {
    let before = args.len();
    args.retain(|arg| arg != name);
    args.len() < before
}

fn add_source(dirs: &Dirs, address: Option<&str>, yes: bool) -> Result<()> {
    let typed;
    let address = match address {
        Some(address) => address,
        None => {
            // A password in it stays out of the shell's history this way.
            ensure!(std::io::stdin().is_terminal(), "say which address: {COMMAND} source add ADDRESS");
            print!("Address of the source: ");
            std::io::stdout().flush()?;
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line)?;
            typed = line;
            &typed
        }
    };
    let look = dirs.store().look(address, &Web)?;
    look.lines().iter().for_each(|line| println!("{line}"));
    println!("Compare the key with what the maker told you. Plugins from here are programs that run with your rights on this computer.");
    if !agreed(look.question(), yes)? {
        println!("Nothing was changed.");
        return Ok(());
    }
    let name = look.list.name.clone();
    let _lock = dirs.lock()?;
    match dirs.store().add(look)? {
        Added::New => println!("Added {name}. Next: {COMMAND} plugins install ID"),
        Added::Moved => println!("Changed the address of {name}."),
        Added::Known => println!("{name} was there already."),
    }
    Ok(())
}

/// `mint-worker source …`
pub fn source_command(mut args: Vec<String>) -> Result<()> {
    let dirs = Dirs::of_this_user()?;
    let yes = flag(&mut args, "--yes");
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] | ["list"] => {
            let sources = dirs.store().load()?;
            if sources.is_empty() {
                println!("There is no source yet. Whoever makes a plugin tells you its address: {COMMAND} source add ADDRESS");
            }
            for (index, source) in sources.iter().enumerate() {
                println!("{}  {}  {}\n   key {}", index + 1, source.name, source.shown(), mint_sources::fingerprint(&source.key));
                if let Some(failing) = &source.failing {
                    println!("   doesn't work: {}", failing.why);
                }
            }
        }
        ["add"] => add_source(&dirs, None, yes)?,
        ["add", address] => add_source(&dirs, Some(address), yes)?,
        ["remove", which] => {
            let _lock = dirs.lock()?;
            println!("Removed {}. Plugins from it stay, without updates.", dirs.store().remove(which)?.name);
        }
        _ => bail!("usage: {COMMAND} source [list | add ADDRESS | remove NAME]"),
    }
    Ok(())
}

const USAGE: &str = "usage: mint-worker plugins [list | add ADDRESS | install ID [--from SOURCE] [--version X] | update [ID] [--auto on|off] | remove ID
                            | allow ID | forbid ID | login ID | logout ID | status ID]";

/// `mint-worker plugins …`. What the sign-in of a plugin ends with is also how this ends.
pub fn command(mut args: Vec<String>) -> Result<i32> {
    let dirs = Dirs::of_this_user()?;
    if let Some(what @ ("login" | "logout" | "status")) = args.first().map(String::as_str) {
        ensure!(args.len() >= 2, "{USAGE}");
        return account(&dirs, what, &args[1], &args[2..]);
    }
    let yes = flag(&mut args, "--yes");
    let (from, version, auto) = (option(&mut args, "--from")?, option(&mut args, "--version")?, option(&mut args, "--auto")?);
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] | ["list"] => list(&dirs)?,
        // What people try first.
        ["add"] => add_source(&dirs, None, yes)?,
        ["add", address] => {
            if let Err(error) = Address::parse(address) {
                bail!("{error}. `plugins add` takes the address of a source; `plugins install ID` installs a plugin from one");
            }
            add_source(&dirs, Some(address), yes)?;
        }
        ["install", id] => {
            let offer = mint_sources::find(&ask(&dirs)?, id, from.as_deref(), version.as_deref(), COMMAND)?;
            ensure!(!for_servers(&offer.plugin.does), "{} {FOR_SERVERS}", offer.plugin.name);
            offer.about().iter().for_each(|line| println!("{line}"));
            println!("This is a program. It runs on this computer with your rights, so it can read and change everything you can. Only install it if you trust its maker.");
            if !agreed("Install it?", yes)? {
                println!("Nothing was changed.");
                return Ok(0);
            }
            install(&dirs, &offer)?;
            let plugin = find(&dirs, id)?;
            println!("Installed {} {}.", plugin.record.name, plugin.record.version);
            if plugin.allowed {
                println!("It may help your Mint server now. To stop that: {COMMAND} plugins forbid {id}");
            } else if plugin.signed_in.is_none() {
                println!("It can use an account, so it helps your Mint server only once you say so: {COMMAND} plugins allow {id}");
            } else {
                println!("It works with an account, so it helps your Mint server only once you say so:\n  {COMMAND} plugins login {id}\n  {COMMAND} plugins allow {id}");
            }
        }
        ["update"] if auto.is_some() => {
            let on = match auto.as_deref() {
                Some("on") => true,
                Some("off") => false,
                _ => bail!("--auto is on or off"),
            };
            let _lock = dirs.lock()?;
            write(&dirs.settings(), &Settings { auto_update: on, ..read(&dirs.settings()) })?;
            println!("{}", if on { "The worker installs newer versions by itself, once a day." } else { "The worker only says when there is something newer." });
        }
        ["update", ref id @ ..] if id.len() <= 1 => {
            let (offers, lines) = newer(&dirs, &ask(&dirs)?, id.first().copied())?;
            lines.iter().for_each(|line| println!("{line}"));
            for offer in offers {
                install(&dirs, &offer)?;
                println!("{} was updated to {}.", offer.plugin.name, offer.version);
            }
        }
        ["remove", id] => remove(&dirs, id)?,
        [what @ ("allow" | "forbid"), id] => {
            let plugin = find(&dirs, id)?;
            let (allow, name) = (what == "allow", &plugin.record.name);
            if allow && plugin.signed_in.is_some() {
                println!("{name} works with your own account. What is in it can then be found by the members of your Mint server, and songs from it are kept there.");
                if !agreed("Allow that?", yes)? {
                    println!("Nothing was changed.");
                    return Ok(0);
                }
            }
            let _lock = dirs.lock()?;
            let mut settings: Settings = read(&dirs.settings());
            settings.help.insert(id.to_owned(), allow);
            write(&dirs.settings(), &settings)?;
            println!("{name} {} your Mint server.", if allow { "may help" } else { "no longer helps" });
            if allow && plugin.signed_in == Some(false) {
                println!("It still needs you to sign in: {COMMAND} plugins login {id}");
            }
        }
        _ => bail!("{USAGE}"),
    }
    Ok(0)
}

/// Runs the plugin's own sign-in on this terminal. What it learns stays on this computer.
fn account(dirs: &Dirs, what: &str, id: &str, args: &[String]) -> Result<i32> {
    let plugin = find(dirs, id)?;
    ensure!(plugin.manifest.account.is_some(), "{} has no account to sign in to", plugin.record.name);
    let mut cmd = Command::new(plugin.manifest.path());
    host::surroundings(&mut cmd, dirs, &plugin.manifest)?;
    let status = cmd.args(["account", what]).args(args).status().context("cannot run the plugin")?;
    if status.success() && what == "login" && !plugin.allowed {
        println!("Next, if it may help your Mint server: {COMMAND} plugins allow {id}");
    }
    Ok(status.code().unwrap_or(1))
}

fn list(dirs: &Dirs) -> Result<()> {
    let installed = installed(dirs)?;
    let answers = ask(dirs)?;
    let states = host::last_states(dirs);
    for (record, plugin) in &installed {
        let state = match plugin {
            Err(error) => format!("can't be used: {error:#}"),
            Ok(plugin) if !plugin.allowed => "installed, doesn't help your server".into(),
            Ok(plugin) if plugin.signed_in == Some(false) => format!("needs you to sign in: {COMMAND} plugins login {}", record.id),
            Ok(_) => match states.iter().find(|state| state.public.id == record.id) {
                None => "may help your server".into(),
                Some(state) if state.public.ready => "helps your server".into(),
                Some(state) => state.detail.clone().or(state.public.trouble.clone()).unwrap_or_else(|| "starting".into()),
            },
        };
        println!("{:<14} {} {} · {state}", record.id, record.name, record.version);
    }
    for (source, list) in answers.iter().filter_map(|answer| Some((&answer.source, answer.list.as_ref().ok()?))) {
        for plugin in list.plugins.iter().filter(|plugin| !for_servers(&plugin.does) && !is_installed(&installed, &plugin.id, source)) {
            let state = plugin.obstacle().unwrap_or_else(|| format!("can be installed: {COMMAND} plugins install {}", plugin.id));
            println!("{:<14} {} {} from {} · {state}", plugin.id, plugin.name, plugin.newest().map_or("", |(version, _)| version), source.name);
        }
    }
    for answer in &answers {
        if let Err(error) = &answer.list {
            println!("{} can't be asked: {error:#}", answer.source.name);
        }
    }
    if answers.is_empty() && installed.is_empty() {
        println!("There is no plugin yet. Whoever makes one tells you its address: {COMMAND} source add ADDRESS");
    }
    let wished: Vec<Suggested> = read(&dirs.suggested());
    let offered = |id: &str| answers.iter().filter_map(|answer| answer.list.as_ref().ok()).any(|list| list.plugins.iter().any(|plugin| plugin.id == id));
    let wished: Vec<String> = wished.into_iter().filter(|plugin| !offered(&plugin.id) && !installed.iter().any(|(record, _)| record.id == plugin.id)).map(|plugin| plugin.name).collect();
    if !wished.is_empty() {
        println!("Your Mint server could use: {}. Ask whoever runs it where to get them; it can't install anything here.", wished.join(", "));
    }
    Ok(())
}

fn is_installed(installed: &[(Record, Result<Installed>)], id: &str, source: &Source) -> bool {
    installed.iter().any(|(record, _)| record.id == id && record.source == source.key)
}

/// A plugin the server would like volunteers to have. Only ever shown.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Suggested {
    pub id: String,
    pub name: String,
}

/// Keeps what the server suggests, without anything that could confuse a terminal.
pub fn note_suggested(dirs: &Dirs, mut suggested: Vec<Suggested>) {
    suggested.retain(|plugin| mint_sources::plain(&plugin.id) && mint_sources::shows_well(&plugin.name, 80));
    suggested.truncate(20);
    if read::<Vec<Suggested>>(&dirs.suggested()) != suggested {
        let _ = write(&dirs.suggested(), &suggested);
    }
}

/// `mint-worker limits …`
pub fn limits_command(mut args: Vec<String>) -> Result<()> {
    let file = Dirs::of_this_user()?.limits();
    let mut limits = limits::Limits::load(&file);
    for name in ["--data", "--speed", "--hours"] {
        if let Some(value) = option(&mut args, name)? {
            limits.set(name, &value)?;
            write(&file, &limits)?;
        }
    }
    ensure!(args.is_empty(), "usage: {COMMAND} limits [--data 5GB] [--speed 2MB] [--hours 22:00-07:00]; `off` takes one away");
    limits.lines().iter().for_each(|line| println!("{line}"));
    Ok(())
}
