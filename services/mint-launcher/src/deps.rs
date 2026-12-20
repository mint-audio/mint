use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::android;
use crate::config::{Mode, Settings};
use crate::paths::{self, Home};
use crate::proc;

pub const MIN_NODE: u32 = 22;
pub const MIN_POSTGRES: u32 = 15;
pub const MIN_REDIS: u32 = 6;

/// Resolved locations of external programs (settings and MINT_* environment overrides win).
#[derive(Clone, Debug, Default)]
pub struct Toolset {
    /// `<home>/tools`, where `mint doctor` puts the Android tools.
    pub own: PathBuf,
    pub gh: Option<PathBuf>,
    pub git: Option<PathBuf>,
    pub cargo: Option<PathBuf>,
    pub cc: Option<PathBuf>,
    pub node_bin: Option<PathBuf>,
    pub pg_bin: Option<PathBuf>,
    pub pg_share: Option<PathBuf>,
    pub redis_server: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub caddy: Option<PathBuf>,
    pub cloudflared: Option<PathBuf>,
    pub curl: Option<PathBuf>,
    pub ld_library_path: Option<String>,
    /// Extra PATH entries for builds (MINT_BUILD_PATH), e.g. a compiler wrapper directory.
    pub build_path: Option<String>,
}

fn override_value(env: &str, setting: &str) -> Option<String> {
    std::env::var(env)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| (!setting.trim().is_empty()).then(|| setting.trim().to_string()))
}

fn existing_file(path: Option<String>) -> Option<PathBuf> {
    path.map(PathBuf::from).filter(|p| proc::is_executable(p))
}

fn existing_dir(path: Option<String>) -> Option<PathBuf> {
    path.map(PathBuf::from).filter(|p| p.is_dir())
}

/// Linux binaries only: ignore Windows interop paths under WSL.
fn usable(path: PathBuf) -> Option<PathBuf> {
    (!path.starts_with("/mnt/")).then_some(path)
}

pub(crate) fn which_native(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|dir| !dir.starts_with("/mnt/"))
        .map(|dir| dir.join(name))
        .find(|candidate| proc::is_executable(candidate))
}

impl Toolset {
    pub fn resolve(home: &Home, settings: &Settings) -> Self {
        let t = &settings.tools;
        let node_bin = existing_dir(override_value("MINT_NODE_BIN", &t.node_bin))
            .or_else(|| {
                let local = home.tools().join("node/bin");
                local.join("node").exists().then_some(local)
            })
            .or_else(|| which_native("node").and_then(|p| p.parent().map(Path::to_path_buf)));
        let pg_bin = existing_dir(override_value("MINT_PG_BIN", &t.pg_bin)).or_else(find_pg_bin);
        let cargo = existing_file(override_value("MINT_CARGO", &t.cargo))
            .or_else(|| which_native("cargo"))
            .or_else(|| {
                let path = paths::home_dir().join(".cargo/bin/cargo");
                proc::is_executable(&path).then_some(path)
            });
        Self {
            own: home.tools(),
            gh: which_native("gh"),
            git: which_native("git"),
            cc: which_native("cc")
                .or_else(|| which_native("gcc"))
                .or_else(|| which_native("clang"))
                .or_else(|| {
                    let extra = std::env::var("MINT_BUILD_PATH").ok()?;
                    std::env::split_paths(&extra)
                        .map(|dir| dir.join("cc"))
                        .find(|p| proc::is_executable(p))
                }),
            cargo,
            node_bin,
            pg_share: existing_dir(override_value("MINT_PG_SHARE", &t.pg_share)),
            pg_bin,
            redis_server: existing_file(override_value("MINT_REDIS_BIN", &t.redis_server))
                .or_else(|| which_native("redis-server"))
                .or_else(|| which_native("valkey-server")),
            ffmpeg: existing_file(override_value("MINT_FFMPEG", &t.ffmpeg))
                .or_else(|| which_native("ffmpeg")),
            ffprobe: existing_file(override_value("MINT_FFPROBE", &t.ffprobe))
                .or_else(|| which_native("ffprobe")),
            caddy: existing_file(override_value("MINT_CADDY_BIN", &t.caddy))
                .or_else(|| which_native("caddy")),
            cloudflared: existing_file(override_value("MINT_CLOUDFLARED_BIN", &t.cloudflared))
                .or_else(|| which_native("cloudflared")),
            curl: which_native("curl"),
            ld_library_path: override_value("MINT_LD_LIBRARY_PATH", &t.ld_library_path),
            build_path: std::env::var("MINT_BUILD_PATH")
                .ok()
                .filter(|v| !v.is_empty()),
        }
    }

    pub fn node(&self) -> Option<PathBuf> {
        self.node_bin
            .as_ref()
            .map(|d| d.join("node"))
            .filter(|p| p.exists())
    }
    pub fn npm(&self) -> Option<PathBuf> {
        self.node_bin
            .as_ref()
            .map(|d| d.join("npm"))
            .filter(|p| p.exists())
    }
    pub fn pg(&self, tool: &str) -> Option<PathBuf> {
        self.pg_bin
            .as_ref()
            .map(|d| d.join(tool))
            .filter(|p| p.exists())
    }

