//! `mint service run`: long-running supervisor used by the systemd unit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::apps;
use crate::backup;
use crate::builder;
use crate::config::AutoUpdate;
use crate::health::{self, Failed, Health};
use crate::installs;
use crate::paths::Home;
use crate::proc;
use crate::report::Reporter;
use crate::services::{self, Ctx, State, Svc};
use crate::sources;
use crate::starter;
use crate::update::{self, Outcome};

fn local_hour() -> u8 {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm.tm_hour as u8
    }
}

/// Notices a tunnel that runs without being connected. After an internet outage cloudflared can
/// stay that way for good, and only a new one connects again.
#[derive(Default)]
struct TunnelWatch {
    /// The process that isn't connected, and since when.
    stuck: Option<(u32, Instant)>,
    restarts: u32,
}

impl TunnelWatch {
    /// Whether to restart it now: after a minute, then after 2, 4 and at most 8 more.
    fn look(&mut self, state: &State, pid: Option<u32>, now: Instant) -> bool {
        let (State::Starting, Some(pid)) = (state, pid) else {
            self.stuck = None;
            if *state != State::Down {
                self.restarts = 0;
            }
            return false;
        };
        let since = match self.stuck {
            Some((same, since)) if same == pid => since,
            _ => now,
        };
        self.stuck = Some((pid, since));
        if now.duration_since(since) < Duration::from_secs(60 << self.restarts.min(3)) {
            return false;
        }
        self.stuck = None;
        self.restarts += 1;
        true
    }
}

