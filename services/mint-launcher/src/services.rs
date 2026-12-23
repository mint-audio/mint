//! Service definitions, environment, ordering, start/stop and readiness.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use crate::config::{self, Mode, Secrets, Settings};
use crate::deps::Toolset;
use crate::paths::{self, Home};
use crate::plugins;
use crate::proc;
use crate::report::Reporter;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Svc {
    Postgres,
    Redis,
    Media,
    /// A program of a plugin, by its id (see `plugins.rs`).
    Plugin(&'static str),
    Mintd,
    Caddy,
    /// Cloudflare Tunnel connector (only when `[tunnel] enabled`).
    Cloudflared,
}

/// Mint's own services in the order they start; stop runs in reverse. Plugins start before mintd.
pub const ORDER: [Svc; 6] = [
    Svc::Postgres,
    Svc::Redis,
    Svc::Media,
    Svc::Mintd,
    Svc::Caddy,
    Svc::Cloudflared,
];
/// Services that come from a release and are restarted when switching releases.
pub const APP: [Svc; 3] = [Svc::Media, Svc::Mintd, Svc::Caddy];

impl Svc {
    pub fn name(self) -> &'static str {
        match self {
            Svc::Postgres => "postgres",
            Svc::Redis => "redis",
            Svc::Media => "media",
            Svc::Plugin(id) => id,
            Svc::Mintd => "mintd",
            Svc::Caddy => "caddy",
            Svc::Cloudflared => "cloudflared",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        ORDER.into_iter().find(|svc| svc.name() == name)
    }
    fn ready_timeout(self) -> Duration {
        match self {
            Svc::Mintd => Duration::from_secs(300),
            Svc::Postgres => Duration::from_secs(90),
            // Registering edge connections can take a while on slow links.
            Svc::Cloudflared => Duration::from_secs(60),
            _ => Duration::from_secs(45),
        }
    }
    fn stop_grace(self) -> Duration {
        match self {
            // mintd drains in-flight work for up to 120 s.
            Svc::Mintd => Duration::from_secs(130),
            _ => Duration::from_secs(20),
        }
    }
}

/// What people do at a time of the day, such as 04:00, is meant as the clock on this computer has it.
pub fn in_local_time(cmd: &mut Command) {
    if std::env::var_os("TZ").is_none() {
        cmd.env_remove("TZ");
    }
}

pub fn ordered(services: &[Svc], reverse: bool) -> Vec<Svc> {
    let place = |svc: &Svc| ORDER.iter().position(|other| other == svc);
    let mut list = services.to_vec();
    list.sort_by_key(|svc| match svc {
        Svc::Plugin(id) => (place(&Svc::Mintd), 0, *id),
        svc => (place(svc), 1, ""),
    });
    list.dedup();
    if reverse {
        list.reverse();
    }
    list
}

const MODELS_DIR: &str = "MINT_MODELS_DIR";

#[derive(Clone, Debug)]
pub struct Ctx {
    pub home: Home,
    pub settings: Settings,
    pub secrets: Secrets,
    pub tools: Toolset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Not enabled in this configuration (and not running).
    Off,
    Down,
    Starting,
    Up,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub svc: Svc,
    pub state: State,
    pub pid: Option<u32>,
    pub uptime: Option<u64>,
    pub endpoint: String,
}

/// Removes `postmaster.pid` only when its process provably no longer exists. A live pid
/// that failed identity verification may be our cluster's server (whatever the clock
/// says about boot time), so startup is refused and nothing is removed or signalled.
fn clear_stale_postmaster(lock: &Path, info: impl Fn(u32) -> proc::ProcInfo) -> Result<bool> {
    let text = match std::fs::read_to_string(lock) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", lock.display())),
    };
    let pid = text
        .lines()
        .next()
        .and_then(|l| l.trim().parse::<u32>().ok());
    let info = pid.map(info).unwrap_or_default();
    if !proc::postmaster_is_stale(&text, &info) {
        bail!(
            "{} names a running process (pid {}) that could not be verified as this cluster's \
             PostgreSQL. Stop it, or if it is unrelated, delete that file and start again.",
            lock.display(),
            pid.map_or("?".into(), |p| p.to_string())
        );
    }
    std::fs::remove_file(lock).with_context(|| format!("cannot remove {}", lock.display()))?;
    Ok(true)
}

impl Ctx {
    pub fn load(home: &Home) -> Result<Self> {
        home.ensure_layout()
            .with_context(|| format!("cannot create {}", home.root.display()))?;
        let settings = Settings::load_or_default(home)?;
        let secrets = Secrets::load_or_create(home)?;
        let tools = Toolset::resolve(home, &settings);
        Ok(Self {
            home: home.clone(),
            settings,
            secrets,
            tools,
        })
    }

    pub fn enabled_services(&self) -> Vec<Svc> {
        let mut services: Vec<Svc> = ORDER.into_iter().filter(|svc| self.is_enabled(*svc)).collect();
        services.extend(self.wanted_plugins());
        ordered(&services, false)
    }

    pub fn is_enabled(&self, svc: Svc) -> bool {
        match svc {
            Svc::Cloudflared => self.settings.tunnel.enabled,
            Svc::Plugin(_) => self.wanted_plugins().contains(&svc),
            _ => true,
        }
    }

    pub fn release(&self) -> Option<PathBuf> {
        self.home.current_release()
    }

    fn port(&self, svc: Svc) -> u16 {
        let p = &self.settings.ports;
        match svc {
            Svc::Postgres => p.postgres,
            Svc::Redis => p.redis,
            Svc::Media => p.media,
            Svc::Plugin(id) => self.plugin_port(id).unwrap_or(0),
            Svc::Mintd => p.api,
            Svc::Caddy => self.settings.server.port,
            Svc::Cloudflared => p.cloudflared_metrics,
        }
    }

    pub fn endpoint(&self, svc: Svc) -> String {
        match svc {
            Svc::Mintd => format!(
                "127.0.0.1:{} (+realtime :{}, catalog :{})",
                self.settings.ports.api, self.settings.ports.realtime, self.settings.ports.catalog
            ),
            Svc::Caddy if self.settings.mode() == Mode::Domain => {
                format!("{} → :80/:443", self.settings.public_origin())
            }
            Svc::Caddy => format!(
                "{}:{}",
                self.settings.caddy_bind(),
                self.settings.server.port
            ),
            Svc::Cloudflared if self.settings.tunnel.enabled => format!(
                "{} → 127.0.0.1:{} (ready :{})",
                self.settings.public_origin(),
                self.settings.server.port,
                self.settings.ports.cloudflared_metrics
            ),
            Svc::Cloudflared => "disabled ([tunnel] enabled = false)".into(),
            Svc::Plugin(id) => self.plugin_port(id).map_or("-".into(), |port| format!("127.0.0.1:{port}")),
            other => format!("127.0.0.1:{}", self.port(other)),
        }
    }

    pub fn base_command(&self, program: &Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .env("PATH", system_path())
            .env("HOME", paths::home_dir())
            .env("LANG", "C.UTF-8")
            .env("TZ", std::env::var("TZ").unwrap_or_else(|_| "UTC".into()));
        cmd
    }

    pub fn database_url(&self, db: &str) -> String {
        format!(
            "postgres://mint:{}@127.0.0.1:{}/{db}",
            self.secrets.get("POSTGRES_PASSWORD"),
            self.settings.ports.postgres
        )
    }

    pub fn api_listen(&self) -> String {
        format!("127.0.0.1:{}", self.settings.ports.api)
    }

