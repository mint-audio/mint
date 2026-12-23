//! Connects Mint with Stem, a server that speaks OpenID Connect and signs people in to several apps. Mint registers
//! itself there with the permission of an administrator, given in a browser with a code (RFC 8628), and keeps an id
//! and a secret. What Mint does with them is in docs/stem.md. The launchers of Stem's other apps have the same file;
//! what is Mint's own is in the first part, and that it asks with curl, as Mint's launcher does everywhere.

use std::io::{IsTerminal, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::assistant::ask_secret;
use crate::paths::{self, Home};
use crate::report::Reporter;
use crate::{config, confirm};

// ----- What is Mint's own --------------------------------------------------------------------------

const APP: &str = "Mint";
const COMMAND: &str = "mint";
/// Its client id at Stem, if nobody chooses another.
const ID: &str = "mint";
/// How somebody gives it the address that Stem needs.
const SET_ADDRESS: &str = "mint config set server.public_url https://music.example.org";
/// Answers the question at the first start.
pub const ADDRESS_VARIABLE: &str = "MINT_STEM_ADDRESS";
/// What the server gets: issuer, client id, secret.
pub const FOR_THE_SERVER: [&str; 3] = ["MINT_STEM_ISSUER", "MINT_STEM_CLIENT_ID", "MINT_STEM_CLIENT_SECRET"];

/// `[stem]` in the settings. Empty: Mint isn't connected.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Stem's address, exactly as it calls itself.
    pub issuer: String,
    pub client_id: String,
    /// Mint's address when it was registered there.
    pub address: String,
}

fn secret_file(home: &Home) -> std::path::PathBuf {
    home.config_dir().join("stem-secret.json")
}

/// There once the question was asked.
fn asked_file(home: &Home) -> std::path::PathBuf {
    home.run().join("stem-asked")
}

/// Whether this installation ran before, and so isn't new.
fn ran_before(home: &Home) -> bool {
    home.postgres_data().join("PG_VERSION").exists()
}

/// Changes `[stem]`, and nothing else that somebody may have changed meanwhile.
fn save(home: &Home, issuer: &str, client_id: &str, address: &str) -> Result<()> {
    home.ensure_layout()?;
    let mut all = config::Settings::load_or_default(home)?;
    all.stem = Settings { issuer: issuer.into(), client_id: client_id.into(), address: address.into() };
    all.save(home)
}

/// The address people type, and what `[stem]` says.
fn read(home: &Home) -> Result<(String, Settings)> {
    let all = config::Settings::load_or_default(home)?;
    Ok((all.public_origin(), all.stem))
}

/// What to do so that new settings count.
fn next(home: &Home) -> String {
    let how = if crate::services::desired_up(home) { "restart" } else { "start" };
    format!("It counts after: {COMMAND} {how}")
}

// ----- Commands -------------------------------------------------------------------------------------

