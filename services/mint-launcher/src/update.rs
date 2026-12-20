//! Update checks, release builds, switching, health checks, rollback and pruning.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::backup::{self, Loaded};
use crate::builder::{self, ReleaseInfo};
use crate::config::Channel;
use crate::github;
use crate::paths::{self, Home};
use crate::plugins;
use crate::proc;
use crate::report::Reporter;
use crate::services::{self, Ctx, Svc, APP};

pub const KEEP_RELEASES: usize = 3;
const MAX_COMMITS: usize = 60;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct UpdateInfo {
    pub checked_at: u64,
    pub channel: String,
    pub reference: String,
    pub current: Option<String>,
    pub target: String,
    /// `short subject` lines, newest first (empty when unknown).
    pub commits: Vec<String>,
    pub count: usize,
    pub available: bool,
    pub error: Option<String>,
    pub auth_needed: bool,
}

impl UpdateInfo {
    pub fn summary(&self) -> String {
        if let Some(error) = &self.error {
            return format!("update check failed: {error}");
        }
        let short = |s: &str| s.chars().take(7).collect::<String>();
        match (&self.current, self.available) {
            (_, false) => format!("up to date ({} {})", self.reference, short(&self.target)),
            (Some(current), true) if self.count == 0 => format!(
                "Update available: {}..{} (not a fast-forward)",
                short(current),
                short(&self.target)
            ),
            (Some(current), true) => format!(
                "Update available: {}..{}, {} commit{}",
                short(current),
                short(&self.target),
                self.count,
                if self.count == 1 { "" } else { "s" }
            ),
            (None, true) => format!(
                "Ready to install {} {}",
                self.reference,
                short(&self.target)
            ),
        }
    }
}

fn state_file(home: &Home) -> PathBuf {
    home.run().join("update-state.json")
}

pub fn load_state(home: &Home) -> Option<UpdateInfo> {
    let mut info: UpdateInfo =
        serde_json::from_str(&std::fs::read_to_string(state_file(home)).ok()?).ok()?;
    // The release may have changed since the last check (update applied, rollback).
    let installed = current_info(home).map(|r| r.sha);
    if installed != info.current {
        info.available = installed.as_deref() != Some(info.target.as_str());
        if !info.available {
            info.commits.clear();
            info.count = 0;
        }
        info.current = installed;
    }
    Some(info)
}

pub fn save_state(home: &Home, info: &UpdateInfo) {
    if let Ok(json) = serde_json::to_string_pretty(info) {
        let _ = paths::write_private(&state_file(home), json.as_bytes(), 0o600);
    }
}

pub fn current_info(home: &Home) -> Option<ReleaseInfo> {
    builder::read_release(&home.current_release()?)
}

fn auth_error(message: impl AsRef<str>) -> anyhow::Error {
    anyhow!(
        "GitHub login needed: {} — run `mint login`",
        message.as_ref()
    )
}

pub fn is_auth_needed(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains("GitHub login needed") || github::is_auth_error(&text)
}

pub fn git_capture(ctx: &Ctx, args: &[&str]) -> Result<String> {
    let mut cmd = builder::git_cmd(ctx)?;
    cmd.arg("-C").arg(ctx.home.src()).args(args);
    proc::capture(&mut cmd)
}

fn branch_refspec(channel: Channel) -> String {
    let branch = channel.branch();
    format!("+refs/heads/{branch}:refs/remotes/origin/{branch}")
}

/// Ensures `src/` is a clone of the configured repository.
pub fn ensure_src(ctx: &Ctx, reporter: &Reporter) -> Result<()> {
    let src = ctx.home.src();
    if src.join(".git").exists() {
        return Ok(());
    }
    let repo = ctx.settings.github.repo.trim();
    let private = match github::access(builder::git_bin(ctx)?, ctx.tools.gh.as_deref(), repo) {
        github::RepoAccess::Ok { private, .. } => private,
        github::RepoAccess::NoAccess(msg) => bail!("{msg}"),
        github::RepoAccess::AuthNeeded(msg) => return Err(auth_error(msg)),
    };
    if src.exists() {
        std::fs::remove_dir_all(&src)?;
    }
    reporter.step(format!("Cloning {repo}"));
    let branch = ctx.settings.updates.channel.branch();
    let mut cmd = github::git(builder::git_bin(ctx)?, ctx.tools.gh.as_deref().filter(|_| private));
    cmd.args(["clone", "--branch", branch, &github::repo_url(repo)])
        .arg(&src);
    proc::run_logged(&mut cmd, reporter, Some(&ctx.home.log("build")))
}