    fn api_probe(&self) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], self.settings.ports.api))
    }

    fn public_probe(&self) -> SocketAddr {
        let ip = match self.settings.caddy_bind().parse::<IpAddr>() {
            Ok(ip) if !ip.is_unspecified() => ip,
            _ => IpAddr::from([127, 0, 0, 1]),
        };
        SocketAddr::new(ip, self.settings.server.port)
    }

    /// Full mintd environment. Everything is explicit; the only inherited
    /// value is the allowlisted `MINT_MODELS_DIR` (mint.env wins over it).
    pub fn mintd_env(&self, release: &Path) -> Result<Vec<(String, String)>> {
        self.mintd_env_with(release, std::env::var(MODELS_DIR).ok())
    }

    fn mintd_env_with(
        &self,
        release: &Path,
        inherited_models_dir: Option<String>,
    ) -> Result<Vec<(String, String)>> {
        let s = &self.settings;
        let home = &self.home;
        let ffmpeg = self
            .tools
            .ffmpeg
            .as_ref()
            .context("ffmpeg not found (mint doctor)")?;
        let ffprobe = self
            .tools
            .ffprobe
            .as_ref()
            .context("ffprobe not found (mint doctor)")?;
        let public = s.public_origin();
        let mut roles = vec![
            "api",
            "catalog",
            "realtime",
            "index",
            "queue-cleanup",
            "catalog-priority",
        ];
        if s.features.imports {
            roles.push("acquisition");
        }
        let lib = s.library_dir(home);
        let mut env: Vec<(String, String)> = vec![
            ("MINTD_ROLES".into(), roles.join(",")),
            ("API_LISTEN".into(), self.api_listen()),
            (
                "CATALOG_LISTEN".into(),
                format!("127.0.0.1:{}", s.ports.catalog),
            ),
            (
                "REALTIME_LISTEN".into(),
                format!("127.0.0.1:{}", s.ports.realtime),
            ),
            ("MINT_DATABASE_URL".into(), self.database_url("mint")),
            (
                "CATALOG_DATABASE_URL".into(),
                self.database_url("mint_catalog"),
            ),
            (
                "REDIS_URL".into(),
                format!(
                    "redis://:{}@127.0.0.1:{}",
                    self.secrets.get("REDIS_PASSWORD"),
                    s.ports.redis
                ),
            ),
            (
                "MEDIA_GRPC_URL".into(),
                format!("http://127.0.0.1:{}", s.ports.media),
            ),
            (
                "MINT_CATALOG_URL".into(),
                format!("http://127.0.0.1:{}", s.ports.catalog),
            ),
            ("EXISTING_MUSIC_DIR".into(), lib.display().to_string()),
            (
                "MINT_API_ACQUIRED_DIR".into(),
                home.acquired().display().to_string(),
            ),
            ("MUSIC_DIR".into(), home.acquired().display().to_string()),
            (
                "ANALYSIS_CACHE_DIR".into(),
                home.analysis_scratch().display().to_string(),
            ),
            (
                "ANALYSIS_CONCURRENCY".into(),
                s.features.analysis_concurrency.to_string(),
            ),
            ("FFMPEG_PATH".into(), ffmpeg.display().to_string()),
            ("FFPROBE_PATH".into(), ffprobe.display().to_string()),
            (
                "MINT_SIGNING_SECRET".into(),
                self.secrets.get("MINT_SIGNING_SECRET").into(),
            ),
            (
                "ENCRYPTION_KEY".into(),
                self.secrets.get("ENCRYPTION_KEY").into(),
            ),
            ("PUBLIC_ORIGIN".into(), public.clone()),
            ("ALLOWED_ORIGINS".into(), s.allowed_origins().join(",")),
            ("NATIVE_WEB_ORIGINS".into(), s.allowed_origins().join(",")),
            (
                "MINT_WEB_ROOT".into(),
                release.join("web").display().to_string(),
            ),
            ("MINT_API_BROWSER_AUTH".into(), "true".into()),
            ("MINT_API_BROWSER_AUDIO".into(), "true".into()),
            ("MINT_API_BROWSER_QUEUE".into(), "true".into()),
            ("MINTD_REALTIME_TICKET_ENDPOINT".into(), "true".into()),
            ("CATALOG_RS_YTMUSIC_SEARCH_ENABLED".into(), "true".into()),
            (
                "CATALOG_RS_YTMUSIC_CACHE_DIR".into(),
                home.ytmusic_cache().display().to_string(),
            ),
            ("MINT_CACHE_DIR".into(), home.kept().display().to_string()),
            // For a release from before Mix became a plugin, should somebody go back to one.
            ("MINT_MIX_PROGRAM".into(), release.join("bin/mint-media").display().to_string()),
            ("MINT_MIX_DIR".into(), home.mix().display().to_string()),
            ("ADMIN_EMAIL".into(), s.admin.email.trim().into()),
            ("ADMIN_NAME".into(), s.admin.name.trim().into()),
            (
                "ADMIN_PASSWORD_FILE".into(),
                home.admin_password_file().display().to_string(),
            ),
            (
                "MINT_BACKUP_STATUS".into(),
                home.backup_status().display().to_string(),
            ),
            (
                "MINT_SERVER_STATUS".into(),
                home.server_status().display().to_string(),
            ),
            (
                "MINT_UPDATE_REQUEST".into(),
                home.update_request().display().to_string(),
            ),
            ("MINT_APP_DIR".into(), home.phone_app().display().to_string()),
            ("MINT_LOCAL_PLUGINS".into(), home.local_plugins().display().to_string()),
        ];
        if public.starts_with("http://") {
            env.push((
                "MINT_API_BROWSER_AUTH_INSECURE_COOKIE".into(),
                "true".into(),
            ));
        }
        // Caddy overwrites X-Forwarded-For and the API only listens on loopback.
        env.push(("MINT_API_TRUST_PROXY".into(), "true".into()));
        if s.features.imports {
            env.extend([
                ("MINT_ACQUISITION_SOURCE".into(), "native".into()),
                ("MINT_ACQUISITION_AUTHORIZED".into(), "true".into()),
                (
                    "MINT_ACQUISITION_SCRATCH_DIR".into(),
                    home.acquisition_scratch().display().to_string(),
                ),
                // For a plugin that downloads (`plugins::SETTINGS`), and for mintd itself in releases from before
                // there were any. It keeps the verified helper program current in tools/.
                (
                    "MINT_YTDLP_TOOLS_DIR".into(),
                    home.tools().display().to_string(),
                ),
                ("MINT_YTDLP_AUTO_UPDATE".into(), "true".into()),
            ]);
            // Only there once someone signs in; the plugin looks for it each time it needs it.
            env.push((
                "MINT_YOUTUBE_COOKIES".into(),
                home.youtube_cookies().display().to_string(),
            ));
            // The music plugin needs it to read what its source sends a signed-in browser.
            if let Some(node) = self.tools.node() {
                env.push(("MINT_YTDLP_JS_RUNTIME".into(), format!("node:{}", node.display())));
            }
            if s.features.music_videos {
                env.push(("MINT_MUSIC_VIDEOS".into(), "true".into()));
            }
        }
        env.extend(crate::moved::env(home, &release, self.tools.ffmpeg.as_deref(), s.features.sing));
        if !s.features.plugins {
            env.push(("MINT_PLUGINS".into(), "false".into()));
        }
        if s.features.other_apps {
            env.push(("MINT_SUBSONIC".into(), "true".into()));
        }
        if !s.features.game_textures.trim().is_empty() {
            env.push(("MINT_GAME_TEXTURES".into(), crate::game::pack(home).display().to_string()));
        }
        let lyrics = s.features.lyrics_providers.trim();
        if lyrics == "off" {
            env.push(("MINT_LYRICS_PROVIDER".into(), "off".into()));
        } else if !lyrics.is_empty() {
            env.push(("MINT_LYRICS_PROVIDERS".into(), lyrics.into()));
        }
        if crate::assistant::connected(s) {
            env.push(("MINT_ASSISTANT_URL".into(), s.assistant.url.trim().into()));
            env.push(("MINT_ASSISTANT_MODEL".into(), s.assistant.model.trim().into()));
            env.push(("MINT_ASSISTANT_DAILY".into(), s.assistant.daily_messages.to_string()));
        }
        if s.billing.enabled && crate::billing::check(s, self.secrets.get(crate::billing::KEY)).is_ok() {
            env.push(("MINT_BILLING".into(), "true".into()));
        }
        let support = s.server.support_email.trim();
        if !support.is_empty() {
            env.push(("MINT_SUPPORT_EMAIL".into(), support.into()));
        }
        let discord = s.server.discord_app.trim();
        if !discord.is_empty() {
            env.push(("MINT_DISCORD_APP".into(), discord.into()));
        }
        let translate = s.features.translate_url.trim();
        if !translate.is_empty() {
            env.push(("MINT_TRANSLATE_URL".into(), translate.into()));
        }
        for (key, value) in self.secrets.extras() {
            env.retain(|(k, _)| k != key);
            env.push((key.clone(), value.clone()));
        }
        // Only `mint stem connect` sets these. Half a connection is none: mintd would refuse to start with it, and
        // `start` says what is missing.
        env.retain(|(name, _)| !crate::stem::FOR_THE_SERVER.contains(&name.as_str()));
        env.extend(crate::stem::environment(home, &s.stem).unwrap_or_default().into_iter().map(|(name, value)| (name.into(), value)));
        if let Some((_, roles)) = env.iter_mut().find(|(key, _)| key == "MINTD_ROLES") {
            let mut configured: Vec<_> = roles
                .split(',')
                .map(str::trim)
                .filter(|role| !role.is_empty() && *role != "spotify-import")
                .collect();
            if s.features.imports {
                configured.push("spotify-import");
            }
            *roles = configured.join(",");
        }
        for key in ["MINT_API_SPOTIFY_IMPORT", "MINT_API_SPOTIFY_UPLOAD"] {
            env.retain(|(name, _)| name != key);
            if s.features.imports {
                env.push((key.into(), "true".into()));
            }
        }
        // An explicit mint.env entry (even empty) overrides the launcher's own
        // environment; empty means unset so mintd keeps its DSP-only fallback.
        let models_dir = match self.secrets.values.get(MODELS_DIR) {
            Some(value) => Some(value.clone()),
            None => inherited_models_dir,
        };
        env.retain(|(k, _)| k != MODELS_DIR);
        if let Some(dir) = models_dir.filter(|dir| !dir.trim().is_empty()) {
            env.push((MODELS_DIR.into(), dir));
        }
        Ok(env)
    }

    pub fn caddyfile(&self) -> String {
        caddyfile(&self.settings)
    }

    pub fn status(&self, svc: Svc) -> Status {
        let endpoint = self.endpoint(svc);
        let pid = self.pid(svc);
        let state = match pid {
            None if !self.is_enabled(svc) => State::Off,
            None => State::Down,
            Some(_) if self.ready(svc) => State::Up,
            Some(_) => State::Starting,
        };
        Status {
            svc,
            state,
            pid,
            uptime: pid.and_then(proc::uptime),
            endpoint,
        }
    }

    pub fn statuses(&self) -> Vec<Status> {
        plugins::with_plugins(&self.home, &ORDER).into_iter().map(|svc| self.status(svc)).collect()
    }

    pub fn pid(&self, svc: Svc) -> Option<u32> {
        if svc == Svc::Postgres {
            let data = self.home.postgres_data();
            let text = std::fs::read_to_string(data.join("postmaster.pid")).ok()?;
            let pid: u32 = text.lines().next()?.trim().parse().ok()?;
            let data = std::fs::canonicalize(&data).ok()?;
            let marker = std::fs::read_to_string(self.postgres_marker()).ok();
            return proc::postmaster_matches(
                &text,
                &data,
                &proc::proc_info(pid),
                marker.as_deref(),
                proc::boot_id().as_deref(),
            );
        }
        let file = self.home.pid_file(svc.name());
        match svc {
            Svc::Plugin(_) => proc::read_live_script(&file),
            _ => proc::read_live_pid(&file),
        }
    }

    fn postgres_marker(&self) -> PathBuf {
        self.home.run().join("postgres.boot")
    }

    /// Records which boot and process start (clock-independent) own the new postmaster.pid.
    fn mark_postgres(&self) -> Result<()> {
        let lock = std::fs::read_to_string(self.home.postgres_data().join("postmaster.pid"))?;
        let (pid, _) = proc::postmaster_identity(&lock).context("unreadable postmaster.pid")?;
        let ticks = proc::start_time(pid).context("postmaster is not running")?;
        let boot = proc::boot_id().context("kernel boot id unavailable")?;
        let marker = proc::postmaster_marker(&boot, &lock, ticks).context("bad postmaster.pid")?;
        paths::write_private(&self.postgres_marker(), marker.as_bytes(), 0o600)?;
        Ok(())
    }

    pub fn ready(&self, svc: Svc) -> bool {
        let p = &self.settings.ports;
        match svc {
            Svc::Postgres => self.pg_ready(),
            Svc::Redis => proc::redis_ping(p.redis, self.secrets.get("REDIS_PASSWORD")),
            Svc::Media => proc::port_open(p.media),
            Svc::Plugin(id) => self.plugin_ready(id),
            Svc::Mintd => {
                proc::http_status_at(self.api_probe(), "/api/browser-auth/session", "127.0.0.1")
                    == Some(401)
                    && proc::http_status(p.catalog, "/readyz", "127.0.0.1") == Some(200)
                    && proc::http_status(p.realtime, "/healthz", "127.0.0.1") == Some(200)
            }
            Svc::Caddy => {
                if self.settings.mode() == Mode::Domain {
                    proc::port_open(80) || proc::port_open(443)
                } else {
                    proc::http_status_at(self.public_probe(), "/", "localhost").is_some()
                }
            }
            // /ready is 200 once at least one edge connection is registered.
            Svc::Cloudflared => {
                proc::http_status(p.cloudflared_metrics, "/ready", "127.0.0.1") == Some(200)
            }
        }
    }

    fn pg_ready(&self) -> bool {
        let Some(isready) = self.tools.pg("pg_isready") else {
            return proc::port_open(self.settings.ports.postgres);
        };
        let mut cmd = Command::new(isready);
        cmd.args([
            "-h",
            "127.0.0.1",
            "-p",
            &self.settings.ports.postgres.to_string(),
            "-q",
        ]);
        self.tools.with_libs(&mut cmd);
        cmd.status().map(|s| s.success()).unwrap_or(false)
    }

    fn log(&self, svc: Svc) -> PathBuf {
        self.home.log(svc.name())
    }

    /// Starts one service and waits until it is ready.
    pub fn start(&self, svc: Svc, reporter: &Reporter) -> Result<()> {
        let outdated = match (svc, self.pid(svc)) {
            (Svc::Plugin(id), Some(pid)) => self.plugin_is_outdated(id, pid),
            (Svc::Mintd, Some(_)) => self.mintd_is_outdated(),
            _ => false,
        };
        if outdated {
            self.stop(svc, reporter)?;
        }
        if self.pid(svc).is_some() && self.ready(svc) {
            reporter.line(format!("  {:<9} already running", svc.name()));
            return Ok(());
        }
        if let Some(pid) = self.pid(svc) {
            // Running but not ready: give it the normal readiness window.
            reporter.line(format!(
                "  {:<9} running (pid {pid}), waiting for readiness",
                svc.name()
            ));
            return self.wait_ready(svc, reporter);
        }
        if !self.is_enabled(svc) {
            if matches!(svc, Svc::Plugin(_)) {
                bail!("the plugin {} isn't needed with the current settings", svc.name());
            }
            bail!(
                "{} is disabled; enable it with `mint config set tunnel.enabled true`",
                svc.name()
            );
        }
        if matches!(svc, Svc::Plugin(_) | Svc::Mintd) {
            self.place_plugins(reporter)?;
        }
        self.check_port_free(svc)?;
        reporter.step(format!("Starting {}", svc.name()));
        match svc {
            Svc::Postgres => self.start_postgres(reporter)?,
            Svc::Redis => self.start_redis()?,
            Svc::Media => self.start_media()?,
            Svc::Plugin(id) => self.start_plugin(id)?,
            Svc::Mintd => self.start_mintd()?,
            Svc::Caddy => self.start_caddy()?,
            Svc::Cloudflared => self.start_cloudflared()?,
        }
        self.wait_ready(svc, reporter)?;
        if svc == Svc::Postgres {
            self.ensure_databases(reporter)?;
        }
        Ok(())
    }

    fn check_port_free(&self, svc: Svc) -> Result<()> {
        let ports: Vec<u16> = match svc {
            Svc::Mintd => {
                vec![
                    self.settings.ports.api,
                    self.settings.ports.realtime,
                    self.settings.ports.catalog,
                ]
            }
            Svc::Caddy if self.settings.mode() == Mode::Domain => vec![],
            other => vec![self.port(other)],
        };
        for port in ports {
            // A process that just ended can hold its port for a moment, while its threads go.
            let begin = Instant::now();
            while proc::port_open(port) {
                if begin.elapsed() < Duration::from_secs(1) {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                if matches!(svc, Svc::Plugin(_)) {
                    bail!("port {port} of the plugin {} is in use by another program; the next start chooses another", svc.name());
                }
                bail!(
                    "port {port} needed by {} is already in use by another program; change it in {} ([ports]) or stop that program",
                    svc.name(),
                    self.home.settings_file().display()
                );
            }
        }
        Ok(())
    }

    fn wait_ready(&self, svc: Svc, reporter: &Reporter) -> Result<()> {
        let started = Instant::now();
        let mut last_note = Instant::now();
        loop {
            if self.ready(svc) {
                reporter.line(format!(
                    "  {:<9} up ({:.1}s)",
                    svc.name(),
                    started.elapsed().as_secs_f32()
                ));
                return Ok(());
            }
            if svc != Svc::Postgres && self.pid(svc).is_none() {
                bail!(
                    "{} exited during startup{}",
                    svc.name(),
                    self.log_excerpt(svc)
                );
            }
            if started.elapsed() > svc.ready_timeout() {
                bail!(
                    "{} did not become ready within {}s{}",
                    svc.name(),
                    svc.ready_timeout().as_secs(),
                    self.log_excerpt(svc)
                );
            }
            if last_note.elapsed() > Duration::from_secs(15) {
                reporter.line(format!("  {:<9} still starting…", svc.name()));
                last_note = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    pub fn log_excerpt(&self, svc: Svc) -> String {
        let lines = proc::tail_file(&self.log(svc), 25);
        if lines.is_empty() {
            return String::new();
        }
        format!(
            "\n--- last lines of {} ---\n{}",
            self.log(svc).display(),
            lines.join("\n")
        )
    }

    pub fn stop(&self, svc: Svc, reporter: &Reporter) -> Result<()> {
        let Some(pid) = self.pid(svc) else {
            if svc == Svc::Postgres {
                let lock = self.home.postgres_data().join("postmaster.pid");
                if let Ok(text) = std::fs::read_to_string(&lock) {
                    if let Some((pid, _)) = proc::postmaster_identity(&text) {
                        if !proc::process_gone(pid) {
                            bail!(
                                "postgres: pid {pid} in {} is alive but could not be verified \
                                 as Mint's server, so it was not signalled. Check it, then stop \
                                 it with pg_ctl -D {} stop",
                                lock.display(),
                                self.home.postgres_data().display()
                            );
                        }
                    }
                }
            }
            let _ = std::fs::remove_file(self.home.pid_file(svc.name()));
            return Ok(());
        };
        reporter.step(format!("Stopping {} (pid {pid})", svc.name()));
        if svc == Svc::Postgres {
            if let Some(pg_ctl) = self.tools.pg("pg_ctl") {
                let mut cmd = Command::new(pg_ctl);
                cmd.arg("-D")
                    .arg(self.home.postgres_data())
                    .args(["-m", "fast", "-w", "-t", "60", "stop"]);
                self.tools.with_libs(&mut cmd);
                if proc::capture(&mut cmd).is_ok() {
                    return Ok(());
                }
            }
        }
        if !proc::terminate(pid, svc.stop_grace()) {
            bail!("{} (pid {pid}) did not stop", svc.name());
        }
        let _ = std::fs::remove_file(self.home.pid_file(svc.name()));
        Ok(())
    }

    pub fn start_all(&self, reporter: &Reporter) -> Result<()> {
        // An update does this before it starts anything. Here it can wait for the next time.
        if crate::moved::due(self) {
            if let Err(error) = crate::moved::bring(self, reporter) {
                reporter.line(format!("{error:#}. Mint tries again the next time it starts."));
            }
        } else {
            crate::moved::begin(&self.home);
        }
        crate::installs::settle(self, reporter);
        for line in plugins::unusable(&self.home) {
            reporter.line(line);
        }
        self.start_many(&self.enabled_services(), reporter)
    }

    pub fn start_many(&self, services: &[Svc], reporter: &Reporter) -> Result<()> {
        self.preflight()?;
        self.retire_cobalt(reporter);
        self.bring_up(services, reporter)
    }

    /// Starts them in order. With mintd come the plugins it needs, and a plugin that had to move to
    /// another port takes mintd along.
    pub fn bring_up(&self, services: &[Svc], reporter: &Reporter) -> Result<()> {
        let mut all = services.to_vec();
        let mintd = services.contains(&Svc::Mintd);
        if mintd {
            all.extend(self.wanted_plugins());
        }
        for svc in ordered(&all, false) {
            match self.start(svc, reporter) {
                // Music that is already here plays without them.
                Err(error) if matches!(svc, Svc::Plugin(_)) && mintd => {
                    reporter.line(format!("{} did not start; Mint runs without it for now: {error:#}", svc.name()));
                }
                done => done?,
            }
            if matches!(svc, Svc::Plugin(_)) && !mintd && self.mintd_is_outdated() {
                self.start(Svc::Mintd, reporter)?;
            }
        }
        Ok(())
    }

    pub fn stop_many(&self, services: &[Svc], reporter: &Reporter) -> Result<()> {
        let mut errors = Vec::new();
        for svc in ordered(services, true) {
            if let Err(error) = self.stop(svc, reporter) {
                errors.push(error.to_string());
            }
        }
        if !errors.is_empty() {
            bail!(errors.join("; "));
        }
        Ok(())
    }

    pub fn stop_all(&self, reporter: &Reporter) -> Result<()> {
        self.retire_cobalt(reporter);
        self.stop_many(&plugins::with_plugins(&self.home, &ORDER), reporter)
    }

    /// Stops the self-hosted Cobalt that older launchers ran; imports now use
    /// mintd's built-in downloader. Leftover files are reported, never deleted.
    fn retire_cobalt(&self, reporter: &Reporter) {
        let pid_file = self.home.pid_file("cobalt");
        if let Some(pid) = proc::read_live_pid(&pid_file) {
            reporter.step(format!("Stopping retired Cobalt (pid {pid})"));
            proc::terminate(pid, Duration::from_secs(10));
        }
        let _ = std::fs::remove_file(&pid_file);
        let leftovers: Vec<String> = ["cobalt", "cache/cobalt-scratch", "config/cobalt-keys.json"]
            .iter()
            .map(|rel| self.home.join(rel))
            .filter(|path| std::fs::symlink_metadata(path).is_ok())
            .map(|path| path.display().to_string())
            .collect();
        if !leftovers.is_empty() {
            reporter.line(format!(
                "Cobalt is no longer used; you may delete: {}",
                leftovers.join(", ")
            ));
        }
    }

    fn preflight(&self) -> Result<()> {
        self.settings.validate()?;
        crate::billing::check(&self.settings, self.secrets.get(crate::billing::KEY))?;
        if self.release().is_none() {
            bail!(
                "Mint is not built yet — run `mint update` (or `mint start`, which builds first)"
            );
        }
        if self.tools.caddy.is_none() {
            bail!("Caddy is required (it serves the site and live updates) — run `mint doctor --install`");
        }
        if self.settings.tunnel.enabled {
            if self.tools.cloudflared.is_none() {
                bail!("the Cloudflare Tunnel is enabled but cloudflared ≥ 2025.4 was not found — run `mint doctor --install`");
            }
            if !crate::tunnel::has_token(&self.home) {
                bail!(
                    "the Cloudflare Tunnel is enabled but no token is saved — run `mint config tunnel-token` (reads it from stdin) to create {}",
                    self.home.tunnel_token_file().display()
                );
            }
        }
        Ok(())
    }

    // ----- individual services -------------------------------------------------

    fn start_postgres(&self, reporter: &Reporter) -> Result<()> {
        let data = self.home.postgres_data();
        let pg = |tool: &str| {
            self.tools
                .pg(tool)
                .with_context(|| format!("PostgreSQL tool {tool} not found (mint doctor)"))
        };
        if !data.join("PG_VERSION").exists() {
            reporter.line("  initialising database cluster");
            if data.exists() {
                std::fs::remove_dir_all(&data)?;
            }
            let pwfile = self.home.config_dir().join(".pg-initdb-pw");
            paths::write_private(
                &pwfile,
                self.secrets.get("POSTGRES_PASSWORD").as_bytes(),
                0o600,
            )?;
            let mut cmd = Command::new(pg("initdb")?);
            cmd.arg("-D")
                .arg(&data)
                .args([
                    "-U",
                    "mint",
                    "--auth=scram-sha-256",
                    "-E",
                    "UTF8",
                    "--locale=C",
                ])
                .arg(format!("--pwfile={}", pwfile.display()));
            if let Some(share) = &self.tools.pg_share {
                cmd.arg("-L").arg(share);
            }
            self.tools.with_libs(&mut cmd);
            let result =
                proc::run_logged(&mut cmd, &Reporter::Quiet, Some(&self.log(Svc::Postgres)));
            let _ = std::fs::remove_file(&pwfile);
            result.with_context(|| format!("initdb failed{}", self.log_excerpt(Svc::Postgres)))?;
            paths::set_mode(&data, 0o700)?;
        }
        if self.pid(Svc::Postgres).is_none()
            && clear_stale_postmaster(&data.join("postmaster.pid"), proc::proc_info)?
        {
            reporter.line("  removed stale postmaster.pid");
        }
        let mut cmd = Command::new(pg("pg_ctl")?);
        cmd.arg("-D")
            .arg(&data)
            .arg("-l")
            .arg(self.log(Svc::Postgres))
            .arg("-o")
            // PostgreSQL's own defaults suit a tiny server with a spinning disk: sorting a library of some thousand songs
            // would go through files, and indexes would look slower than reading whole tables.
            .arg(format!(
                "-p {} -c listen_addresses=127.0.0.1 -c unix_socket_directories='' -c shared_buffers=256MB -c work_mem=16MB -c random_page_cost=1.1 -c jit=off",
                self.settings.ports.postgres
            ))
            .args(["-w", "-t", "60", "start"]);
        self.tools.with_libs(&mut cmd);
        cmd.env("LANG", "C.UTF-8");
        proc::capture(&mut cmd).with_context(|| {
            format!(
                "PostgreSQL did not start{}",
                self.log_excerpt(Svc::Postgres)
            )
        })?;
        self.mark_postgres()
            .context("PostgreSQL started but its identity could not be recorded")?;
        Ok(())
    }

    pub fn psql(&self, db: &str, sql: &str) -> Result<String> {
        let psql = self.tools.pg("psql").context("psql not found")?;
        let mut cmd = Command::new(psql);
        cmd.args([
            "-h",
            "127.0.0.1",
            "-p",
            &self.settings.ports.postgres.to_string(),
            "-U",
            "mint",
            "-d",
            db,
        ])
        .args(["-v", "ON_ERROR_STOP=1", "-tAc", sql])
        .env("PGPASSWORD", self.secrets.get("POSTGRES_PASSWORD"))
        .env("PGCONNECT_TIMEOUT", "10");
        self.tools.with_libs(&mut cmd);
        proc::capture(&mut cmd)
    }

    /// Replaces an account's password with a random one and ends its sessions.
    pub fn reset_password(&self, email: &str) -> Result<PasswordReset> {
        let password = config::random_password(20)?;
        // Only the hash is passed to psql: command lines are visible to other users.
        let row = self
            .psql("mint", &reset_password_sql(email, &hash_password(&password)?))
            .context("Could not reset the password. Mint must be running: try `mint start`")?;
        let (status, email) = row.split_once('|').with_context(|| {
            format!("no account uses {email}; pass its email: mint reset-password you@example.com")
        })?;
        Ok(PasswordReset {
            email: email.to_string(),
            status: status.to_string(),
            password,
        })
    }

    pub fn ensure_databases(&self, reporter: &Reporter) -> Result<()> {
        for db in ["mint", "mint_catalog"] {
            let exists = self.psql(
                "postgres",
                &format!("SELECT 1 FROM pg_database WHERE datname = '{db}'"),
            )?;
            if exists.trim() != "1" {
                reporter.line(format!("  creating database {db}"));
                self.psql("postgres", &format!("CREATE DATABASE {db} OWNER mint"))?;
            }
        }
        Ok(())
    }

    pub fn pg_tool_command(&self, tool: &str) -> Result<Command> {
        let program = self
            .tools
            .pg(tool)
            .with_context(|| format!("{tool} not found"))?;
        let mut cmd = Command::new(program);
        cmd.args([
            "-h",
            "127.0.0.1",
            "-p",
            &self.settings.ports.postgres.to_string(),
            "-U",
            "mint",
        ])
        .env("PGPASSWORD", self.secrets.get("POSTGRES_PASSWORD"));
        self.tools.with_libs(&mut cmd);
        Ok(cmd)
    }

    fn start_redis(&self) -> Result<()> {
        let redis = self
            .tools
            .redis_server
            .as_ref()
            .context("redis-server not found (mint doctor)")?;
        let conf = self.home.run().join("redis.conf");
        let text = format!(
            "bind 127.0.0.1\nprotected-mode yes\nport {}\ndir {}\nappendonly yes\nsave 900 1\n\
             daemonize no\nrequirepass {}\nloglevel notice\n",
            self.settings.ports.redis,
            self.home.redis_data().display(),
            self.secrets.get("REDIS_PASSWORD"),
        );
        paths::write_private(&conf, text.as_bytes(), 0o600)?;
        let mut cmd = self.base_command(redis);
        cmd.arg(&conf).current_dir(self.home.redis_data());
        self.tools.with_libs(&mut cmd);
        proc::spawn_service(
            &mut cmd,
            &self.log(Svc::Redis),
            &self.home.pid_file("redis"),
        )?;
        Ok(())
    }

    fn start_media(&self) -> Result<()> {
        let release = self.release().context("no release installed")?;
        let ffmpeg = self
            .tools
            .ffmpeg
            .as_ref()
            .context("ffmpeg not found (mint doctor)")?;
        // mint-media refuses an MP3 cache that other users can read.
        std::fs::create_dir_all(self.home.mp3_cache())?;
        paths::set_mode(&self.home.mp3_cache(), 0o700)?;
        let mut cmd = self.base_command(&release.join("bin/mint-media"));
        cmd.current_dir(self.home.run())
            .env(
                "MEDIA_GRPC_LISTEN",
                format!("127.0.0.1:{}", self.settings.ports.media),
            )
            .env("MUSIC_DIR", self.settings.library_dir(&self.home))
            .env("MEDIA_ACQUIRED_DIR", self.home.acquired())
            .env("MEDIA_MP3_CACHE_DIR", self.home.mp3_cache())
            .env("MEDIA_MP3_FFMPEG", ffmpeg);
        proc::spawn_service(
            &mut cmd,
            &self.log(Svc::Media),
            &self.home.pid_file("media"),
        )?;
        Ok(())
    }

    fn start_plugin(&self, id: &'static str) -> Result<()> {
        let svc = Svc::Plugin(id);
        // Where it keeps downloads until mintd has them.
        std::fs::create_dir_all(self.home.acquisition_scratch())?;
        paths::set_mode(&self.home.acquisition_scratch(), 0o700)?;
        let pid = proc::spawn_service(&mut self.plugin_command(id)?, &self.log(svc), &self.home.pid_file(id))?;
        self.note_start(svc, pid)
    }

    fn start_mintd(&self) -> Result<()> {
        let release = self.release().context("no release installed")?;
        self.ensure_admin_password()?;
        for dir in [
            self.home.analysis_scratch(),
            self.home.acquisition_scratch(),
        ] {
            std::fs::create_dir_all(&dir)?;
            paths::set_mode(&dir, 0o700)?;
        }
        std::fs::create_dir_all(self.settings.library_dir(&self.home))?;
        // Only decoration, so Mint starts without them too.
        match crate::game::refresh(&self.home, &self.settings.features.game_textures) {
            Ok(Some(done)) => println!("{done}"),
            Ok(None) => {}
            Err(failure) => println!("Game textures unavailable: {failure:#}"),
        }
        let mut cmd = self.base_command(&release.join("bin/mintd"));
        in_local_time(&mut cmd);
        cmd.current_dir(self.home.run())
            .envs(self.mintd_env(&release)?);
        let pid = proc::spawn_service(
            &mut cmd,
            &self.log(Svc::Mintd),
            &self.home.pid_file("mintd"),
        )?;
        self.note_start(Svc::Mintd, pid)
    }

    fn start_caddy(&self) -> Result<()> {
        let caddy = self
            .tools
            .caddy
            .as_ref()
            .context("caddy not found (mint doctor)")?;
        let file = self.home.run().join("Caddyfile");
        paths::write_private(&file, self.caddyfile().as_bytes(), 0o600)?;
        let data = self.home.caddy_data();
        let mut cmd = self.base_command(caddy);
        cmd.args(["run", "--adapter", "caddyfile", "--config"])
            .arg(&file)
            .current_dir(self.home.run())
            .env("XDG_DATA_HOME", &data)
            .env("XDG_CONFIG_HOME", data.join("config"));
        proc::spawn_service(
            &mut cmd,
            &self.log(Svc::Caddy),
            &self.home.pid_file("caddy"),
        )?;
        Ok(())
    }

    /// Command line for the connector. The token stays in its 0600 file: it is not an argument
    /// and not in the (cleared) environment, so `ps` and /proc/<pid>/environ never show it.
    pub fn cloudflared_command(&self) -> Result<Command> {
        let cloudflared = self
            .tools
            .cloudflared
            .as_ref()
            .context("cloudflared not found (mint doctor)")?;
        let empty_config = self.home.run().join("cloudflared.yml");
        paths::write_private(
            &empty_config,
            b"# Generated by the mint launcher: the tunnel is configured in Cloudflare.\n{}\n",
            0o600,
        )?;
        let mut cmd = self.base_command(cloudflared);
        cmd.args(crate::tunnel::cloudflared_args(
            &self.home.tunnel_token_file(),
            &empty_config,
            self.settings.ports.cloudflared_metrics,
        ))
        .current_dir(self.home.run());
        Ok(cmd)
    }

    fn start_cloudflared(&self) -> Result<()> {
        let mut cmd = self.cloudflared_command()?;
        proc::spawn_service(
            &mut cmd,
            &self.log(Svc::Cloudflared),
            &self.home.pid_file("cloudflared"),
        )?;
        Ok(())
    }

    /// Replaces a connector that runs but reaches nobody. Doesn't wait: the supervisor looks again.
    pub fn restart_tunnel(&self, reporter: &Reporter) -> Result<()> {
        self.stop(Svc::Cloudflared, reporter)?;
        self.check_port_free(Svc::Cloudflared)?;
        self.start_cloudflared()
    }

    /// Creates the first-admin password file once; returns it if it was just generated.
    pub fn ensure_admin_password(&self) -> Result<Option<String>> {
        let path = self.home.admin_password_file();
        if path.exists() {
            paths::set_mode(&path, 0o600)?;
            return Ok(None);
        }
        let password = config::random_password(20)?;
        paths::write_private(&path, password.as_bytes(), 0o600)?;
        Ok(Some(password))
    }
}

pub struct PasswordReset {
    pub email: String,
    pub status: String,
    pub password: String,
}

fn hash_password(password: &str) -> Result<String> {
    use argon2::password_hash::{PasswordHasher, SaltString};
    let failed = |error| anyhow::anyhow!("cannot hash the password: {error}");
    let salt = SaltString::encode_b64(&config::random_bytes(16)?).map_err(failed)?;
    Ok(argon2::Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(failed)?
        .to_string())
}

/// Prints `status|email` when an account matched, and nothing otherwise.
fn reset_password_sql(email: &str, hash: &str) -> String {
    let quote = |value: &str| format!("'{}'", value.replace('\'', "''"));
    format!(
        "WITH account AS (UPDATE users SET password_hash={}, updated_at=now() \
         WHERE lower(email)=lower({}) RETURNING id, email, status), \
         ended AS (DELETE FROM sessions USING account WHERE sessions.user_id=account.id) \
         SELECT status, email FROM account",
        quote(hash),
        quote(email.trim())
    )
}

fn system_path() -> String {
    std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .filter(|dir| !dir.starts_with("/mnt/"))
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>()
                .join(":")
        })
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into())
}

