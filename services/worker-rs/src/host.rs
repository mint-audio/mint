//! Runs the plugins that may help, like the launcher does on a server: each is a child process that
//! listens on loopback and answers only to whoever has its token.
//!
//! Between the worker and a plugin sits a small keeper, this same program once more. It ends the plugin
//! when the worker is gone, however that happened, on every system alike.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Read;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use mint_plugin::{catalog, Plugin, CATALOG};
use mint_sources::Manifest;
use serde::{Deserialize, Serialize};
use tokio::runtime::Runtime;

use crate::plugins::{self, Dirs, Installed};

/// The command of the keeper; not for people.
pub const KEEPER: &str = "__keep-plugin";
/// What `account expired` ends with when somebody has to sign in again.
const EXPIRED: i32 = 3;
const LOG_LIMIT: u64 = 4 << 20;
/// How long a plugin may take until it answers.
const START: Duration = Duration::from_secs(20);

// ----- one program --------------------------------------------------------------------------

/// What a plugin gets to know, whatever it is run for. None of it is about the Mint server.
pub fn surroundings(cmd: &mut Command, dirs: &Dirs, manifest: &Manifest) -> Result<()> {
    let (home, cache) = (dirs.home(&manifest.id), dirs.cache(&manifest.id));
    let scratch = cache.join("tmp");
    for folder in [&home.join("config"), &scratch] {
        std::fs::create_dir_all(folder).with_context(|| format!("cannot use {}", folder.display()))?;
    }
    #[cfg(unix)]
    std::fs::set_permissions(&home, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("MINT_")) {
        cmd.env_remove(name);
    }
    cmd.env("MINT_HOME", home).env("MINT_PLUGIN_CACHE", cache);
    // The launcher's settings for what `music` and `download` need, as they are when both are on.
    cmd.env("CATALOG_RS_YTMUSIC_SEARCH_ENABLED", "true").env("MINT_ACQUISITION_SOURCE", "native").env("MINT_ACQUISITION_SCRATCH_DIR", scratch);
    Ok(())
}

/// A running plugin. Dropping it ends the program.
struct Running {
    keeper: Child,
    client: Plugin,
    log: PathBuf,
}

impl Running {
    fn start(dirs: &Dirs, exe: &Path, manifest: &Manifest, commercial: bool) -> Result<Self> {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port();
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).ok().context("this computer gives no random numbers")?;
        let token: String = secret.iter().map(|byte| format!("{byte:02x}")).collect();
        let client = Plugin::new(&manifest.id, &manifest.name, &format!("http://127.0.0.1:{port}"), &token, manifest.does.clone());
        let client = client.map_err(anyhow::Error::msg)?;
        let log = dirs.log(&manifest.id);
        std::fs::create_dir_all(dirs.data.join("logs"))?;
        let mut cmd = Command::new(exe);
        surroundings(&mut cmd, dirs, manifest)?;
        if commercial {
            cmd.env("MINT_COMMERCIAL", "true");
        }
        cmd.env("MINT_PLUGIN_PORT", port.to_string()).env("MINT_PLUGIN_TOKEN", token);
        cmd.arg(KEEPER).arg(&log).arg(manifest.path()).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        Ok(Self { keeper: cmd.spawn().context("its program can't be started")?, client, log })
    }

    fn ended(&mut self) -> bool {
        !matches!(self.keeper.try_wait(), Ok(None))
    }

    /// The last thing it said, for the person at this computer.
    fn last_words(&self) -> String {
        let text = std::fs::read(&self.log).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let line = text.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("it ended without a word");
        line.chars().filter(|c| !c.is_control()).take(300).collect()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // What the keeper waits for.
        drop(self.keeper.stdin.take());
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(8) {
            if self.ended() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.keeper.kill();
        let _ = self.keeper.wait();
    }
}

