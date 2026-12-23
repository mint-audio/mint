//! TUI state and key handling (rendering lives in `ui.rs`).

use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::apps;
use crate::builder::{self, ReleaseInfo};
use crate::config::{self, Mode, Settings};
use crate::deps::{self, DepStatus, Distro, Toolset};
use crate::github::{self, AuthState, RepoAccess};
use crate::health::{self, Health};
use crate::paths::Home;
use crate::report::Reporter;
use crate::services::{Ctx, Status, Svc, ORDER};
use crate::systemd;
use crate::update::{self, UpdateInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Dashboard,
    Logs,
    Updates,
    Settings,
    Account,
    Doctor,
    Plugins,
}

pub const TABS: [Tab; 7] = [
    Tab::Dashboard,
    Tab::Logs,
    Tab::Updates,
    Tab::Settings,
    Tab::Account,
    Tab::Doctor,
    Tab::Plugins,
];

impl Tab {
    pub fn title(self) -> &'static str {
        match self {
            Tab::Dashboard => "Dashboard",
            Tab::Logs => "Logs",
            Tab::Updates => "Updates",
            Tab::Settings => "Settings",
            Tab::Account => "Accounts",
            Tab::Doctor => "Doctor",
            Tab::Plugins => "Plugins",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub statuses: Vec<Status>,
    pub release: Option<ReleaseInfo>,
    pub public_url: String,
    pub other_urls: Vec<String>,
    pub mode: Mode,
    pub admin_email: String,
    pub admin_file: String,
    pub boot_service: Option<String>,
    /// What the supervisor last said about the apps it builds.
    pub apps: Vec<apps::Status>,
    pub plugins: super::plugins::Lists,
}

impl Snapshot {
    pub fn collect(home: &Home) -> anyhow::Result<Self> {
        let ctx = Ctx::load(home)?;
        let mut urls = ctx.settings.allowed_origins();
        let public_url = if urls.is_empty() {
            String::new()
        } else {
            urls.remove(0)
        };
        let apps = if health::watched(home) { Health::load(home).apps } else { Vec::new() };
        Ok(Self {
            apps,
            plugins: super::plugins::Lists::read(&ctx),
            statuses: ctx.statuses(),
            release: update::current_info(home),
            public_url,
            other_urls: urls,
            mode: ctx.settings.mode(),
            admin_email: ctx.settings.admin.email.clone(),
            admin_file: home.admin_password_file().display().to_string(),
            boot_service: systemd::installed_scope(home).map(|scope| {
                format!(
                    "{} ({})",
                    systemd::unit_name(home),
                    if scope == systemd::Scope::System {
                        "system"
                    } else {
                        "user"
                    }
                )
            }),
        })
    }
}

pub enum Event {
    Snapshot(Box<Snapshot>),
    Auth(AuthState, Option<RepoAccess>),
    Update(UpdateInfo),
    Deps(Vec<DepStatus>, Vec<deps::Step>, Distro),
    Password(String),
    /// Something to agree to on the Plugins tab.
    Question(Box<super::plugins::Question>),
    JobDone(Result<String, String>),
}

pub struct Job {
    pub title: String,
    pub lines: Vec<String>,
    pub running: bool,
    pub result: Option<Result<String, String>>,
    pub started: Instant,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Suspend {
    Login,
    Logout,
    /// `login` or `logout` at the plugin with this id.
    PluginAccount(String, &'static str),
    AssistantLogin,
    AssistantLogout,
    BillingLogin,
    BillingLogout,
    Install(Vec<deps::Step>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    ApplyUpdate,
    Rollback(update::Rollback),
    InstallDeps,
    StopAll,
    SaveRestart,
}

impl Confirm {
    pub fn question(&self) -> String {
        match self {
            Confirm::Rollback(plan) => return plan.question(builder::now()),
            Confirm::ApplyUpdate => {
                "Build and switch to the new version now? Services restart briefly."
            }
            Confirm::InstallDeps => "Run the install commands shown (uses sudo)?",
            Confirm::StopAll => "Stop every Mint service?",
            Confirm::SaveRestart => "Settings saved. Restart services now to apply them?",
        }
        .into()
    }
}

#[derive(Clone, Copy)]
pub enum FieldKind {
    Text,
    Choice(&'static [&'static str]),
    Bool,
}

pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: FieldKind,
}

pub const FIELDS: &[Field] = &[
    Field { key: "server.bind", label: "Listen address", help: "0.0.0.0 = whole LAN, 127.0.0.1 = this machine only", kind: FieldKind::Text },
    Field { key: "server.port", label: "Web port (LAN)", help: "HTTP port browsers use in LAN mode", kind: FieldKind::Text },
    Field { key: "server.public_url", label: "Public URL (LAN)", help: "Empty = auto http://<lan-ip>:<port>; set when behind your own proxy", kind: FieldKind::Text },
    Field { key: "server.domain", label: "Domain (HTTPS)", help: "e.g. music.example.com → Caddy gets certificates on ports 80/443; empty = LAN mode", kind: FieldKind::Text },
    Field { key: "server.support_email", label: "Support email", help: "Where people who need help can write to; shown on the support page. Empty = not shown", kind: FieldKind::Text },
    Field { key: "server.discord_app", label: "Discord application", help: "Lets members show what they play on Discord, from the Windows app: the Application ID of an application you make at discord.com/developers/applications. Empty = off", kind: FieldKind::Text },
    Field { key: "admin.email", label: "Admin email", help: "First admin account (created on first start only)", kind: FieldKind::Text },
    Field { key: "admin.name", label: "Admin name", help: "First admin display name", kind: FieldKind::Text },
    Field { key: "music.library_dir", label: "Music library", help: "Existing music folder to index (absolute); empty = <home>/data/music/library", kind: FieldKind::Text },
    Field { key: "features.imports", label: "Imports", help: "Let members request songs that aren't in the library, and import playlists. Needs a plugin that finds and downloads songs", kind: FieldKind::Bool },
    Field { key: "features.music_videos", label: "Music videos", help: "Let listeners switch a song to its video. Uses about 50-100 MB each; turning it off deletes them. Needs Imports and a plugin that has videos", kind: FieldKind::Bool },
    Field { key: "features.other_apps", label: "Other music apps", help: "Let listeners connect Subsonic apps such as Symfonium or Feishin, each with its own password", kind: FieldKind::Bool },
    Field { key: "features.plugins", label: "Plugins", help: "Music from other services, through plugins: the ones here under Plugins that bring music, and web addresses added under Admin portal, Plugins", kind: FieldKind::Bool },
    Field { key: "features.game_textures", label: "Game textures", help: "auto = the Blocks theme uses the pictures of the Minecraft installed on this computer, for signed-in members; or the path of its .minecraft folder; empty = off", kind: FieldKind::Text },
    Field { key: "features.lyrics_providers", label: "Lyrics providers", help: "Comma list of catalog,lrclib,lyricsovh,musixmatch; empty = default; off = disabled", kind: FieldKind::Text },
    Field { key: "features.translate_url", label: "Lyrics translation", help: "Address of your LibreTranslate server, e.g. http://127.0.0.1:5000; empty = no translations", kind: FieldKind::Text },
    Field { key: "features.analysis_concurrency", label: "Analysis workers", help: "Parallel audio analysis jobs (1-4)", kind: FieldKind::Text },
    Field { key: "assistant.url", label: "Assistant service", help: "Address of an OpenAI-compatible AI service, e.g. https://api.openai.com/v1. Easier: Accounts, key a. Empty = no assistant", kind: FieldKind::Text },
    Field { key: "assistant.model", label: "Assistant model", help: "A model of that service that supports tools; empty = no assistant", kind: FieldKind::Text },
    Field { key: "assistant.daily_messages", label: "Messages a day", help: "The most messages one member may send the assistant a day (1-10000)", kind: FieldKind::Text },
    Field { key: "billing.enabled", label: "Sell memberships", help: "Plans, payments with Stripe and a sales page. Off by default. With a Stripe test key you can try everything; a live key needs Imports off, because you may only sell music you have the rights to. Easier: Accounts, key b", kind: FieldKind::Bool },
    Field { key: "updates.channel", label: "Update channel", help: "develop = latest development, main = stable branch, release = newest GitHub Release", kind: FieldKind::Choice(&["develop", "main", "release"]) },
    Field { key: "updates.auto_update", label: "Auto update", help: "off, notify (check only) or apply (install at the quiet hour; needs `mint service install`)", kind: FieldKind::Choice(&["off", "notify", "apply"]) },
    Field { key: "updates.check_interval_hours", label: "Check every (h)", help: "Hours between automatic update checks (1-168)", kind: FieldKind::Text },
    Field { key: "updates.quiet_hour", label: "Quiet hour", help: "Local hour (0-23) for the nightly backup and automatic updates", kind: FieldKind::Text },
    Field { key: "updates.android_app", label: "Android app", help: "Build the Android app from each update and offer it to phones. Needs the Android tools and 12 GB of disk space", kind: FieldKind::Bool },
    Field { key: "updates.windows_app", label: "Windows app", help: "Build the Windows app from each update and offer it to computers. Needs 3 GB of disk space", kind: FieldKind::Bool },
    Field { key: "backups.copy_to", label: "Second backup folder", help: "Existing folder, best on another drive, that also gets every nightly backup and the downloaded music; empty = none", kind: FieldKind::Text },
    Field { key: "ports.postgres", label: "Port: PostgreSQL", help: "Internal loopback port", kind: FieldKind::Text },
    Field { key: "ports.redis", label: "Port: Redis", help: "Internal loopback port", kind: FieldKind::Text },
    Field { key: "ports.media", label: "Port: media", help: "Internal loopback port", kind: FieldKind::Text },
    Field { key: "ports.api", label: "Port: API", help: "Internal loopback port (behind Caddy)", kind: FieldKind::Text },
    Field { key: "ports.realtime", label: "Port: realtime", help: "Internal loopback port", kind: FieldKind::Text },
    Field { key: "ports.catalog", label: "Port: catalog", help: "Internal loopback port", kind: FieldKind::Text },
];

pub fn field_value(settings: &Settings, key: &str) -> String {
    let Ok(root) = toml::Value::try_from(settings) else {
        return String::new();
    };
    let (section, field) = key.split_once('.').unwrap_or((key, ""));
    match root.get(section).and_then(|s| s.get(field)) {
        Some(toml::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

pub struct SettingsForm {
    pub draft: Settings,
    pub selected: usize,
    pub editing: Option<String>,
    pub error: Option<String>,
    pub dirty: bool,
}

pub struct LogView {
    pub service: usize,
    pub scroll: usize,
    pub follow: bool,
    pub filter: String,
    pub editing_filter: bool,
    pub lines: Vec<String>,
    pub loaded: Option<Instant>,
}

const LOG_NAMES: [&str; 8] = [
    "mintd",
    "media",
    "postgres",
    "redis",
    "caddy",
    "cloudflared",
    "build",
    "apps",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WizardStep {
    Welcome,
    Github,
    Mode,
    Port,
    Deps,
    Stem,
    Confirm,
    Building,
    Done,
}

pub struct Wizard {
    pub step: WizardStep,
    pub draft: Settings,
    pub domain_mode: bool,
    pub input: String,
    pub error: Option<String>,
    /// Begin with the Free music plugin.
    pub starter: bool,
    /// The address of Stem to connect with, or nothing.
    pub stem: String,
}

pub struct App {
    pub home: Home,
    pub tab: Tab,
    pub wizard: Option<Wizard>,
    pub snapshot: Option<Snapshot>,
    pub auth: Option<AuthState>,
    pub repo: Option<RepoAccess>,
    pub update: Option<UpdateInfo>,
    pub checking_update: bool,
    pub deps: Vec<DepStatus>,
    pub deps_plan: Vec<deps::Step>,
    pub distro: Option<Distro>,
    pub job: Option<Job>,
    worker: Option<std::thread::JoinHandle<()>>,
    pub selected: usize,
    pub logs: LogView,
    pub settings: SettingsForm,
    pub confirm: Option<Confirm>,
    pub suspend: Option<Suspend>,
    pub message: Option<(String, Instant)>,
    pub password: Option<String>,
    pub quit: bool,
    pub tx: Sender<Event>,
    rx: Receiver<Event>,
    line_tx: Sender<String>,
    line_rx: Receiver<String>,
    last_update_check: Option<Instant>,
    last_auth_check: Option<Instant>,
    pub plugins: super::plugins::Page,
    /// Which plugin's account, of those on the Accounts page.
    account: usize,
}

/// Keeps a connection with Stem that was made elsewhere meanwhile. Returns what to say if Stem knows another address.
fn save_form(draft: &mut Settings, home: &Home) -> anyhow::Result<Option<String>> {
    let before = Settings::load_or_default(home)?;
    draft.stem = before.stem.clone();
    draft.save(home)?;
    Ok(crate::stem::after_moving(&before.public_origin(), draft))
}

fn start_all(home: &Home, reporter: &Reporter, tx: &Sender<Event>) -> anyhow::Result<String> {
    if let Some(password) = crate::start(home, false, reporter)? {
        let _ = tx.send(Event::Password(password));
    }
    Ok("All services are up".into())
}

impl App {
    pub fn new(home: Home) -> Self {
        let (tx, rx) = channel();
        let (line_tx, line_rx) = channel();
        let existing = Settings::load(&home).ok().flatten();
        let draft = existing
            .clone()
            .unwrap_or_else(|| Settings::initial().unwrap_or_default());
        let wizard = existing.is_none().then(|| Wizard {
            step: WizardStep::Welcome,
            draft: draft.clone(),
            domain_mode: false,
            input: String::new(),
            error: None,
            starter: true,
            stem: std::env::var(crate::stem::ADDRESS_VARIABLE).unwrap_or_default(),
        });
        Self {
            update: update::load_state(&home),
            home,
            tab: Tab::Dashboard,
            wizard,
            snapshot: None,
            auth: None,
            repo: None,
            checking_update: false,
            deps: Vec::new(),
            deps_plan: Vec::new(),
            distro: None,
            job: None,
            worker: None,
            selected: 0,
            logs: LogView {
                service: 0,
                scroll: 0,
                follow: true,
                filter: String::new(),
                editing_filter: false,
                lines: Vec::new(),
                loaded: None,
            },
            settings: SettingsForm {
                draft,
                selected: 0,
                editing: None,
                error: None,
                dirty: false,
            },
            confirm: None,
            suspend: None,
            message: None,
            password: None,
            quit: false,
            tx,
            rx,
            line_tx,
            line_rx,
            last_update_check: None,
            last_auth_check: None,
            plugins: super::plugins::Page::default(),
            account: 0,
        }
    }

    pub fn auth_needed(&self) -> bool {
        matches!(self.repo, Some(RepoAccess::AuthNeeded(_)))
            || self.update.as_ref().is_some_and(|u| u.auth_needed)
    }

    pub fn flash(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), Instant::now()));
    }

    pub fn job_running(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.running)
    }

    // ----- background work --------------------------------------------------------

    pub fn start_background(&mut self) {
        let home = self.home.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || loop {
            if let Ok(snapshot) = Snapshot::collect(&home) {
                if tx.send(Event::Snapshot(Box::new(snapshot))).is_err() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        });
        self.refresh_auth();
        self.refresh_deps();
    }

    pub fn refresh_auth(&mut self) {
        self.last_auth_check = Some(Instant::now());
        let home = self.home.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let settings = Settings::load_or_default(&home).unwrap_or_default();
            let tools = Toolset::resolve(&home, &settings);
            let state = github::auth_state(tools.gh.as_deref());
            let repo = tools.git.as_deref().map(|git| github::access(git, tools.gh.as_deref(), settings.github.repo.trim()));
            let _ = tx.send(Event::Auth(state, repo));
        });
    }