pub fn caddyfile(settings: &Settings) -> String {
    let p = &settings.ports;
    let proxy = |port: u16| {
        format!(
            "\t\treverse_proxy 127.0.0.1:{port} {{\n\
             \t\t\theader_up X-Forwarded-For {{remote_host}}\n\
             \t\t\theader_up X-Forwarded-Host {{http.request.hostport}}\n\
             \t\t\theader_up X-Forwarded-Proto {{scheme}}\n\
             \t\t\theader_up X-Real-IP {{remote_host}}\n\
             \t\t\theader_up -Forwarded\n\
             \t\t}}\n"
        )
    };
    let routes = format!(
        "\tencode zstd gzip\n\n\t@realtime path /ws /api/realtime/ticket\n\thandle @realtime {{\n{}\t}}\n\n\thandle {{\n{}\t}}\n",
        proxy(p.realtime),
        proxy(p.api)
    );
    let log = "\tlog {\n\t\tformat filter {\n\t\t\twrap console\n\t\t\tfields {\n\
               \t\t\t\trequest>uri replace REDACTED\n\
               \t\t\t\trequest>headers>Cookie delete\n\
               \t\t\t\trequest>headers>Authorization delete\n\
               \t\t\t\trequest>headers>Referer delete\n\t\t\t}\n\t\t}\n\t}\n";
    match settings.mode() {
        Mode::Domain => format!(
            "# Generated by the mint launcher; edits are overwritten.\n{{\n\tadmin off\n{log}}}\n\n{} {{\n{routes}}}\n",
            settings.server.domain.trim()
        ),
        // A tunnel origin binds to loopback: only cloudflared on this host reaches it.
        Mode::Lan => format!(
            "# Generated by the mint launcher; edits are overwritten.\n{{\n\tadmin off\n\tauto_https off\n{log}}}\n\nhttp://:{} {{\n\tbind {}\n{routes}}}\n",
            settings.server.port,
            settings.caddy_bind()
        ),
        // Cloudflare terminates TLS and also serves plain HTTP; Cf-Visitor reports what the visitor used.
        Mode::Tunnel => format!(
            "# Generated by the mint launcher; edits are overwritten.\n{{\n\tadmin off\n\tauto_https off\n{log}}}\n\nhttp://:{} {{\n\tbind {}\n\t@insecure header Cf-Visitor `*\"scheme\":\"http\"}}`\n\tredir @insecure https://{{host}}{{uri}} 308\n\theader Strict-Transport-Security \"max-age=31536000\"\n\n{routes}}}\n",
            settings.server.port,
            settings.caddy_bind()
        ),
    }
}