#[derive(Subcommand)]
pub enum StemCmd {
    /// Say whether it is connected, with which Stem, and whether that answers (default)
    Status,
    /// Connect with a Stem, renew the connection, or change to another Stem
    Connect {
        /// Stem's address, such as stem.example.org (default: the one from before, or it is asked for)
        address: Option<String>,
        /// An id that an administrator of Stem gave you. Its secret is asked for, or read from standard input
        #[arg(long, value_name = "ID")]
        client_id: Option<String>,
        /// Register under the id of --client-id, instead of asking for its secret
        #[arg(long, requires = "client_id")]
        register: bool,
        /// Renew or replace a connection without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Forget the connection. Accounts stay
    Disconnect {
        /// Do not ask
        #[arg(short, long)]
        yes: bool,
    },
}

pub fn run(home: &Home, action: StemCmd, reporter: &Reporter) -> Result<()> {
    match action {
        StemCmd::Status => {
            let (here, settings) = read(home)?;
            if settings.issuer.is_empty() {
                println!("{APP} isn't connected with a Stem, a server that signs people in to several apps. To change that: {COMMAND} stem connect");
                return Ok(());
            }
            let whole = connection(home, &settings);
            let trouble = Stem::at(&settings.issuer).check().err().map(|error| format!("{error:#}"));
            let mut lines = vec![format!("{APP} is connected with {} as {:?}.", settings.issuer, settings.client_id)];
            if let Err(error) = &whole {
                lines = vec![format!("{error:#}")];
            }
            lines.push(trouble.map_or("It answers.".into(), |trouble| format!("Now there is trouble: {trouble}")));
            if settings.address != here {
                lines.push(moved(&settings, &here));
            }
            println!("{}", lines.join("\n"));
        }
        StemCmd::Connect { address, client_id, register, yes } => {
            let talks = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
            let (issuer, id) = connect(home, Wish { address, client_id, register, yes, talks }, reporter)?;
            println!("{APP} is connected with {issuer} as {id:?}. {}", next(home));
        }
        StemCmd::Disconnect { yes } => {
            let (_, settings) = read(home)?;
            if settings.issuer.is_empty() && settings.client_id.is_empty() && !secret_file(home).exists() {
                println!("{APP} isn't connected with a Stem.");
                return Ok(());
            }
            if !yes && !confirm(&format!("Disconnect {APP} from {}? Whoever only signs in with Stem can't any more.", settings.issuer))? {
                bail!("nothing was changed");
            }
            save(home, "", "", "")?;
            forget_secret(home)?;
            let id = if settings.client_id.is_empty() { ID } else { &settings.client_id };
            println!("{APP} is disconnected. {}\nIt is still registered at Stem. To remove it there: stem apps remove {id}\nAccounts remember who they are at Stem, in case the same one comes back.", next(home));
        }
    }
    Ok(())
}

/// At the first start: whether to connect. Whatever goes wrong, the installation goes on. `quiet`: ask nothing.
pub fn offer(home: &Home, quiet: bool, reporter: &Reporter) {
    let known = read(home).map_or(true, |(_, settings)| !settings.issuer.is_empty());
    if known || ran_before(home) || asked_file(home).exists() {
        return;
    }
    let talks = !quiet && std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let address = match std::env::var(ADDRESS_VARIABLE) {
        Ok(address) => address,
        Err(_) if talks => match crate::ask("Do you use Stem, a server of your own that signs people in to several apps?\nIts address, or Enter to go on without: ") {
            Ok(address) => address,
            Err(_) => return,
        },
        Err(_) => return,
    };
    begin(home, address.trim(), talks, reporter);
}

/// What was answered. Nothing: without Stem.
pub fn begin(home: &Home, address: &str, talks: bool, reporter: &Reporter) {
    if read(home).is_ok_and(|(_, settings)| !settings.issuer.is_empty()) {
        return;
    }
    let _ = home.ensure_layout().and_then(|()| std::fs::write(asked_file(home), ""));
    if address.is_empty() {
        if talks {
            reporter.line(format!("Without Stem, then. You can connect it at any time: {COMMAND} stem connect"));
        }
        return;
    }
    match connect(home, Wish { address: Some(address.into()), client_id: None, register: false, yes: false, talks }, reporter) {
        Ok((issuer, _)) => reporter.line(format!("{APP} is connected with {issuer}.")),
        Err(error) => reporter.line(format!("{APP} isn't connected with Stem: {error:#}\nIt goes on without. To try again later: {COMMAND} stem connect {}", clean(address))),
    }
}

/// For the dashboard: whether this can work for an app that will be at `here`.
pub fn possible(here: &str, typed: &str) -> Result<()> {
    reachable(here, &address(typed)?, &Reporter::Quiet)
}

// ----- What is kept ---------------------------------------------------------------------------------

#[derive(Deserialize, Serialize)]
struct Kept {
    issuer: String,
    client_id: String,
    secret: String,
}

impl Settings {
    pub fn check(&self) -> Result<()> {
        ensure!(self.issuer.is_empty() || address(&self.issuer).is_ok_and(|address| address == self.issuer), "stem.issuer is an address such as https://stem.example.org. `{COMMAND} stem connect` sets it");
        ensure!(self.client_id.len() <= 200 && self.client_id.bytes().all(|b| b.is_ascii_graphic()), "stem.client_id is a name such as {ID}. `{COMMAND} stem connect` sets it");
        Ok(())
    }
}

fn load_secret(home: &Home) -> Option<Kept> {
    serde_json::from_slice(&std::fs::read(secret_file(home)).ok()?).ok()
}

fn forget_secret(home: &Home) -> Result<()> {
    match std::fs::remove_file(secret_file(home)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error).with_context(|| format!("cannot delete {}", secret_file(home).display())),
        _ => Ok(()),
    }
}