    /// PATH used for builds: node, cargo, the optional compiler wrapper, then the system PATH.
    pub fn build_env_path(&self) -> String {
        let mut parts: Vec<PathBuf> = Vec::new();
        if let Some(extra) = &self.build_path {
            parts.extend(std::env::split_paths(extra));
        }
        if let Some(node) = &self.node_bin {
            parts.push(node.clone());
        }
        if let Some(cargo) = self.cargo.as_ref().and_then(|c| c.parent()) {
            parts.push(cargo.to_path_buf());
        }
        if let Some(system) = std::env::var_os("PATH") {
            parts.extend(std::env::split_paths(&system).filter(|p| !p.starts_with("/mnt/")));
        }
        std::env::join_paths(parts)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    /// Applies the optional relocated-library path to a command.
    pub fn with_libs(&self, cmd: &mut Command) {
        if let Some(path) = &self.ld_library_path {
            cmd.env("LD_LIBRARY_PATH", path);
        }
    }
}

fn find_pg_bin() -> Option<PathBuf> {
    let mut candidates: Vec<(u32, PathBuf)> = Vec::new();
    for pattern_root in ["/usr/lib/postgresql", "/usr/local/opt", "/opt/homebrew/opt"] {
        if let Ok(entries) = std::fs::read_dir(pattern_root) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let version = name
                    .trim_start_matches("postgresql@")
                    .split('.')
                    .next()
                    .and_then(|v| v.parse().ok());
                let bin = entry.path().join("bin");
                if let Some(version) = version {
                    if bin.join("initdb").exists() {
                        candidates.push((version, bin));
                    }
                }
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir("/usr") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(version) = name.strip_prefix("pgsql-").and_then(|v| v.parse().ok()) {
                let bin = entry.path().join("bin");
                if bin.join("initdb").exists() {
                    candidates.push((version, bin));
                }
            }
        }
    }
    candidates.sort();
    candidates
        .pop()
        .map(|(_, bin)| bin)
        .or_else(|| which_native("initdb").and_then(|p| p.parent().map(Path::to_path_buf)))
        .and_then(usable)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dep {
    Gh,
    Git,
    Curl,
    Rust,
    Cc,
    Node,
    Postgres,
    Redis,
    Ffmpeg,
    SpotifyUpload,
    SpotifyUploadHttps,
    Caddy,
    Cloudflared,
    /// The graphics card RoFormer needs. Nothing here can install one.
    AndroidJava,
    AndroidSdk,
}

impl Dep {
    pub fn label(self) -> &'static str {
        match self {
            Dep::Gh => "GitHub CLI (gh)",
            Dep::Git => "git",
            Dep::Curl => "curl",
            Dep::Rust => "Rust (cargo)",
            Dep::Cc => "C compiler (cc)",
            Dep::Node => "Node.js ≥22 + npm",
            Dep::Postgres => "PostgreSQL ≥15",
            Dep::Redis => "Redis ≥6",
            Dep::Ffmpeg => "ffmpeg + ffprobe",
            Dep::SpotifyUpload => "Import upload media tools",
            Dep::SpotifyUploadHttps => "Import upload HTTPS",
            Dep::Caddy => "Caddy",
            Dep::Cloudflared => "cloudflared ≥2025.4",
            Dep::AndroidJava => "Android app: Java ≥17",
            Dep::AndroidSdk => "Android app: Android tools",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DepStatus {
    pub dep: Dep,
    pub required: bool,
    pub ok: bool,
    pub version: String,
    pub location: String,
    pub note: String,
}

impl DepStatus {
    /// Version text trimmed for display (`curl 8.18.0 (x86_64…) libcurl/…` → `curl 8.18.0`).
    pub fn short_version(&self) -> String {
        let mut text = self.version.as_str();
        for cut in [" (", " sha=", " Copyright", " libcurl/"] {
            let first_with_number = text
                .match_indices(cut)
                .map(|(i, _)| i)
                .find(|&i| text[..i].bytes().any(|b| b.is_ascii_digit()));
            if let Some(i) = first_with_number {
                text = &text[..i];
            }
        }
        text.chars().take(40).collect()
    }
}

fn version_of(program: &Path, args: &[&str], tools: &Toolset) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    tools.with_libs(&mut cmd);
    let output = cmd.stdin(std::process::Stdio::null()).output().ok()?;
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr).to_string()
    } else {
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    text.lines().next().map(|line| line.trim().to_string())
}

fn protocols(program: &Path) -> Option<(Vec<String>, Vec<String>)> {
    let output = Command::new(program)
        .env_clear()
        .env("LC_ALL", "C")
        .args(["-hide_banner", "-protocols"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?;
    let mut input = Vec::new();
    let mut output = Vec::new();
    let mut section = None;
    for line in text.lines().map(str::trim) {
        match line {
            "Input:" => section = Some(&mut input),
            "Output:" => section = Some(&mut output),
            name if !name.is_empty() => {
                if let Some(list) = section.as_deref_mut() {
                    list.push(name.to_string());
                }
            }
            _ => {}
        }
    }
    Some((input, output))
}

fn spotify_upload_tools_ready(tools: &Toolset) -> bool {
    let ffmpeg = tools.ffmpeg.as_deref().and_then(protocols);
    let ffprobe = tools.ffprobe.as_deref().and_then(protocols);
    ffmpeg.is_some_and(|(input, output)| {
        input.iter().any(|name| name == "fd") && output.iter().any(|name| name == "pipe")
    }) && ffprobe.is_some_and(|(input, _)| input.iter().any(|name| name == "fd"))
}

/// First integer that looks like a major version (e.g. `v22.11.0` → 22, `Redis server v=8.0.5` → 8).
pub fn major_version(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let follows_dot = i < bytes.len() && bytes[i] == b'.';
            let preceded_ok = start == 0 || matches!(bytes[start - 1], b' ' | b'v' | b'=' | b'(');
            if follows_dot && preceded_ok {
                return text[start..i].parse().ok();
            }
        } else {
            i += 1;
        }
    }
    None
}

fn dep_status(
    dep: Dep,
    required: bool,
    found: Option<(PathBuf, String)>,
    min: Option<u32>,
    complete: bool,
    note: &str,
) -> DepStatus {
    let (ok, version, location) = match found {
        Some((path, version)) => {
            let new_enough = match (min, major_version(&version)) {
                (Some(min), Some(major)) => major >= min,
                (Some(_), None) => false,
                (None, _) => true,
            };
            (new_enough, version, path.display().to_string())
        }
        None => (false, String::new(), String::new()),
    };
    let note = if !location.is_empty() && !ok {
        format!("too old (need ≥{})", min.unwrap_or(0))
    } else {
        note.to_string()
    };
    DepStatus {
        dep,
        required,
        ok: ok && complete,
        version,
        location,
        note,
    }
}

pub fn check(tools: &Toolset, settings: &Settings) -> Vec<DepStatus> {
    let mut statuses = check_base(tools, settings);
    if settings.features.imports {
        let ok = spotify_upload_tools_ready(tools);
        statuses.push(DepStatus {
            dep: Dep::SpotifyUpload,
            required: false,
            ok,
            version: "fd input and pipe output available".into(),
            location: String::new(),
            note: "Uploads for songs an import misses need fd input in both tools and pipe output in ffmpeg; upgrade or set tools.ffmpeg and tools.ffprobe".into(),
        });
        statuses.push(DepStatus {
            dep: Dep::SpotifyUploadHttps,
            required: false,
            ok: settings.public_origin().starts_with("https://"),
            version: "HTTPS origin configured (verify reachability)".into(),
            location: settings.public_origin(),
            note: "LAN HTTP does not support uploads for songs an import misses; configure server.domain or a Cloudflare Tunnel, then restart Mint".into(),
        });
    }
    if settings.updates.android_app {
        statuses.extend(android::find(&tools.own).check());
    }
    if settings.tunnel.enabled {
        let found = tools
            .cloudflared
            .as_ref()
            .and_then(|p| version_of(p, &["--version"], tools).map(|v| (p.clone(), v)));
        let supported = found
            .as_ref()
            .is_some_and(|(_, v)| crate::tunnel::version_supported(v));
        statuses.push(dep_status(
            Dep::Cloudflared,
            true,
            found,
            None,
            supported,
            if supported || tools.cloudflared.is_none() {
                "Cloudflare Tunnel connector"
            } else {
                "too old: --token-file needs cloudflared 2025.4 or newer"
            },
        ));
    }
    statuses
}

fn check_base(tools: &Toolset, settings: &Settings) -> Vec<DepStatus> {
    let domain = settings.mode() == Mode::Domain;
    let probe = |path: &Option<PathBuf>, args: &[&str]| {
        path.as_ref()
            .and_then(|p| version_of(p, args, tools).map(|v| (p.clone(), v)))
    };
    let node = tools
        .node()
        .and_then(|n| version_of(&n, &["--version"], tools).map(|v| (n, v)));
    let node_complete = tools.npm().is_some();
    let pg_tools = [
        "initdb",
        "pg_ctl",
        "pg_isready",
        "postgres",
        "psql",
        "pg_dump",
        "pg_restore",
    ];
    let pg_complete = pg_tools.iter().all(|t| tools.pg(t).is_some());
    let postgres = tools
        .pg("postgres")
        .and_then(|p| version_of(&p, &["--version"], tools).map(|v| (p, v)));
    let ffprobe_ok = tools.ffprobe.is_some();
    // Mint itself is public; a copy of somebody's own may not be.
    let own_copy = settings.github.repo.trim() != crate::config::DEFAULT_REPO;
    let gh = own_copy.then(|| {
        dep_status(Dep::Gh, false, probe(&tools.gh, &["--version"]), None, true, "only to download a private copy of Mint")
    });
    let mut all = vec![
        dep_status(
            Dep::Git,
            true,
            probe(&tools.git, &["--version"]),
            None,
            true,
            "",
        ),
        dep_status(
            Dep::Curl,
            false,
            probe(&tools.curl, &["--version"]),
            None,
            true,
            "used by installers",
        ),
        dep_status(
            Dep::Rust,
            true,
            probe(&tools.cargo, &["--version"]),
            None,
            true,
            "builds mintd, media and the launcher",
        ),
        dep_status(
            Dep::Cc,
            true,
            tools.cc.clone().map(|p| (p, "present".to_string())),
            None,
            true,
            "native crates (ring) need a C compiler",
        ),
        dep_status(
            Dep::Node,
            true,
            node,
            Some(MIN_NODE),
            node_complete,
            if node_complete {
                "static web build"
            } else {
                "npm missing"
            },
        ),
        dep_status(
            Dep::Postgres,
            true,
            postgres,
            Some(MIN_POSTGRES),
            pg_complete,
            if pg_complete {
                "runs as you from data/postgres"
            } else {
                "initdb/pg_ctl/psql/pg_dump missing"
            },
        ),
        dep_status(
            Dep::Redis,
            true,
            probe(&tools.redis_server, &["--version"]),
            Some(MIN_REDIS),
            true,
            "",
        ),
        dep_status(
            Dep::Ffmpeg,
            true,
            probe(&tools.ffmpeg, &["-version"]),
            None,
            ffprobe_ok,
            if ffprobe_ok {
                "analysis + imports"
            } else {
                "ffprobe missing"
            },
        ),
        dep_status(
            Dep::Caddy,
            true,
            probe(&tools.caddy, &["version"]),
            Some(2),
            true,
            if domain {
                "web entry + live updates (/ws), HTTPS for your domain"
            } else {
                "web entry + live updates (/ws)"
            },
        ),
    ];
    all.extend(gh);
    all
}

pub fn missing(statuses: &[DepStatus], include_optional: bool) -> Vec<Dep> {
    statuses
        .iter()
        .filter(|s| !s.ok && (s.required || include_optional))
        .filter(|s| s.dep != Dep::Curl || include_optional)
        .map(|s| s.dep)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Distro {
    Debian,
    Fedora,
    Arch,
    Unknown,
}

pub fn detect_distro() -> Distro {
    let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    distro_from_os_release(&text)
}

pub fn distro_from_os_release(text: &str) -> Distro {
    let mut ids = String::new();
    for line in text.lines() {
        if let Some(v) = line
            .strip_prefix("ID=")
            .or_else(|| line.strip_prefix("ID_LIKE="))
        {
            ids.push(' ');
            ids.push_str(&v.replace('"', ""));
        }
    }
    let has = |name: &str| ids.split_whitespace().any(|id| id == name);
    if has("debian") || has("ubuntu") {
        Distro::Debian
    } else if has("fedora") || has("rhel") || has("centos") {
        Distro::Fedora
    } else if has("arch") {
        Distro::Arch
    } else {
        Distro::Unknown
    }
}

/// One install action. Every program runs with an explicit argument vector; nothing is passed
/// to a shell, so paths and values are never re-parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Runs `program args…`, through sudo when `root` and not already root.
    Run {
        program: String,
        args: Vec<String>,
        root: bool,
        /// A failure is reported but does not stop the plan.
        may_fail: bool,
    },
    /// Downloads `url` (HTTPS only) and installs it as root-owned `dest` (mode 0644), optionally
    /// converting an ASCII-armored key with `gpg --dearmor`.
    InstallFile {
        url: String,
        dest: PathBuf,
        dearmor: bool,
    },
    /// Writes one apt source line to root-owned `dest`; `{arch}` becomes `dpkg --print-architecture`.
    AptSource { dest: PathBuf, line: String },
    /// Official Node.js 22 tarball, SHA-256 checked, into `dest` (normally `<home>/tools/node`).
    NodeTarball { dest: PathBuf },
    /// rustup-init from static.rust-lang.org, SHA-256 checked, run as the current user.
    Rustup,
    /// Java 17 from Adoptium, SHA-256 checked, into `<home>/tools/android/jdk`.
    AndroidJdk { tools: PathBuf },
    /// Google's Android tools, into `<home>/tools/android/sdk`. The owner answers the licence.
    AndroidSdk { tools: PathBuf },
}

fn run_step(program: &str, args: &[&str], root: bool) -> Step {
    Step::Run {
        program: program.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        root,
        may_fail: false,
    }
}

/// Quotes a value for display only (the plan is never executed as text).
fn shown(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:,+@%[]".contains(&b));
    if plain {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Step::Run {
                program,
                args,
                root,
                may_fail,
            } => {
                if *root {
                    f.write_str("sudo ")?;
                }
                f.write_str(&shown(program))?;
                for arg in args {
                    write!(f, " {}", shown(arg))?;
                }
                if *may_fail {
                    f.write_str("   (failure ignored)")?;
                }
                Ok(())
            }
            Step::InstallFile { url, dest, dearmor } => write!(
                f,
                "download {url} → {}sudo install {}",
                if *dearmor { "gpg --dearmor → " } else { "" },
                shown(&dest.to_string_lossy())
            ),
            Step::AptSource { dest, line } => write!(
                f,
                "sudo write {}: {}",
                shown(&dest.to_string_lossy()),
                line.replace("{arch}", "<dpkg architecture>")
            ),
            Step::NodeTarball { dest } => write!(
                f,
                "install Node.js 22 from nodejs.org (SHA-256 checked) into {}",
                shown(&dest.to_string_lossy())
            ),
            Step::Rustup => f.write_str(
                "install Rust: rustup-init from static.rust-lang.org (SHA-256 checked) -y --profile minimal",
            ),
            Step::AndroidJdk { tools } => write!(
                f,
                "download Java 17 from Adoptium (190 MB, SHA-256 checked) into {}",
                shown(&android::jdk_dir(tools).to_string_lossy())
            ),
            Step::AndroidSdk { tools } => write!(
                f,
                "download the Android tools from Google (about 1 GB; asks you to accept its licence) into {}",
                shown(&android::sdk_dir(tools).to_string_lossy())
            ),
        }
    }
}