fn fetch(ctx: &Ctx) -> Result<()> {
    let repo = ctx.settings.github.repo.trim();
    // A mirror (or a local test remote) can stand in for GitHub.
    let url = std::env::var("MINT_UPDATE_REMOTE")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| github::repo_url(repo));
    let current = git_capture(ctx, &["remote", "get-url", "origin"]).unwrap_or_default();
    if current != url {
        git_capture(ctx, &["remote", "set-url", "origin", &url])?;
    }
    let refspec = branch_refspec(ctx.settings.updates.channel);
    let fetch = |gh: Option<&Path>| {
        let mut cmd = github::git(builder::git_bin(ctx)?, gh);
        cmd.arg("-C").arg(ctx.home.src()).args(["fetch", "--prune", "--tags", "--force", "origin", &refspec]);
        proc::capture(&mut cmd)
    };
    // Without the login first: one that has run out would be refused even where nobody needs one.
    let fetched = match fetch(None) {
        Err(error) if ctx.tools.gh.is_some() && github::is_auth_error(&error.to_string()) => fetch(ctx.tools.gh.as_deref()),
        done => done,
    };
    match fetched {
        Ok(_) => Ok(()),
        Err(error) if github::is_auth_error(&error.to_string()) => {
            Err(auth_error(error.to_string()))
        }
        Err(error) => Err(error.context("git fetch failed")),
    }
}

/// Resolves the channel to a commit: (sha, human reference).
fn resolve_target(ctx: &Ctx) -> Result<(String, String)> {
    let channel = ctx.settings.updates.channel;
    let reference = match channel {
        Channel::Release => {
            let tag = github::latest_release(ctx.tools.curl.as_deref(), ctx.tools.gh.as_deref(), ctx.settings.github.repo.trim())?.context(
                "the repository has no published releases; use the develop or main channel",
            )?;
            format!("refs/tags/{tag}")
        }
        _ => format!("refs/remotes/origin/{}", channel.branch()),
    };
    let sha = git_capture(ctx, &["rev-parse", &format!("{reference}^{{commit}}")])
        .with_context(|| format!("cannot resolve {reference}"))?;
    let label = reference
        .trim_start_matches("refs/remotes/origin/")
        .trim_start_matches("refs/tags/")
        .to_string();
    Ok((sha, label))
}

/// Fetches and compares the channel head with the installed release.
pub fn check(ctx: &Ctx, reporter: &Reporter) -> Result<UpdateInfo> {
    let result = check_inner(ctx, reporter);
    let info = match &result {
        Ok(info) => info.clone(),
        Err(error) => UpdateInfo {
            checked_at: builder::now(),
            channel: ctx.settings.updates.channel.as_str().into(),
            current: current_info(&ctx.home).map(|r| r.sha),
            error: Some(
                format!("{error:#}")
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string(),
            ),
            auth_needed: is_auth_needed(error),
            ..Default::default()
        },
    };
    save_state(&ctx.home, &info);
    result
}

fn check_inner(ctx: &Ctx, reporter: &Reporter) -> Result<UpdateInfo> {
    ensure_src(ctx, reporter)?;
    fetch(ctx)?;
    let (target, reference) = resolve_target(ctx)?;
    let current = current_info(&ctx.home).map(|r| r.sha);
    let mut info = UpdateInfo {
        checked_at: builder::now(),
        channel: ctx.settings.updates.channel.as_str().into(),
        reference,
        current: current.clone(),
        target: target.clone(),
        available: current.as_deref() != Some(target.as_str()),
        ..Default::default()
    };
    if let Some(current) = current.filter(|c| c != &target) {
        let range = format!("{current}..{target}");
        if let Ok(count) = git_capture(ctx, &["rev-list", "--count", &range]) {
            info.count = count.trim().parse().unwrap_or(0);
            let log = git_capture(
                ctx,
                &[
                    "log",
                    "--no-merges",
                    "--format=%h %s",
                    &format!("--max-count={MAX_COMMITS}"),
                    &range,
                ],
            )
            .unwrap_or_default();
            info.commits = log.lines().map(str::to_string).collect();
        }
    } else if info.available {
        let subject =
            git_capture(ctx, &["log", "-1", "--format=%h %s", &target]).unwrap_or_default();
        info.commits = vec![subject];
        info.count = 1;
    }
    Ok(info)
}

// ----- applying -------------------------------------------------------------------

/// Side effects of an update, abstracted so the plan can be tested with fakes.
pub trait UpdateOps {
    fn current(&self) -> Option<PathBuf>;
    fn build(&mut self, sha: &str) -> Result<PathBuf>;
    fn backup(&mut self) -> Result<()>;
    fn stop_app(&mut self) -> Result<()>;
    fn switch(&mut self, release: &Path) -> Result<()>;
    fn start_app(&mut self) -> Result<()>;
    fn healthy(&mut self) -> Result<()>;
    fn restore_backup(&mut self) -> Result<()>;
    fn finish(&mut self, release: &Path) -> Result<()>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    AlreadyCurrent,
    Installed(PathBuf),
    Updated { from: PathBuf, to: PathBuf },
    RolledBack { to: PathBuf, error: String },
}

