use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::paths::{self, Home};

pub const DEFAULT_REPO: &str = "mint-audio/mint";

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub server: Server,
    pub ports: Ports,
    pub admin: Admin,
    pub music: Music,
    pub features: Features,
    pub assistant: Assistant,
    pub billing: Billing,
    #[serde(skip_serializing_if = "is_unset")]
    pub stem: crate::stem::Settings,
    pub updates: Updates,
    pub backups: Backups,
    pub github: Github,
    pub tunnel: Tunnel,
    pub tools: Tools,
}

/// Not in the file before somebody connects, so that a launcher from before can read it too.
fn is_unset(stem: &crate::stem::Settings) -> bool {
    *stem == crate::stem::Settings::default()
}

/// Selling memberships through the owner's Stripe account. `mint billing login` turns it on; its keys are in mint.env.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Billing {
    pub enabled: bool,
}

/// The AI service behind Mint's assistant. Its key is `MINT_ASSISTANT_KEY` in mint.env; `mint assistant login` fills
/// in all of it. Without an address and a model, Mint shows no assistant.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Assistant {
    /// Address of an OpenAI-compatible API, e.g. https://api.openai.com/v1 or http://127.0.0.1:11434/v1.
    pub url: String,
    pub model: String,
    /// The most messages one member may send a day, so that the bill stays small.
    pub daily_messages: u32,
}

impl Default for Assistant {
    fn default() -> Self {
        Self { url: String::new(), model: String::new(), daily_messages: 100 }
    }
}

/// Cloudflare Tunnel: public HTTPS at Cloudflare, outbound-only from this server. The connector
/// token is kept in `config/cloudflared-token` (0600), never in this file.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Tunnel {
    pub enabled: bool,
    /// Public hostname routed to this tunnel in Cloudflare, e.g. music.example.com.
    pub hostname: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    /// Address the public web port listens on. `0.0.0.0` = whole LAN.
    pub bind: String,
    /// Public HTTP port in LAN mode.
    pub port: u16,
    /// Leave empty to auto-detect `http://<lan-ip>:<port>`.
    pub public_url: String,
    /// When set, Caddy serves https://<domain> on ports 80/443 with automatic certificates.
    pub domain: String,
    /// Where people who need help can write to; shown on the support page. Empty = not shown.
    pub support_email: String,
    /// The id of a Discord application. The Windows app then can show what somebody plays on Discord. Empty = off.
    pub discord_app: String,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0".into(),
            port: 8080,
            public_url: String::new(),
            domain: String::new(),
            support_email: String::new(),
            discord_app: String::new(),
        }
    }
}

/// Internal loopback ports. Defaults avoid the usual system service ports.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Ports {
    pub postgres: u16,
    pub redis: u16,
    pub media: u16,
    pub api: u16,
    pub realtime: u16,
    pub catalog: u16,
    /// cloudflared readiness/metrics endpoint (tunnel mode only).
    pub cloudflared_metrics: u16,
    /// Retired Cobalt port; read from older mint.toml files and dropped on save.
    #[serde(rename = "cobalt", skip_serializing)]
    pub legacy_cobalt: Option<u16>,
}