const GH_KEYRING: &str = "/etc/apt/keyrings/githubcli-archive-keyring.gpg";
const CLOUDFLARE_KEYRING: &str = "/usr/share/keyrings/cloudflare-main.gpg";
const CADDY_KEYRING: &str = "/usr/share/keyrings/caddy-stable-archive-keyring.gpg";

/// Typed install steps for the given dependencies (preview with `Display`, run with [`run_plan`]).
pub fn install_plan(distro: Distro, deps: &[Dep], home: &Home) -> Vec<Step> {
    let mut steps = Vec::new();
    let wants = |dep| deps.contains(&dep);
    fn packages(names: Vec<&str>, steps: &mut Vec<Step>, manager: &[&str]) {
        if !names.is_empty() {
            let mut args = manager[1..].to_vec();
            args.extend(names);
            steps.push(run_step(manager[0], &args, true));
        }
    }
    match distro {
        Distro::Debian => {
            let mut names = vec![];
            if wants(Dep::Git) {
                names.push("git");
            }
            if wants(Dep::Curl)
                || wants(Dep::Gh)
                || wants(Dep::Rust)
                || wants(Dep::Node)
                || wants(Dep::Caddy)
                || wants(Dep::Cloudflared)
            {
                names.extend(["curl", "ca-certificates"]);
            }
            if wants(Dep::Cc) {
                names.push("build-essential");
            }
            if wants(Dep::Postgres) {
                names.push("postgresql");
            }
            if wants(Dep::Redis) {
                names.push("redis-server");
            }
            if wants(Dep::Ffmpeg) {
                names.push("ffmpeg");
            }
            if wants(Dep::Node) {
                names.push("xz-utils");
            }
            if wants(Dep::Caddy) {
                names.extend([
                    "debian-keyring",
                    "debian-archive-keyring",
                    "apt-transport-https",
                    "gnupg",
                ]);
            }
            if !names.is_empty() {
                steps.push(run_step("apt-get", &["update"], true));
                packages(names, &mut steps, &["apt-get", "install", "-y"]);
            }
            if wants(Dep::Gh) {
                steps.push(run_step(
                    "install",
                    &["-d", "-m", "0755", "/etc/apt/keyrings"],
                    true,
                ));
                steps.push(Step::InstallFile {
                    url: "https://cli.github.com/packages/githubcli-archive-keyring.gpg".into(),
                    dest: GH_KEYRING.into(),
                    dearmor: false,
                });
                steps.push(Step::AptSource {
                    dest: "/etc/apt/sources.list.d/github-cli.list".into(),
                    line: format!(
                        "deb [arch={{arch}} signed-by={GH_KEYRING}] https://cli.github.com/packages stable main"
                    ),
                });
                steps.push(run_step("apt-get", &["update"], true));
                steps.push(run_step("apt-get", &["install", "-y", "gh"], true));
            }
            if wants(Dep::Caddy) {
                steps.push(Step::InstallFile {
                    url: "https://dl.cloudsmith.io/public/caddy/stable/gpg.key".into(),
                    dest: CADDY_KEYRING.into(),
                    dearmor: true,
                });
                steps.push(Step::InstallFile {
                    url: "https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt".into(),
                    dest: "/etc/apt/sources.list.d/caddy-stable.list".into(),
                    dearmor: false,
                });
                steps.push(run_step("apt-get", &["update"], true));
                steps.push(run_step("apt-get", &["install", "-y", "caddy"], true));
                // The launcher runs its own Caddy; the packaged service would hold the ports.
                steps.push(Step::Run {
                    program: "systemctl".into(),
                    args: vec!["disable".into(), "--now".into(), "caddy".into()],
                    root: true,
                    may_fail: true,
                });
            }
            if wants(Dep::Cloudflared) {
                steps.push(run_step(
                    "install",
                    &["-d", "-m", "0755", "/usr/share/keyrings"],
                    true,
                ));
                steps.push(Step::InstallFile {
                    url: "https://pkg.cloudflare.com/cloudflare-main.gpg".into(),
                    dest: CLOUDFLARE_KEYRING.into(),
                    dearmor: false,
                });
                steps.push(Step::AptSource {
                    dest: "/etc/apt/sources.list.d/cloudflared.list".into(),
                    line: format!(
                        "deb [signed-by={CLOUDFLARE_KEYRING}] https://pkg.cloudflare.com/cloudflared any main"
                    ),
                });
                steps.push(run_step("apt-get", &["update"], true));
                steps.push(run_step("apt-get", &["install", "-y", "cloudflared"], true));
            }
        }
        Distro::Fedora => {
            let mut names = vec![];
            for (dep, list) in [
                (Dep::Git, &["git"][..]),
                (Dep::Curl, &["curl"][..]),
                (Dep::Cc, &["gcc", "make"][..]),
                (
                    Dep::Postgres,
                    &["postgresql-server", "postgresql", "postgresql-contrib"][..],
                ),
                (Dep::Redis, &["redis"][..]),
                (Dep::Ffmpeg, &["ffmpeg-free"][..]),
                (Dep::Gh, &["gh"][..]),
                (Dep::Caddy, &["caddy"][..]),
                (Dep::Node, &["xz", "tar"][..]),
            ] {
                if wants(dep) {
                    names.extend_from_slice(list);
                }
            }
            packages(names, &mut steps, &["dnf", "install", "-y"]);
            if wants(Dep::Cloudflared) {
                steps.push(Step::InstallFile {
                    url: "https://pkg.cloudflare.com/cloudflared.repo".into(),
                    dest: "/etc/yum.repos.d/cloudflared.repo".into(),
                    dearmor: false,
                });
                steps.push(run_step("dnf", &["install", "-y", "cloudflared"], true));
            }
        }
        Distro::Arch => {
            let mut names = vec![];
            for (dep, list) in [
                (Dep::Git, &["git"][..]),
                (Dep::Curl, &["curl"][..]),
                (Dep::Cc, &["base-devel"][..]),
                (Dep::Postgres, &["postgresql"][..]),
                (Dep::Redis, &["valkey"][..]),
                (Dep::Ffmpeg, &["ffmpeg"][..]),
                (Dep::Gh, &["github-cli"][..]),
                (Dep::Caddy, &["caddy"][..]),
                (Dep::Node, &["nodejs", "npm"][..]),
                (Dep::Rust, &["rustup"][..]),
                (Dep::Cloudflared, &["cloudflared"][..]),
            ] {
                if wants(dep) {
                    names.extend_from_slice(list);
                }
            }
            packages(
                names,
                &mut steps,
                &["pacman", "-S", "--needed", "--noconfirm"],
            );
            if wants(Dep::Rust) {
                steps.push(run_step("rustup", &["default", "stable"], false));
            }
        }
        Distro::Unknown => {}
    }
    if wants(Dep::Node) && matches!(distro, Distro::Debian | Distro::Fedora | Distro::Unknown) {
        steps.push(Step::NodeTarball {
            dest: home.tools().join("node"),
        });
    }
    if wants(Dep::Rust) && distro != Distro::Arch {
        steps.push(Step::Rustup);
    }
    // Last, as the licence may stop it.
    if android::SUPPORTED {
        if wants(Dep::AndroidJava) {
            steps.push(Step::AndroidJdk { tools: home.tools() });
        }
        if wants(Dep::AndroidSdk) {
            steps.push(Step::AndroidSdk { tools: home.tools() });
        }
    }
    steps
}

