//! Builds the Android and Windows apps from the release the server runs, and offers them in `data/app`.
//! The supervisor starts `mint apps run` as a process of its own, so watching the server never waits for it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::android;
use crate::backup;
use crate::builder::{self, now, ReleaseInfo};
use crate::config::Settings;
use crate::health;
use crate::paths::{self, Home};
use crate::proc;
use crate::report::Reporter;
use crate::services::{self, Ctx};
use crate::update;

const HOUR: u64 = 3600;
const GB: u64 = 1 << 30;
/// Longer than any build; one that hangs must not block the next for ever.
const LONGEST: Duration = Duration::from_secs(4 * HOUR);
const LIMITED: &str = "MINT_APP_LIMITED";
const CUT_SHORT: &str = "The build was stopped before it was done. This computer may have run out of memory.";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum App {
    Android,
    Windows,
}

impl App {
    pub const ALL: [App; 2] = [App::Android, App::Windows];

    pub fn name(self) -> &'static str {
        match self {
            App::Android => "android",
            App::Windows => "windows",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            App::Android => "Android",
            App::Windows => "Windows",
        }
    }
    fn ending(self) -> &'static str {
        match self {
            App::Android => ".apk",
            App::Windows => ".exe",
        }
    }
    /// Where its build script keeps the key that signs it.
    fn key(self) -> PathBuf {
        let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let usual = || paths::home_dir().join(".config/mint");
        match self {
            App::Android => set("MINT_ANDROID_KEY_DIR").unwrap_or_else(usual).join("android-release.keystore"),
            App::Windows => set("MINT_DESKTOP_KEY").unwrap_or_else(|| usual().join("desktop-update.key")),
        }
    }
    fn enabled(self, settings: &Settings) -> bool {
        match self {
            App::Android => settings.updates.android_app,
            App::Windows => settings.updates.windows_app,
        }
    }
}

// ----- what happened before ---------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
struct Built {
    sha: String,
    sources: String,
    version: String,
    build: u64,
    at: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
struct Failed {
    sources: String,
    at: u64,
    tries: u32,
    why: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
struct Past {
    built: Option<Built>,
    failed: Option<Failed>,
}

impl Past {
    /// `counts` is false for what time or the owner solves: that is tried again every hour.
    fn fail(&mut self, sources: &str, why: &str, counts: bool, now: u64) {
        let before = self.failed.take().filter(|f| f.sources == sources).map_or(0, |f| f.tries);
        self.failed = Some(Failed {
            sources: sources.into(),
            at: now,
            tries: (before + u32::from(counts)).max(1),
            why: why.into(),
        });
    }