/// Desired state, remembered so the service supervisor only revives services the operator wants up.
pub fn set_desired(home: &Home, up: bool) -> Result<()> {
    paths::write_private(
        &home.run().join("desired"),
        if up { b"up\n" } else { b"down\n" },
        0o600,
    )?;
    Ok(())
}

pub fn desired_up(home: &Home) -> bool {
    std::fs::read_to_string(home.run().join("desired"))
        .map(|s| s.trim() == "up")
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_and_stop_order() {
        assert_eq!(
            ordered(&[Svc::Caddy, Svc::Postgres, Svc::Mintd, Svc::Redis], false),
            vec![Svc::Postgres, Svc::Redis, Svc::Mintd, Svc::Caddy]
        );
        assert_eq!(
            ordered(&APP, true),
            vec![Svc::Caddy, Svc::Mintd, Svc::Media]
        );
        assert_eq!(Svc::parse("mintd"), Some(Svc::Mintd));
        assert_eq!(Svc::parse("nope"), None);
    }

    #[test]
    fn password_reset_quotes_the_email_and_hashes_the_password() {
        let sql = reset_password_sql(" o'neil@example.com ", "$argon2id$hash");
        assert!(sql.contains("lower(email)=lower('o''neil@example.com')"));
        assert!(sql.contains("password_hash='$argon2id$hash'"));
        let hash = hash_password("correct horse").unwrap();
        assert!(hash.starts_with("$argon2id$") && !hash.contains("correct horse"));
    }

    fn ctx(settings: Settings) -> Ctx {
        let tools = Toolset {
            ffmpeg: Some("/usr/bin/ffmpeg".into()),
            ffprobe: Some("/usr/bin/ffprobe".into()),
            caddy: Some("/usr/bin/caddy".into()),
            ..Toolset::default()
        };
        let secrets = Secrets::parse(
            "POSTGRES_PASSWORD=pg\nREDIS_PASSWORD=rd\nMINT_SIGNING_SECRET=0123456789abcdef0123456789abcdef\nENCRYPTION_KEY=test-key\nSPOTIFY_CLIENT_ID=test-id\nSPOTIFY_CLIENT_SECRET=test-secret\nSPOTIFY_API_MODE=development\nMINT_MUSIXMATCH_API_KEY=mx\n",
        )
        .unwrap();
        Ctx {
            home: Home {
                root: "/srv/m".into(),
            },
            settings,
            secrets,
            tools,
        }
    }

    fn env_map(ctx: &Ctx) -> std::collections::BTreeMap<String, String> {
        ctx.mintd_env(Path::new("/srv/m/releases/abc"))
            .unwrap()
            .into_iter()
            .collect()
    }

    #[test]
    fn only_a_whole_connection_with_stem_reaches_the_server() {
        let mut ctx = ctx(Settings::default());
        ctx.secrets.values.insert("MINT_STEM_ISSUER".into(), "https://stem.example.org".into());
        assert!(!env_map(&ctx).keys().any(|key| key.starts_with("MINT_STEM_")), "one from mint.env alone would stop mintd");
        ctx.settings.stem.issuer = "https://stem.example.org".into();
        ctx.settings.stem.client_id = "mint".into();
        assert!(!env_map(&ctx).keys().any(|key| key.starts_with("MINT_STEM_")), "its secret is missing");
    }

    #[test]
    fn lan_env_uses_insecure_cookie_behind_caddy() {
        let mut settings = Settings::default();
        settings.server.public_url = "http://192.168.1.5:8080".into();
        let env = env_map(&ctx(settings.clone()));
        assert_eq!(env["PUBLIC_ORIGIN"], "http://192.168.1.5:8080");
        assert_eq!(env["MINT_API_BROWSER_AUTH_INSECURE_COOKIE"], "true");
        assert_eq!(env["MINT_API_TRUST_PROXY"], "true");
        assert_eq!(env["API_LISTEN"], "127.0.0.1:59080");
        let roles: Vec<_> = env["MINTD_ROLES"].split(',').collect();
        assert!(roles.contains(&"acquisition"));
        assert!(roles.contains(&"index"));
        assert!(roles.contains(&"spotify-import"));
        assert_eq!(env["MINT_API_SPOTIFY_IMPORT"], "true");
        assert_eq!(env["MINT_API_SPOTIFY_UPLOAD"], "true");
        assert_eq!(env["MINT_WEB_ROOT"], "/srv/m/releases/abc/web");
        assert_eq!(env["MINT_MUSIXMATCH_API_KEY"], "mx");
        assert_eq!(env["ENCRYPTION_KEY"], "test-key");
        assert_eq!(env["SPOTIFY_CLIENT_ID"], "test-id");
        assert_eq!(env["SPOTIFY_CLIENT_SECRET"], "test-secret");
        assert_eq!(env["SPOTIFY_API_MODE"], "development");
        assert!(env["CATALOG_DATABASE_URL"].ends_with("/mint_catalog"));
        assert_eq!(env["MINT_ACQUISITION_SOURCE"], "native");
        assert_eq!(
            env["MINT_ACQUISITION_SCRATCH_DIR"],
            "/srv/m/cache/acquisition"
        );
        assert_eq!(env["MINT_YTDLP_TOOLS_DIR"], "/srv/m/tools");
        assert!(!env.contains_key("MINT_MUSIC_VIDEOS"), "off by default");
        assert!(!env.contains_key("MINT_TRANSLATE_URL"), "off by default");
        assert!(!env.contains_key("MINT_SUBSONIC"), "off by default");
        assert!(!env.contains_key("MINT_PLUGINS"), "on unless turned off");

        assert!(!env.contains_key("MINT_SING"), "off by default");
        assert_eq!(env["MINT_MIX_PROGRAM"], "/srv/m/releases/abc/bin/mint-media");
        assert_eq!(env["MINT_MIX_DIR"], "/srv/m/cache/mix");

        settings.features.music_videos = true;
        settings.features.translate_url = "http://127.0.0.1:5000".into();
        settings.features.other_apps = true;
        settings.features.plugins = false;
        let on = env_map(&ctx(settings.clone()));
        assert_eq!(on["MINT_MUSIC_VIDEOS"], "true");
        assert_eq!(on["MINT_PLUGINS"], "false");
        assert_eq!(on["MINT_TRANSLATE_URL"], "http://127.0.0.1:5000");
        settings.features.imports = false;
        let env = env_map(&ctx(settings));
        assert_eq!(env["API_LISTEN"], "127.0.0.1:59080");
        let roles: Vec<_> = env["MINTD_ROLES"].split(',').collect();
        assert!(!roles.contains(&"acquisition"));
        assert!(!roles.contains(&"spotify-import"));
        assert!(!env.contains_key("MINT_API_SPOTIFY_IMPORT"));
        assert!(!env.contains_key("MINT_API_SPOTIFY_UPLOAD"));
        assert!(!env.contains_key("MINT_ACQUISITION_SOURCE"));
        assert!(!env.contains_key("MINT_MUSIC_VIDEOS"), "nothing could fetch them");
        assert_eq!(env["MINT_SUBSONIC"], "true");
    }

    #[test]
    fn spotify_flags_follow_imports_even_with_extra_environment() {
        let mut context = ctx(Settings::default());
        context
            .secrets
            .values
            .insert("MINT_API_SPOTIFY_IMPORT".into(), "false".into());
        context
            .secrets
            .values
            .insert("MINT_API_SPOTIFY_UPLOAD".into(), "false".into());
        context
            .secrets
            .values
            .insert("MINTD_ROLES".into(), "api,custom".into());
        assert_eq!(env_map(&context)["MINT_API_SPOTIFY_IMPORT"], "true");
        assert_eq!(env_map(&context)["MINT_API_SPOTIFY_UPLOAD"], "true");
        assert_eq!(
            env_map(&context)["MINTD_ROLES"],
            "api,custom,spotify-import"
        );

        context.settings.features.imports = false;
        context
            .secrets
            .values
            .insert("MINT_API_SPOTIFY_IMPORT".into(), "true".into());
        context
            .secrets
            .values
            .insert("MINT_API_SPOTIFY_UPLOAD".into(), "true".into());
        context
            .secrets
            .values
            .insert("MINTD_ROLES".into(), "api,spotify-import,custom".into());
        assert!(!env_map(&context).contains_key("MINT_API_SPOTIFY_IMPORT"));
        assert!(!env_map(&context).contains_key("MINT_API_SPOTIFY_UPLOAD"));
        assert_eq!(env_map(&context)["MINTD_ROLES"], "api,custom");
    }

    #[test]
    fn spotify_api_mode_passes_through_without_a_launcher_default() {
        let mut context = ctx(Settings::default());
        context.secrets.values.remove("SPOTIFY_API_MODE");
        assert!(!env_map(&context).contains_key("SPOTIFY_API_MODE"));
        for mode in ["", "development", "extended"] {
            context
                .secrets
                .values
                .insert("SPOTIFY_API_MODE".into(), mode.into());
            assert_eq!(env_map(&context)["SPOTIFY_API_MODE"], mode);
        }
    }

    #[test]
    fn models_dir_passes_through_with_mint_env_precedence() {
        let release = Path::new("/srv/m/releases/abc");
        let models = |ctx: &Ctx, inherited: Option<&str>| {
            ctx.mintd_env_with(release, inherited.map(str::to_string))
                .unwrap()
                .into_iter()
                .filter(|(k, _)| k == MODELS_DIR)
                .map(|(_, v)| v)
                .collect::<Vec<_>>()
        };
        let plain = ctx(Settings::default());
        assert!(models(&plain, None).is_empty());
        assert!(models(&plain, Some("  ")).is_empty());
        assert_eq!(models(&plain, Some("/opt/models")), vec!["/opt/models"]);

        let mut configured = ctx(Settings::default());
        configured
            .secrets
            .values
            .insert(MODELS_DIR.into(), "/srv/m/models".into());
        assert_eq!(models(&configured, None), vec!["/srv/m/models"]);
        assert_eq!(
            models(&configured, Some("/opt/models")),
            vec!["/srv/m/models"]
        );

        configured
            .secrets
            .values
            .insert(MODELS_DIR.into(), String::new());
        assert!(models(&configured, Some("/opt/models")).is_empty());
    }

    #[test]
    fn domain_env_is_secure() {
        let mut settings = Settings::default();
        settings.server.domain = "music.example.com".into();
        let env = env_map(&ctx(settings.clone()));
        assert_eq!(env["PUBLIC_ORIGIN"], "https://music.example.com");
        assert_eq!(env["ALLOWED_ORIGINS"], "https://music.example.com");
        assert!(!env.contains_key("MINT_API_BROWSER_AUTH_INSECURE_COOKIE"));
        let file = caddyfile(&settings);
        assert!(file.contains("music.example.com {"));
        assert!(file.contains("@realtime path /ws /api/realtime/ticket"));
        assert!(!file.contains("auto_https off"));
    }

    #[test]
    fn lan_caddyfile_binds_port() {
        let mut settings = Settings::default();
        settings.server.port = 8088;
        settings.server.bind = "0.0.0.0".into();
        let file = caddyfile(&settings);
        assert!(file.contains("http://:8088 {\n\tbind 0.0.0.0"));
        assert!(file.contains("auto_https off"));
        assert!(file.contains("reverse_proxy 127.0.0.1:59081"));
        assert!(file.contains("reverse_proxy 127.0.0.1:59080"));
    }

    #[test]
    fn tunnel_mode_keeps_caddy_on_loopback_and_token_out_of_the_command() {
        let mut settings = Settings::default();
        settings.server.bind = "0.0.0.0".into();
        settings.server.port = 8088;
        assert_eq!(ctx(settings.clone()).enabled_services().len(), 5);
        assert_eq!(
            ctx(settings.clone()).status(Svc::Cloudflared).state,
            State::Off
        );

        settings.tunnel.enabled = true;
        settings.tunnel.hostname = "music.example.com".into();
        let file = caddyfile(&settings);
        assert!(
            file.contains("http://:8088 {\n\tbind 127.0.0.1\n"),
            "{file}"
        );
        assert!(file.contains("auto_https off"));
        assert!(
            file.contains("redir @insecure https://{host}{uri} 308"),
            "{file}"
        );
        assert!(file.contains("Strict-Transport-Security"));

        let mut c = ctx(settings);
        let env = env_map(&c);
        assert_eq!(env["PUBLIC_ORIGIN"], "https://music.example.com");
        assert_eq!(env["ALLOWED_ORIGINS"], "https://music.example.com");
        assert!(!env.contains_key("MINT_API_BROWSER_AUTH_INSECURE_COOKIE"));
        assert_eq!(c.enabled_services().last(), Some(&Svc::Cloudflared));
        assert!(c.endpoint(Svc::Cloudflared).contains("127.0.0.1:8088"));

        let scratch = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-scratch/cloudflared cmd 'q'");
        let _ = std::fs::remove_dir_all(&scratch);
        c.home = Home {
            root: scratch.clone(),
        };
        std::fs::create_dir_all(c.home.run()).unwrap();
        c.tools.cloudflared = Some("/usr/bin/cloudflared".into());
        let token = "eyJhIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInQiOiJhYmNkZWYiLCJzIjoic2VjcmV0In0=";
        crate::tunnel::save_token(&c.home, token).unwrap();
        let cmd = c.cloudflared_command().unwrap();
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(&args[..2], ["tunnel", "--no-autoupdate"]);
        assert!(args.windows(2).any(|w| w == ["--protocol", "http2"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--metrics", "127.0.0.1:59083"]));
        let run = args.iter().position(|a| a == "run").unwrap();
        assert_eq!(
            args[run + 1..],
            [
                "--token-file".to_string(),
                c.home.tunnel_token_file().display().to_string()
            ]
        );
        assert!(args.iter().all(|a| !a.contains(token)));
        for (key, value) in cmd.get_envs() {
            assert!(!key.to_string_lossy().contains("TUNNEL"));
            assert!(value.is_none_or(|v| !v.to_string_lossy().contains(token)));
        }
        let config = std::fs::read_to_string(c.home.run().join("cloudflared.yml")).unwrap();
        assert!(!config.contains(token));
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn uncertain_live_postmaster_lock_is_kept() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-scratch/postmaster-lock");
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("postmaster.pid");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        // Written this boot for a different port, naming a live process whose identity
        // cannot be confirmed: the lock must survive and startup must stop.
        let body = format!("4242\n{}\n{now}\n59999\n", dir.display());
        std::fs::write(&lock, &body).unwrap();
        let live = |_| proc::ProcInfo {
            alive: true,
            ..Default::default()
        };
        assert!(clear_stale_postmaster(&lock, live).is_err());
        assert_eq!(std::fs::read_to_string(&lock).unwrap(), body);
        // Recorded long before any plausible boot: still alive, so still kept.
        let ancient = format!("4242\n{}\n1\n59999\n", dir.display());
        std::fs::write(&lock, &ancient).unwrap();
        assert!(clear_stale_postmaster(&lock, live).is_err());
        let unknown = |_| proc::ProcInfo::default();
        assert!(
            clear_stale_postmaster(&lock, unknown).is_err(),
            "status unreadable"
        );
        assert_eq!(std::fs::read_to_string(&lock).unwrap(), ancient);

        let dead = |_| proc::ProcInfo {
            gone: true,
            ..Default::default()
        };
        assert!(clear_stale_postmaster(&lock, dead).unwrap());
        assert!(!lock.exists());
        assert!(!clear_stale_postmaster(&lock, dead).unwrap());
    }
}