pub fn run(home: &Home) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, stop.clone())?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, stop.clone())?;
    let reporter = Reporter::Print;
    reporter.line(format!(
        "mint supervisor starting for {}",
        home.root.display()
    ));

    let ctx = Ctx::load(home)?;
    services::set_desired(home, true)?;
    starter::begin(&ctx, &reporter);
    let mut health = Health::load(home);
    let mut written = Health::default();
    health.save(home, &mut written);
    {
        let _lock = proc::lock(&home.run().join("ops.lock"), "start")?;
        if ctx.release().is_none() {
            if let Err(error) = update::apply(&ctx, &reporter) {
                reporter.line(format!("initial build failed: {error:#}"));
            }
        }
        if let Err(error) = Ctx::load(home)?.start_all(&reporter) {
            reporter.line(format!("start failed: {error:#}"));
        }
    }

    let mut last_check = Instant::now() - Duration::from_secs(3600 * 24 * 30);
    let mut last_watch = Instant::now();
    let mut last_auto_apply: Option<Instant> = None;
    let mut last_plugin_update: Option<Instant> = None;
    let mut nightly: Option<JoinHandle<()>> = None;
    let mut plugin_news: Option<JoinHandle<Result<PluginNews>>> = None;
    let mut starter_job: Option<JoinHandle<Result<starter::Found>>> = None;
    let mut last_starter: Option<Instant> = None;
    let mut tunnel = TunnelWatch::default();
    let mut apps = apps::Watch::default();
    let mut failures: std::collections::HashMap<&'static str, (u32, Instant)> = Default::default();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(500));
        proc::reap();
        if last_watch.elapsed() < Duration::from_secs(10) {
            continue;
        }
        last_watch = Instant::now();
        proc::trim_logs(&home.logs());
        let Ok(ctx) = Ctx::load(home) else { continue };
        // Before the lock, which an update by hand can hold for a long time.
        health.look(home, &ctx.settings);
        health.apps = apps.look(&ctx);
        health.save(home, &mut written);
        let Some(lock) = proc::try_lock(&home.run().join("ops.lock")).ok().flatten() else {
            continue;
        };
        // Also after an update someone ran by hand.
        update::catch_up_locked(home, &reporter);
        if launcher_changed(home) {
            drop(lock);
            reexec(home, &reporter);
            continue;
        }
        installs::settle(&ctx, &reporter);
        if services::desired_up(home) && ctx.release().is_some() {
            health.down.clear();
            for status in ctx.statuses() {
                let name = status.svc.name();
                if status.svc == Svc::Cloudflared
                    && tunnel.look(&status.state, status.pid, Instant::now())
                {
                    reporter.line("the tunnel is not connected; restarting it");
                    health.restarted(name);
                    health.down.insert(name.into());
                    if let Err(error) = ctx.restart_tunnel(&reporter) {
                        reporter.line(format!("restart of the tunnel failed: {error:#}"));
                    }
                    continue;
                }
                if status.state != State::Down {
                    if status.svc == Svc::Cloudflared && tunnel.restarts > 0 {
                        health.down.insert(name.into());
                    }
                    continue;
                }
                let entry = failures
                    .entry(name)
                    .or_insert((0, Instant::now()));
                let backoff = Duration::from_secs(10u64 << entry.0.min(5));
                if entry.0 > 0 && entry.1.elapsed() < backoff {
                    health.down.insert(name.into());
                    continue;
                }
                reporter.line(format!("{name} is down; restarting"));
                match ctx.bring_up(&[status.svc], &reporter) {
                    Ok(()) => {
                        health.restarted(name);
                        failures.remove(name);
                    }
                    Err(error) => {
                        reporter.line(format!("restart of {name} failed: {error:#}"));
                        *entry = (entry.0 + 1, Instant::now());
                        health.down.insert(name.into());
                    }
                }
            }
        }
        let quiet = local_hour() == ctx.settings.updates.quiet_hour;
        if nightly.as_ref().map_or(true, |job| job.is_finished())
            && services::desired_up(home)
            && ctx.release().is_some()
        {
            nightly = backup::nightly(&ctx, quiet, &reporter);
        }
        let interval =
            Duration::from_secs(u64::from(ctx.settings.updates.check_interval_hours) * 3600);
        let mode = ctx.settings.updates.auto_update;
        if mode != AutoUpdate::Off && last_check.elapsed() >= interval {
            last_check = Instant::now();
            match update::check(&ctx, &Reporter::Quiet) {
                Ok(info) => reporter.line(info.summary()),
                Err(error) => reporter.line(format!("update check failed: {error:#}")),
            }
            if plugin_news.is_none() {
                plugin_news = Some(ask_for_plugins(&ctx, false, &reporter));
            }
        }
        let attempted_recently =
            last_auto_apply.is_some_and(|t| t.elapsed() < Duration::from_secs(2 * 3600));
        // An update replaces this process, which would cut a running backup short.
        let backing_up = nightly.as_ref().is_some_and(|job| !job.is_finished());
        if mode != AutoUpdate::Off && quiet && !backing_up {
            let info = update::load_state(home);
            let failed = update::failed_target(home);
            let due = mode == AutoUpdate::Apply
                && !attempted_recently
                && info
                    .as_ref()
                    .is_some_and(|i| update::auto_apply_allowed(i, failed.as_deref()));
            // Asked for in the browser: worth one try, even of a version that failed before.
            if due || health::requested(home) {
                health::withdraw(home);
                let info = info.unwrap_or_default();
                last_auto_apply = Some(Instant::now());
                reporter.line(format!("applying update in quiet hour: {}", info.summary()));
                health.updating = true;
                health.save(home, &mut written);
                let outcome = update::apply(&ctx, &reporter);
                health.updating = false;
                let failed = |target: &str| {
                    Some(Failed {
                        at: builder::now(),
                        target: target.into(),
                    })
                };
                match outcome {
                    Ok(Outcome::Updated { .. }) | Ok(Outcome::Installed(_)) => {
                        // The next look notices the new launcher.
                        continue;
                    }
                    Ok(Outcome::RolledBack { error, .. }) => {
                        let target = update::load_state(home).map_or(info.target, |s| s.target);
                        update::latch_failed_target(home, &target);
                        health.failed = failed(&target);
                        reporter.line(format!(
                            "update rolled back: {error}; not retrying {target} automatically"
                        ));
                    }
                    Ok(Outcome::AlreadyCurrent) => {}
                    Err(error) => {
                        // What it got to build may be newer than what was known before.
                        let target = update::load_state(home)
                            .filter(|s| s.error.is_none())
                            .map_or(info.target, |s| s.target);
                        health.failed = failed(&target);
                        reporter.line(format!("update failed: {error:#}"));
                    }
                }
            }
        }
        let plugins_tried = last_plugin_update.is_some_and(|t| t.elapsed() < Duration::from_secs(2 * 3600));
        if mode == AutoUpdate::Apply && quiet && !backing_up && !plugins_tried && plugin_news.is_none() && installs::due(home) {
            last_plugin_update = Some(Instant::now());
            plugin_news = Some(ask_for_plugins(&ctx, true, &reporter));
        }
        if !backing_up && plugin_news.as_ref().is_some_and(|job| job.is_finished()) {
            let news = plugin_news.take().and_then(|job| job.join().ok());
            if let Some(Err(error)) = news.map(|news| use_plugin_news(&ctx, news?, mode, &reporter)) {
                reporter.line(format!("plugin check failed: {error:#}"));
            }
        }
        if !backing_up && starter_job.as_ref().is_some_and(|job| job.is_finished()) {
            if let Some(Ok(fetched)) = starter_job.take().map(|job| job.join()) {
                starter::finish(&ctx, fetched, &reporter);
            }
        }
        if starter_job.is_none() && last_starter.is_none_or(|t| t.elapsed() >= Duration::from_secs(3600)) && starter::due(&ctx) {
            last_starter = Some(Instant::now());
            let (ctx, reporter) = (ctx.clone(), reporter.clone());
            starter_job = Some(std::thread::spawn(move || starter::fetch(&ctx, &reporter)));
        }
        if !services::desired_up(home) {
            apps::stop(home);
        } else if ctx.release().is_some() {
            apps.start(&ctx, &reporter);
        }
        drop(lock);
    }
    reporter.line("stopping services");
    apps::stop(home);
    let _lock = proc::lock(&home.run().join("ops.lock"), "stop");
    Ctx::load(home)?.stop_all(&reporter)?;
    Ok(())
}