    /// Whether these sources may be tried now: an hour after the first failure, six after the second, then no more.
    fn may_try(&self, sources: &str, now: u64) -> bool {
        match self.failed.as_ref().filter(|f| f.sources == sources) {
            None => true,
            Some(failed) => {
                let wait = match failed.tries {
                    0 | 1 => HOUR,
                    2 => 6 * HOUR,
                    _ => return false,
                };
                now >= failed.at + wait
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct Building {
    app: App,
    sources: String,
    boot: Option<String>,
    #[serde(default)]
    by_hand: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
struct State {
    android: Past,
    windows: Past,
    /// Left behind by a job that died.
    building: Option<Building>,
}

impl State {
    fn load(home: &Home) -> Self {
        std::fs::read_to_string(home.app_builds())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }
    /// Only for whoever holds `apps.lock`.
    fn save(&self, home: &Home) -> Result<()> {
        paths::write_private(&home.app_builds(), &serde_json::to_vec_pretty(self)?, 0o600)
            .context("cannot write data/app-builds.json")
    }
    fn past(&self, app: App) -> &Past {
        match app {
            App::Android => &self.android,
            App::Windows => &self.windows,
        }
    }
    fn past_mut(&mut self, app: App) -> &mut Past {
        match app {
            App::Android => &mut self.android,
            App::Windows => &mut self.windows,
        }
    }
}

/// Turns what a dead job left behind into a failure. For whoever holds `apps.lock`.
fn settle(home: &Home) -> Result<()> {
    let mut state = State::load(home);
    let Some(left) = state.building.take() else {
        return Ok(());
    };
    // The computer going off says nothing about the app, nor does somebody closing their terminal.
    if left.boot == proc::boot_id() && !left.by_hand {
        state.past_mut(left.app).fail(&left.sources, CUT_SHORT, true, now());
    }
    state.save(home)
}

/// Forgets a job that was stopped on purpose, so it starts again next time.
fn forget_building(home: &Home) {
    let mut state = State::load(home);
    if state.building.take().is_some() {
        let _ = state.save(home);
    }
}

fn busy(home: &Home) -> bool {
    !matches!(proc::try_lock(&home.apps_lock()), Ok(Some(_)))
}

// ----- what is offered --------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct Offered {
    version: String,
    build: u64,
    path: PathBuf,
}

pub fn numbers(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

/// The files members can download, newest first. The API reads the same names.
fn offered(home: &Home, app: App) -> Vec<Offered> {
    let mut found: Vec<Offered> = std::fs::read_dir(home.phone_app())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (version, build) = name
                .strip_prefix("mint-")?
                .strip_suffix(app.ending())?
                .rsplit_once('-')?;
            numbers(version)?;
            Some(Offered {
                version: version.into(),
                build: build.parse().ok()?,
                path: entry.path(),
            })
        })
        .collect();
    found.sort_by_key(|file| std::cmp::Reverse(file.build));
    found
}

/// `v3.8.0-31-gabc` is 3.8.0, but never lower than what is already offered.
fn choose_version(describe: &str, offered: Option<&str>) -> String {
    let text = describe.strip_prefix('v').unwrap_or(describe);
    let version = text.split('-').next().unwrap_or_default();
    let valid = numbers(version).is_some_and(|parts| parts.len() > 1) && version.len() <= 20;
    let version = if valid { version } else { "1.0.0" };
    match offered {
        Some(offered) if numbers(offered) > numbers(version) => offered.into(),
        _ => version.into(),
    }
}

/// Minutes since 1970, as devices only take a higher number than the one they have.
fn choose_build(now: u64, newest: Option<u64>) -> u64 {
    (now / 60).max(newest.map_or(0, |build| build + 1))
}

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ending);
    name.into()
}

/// Members only see the file once it is whole; the one before stays for downloads under way.
fn offer(home: &Home, app: App, file: &Path) -> Result<()> {
    let dest = home.phone_app().join(file.file_name().context("bad file name")?);
    if app == App::Windows {
        std::fs::copy(beside(file, ".sig"), beside(&dest, ".sig"))?;
    }
    let part = home.phone_app().join(format!(".new-{}.part", app.name()));
    std::fs::copy(file, &part)?;
    std::fs::File::open(&part)?.sync_all()?;
    std::fs::rename(&part, &dest)?;
    for old in offered(home, app).iter().skip(2) {
        let _ = std::fs::remove_file(&old.path);
        let _ = std::fs::remove_file(beside(&old.path, ".sig"));
    }
    Ok(())
}

// ----- what it is made from ---------------------------------------------------------

/// The fingerprint of everything that ends up in the app at this commit.
fn sources(ctx: &Ctx, app: App, sha: &str) -> Result<String> {
    let tree = update::git_capture(ctx, &["-c", "core.quotePath=off", "ls-tree", "-r", sha])?;
    let files: HashMap<&str, &str> = tree
        .lines()
        .filter_map(|line| line.split_once('\t').map(|(blob, path)| (path, blob)))
        // Build scripts name it for a fallback version. A new npm script is no update of the app.
        .filter(|(path, _)| *path != "package.json")
        .collect();
    let mut folders = vec!["apps/mobile/", "packages/"];
    let mut start = vec![];
    if app == App::Windows {
        folders.push("apps/desktop/");
        // Its build script packs this one by itself.
        start.push("apps/web/src/lib/voice-worklet.ts");
    }
    let within = |folders: &[&str]| -> Vec<&str> {
        let inside = |path: &&str| folders.iter().any(|folder| path.starts_with(folder));
        files.keys().copied().filter(inside).filter(|path| !left_out(path)).collect()
    };
    start.extend(within(&folders));
    start.retain(|path| files.contains_key(path));

    let mut grep = builder::git_cmd(ctx)?;
    grep.arg("-C").arg(ctx.home.src()).args(["-c", "core.quotePath=off", "grep", "-I", "-oE"]);
    grep.args([r#"(from|import|require|URL)[ (]*["'][^"']+["']"#, sha, "--", "apps", "packages"]);
    let output = grep.stdin(Stdio::null()).output().context("cannot run git")?;
    if output.status.code().is_none_or(|code| code > 1) {
        bail!("git grep failed");
    }
    let imports = String::from_utf8_lossy(&output.stdout);
    let used = reachable(&files, start.clone(), &imports).unwrap_or_else(|| {
        // Better an update too many than one too few.
        folders.extend(["apps/web/src/lib/", "apps/web/src/browser/", "apps/web/public/looks/"]);
        start.extend(within(&folders));
        start.into_iter().collect()
    });
    let mut lines: Vec<String> = used.iter().map(|path| format!("{} {path}", files[path])).collect();
    lines.sort();
    Ok(builder::fnv(lines.join("\n").as_bytes()))
}

fn left_out(path: &str) -> bool {
    path.ends_with(".md") || path.split('/').any(|part| part == "tests")
}

/// `start` and every file they import, directly or not. The app takes a few files from the web player, and only a
/// change in those is an update. `imports` holds `<commit>:<file>:<import>` lines. None when one leads nowhere.
fn reachable<'a>(
    files: &HashMap<&'a str, &str>,
    start: Vec<&'a str>,
    imports: &str,
) -> Option<HashSet<&'a str>> {
    let mut named: HashMap<&str, Vec<&str>> = HashMap::new();
    for line in imports.lines() {
        let Some((file, import)) = line.split_once(':').and_then(|(_, rest)| rest.split_once(':')) else {
            continue;
        };
        let name = import.split(['"', '\'']).nth(1).unwrap_or_default();
        // The rest comes from npm, which the lock files cover.
        if name.starts_with('.') {
            named.entry(file).or_default().push(name);
        }
    }
    let mut found = HashSet::new();
    let mut open = start;
    while let Some(file) = open.pop() {
        if !found.insert(file) {
            continue;
        }
        for name in named.get(file).into_iter().flatten() {
            let mut path: Vec<&str> = file.split('/').collect();
            path.pop();
            for part in name.split('/') {
                match part {
                    "." => {}
                    ".." => {
                        path.pop()?;
                    }
                    part => path.push(part),
                }
            }
            let path = path.join("/");
            let endings = ["", ".ts", ".tsx", ".js", ".web.ts", ".web.tsx", ".native.ts", ".native.tsx", "/index.ts", "/index.tsx"];
            let before = open.len();
            open.extend(
                endings
                    .iter()
                    .filter_map(|ending| files.get_key_value(format!("{path}{ending}").as_str()))
                    .map(|(known, _)| *known),
            );
            if open.len() == before && path.starts_with("apps/web/") {
                return None;
            }
        }
    }
    Some(found)
}

fn is_ancestor(ctx: &Ctx, older: &str, newer: &str) -> bool {
    update::git_capture(ctx, &["merge-base", "--is-ancestor", older, newer]).is_ok()
}

// ----- looking ----------------------------------------------------------------------

/// What the Health page, the dashboard and `mint apps` show.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Status {
    pub name: String,
    pub state: String,
    pub version: Option<String>,
    pub build: Option<u64>,
    pub at: Option<u64>,
    pub why: Option<String>,
}

impl Status {
    pub fn label(&self) -> &str {
        App::ALL
            .into_iter()
            .find(|app| app.name() == self.name)
            .map_or(self.name.as_str(), |app| app.label())
    }
    pub fn describe(&self) -> &str {
        match self.state.as_str() {
            "current" => "up to date",
            "waiting" => "waiting to be built",
            "building" => "being built",
            _ => "needs attention",
        }
    }
}

/// The supervisor's view of the apps.
#[derive(Default)]
pub struct Watch {
    /// The sources of each app at the release looked at last.
    sources: HashMap<App, (String, String)>,
    due: bool,
    started: Option<Instant>,
}

impl Watch {
    /// The sources to build, unless the app that is offered has them already or is newer than the server.
    fn needed(&mut self, ctx: &Ctx, app: App, past: &Past) -> Result<Option<(ReleaseInfo, String)>> {
        let release = update::current_info(&ctx.home).context("no release is installed")?;
        let print = match self.sources.get(&app) {
            Some((sha, print)) if *sha == release.sha => print.clone(),
            _ => {
                let print = sources(ctx, app, &release.sha)?;
                self.sources.insert(app, (release.sha.clone(), print.clone()));
                print
            }
        };
        let have = past
            .built
            .as_ref()
            .filter(|built| offered(&ctx.home, app).iter().any(|file| file.build == built.build));
        let done = have.is_some_and(|built| {
            built.sources == print || is_ancestor(ctx, &release.sha, &built.sha)
        });
        Ok((!done).then_some((release, print)))
    }