/// `mint-worker __keep-plugin LOG PROGRAM`: runs the program until it ends, or until nobody holds the
/// other end of our input any more.
pub fn keep(log: &str, program: &str) -> Result<i32> {
    // Ctrl-C reaches every program of a terminal; the worker decides what ends when.
    let _ = ctrlc::set_handler(|| {});
    let output = OpenOptions::new().create(true).append(true).open(log)?;
    output.set_len(0)?;
    let mut child = Command::new(program)
        .arg("serve")
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output.try_clone()?)
        .spawn()
        .inspect_err(|error| {
            let _ = std::io::Write::write_all(&mut &output, format!("{error}\n").as_bytes());
        })?;
    let alone = Arc::new(AtomicBool::new(false));
    let told = alone.clone();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        told.store(true, Ordering::Relaxed);
    });
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code().unwrap_or(1));
        }
        if alone.load(Ordering::Relaxed) {
            stop(&mut child);
            return Ok(0);
        }
        if output.metadata().is_ok_and(|file| file.len() > LOG_LIMIT) {
            output.set_len(0)?;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn stop(child: &mut Child) {
    // It may have something to save. Windows has no such request for programs without a window.
    #[cfg(unix)]
    {
        // SAFETY: the number belongs to a child that has not been waited for.
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn runtime() -> Result<Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?)
}

fn own_program() -> Result<PathBuf> {
    std::env::current_exe().context("cannot find this program")
}

/// Whether a plugin that was just fetched starts here and answers.
pub fn try_out(dirs: &Dirs, manifest: &Manifest) -> Result<()> {
    let (runtime, started) = (runtime()?, Instant::now());
    let mut running = Running::start(dirs, &own_program()?, manifest, false)?;
    loop {
        if runtime.block_on(running.client.about()).is_ok() {
            return Ok(());
        }
        if running.ended() {
            bail!("{}", running.last_words());
        }
        if started.elapsed() > START {
            bail!("it doesn't answer");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether somebody has to sign in again, as the plugin sees it. It has five seconds to say so.
fn expired(dirs: &Dirs, manifest: &Manifest) -> bool {
    let ask = || -> Result<bool> {
        let mut cmd = Command::new(manifest.path());
        surroundings(&mut cmd, dirs, manifest)?;
        let mut child = cmd.args(["account", "expired"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            if let Some(status) = child.try_wait()? {
                return Ok(status.code() == Some(EXPIRED));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        child.kill()?;
        child.wait()?;
        Ok(false)
    };
    ask().unwrap_or(false)
}

// ----- all of them --------------------------------------------------------------------------

/// What the server hears about a plugin.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Public {
    pub id: String,
    pub name: String,
    pub version: String,
    pub ready: bool,
    pub trouble: Option<String>,
    /// Whether it runs as for a server that sells memberships.
    #[serde(default)]
    pub commercial: bool,
}

/// The same with what only concerns the person at this computer.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct State {
    #[serde(flatten)]
    pub public: Public,
    /// In the plugin's own words, which can be about an account.
    pub detail: Option<String>,
}

/// What a running worker said about its plugins within the last minute.
pub fn last_states(dirs: &Dirs) -> Vec<State> {
    let fresh = || std::fs::metadata(dirs.states()).ok()?.modified().ok()?.elapsed().ok().filter(|age| *age < Duration::from_secs(60));
    let read = || serde_json::from_slice(&std::fs::read(dirs.states()).ok()?).ok();
    fresh().and_then(|_| read()).unwrap_or_default()
}

/// A plugin that can be asked now.
#[derive(Clone)]
pub struct Ready {
    pub client: Plugin,
    pub version: String,
    /// Only those with music of their own have one.
    pub catalog: Option<Arc<catalog::Manifest>>,
}

struct Entry {
    plugin: Installed,
    commercial: bool,
    running: Option<Running>,
    ready: Option<Ready>,
    detail: Option<String>,
    trouble: Option<&'static str>,
    /// When to start it again, or to look whether it is still well.
    next: Instant,
    started: Instant,
    failures: u32,
    expired: Option<(Instant, bool)>,
}

pub struct Host {
    pub dirs: Dirs,
    pub runtime: Runtime,
    exe: PathBuf,
    entries: Mutex<BTreeMap<String, Entry>>,
    /// The server sells memberships, so plugins leave out what may not be used commercially.
    pub commercial: AtomicBool,
    noted: Mutex<(Vec<State>, Instant)>,
}

impl Host {
    pub fn new(dirs: Dirs) -> Result<Self> {
        Ok(Self {
            exe: own_program()?,
            runtime: runtime()?,
            dirs,
            entries: Mutex::default(),
            commercial: AtomicBool::new(false),
            noted: Mutex::new((Vec::new(), Instant::now())),
        })
    }

    /// Makes what runs fit what is installed and allowed. Returns whether the server should hear of it.
    /// One thread calls this every few seconds.
    pub fn tick(&self) -> bool {
        let commercial = self.commercial.load(Ordering::Relaxed);
        let wanted: BTreeMap<String, Installed> = plugins::installed(&self.dirs)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(record, plugin)| Some((record.id, plugin.ok().filter(|plugin| plugin.allowed)?)))
            .collect();
        // Programs end and start outside the lock, as questions need it meanwhile.
        let mut entries = std::mem::take(&mut *self.entries.lock().unwrap());
        let still = |id: &String, entry: &Entry| {
            wanted.get(id).is_some_and(|plugin| plugin.record == entry.plugin.record) && entry.commercial == commercial
        };
        let (mut keep, gone): (BTreeMap<_, _>, BTreeMap<_, _>) = std::mem::take(&mut entries).into_iter().partition(|(id, entry)| still(id, entry));
        for (id, plugin) in wanted {
            let now = Instant::now();
            let entry = keep.entry(id).or_insert_with(|| Entry {
                plugin: plugin.clone(), commercial, running: None, ready: None, detail: None, trouble: None, next: now, started: now, failures: 0, expired: None,
            });
            entry.plugin = plugin;
        }
        *self.entries.lock().unwrap() = keep;
        drop(gone);
        let ids: Vec<String> = self.entries.lock().unwrap().keys().cloned().collect();
        for id in ids {
            // Only this thread adds and removes, so it is still there afterwards.
            let Some(mut entry) = self.take(&id) else { continue };
            self.care(&mut entry);
            self.entries.lock().unwrap().insert(id, entry);
        }
        self.note_states()
    }

    /// Leaves a copy that can be asked while the real one is being looked after.
    fn take(&self, id: &str) -> Option<Entry> {
        let mut entries = self.entries.lock().unwrap();
        let entry = entries.get_mut(id)?;
        let copy = Entry {
            plugin: entry.plugin.clone(), running: None, ready: entry.ready.clone(), detail: entry.detail.clone(), ..*entry
        };
        Some(std::mem::replace(entry, copy))
    }

    fn care(&self, entry: &mut Entry) {
        let now = Instant::now();
        let manifest = &entry.plugin.manifest;
        if entry.plugin.signed_in == Some(false) {
            (entry.running, entry.ready, entry.expired, entry.detail) = (None, None, None, None);
            entry.trouble = Some("somebody has to sign in on that computer");
            entry.next = now;
            return;
        }
        if entry.plugin.signed_in == Some(true) && entry.expired.is_none_or(|(asked, over)| asked.elapsed() > Duration::from_secs(if over { 60 } else { 3600 })) {
            entry.expired = Some((now, expired(&self.dirs, manifest)));
        }
        if let Some(words) = entry.running.as_mut().and_then(|running| running.ended().then(|| running.last_words())) {
            entry.detail = Some(words);
            (entry.running, entry.ready) = (None, None);
            entry.trouble = Some("it doesn't run");
            entry.failures += 1;
            entry.next = now + Duration::from_secs((5 << entry.failures.min(7)).min(600));
            println!("{} ended: {}", manifest.name, entry.detail.as_deref().unwrap_or_default());
        }
        if now < entry.next {
            return;
        }
        if entry.running.is_none() {
            match Running::start(&self.dirs, &self.exe, manifest, entry.commercial) {
                Ok(running) => (entry.running, entry.started) = (Some(running), now),
                Err(error) => {
                    (entry.detail, entry.trouble) = (Some(format!("{error:#}")), Some("it doesn't start"));
                    entry.next = now + Duration::from_secs(60);
                    return;
                }
            }
        }
        let client = entry.running.as_ref().expect("just started").client.clone();
        let patience = if entry.ready.is_some() { Duration::ZERO } else { Duration::from_secs(3) };
        match self.runtime.block_on(look(&client, patience)) {
            Ok(catalog) => {
                if entry.ready.is_none() {
                    println!("{} {} is ready to help.", manifest.name, entry.plugin.record.version);
                }
                entry.ready = Some(Ready { client, version: entry.plugin.record.version.clone(), catalog });
                (entry.trouble, entry.detail) = (None, None);
                entry.next = now + Duration::from_secs(15);
                if entry.started.elapsed() > Duration::from_secs(60) {
                    entry.failures = 0;
                }
            }
            Err(error) => {
                entry.ready = None;
                if entry.started.elapsed() > START {
                    (entry.trouble, entry.detail) = (Some("it doesn't answer"), Some(error.to_string()));
                    // Another start may help, but not all the time.
                    if entry.started.elapsed() > Duration::from_secs(300) {
                        entry.running = None;
                    }
                }
            }
        }
        if entry.expired.is_some_and(|(_, over)| over) {
            entry.ready = None;
            entry.trouble = Some("somebody has to sign in again on that computer");
        }
    }

    fn note_states(&self) -> bool {
        let states: Vec<State> = self.entries.lock().unwrap().iter().map(|(id, entry)| State {
            public: Public {
                id: id.clone(),
                name: entry.plugin.record.name.clone(),
                version: entry.plugin.record.version.clone(),
                ready: entry.ready.is_some(),
                trouble: entry.trouble.map(str::to_owned),
                commercial: entry.commercial,
            },
            detail: entry.detail.clone(),
        }).collect();
        let mut noted = self.noted.lock().unwrap();
        let changed = noted.0 != states;
        if changed || noted.1.elapsed() > Duration::from_secs(25) {
            let _ = plugins::write(&self.dirs.states(), &states);
            *noted = (states, Instant::now());
        }
        changed
    }

    pub fn states(&self) -> Vec<Public> {
        self.noted.lock().unwrap().0.iter().map(|state| state.public.clone()).collect()
    }

    /// The plugin with this id, if it may help and can.
    pub fn ready(&self, id: &str) -> Option<Ready> {
        self.entries.lock().unwrap().get(id)?.ready.clone()
    }

    pub fn all_ready(&self) -> Vec<Ready> {
        self.entries.lock().unwrap().values().filter_map(|entry| entry.ready.clone()).collect()
    }

    /// Whether a plugin may help, also if it can't right now.
    pub fn has(&self, id: &str) -> bool {
        self.entries.lock().unwrap().contains_key(id)
    }

    pub fn stop(&self) {
        let all = std::mem::take(&mut *self.entries.lock().unwrap());
        drop(all);
        let _ = std::fs::remove_file(self.dirs.states());
    }
}

/// Whether a plugin answers, and what its catalog offers.
async fn look(client: &Plugin, patience: Duration) -> Result<Option<Arc<catalog::Manifest>>> {
    let started = Instant::now();
    while let Err(error) = client.about().await {
        if started.elapsed() >= patience {
            return Err(error.into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !client.does(CATALOG) {
        return Ok(None);
    }
    Ok(Some(Arc::new(client.manifest().await?)))
}