/// How install steps reach the system; tests substitute a recorder.
pub trait Exec {
    /// Runs `program` with `args` (through sudo when `root`), terminal attached.
    fn run(&mut self, program: &OsStr, args: &[OsString], root: bool) -> anyhow::Result<()>;
    /// Runs `program` without root and returns its stdout.
    fn output(&mut self, program: &OsStr, args: &[OsString]) -> anyhow::Result<String>;
    /// Whether somebody is there to answer what a program asks.
    fn can_answer(&self) -> bool {
        false
    }
}

/// Program and arguments actually executed for a step that may need root.
pub fn root_argv(
    program: &OsStr,
    args: &[OsString],
    root: bool,
    is_root: bool,
    sudo: Option<&Path>,
) -> anyhow::Result<(OsString, Vec<OsString>)> {
    if !root || is_root {
        return Ok((program.to_os_string(), args.to_vec()));
    }
    let sudo = sudo.ok_or_else(|| {
        anyhow::anyhow!(
            "{} needs root: install sudo or run as root",
            program.to_string_lossy()
        )
    })?;
    let mut all = vec![OsString::from("--"), program.to_os_string()];
    all.extend(args.iter().cloned());
    Ok((sudo.as_os_str().to_os_string(), all))
}

pub struct SystemExec {
    /// False with `--yes`.
    ask: bool,
}