    pub fn look(&mut self, ctx: &Ctx) -> Vec<Status> {
        let home = &ctx.home;
        if State::load(home).building.is_some() {
            if let Ok(Some(_lock)) = proc::try_lock(&home.apps_lock()) {
                let _ = settle(home);
            }
        }
        let state = State::load(home);
        self.due = false;
        App::ALL
            .into_iter()
            .filter(|app| app.enabled(&ctx.settings))
            .map(|app| {
                let past = state.past(app);
                let (known, why) = if state.building.as_ref().is_some_and(|b| b.app == app) {
                    ("building", None)
                } else {
                    match self.needed(ctx, app, past) {
                        Err(_) => ("failed", Some("The source code of this version can't be read.".into())),
                        Ok(None) => ("current", None),
                        Ok(Some((_, print))) => {
                            let due = past.may_try(&print, now());
                            self.due |= due;
                            match past.failed.as_ref().filter(|f| f.sources == print) {
                                Some(failed) => ("failed", Some(failed.why.clone())),
                                None => ("waiting", little_memory()),
                            }
                        }
                    }
                };
                let newest = offered(home, app).into_iter().next();
                let built = past.built.as_ref().filter(|b| newest.as_ref().is_some_and(|n| n.build == b.build));
                Status {
                    name: app.name().into(),
                    state: known.into(),
                    // One from before the launcher built them says when in its number.
                    at: built.map(|b| b.at).or(newest.as_ref().map(|n| n.build * 60)),
                    version: newest.as_ref().map(|n| n.version.clone()),
                    build: newest.map(|n| n.build),
                    why,
                }
            })
            .collect()
    }