    pub fn refresh_deps(&mut self) {
        let home = self.home.clone();
        let tx = self.tx.clone();
        let settings = self.wizard.as_ref().map(|w| w.draft.clone());
        std::thread::spawn(move || {
            let settings =
                settings.unwrap_or_else(|| Settings::load_or_default(&home).unwrap_or_default());
            let tools = Toolset::resolve(&home, &settings);
            let statuses = deps::check(&tools, &settings);
            let distro = deps::detect_distro();
            let plan = deps::install_plan(distro, &deps::missing(&statuses, true), &home);
            let _ = tx.send(Event::Deps(statuses, plan, distro));
        });
    }

    pub fn check_updates(&mut self) {
        if self.checking_update {
            return;
        }
        self.checking_update = true;
        self.last_update_check = Some(Instant::now());
        let home = self.home.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let info = match Ctx::load(&home) {
                Ok(ctx) => {
                    let _ = update::check(&ctx, &Reporter::Quiet);
                    update::load_state(&home).unwrap_or_default()
                }
                Err(error) => UpdateInfo {
                    error: Some(error.to_string()),
                    ..Default::default()
                },
            };
            let _ = tx.send(Event::Update(info));
        });
    }

    pub(super) fn run_job<F>(&mut self, title: &str, work: F)
    where
        F: FnOnce(&Home, &Reporter, &Sender<Event>) -> anyhow::Result<String> + Send + 'static,
    {
        if self.job_running() {
            self.flash("Another task is running; wait for it to finish");
            return;
        }
        self.job = Some(Job {
            title: title.to_string(),
            lines: Vec::new(),
            running: true,
            result: None,
            started: Instant::now(),
        });
        let home = self.home.clone();
        let tx = self.tx.clone();
        let reporter = Reporter::Channel(self.line_tx.clone());
        self.worker = Some(std::thread::spawn(move || {
            let result = work(&home, &reporter, &tx).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Event::JobDone(result));
        }));
    }

    pub fn job_start(&mut self, svc: Option<Svc>) {
        match svc {
            None => self.run_job("Start all services", start_all),
            Some(svc) => self.run_job(
                &format!("Start {}", svc.name()),
                move |home, reporter, _| {
                    let _lock = crate::proc::lock(&home.run_lock(), "start")?;
                    Ctx::load(home)?.start_many(&[svc], reporter)?;
                    Ok(format!("{} is up", svc.name()))
                },
            ),
        }
    }

    pub fn job_stop(&mut self, svc: Option<Svc>) {
        let title = svc
            .map(|s| format!("Stop {}", s.name()))
            .unwrap_or_else(|| "Stop all services".into());
        self.run_job(&title, move |home, reporter, _| {
            crate::stop_services(home, svc, reporter)?;
            Ok("Stopped".into())
        });
    }

    pub fn job_restart(&mut self, svc: Option<Svc>) {
        let title = svc
            .map(|s| format!("Restart {}", s.name()))
            .unwrap_or_else(|| "Restart all services".into());
        self.run_job(&title, move |home, reporter, _| {
            crate::restart_services(home, svc, reporter)?;
            Ok("Restarted".into())
        });
    }

    pub fn job_update(&mut self) {
        self.run_job("Update", |home, reporter, tx| {
            let _lock = crate::proc::lock(&home.run_lock(), "update")?;
            let ctx = Ctx::load(home)?;
            let outcome = update::apply(&ctx, reporter);
            if let Some(info) = update::load_state(home) {
                let _ = tx.send(Event::Update(info));
            }
            let outcome = outcome?;
            if let Some(text) = apps::after_update(home) {
                reporter.line(text);
            }
            Ok(match outcome {
                update::Outcome::AlreadyCurrent => "Already up to date".into(),
                update::Outcome::Installed(to) => format!("Installed {}", to.display()),
                update::Outcome::Updated { to, .. } => format!("Updated to {}", to.display()),
                update::Outcome::RolledBack { error, .. } => {
                    anyhow::bail!("update failed and was rolled back: {error}")
                }
            })
        });
    }

    pub fn job_rollback(&mut self, plan: update::Rollback) {
        self.run_job("Roll back", move |home, reporter, _| {
            let _lock = crate::proc::lock(&home.run_lock(), "rollback")?;
            let saved = update::rollback(&Ctx::load(home)?, &plan, reporter)?;
            if let Some(saved) = saved {
                reporter.line(format!("The data from just before is in {}", saved.display()));
            }
            Ok("Rolled back. Roll back again to return to the newer release and its data".into())
        });
    }

    /// Drains background events; returns true when something changed.
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        while let Ok(line) = self.line_rx.try_recv() {
            if let Some(job) = &mut self.job {
                job.lines.push(line);
                if job.lines.len() > 5000 {
                    job.lines.drain(..1000);
                }
            }
            changed = true;
        }
        while let Ok(event) = self.rx.try_recv() {
            changed = true;
            self.apply_event(event);
        }
        changed |= self.tick();
        changed
    }

    pub fn apply_event(&mut self, event: Event) {
        match event {
            Event::Snapshot(snapshot) => self.snapshot = Some(*snapshot),
            Event::Auth(state, repo) => {
                self.auth = Some(state);
                self.repo = repo;
            }
            Event::Update(info) => {
                self.checking_update = false;
                self.update = Some(info);
            }
            Event::Deps(statuses, plan, distro) => {
                self.deps = statuses;
                self.deps_plan = plan;
                self.distro = Some(distro);
            }
            Event::Password(password) => self.password = Some(password),
            Event::Question(question) => {
                self.plugins.question = Some(*question);
                if self.tab != Tab::Plugins {
                    self.flash("There is a question for you under Plugins");
                }
            }
            Event::JobDone(result) => {
                if let Some(job) = &mut self.job {
                    job.running = false;
                    match &result {
                        Ok(text) => job.lines.push(format!("✔ {text}")),
                        Err(text) => job.lines.push(format!("✘ {text}")),
                    }
                    job.result = Some(result.clone());
                }
                if let Some(wizard) = &mut self.wizard {
                    if wizard.step == WizardStep::Building {
                        match result {
                            Ok(_) => wizard.step = WizardStep::Done,
                            Err(error) => wizard.error = Some(error),
                        }
                    }
                }
                if let Ok(settings) = Settings::load_or_default(&self.home) {
                    if !self.settings.dirty {
                        self.settings.draft = settings;
                    }
                }
            }
        }
    }

    fn tick(&mut self) -> bool {
        let mut changed = false;
        if self
            .message
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(6))
        {
            self.message = None;
            changed = true;
        }
        if self.tab == Tab::Logs
            && self
                .logs
                .loaded
                .is_none_or(|at| at.elapsed() > Duration::from_millis(800))
        {
            self.reload_logs();
            changed = true;
        }
        let interval = Duration::from_secs(
            3600 * u64::from(self.settings.draft.updates.check_interval_hours.max(1)),
        );
        let due = match self.last_update_check {
            None => self
                .update
                .as_ref()
                .is_none_or(|u| builder::now().saturating_sub(u.checked_at) > interval.as_secs()),
            Some(at) => at.elapsed() > interval,
        };
        if due
            && self.wizard.is_none()
            && !self.job_running()
            && matches!(self.repo, Some(RepoAccess::Ok { .. }))
        {
            self.check_updates();
        }
        if self
            .last_auth_check
            .is_some_and(|at| at.elapsed() > Duration::from_secs(600))
        {
            self.refresh_auth();
        }
        changed
    }

    pub fn reload_logs(&mut self) {
        let name = self.log_names().get(self.logs.service).copied().unwrap_or(LOG_NAMES[0]);
        self.logs.lines = crate::proc::tail_file(&self.home.log(name), 3000);
        self.logs.loaded = Some(Instant::now());
    }

    pub fn filtered_logs(&self) -> Vec<&String> {
        let filter = self.logs.filter.to_ascii_lowercase();
        self.logs
            .lines
            .iter()
            .filter(|line| filter.is_empty() || line.to_ascii_lowercase().contains(&filter))
            .collect()
    }

    // ----- keys --------------------------------------------------------------------

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.request_quit();
            return;
        }
        if let Some(confirm) = self.confirm.clone() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.confirm = None;
                    self.confirmed(confirm);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => self.confirm = None,
                _ => {}
            }
            return;
        }
        if self.wizard.is_some() {
            self.wizard_key(key);
            return;
        }
        if self.tab == Tab::Plugins && self.plugins.question.is_some() {
            self.plugins_answer(key);
            return;
        }
        if self.text_input_active() {
            match self.tab {
                Tab::Settings => self.settings_key(key),
                Tab::Logs => self.logs_key(key),
                Tab::Plugins => self.plugins_key(key),
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('q') => {
                self.request_quit();
                return;
            }
            KeyCode::Char('L') => {
                self.suspend = Some(Suspend::Login);
                return;
            }
            KeyCode::Tab => {
                self.switch_tab((self.tab_index() + 1) % TABS.len());
                return;
            }
            KeyCode::BackTab => {
                self.switch_tab((self.tab_index() + TABS.len() - 1) % TABS.len());
                return;
            }
            KeyCode::Char(c @ '1'..='8') => {
                self.switch_tab(c as usize - '1' as usize);
                return;
            }
            _ => {}
        }
        match self.tab {
            Tab::Dashboard => self.dashboard_key(key),
            Tab::Logs => self.logs_key(key),
            Tab::Updates => self.updates_key(key),
            Tab::Settings => self.settings_key(key),
            Tab::Account => self.account_key(key),
            Tab::Doctor => self.doctor_key(key),
            Tab::Plugins => self.plugins_key(key),
        }
    }

    pub fn text_input_active(&self) -> bool {
        (self.tab == Tab::Settings && self.settings.editing.is_some())
            || (self.tab == Tab::Logs && self.logs.editing_filter)
            || (self.tab == Tab::Plugins && self.plugins.address.is_some())
    }

    /// Quitting mid-task would abort service orchestration halfway (an update could be
    /// between stopping services and restoring the database), so it waits until it ends.
    fn request_quit(&mut self) {
        match &self.job {
            Some(job) if job.running => {
                let title = job.title.clone();
                self.flash(format!(
                    "Wait: \"{title}\" is still running; quit when it finishes"
                ));
            }
            _ => self.quit = true,
        }
    }

    pub fn may_exit(&self) -> bool {
        self.quit && !self.job_running()
    }

    /// Blocks until the background task finishes (used when the terminal goes away).
    /// The notice is best effort: after an SSH disconnect stderr fails with EIO, and a
    /// panicking print would skip the join and abort the update halfway.
    pub fn wait_for_job(&mut self, notice: &mut dyn std::io::Write) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        if !worker.is_finished() {
            if let Some(job) = &self.job {
                let _ = writeln!(notice, "Waiting for \"{}\" to finish…", job.title);
                let _ = notice.flush();
            }
        }
        let _ = worker.join();
    }

    #[cfg(test)]
    pub fn set_worker(&mut self, worker: std::thread::JoinHandle<()>) {
        self.worker = Some(worker);
    }

    fn tab_index(&self) -> usize {
        TABS.iter().position(|t| *t == self.tab).unwrap_or(0)
    }

    fn switch_tab(&mut self, index: usize) {
        self.tab = TABS[index.min(TABS.len() - 1)];
        if self.tab == Tab::Logs {
            self.reload_logs();
        }
        if self.tab == Tab::Doctor {
            self.refresh_deps();
        }
        if self.tab == Tab::Plugins {
            self.plugins_shown();
        }
    }

    fn confirmed(&mut self, confirm: Confirm) {
        match confirm {
            Confirm::ApplyUpdate => {
                self.tab = Tab::Updates;
                self.job_update();
            }
            Confirm::Rollback(plan) => self.job_rollback(plan),
            Confirm::InstallDeps => self.suspend = Some(Suspend::Install(self.deps_plan.clone())),
            Confirm::StopAll => self.job_stop(None),
            Confirm::SaveRestart => self.job_restart(None),
        }
    }

    /// What the dashboard lists.
    fn services(&self) -> Vec<Svc> {
        match &self.snapshot {
            Some(snapshot) => snapshot.statuses.iter().map(|status| status.svc).collect(),
            None => ORDER.to_vec(),
        }
    }

    /// The logs there are: the fixed ones and one for each plugin.
    pub fn log_names(&self) -> Vec<&'static str> {
        let plugins = self.services().into_iter().filter(|svc| matches!(svc, Svc::Plugin(_)));
        LOG_NAMES.into_iter().chain(plugins.map(Svc::name)).collect()
    }

    fn selected_service(&self) -> Option<Svc> {
        self.selected
            .checked_sub(1)
            .and_then(|i| self.services().get(i).copied())
    }

    fn dashboard_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(self.services().len())
            }
            KeyCode::Char('s') => self.job_start(self.selected_service()),
            KeyCode::Char('S') => match self.selected_service() {
                None => self.confirm = Some(Confirm::StopAll),
                Some(svc) => self.job_stop(Some(svc)),
            },
            KeyCode::Char('r') => self.job_restart(self.selected_service()),
            KeyCode::Char('u') => self.tab = Tab::Updates,
            KeyCode::Char('l') | KeyCode::Enter => {
                if let Some(svc) = self.selected_service() {
                    self.logs.service =
                        self.log_names().iter().position(|n| *n == svc.name()).unwrap_or(0);
                }
                self.switch_tab(1);
            }
            KeyCode::Esc => self.job = self.job.take().filter(|j| j.running),
            _ => {}
        }
    }

    fn logs_key(&mut self, key: KeyEvent) {
        if self.logs.editing_filter {
            match key.code {
                KeyCode::Enter => self.logs.editing_filter = false,
                KeyCode::Esc => {
                    self.logs.editing_filter = false;
                    self.logs.filter.clear();
                }
                KeyCode::Backspace => {
                    self.logs.filter.pop();
                }
                KeyCode::Char(c) => self.logs.filter.push(c),
                _ => {}
            }
            return;
        }
        let page = 15;
        let count = self.log_names().len();
        match key.code {
            KeyCode::Left | KeyCode::Char('[') | KeyCode::Char('h') => {
                self.logs.service = (self.logs.service + count - 1) % count;
                self.logs.scroll = 0;
                self.reload_logs();
            }
            KeyCode::Right | KeyCode::Char(']') | KeyCode::Char('l') => {
                self.logs.service = (self.logs.service + 1) % count;
                self.logs.scroll = 0;
                self.reload_logs();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.logs.follow = false;
                self.logs.scroll += 1;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.logs.scroll = self.logs.scroll.saturating_sub(1)
            }
            KeyCode::PageUp => {
                self.logs.follow = false;
                self.logs.scroll += page;
            }
            KeyCode::PageDown => self.logs.scroll = self.logs.scroll.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => {
                self.logs.follow = false;
                self.logs.scroll = self.logs.lines.len();
            }
            KeyCode::End | KeyCode::Char('G') => self.logs.scroll = 0,
            KeyCode::Char('f') => {
                self.logs.follow = !self.logs.follow;
                if self.logs.follow {
                    self.logs.scroll = 0;
                }
            }
            KeyCode::Char('/') => self.logs.editing_filter = true,
            KeyCode::Esc => self.logs.filter.clear(),
            _ => {}
        }
        if self.logs.scroll == 0 {
            self.logs.follow = true;
        }
    }

    fn updates_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('c') => {
                self.check_updates();
                self.flash("Checking for updates…");
            }
            KeyCode::Char('a') => self.confirm = Some(Confirm::ApplyUpdate),
            KeyCode::Char('b') => {
                match update::Rollback::plan(&self.home) {
                    Ok(plan) => self.confirm = Some(Confirm::Rollback(plan)),
                    Err(_) => self.flash("There is no previous release yet"),
                }
            }
            KeyCode::Char('h') => {
                let next = match self.settings.draft.updates.channel {
                    config::Channel::Develop => "main",
                    config::Channel::Main => "release",
                    config::Channel::Release => "develop",
                };
                self.set_and_save("updates.channel", next);
                self.check_updates();
            }
            _ => {}
        }
    }

    fn set_and_save(&mut self, key: &str, value: &str) {
        let base = Settings::load_or_default(&self.home).unwrap_or_default();
        match config::set_value(&base, key, value).and_then(|s| s.save(&self.home).map(|_| s)) {
            Ok(settings) => {
                self.settings.draft = settings;
                self.settings.dirty = false;
                self.flash(format!("{key} = {value}"));
            }
            Err(error) => self.flash(format!("{error:#}")),
        }
    }

    fn settings_key(&mut self, key: KeyEvent) {
        let form = &mut self.settings;
        let field = &FIELDS[form.selected];
        if let Some(buffer) = &mut form.editing {
            match key.code {
                KeyCode::Enter => {
                    let value = buffer.clone();
                    match config::set_value(&form.draft, field.key, &value) {
                        Ok(updated) => {
                            form.draft = updated;
                            form.dirty = true;
                            form.editing = None;
                            form.error = None;
                        }
                        Err(error) => form.error = Some(format!("{error:#}")),
                    }
                }
                KeyCode::Esc => {
                    form.editing = None;
                    form.error = None;
                }
                KeyCode::Backspace => {
                    buffer.pop();
                }
                KeyCode::Char(c) => buffer.push(c),
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => form.selected = form.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                form.selected = (form.selected + 1).min(FIELDS.len() - 1)
            }
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('e') => match field.kind {
                FieldKind::Text => form.editing = Some(field_value(&form.draft, field.key)),
                FieldKind::Bool => {
                    let current = field_value(&form.draft, field.key) == "true";
                    if let Ok(updated) = config::set_value(
                        &form.draft,
                        field.key,
                        if current { "false" } else { "true" },
                    ) {
                        form.draft = updated;
                        form.dirty = true;
                    }
                }
                FieldKind::Choice(options) => {
                    let current = field_value(&form.draft, field.key);
                    let index = options.iter().position(|o| *o == current).unwrap_or(0);
                    let next = options[(index + 1) % options.len()];
                    match config::set_value(&form.draft, field.key, next) {
                        Ok(updated) => {
                            form.draft = updated;
                            form.dirty = true;
                        }
                        Err(error) => form.error = Some(format!("{error:#}")),
                    }
                }
            },
            KeyCode::Char('w') => match save_form(&mut form.draft, &self.home) {
                Ok(moved) => {
                    form.dirty = false;
                    form.error = moved;
                    self.confirm = Some(Confirm::SaveRestart);
                    self.refresh_deps();
                }
                Err(error) => form.error = Some(format!("{error:#}")),
            },
            KeyCode::Esc if form.dirty => {
                form.draft = Settings::load_or_default(&self.home).unwrap_or_default();
                form.dirty = false;
                form.error = None;
                self.flash("Changes discarded");
            }
            _ => {}
        }
    }

    fn plugin_account(&mut self, what: &'static str) {
        match self.plugin_accounts() {
            (all, at) if at < all.len() => self.suspend = Some(Suspend::PluginAccount(all[at].id.clone(), what)),
            _ => self.flash("None of the plugins here has an account"),
        }
    }

    /// The plugins with an account, and the one that is selected. There can be fewer at any time.
    pub fn plugin_accounts(&self) -> (Vec<crate::plugins::Manifest>, usize) {
        let all = crate::plugins::with_accounts(&self.home);
        let at = self.account.min(all.len().saturating_sub(1));
        (all, at)
    }

    fn account_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('l') => self.suspend = Some(Suspend::Login),
            KeyCode::Char('o') => self.suspend = Some(Suspend::Logout),
            KeyCode::Char('y') => self.plugin_account("login"),
            KeyCode::Char('a') => self.suspend = Some(Suspend::AssistantLogin),
            KeyCode::Char('d') => self.suspend = Some(Suspend::AssistantLogout),
            KeyCode::Char('b') => self.suspend = Some(Suspend::BillingLogin),
            KeyCode::Char('x') => self.suspend = Some(Suspend::BillingLogout),
            KeyCode::Char('u') => self.plugin_account("logout"),
            KeyCode::Up | KeyCode::Char('k') => self.account = self.plugin_accounts().1.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                let (all, at) = self.plugin_accounts();
                self.account = (at + 1).min(all.len().saturating_sub(1));
            }
            KeyCode::Char('c') | KeyCode::Char('r') => {
                self.refresh_auth();
                self.flash("Checking GitHub login…");
            }
            _ => {}
        }
    }

    fn doctor_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('r') | KeyCode::Char('c') => self.refresh_deps(),
            KeyCode::Char('i') => {
                if self.deps_plan.is_empty() {
                    self.flash("Nothing to install");
                } else {
                    self.confirm = Some(Confirm::InstallDeps);
                }
            }
            _ => {}
        }
    }

    /// Called after a suspended action (login, install) returns.
    pub fn resumed(&mut self) {
        // Signing in to an AI service changes the settings on disk.
        if !self.settings.dirty {
            self.settings.draft = Settings::load_or_default(&self.home).unwrap_or_default();
        }
        self.refresh_auth();
        self.refresh_deps();
        if let Some(info) = &mut self.update {
            if info.auth_needed {
                info.auth_needed = false;
                self.last_update_check = None;
                self.update = None;
            }
        }
    }

    // ----- first-run wizard ---------------------------------------------------------

    fn wizard_key(&mut self, key: KeyEvent) {
        let repo_ok = matches!(self.repo, Some(RepoAccess::Ok { .. }))
            || self.home.src().join(".git").exists();
        let required_missing: Vec<String> = deps::missing(&self.deps, false)
            .iter()
            .map(|d| d.label().to_string())
            .collect();
        let deps_loaded = !self.deps.is_empty();
        let job_running = self.job_running();
        let Some(wizard) = self.wizard.as_mut() else {
            return;
        };
        if key.code == KeyCode::Esc && !matches!(wizard.step, WizardStep::Building) {
            wizard.error = None;
            wizard.step = match wizard.step {
                WizardStep::Github => WizardStep::Welcome,
                WizardStep::Mode if repo_ok => WizardStep::Welcome,
                WizardStep::Mode => WizardStep::Github,
                WizardStep::Port => WizardStep::Mode,
                WizardStep::Deps if wizard.domain_mode => WizardStep::Mode,
                WizardStep::Deps => WizardStep::Port,
                WizardStep::Stem => WizardStep::Deps,
                WizardStep::Confirm => WizardStep::Stem,
                other => other,
            };
            return;
        }
        match wizard.step {
            WizardStep::Welcome => match key.code {
                // Mint is public; only a private copy has something to ask here.
                KeyCode::Enter if repo_ok => {
                    wizard.step = WizardStep::Mode;
                    wizard.input = wizard.draft.server.domain.clone();
                }
                KeyCode::Enter => wizard.step = WizardStep::Github,
                KeyCode::Char('q') => self.request_quit(),
                _ => {}
            },
            WizardStep::Github => {
                match key.code {
                    KeyCode::Char('l') | KeyCode::Char('L') => self.suspend = Some(Suspend::Login),
                    KeyCode::Char('r') => self.refresh_auth(),
                    KeyCode::Enter if repo_ok => {
                        wizard.error = None;
                        wizard.step = WizardStep::Mode;
                        wizard.input = wizard.draft.server.domain.clone();
                    }
                    KeyCode::Enter => wizard.error = Some(
                        "Mint can't be downloaded yet. Check the connection and press r, or log in (press l) if this is a private copy."
                            .into(),
                    ),
                    _ => {}
                }
            }
            WizardStep::Mode => match key.code {
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::Up | KeyCode::Down => {
                    wizard.domain_mode = !wizard.domain_mode
                }
                KeyCode::Backspace if wizard.domain_mode => {
                    wizard.input.pop();
                }
                KeyCode::Char(c) if wizard.domain_mode => wizard.input.push(c),
                KeyCode::Enter => {
                    let domain = if wizard.domain_mode {
                        wizard.input.trim().to_string()
                    } else {
                        String::new()
                    };
                    match config::set_value(&wizard.draft, "server.domain", &domain) {
                        Ok(draft) if !wizard.domain_mode || !domain.is_empty() => {
                            wizard.draft = draft;
                            wizard.error = None;
                            if wizard.domain_mode {
                                wizard.step = WizardStep::Deps;
                                self.refresh_deps();
                            } else {
                                wizard.input = wizard.draft.server.port.to_string();
                                wizard.step = WizardStep::Port;
                            }
                        }
                        Ok(_) => {
                            wizard.error = Some("Type your domain, e.g. music.example.com".into())
                        }
                        Err(error) => wizard.error = Some(format!("{error:#}")),
                    }
                }
                _ => {}
            },
            WizardStep::Port => match key.code {
                KeyCode::Backspace => {
                    wizard.input.pop();
                }
                KeyCode::Char(c) if c.is_ascii_digit() => wizard.input.push(c),
                KeyCode::Enter => {
                    match config::set_value(&wizard.draft, "server.port", &wizard.input) {
                        Ok(draft) => {
                            wizard.draft = draft;
                            wizard.error = None;
                            wizard.step = WizardStep::Deps;
                            self.refresh_deps();
                        }
                        Err(error) => wizard.error = Some(format!("{error:#}")),
                    }
                }
                _ => {}
            },
            WizardStep::Deps => {
                match key.code {
                    KeyCode::Char('i') => {
                        if self.deps_plan.is_empty() {
                            wizard.error = Some("No automatic install available; install the missing items manually.".into());
                        } else {
                            self.confirm = Some(Confirm::InstallDeps);
                        }
                    }
                    KeyCode::Char('r') => self.refresh_deps(),
                    KeyCode::Enter if deps_loaded && required_missing.is_empty() => {
                        wizard.error = None;
                        wizard.step = WizardStep::Stem;
                    }
                    KeyCode::Enter => {
                        wizard.error =
                            Some(format!("Still missing: {}", required_missing.join(", ")))
                    }
                    _ => {}
                }
            }
            WizardStep::Stem => match key.code {
                KeyCode::Backspace => {
                    wizard.stem.pop();
                }
                KeyCode::Char(c) => wizard.stem.push(c),
                KeyCode::Enter => {
                    let typed = wizard.stem.trim();
                    match if typed.is_empty() { Ok(()) } else { crate::stem::possible(&wizard.draft.public_origin(), typed) } {
                        Ok(()) => {
                            wizard.error = None;
                            wizard.step = WizardStep::Confirm;
                        }
                        Err(error) => wizard.error = Some(format!("{error:#}")),
                    }
                }
                _ => {}
            },
            WizardStep::Confirm => {
                if key.code == KeyCode::Char('p') {
                    wizard.starter = !wizard.starter;
                }
                if key.code == KeyCode::Enter && !job_running {
                    let mut draft = wizard.draft.clone();
                    // Connected already, if the build failed the last time.
                    draft.stem = Settings::load_or_default(&self.home).unwrap_or_default().stem;
                    let declined = if wizard.starter { Ok(()) } else { crate::starter::decline(&self.home) };
                    if let Err(error) = declined.and_then(|()| draft.save(&self.home)) {
                        wizard.error = Some(format!("{error:#}"));
                        return;
                    }
                    wizard.error = None;
                    wizard.step = WizardStep::Building;
                    self.settings.draft = draft;
                    let stem = wizard.stem.trim().to_owned();
                    self.run_job("Start all services", move |home, reporter, tx| {
                        crate::stem::begin(home, &stem, false, reporter);
                        start_all(home, reporter, tx)
                    });
                }
            }
            WizardStep::Building => {
                if key.code == KeyCode::Enter && !job_running && wizard.error.is_some() {
                    wizard.error = None;
                    wizard.step = WizardStep::Confirm;
                }
                if key.code == KeyCode::Char('q') {
                    self.request_quit();
                }
            }
            WizardStep::Done => {
                if key.code == KeyCode::Enter {
                    self.wizard = None;
                    self.tab = Tab::Dashboard;
                }
            }
        }
    }
}