/// What the sources of plugins answered, and the updates that were fetched.
type PluginNews = (Vec<sources::Answer>, Option<installs::Updates>);

/// In the background and without the lock, as others decide how long it takes.
fn ask_for_plugins(ctx: &Ctx, fetch: bool, reporter: &Reporter) -> JoinHandle<Result<PluginNews>> {
    let (ctx, reporter) = (ctx.clone(), reporter.clone());
    std::thread::spawn(move || {
        let answers = sources::ask(installs::watched(&ctx.home)?, ctx.tools.curl.as_deref());
        let updates = fetch.then(|| installs::fetch_newer(&ctx, &answers, None, installs::By::Itself, &reporter)).transpose()?;
        Ok((answers, updates))
    })
}

/// For the holder of the lock. A source that can't be reached changes nothing.
fn use_plugin_news(ctx: &Ctx, (answers, updates): PluginNews, mode: AutoUpdate, reporter: &Reporter) -> Result<()> {
    for answer in &answers {
        if let Err(error) = &answer.list {
            reporter.line(format!("plugins from {}: {error:#}", answer.source.name));
        }
    }
    sources::note(&ctx.home, &answers)?;
    if let Some(updates) = updates.filter(|_| mode == AutoUpdate::Apply) {
        for line in installs::apply(ctx, updates, reporter).0 {
            reporter.line(line);
        }
    }
    Ok(())
}

/// Whether the installed launcher is another file than the one running here.
fn launcher_changed(home: &Home) -> bool {
    use std::os::unix::fs::MetadataExt;
    let inode = |p: &std::path::Path| std::fs::metadata(p).map(|m| (m.dev(), m.ino())).ok();
    let installed = inode(&home.launcher());
    installed.is_some() && inode(std::path::Path::new("/proc/self/exe")) != installed
}

/// Replaces this process with the installed launcher so it supervises with new code.
fn reexec(home: &Home, reporter: &Reporter) {
    use std::os::unix::process::CommandExt;
    reporter.line("launcher updated; re-executing");
    let error = std::process::Command::new(home.launcher())
        .arg("--home")
        .arg(&home.root)
        .args(["service", "run"])
        .exec();
    reporter.line(format!("re-exec failed: {error}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tunnel_that_stays_unconnected_is_restarted_less_and_less_often() {
        let start = Instant::now();
        let mut watch = TunnelWatch::default();
        // Each restart brings a new process.
        let mut pid = 1;
        let mut restarts = Vec::new();
        for second in (0..2000).step_by(10) {
            if watch.look(&State::Starting, Some(pid), start + Duration::from_secs(second)) {
                restarts.push(second);
                pid += 1;
            }
        }
        assert_eq!(restarts, [60, 190, 440, 930, 1420, 1910]);

        // Connected, it gets its full minute again, as does a process someone else started.
        let at = |second| start + Duration::from_secs(second);
        assert!(!watch.look(&State::Up, Some(pid), at(2000)));
        assert!(!watch.look(&State::Starting, Some(pid), at(2010)));
        assert!(!watch.look(&State::Starting, Some(99), at(2100)));
        assert!(!watch.look(&State::Starting, Some(99), at(2150)));
        assert!(watch.look(&State::Starting, Some(99), at(2160)));
        // Switched off, there is nothing to restart.
        assert!(!watch.look(&State::Off, None, at(9000)));
    }
}