    /// Starts the job when the last look found something to build.
    pub fn start(&mut self, ctx: &Ctx, reporter: &Reporter) {
        let home = &ctx.home;
        // One that gives up at once is not started over every few seconds.
        let recently = self.started.is_some_and(|at| at.elapsed() < Duration::from_secs(60));
        if !self.due || recently || little_memory().is_some() || busy(home) {
            return;
        }
        self.started = Some(Instant::now());
        reporter.line("building the apps; follow it with: mint logs apps -f");
        let mut cmd = Command::new(home.launcher());
        cmd.arg("--home").arg(&home.root).args(["apps", "run"]);
        if let Err(error) = proc::spawn_service(&mut cmd, &home.log("apps"), &home.pid_file("apps")) {
            reporter.line(format!("the apps can't be built: {error:#}"));
        }
    }
}

/// Ends the job the supervisor started, and everything it started itself.
pub fn stop(home: &Home) {
    let Some(pid) = proc::read_live_pid(&home.pid_file("apps")) else {
        return;
    };
    if let Some(scope) = scope(pid) {
        let _ = own_systemd("systemctl").args([ "stop", &scope]).status();
    }
    if proc::process_alive(pid) {
        proc::terminate(pid, Duration::from_secs(10));
    }
    if let Ok(Some(_lock)) = proc::try_lock(&home.apps_lock()) {
        forget_building(home);
    }
}

/// What someone who just updated by hand should know.
pub fn after_update(home: &Home) -> Option<String> {
    let ctx = Ctx::load(home).ok()?;
    let mut watch = Watch::default();
    watch.look(&ctx);
    if !watch.due {
        None
    } else if health::watched(home) && services::desired_up(home) {
        Some("Mint now builds the new apps by itself. `mint apps` shows how far it is.".into())
    } else {
        Some("Run `mint apps build` to build the apps of this version too.".into())
    }
}

pub fn print(home: &Home) -> Result<()> {
    let ctx = Ctx::load(home)?;
    let all = Watch::default().look(&ctx);
    for app in App::ALL {
        let Some(status) = all.iter().find(|status| status.name == app.name()) else {
            println!("{}: off. To build it from each update: mint config set updates.{}_app true", app.label(), app.name());
            continue;
        };
        println!("{}: {}", app.label(), status.describe());
        if let Some(why) = &status.why {
            println!("  {why}");
        }
        if status.state == "failed" {
            println!("  More: mint logs apps. Try again now: mint apps build {}", app.name());
        }
        let (Some(version), Some(build), Some(at)) = (&status.version, status.build, status.at) else {
            println!("  Nothing is offered yet.");
            continue;
        };
        println!("  Offered: {version} (build {build}) from {}", backup::when(at, now()));
    }
    Ok(())
}

// ----- keeping the job small ----------------------------------------------------------

/// A systemd command for this user. A service of the whole system isn't told where that is.
fn own_systemd(program: &str) -> Command {
    let mut cmd = Command::new(program);
    let usual = format!("/run/user/{}", unsafe { libc::getuid() });
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() && Path::new(&usual).is_dir() {
        cmd.env("XDG_RUNTIME_DIR", usual);
    }
    cmd.arg("--user");
    cmd
}

/// The scope this job put `pid` in, if it did.
fn scope(pid: u32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let name = text.lines().next()?.rsplit('/').next()?;
    (name.starts_with("mint-apps-") && name.ends_with(".scope")).then(|| name.into())
}

/// Starts this program over in a scope of its own, where possible. Should a build want more than half of the memory,
/// only that build stops, not the computer.
fn limit() {
    use std::os::unix::process::CommandExt;
    // Where there are no scopes, at least everything else goes first, also when memory runs out.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
    let _ = std::fs::write("/proc/self/oom_score_adj", "800");
    if std::env::var_os(LIMITED).is_some() {
        return;
    }
    let scoped = |name: &str| {
        let mut cmd = own_systemd("systemd-run");
        cmd.args(["--scope", "--quiet", "--collect"])
            .arg(format!("--unit=mint-apps-{name}{}", std::process::id()));
        for limit in ["MemoryMax=55%", "MemorySwapMax=0", "CPUWeight=20", "TimeoutStopSec=15"] {
            cmd.args(["-p", limit]);
        }
        cmd
    };
    let works = scoped("try-").arg("true").stderr(Stdio::null()).status();
    let (Ok(true), Ok(program)) = (works.map(|s| s.success()), std::env::current_exe()) else {
        return;
    };
    let error = scoped("")
        .arg(program)
        .args(std::env::args_os().skip(1))
        .env(LIMITED, "1")
        .exec();
    eprintln!("Building without limits: {error}");
}

/// Ends what a build script left running in this job's scope, such as a compiler that waits for more work.
fn sweep() {
    let own = std::process::id();
    let path = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let Some(path) = path.trim().strip_prefix("0::").filter(|_| scope(own).is_some()) else {
        return;
    };
    let list = format!("/sys/fs/cgroup{path}/cgroup.procs");
    for signal in [libc::SIGTERM, libc::SIGKILL] {
        for _ in 0..20 {
            let others: Vec<i32> = std::fs::read_to_string(&list)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| line.parse().ok())
                .filter(|pid| *pid != own as i32)
                .collect();
            if others.is_empty() {
                return;
            }
            for pid in others {
                unsafe { libc::kill(pid, signal) };
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// Ends this job when the supervisor is gone, however it went, or when a build hangs.
fn end_with_supervisor(home: &Home) {
    let home = home.clone();
    let parent = unsafe { libc::getppid() };
    std::thread::spawn(move || {
        let started = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let orphan = unsafe { libc::getppid() } != parent;
            if !orphan && started.elapsed() < LONGEST {
                continue;
            }
            eprintln!("{}", if orphan { "Mint stopped, so this build stops too." } else { "This build hangs." });
            if orphan {
                forget_building(&home);
            }
            if let Some(scope) = scope(std::process::id()) {
                let _ = own_systemd("systemctl").args([ "stop", "--no-block", &scope]).status();
            }
            // Its own group: the supervisor started it in a new session.
            unsafe { libc::kill(0, libc::SIGTERM) };
            return;
        }
    });
}

fn little_memory() -> Option<String> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|line| line.strip_prefix("MemAvailable:"))?;
    let kilobytes: u64 = line.split_whitespace().next()?.parse().ok()?;
    (kilobytes < 4 << 20).then(|| "There is too little free memory right now. It starts when there is more.".into())
}

// ----- building -----------------------------------------------------------------------

/// Why there is no new app.
#[derive(Debug, PartialEq)]
enum Trouble {
    Failed { why: String, counts: bool },
    /// The server went back to an older release meanwhile.
    Overtaken,
}

fn failed(why: impl Into<String>) -> Trouble {
    Trouble::Failed { why: why.into(), counts: true }
}

fn soon(why: impl Into<String>) -> Trouble {
    Trouble::Failed { why: why.into(), counts: false }
}

struct Job<'a> {
    ctx: &'a Ctx,
    app: App,
    tools: android::Tools,
    reporter: &'a Reporter,
    by_hand: bool,
    /// Where output goes as well, when the reporter doesn't write there already.
    log: Option<PathBuf>,
}

impl<'a> Job<'a> {
    fn new(ctx: &'a Ctx, app: App, by_hand: bool, reporter: &'a Reporter) -> Self {
        Self {
            ctx,
            app,
            tools: android::find(&ctx.home.tools()),
            reporter,
            by_hand,
            log: by_hand.then(|| ctx.home.log("apps")),
        }
    }