/// None if there is none; an error if something of it is missing.
fn connection(home: &Home, settings: &Settings) -> Result<Option<Kept>> {
    if settings.issuer.is_empty() && settings.client_id.is_empty() {
        return Ok(None);
    }
    let kept = load_secret(home).filter(|kept| kept.issuer == settings.issuer && kept.client_id == settings.client_id && !kept.secret.is_empty());
    let again = if settings.issuer.is_empty() { String::new() } else { format!(" {}", settings.issuer) };
    kept.map(Some).with_context(|| format!("the connection with Stem isn't complete, so nobody can sign in with it. Connect again: {COMMAND} stem connect{again}"))
}

/// The variables for the server: all of them or none.
pub fn environment(home: &Home, settings: &Settings) -> Result<Vec<(&'static str, String)>> {
    let Some(kept) = connection(home, settings)? else { return Ok(Vec::new()) };
    paths::set_mode(&secret_file(home), 0o600)?;
    Ok(FOR_THE_SERVER.into_iter().zip([kept.issuer, kept.client_id, kept.secret]).collect())
}

/// Both or nothing: the settings and the secret belong together.
fn keep(home: &Home, kept: &Kept, here: &str) -> Result<()> {
    home.ensure_layout()?;
    let file = secret_file(home);
    let before = std::fs::read(&file).ok();
    paths::write_private(&file, &serde_json::to_vec(kept)?, 0o600).with_context(|| format!("cannot write {}", file.display()))?;
    save(home, &kept.issuer, &kept.client_id, here).inspect_err(|_| {
        let _ = match before {
            Some(before) => paths::write_private(&file, &before, 0o600).map_err(drop),
            None => std::fs::remove_file(&file).map_err(drop),
        };
    })
}

fn moved(settings: &Settings, here: &str) -> String {
    let before = if settings.address.is_empty() { "another address" } else { &settings.address };
    format!("Stem knows {APP} at {before}, but now it is at {here}, so signing in with Stem doesn't work. Connect again: {COMMAND} stem connect {}", settings.issuer)
}

/// What to say when the address of this app changed from `before`, if Stem still knows another one.
pub fn after_moving(before: &str, now: &config::Settings) -> Option<String> {
    let here = now.public_origin();
    (here != before && !now.stem.issuer.is_empty() && now.stem.address != here).then(|| moved(&now.stem, &here))
}

// ----- For `doctor` ---------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Good,
    /// Worth knowing, but Mint goes on.
    Warning,
    Bad,
}

pub fn doctor(home: &Home, settings: &Settings, here: &str) -> Vec<(Level, String)> {
    use std::os::unix::fs::PermissionsExt;
    match connection(home, settings) {
        Ok(None) => return Vec::new(),
        Ok(Some(_)) => {}
        Err(error) => return vec![(Level::Bad, format!("{error:#}"))],
    }
    let mut all = vec![match Stem::at(&settings.issuer).check() {
        Ok(()) => (Level::Good, format!("Stem at {} answers", settings.issuer)),
        Err(error) => (Level::Warning, format!("Signing in with Stem doesn't work now: {error:#}")),
    }];
    if settings.address != here {
        all.push((Level::Bad, moved(settings, here)));
    }
    let mode = std::fs::metadata(secret_file(home)).map_or(0, |file| file.permissions().mode() & 0o777);
    all.push(match mode {
        0o600 => (Level::Good, "The secret for Stem is readable only by you".into()),
        _ => (Level::Bad, format!("The secret for Stem is readable by others: chmod 600 {}", secret_file(home).display())),
    });
    all
}

// ----- Connecting -----------------------------------------------------------------------------------