impl Ports {
    pub fn all(&self) -> Vec<u16> {
        vec![
            self.postgres,
            self.redis,
            self.media,
            self.api,
            self.realtime,
            self.catalog,
            self.cloudflared_metrics,
        ]
    }
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            postgres: 54329,
            redis: 63799,
            media: 59051,
            api: 59080,
            realtime: 59081,
            catalog: 59082,
            cloudflared_metrics: 59083,
            legacy_cobalt: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Admin {
    pub email: String,
    pub name: String,
}

impl Default for Admin {
    fn default() -> Self {
        Self {
            email: "admin@mint.local".into(),
            name: "Admin".into(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Music {
    /// Existing library to index (read-only). Empty = `<home>/data/music/library`.
    pub library_dir: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Sing {
    #[default]
    Basic,
    Demucs,
    Roformer,
}

impl Sing {
    fn is_basic(&self) -> bool {
        *self == Sing::Basic
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Features {
    /// Lets members request songs that aren't in the library and import playlists, with the plugins that
    /// find and download songs (`cobalt` is the retired name of this setting).
    #[serde(alias = "cobalt")]
    pub imports: bool,
    /// Lets listeners switch a song to its music video. Off by default: each video takes roughly
    /// 50-100 MB. Turning it off again deletes the saved videos.
    pub music_videos: bool,
    /// How songs were split for singing along before that became a plugin (`moved.rs`). The plugin begins with it.
    #[serde(skip_serializing_if = "Sing::is_basic")]
    pub sing: Sing,
    /// Lets listeners use Subsonic-compatible apps, each with its own password. Off by default.
    pub other_apps: bool,
    /// Plugins that bring music from other services: those added in the browser, and programs with a `catalog`.
    pub plugins: bool,
    /// Lets the Blocks theme wear the real game's pictures, read from the copy installed on this computer and shown
    /// only to people signed in. `auto` finds it, or the path of its `.minecraft` folder. Empty = off.
    pub game_textures: String,
    /// Comma-separated lyrics chain (catalog,lrclib,lyricsovh,musixmatch); empty = built-in default, `off` disables.
    /// `catalog` was called `ytmusic` before, which still works.
    pub lyrics_providers: String,
    /// Address of a LibreTranslate server that translates lyrics, e.g. http://127.0.0.1:5000. Empty = off.
    pub translate_url: String,
    pub analysis_concurrency: u8,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            imports: true,
            music_videos: false,
            sing: Sing::Basic,
            other_apps: false,
            plugins: true,
            game_textures: String::new(),
            lyrics_providers: String::new(),
            translate_url: String::new(),
            analysis_concurrency: 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// `dev` was a branch of its own, which is gone. Settings that still name it follow develop.
    #[default]
    #[serde(alias = "dev")]
    Develop,
    Main,
    Release,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Develop => "develop",
            Channel::Main => "main",
            Channel::Release => "release",
        }
    }
    /// Branch cloned for this channel (release builds from tags fetched alongside).
    pub fn branch(self) -> &'static str {
        match self {
            Channel::Develop => "develop",
            Channel::Main | Channel::Release => "main",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AutoUpdate {
    Off,
    #[default]
    Notify,
    Apply,
}

impl AutoUpdate {
    pub fn as_str(self) -> &'static str {
        match self {
            AutoUpdate::Off => "off",
            AutoUpdate::Notify => "notify",
            AutoUpdate::Apply => "apply",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Updates {
    pub channel: Channel,
    pub auto_update: AutoUpdate,
    pub check_interval_hours: u32,
    /// Local hour (0-23) when `auto_update = "apply"` may restart services.
    pub quiet_hour: u8,
    /// Build the Android app from each update and offer it.
    pub android_app: bool,
    /// The same for the Windows app.
    pub windows_app: bool,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            channel: Channel::Develop,
            auto_update: AutoUpdate::Notify,
            check_interval_hours: 6,
            quiet_hour: 4,
            android_app: false,
            windows_app: false,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Backups {
    /// Existing folder, best on another drive, that also gets each nightly backup and the
    /// downloaded music. Empty = only `data/nightly`.
    pub copy_to: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Github {
    pub repo: String,
}

impl Default for Github {
    fn default() -> Self {
        Self {
            repo: DEFAULT_REPO.into(),
        }
    }
}

/// Optional explicit tool locations; environment variables of the same meaning win.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Tools {
    /// Directory containing initdb/pg_ctl/postgres (MINT_PG_BIN).
    pub pg_bin: String,
    /// Optional PostgreSQL share directory for relocated installs (MINT_PG_SHARE).
    pub pg_share: String,
    /// redis-server executable (MINT_REDIS_BIN).
    pub redis_server: String,
    /// Directory containing node/npm (MINT_NODE_BIN).
    pub node_bin: String,
    /// ffmpeg / ffprobe executables (MINT_FFMPEG / MINT_FFPROBE).
    pub ffmpeg: String,
    pub ffprobe: String,
    /// caddy executable (MINT_CADDY_BIN).
    pub caddy: String,
    /// cloudflared executable (MINT_CLOUDFLARED_BIN).
    pub cloudflared: String,
    /// cargo executable (MINT_CARGO).
    pub cargo: String,
    /// Extra library path for relocated postgres/redis/caddy (MINT_LD_LIBRARY_PATH).
    pub ld_library_path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Lan,
    Domain,
    /// Cloudflare Tunnel to a loopback-only Caddy; Cloudflare serves public HTTPS.
    Tunnel,
}

impl Settings {
    pub fn load(home: &Home) -> Result<Option<Self>> {
        let path = home.settings_file();
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let settings =
                    Self::parse(&text).with_context(|| format!("invalid {}", path.display()))?;
                Ok(Some(settings))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn load_or_default(home: &Home) -> Result<Self> {
        match Self::load(home)? {
            Some(settings) => Ok(settings),
            None => Self::initial(),
        }
    }

    /// Defaults for a new home, honouring the bootstrap's `MINT_CHANNEL` and `MINT_REPO`.
    pub fn initial() -> Result<Self> {
        Self::initial_from(|key| std::env::var(key).ok())
    }

    fn initial_from(var: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let mut settings = Self::default();
        for (env, key) in [
            ("MINT_CHANNEL", "updates.channel"),
            ("MINT_REPO", "github.repo"),
        ] {
            if let Some(value) = var(env).filter(|v| !v.trim().is_empty()) {
                settings = set_value(&settings, key, &value)
                    .with_context(|| format!("invalid {env}={value:?}"))?;
            }
        }
        Ok(settings)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let settings: Settings = toml::from_str(text)?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn save(&self, home: &Home) -> Result<()> {
        let text = self.render()?;
        // Without the file there is no key yet.
        let secrets = std::fs::read_to_string(home.secrets_file()).unwrap_or_default();
        crate::billing::check(self, Secrets::parse(&secrets)?.get(crate::billing::KEY))?;
        std::fs::create_dir_all(home.config_dir())?;
        paths::write_private(&home.settings_file(), text.as_bytes(), 0o600)?;
        Ok(())
    }

    pub fn render(&self) -> Result<String> {
        self.validate()?;
        let body = toml::to_string_pretty(self)?;
        Ok(format!(
            "# Mint launcher settings. Edit here or in the TUI (`mint` → Settings), then `mint restart`.\n\
             # Secrets live in mint.env next to this file.\n\n{body}"
        ))
    }

    /// Loads mint.toml, first writing the bootstrap's initial settings if there is none,
    /// so later runs (and the systemd unit, which passes no MINT_CHANNEL/MINT_REPO) keep
    /// them. An existing file is never replaced. Returns whether it was created.
    pub fn ensure_saved(home: &Home) -> Result<(Self, bool)> {
        Self::ensure_saved_from(home, |key| std::env::var(key).ok())
    }

    fn ensure_saved_from(
        home: &Home,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<(Self, bool)> {
        if let Some(settings) = Self::load(home)? {
            return Ok((settings, false));
        }
        let settings = Self::initial_from(var)?;
        let text = settings.render()?;
        std::fs::create_dir_all(home.config_dir())?;
        let path = home.settings_file();
        let tmp = path.with_extension("tmp-initial");
        paths::write_private(&tmp, text.as_bytes(), 0o600)?;
        // hard_link fails if mint.toml appeared meanwhile, unlike rename.
        let linked = std::fs::hard_link(&tmp, &path);
        let _ = std::fs::remove_file(&tmp);
        match linked {
            Ok(()) => Ok((settings, true)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                Ok((Self::load(home)?.context("mint.toml vanished")?, false))
            }
            Err(error) => Err(error).with_context(|| format!("cannot write {}", path.display())),
        }
    }

    pub fn mode(&self) -> Mode {
        if self.tunnel.enabled {
            Mode::Tunnel
        } else if self.server.domain.trim().is_empty() {
            Mode::Lan
        } else {
            Mode::Domain
        }
    }

    pub fn validate(&self) -> Result<()> {
        let bind: IpAddr = self
            .server
            .bind
            .parse()
            .context("server.bind must be an IP address such as 0.0.0.0 or 127.0.0.1")?;
        let _ = bind;
        if self.server.port == 0 {
            bail!("server.port must be 1-65535");
        }
        let domain = self.server.domain.trim();
        if !domain.is_empty() && !valid_domain(domain) {
            bail!("server.domain must be a bare hostname such as music.example.com");
        }
        if !self.server.public_url.trim().is_empty() {
            normalize_origin(&self.server.public_url)?;
        }
        let hostname = self.tunnel.hostname.trim();
        if !hostname.is_empty() && !valid_domain(hostname) {
            bail!("tunnel.hostname must be a bare hostname such as music.example.com");
        }
        if self.tunnel.enabled {
            if hostname.is_empty() {
                bail!("set tunnel.hostname (the public hostname routed to the tunnel) before enabling the tunnel");
            }
            if !domain.is_empty() {
                bail!("server.domain and the tunnel are alternatives: clear server.domain to use the tunnel");
            }
        }
        let p = &self.ports;
        let mut seen = std::collections::BTreeSet::new();
        for (name, port) in [
            ("server.port", self.server.port),
            ("ports.postgres", p.postgres),
            ("ports.redis", p.redis),
            ("ports.media", p.media),
            ("ports.api", p.api),
            ("ports.realtime", p.realtime),
            ("ports.catalog", p.catalog),
            ("ports.cloudflared_metrics", p.cloudflared_metrics),
        ] {
            if port == 0 {
                bail!("{name} must be 1-65535");
            }
            if !seen.insert(port) {
                bail!("{name} ({port}) duplicates another port");
            }
        }
        if self.mode() == Mode::Domain && [80, 443].contains(&self.server.port) {
            bail!("server.port must not be 80 or 443 in domain mode (Caddy uses them)");
        }
        let email = self.admin.email.trim();
        if email.len() < 3 || !email.contains('@') || email.contains(char::is_whitespace) {
            bail!("admin.email must be an email address");
        }
        if self.admin.name.trim().is_empty() {
            bail!("admin.name must not be empty");
        }
        if !self.music.library_dir.trim().is_empty()
            && !Path::new(&self.music.library_dir).is_absolute()
        {
            bail!("music.library_dir must be an absolute path");
        }
        let copy_to = self.backups.copy_to.trim();
        if !copy_to.is_empty() && !Path::new(copy_to).is_absolute() {
            bail!("backups.copy_to must be an absolute path");
        }
        if !(1..=4).contains(&self.features.analysis_concurrency) {
            bail!("features.analysis_concurrency must be 1-4");
        }
        let lyrics = self.features.lyrics_providers.trim();
        if !lyrics.is_empty() && lyrics != "off" {
            for name in lyrics.split(',') {
                if !matches!(
                    name.trim(),
                    "catalog" | "ytmusic" | "lrclib" | "lyricsovh" | "lyrics.ovh" | "musixmatch"
                ) {
                    bail!("unknown lyrics provider {name:?} (use catalog, lrclib, lyricsovh, musixmatch or off)");
                }
            }
        }
        self.stem.check()?;
        let game = self.features.game_textures.trim();
        if !matches!(game, "" | "auto") && !Path::new(game).is_absolute() {
            bail!("features.game_textures must be auto, the full path of a .minecraft folder, or empty");
        }
        let translate = self.features.translate_url.trim();
        let host = translate
            .strip_prefix("http://")
            .or_else(|| translate.strip_prefix("https://"));
        if !translate.is_empty()
            && !host.is_some_and(|rest| {
                !rest.is_empty() && !rest.starts_with(['/', ':']) && !rest.contains(['@', '?', '#', ' '])
            })
        {
            bail!("features.translate_url must look like http://127.0.0.1:5000");
        }
        let assistant = self.assistant.url.trim();
        if !assistant.is_empty() {
            let host = assistant.strip_prefix("http://").or_else(|| assistant.strip_prefix("https://"));
            if !host.is_some_and(|rest| !rest.is_empty() && !rest.starts_with(['/', ':']) && !rest.contains(['@', '?', '#', ' '])) {
                bail!("assistant.url must look like https://api.openai.com/v1");
            }
        }
        if !(1..=10_000).contains(&self.assistant.daily_messages) {
            bail!("assistant.daily_messages must be 1-10000");
        }
        let support = self.server.support_email.trim();
        if !support.is_empty() && (support.contains(char::is_whitespace) || !support.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.'))) {
            bail!("server.support_email must be an email address");
        }
        let discord = self.server.discord_app.trim();
        if !discord.is_empty() && !((15..=22).contains(&discord.len()) && discord.bytes().all(|b| b.is_ascii_digit())) {
            bail!("server.discord_app must be the Application ID of a Discord application (a long number)");
        }
        if !(1..=168).contains(&self.updates.check_interval_hours) {
            bail!("updates.check_interval_hours must be 1-168");
        }
        if self.updates.quiet_hour > 23 {
            bail!("updates.quiet_hour must be 0-23");
        }
        let repo = self.github.repo.trim();
        if repo.split('/').count() != 2 || repo.split('/').any(|part| part.is_empty()) {
            bail!("github.repo must look like owner/name");
        }
        Ok(())
    }

    pub fn library_dir(&self, home: &Home) -> PathBuf {
        if self.music.library_dir.trim().is_empty() {
            home.library_default()
        } else {
            PathBuf::from(self.music.library_dir.trim())
        }
    }

    /// The canonical browser origin users open.
    pub fn public_origin(&self) -> String {
        match self.mode() {
            Mode::Domain => return format!("https://{}", self.server.domain.trim()),
            Mode::Tunnel => return format!("https://{}", self.tunnel.hostname.trim()),
            Mode::Lan => {}
        }
        if !self.server.public_url.trim().is_empty() {
            if let Ok(origin) = normalize_origin(&self.server.public_url) {
                return origin;
            }
        }
        let host = match self.server.bind.parse::<IpAddr>() {
            Ok(ip) if !ip.is_unspecified() => ip.to_string(),
            _ => lan_ip()
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| "127.0.0.1".into()),
        };
        format!("http://{}:{}", host_for_url(&host), self.server.port)
    }

    /// Address Caddy's HTTP listener binds to; a tunnel origin is never exposed beyond loopback.
    pub fn caddy_bind(&self) -> &str {
        if self.mode() == Mode::Tunnel {
            "127.0.0.1"
        } else {
            self.server.bind.trim()
        }
    }

    /// Every origin a browser may legitimately use against this server.
    pub fn allowed_origins(&self) -> Vec<String> {
        let mut origins = vec![self.public_origin()];
        let port = self.server.port;
        let bind_loopback = self
            .server
            .bind
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
        let bind_any = self
            .server
            .bind
            .parse::<IpAddr>()
            .map(|ip| ip.is_unspecified())
            .unwrap_or(false);
        if self.mode() == Mode::Lan {
            origins.push(format!("http://127.0.0.1:{port}"));
            origins.push(format!("http://localhost:{port}"));
            if bind_any {
                if let Some(ip) = lan_ip() {
                    origins.push(format!("http://{}:{port}", host_for_url(&ip.to_string())));
                }
                if let Some(host) = hostname() {
                    origins.push(format!("http://{host}:{port}"));
                    origins.push(format!("http://{host}.local:{port}"));
                }
            } else if !bind_loopback {
                origins.push(format!("http://{}:{port}", host_for_url(&self.server.bind)));
            }
        }
        let mut unique = Vec::new();
        for origin in origins {
            if !unique.contains(&origin) {
                unique.push(origin);
            }
        }
        unique
    }
}

/// Sets a dotted key (e.g. `server.port`) keeping the existing value's type, then validates.
pub fn set_value(settings: &Settings, key: &str, value: &str) -> Result<Settings> {
    let mut root = toml::Value::try_from(settings)?;
    let (section, field) = key
        .split_once('.')
        .context("use section.key, e.g. server.port")?;
    let table = root
        .get_mut(section)
        .and_then(toml::Value::as_table_mut)
        .with_context(|| format!("unknown section {section:?}"))?;
    let existing = table
        .get(field)
        .with_context(|| format!("unknown setting {key:?}"))?;
    let parsed = match existing {
        toml::Value::Integer(_) => toml::Value::Integer(
            value
                .trim()
                .parse()
                .with_context(|| format!("{key} must be a number"))?,
        ),
        toml::Value::Boolean(_) => toml::Value::Boolean(match value.trim() {
            "true" | "on" | "yes" => true,
            "false" | "off" | "no" => false,
            _ => bail!("{key} must be true or false"),
        }),
        _ => toml::Value::String(value.trim().to_string()),
    };
    table.insert(field.to_string(), parsed);
    let updated: Settings = root.try_into()?;
    updated.validate()?;
    Ok(updated)
}

fn host_for_url(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

pub fn valid_domain(domain: &str) -> bool {
    domain.len() <= 253
        && domain.contains('.')
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// Accepts `http(s)://host[:port][/]` and returns it without a trailing slash.
pub fn normalize_origin(value: &str) -> Result<String> {
    let value = value.trim().trim_end_matches('/');
    let rest = value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"))
        .context("public URL must start with http:// or https://")?;
    if rest.is_empty() || rest.contains(['/', '?', '#', '@', ' ']) {
        bail!("public URL must be an origin like http://192.168.1.10:8080 (no path)");
    }
    Ok(value.to_string())
}

/// Best-effort primary LAN address (no packets are sent).
pub fn lan_ip() -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

fn hostname() -> Option<String> {
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())?;
    let name = name.trim().to_ascii_lowercase();
    (!name.is_empty() && valid_hostname_label(&name)).then_some(name)
}

fn valid_hostname_label(name: &str) -> bool {
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

/// Generated service secrets plus any operator-supplied extra environment (mint.env).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Secrets {
    pub values: BTreeMap<String, String>,
}

pub const SECRET_KEYS: [&str; 4] = [
    "POSTGRES_PASSWORD",
    "REDIS_PASSWORD",
    "MINT_SIGNING_SECRET",
    "ENCRYPTION_KEY",
];

/// Keys older launchers generated that mintd no longer reads; never passed on.
const RETIRED_KEYS: [&str; 1] = ["COBALT_API_KEY"];

impl Secrets {
    pub fn parse(text: &str) -> Result<Self> {
        let mut values = BTreeMap::new();
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (key, value) = line
                .split_once('=')
                .with_context(|| format!("mint.env line {} is not KEY=VALUE", number + 1))?;
            let key = key.trim();
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                bail!("mint.env line {} has an invalid key", number + 1);
            }
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            values.insert(key.to_string(), value.to_string());
        }
        Ok(Self { values })
    }

    pub fn get(&self, key: &str) -> &str {
        self.values.get(key).map(String::as_str).unwrap_or("")
    }

    /// Extra variables the operator added (passed to mintd).
    pub fn extras(&self) -> impl Iterator<Item = (&String, &String)> {
        self.values.iter().filter(|(key, _)| {
            !SECRET_KEYS.contains(&key.as_str()) && !RETIRED_KEYS.contains(&key.as_str())
        })
    }

    /// Sets one extra key in mint.env, or removes it when empty. Every other line stays as it is.
    pub fn keep(&mut self, home: &Home, key: &str, value: &str) -> Result<()> {
        let path = home.secrets_file();
        let old = std::fs::read_to_string(&path).context("cannot read mint.env")?;
        let mut text: String = old
            .lines()
            .filter(|line| line.trim().strip_prefix("export ").unwrap_or(line.trim()).split_once('=').is_none_or(|(name, _)| name.trim() != key))
            .flat_map(|line| [line, "\n"])
            .collect();
        self.values.remove(key);
        if !value.is_empty() {
            text.push_str(&format!("{key}={value}\n"));
            self.values.insert(key.into(), value.into());
        }
        paths::write_private(&path, text.as_bytes(), 0o600)?;
        Ok(())
    }

    /// Loads mint.env, generating any missing secret (never replacing existing ones).
    pub fn load_or_create(home: &Home) -> Result<Self> {
        let path = home.secrets_file();
        let existing = match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error).context("cannot read mint.env"),
        };
        let mut secrets = match &existing {
            Some(text) => Self::parse(text)?,
            None => Self::default(),
        };
        let mut added = Vec::new();
        for key in SECRET_KEYS {
            if secrets.get(key).is_empty() {
                let value = if key == "ENCRYPTION_KEY" {
                    use base64::{engine::general_purpose::STANDARD, Engine as _};
                    STANDARD.encode(random_bytes(32)?)
                } else {
                    random_hex(32)?
                };
                secrets.values.insert(key.to_string(), value.clone());
                added.push(format!("{key}={value}"));
            }
        }
        if existing.is_none() || !added.is_empty() {
            let mut text = existing.unwrap_or_else(|| {
                "# Mint service secrets (generated once; keep private, back up with data/).\n\
                 # Extra KEY=VALUE lines here are passed to mintd, e.g. MINT_MUSIXMATCH_API_KEY.\n"
                    .to_string()
            });
            if !text.ends_with('\n') {
                text.push('\n');
            }
            for line in added {
                text.push_str(&line);
                text.push('\n');
            }
            std::fs::create_dir_all(home.config_dir())?;
            paths::write_private(&path, text.as_bytes(), 0o600)?;
        }
        paths::set_mode(&path, 0o600)?;
        Ok(secrets)
    }
}

pub fn random_bytes(len: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = vec![0u8; len];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .context("cannot read /dev/urandom")?;
    Ok(bytes)
}

pub fn random_hex(len: usize) -> Result<String> {
    Ok(random_bytes(len)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// URL-safe password without ambiguous characters.
pub fn random_password(len: usize) -> Result<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    Ok(random_bytes(len)?
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_round_trip() {
        let settings = Settings::default();
        settings.validate().unwrap();
        assert_eq!(settings.updates.channel, Channel::Develop);
        let text = toml::to_string_pretty(&settings).unwrap();
        assert_eq!(Settings::parse(&text).unwrap(), settings);
        assert_eq!(settings.mode(), Mode::Lan);
    }

    #[test]
    fn partial_file_uses_defaults() {
        let settings =
            Settings::parse("[server]\nport = 8088\n[updates]\nchannel = \"release\"\n").unwrap();
        assert_eq!(settings.server.port, 8088);
        assert_eq!(settings.server.bind, "0.0.0.0");
        assert_eq!(settings.updates.channel, Channel::Release);
        assert_eq!(settings.ports.postgres, 54329);
    }

    #[test]
    fn develop_channel_parses_serializes_and_tracks_its_branch() {
        let settings = Settings::parse("[updates]\nchannel = \"develop\"\n").unwrap();
        assert_eq!(settings.updates.channel, Channel::Develop);
        assert_eq!(settings.updates.channel.as_str(), "develop");
        assert_eq!(settings.updates.channel.branch(), "develop");
        assert_eq!(Settings::parse("[updates]\nchannel = \"dev\"\n").unwrap().updates.channel, Channel::Develop);
        assert_eq!(Channel::Main.branch(), "main");
        assert_eq!(Channel::Release.branch(), "main");

        let saved = toml::to_string_pretty(&settings).unwrap();
        assert!(saved.contains("channel = \"develop\""));
        assert_eq!(Settings::parse(&saved).unwrap(), settings);
    }

    #[test]
    fn rejects_invalid_values() {
        for text in [
            "[server]\nbind = \"lan\"\n",
            "[server]\ndomain = \"https://x.example.com\"\n",
            "[server]\npublic_url = \"http://x:1/path\"\n",
            "[ports]\nredis = 8080\n",
            "[updates]\nquiet_hour = 24\n",
            "[updates]\nchannel = \"nightly\"\n",
            "[features]\nlyrics_providers = \"genius\"\n",
            "[features]\ntranslate_url = \"127.0.0.1:5000\"\n",
            "[features]\ntranslate_url = \"http://me:key@words.example\"\n",
            "[admin]\nemail = \"nobody\"\n",
            "[music]\nlibrary_dir = \"relative\"\n",
            "[backups]\ncopy_to = \"relative\"\n",
            "[server]\ndomain = \"m.example.com\"\nport = 443\n",
            "[unknown]\nx = 1\n",
            "[tunnel]\nenabled = true\n",
            "[tunnel]\nhostname = \"https://m.example.com\"\n",
            "[tunnel]\nenabled = true\nhostname = \"m.example.com\"\n[server]\ndomain = \"m.example.com\"\n",
            "[tunnel]\ntoken = \"eyJhIjoi\"\n",
            "[ports]\ncloudflared_metrics = 59082\n",
        ] {
            assert!(Settings::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn origins_follow_mode() {
        let mut settings = Settings::default();
        settings.server.public_url = "http://10.0.0.5:8080/".into();
        assert_eq!(settings.public_origin(), "http://10.0.0.5:8080");
        let origins = settings.allowed_origins();
        assert!(origins.contains(&"http://127.0.0.1:8080".to_string()));
        settings.server.domain = "music.example.com".into();
        assert_eq!(settings.mode(), Mode::Domain);
        assert_eq!(settings.public_origin(), "https://music.example.com");
        assert_eq!(
            settings.allowed_origins(),
            vec!["https://music.example.com"]
        );
    }

    #[test]
    fn tunnel_mode_uses_https_hostname_and_loopback_caddy() {
        let settings = Settings::parse(
            "[server]\nbind = \"0.0.0.0\"\nport = 8088\n[tunnel]\nenabled = true\nhostname = \"music.example.com\"\n",
        )
        .unwrap();
        assert_eq!(settings.mode(), Mode::Tunnel);
        assert_eq!(settings.public_origin(), "https://music.example.com");
        assert_eq!(
            settings.allowed_origins(),
            vec!["https://music.example.com"]
        );
        assert_eq!(settings.caddy_bind(), "127.0.0.1");
        let saved = toml::to_string_pretty(&settings).unwrap();
        assert!(saved.contains("[tunnel]") && !saved.contains("token"));
        assert_eq!(Settings::parse(&saved).unwrap(), settings);

        let off = set_value(&settings, "tunnel.enabled", "false").unwrap();
        assert_eq!(off.mode(), Mode::Lan);
        assert_eq!(off.caddy_bind(), "0.0.0.0");
        assert!(set_value(&Settings::default(), "tunnel.enabled", "true").is_err());
    }

    #[test]
    fn secrets_parse_and_extras() {
        let secrets = Secrets::parse(
            "# c\nPOSTGRES_PASSWORD=abc\nexport MINT_MUSIXMATCH_API_KEY=\"k123\"\n\nREDIS_PASSWORD='r'\n",
        )
        .unwrap();
        assert_eq!(secrets.get("POSTGRES_PASSWORD"), "abc");
        assert_eq!(secrets.get("REDIS_PASSWORD"), "r");
        let extras: Vec<_> = secrets.extras().map(|(k, _)| k.as_str()).collect();
        assert_eq!(extras, vec!["MINT_MUSIXMATCH_API_KEY"]);
        assert!(Secrets::parse("lower=1").is_err());
        assert!(Secrets::parse("NOEQUALS").is_err());
    }

    #[test]
    fn secrets_first_install_and_upgrade_preserve_existing_values() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        use std::os::unix::fs::PermissionsExt;

        let home = Home {
            root: std::env::temp_dir().join(format!(
                "mint-launcher-secrets-{}-{}",
                std::process::id(),
                random_hex(8).unwrap()
            )),
        };
        let first = Secrets::load_or_create(&home).unwrap();
        let key = first.get("ENCRYPTION_KEY");
        assert_eq!(STANDARD.decode(key).unwrap().len(), 32);
        assert_eq!(Secrets::load_or_create(&home).unwrap(), first);
        assert_eq!(
            std::fs::metadata(home.secrets_file())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        let existing = "# existing settings\nPOSTGRES_PASSWORD=pg\nREDIS_PASSWORD=rd\n\
            MINT_SIGNING_SECRET=signing\nSPOTIFY_CLIENT_ID=id\nSPOTIFY_CLIENT_SECRET=secret";
        std::fs::write(home.secrets_file(), existing).unwrap();
        let upgraded = Secrets::load_or_create(&home).unwrap();
        assert_eq!(
            STANDARD
                .decode(upgraded.get("ENCRYPTION_KEY"))
                .unwrap()
                .len(),
            32
        );
        assert_eq!(upgraded.get("POSTGRES_PASSWORD"), "pg");
        assert_eq!(upgraded.get("REDIS_PASSWORD"), "rd");
        assert_eq!(upgraded.get("MINT_SIGNING_SECRET"), "signing");
        assert_eq!(upgraded.get("SPOTIFY_CLIENT_SECRET"), "secret");
        assert!(std::fs::read_to_string(home.secrets_file())
            .unwrap()
            .starts_with(existing));
        assert_eq!(Secrets::load_or_create(&home).unwrap(), upgraded);

        let original_key = STANDARD.encode([42u8; 32]);
        let existing = format!("{existing}\nENCRYPTION_KEY='{original_key}'\n");
        std::fs::write(home.secrets_file(), &existing).unwrap();
        assert_eq!(
            Secrets::load_or_create(&home)
                .unwrap()
                .get("ENCRYPTION_KEY"),
            original_key
        );
        assert_eq!(
            std::fs::read_to_string(home.secrets_file()).unwrap(),
            existing
        );
        std::fs::remove_dir_all(&home.root).unwrap();
    }

    #[test]
    fn set_value_keeps_types_and_validates() {
        let settings = set_value(&Settings::default(), "server.port", "8088").unwrap();
        assert_eq!(settings.server.port, 8088);
        let settings = set_value(&settings, "features.imports", "off").unwrap();
        assert!(!settings.features.imports);
        assert!(!settings.features.music_videos, "off until someone asks for it");
        let settings = set_value(&settings, "features.music_videos", "on").unwrap();
        assert!(settings.features.music_videos);
        assert!(set_value(&settings, "features.sing", "roformer").is_err(), "a plugin does that now");
        let old: Settings = toml::from_str("[features]\nsing = \"roformer\"\n").unwrap();
        assert_eq!(old.features.sing, Sing::Roformer);
        let settings = set_value(&settings, "updates.auto_update", "apply").unwrap();
        assert_eq!(settings.updates.auto_update, AutoUpdate::Apply);
        assert!(set_value(&settings, "server.port", "abc").is_err());
        assert!(set_value(&settings, "server.nope", "1").is_err());
        assert!(set_value(&settings, "ports.redis", "8088").is_err());
    }

    #[test]
    fn passwords_are_alphanumeric() {
        assert!(random_password(20)
            .unwrap()
            .chars()
            .all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn retired_cobalt_settings_still_load() {
        let settings =
            Settings::parse("[ports]\ncobalt = 59000\n[features]\ncobalt = false\n").unwrap();
        assert!(!settings.features.imports);
        let saved = toml::to_string_pretty(&settings).unwrap();
        assert!(!saved.contains("cobalt"));
        assert!(saved.contains("imports = false"));
        let secrets = Secrets::parse("COBALT_API_KEY=x\nMINT_EXTRA=1\n").unwrap();
        let extras: Vec<_> = secrets.extras().map(|(k, _)| k.as_str()).collect();
        assert_eq!(extras, vec!["MINT_EXTRA"]);
    }

    #[test]
    fn initial_settings_follow_bootstrap_env() {
        let settings = Settings::initial_from(|key| match key {
            "MINT_CHANNEL" => Some("release".into()),
            "MINT_REPO" => Some("me/mint-fork".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(settings.updates.channel, Channel::Release);
        assert_eq!(settings.github.repo, "me/mint-fork");
        assert_eq!(
            Settings::initial_from(|_| None).unwrap(),
            Settings::default()
        );
        assert!(
            Settings::initial_from(|key| (key == "MINT_CHANNEL").then(|| "nightly".into()))
                .is_err()
        );
    }

    #[test]
    fn initial_settings_are_saved_once_and_never_overwritten() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-scratch/ensure-saved");
        let _ = std::fs::remove_dir_all(&dir);
        let home = Home { root: dir.clone() };
        let fork = |key: &str| match key {
            "MINT_CHANNEL" => Some("release".to_string()),
            "MINT_REPO" => Some("me/fork".to_string()),
            _ => None,
        };
        let (saved, created) = Settings::ensure_saved_from(&home, fork).unwrap();
        assert!(created);
        let reloaded = Settings::load(&home).unwrap().unwrap();
        assert_eq!(reloaded, saved);
        assert_eq!(reloaded.github.repo, "me/fork");

        let (again, created) = Settings::ensure_saved_from(&home, |key| {
            (key == "MINT_CHANNEL").then(|| "main".to_string())
        })
        .unwrap();
        assert!(!created);
        assert_eq!(again, saved);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