    fn room(&self) -> Result<(), Trouble> {
        let home = &self.ctx.home;
        if let Some(why) = self.tools.missing().filter(|_| self.app == App::Android) {
            return Err(soon(why));
        }
        // The script makes a key when there is none, and installed apps refuse everything signed with a new one.
        let key = self.app.key();
        let known = || State::load(home).past(self.app).built.is_some() || !offered(home, self.app).is_empty();
        if !key.exists() && known() {
            return Err(soon(format!("The key that signs this app is missing. Put it back: {}", key.display())));
        }
        let first = self.app == App::Android
            && !home.apps_worktree().join("apps/mobile/android/app/build").exists();
        let needed = if first { 12 } else { 3 };
        backup::require_space(&home.build(), needed * GB)
            .map_err(|_| soon(format!("There is too little free disk space: building needs {needed} GB.")))
    }

    /// Says in the log what went wrong, and gives the owner a plain sentence.
    fn explain<T>(&self, result: Result<T>, why: &str) -> Result<T, Trouble> {
        result.map_err(|error| {
            self.reporter.line(format!("{error:#}"));
            failed(why)
        })
    }

    fn script(&self, path: &str, release: &ReleaseInfo, version: &str, build: u64, staging: &Path) -> Result<bool> {
        let tree = self.ctx.home.apps_worktree();
        let mut cmd = builder::build_command(self.ctx, Path::new("bash"), &tree);
        cmd.arg(path)
            .arg("--out")
            .arg(staging)
            .env("MINT_APP_VERSION", version)
            .env("MINT_APP_BUILD", build.to_string())
            .env("MINT_APP_RELEASE", release.sha.get(..12).unwrap_or(&release.sha))
            .env(LIMITED, "1")
            .env("TMPDIR", self.ctx.home.build().join("apps-tmp"));
        for (name, dir) in [("ANDROID_HOME", &self.tools.sdk), ("JAVA_HOME", &self.tools.jdk)] {
            if let Some(dir) = dir {
                cmd.env(name, dir);
            }
        }
        Ok(proc::run_watched(&mut cmd, self.reporter, self.log.as_deref(), sweep)?.success())
    }

    /// Builds the app and offers it.
    fn make(&self, release: &ReleaseInfo, sources: String) -> Result<Built, Trouble> {
        let (ctx, home, label) = (self.ctx, &self.ctx.home, self.app.label());
        let tree = home.apps_worktree();
        let (staging, tmp) = (home.build().join("apps-out"), home.build().join("apps-tmp"));
        let ready = (|| -> Result<()> {
            for dir in [&staging, &tmp] {
                if dir.exists() {
                    std::fs::remove_dir_all(dir)?;
                }
                std::fs::create_dir_all(dir)?;
            }
            let keep = ["node_modules", "/apps/mobile/android"];
            builder::prepare_worktree(ctx, &tree, &release.sha, &keep, self.reporter, self.log.as_deref())
        })();
        self.explain(ready, "The source code could not be put in place.")?;

        let installs: &[&str] = match self.app {
            App::Android => &["apps/mobile"],
            App::Windows => &["apps/mobile", "apps/desktop"],
        };
        for dir in installs {
            let installed = builder::npm_ci(ctx, &tree.join(dir), self.reporter, self.log.as_deref());
            self.explain(installed, "The parts this app is built from could not be downloaded.")?;
        }

        let newest = offered(home, self.app).into_iter().next();
        let version = choose_version(&release.describe, newest.as_ref().map(|n| n.version.as_str()));
        let builds = App::ALL.iter().flat_map(|app| offered(home, *app)).map(|file| file.build);
        let build = choose_build(now(), builds.max());
        self.reporter.step(format!("Building the {label} app {version} ({build})"));
        let script = match self.app {
            App::Android => "apps/mobile/build-apk.sh",
            App::Windows => "apps/desktop/build.sh",
        };
        let made = self.script(script, release, &version, build, &staging);
        let file = staging.join(format!("mint-{version}-{build}{}", self.app.ending()));
        let signed = self.app == App::Android || beside(&file, ".sig").is_file();
        if !matches!(made, Ok(true)) || !file.is_file() || !signed {
            if let Err(error) = made {
                self.reporter.line(format!("{error:#}"));
            }
            return Err(failed(format!("The {label} app could not be built.")));
        }
        let current = update::current_info(home).map(|info| info.sha).unwrap_or_default();
        if current != release.sha && !is_ancestor(ctx, &release.sha, &current) {
            return Err(Trouble::Overtaken);
        }
        self.explain(offer(home, self.app, &file), "The finished app could not be saved for download.")?;
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_dir_all(&tmp);
        Ok(Built { sha: release.sha.clone(), sources, version, build, at: now() })
    }