struct Wish {
    address: Option<String>,
    client_id: Option<String>,
    register: bool,
    yes: bool,
    /// Somebody sits at the terminal and can answer.
    talks: bool,
}

/// Text from elsewhere without anything a terminal would obey, or that turns the text around.
fn clean(text: &str) -> String {
    let odd = |c: char| c.is_control() || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    text.chars().map(|c| if c == '\n' || c == '\t' { ' ' } else { c }).filter(|c| !odd(*c)).collect()
}

/// An address that can only mean this computer.
fn local(origin: &str) -> bool {
    let host = origin.split_once("://").map_or("", |(_, host)| host);
    let host = host.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(host, _)| host);
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// The start of an address as browsers write it, or nothing if it is more than that.
fn origin(text: &str) -> Option<String> {
    let (scheme, rest) = text.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let usual = match scheme.as_str() {
        "https" => "443",
        "http" => "80",
        _ => return None,
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest).to_ascii_lowercase();
    let (host, port) = match rest.rsplit_once(':').filter(|(_, port)| !port.contains(']')) {
        Some((host, port)) => (host, Some(port)),
        None => (rest.as_str(), None),
    };
    let name = |host: &str| {
        host.len() <= 253 && host.split('.').all(|part| !part.is_empty() && !part.starts_with('-') && !part.ends_with('-') && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    };
    let six = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')).and_then(|host| host.parse::<std::net::Ipv6Addr>().ok());
    // Something like 127.1 would mean another address than it seems.
    let four = host.rsplit('.').next().is_some_and(|last| last.bytes().next().is_some_and(|b| b.is_ascii_digit()));
    let host = match six {
        Some(six) => format!("[{six}]"),
        None if name(host) && (!four || host.parse::<std::net::Ipv4Addr>().is_ok()) => host.to_owned(),
        None => return None,
    };
    Some(match port {
        None => format!("{scheme}://{host}"),
        Some(port) if port == usual => format!("{scheme}://{host}"),
        Some(port) => {
            let port = port.bytes().all(|b| b.is_ascii_digit()).then(|| port.parse::<u16>().ok()).flatten().filter(|port| *port > 0)?;
            format!("{scheme}://{host}:{port}")
        }
    })
}

/// `stem.example` means `https://stem.example`. Without encryption only on this computer.
fn address(typed: &str) -> Result<String> {
    let typed = typed.trim();
    let whole = if typed.contains("://") { typed.to_owned() } else { format!("https://{typed}") };
    let origin = origin(&whole).context("this isn't the address of a Stem. It is only the start of one, such as https://stem.example.org")?;
    ensure!(origin.starts_with("https://") || local(&origin), "Stem's address needs https://, as secrets go there. Only a Stem on this computer may do without");
    Ok(origin)
}

/// Whether Stem can send people back to where Mint is.
fn reachable(here: &str, issuer: &str, reporter: &Reporter) -> Result<()> {
    if !here.starts_with("https://") {
        ensure!(
            local(here) && local(issuer),
            "Stem needs {APP}'s public address, one with https://, and so far {APP} is only at {here}. Set it first, such as: {SET_ADDRESS}\nThen: {COMMAND} stem connect {issuer}"
        );
        reporter.line(format!("{APP} is only at {here}. That works with a Stem on this same computer, and for browsers on this computer."));
    } else if local(issuer) {
        reporter.line(format!("This Stem is only at {issuer}, so only browsers on this computer can sign in with it."));
    }
    Ok(())
}

/// Returns the Stem and the client id.
fn connect(home: &Home, wish: Wish, reporter: &Reporter) -> Result<(String, String)> {
    let (here, settings) = read(home)?;
    let typed = match wish.address {
        Some(address) => address,
        None if !settings.issuer.is_empty() => settings.issuer.clone(),
        None => crate::ask("Stem's address: ")?,
    };
    let issuer = address(&typed)?;
    reachable(&here, &issuer, reporter)?;
    if !settings.issuer.is_empty() && !wish.yes {
        let question = match settings.issuer == issuer {
            true => format!("{APP} is connected with {issuer} already. Renew the connection?"),
            false => format!("{APP} is connected with {}. Change to {issuer}? People there are others, so everybody has to connect their account again.", settings.issuer),
        };
        ensure!(confirm(&question)?, "nothing was changed");
    }
    let stem = Stem::at(&issuer);
    stem.check()?;
    let (client_id, secret) = match wish.client_id {
        Some(id) if !wish.register => {
            let secret = ask_secret(&format!("Secret of {} (it isn't shown): ", clean(&id)))?;
            ensure!(!secret.is_empty(), "nothing was typed, so nothing was changed");
            stem.try_out(&id, &secret, &here)?;
            (id, secret)
        }
        id => {
            let permission = stem.permission(reporter)?;
            // It knows the last id and address, which tells this installation from others.
            let before = (settings.issuer == issuer).then_some(&settings);
            let id = id.or_else(|| before.map(|before| before.client_id.clone()).filter(|id| !id.is_empty())).unwrap_or_else(|| ID.into());
            permission.register(id, &here, before, wish.talks)?
        }
    };
    keep(home, &Kept { issuer: issuer.clone(), client_id: client_id.clone(), secret }, &here)?;
    Ok((issuer, client_id))
}

/// The launcher's own client id at every Stem.
const LAUNCHER: &str = "stem-cli";
const WRITE: &str = "stem:apps.write";
const DEVICE: &str = "urn:ietf:params:oauth:grant-type:device_code";

struct Stem {
    address: String,
}

/// What proves who asks. It goes to curl on its standard input: other people on this computer can read arguments.
enum As<'a> {
    Nobody,
    App(&'a str, &'a str),
    Token(&'a str),
}

enum With<'a> {
    Nothing,
    Form(&'a [(&'a str, &'a str)]),
    Json(&'a Value),
}

fn encoded(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// A line of curl's settings. Nothing in `value` can begin another one.
fn setting(name: &str, value: &str) -> String {
    let value: String = value.chars().filter(|c| !matches!(c, '\r' | '\n' | '\0')).flat_map(|c| matches!(c, '"' | '\\').then_some('\\').into_iter().chain([c])).collect();
    format!("{name} = \"{value}\"\n")
}

/// What Stem answered, good or not.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    fn good(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// OAuth's word for what went wrong, or Stem's own.
    fn word(&self) -> &str {
        self.body["code"].as_str().or(self.body["error"].as_str()).unwrap_or_default()
    }

    /// Stem's own sentence. Some have it beside an OAuth word.
    fn sentence(&self) -> String {
        let text = self.body["error_description"].as_str().or(self.body["error"].as_str()).map(clean).unwrap_or_default();
        if text.is_empty() { format!("it answered with an error ({})", self.status) } else { text }
    }

    fn text(&self, name: &str) -> Result<&str> {
        self.body[name].as_str().filter(|text| !text.is_empty()).with_context(|| format!("Stem's answer has no {name}"))
    }

    fn or_refused(self) -> Result<Self> {
        ensure!(self.good(), "Stem refused: {}", self.sentence());
        Ok(self)
    }
}

impl Stem {
    fn at(address: &str) -> Self {
        Self { address: address.into() }
    }

    fn ask(&self, method: &str, path: &str, who: As, with: With) -> Result<Answer> {
        // First of all: nothing from the user's own .curlrc. Redirects aren't followed, as secrets go along.
        let args = ["-q", "-sS", "--globoff", "--path-as-is", "--proto", "=http,https", "--connect-timeout", "10", "--max-time", "20", "--max-filesize", "1048576", "--config", "-", "-w", "\n%{http_code}"];
        let mut settings = setting("url", &format!("{}{path}", self.address)) + &setting("request", method) + &setting("header", "Accept: application/json");
        settings += &setting("user-agent", concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION")));
        if local(&self.address) {
            settings += &setting("noproxy", "*");
        }
        match who {
            As::Nobody => {}
            As::App(id, secret) => settings += &setting("user", &format!("{}:{}", encoded(id), encoded(secret))),
            As::Token(token) => settings += &setting("header", &format!("Authorization: Bearer {token}")),
        }
        match with {
            With::Nothing => {}
            With::Form(form) => settings += &setting("data-raw", &form.iter().map(|(name, value)| format!("{name}={}", encoded(value))).collect::<Vec<_>>().join("&")),
            With::Json(body) => settings += &(setting("header", "Content-Type: application/json") + &setting("data-raw", &body.to_string())),
        }
        let mut curl = Command::new("curl").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().context("curl doesn't run here (mint doctor)")?;
        // If it already ended, its answer says why.
        let _ = curl.stdin.take().context("cannot talk to curl")?.write_all(settings.as_bytes());
        let out = curl.wait_with_output()?;
        match out.status.code() {
            Some(0) => {}
            Some(28) => bail!("{} takes too long to answer", self.address),
            Some(5 | 6 | 7 | 35 | 51 | 52 | 53 | 54 | 56 | 58..=60 | 77 | 80 | 83) => bail!("nothing answers at {}, or no safe connection could be made", self.address),
            Some(18 | 63) => bail!("the answer of {} broke off", self.address),
            _ => bail!("{} could not be asked", self.address),
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let (body, status) = text.rsplit_once('\n').context("curl said nothing")?;
        Ok(Answer { status: status.trim().parse().unwrap_or(0), body: serde_json::from_str(body).unwrap_or_default() })
    }

    fn post(&self, path: &str, form: &[(&str, &str)]) -> Result<Answer> {
        self.ask("POST", path, As::Nobody, With::Form(form))
    }

    /// Whether this is a Stem that calls itself what we call it: people are sent there under that name.
    fn check(&self) -> Result<()> {
        let answer = self.ask("GET", "/.well-known/openid-configuration", As::Nobody, With::Nothing)?;
        let issuer = answer.body["issuer"].as_str().filter(|_| answer.good()).with_context(|| format!("what answers at {} is no Stem", self.address))?;
        ensure!(issuer == self.address, "this Stem calls itself {0}. Use exactly that address: {COMMAND} stem connect {0}", clean(issuer));
        Ok(())
    }

    /// Whether Stem knows this id with this secret. A code that nobody gave out tells: only after both were right
    /// does Stem say that the code is wrong.
    fn try_out(&self, id: &str, secret: &str, here: &str) -> Result<()> {
        let back = callback(here);
        let form = [("grant_type", "authorization_code"), ("code", "is-this-secret-right"), ("redirect_uri", back.as_str()), ("code_verifier", "nobody-gave-out-this-code-so-this-is-never-used")];
        let answer = self.ask("POST", "/oauth/token", As::App(id, secret), With::Form(&form))?;
        match answer.word() {
            "invalid_grant" => Ok(()),
            "invalid_client" => bail!("Stem doesn't know this id, or the secret is another one"),
            _ => bail!("Stem refused: {}", answer.sentence()),
        }
    }

    /// Lets an administrator of Stem agree in a browser, and waits for it.
    fn permission(&self, reporter: &Reporter) -> Result<Permission<'_>> {
        let asked = self.post("/oauth/device", &[("client_id", LAUNCHER), ("scope", &format!("openid stem:apps.read {WRITE}")), ("resource", &self.address)])?.or_refused()?;
        let (device, code, page) = (asked.text("device_code")?, clean(asked.text("user_code")?), clean(asked.text("verification_uri")?));
        let lasts = asked.body["expires_in"].as_u64().unwrap_or(600).min(3600);
        reporter.line(format!("\nOpen {page} as an administrator of Stem, and type:\n\n    {code}\n\n{APP} registers itself with it, and forgets it afterwards. It works for {} minutes.", lasts.div_ceil(60)));
        let (started, lasts) = (Instant::now(), Duration::from_secs(lasts));
        let mut pause = Duration::from_secs(asked.body["interval"].as_u64().unwrap_or(5).clamp(1, 60));
        let answer = loop {
            ensure!(started.elapsed() + pause < lasts + Duration::from_secs(1), "nobody agreed in time, so nothing was changed");
            std::thread::sleep(pause);
            // A connection that breaks for a moment is no reason to begin again.
            let Ok(answer) = self.post("/oauth/token", &[("grant_type", DEVICE), ("client_id", LAUNCHER), ("device_code", device), ("resource", &self.address)]) else {
                pause = (pause * 2).min(Duration::from_secs(30));
                continue;
            };
            if answer.good() {
                break answer;
            }
            match answer.word() {
                "authorization_pending" => {}
                "slow_down" => pause += Duration::from_secs(5),
                "access_denied" => bail!("somebody said no in the browser, so nothing was changed"),
                "expired_token" => bail!("nobody agreed in time, so nothing was changed"),
                _ if answer.status >= 500 || answer.status == 429 => pause = (pause * 2).min(Duration::from_secs(30)),
                _ => bail!("Stem refused: {}", answer.sentence()),
            }
        };
        let permission = Permission { stem: self, token: answer.text("access_token")?.into() };
        let given = answer.body["scope"].as_str().unwrap_or_default();
        ensure!(given.split(' ').any(|scope| scope == WRITE), "whoever agreed isn't allowed to register apps at this Stem. An administrator has to do it, so nothing was changed");
        Ok(permission)
    }
}

fn callback(here: &str) -> String {
    format!("{here}/api/auth/stem/callback")
}

/// Where this app is, for Stem.
fn addresses(here: &str) -> Value {
    json!({ "homepage": here, "redirectUris": [callback(here)], "logoutUris": [format!("{here}/")], "backchannelLogoutUri": format!("{here}/api/auth/stem/logout") })
}

/// Lets this launcher look after apps at Stem. Only in memory, and revoked whatever happens.
struct Permission<'a> {
    stem: &'a Stem,
    token: String,
}

impl Drop for Permission<'_> {
    fn drop(&mut self) {
        let told = self.stem.post("/oauth/revoke", &[("token", &self.token), ("client_id", LAUNCHER)]);
        if !told.is_ok_and(|answer| answer.good()) {
            eprintln!("Stem couldn't be told that the permission isn't needed any more. End it there, under Devices.");
        }
    }
}

impl Permission<'_> {
    fn apps(&self, method: &str, path: &[&str], body: Option<&Value>) -> Result<Answer> {
        // Each part by itself, so that an id can't lead anywhere else.
        let path: String = path.iter().map(|part| format!("/{}", encoded(part))).collect();
        self.stem.ask(method, &format!("/api/admin/apps{path}"), As::Token(&self.token), body.map_or(With::Nothing, With::Json))
    }

    fn secret(&self, id: &str, body: Value) -> Result<String> {
        Ok(self.apps("POST", &[id, "secrets"], Some(&body))?.or_refused()?.text("secret")?.into())
    }

    /// Makes the app at Stem, or finds it there. Returns its id and secret.
    fn register(&self, mut id: String, here: &str, before: Option<&Settings>, talks: bool) -> Result<(String, String)> {
        loop {
            let mut new = json!({ "id": id, "name": APP, "kind": "web", "firstParty": true, "scopes": ["openid", "profile", "email", "groups"] });
            new.as_object_mut().into_iter().for_each(|new| new.extend(addresses(here).as_object().cloned().unwrap_or_default()));
            let made = self.apps("POST", &[], Some(&new))?;
            if made.word() != "app_taken" {
                return Ok((id, made.or_refused()?.text("secret")?.into()));
            }
            let there = self.apps("GET", &[&id], None)?.or_refused()?.body;
            let has = |name: &str, address: String| there[name].as_array().is_some_and(|all| all.iter().any(|one| *one == address));
            ensure!(there["enabled"] != false, "{id} is switched off at Stem. Switch it on there first, under Administration, Apps");
            if there["kind"] == "web" && has("redirectUris", callback(here)) && there["backchannelLogoutUri"] == addresses(here)["backchannelLogoutUri"] {
                // This installation again. The old secret goes on for a day, so nobody notices before the restart.
                return Ok((id.clone(), self.secret(&id, json!({}))?));
            }
            // Another one, perhaps. Never taken over without an answer.
            let found = clean(there["homepage"].as_str().or(there["redirectUris"][0].as_str()).unwrap_or("an address that it doesn't say"));
            let ours = before.is_some_and(|before| before.client_id == id && !before.address.is_empty() && has("redirectUris", callback(&before.address)));
            let free = self.free(&id)?;
            let what = format!("At this Stem there is an app {id:?} already, at {found}{}", if ours { format!(", where this {APP} was until now.") } else { ". It may be another installation.".into() });
            if !talks {
                bail!("{what} Take it over on a terminal, or register this one under another id: {COMMAND} stem connect {} --client-id {free} --register", self.stem.address);
            }
            let answer = crate::ask(&format!("{what}\n  1. Take it over: from then on it is for {here}, and no longer for {found}\n  2. Register this one as {free:?}\nWhich one, or Enter to leave everything as it is: "))?;
            match answer.as_str() {
                "1" => {
                    ensure!(there["kind"] == "web", "{id:?} is another kind of app, so it can't be taken over. Nothing was changed");
                    self.apps("PATCH", &[&id], Some(&addresses(here)))?.or_refused()?;
                    return Ok((id.clone(), self.secret(&id, json!({ "oldEndsInHours": 0 }))?));
                }
                "2" => id = free,
                _ => bail!("nothing was changed"),
            }
        }
    }

    /// Such as `mint-2`.
    fn free(&self, id: &str) -> Result<String> {
        let start = id.rsplit_once('-').filter(|(_, number)| number.parse::<u32>().is_ok()).map_or(id, |(start, _)| start);
        for number in 2..100 {
            let other = format!("{start}-{number}");
            if self.apps("GET", &[&other], None)?.status == 404 {
                return Ok(other);
            }
        }
        bail!("there are too many of {start} at this Stem. Choose an id with --client-id ID --register")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_only_go_where_nobody_listens() {
        assert_eq!(address(" Stem.Example.org ").unwrap(), "https://stem.example.org");
        assert_eq!(address("https://stem.example.org/").unwrap(), "https://stem.example.org");
        for good in ["http://localhost:8170", "http://127.0.0.1:8170", "http://[::1]:8170"] {
            assert_eq!(address(good).unwrap(), good);
        }
        for bad in ["http://stem.example.org", "http://localhost.example.org", "http://127.0.0.1.example.org", "ftp://stem.example.org", "https://stem.example.org/x", "https://me:pw@stem.example.org", "https://stem.example.org/?a", ""] {
            assert!(address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn stem_has_to_reach_the_app() {
        let good = |here: &str, issuer: &str| reachable(here, issuer, &Reporter::Quiet).is_ok();
        assert!(good("https://music.example.org", "https://stem.example.org") && good("http://127.0.0.1:8290", "http://localhost:8170"));
        assert!(address("https://127.1").is_err() && address("https://stem.example.org:70000").is_err() && address("https://a\"b").is_err());
        assert_eq!(address("https://stem.example.org:443").unwrap(), "https://stem.example.org");
        assert!(!good("http://127.0.0.1:8290", "https://stem.example.org") && !good("http://192.168.1.4:8290", "http://localhost:8170"));
    }

    #[test]
    fn a_secret_only_counts_for_its_own_stem_and_id() {
        let folder = tempfile::tempdir().unwrap();
        let home = Home { root: folder.path().into() };
        assert!(environment(&home, &Settings::default()).unwrap().is_empty());
        let kept = Kept { issuer: "https://stem.example.org".into(), client_id: "mint".into(), secret: "quiet".into() };
        keep(&home, &kept, "https://music.example.org").unwrap();
        let settings = read(&home).unwrap().1;
        assert_eq!(environment(&home, &settings).unwrap().last().unwrap().1, "quiet");
        let changed = [Settings { issuer: "https://other.example.org".into(), ..settings.clone() }, Settings { client_id: "mint-2".into(), ..settings.clone() }, Settings { issuer: String::new(), ..settings }];
        for changed in changed {
            let error = format!("{:#}", environment(&home, &changed).unwrap_err());
            assert!(error.contains("stem connect") && !error.contains("quiet"), "{error}");
        }
    }
}