pub fn apply_with(ops: &mut dyn UpdateOps, sha: &str) -> Result<Outcome> {
    let new = ops.build(sha)?;
    let previous = ops.current();
    if previous.as_deref() == Some(new.as_path()) {
        return Ok(Outcome::AlreadyCurrent);
    }
    let Some(previous) = previous else {
        ops.switch(&new)?;
        ops.start_app()?;
        ops.healthy()?;
        ops.finish(&new)?;
        return Ok(Outcome::Installed(new));
    };
    // Quiesce writers first so the snapshot holds every committed write.
    if let Err(error) = ops.stop_app() {
        return Err(keep_current(
            ops,
            &previous,
            error,
            "stopping services failed",
        ));
    }
    if let Err(error) = ops.backup() {
        return Err(keep_current(
            ops,
            &previous,
            error,
            "database backup failed",
        ));
    }
    if let Err(error) = ops.switch(&new) {
        return Err(keep_current(
            ops,
            &previous,
            error,
            "switching releases failed",
        ));
    }
    let attempt = ops.start_app().and_then(|_| ops.healthy());
    match attempt {
        Ok(()) => {
            ops.finish(&new)?;
            Ok(Outcome::Updated {
                from: previous,
                to: new,
            })
        }
        Err(error) => {
            let reason = format!("{error:#}");
            let _ = ops.stop_app();
            ops.switch(&previous)
                .context("rollback: cannot switch back")?;
            ops.restore_backup()
                .context("rollback: cannot restore the database backup")?;
            ops.start_app()
                .and_then(|_| ops.healthy())
                .with_context(|| {
                    format!("update failed ({reason}) and the previous release did not come back")
                })?;
            Ok(Outcome::RolledBack {
                to: previous,
                error: reason,
            })
        }
    }
}

/// Aborts an update before the new release ran: the database is untouched, so pointing
/// `current` back at the running release and restarting it is enough.
fn keep_current(
    ops: &mut dyn UpdateOps,
    previous: &Path,
    error: anyhow::Error,
    what: &str,
) -> anyhow::Error {
    // Only rewrite the selection if the failed step actually changed it; a persistent
    // write failure must not also block restarting the still-selected release.
    if ops.current().as_deref() != Some(previous) {
        let restored = ops.switch(previous);
        if let (Err(restore), false) = (restored, ops.current().as_deref() == Some(previous)) {
            let selected = ops
                .current()
                .map_or("nothing".into(), |p| p.display().to_string());
            return error.context(format!(
                "{what}, and the release selection could not be restored to {} ({restore:#}); \
                 `current` points at {selected}, so services were left stopped",
                previous.display()
            ));
        }
    }
    match ops.start_app() {
        Ok(()) => error.context(format!("{what}; the current release was restarted")),
        Err(restart) => error.context(format!(
            "{what} and the current release did not restart: {restart:#}"
        )),
    }
}

/// Names of releases to delete: keep the active ones plus the newest up to `keep` total.
pub fn prune_plan(mut releases: Vec<(String, u64)>, active: &[String], keep: usize) -> Vec<String> {
    releases.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut kept: Vec<String> = active.to_vec();
    let mut delete = Vec::new();
    for (name, _) in releases {
        if kept.contains(&name) {
            continue;
        }
        if kept.len() < keep {
            kept.push(name);
        } else {
            delete.push(name);
        }
    }
    delete
}

pub struct RealOps<'a> {
    pub ctx: &'a Ctx,
    pub reporter: &'a Reporter,
    pub new_release: Option<PathBuf>,
    pub backup_dir: Option<PathBuf>,
    pub app_was_running: bool,
    /// Installed plugins that didn't work before this began (`plugins::DOWN`), once looked at.
    down: Option<String>,
}

impl<'a> RealOps<'a> {
    pub fn new(ctx: &'a Ctx, reporter: &'a Reporter) -> Self {
        Self {
            ctx,
            reporter,
            new_release: None,
            backup_dir: None,
            app_was_running: false,
            down: None,
        }
    }

    fn ctx_now(&self) -> Result<Ctx> {
        Ctx::load(&self.ctx.home)
    }
}