    /// [`Self::make`], remembered.
    fn run(&self, release: &ReleaseInfo, sources: String, interrupted: &AtomicBool) -> Result<(), Trouble> {
        let home = &self.ctx.home;
        let save = |change: &dyn Fn(&mut State)| {
            let mut state = State::load(home);
            change(&mut state);
            self.explain(state.save(home), "The folder of this server could not be written to.")
        };
        save(&|state| {
            state.building = Some(Building {
                app: self.app,
                sources: sources.clone(),
                boot: proc::boot_id(),
                by_hand: self.by_hand,
            });
        })?;
        let result = self.room().and_then(|()| self.make(release, sources.clone()));
        let interrupted = interrupted.load(Ordering::Relaxed);
        save(&|state| {
            state.building = None;
            let past = state.past_mut(self.app);
            match &result {
                Ok(built) => *past = Past { built: Some(built.clone()), failed: None },
                Err(Trouble::Failed { why, counts }) if !interrupted => past.fail(&sources, why, *counts, now()),
                Err(_) => {}
            }
        })?;
        result.map(|_| ())
    }
}

/// `mint apps run`: what the supervisor starts.
pub fn run(home: &Home, reporter: &Reporter) -> Result<()> {
    limit();
    end_with_supervisor(home);
    build_all(home, None, false, reporter).map(|_| ())
}

/// `mint apps build`. True when every app worked out.
pub fn build(home: &Home, only: Option<App>, reporter: &Reporter) -> Result<bool> {
    let settings = Settings::load_or_default(home)?;
    if !App::ALL.iter().any(|app| only.is_none_or(|only| only == *app) && app.enabled(&settings)) {
        let name = only.unwrap_or(App::Android).name();
        bail!("this app is switched off. To switch it on: mint config set updates.{name}_app true");
    }
    limit();
    build_all(home, only, true, reporter)
}

fn build_all(home: &Home, only: Option<App>, by_hand: bool, reporter: &Reporter) -> Result<bool> {
    // Whoever only looks holds it for a moment.
    let mut lock = None;
    for _ in 0..20 {
        lock = proc::try_lock(&home.apps_lock())?;
        if lock.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let Some(_lock) = lock else {
        if by_hand {
            bail!("Mint is already building; follow it with: mint logs apps -f");
        }
        return Ok(true);
    };
    settle(home)?;
    let interrupted = Arc::new(AtomicBool::new(false));
    if by_hand {
        signal_hook::flag::register(signal_hook::consts::SIGINT, interrupted.clone())?;
    }
    let mut all_good = true;
    for app in App::ALL {
        // Loaded for each, as the first build takes long.
        let ctx = Ctx::load(home)?;
        if only.is_some_and(|only| only != app) || !app.enabled(&ctx.settings) {
            continue;
        }
        let past = State::load(home).past(app).clone();
        let mut watch = Watch::default();
        let (release, print) = match watch.needed(&ctx, app, &past)? {
            Some((release, print)) if by_hand || past.may_try(&print, now()) => (release, print),
            Some(_) => continue,
            None => {
                let release = update::current_info(home).context("no release is installed")?;
                let built = past.built.as_ref().map(|built| built.sha.as_str());
                if !by_hand {
                    continue;
                }
                if built != Some(&release.sha) && built.is_some_and(|sha| is_ancestor(&ctx, &release.sha, sha)) {
                    reporter.line(format!("The {} app is newer than this server, so it stays.", app.label()));
                    continue;
                }
                let print = sources(&ctx, app, &release.sha)?;
                (release, print)
            }
        };
        if let Some(why) = little_memory() {
            if by_hand {
                bail!("{why}");
            }
            return Ok(false);
        }
        reporter.step(format!("The {} app, from {}", app.label(), release.describe));
        match Job::new(&ctx, app, by_hand, reporter).run(&release, print, &interrupted) {
            Ok(()) => reporter.line(format!("The new {} app is offered now.", app.label())),
            Err(_) if interrupted.load(Ordering::Relaxed) => bail!("stopped; nothing changed"),
            Err(Trouble::Overtaken) => {
                reporter.line("The server went back to an older version meanwhile, so this app is not offered.");
            }
            Err(Trouble::Failed { why, .. }) => {
                reporter.line(why);
                all_good = false;
            }
        }
    }
    Ok(all_good)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_build_is_tried_again_twice() {
        let mut past = Past::default();
        assert!(past.may_try("a", 0));
        past.fail("a", "why", true, 1000);
        assert!(!past.may_try("a", 1000 + HOUR - 1));
        assert!(past.may_try("a", 1000 + HOUR));
        past.fail("a", "why", true, 1000);
        assert!(!past.may_try("a", 1000 + 6 * HOUR - 1));
        assert!(past.may_try("a", 1000 + 6 * HOUR));
        past.fail("a", "why", true, 1000);
        assert!(!past.may_try("a", 1000 + 1000 * HOUR));
        assert!(past.may_try("b", 1000), "other sources may well work");
        past.fail("b", "why", true, 1000);
        assert_eq!(past.failed.as_ref().unwrap().tries, 1);
        for _ in 0..5 {
            past.fail("b", "disk full", false, 1000);
        }
        assert!(past.may_try("b", 1000 + HOUR));
    }

    #[test]
    fn versions_and_builds_only_go_up() {
        assert_eq!(choose_version("v3.8.0-31-gabc", None), "3.8.0");
        assert_eq!(choose_version("v3.8.0", Some("1.0.0")), "3.8.0");
        assert_eq!(choose_version("v3.9.1", Some("3.10.0")), "3.10.0");
        assert_eq!(choose_version("v3.7.0-main.483834", None), "3.7.0");
        for odd in ["b7d47e7b", "", "1234567"] {
            assert_eq!(choose_version(odd, None), "1.0.0");
        }
        assert_eq!(choose_version("b7d47e7b", Some("3.8.0")), "3.8.0");
        assert_eq!(choose_build(600, None), 10);
        assert_eq!(choose_build(600, Some(9)), 10);
        assert_eq!(choose_build(600, Some(10)), 11);
    }

    #[test]
    fn only_the_files_the_app_imports_count() {
        let files: HashMap<&str, &str> = [
            "apps/mobile/App.tsx", "apps/web/src/lib/a.ts", "apps/web/src/lib/b/index.ts",
            "apps/web/src/lib/unused.ts", "apps/web/public/looks/x.png",
        ]
        .map(|path| (path, "blob"))
        .into();
        let imports = "sha:apps/mobile/App.tsx:from \"../web/src/lib/a\"\n\
            sha:apps/mobile/App.tsx:require(\"../web/public/looks/x.png\"\n\
            sha:apps/mobile/App.tsx:from \"react\"\n\
            sha:apps/web/src/lib/a.ts:from './b'\n";
        let used = reachable(&files, vec!["apps/mobile/App.tsx"], imports).unwrap();
        assert_eq!(used.len(), 4);
        assert!(!used.contains("apps/web/src/lib/unused.ts"));
        let lost = format!("{imports}sha:apps/web/src/lib/a.ts:from \"./gone\"\n");
        assert_eq!(reachable(&files, vec!["apps/mobile/App.tsx"], &lost), None);
    }

    /// A server with a small repository whose build scripts only pretend.
    struct Server {
        home: Home,
    }

    impl Server {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("mint-apps-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let server = Self { home: Home { root } };
            server.home.ensure_layout().unwrap();
            std::fs::create_dir_all(server.home.src()).unwrap();
            server.git(&["init", "-q"]);
            for (key, value) in [("user.name", "Mint test"), ("user.email", "mint-test@example.invalid")] {
                server.git(&["config", key, value]);
            }
            let build = |ending: &str, sign: &str| {
                format!(
                    "set -e\n[ \"$1\" = --out ]\n\
                     out=\"$2/mint-$MINT_APP_VERSION-$MINT_APP_BUILD{ending}\"\necho \"$MINT_APP_RELEASE\" > \"$out\"\n{sign}"
                )
            };
            server.write("apps/mobile/build-apk.sh", &build(".apk", "mkdir -p apps/mobile/android/app/build\n"));
            server.write("apps/desktop/build.sh", &build(".exe", "echo signature > \"$out.sig\"\n"));
            server.write("apps/mobile/app.json", "{}");
            server.write("apps/mobile/App.tsx", "import { a } from \"../web/src/lib/a\";\n");
            server.write("apps/web/src/lib/a.ts", "export const a = 1;\n");
            server.write("apps/web/src/lib/other.ts", "export const b = 1;\n");
            server.write("package.json", "{}");
            // That is what the script below reads, and the real ones do so too.
            server.write("apps/mobile/scripts/icons.mjs", "createRequire(new URL(\"../../../package.json\", import.meta.url));\n");
            for lock in ["", "apps/mobile/", "apps/desktop/"] {
                server.write(&format!("{lock}package-lock.json"), "{}");
            }
            // Counts how often packages are installed.
            let tools = server.home.join("fake-node");
            std::fs::create_dir_all(&tools).unwrap();
            for tool in ["node", "npm"] {
                let path = tools.join(tool);
                let count = server.home.join("installs").display().to_string();
                std::fs::write(&path, format!("#!/bin/sh\nmkdir -p node_modules\necho x >> '{count}'\n")).unwrap();
                paths::set_mode(&path, 0o755).unwrap();
            }
            let mut settings = Settings::default();
            settings.updates.android_app = true;
            settings.updates.windows_app = true;
            settings.tools.node_bin = tools.display().to_string();
            settings.save(&server.home).unwrap();
            server
        }

        fn git(&self, args: &[&str]) -> String {
            proc::capture(Command::new("git").arg("-C").arg(self.home.src()).args(args)).unwrap()
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.home.src().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        /// Commits everything and makes the server run it.
        fn release(&self, describe: &str) -> ReleaseInfo {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--allow-empty", "-m", "change"]);
            let info = ReleaseInfo { sha: self.git(&["rev-parse", "HEAD"]), describe: describe.into(), ..Default::default() };
            self.run(&info);
            info
        }

        fn run(&self, info: &ReleaseInfo) {
            let dir = self.home.releases().join(&info.sha);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("release.json"), serde_json::to_string(info).unwrap()).unwrap();
            paths::switch_symlink(&self.home.current(), &dir).unwrap();
        }

        fn needed(&self, app: App) -> Option<(ReleaseInfo, String)> {
            let ctx = Ctx::load(&self.home).unwrap();
            let past = State::load(&self.home).past(app).clone();
            Watch::default().needed(&ctx, app, &past).unwrap()
        }

        /// Builds what is needed, without asking this computer for memory, disk space or Android tools.
        fn make(&self, app: App) -> Result<Built, Trouble> {
            let (release, sources) = self.needed(app).expect("something to build");
            self.make_from(app, &release, sources)
        }

        fn make_from(&self, app: App, release: &ReleaseInfo, sources: String) -> Result<Built, Trouble> {
            let ctx = Ctx::load(&self.home).unwrap();
            let job = Job { tools: android::Tools::default(), ..Job::new(&ctx, app, true, &Reporter::Quiet) };
            let result = job.make(release, sources.clone());
            let mut state = State::load(&self.home);
            match &result {
                Ok(built) => state.past_mut(app).built = Some(built.clone()),
                Err(Trouble::Failed { why, counts }) => state.past_mut(app).fail(&sources, why, *counts, now()),
                Err(Trouble::Overtaken) => {}
            }
            state.save(&self.home).unwrap();
            result
        }

        fn look(&self) -> Vec<Status> {
            Watch::default().look(&Ctx::load(&self.home).unwrap())
        }

        fn installs(&self) -> usize {
            std::fs::read_to_string(self.home.join("installs")).unwrap_or_default().lines().count()
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.home.root);
        }
    }

    #[test]
    fn apps_follow_the_server_and_stay_when_it_goes_back() {
        let server = Server::new("follow");
        let states = || server.look().into_iter().map(|s| s.state).collect::<Vec<_>>();
        let old = server.release("v3.7.0");
        assert_eq!(states(), ["waiting", "waiting"]);
        let android = server.make(App::Android).unwrap();
        let windows = server.make(App::Windows).unwrap();
        assert_eq!(android.version, "3.7.0");
        assert!(windows.build > android.build, "no number is used twice");
        let exe = server.home.phone_app().join(format!("mint-3.7.0-{}.exe", windows.build));
        assert!(exe.is_file() && beside(&exe, ".sig").is_file());
        assert_eq!(states(), ["current", "current"]);
        assert_eq!(server.installs(), 2);

        // Nothing in these ends up in the app.
        server.write("docs/a.md", "x");
        server.write("apps/mobile/README.md", "x");
        server.write("apps/mobile/tests/a.ts", "x");
        server.write("apps/web/src/lib/other.ts", "x");
        server.write("services/a.rs", "x");
        server.write("package.json", "{\"scripts\":{\"new\":\"true\"}}");
        server.release("v3.7.0-1-gabc");
        assert_eq!(states(), ["current", "current"]);

        server.write("apps/web/src/lib/a.ts", "export const a = 2;\n");
        let new = server.release("v3.8.0");
        let (release, sources) = server.needed(App::Android).unwrap();
        server.run(&old);
        assert_eq!(server.make_from(App::Android, &release, sources), Err(Trouble::Overtaken));
        server.run(&new);
        assert_eq!(server.make(App::Android).unwrap().version, "3.8.0");
        assert_eq!(server.installs(), 2, "what is there is used again");
        // A power cut during a checkout leaves this behind.
        std::fs::write(server.home.src().join(".git/worktrees/apps/index.lock"), "").unwrap();
        server.write("apps/mobile/App.tsx", "import { a } from \"../web/src/lib/a\"; a;\n");
        let new = server.release("v3.8.0");
        server.make(App::Android).unwrap();
        server.run(&old);
        assert_eq!(server.needed(App::Android), None, "newer than the server now");

        // Only two apps are kept.
        server.run(&new);
        server.write("apps/mobile/app.json", "{ }");
        server.release("v3.8.0-1-gabc");
        let last = server.make(App::Android).unwrap();
        let builds: Vec<u64> = offered(&server.home, App::Android).iter().map(|file| file.build).collect();
        assert_eq!((builds.len(), builds[0]), (2, last.build));
        std::fs::remove_file(&offered(&server.home, App::Android)[0].path).unwrap();
        assert!(server.needed(App::Android).is_some(), "someone deleted it");
    }

    #[test]
    fn a_build_that_fails_offers_nothing() {
        let server = Server::new("broken");
        server.write("apps/desktop/build.sh", "exit 1\n");
        server.release("v3.8.0");
        assert!(server.make(App::Windows).is_err());
        assert_eq!(server.look()[1].why.as_deref(), Some("The Windows app could not be built."));
        assert!(offered(&server.home, App::Windows).is_empty());
    }

    #[test]
    fn without_android_tools_the_reason_says_what_to_run() {
        let server = Server::new("tools");
        let ctx = Ctx::load(&server.home).unwrap();
        let job = |app| Job { tools: android::Tools::default(), ..Job::new(&ctx, app, true, &Reporter::Quiet) };
        // Not counted as a failed build, so it goes on once the tools are there.
        let why = android::Tools::default().missing().unwrap();
        assert_eq!(job(App::Android).room(), Err(soon(why)));
        assert_ne!(job(App::Windows).room(), Err(soon(why)));
    }

    #[test]
    fn a_job_that_died_is_a_failure_unless_the_computer_went_off() {
        let server = Server::new("dead");
        server.release("v3.8.0");
        let (_, sources) = server.needed(App::Android).unwrap();
        let leave = |boot: Option<String>, by_hand: bool| {
            let building = Some(Building { app: App::Android, sources: sources.clone(), boot, by_hand });
            State { building, ..Default::default() }.save(&server.home).unwrap();
        };
        leave(Some("another boot".into()), false);
        assert_eq!(server.look()[0].state, "waiting");
        leave(proc::boot_id(), true);
        assert_eq!(server.look()[0].state, "waiting");
        leave(proc::boot_id(), false);
        {
            let _job = proc::try_lock(&server.home.apps_lock()).unwrap().unwrap();
            assert_eq!(server.look()[0].state, "building");
        }
        let status = &server.look()[0];
        assert_eq!((status.state.as_str(), status.why.as_deref()), ("failed", Some(CUT_SHORT)));
        assert_eq!(State::load(&server.home).building, None);
    }
}