impl Exec for SystemExec {
    fn run(&mut self, program: &OsStr, args: &[OsString], root: bool) -> anyhow::Result<()> {
        // SAFETY: geteuid has no preconditions.
        let is_root = unsafe { libc::geteuid() } == 0;
        let sudo = which_native("sudo");
        let (program, args) = root_argv(program, args, root, is_root, sudo.as_deref())?;
        let status = Command::new(&program)
            .args(&args)
            .status()
            .map_err(|e| anyhow::anyhow!("cannot run {}: {e}", program.to_string_lossy()))?;
        if !status.success() {
            anyhow::bail!("{} failed ({status})", program.to_string_lossy());
        }
        Ok(())
    }

    fn output(&mut self, program: &OsStr, args: &[OsString]) -> anyhow::Result<String> {
        let out = Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| anyhow::anyhow!("cannot run {}: {e}", program.to_string_lossy()))?;
        if !out.status.success() {
            anyhow::bail!("{} failed ({})", program.to_string_lossy(), out.status);
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn can_answer(&self) -> bool {
        use std::io::IsTerminal;
        self.ask && std::io::stdin().is_terminal()
    }
}

/// Runs install steps with the terminal attached (sudo may prompt).
pub fn run_plan(home: &Home, steps: &[Step], ask: bool) -> anyhow::Result<()> {
    run_plan_with(
        &mut SystemExec { ask },
        &home.tools(),
        steps,
        std::env::consts::ARCH,
    )
}

/// Runs `steps` in order and stops at the first failure. Downloads are staged in a fresh private
/// directory inside `tools` that is removed afterwards.
pub fn run_plan_with(
    exec: &mut dyn Exec,
    tools: &Path,
    steps: &[Step],
    arch: &str,
) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if steps.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(tools)?;
    // Left by an install that a restart cut short.
    for entry in std::fs::read_dir(tools)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let pid = name.strip_prefix(".install-").and_then(|rest| rest.split('-').next()).map(str::to_owned);
        if pid.is_some_and(|pid| !Path::new("/proc").join(pid).exists()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let staging = tools.join(format!(".install-{}-{nanos}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&staging)
        .map_err(|e| anyhow::anyhow!("cannot create {}: {e}", staging.display()))?;
    let result = steps.iter().enumerate().try_for_each(|(index, step)| {
        println!("$ {step}");
        let stage = staging.join(format!("step-{index}"));
        std::fs::create_dir(&stage)?;
        match run_one(exec, &stage, step, arch) {
            Err(error) if matches!(step, Step::Run { may_fail: true, .. }) => {
                println!("  (ignored: {error:#})");
                Ok(())
            }
            other => other.map_err(|e| anyhow::anyhow!("install step failed: {step}: {e:#}")),
        }
    });
    let _ = std::fs::remove_dir_all(&staging);
    result
}

pub(crate) fn os(value: impl AsRef<OsStr>) -> OsString {
    value.as_ref().to_os_string()
}

fn download(exec: &mut dyn Exec, url: &str, to: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        url.starts_with("https://"),
        "refusing non-HTTPS download {url}"
    );
    exec.run(
        OsStr::new("curl"),
        &[
            os("--proto"),
            os("=https"),
            os("--tlsv1.2"),
            os("-fsSL"),
            os("-o"),
            os(to),
            os(url),
        ],
        false,
    )
}

pub(crate) fn verify_sha256(exec: &mut dyn Exec, file: &Path, expected: &str) -> anyhow::Result<()> {
    let out = exec.output(OsStr::new("sha256sum"), &[os("--"), os(file)])?;
    let actual = out.split_whitespace().next().unwrap_or_default();
    anyhow::ensure!(
        is_sha256(expected) && actual.eq_ignore_ascii_case(expected),
        "SHA-256 checksum mismatch for {}",
        file.display()
    );
    Ok(())
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn root_install(exec: &mut dyn Exec, from: &Path, dest: &Path) -> anyhow::Result<()> {
    exec.run(
        OsStr::new("install"),
        &[os("-m"), os("0644"), os("--"), os(from), os(dest)],
        true,
    )
}

fn run_one(exec: &mut dyn Exec, stage: &Path, step: &Step, arch: &str) -> anyhow::Result<()> {
    match step {
        Step::Run {
            program,
            args,
            root,
            ..
        } => exec.run(
            OsStr::new(program),
            &args.iter().map(os).collect::<Vec<_>>(),
            *root,
        ),
        Step::InstallFile { url, dest, dearmor } => {
            let file = stage.join("download");
            download(exec, url, &file)?;
            if *dearmor {
                exec.run(
                    OsStr::new("gpg"),
                    &[
                        os("--batch"),
                        os("--yes"),
                        os("--dearmor"),
                        os("-o"),
                        os(dest),
                        os(&file),
                    ],
                    true,
                )
            } else {
                root_install(exec, &file, dest)
            }
        }
        Step::AptSource { dest, line } => {
            let arch = exec.output(OsStr::new("dpkg"), &[os("--print-architecture")])?;
            let arch = arch.trim();
            anyhow::ensure!(
                !arch.is_empty()
                    && arch
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "unexpected dpkg architecture {arch:?}"
            );
            let file = stage.join("source.list");
            std::fs::write(&file, format!("{}\n", line.replace("{arch}", arch)))?;
            root_install(exec, &file, dest)
        }
        Step::NodeTarball { dest } => install_node(exec, stage, dest, arch),
        Step::AndroidJdk { tools } => android::install_jdk(exec, stage, tools),
        Step::AndroidSdk { tools } => android::install_sdk(exec, stage, tools),
        Step::Rustup => {
            let triple = match arch {
                "x86_64" => "x86_64-unknown-linux-gnu",
                "aarch64" => "aarch64-unknown-linux-gnu",
                other => {
                    anyhow::bail!("no rustup-init for {other}; install Rust from https://rustup.rs")
                }
            };
            let base = format!("https://static.rust-lang.org/rustup/dist/{triple}/rustup-init");
            let init = stage.join("rustup-init");
            let sums = stage.join("rustup-init.sha256");
            download(exec, &format!("{base}.sha256"), &sums)?;
            download(exec, &base, &init)?;
            let expected = std::fs::read_to_string(&sums)?;
            verify_sha256(
                exec,
                &init,
                expected.split_whitespace().next().unwrap_or_default(),
            )?;
            paths::set_mode(&init, 0o700)?;
            exec.run(
                init.as_os_str(),
                &[os("-y"), os("--profile"), os("minimal")],
                false,
            )
        }
    }
}

/// Marks a Node.js directory the launcher installed and may therefore replace.
pub const NODE_MARKER: &str = ".mint-node-install";

#[derive(Debug, PartialEq, Eq)]
enum NodeDir {
    Absent,
    Ours,
}

/// Whether `dest` may be (re)placed: absent, or a real directory holding our marker file.
/// Anything else (a symlink, a file, a directory without the marker) is left alone.
fn node_dir_state(dest: &Path) -> anyhow::Result<NodeDir> {
    match std::fs::symlink_metadata(dest) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(NodeDir::Absent),
        Err(e) => Err(anyhow::anyhow!("cannot inspect {}: {e}", dest.display())),
        Ok(meta) if meta.is_dir() => {
            let marker = std::fs::symlink_metadata(dest.join(NODE_MARKER));
            if marker.is_ok_and(|m| m.is_file()) {
                Ok(NodeDir::Ours)
            } else {
                anyhow::bail!(
                    "{} exists but was not installed by mint; it is left untouched. Move it away, or point tools.node_bin (MINT_NODE_BIN) at a Node.js ≥{MIN_NODE} bin directory",
                    dest.display()
                )
            }
        }
        Ok(_) => anyhow::bail!(
            "{} exists and is not a directory mint installed; it is left untouched",
            dest.display()
        ),
    }
}

/// `node-v22….tar.xz` file name and checksum for `arch` from a SHASUMS256.txt listing.
fn node_tarball_entry(sums: &str, arch: &str) -> Option<(String, String)> {
    let suffix = format!("-linux-{arch}.tar.xz");
    sums.lines().find_map(|line| {
        let (hash, name) = line.split_once("  ")?;
        let name = name.trim();
        let safe = name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        (safe && name.starts_with("node-v22.") && name.ends_with(&suffix) && is_sha256(hash))
            .then(|| (name.to_string(), hash.to_string()))
    })
}

fn install_node(exec: &mut dyn Exec, stage: &Path, dest: &Path, arch: &str) -> anyhow::Result<()> {
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => {
            anyhow::bail!("no Node.js tarball for {other}; install Node.js ≥{MIN_NODE} yourself")
        }
    };
    // Refuse before downloading anything when the destination is not ours to replace.
    node_dir_state(dest)?;
    let base = "https://nodejs.org/dist/latest-v22.x";
    let sums = stage.join("SHASUMS256.txt");
    download(exec, &format!("{base}/SHASUMS256.txt"), &sums)?;
    let (name, hash) = node_tarball_entry(&std::fs::read_to_string(&sums)?, arch)
        .ok_or_else(|| anyhow::anyhow!("no Node.js 22 linux-{arch} tarball in SHASUMS256.txt"))?;
    let tarball = stage.join(&name);
    download(exec, &format!("{base}/{name}"), &tarball)?;
    verify_sha256(exec, &tarball, &hash)?;
    let unpacked = stage.join("node");
    std::fs::create_dir(&unpacked)?;
    exec.run(
        OsStr::new("tar"),
        &[
            os("-xJf"),
            os(&tarball),
            os("-C"),
            os(&unpacked),
            os("--strip-components=1"),
        ],
        false,
    )?;
    for tool in ["bin/node", "bin/npm"] {
        anyhow::ensure!(
            unpacked.join(tool).exists(),
            "the Node.js tarball has no {tool}"
        );
    }
    std::fs::write(unpacked.join(NODE_MARKER), format!("{name} {hash}\n"))?;
    // Check again right before the swap; the old copy is kept in the stage until it succeeds.
    match node_dir_state(dest)? {
        NodeDir::Absent => std::fs::rename(&unpacked, dest)?,
        NodeDir::Ours => {
            // Outside the stage so a failed restore never deletes it with the stage.
            let previous = dest.with_file_name(format!(
                ".node-previous-{}",
                stage
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().trim_start_matches('.').to_string())
                    .unwrap_or_default()
            ));
            std::fs::rename(dest, &previous)?;
            if let Err(error) = std::fs::rename(&unpacked, dest) {
                return Err(match std::fs::rename(&previous, dest) {
                    Ok(()) => error.into(),
                    Err(e) => anyhow::anyhow!(
                        "could not install the new Node.js ({error}) or restore the previous one ({e}); it is kept at {}",
                        previous.display()
                    ),
                });
            }
            std::fs::remove_dir_all(&previous)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> Home {
        Home {
            root: PathBuf::from("/srv/mint"),
        }
    }

    #[test]
    fn the_android_tools_are_asked_for_only_with_the_app() {
        let home = home();
        let mut settings = Settings::default();
        let asked = |settings: &Settings| {
            check(&Toolset::default(), settings).iter().any(|status| status.dep == Dep::AndroidSdk)
        };
        assert!(!asked(&settings));
        settings.updates.windows_app = true;
        assert!(!asked(&settings));
        settings.updates.android_app = true;
        assert!(asked(&settings));
        let tools = home.tools();
        let plan = install_plan(Distro::Unknown, &[Dep::AndroidSdk, Dep::AndroidJava], &home);
        assert_eq!(plan, [Step::AndroidJdk { tools: tools.clone() }, Step::AndroidSdk { tools }]);
    }

    #[test]
    fn short_versions_keep_the_number() {
        let status = |version: &str| DepStatus {
            dep: Dep::Postgres,
            required: true,
            ok: true,
            version: version.into(),
            location: String::new(),
            note: String::new(),
        };
        assert_eq!(
            status("postgres (PostgreSQL) 18.6 (Ubuntu 18.6-0ubuntu0.26.04.1)").short_version(),
            "postgres (PostgreSQL) 18.6"
        );
        assert_eq!(
            status("curl 8.18.0 (x86_64-pc-linux-gnu) libcurl/8.18.0 OpenSSL/3.5.5")
                .short_version(),
            "curl 8.18.0"
        );
    }

    #[test]
    fn caddy_is_required_in_lan_mode() {
        let statuses = check(&Toolset::default(), &Settings::default());
        let caddy = statuses.iter().find(|s| s.dep == Dep::Caddy).unwrap();
        assert!(caddy.required && !caddy.ok);
        assert!(missing(&statuses, false).contains(&Dep::Caddy));
    }

    #[test]
    fn spotify_upload_readiness_checks_both_selected_tools() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!(
            "mint-launcher-protocols-{}-{}",
            std::process::id(),
            crate::config::random_hex(8).unwrap()
        ));
        std::fs::create_dir(&root).unwrap();
        let ffmpeg = root.join("ffmpeg");
        let ffprobe = root.join("ffprobe");
        let write_tool = |path: &Path, output: &str, status: u8| {
            std::fs::write(
                path,
                format!("#!/bin/sh\nprintf '%s\\n' '{output}'\nexit {status}\n"),
            )
            .unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        let supported = "Supported file protocols:\nInput:\n fd\n pipe\nOutput:\n fd\n pipe";
        write_tool(&ffmpeg, supported, 0);
        write_tool(&ffprobe, supported, 0);
        let tools = Toolset {
            ffmpeg: Some(ffmpeg.clone()),
            ffprobe: Some(ffprobe.clone()),
            ..Toolset::default()
        };
        let mut settings = Settings::default();
        let status = |settings: &Settings| {
            check(&tools, settings)
                .into_iter()
                .find(|s| s.dep == Dep::SpotifyUpload)
        };
        assert!(status(&settings).unwrap().ok);
        write_tool(&ffprobe, "Input:\n pipe\nOutput:\n fd\n pipe", 0);
        let failed = status(&settings).unwrap();
        assert!(!failed.ok && !failed.required);
        assert!(failed.note.contains("fd input"));
        let statuses = check(&tools, &settings);
        assert!(missing(&statuses, true).contains(&Dep::SpotifyUpload));
        assert!(!missing(&statuses, false).contains(&Dep::SpotifyUpload));
        assert!(install_plan(Distro::Debian, &[Dep::SpotifyUpload], &home()).is_empty());
        write_tool(&ffprobe, supported, 0);
        write_tool(&ffmpeg, "Input:\n fd\nOutput:\n fd", 0);
        assert!(!status(&settings).unwrap().ok);
        write_tool(&ffmpeg, supported, 1);
        assert!(!status(&settings).unwrap().ok);
        let mut missing_probe = tools.clone();
        missing_probe.ffprobe = None;
        assert!(!spotify_upload_tools_ready(&missing_probe));
        settings.features.imports = false;
        assert!(status(&settings).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn spotify_upload_https_readiness_follows_public_origin() {
        let mut settings = Settings::default();
        let status = |settings: &Settings| {
            check(&Toolset::default(), settings)
                .into_iter()
                .find(|s| s.dep == Dep::SpotifyUploadHttps)
        };
        let lan = status(&settings).unwrap();
        assert!(!lan.ok && !lan.required);
        assert!(lan.note.contains("server.domain"));
        assert!(install_plan(Distro::Debian, &[Dep::SpotifyUploadHttps], &home()).is_empty());
        settings.server.domain = "music.example.com".into();
        assert!(status(&settings).unwrap().ok);
        settings.server.domain.clear();
        settings.tunnel.enabled = true;
        settings.tunnel.hostname = "music.example.com".into();
        assert!(status(&settings).unwrap().ok);
        settings.tunnel.enabled = false;
        settings.server.public_url = "https://music.example.com".into();
        assert!(status(&settings).unwrap().ok);
        settings.features.imports = false;
        assert!(status(&settings).is_none());
    }

    #[test]
    fn cloudflared_is_checked_and_planned_only_for_the_tunnel() {
        let lan = check(&Toolset::default(), &Settings::default());
        assert!(lan.iter().all(|s| s.dep != Dep::Cloudflared));
        let mut settings = Settings::default();
        settings.tunnel.enabled = true;
        settings.tunnel.hostname = "music.example.com".into();
        let statuses = check(&Toolset::default(), &settings);
        assert!(missing(&statuses, false).contains(&Dep::Cloudflared));

        let debian = text(&install_plan(Distro::Debian, &[Dep::Cloudflared], &home())).join("\n");
        assert!(debian.contains("https://pkg.cloudflare.com/cloudflare-main.gpg"));
        assert!(debian.contains("signed-by=/usr/share/keyrings/cloudflare-main.gpg] https://pkg.cloudflare.com/cloudflared any main"));
        assert!(
            debian.ends_with("sudo apt-get install -y cloudflared"),
            "{debian}"
        );
        let fedora = text(&install_plan(Distro::Fedora, &[Dep::Cloudflared], &home())).join("\n");
        assert!(fedora.contains("pkg.cloudflare.com/cloudflared.repo"));
        assert!(
            fedora.ends_with("sudo dnf install -y cloudflared"),
            "{fedora}"
        );
        let arch = text(&install_plan(Distro::Arch, &[Dep::Cloudflared], &home())).join("\n");
        assert!(
            arch.contains("pacman -S --needed --noconfirm cloudflared"),
            "{arch}"
        );
    }

    #[test]
    fn versions() {
        assert_eq!(major_version("v22.11.0"), Some(22));
        assert_eq!(
            major_version("postgres (PostgreSQL) 18.6 (Ubuntu 18.6-0ubuntu0.26.04.1)"),
            Some(18)
        );
        assert_eq!(
            major_version("Redis server v=8.0.5 sha=00000000:0"),
            Some(8)
        );
        assert_eq!(major_version("v2.6.2 h1:abc="), Some(2));
        assert_eq!(major_version("no digits"), None);
    }

    #[test]
    fn distro_detection() {
        assert_eq!(
            distro_from_os_release("ID=ubuntu\nID_LIKE=debian\n"),
            Distro::Debian
        );
        assert_eq!(
            distro_from_os_release("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n"),
            Distro::Fedora
        );
        assert_eq!(distro_from_os_release("ID=arch\n"), Distro::Arch);
        assert_eq!(distro_from_os_release("ID=alpine\n"), Distro::Unknown);
    }

    fn text(plan: &[Step]) -> Vec<String> {
        plan.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn debian_plan_is_typed_and_previewable() {
        let plan = install_plan(
            Distro::Debian,
            &[Dep::Gh, Dep::Postgres, Dep::Node, Dep::Rust, Dep::Caddy],
            &home(),
        );
        let shown = text(&plan);
        assert_eq!(shown[0], "sudo apt-get update");
        assert!(shown[1].starts_with("sudo apt-get install -y") && shown[1].contains("xz-utils"));
        let joined = shown.join("\n");
        assert!(joined.contains("cli.github.com/packages/githubcli-archive-keyring.gpg"));
        assert!(joined.contains("dl.cloudsmith.io/public/caddy/stable/gpg.key"));
        assert!(joined.contains("sudo apt-get install -y gh"));
        assert!(!joined.contains("redis-server"));
        assert!(plan.contains(&Step::NodeTarball {
            dest: "/srv/mint/tools/node".into()
        }));
        assert_eq!(plan.last(), Some(&Step::Rustup));
        for step in &plan {
            if let Step::Run { program, args, .. } = step {
                assert!(
                    !["sh", "bash", "eval"].contains(&program.as_str()),
                    "{step}"
                );
                assert!(
                    args.iter().all(|a| !a.contains("&&") && !a.contains('|')),
                    "{step}"
                );
            }
        }
    }

    #[test]
    fn other_distro_plans() {
        let deps = [Dep::Gh, Dep::Redis, Dep::Ffmpeg, Dep::Rust];
        let fedora = text(&install_plan(Distro::Fedora, &deps, &home())).join("\n");
        assert!(fedora.contains("sudo dnf install -y redis ffmpeg-free gh"));
        let arch = text(&install_plan(Distro::Arch, &deps, &home())).join("\n");
        assert!(arch.contains("valkey") && arch.contains("github-cli"));
        assert!(arch.contains("rustup default stable") && !arch.contains("rust-lang.org"));
        assert!(install_plan(Distro::Unknown, &[Dep::Redis], &home()).is_empty());
        assert!(install_plan(Distro::Debian, &[], &home()).is_empty());
    }

    #[test]
    fn display_quotes_odd_paths_for_preview_only() {
        let step = Step::NodeTarball {
            dest: "/srv/my mint/it's/tools/node".into(),
        };
        assert!(step
            .to_string()
            .ends_with(r"'/srv/my mint/it'\''s/tools/node'"));
    }

    #[test]
    fn root_steps_use_sudo_with_an_argument_vector() {
        let args = [OsString::from("install"), OsString::from("-y")];
        let (program, argv) = root_argv(
            OsStr::new("apt-get"),
            &args,
            true,
            false,
            Some(Path::new("/usr/bin/sudo")),
        )
        .unwrap();
        assert_eq!(program, "/usr/bin/sudo");
        assert_eq!(argv, ["--", "apt-get", "install", "-y"]);
        let (program, argv) = root_argv(OsStr::new("apt-get"), &args, true, true, None).unwrap();
        assert_eq!(
            (program.as_os_str(), argv.len()),
            (OsStr::new("apt-get"), 2)
        );
        assert!(root_argv(OsStr::new("apt-get"), &args, true, false, None).is_err());
    }

    /// Records every call and fakes curl/sha256sum/tar/dpkg against the scratch directory.
    #[derive(Default)]
    struct Mock {
        calls: Vec<(String, Vec<OsString>, bool)>,
        files: Vec<(&'static str, String)>,
        digest: String,
        fail: Option<&'static str>,
    }

    impl Exec for Mock {
        fn run(&mut self, program: &OsStr, args: &[OsString], root: bool) -> anyhow::Result<()> {
            let name = program.to_string_lossy().to_string();
            self.calls.push((name.clone(), args.to_vec(), root));
            if self.fail == Some(name.as_str()) {
                anyhow::bail!("{name} failed (mock)");
            }
            let after = |flag: &str| {
                args.iter()
                    .position(|a| a == flag)
                    .map(|i| PathBuf::from(&args[i + 1]))
            };
            match name.as_str() {
                "curl" => {
                    let url = args.last().unwrap().to_string_lossy().to_string();
                    let body = self
                        .files
                        .iter()
                        .find(|(suffix, _)| url.ends_with(suffix))
                        .map(|(_, body)| body.clone())
                        .unwrap_or_default();
                    std::fs::write(after("-o").unwrap(), body)?;
                }
                "tar" => {
                    let dir = after("-C").unwrap();
                    std::fs::create_dir_all(dir.join("bin"))?;
                    std::fs::write(dir.join("bin/node"), "new node")?;
                    std::fs::write(dir.join("bin/npm"), "new npm")?;
                }
                _ => {}
            }
            Ok(())
        }

        fn output(&mut self, program: &OsStr, args: &[OsString]) -> anyhow::Result<String> {
            let name = program.to_string_lossy().to_string();
            self.calls.push((name.clone(), args.to_vec(), false));
            Ok(match name.as_str() {
                "sha256sum" => format!("{}  file\n", self.digest),
                "dpkg" => "amd64\n".into(),
                _ => String::new(),
            })
        }
    }

    const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn node_mock() -> Mock {
        Mock {
            files: vec![(
                "SHASUMS256.txt",
                format!(
                    "{}  node-v22.9.0-linux-x64.tar.gz\n{HASH}  node-v22.9.0-linux-x64.tar.xz\n",
                    HASH.replace('0', "f")
                ),
            )],
            digest: HASH.into(),
            ..Mock::default()
        }
    }

    /// A scratch home whose path contains spaces and single quotes.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mint launcher's {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn leftovers(tools: &Path) -> Vec<String> {
        std::fs::read_dir(tools)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with('.'))
            .collect()
    }

    #[test]
    fn node_installs_into_a_quoted_home_without_a_shell() {
        let root = scratch("node 'quoted'");
        let tools = root.join("tools");
        let dest = tools.join("node");
        let mut mock = node_mock();
        let plan = [Step::NodeTarball { dest: dest.clone() }];
        run_plan_with(&mut mock, &tools, &plan, "x86_64").unwrap();
        assert_eq!(
            std::fs::read_to_string(dest.join("bin/node")).unwrap(),
            "new node"
        );
        assert!(std::fs::read_to_string(dest.join(NODE_MARKER))
            .unwrap()
            .starts_with("node-v22.9.0-linux-x64.tar.xz "));
        assert!(mock
            .calls
            .iter()
            .all(|(p, _, root)| p != "sh" && p != "bash" && !root));
        let tar = mock.calls.iter().find(|(p, _, _)| p == "tar").unwrap();
        assert!(tar.1.iter().any(|a| Path::new(a).starts_with(&tools)));
        assert!(leftovers(&tools).is_empty(), "{:?}", leftovers(&tools));

        // A second run replaces our own install and leaves no backup behind.
        run_plan_with(&mut node_mock(), &tools, &plan, "x86_64").unwrap();
        assert!(dest.join(NODE_MARKER).is_file());
        assert!(leftovers(&tools).is_empty(), "{:?}", leftovers(&tools));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unrecognized_node_directory_is_preserved() {
        let root = scratch("foreign node");
        let tools = root.join("tools");
        let dest = tools.join("node");
        std::fs::create_dir_all(dest.join("bin")).unwrap();
        std::fs::write(dest.join("bin/node"), "user node").unwrap();
        let mut mock = node_mock();
        let error = run_plan_with(
            &mut mock,
            &tools,
            &[Step::NodeTarball { dest: dest.clone() }],
            "x86_64",
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("not installed by mint"),
            "{error:#}"
        );
        assert!(mock.calls.is_empty(), "nothing is downloaded");
        assert_eq!(
            std::fs::read_to_string(dest.join("bin/node")).unwrap(),
            "user node"
        );
        assert!(leftovers(&tools).is_empty());

        // A symlink is not ours either, even when it points at a marked directory.
        let target = root.join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join(NODE_MARKER), "x").unwrap();
        std::fs::remove_dir_all(&dest).unwrap();
        std::os::unix::fs::symlink(&target, &dest).unwrap();
        assert!(run_plan_with(
            &mut node_mock(),
            &tools,
            &[Step::NodeTarball { dest: dest.clone() }],
            "x86_64"
        )
        .is_err());
        assert!(target.join(NODE_MARKER).is_file());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn checksum_mismatch_keeps_the_previous_node() {
        let root = scratch("bad sum");
        let tools = root.join("tools");
        let dest = tools.join("node");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join(NODE_MARKER), "old").unwrap();
        let mut mock = Mock {
            digest: HASH.replace('a', "b"),
            ..node_mock()
        };
        let error = run_plan_with(
            &mut mock,
            &tools,
            &[Step::NodeTarball { dest: dest.clone() }],
            "x86_64",
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("checksum mismatch"),
            "{error:#}"
        );
        assert!(!mock.calls.iter().any(|(p, _, _)| p == "tar"));
        assert_eq!(
            std::fs::read_to_string(dest.join(NODE_MARKER)).unwrap(),
            "old"
        );
        assert!(leftovers(&tools).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn plan_stops_at_the_first_failure_and_runs_keys_as_argv() {
        let root = scratch("plan");
        let tools = root.join("tools");
        let plan = install_plan(Distro::Debian, &[Dep::Gh, Dep::Caddy], &home());
        let mut mock = Mock::default();
        run_plan_with(&mut mock, &tools, &plan, "x86_64").unwrap();
        let source = mock
            .calls
            .iter()
            .find(|(p, a, root)| {
                p == "install"
                    && *root
                    && a.last().unwrap() == "/etc/apt/sources.list.d/github-cli.list"
            })
            .unwrap();
        assert_eq!(source.1[..3], ["-m", "0644", "--"]);
        assert!(mock
            .calls
            .iter()
            .any(|(p, a, root)| p == "gpg" && *root && a.contains(&OsString::from(CADDY_KEYRING))));
        assert!(mock.calls.iter().any(|(p, _, _)| p == "systemctl"));

        let mut failing = Mock {
            fail: Some("apt-get"),
            ..Mock::default()
        };
        let error = run_plan_with(&mut failing, &tools, &plan, "x86_64").unwrap_err();
        assert!(
            format!("{error:#}").contains("sudo apt-get update"),
            "{error:#}"
        );
        assert_eq!(failing.calls.len(), 1, "later steps do not run");
        assert!(leftovers(&tools).is_empty());

        // An ignorable step does not stop the plan.
        let mut ignored = Mock {
            fail: Some("systemctl"),
            ..Mock::default()
        };
        run_plan_with(&mut ignored, &tools, &plan, "x86_64").unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn rustup_is_verified_before_it_runs() {
        let root = scratch("rustup");
        let tools = root.join("tools");
        let mut mock = Mock {
            files: vec![("rustup-init.sha256", format!("{HASH}  *rustup-init\n"))],
            digest: HASH.into(),
            ..Mock::default()
        };
        run_plan_with(&mut mock, &tools, &[Step::Rustup], "aarch64").unwrap();
        let ran = mock.calls.last().unwrap();
        assert!(ran.0.ends_with("/rustup-init") && ran.1 == ["-y", "--profile", "minimal"]);
        let mut bad = Mock {
            files: mock.files.clone(),
            digest: HASH.replace('1', "2"),
            ..Mock::default()
        };
        assert!(run_plan_with(&mut bad, &tools, &[Step::Rustup], "aarch64").is_err());
        assert!(!bad.calls.iter().any(|(p, _, _)| p.ends_with("rustup-init")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