impl UpdateOps for RealOps<'_> {
    fn current(&self) -> Option<PathBuf> {
        self.ctx.home.current_release()
    }

    fn build(&mut self, sha: &str) -> Result<PathBuf> {
        let ctx = self.ctx;
        let existing = ctx.home.releases().join(sha);
        if existing.join("release.json").exists() {
            self.new_release = Some(existing.clone());
            return Ok(existing);
        }
        self.reporter
            .step(format!("Building {}", &sha[..sha.len().min(10)]));
        let worktree = ctx.home.worktree();
        let log = ctx.home.log("build");
        builder::prepare_worktree(ctx, &worktree, sha, &["node_modules"], self.reporter, Some(&log))?;
        let info = ReleaseInfo {
            sha: sha.to_string(),
            describe: git_capture(ctx, &["describe", "--tags", "--always", sha])
                .unwrap_or_default(),
            reference: load_state(&ctx.home)
                .map(|s| s.reference)
                .unwrap_or_default(),
            subject: git_capture(ctx, &["log", "-1", "--format=%s", sha]).unwrap_or_default(),
            built_at: builder::now(),
        };
        let release = builder::build_release(ctx, &worktree, &info, self.reporter)?;
        self.new_release = Some(release.clone());
        Ok(release)
    }

    fn backup(&mut self) -> Result<()> {
        let ctx = self.ctx;
        ctx.start(Svc::Postgres, self.reporter)?;
        // Room for this copy and for loading it again, so a failed update can always go back.
        backup::require_space(
            &ctx.home.backups(),
            backup::live_bytes(ctx) / 2 * 3 + 2 * backup::SPARE_BYTES,
        )?;
        let label = backup::label(&ctx.home);
        let dir = backup::save(ctx, &ctx.home.backups(), &label, self.reporter)?;
        prune_backups(&ctx.home, vec![dir.clone()]);
        self.backup_dir = Some(dir);
        Ok(())
    }

    fn stop_app(&mut self) -> Result<()> {
        self.app_was_running = self.app_was_running || self.ctx.pid(Svc::Mintd).is_some();
        if self.down.is_none() {
            let wanted = self.ctx.wanted_plugins();
            let down: Vec<String> = plugins::added(&self.ctx.home)
                .into_keys()
                .filter(|id| wanted.iter().any(|svc| svc.name() == id && !self.ctx.ready(*svc)))
                .collect();
            self.down = Some(down.join(","));
        }
        self.ctx.stop_many(&plugins::with_plugins(&self.ctx.home, &APP), self.reporter)
    }

    fn switch(&mut self, release: &Path) -> Result<()> {
        let home = &self.ctx.home;
        let name = release.file_name().context("bad release path")?;
        if let Some(current) = home.current_release() {
            if current != release {
                let current_name = current.file_name().context("bad release path")?;
                paths::switch_symlink(&home.previous(), &Path::new("releases").join(current_name))?;
            }
        }
        paths::switch_symlink(&home.current(), &Path::new("releases").join(name))?;
        self.reporter
            .line(format!("Switched to release {}", name.to_string_lossy()));
        Ok(())
    }

    fn start_app(&mut self) -> Result<()> {
        let ctx = self.ctx_now()?;
        if services::desired_up(&ctx.home) || self.app_was_running {
            match release_launcher(&ctx.home) {
                // A release may need settings only its own launcher knows to pass.
                Some(launcher) => {
                    // Everything in it was stopped. `healthy` sees from the new one what this launcher knows.
                    let _ = std::fs::remove_file(ctx.home.local_plugins());
                    proc::run_logged(
                        std::process::Command::new(launcher)
                            .arg("--home")
                            .arg(&ctx.home.root)
                            .args(["service", "start-release"])
                            .env(plugins::DOWN, self.down.as_deref().unwrap_or_default()),
                        self.reporter,
                        None,
                    )
                }
                None => ctx.start_release(self.down.as_deref().unwrap_or_default(), self.reporter),
            }
        } else {
            self.reporter
                .line("Services are stopped; not starting them (run `mint start`).");
            Ok(())
        }
    }

    fn healthy(&mut self) -> Result<()> {
        let ctx = self.ctx_now()?;
        if std::env::var("MINT_TEST_FAIL_HEALTH").as_deref() == Ok("1")
            && ctx.home.current_release() == self.new_release
        {
            bail!("health check failed (forced by MINT_TEST_FAIL_HEALTH=1)");
        }
        if !(services::desired_up(&ctx.home) || self.app_was_running) {
            return Ok(());
        }
        // A tunnel outage is external to the release, so it never triggers a rollback.
        let before = plugins::tolerated(self.down.as_deref().unwrap_or_default());
        let added = plugins::added(&ctx.home);
        for svc in ctx.enabled_services() {
            if matches!(svc, Svc::Plugin(id) if added.contains_key(id) && ctx.plugin_port(id).is_none()) {
                self.reporter.line(format!("{} stays off: this version of Mint can't run installed plugins yet.", svc.name()));
                continue;
            }
            if svc != Svc::Cloudflared && !before.contains(svc.name()) && !ctx.ready(svc) {
                bail!("{} is not healthy{}", svc.name(), ctx.log_excerpt(svc));
            }
        }
        Ok(())
    }

    fn restore_backup(&mut self) -> Result<()> {
        let Some(dir) = self.backup_dir.clone() else {
            return Ok(());
        };
        let (ctx, reporter) = (self.ctx, self.reporter);
        ctx.start(Svc::Postgres, reporter)?;
        let loaded = Loaded::load(ctx, &dir, reporter)?;
        // Someone may have used the new release before it failed. Its own label keeps a later
        // rollback from mistaking this for a good copy.
        let failed = self
            .new_release
            .as_deref()
            .and_then(builder::read_release)
            .map_or("none".into(), |r| r.short().to_string());
        let saved = backup::save(ctx, &ctx.home.backups(), &format!("{failed}-failed"), reporter);
        loaded.swap()?;
        loaded.done(saved.is_ok(), reporter);
        prune_backups(&ctx.home, vec![dir]);
        Ok(())
    }

    fn finish(&mut self, release: &Path) -> Result<()> {
        install_launcher(&self.ctx.home, release, self.reporter)?;
        prune_releases(&self.ctx.home);
        Ok(())
    }
}

/// The current release's launcher, when it is newer than the installed one and can start a release.
fn release_launcher(home: &Home) -> Option<PathBuf> {
    let launcher = newer_launcher(home)?;
    std::process::Command::new(&launcher)
        .args(["service", "start-release", "--help"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
        .then_some(launcher)
}

/// Only ever a newer one: after a rollback the newer launcher stays, as an older one may not
/// understand the settings saved since.
fn newer_launcher(home: &Home) -> Option<PathBuf> {
    let built = home.current_release()?.join("bin/mint");
    let installed = home.launcher();
    let at = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    (at(&built)? > at(&installed)? && std::fs::read(&built).ok()? != std::fs::read(&installed).ok()?)
        .then_some(built)
}

/// Installs the current release's launcher if the installed one fell behind, however the release
/// got there. Does nothing while another operation runs. True when it changed.
pub fn catch_up(home: &Home, reporter: &Reporter) -> bool {
    if newer_launcher(home).is_none() {
        return false;
    }
    let Ok(Some(_lock)) = proc::try_lock(&home.run_lock()) else {
        return false;
    };
    catch_up_locked(home, reporter)
}

/// [`catch_up`] for a caller that holds the operations lock.
pub fn catch_up_locked(home: &Home, reporter: &Reporter) -> bool {
    let Some(release) = newer_launcher(home).and_then(|_| home.current_release()) else {
        return false;
    };
    match install_launcher(home, &release, reporter) {
        Ok(()) => true,
        Err(error) => {
            reporter.line(format!("the launcher could not update itself: {error:#}"));
            false
        }
    }
}

/// Copies the release's launcher binary to `bin/mint` (atomically).
pub fn install_launcher(home: &Home, release: &Path, reporter: &Reporter) -> Result<()> {
    let built = release.join("bin/mint");
    if !built.exists() {
        return Ok(());
    }
    let dest = home.launcher();
    if std::fs::read(&built).ok() == std::fs::read(&dest).ok() {
        return Ok(());
    }
    let tmp = dest.with_extension("new");
    std::fs::copy(&built, &tmp)?;
    paths::set_mode(&tmp, 0o755)?;
    std::fs::rename(&tmp, &dest)?;
    reporter.line(format!("Launcher updated at {}", dest.display()));
    Ok(())
}

fn mtime(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn prune_releases(home: &Home) {
    let Ok(entries) = std::fs::read_dir(home.releases()) else {
        return;
    };
    let mut releases = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".partial") {
            let _ = std::fs::remove_dir_all(entry.path());
            continue;
        }
        let built = builder::read_release(&entry.path())
            .map(|r| r.built_at)
            .unwrap_or_else(|| mtime(&entry.path()));
        releases.push((name, built));
    }
    let active: Vec<String> = [home.current_release(), home.previous_release()]
        .into_iter()
        .flatten()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .collect();
    for name in prune_plan(releases, &active, KEEP_RELEASES) {
        let _ = std::fs::remove_dir_all(home.releases().join(name));
    }
}

/// Always keeps `keep` and the copy a rollback would use.
pub fn prune_backups(home: &Home, mut keep: Vec<PathBuf>) {
    keep.extend(
        home.previous_release()
            .and_then(|dir| builder::read_release(&dir))
            .and_then(|r| backup::latest(&home.backups(), r.short())),
    );
    backup::prune(&home.backups(), KEEP_RELEASES, &keep);
}

/// Fetch, build and switch to the channel head (with automatic rollback).
pub fn apply(ctx: &Ctx, reporter: &Reporter) -> Result<Outcome> {
    let info = check(ctx, reporter)?;
    if !info.available && ctx.home.current_release().is_some() {
        reporter.line(info.summary());
        return Ok(Outcome::AlreadyCurrent);
    }
    // A backup being written would keep the new release from changing the databases.
    let _backup = proc::lock(&ctx.home.backup_lock(), "backup")?;
    let mut ops = RealOps::new(ctx, reporter);
    let outcome = apply_with(&mut ops, &info.target)?;
    if matches!(outcome, Outcome::Updated { .. } | Outcome::Installed(_)) {
        let _ = std::fs::remove_file(failed_latch(&ctx.home));
    }
    let mut refreshed = info.clone();
    refreshed.current = current_info(&ctx.home).map(|r| r.sha);
    refreshed.available = refreshed.current.as_deref() != Some(refreshed.target.as_str());
    if !refreshed.available {
        refreshed.commits.clear();
        refreshed.count = 0;
    }
    save_state(&ctx.home, &refreshed);
    Ok(outcome)
}

fn failed_latch(home: &Home) -> PathBuf {
    home.run().join("auto-update-failed")
}

/// The release an automatic update or the owner last went back from, if any.
pub fn failed_target(home: &Home) -> Option<String> {
    std::fs::read_to_string(failed_latch(home))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn latch_failed_target(home: &Home, sha: &str) {
    let _ = std::fs::write(failed_latch(home), sha);
}

/// Whether the supervisor may apply `info` on its own: never the same commit that already rolled back.
pub fn auto_apply_allowed(info: &UpdateInfo, failed: Option<&str>) -> bool {
    info.available && info.error.is_none() && failed != Some(info.target.as_str())
}

/// What going back a release would do, to ask about before and to hold on to after.
#[derive(Clone, Debug, PartialEq)]
pub struct Rollback {
    pub to: PathBuf,
    /// The data that release had when an update left it.
    pub copy: Option<PathBuf>,
}

impl Rollback {
    pub fn plan(home: &Home) -> Result<Self> {
        let to = home
            .previous_release()
            .filter(|to| home.current_release().as_ref() != Some(to))
            .context("there is no previous release to roll back to")?;
        let info = builder::read_release(&to).context("previous release is incomplete")?;
        Ok(Self {
            copy: backup::latest(&home.backups(), info.short()),
            to,
        })
    }

    pub fn question(&self, now: u64) -> String {
        match self.copy.as_deref().and_then(backup::made_at) {
            Some(at) => format!(
                "Go back to the previous release and its data from {}? Anything people added since then goes out of use; it is saved first.",
                backup::when(at, now)
            ),
            None => "Go back to the previous release? There is no copy of its data, so today's data stays in use. If that release can't read it, everything is put back as it is now.".into(),
        }
    }
}

/// Carries out a confirmed [`Rollback`]. Returns where today's data was saved.
pub fn rollback(ctx: &Ctx, plan: &Rollback, reporter: &Reporter) -> Result<Option<PathBuf>> {
    if Rollback::plan(&ctx.home)? != *plan {
        bail!("Mint was updated in the meantime; nothing was changed");
    }
    let left = current_info(&ctx.home);
    let saved = backup::replace(ctx, plan.copy.as_deref(), None, Some(plan.to.clone()), reporter)?;
    // Otherwise the next quiet hour would install it again.
    if let Some(left) = left {
        latch_failed_target(&ctx.home, &left.sha);
    }
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[derive(Default)]
    struct Fake {
        current: Option<PathBuf>,
        log: Vec<String>,
        fail_build: bool,
        fail_backup: bool,
        fail_stop: bool,
        fail_switch_to: Option<PathBuf>,
        fail_every_switch: bool,
        switch_applies_before_failing: bool,
        unhealthy: Vec<PathBuf>,
    }

    impl UpdateOps for Fake {
        fn current(&self) -> Option<PathBuf> {
            self.current.clone()
        }
        fn build(&mut self, sha: &str) -> Result<PathBuf> {
            self.log.push(format!("build {sha}"));
            if self.fail_build {
                bail!("compile error");
            }
            Ok(PathBuf::from(format!("/r/{sha}")))
        }
        fn backup(&mut self) -> Result<()> {
            self.log.push("backup".into());
            if self.fail_backup {
                bail!("pg_dump failed");
            }
            Ok(())
        }
        fn stop_app(&mut self) -> Result<()> {
            self.log.push("stop".into());
            if self.fail_stop {
                bail!("redis would not stop");
            }
            Ok(())
        }
        fn switch(&mut self, release: &Path) -> Result<()> {
            self.log.push(format!("switch {}", release.display()));
            if self.fail_every_switch || self.fail_switch_to.as_deref() == Some(release) {
                if self.switch_applies_before_failing
                    && self.fail_switch_to.as_deref() == Some(release)
                {
                    self.current = Some(release.to_path_buf());
                }
                bail!("read-only file system");
            }
            self.current = Some(release.to_path_buf());
            Ok(())
        }
        fn start_app(&mut self) -> Result<()> {
            self.log.push("start".into());
            Ok(())
        }
        fn healthy(&mut self) -> Result<()> {
            self.log.push("health".into());
            if self
                .current
                .as_ref()
                .is_some_and(|c| self.unhealthy.contains(c))
            {
                bail!("unhealthy");
            }
            Ok(())
        }
        fn restore_backup(&mut self) -> Result<()> {
            self.log.push("restore".into());
            Ok(())
        }
        fn finish(&mut self, release: &Path) -> Result<()> {
            self.log.push(format!("finish {}", release.display()));
            Ok(())
        }
    }

    #[test]
    fn successful_update() {
        let mut fake = Fake {
            current: Some("/r/old".into()),
            ..Default::default()
        };
        let outcome = apply_with(&mut fake, "new").unwrap();
        assert_eq!(
            outcome,
            Outcome::Updated {
                from: "/r/old".into(),
                to: "/r/new".into()
            }
        );
        assert_eq!(
            fake.log,
            [
                "build new",
                "stop",
                "backup",
                "switch /r/new",
                "start",
                "health",
                "finish /r/new"
            ]
        );
    }

    #[test]
    fn failed_health_rolls_back_and_restores() {
        let mut fake = Fake {
            current: Some("/r/old".into()),
            unhealthy: vec!["/r/new".into()],
            ..Default::default()
        };
        let outcome = apply_with(&mut fake, "new").unwrap();
        assert!(matches!(outcome, Outcome::RolledBack { ref to, .. } if to == Path::new("/r/old")));
        assert_eq!(fake.current.as_deref(), Some(Path::new("/r/old")));
        assert_eq!(
            fake.log,
            [
                "build new",
                "stop",
                "backup",
                "switch /r/new",
                "start",
                "health",
                "stop",
                "switch /r/old",
                "restore",
                "start",
                "health"
            ]
        );
    }

    fn old_release(configure: impl FnOnce(&mut Fake)) -> Fake {
        let mut fake = Fake {
            current: Some("/r/old".into()),
            ..Default::default()
        };
        configure(&mut fake);
        fake
    }

    #[test]
    fn failed_backup_keeps_and_restarts_current_release() {
        let mut fake = old_release(|f| f.fail_backup = true);
        assert!(apply_with(&mut fake, "new").is_err());
        assert_eq!(fake.current.as_deref(), Some(Path::new("/r/old")));
        assert_eq!(fake.log, ["build new", "stop", "backup", "start"]);
    }

    #[test]
    fn failed_switch_or_stop_restarts_current_release() {
        // The switch failed without changing the selection: no redundant rewrite.
        let mut fake = old_release(|f| f.fail_switch_to = Some("/r/new".into()));
        let error = format!("{:#}", apply_with(&mut fake, "new").unwrap_err());
        assert!(error.contains("current release was restarted"), "{error}");
        assert_eq!(fake.current.as_deref(), Some(Path::new("/r/old")));
        assert_eq!(
            fake.log,
            ["build new", "stop", "backup", "switch /r/new", "start"]
        );

        // Every symlink write fails (e.g. read-only MINT_HOME root) but `current` is intact.
        let mut fake = old_release(|f| f.fail_every_switch = true);
        let error = format!("{:#}", apply_with(&mut fake, "new").unwrap_err());
        assert!(error.contains("current release was restarted"), "{error}");
        assert_eq!(fake.current.as_deref(), Some(Path::new("/r/old")));
        assert_eq!(
            fake.log,
            ["build new", "stop", "backup", "switch /r/new", "start"]
        );

        // The switch moved `current` and then failed: restore it, then restart.
        let mut fake = old_release(|f| {
            f.fail_switch_to = Some("/r/new".into());
            f.switch_applies_before_failing = true;
        });
        assert!(apply_with(&mut fake, "new").is_err());
        assert_eq!(fake.current.as_deref(), Some(Path::new("/r/old")));
        assert_eq!(
            fake.log,
            [
                "build new",
                "stop",
                "backup",
                "switch /r/new",
                "switch /r/old",
                "start"
            ]
        );

        // Moved and cannot be restored: report it and do not start the unprepared release.
        let mut fake = old_release(|f| {
            f.fail_every_switch = true;
            f.fail_switch_to = Some("/r/new".into());
            f.switch_applies_before_failing = true;
        });
        let error = format!("{:#}", apply_with(&mut fake, "new").unwrap_err());
        assert!(error.contains("could not be restored"), "{error}");
        assert!(error.contains("points at /r/new"), "{error}");
        assert_eq!(
            fake.log,
            [
                "build new",
                "stop",
                "backup",
                "switch /r/new",
                "switch /r/old"
            ]
        );

        let mut fake = old_release(|f| f.fail_stop = true);
        assert!(apply_with(&mut fake, "new").is_err());
        assert_eq!(fake.log, ["build new", "stop", "start"]);
    }

    #[test]
    fn auto_apply_skips_a_rolled_back_target() {
        let info = UpdateInfo {
            target: "bad".into(),
            available: true,
            ..Default::default()
        };
        assert!(auto_apply_allowed(&info, None));
        assert!(!auto_apply_allowed(&info, Some("bad")));
        let newer = UpdateInfo {
            target: "fixed".into(),
            ..info
        };
        assert!(auto_apply_allowed(&newer, Some("bad")));
    }

    #[test]
    fn failed_rollback_is_an_error() {
        let mut fake = Fake {
            current: Some("/r/old".into()),
            unhealthy: vec!["/r/new".into(), "/r/old".into()],
            ..Default::default()
        };
        assert!(apply_with(&mut fake, "new").is_err());
    }

    #[test]
    fn build_failure_changes_nothing() {
        let mut fake = Fake {
            current: Some("/r/old".into()),
            fail_build: true,
            ..Default::default()
        };
        assert!(apply_with(&mut fake, "new").is_err());
        assert_eq!(fake.log, ["build new"]);
        assert_eq!(fake.current.as_deref(), Some(Path::new("/r/old")));
    }

    #[test]
    fn first_install_and_noop() {
        let mut fake = Fake::default();
        assert_eq!(
            apply_with(&mut fake, "a").unwrap(),
            Outcome::Installed("/r/a".into())
        );
        assert!(!fake.log.contains(&"backup".to_string()));
        let mut fake = Fake {
            current: Some("/r/a".into()),
            ..Default::default()
        };
        assert_eq!(apply_with(&mut fake, "a").unwrap(), Outcome::AlreadyCurrent);
    }

    #[test]
    fn prune_keeps_active_and_newest() {
        let releases = vec![
            ("a".to_string(), 1),
            ("b".to_string(), 2),
            ("c".to_string(), 3),
            ("d".to_string(), 4),
            ("e".to_string(), 5),
        ];
        let mut deleted = prune_plan(releases.clone(), &["a".into(), "e".into()], 3);
        deleted.sort();
        assert_eq!(deleted, ["b", "c"]);
        let mut deleted = prune_plan(releases, &[], 3);
        deleted.sort();
        assert_eq!(deleted, ["a", "b"]);
    }

    #[test]
    fn summary_text() {
        let info = UpdateInfo {
            reference: "dev".into(),
            current: Some("1111111aaaa".into()),
            target: "2222222bbbb".into(),
            count: 3,
            available: true,
            ..Default::default()
        };
        assert_eq!(
            info.summary(),
            "Update available: 1111111..2222222, 3 commits"
        );
    }

    #[test]
    fn fetching_develop_works_from_a_single_branch_clone() {
        let root = std::env::temp_dir().join(format!(
            "mint launcher channel fetch {}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let seed = root.join("seed");
        let remote = root.join("remote.git");
        let clone = root.join("clone");
        std::fs::create_dir_all(&seed).unwrap();
        let seed = seed.to_string_lossy().into_owned();
        let remote = remote.to_string_lossy().into_owned();
        let clone = clone.to_string_lossy().into_owned();

        let run_git = |args: &[&str]| {
            let output = Command::new("git").args(args).output().unwrap();
            assert!(
                output.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };

        run_git(&["init", "--bare", &remote]);
        run_git(&["-C", &seed, "init"]);
        run_git(&["-C", &seed, "config", "user.name", "Mint test"]);
        run_git(&[
            "-C",
            &seed,
            "config",
            "user.email",
            "mint-test@example.invalid",
        ]);
        std::fs::write(Path::new(&seed).join("readme"), "launcher fetch test").unwrap();
        run_git(&["-C", &seed, "add", "readme"]);
        run_git(&["-C", &seed, "commit", "-m", "initial"]);
        run_git(&["-C", &seed, "branch", "-M", "dev"]);
        run_git(&["-C", &seed, "branch", "develop"]);
        run_git(&["-C", &seed, "branch", "main"]);
        run_git(&["-C", &seed, "remote", "add", "origin", &remote]);
        run_git(&["-C", &seed, "push", "origin", "dev", "develop", "main"]);
        run_git(&[
            "clone",
            "--single-branch",
            "--branch",
            "dev",
            &remote,
            &clone,
        ]);
        run_git(&[
            "-C",
            &clone,
            "fetch",
            "--prune",
            "--tags",
            "--force",
            "origin",
            &branch_refspec(Channel::Develop),
        ]);

        let expected = run_git(&["-C", &seed, "rev-parse", "develop"]);
        let fetched = run_git(&["-C", &clone, "rev-parse", "refs/remotes/origin/develop"]);
        assert_eq!(fetched, expected);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_launcher_that_fell_behind_catches_up_but_never_goes_back() {
        use std::time::{Duration, SystemTime};
        let root = std::env::temp_dir().join(format!("mint-launcher-catch-up-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = Home::resolve(Some(root.clone()));
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let write = |path: &Path, text: &str, age: u64| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        };
        write(&home.releases().join("old/bin/mint"), "old", 300);
        write(&home.releases().join("new/bin/mint"), "new", 100);
        write(&home.launcher(), "installed", 200);
        let installed = || std::fs::read_to_string(home.launcher()).unwrap();

        paths::switch_symlink(&home.current(), Path::new("releases/old")).unwrap();
        assert!(!catch_up(&home, &Reporter::Quiet));
        assert_eq!(installed(), "installed");

        paths::switch_symlink(&home.current(), Path::new("releases/new")).unwrap();
        let busy = proc::lock(&home.run_lock(), "test").unwrap();
        assert!(!catch_up(&home, &Reporter::Quiet), "not in the middle of an update");
        drop(busy);
        assert!(catch_up(&home, &Reporter::Quiet));
        assert_eq!(installed(), "new");
        assert!(!catch_up(&home, &Reporter::Quiet));

        paths::switch_symlink(&home.current(), Path::new("releases/old")).unwrap();
        assert!(!catch_up(&home, &Reporter::Quiet));
        assert_eq!(installed(), "new", "a rollback keeps the newer launcher");
        std::fs::remove_dir_all(root).unwrap();
    }
}
