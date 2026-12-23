//! `mint stem` against a made-up Stem, which answers as the real one does in its docs/api.md.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::FromRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

const HERE: &str = "http://127.0.0.1:8089";
const TOKEN: &str = "an-access-token-of-an-administrator";

/// What the made-up Stem does.
#[derive(Clone)]
struct Inside {
    /// What it calls itself, if not by its address.
    issuer: Option<String>,
    /// What it answers when the launcher asks whether somebody agreed, one after another. Then it agrees.
    waits: Vec<&'static str>,
    scope: &'static str,
    /// Whether whoever agreed may register apps after all.
    allowed: bool,
    apps: BTreeMap<String, Value>,
    secrets: u32,
    asked: Vec<(String, HashMap<String, String>, String)>,
}

struct Stem {
    url: String,
    inside: Arc<Mutex<Inside>>,
    folder: tempfile::TempDir,
}

fn decoded(text: &str) -> String {
    let mut parts = text.split('%');
    let mut all = parts.next().unwrap().as_bytes().to_vec();
    for part in parts {
        all.push(u8::from_str_radix(&part[..2], 16).unwrap());
        all.extend(&part.as_bytes()[2..]);
    }
    String::from_utf8(all).unwrap()
}

fn error(status: u16, word: &str) -> (u16, Value) {
    (status, json!({ "error": word, "error_description": "A sentence of Stem." }))
}

impl Inside {
    fn answer(&mut self, own: &str, line: &str, headers: &HashMap<String, String>, body: &str) -> (u16, Value) {
        let form: HashMap<String, String> = body.split('&').filter_map(|pair| pair.split_once('=')).map(|(name, value)| (name.to_owned(), decoded(value))).collect();
        let field = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
        let given: Value = serde_json::from_str(body).unwrap_or_default();
        match line {
            "GET /.well-known/openid-configuration" => return (200, json!({ "issuer": self.issuer.as_deref().unwrap_or(own) })),
            "POST /oauth/device" => {
                assert_eq!((field("client_id"), field("scope"), field("resource")), ("stem-cli", "openid stem:apps.read stem:apps.write", own));
                return (200, json!({ "device_code": "the-device-code", "user_code": "BCDF-GHJK", "verification_uri": format!("{own}/device"), "expires_in": 5, "interval": 1 }));
            }
            "POST /oauth/token" if field("grant_type") == "authorization_code" => {
                // An id and a secret in the header, as RFC 6749 wants them.
                let right = headers.get("authorization").is_some_and(|given| given == "Basic bWludC0yOnRoZSUyRmdpdmVuJTIwc2VjcmV0");
                return if right { error(400, "invalid_grant") } else { error(401, "invalid_client") };
            }
            "POST /oauth/token" => {
                assert_eq!((field("device_code"), field("resource")), ("the-device-code", own));
                return match self.waits.is_empty() {
                    false => error(400, self.waits.remove(0)),
                    true => (200, json!({ "access_token": TOKEN, "token_type": "Bearer", "expires_in": 300, "scope": self.scope })),
                };
            }
            "POST /oauth/revoke" => {
                assert_eq!(field("token"), TOKEN);
                return (200, json!({}));
            }
            _ => {}
        }
        if headers.get("authorization").map(String::as_str) != Some(&format!("Bearer {TOKEN}")) || !self.allowed {
            return (403, json!({ "error": "You aren't allowed to do this.", "code": "not_allowed" }));
        }
        self.secrets += 1;
        let secret = format!("stem_secret_{}", self.secrets);
        let path: Vec<&str> = line.split_once("/api/admin/apps").expect("an address of Stem").1.split('/').skip(1).collect();
        match (line.split(' ').next().unwrap(), path.as_slice()) {
            ("POST", []) => {
                let id = given["id"].as_str().unwrap().to_owned();
                if self.apps.contains_key(&id) {
                    return (409, json!({ "error": "There is an app with this id already.", "code": "app_taken" }));
                }
                let mut app = given;
                app["enabled"] = true.into();
                self.apps.insert(id, app.clone());
                (201, json!({ "app": app, "secret": secret }))
            }
            ("GET", [id]) => self.apps.get(*id).map_or((404, json!({ "error": "There is no such app.", "code": "not_found" })), |app| (200, app.clone())),
            ("PATCH", [id]) => {
                let app = self.apps.get_mut(*id).unwrap();
                given.as_object().unwrap().iter().for_each(|(name, value)| app[name] = value.clone());
                (200, app.clone())
            }
            ("POST", [id, "secrets"]) => (200, json!({ "app": self.apps[*id], "secret": secret })),
            _ => panic!("nobody should ask for {line}"),
        }
    }
}

fn serve(stream: TcpStream, own: &str, inside: &Mutex<Inside>) {
    let mut reader = BufReader::new(stream);
    loop {
        let mut first = String::new();
        if reader.read_line(&mut first).unwrap_or(0) == 0 {
            return;
        }
        let line = first.rsplit_once(' ').unwrap().0.to_owned();
        let mut headers = HashMap::new();
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).unwrap();
            let Some((name, value)) = header.trim().split_once(": ") else { break };
            headers.insert(name.to_lowercase(), value.to_owned());
        }
        let mut body = vec![0; headers.get("content-length").map_or(0, |length| length.parse().unwrap())];
        reader.read_exact(&mut body).unwrap();
        let body = String::from_utf8(body).unwrap();
        let (status, answer) = {
            let mut inside = inside.lock().unwrap();
            inside.asked.push((line.clone(), headers.clone(), body.clone()));
            inside.answer(own, &line, &headers, &body)
        };
        let answer = answer.to_string();
        let head = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n", answer.len());
        if reader.get_mut().write_all(format!("{head}{answer}").as_bytes()).is_err() {
            return;
        }
    }
}

impl Stem {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let inside = Inside { issuer: None, waits: vec![], scope: "openid stem:apps.read stem:apps.write", allowed: true, apps: BTreeMap::new(), secrets: 0, asked: vec![] };
        let inside = Arc::new(Mutex::new(inside));
        let (own, shared) = (url.clone(), inside.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (own, inside) = (own.clone(), shared.clone());
                std::thread::spawn(move || serve(stream, &own, &inside));
            }
        });
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("config")).unwrap();
        std::fs::write(folder.path().join("config/mint.toml"), format!("[server]\npublic_url = \"{HERE}\"\n")).unwrap();
        Self { url, inside, folder }
    }

    fn set(&self, change: impl FnOnce(&mut Inside)) {
        change(&mut self.inside.lock().unwrap());
    }

    fn count(&self, line: &str) -> usize {
        self.inside.lock().unwrap().asked.iter().filter(|(asked, ..)| asked == line).count()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mint"));
        for (key, _) in std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("MINT_")) {
            cmd.env_remove(key);
        }
        cmd.arg("--home").arg(self.folder.path()).args(args).env("NO_COLOR", "1").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd
    }

    /// Whether it worked, and everything it said.
    fn run(&self, args: &[&str]) -> (bool, String) {
        said(self.command(args).output().unwrap())
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join("config").join(name)
    }

    fn settings(&self) -> String {
        std::fs::read_to_string(self.file("mint.toml")).unwrap_or_default()
    }

    fn secret(&self) -> Option<String> {
        let kept: Value = serde_json::from_slice(&std::fs::read(self.file("stem-secret.json")).ok()?).unwrap();
        Some(kept["secret"].as_str().unwrap().to_owned())
    }
}

fn said(output: Output) -> (bool, String) {
    (output.status.success(), format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
}

/// A command with somebody at its terminal.
struct Terminal {
    child: Child,
    screen: File,
    seen: String,
}

impl Terminal {
    fn open(mut cmd: Command) -> Self {
        let (mut ours, mut theirs) = (0, 0);
        assert_eq!(unsafe { libc::openpty(&mut ours, &mut theirs, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) }, 0);
        let (screen, theirs) = unsafe { (File::from_raw_fd(ours), File::from_raw_fd(theirs)) };
        // Or the command would keep our end open itself.
        unsafe { libc::fcntl(ours, libc::F_SETFD, libc::FD_CLOEXEC) };
        let child = cmd.stdin(theirs.try_clone().unwrap()).stdout(theirs.try_clone().unwrap()).stderr(theirs).spawn().unwrap();
        Self { child, screen, seen: String::new() }
    }

    /// Waits for `text`, then types.
    fn on(&mut self, text: &str, answer: &str) -> &mut Self {
        let mut some = [0; 1024];
        while !self.seen.contains(text) {
            let read = self.screen.read(&mut some).unwrap_or(0);
            assert!(read > 0, "it ended without {text:?}:\n{}", self.seen);
            self.seen.push_str(&String::from_utf8_lossy(&some[..read]));
        }
        self.screen.write_all(format!("{answer}\n").as_bytes()).unwrap();
        self
    }

    fn end(mut self) -> (bool, String) {
        let mut rest = Vec::new();
        // The other end being closed is an error here, after all that was written.
        let _ = self.screen.read_to_end(&mut rest);
        (self.child.wait().unwrap().success(), format!("{}{}", self.seen, String::from_utf8_lossy(&rest)).replace('\r', ""))
    }
}

#[test]
fn it_connects_says_so_and_forgets() {
    let stem = Stem::start();
    assert!(stem.run(&["stem"]).1.starts_with("Mint isn't connected with a Stem"));
    stem.set(|inside| inside.waits = vec!["authorization_pending"]);
    let (good, text) = stem.run(&["stem", "connect", &stem.url]);
    assert!(good && text.contains("BCDF-GHJK") && text.contains(&format!("Open {}/device as an administrator of Stem", stem.url)) && text.contains("mint start"), "{text}");
    let app = stem.inside.lock().unwrap().apps["mint"].clone();
    let wanted = json!({
        "id": "mint", "name": "Mint", "kind": "web", "firstParty": true, "homepage": HERE, "redirectUris": [format!("{HERE}/api/auth/stem/callback")], "logoutUris": [format!("{HERE}/")],
        "backchannelLogoutUri": format!("{HERE}/api/auth/stem/logout"), "scopes": ["openid", "profile", "email", "groups"], "enabled": true,
    });
    assert_eq!(app, wanted);
    assert_eq!(stem.count("POST /oauth/revoke"), 1);
    assert_eq!(std::fs::metadata(stem.file("stem-secret.json")).unwrap().permissions().mode() & 0o777, 0o600);
    let secret = stem.secret().unwrap();
    assert!(stem.settings().contains(&format!("issuer = \"{}\"", stem.url)));

    // Nothing that shows something shows a secret, and the token is nowhere.
    let status = stem.run(&["stem"]).1;
    assert!(status.contains(&format!("connected with {} as \"mint\"", stem.url)) && status.contains("It answers."), "{status}");
    let doctor = stem.run(&["doctor"]).1;
    assert!(doctor.contains(&format!("Stem at {} answers", stem.url)) && doctor.contains("The secret for Stem is readable only by you"), "{doctor}");
    let shown = [text, status, doctor, stem.run(&["config"]).1, stem.settings()].join("\n");
    assert!(!shown.contains(&secret) && !shown.contains(TOKEN), "{shown}");
    for entry in std::fs::read_dir(stem.file("")).unwrap().flatten() {
        assert!(!std::fs::read_to_string(entry.path()).unwrap().contains(TOKEN));
    }

    // Another address, and others who can read the secret.
    std::fs::set_permissions(stem.file("stem-secret.json"), PermissionsExt::from_mode(0o644)).unwrap();
    assert!(stem.run(&["config", "set", "server.public_url", "http://127.0.0.1:8090"]).0);
    let doctor = stem.run(&["doctor"]).1;
    assert!(doctor.contains("now it is at http://127.0.0.1:8090") && doctor.contains("chmod 600"), "{doctor}");
    assert!(stem.run(&["config", "set", "server.public_url", HERE]).0);

    // Without a terminal nobody could say yes.
    assert!(!stem.run(&["stem", "disconnect"]).0 && stem.secret().is_some());
    let (good, text) = stem.run(&["stem", "disconnect", "-y"]);
    assert!(good && text.contains("stem apps remove mint") && stem.secret().is_none(), "{text}");
    assert!(!stem.settings().contains("[stem]") && stem.run(&["stem", "disconnect"]).0);
}

#[test]
fn a_new_address_is_said_at_once_while_stem_knows_the_old_one() {
    let stem = Stem::start();
    let set = |key: &str, value: &str| {
        let output = stem.command(&["config", "set", key, value]).output().unwrap();
        assert!(output.status.success(), "{key}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    };
    let other = "http://127.0.0.1:8090";
    assert_eq!((set("server.public_url", other), set("server.public_url", HERE)), (String::new(), String::new()), "without a Stem");
    assert!(stem.run(&["stem", "connect", &stem.url]).0);
    let says = |text: String, here: &str| assert!(text.contains(&format!("Stem knows Mint at {HERE}, but now it is at {here}")) && text.contains(&format!("mint stem connect {}", stem.url)), "{here}: {text}");
    says(set("server.public_url", other), other);
    assert_eq!(set("server.public_url", HERE), "", "back where Stem knows it");
    // Neither changes the address.
    assert_eq!((set("server.port", "8091"), set("tunnel.hostname", "mint.example.org")), (String::new(), String::new()));
    says(set("tunnel.enabled", "true"), "https://mint.example.org");
    assert_eq!(set("tunnel.enabled", "false"), "");
    says(set("server.domain", "music.example.org"), "https://music.example.org");
}

#[test]
fn what_goes_wrong_has_a_sentence_and_changes_nothing() {
    let stem = Stem::start();
    assert!(stem.run(&["stem", "connect", &stem.url]).0);
    let before = (stem.settings(), stem.secret());
    let refused = |args: &[&str], why: &str| {
        let (good, text) = stem.run(&[&["stem", "connect"], args].concat());
        assert!(!good && text.contains(why), "{why}\n{text}");
        assert_eq!((stem.settings(), stem.secret()), before, "{why}");
    };
    let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    refused(&["http://stem.example.org"], "needs https://");
    refused(&["https://stem.example.org/path"], "isn't the address of a Stem");
    refused(&["https://stem.example.org"], "mint config set server.public_url");
    refused(&[&format!("http://{nobody}"), "-y"], "nothing answers");
    refused(&[&stem.url], "--yes");
    stem.set(|inside| inside.issuer = Some("https://stem.example.org".into()));
    refused(&["-y"], "calls itself https://stem.example.org");
    stem.set(|inside| (inside.issuer, inside.waits) = (None, vec!["access_denied"]));
    refused(&["-y"], "said no");
    stem.set(|inside| inside.waits = vec!["expired_token"]);
    refused(&["-y"], "nobody agreed in time");
    stem.set(|inside| inside.waits = vec!["authorization_pending"; 20]);
    refused(&["-y"], "nobody agreed in time");
    assert_eq!(stem.count("POST /oauth/revoke"), 1);
    // Somebody agreed who may not register apps; Stem may also only notice later. What they gave is given back.
    stem.set(|inside| (inside.waits, inside.scope) = (vec![], "openid"));
    refused(&["-y"], "isn't allowed to register apps");
    stem.set(|inside| (inside.scope, inside.allowed) = ("openid stem:apps.write", false));
    refused(&["-y"], "You aren't allowed to do this.");
    assert_eq!(stem.count("POST /oauth/revoke"), 3);

    // A Stem that is away is a warning for `doctor`, not a problem.
    stem.set(|inside| inside.issuer = Some("https://stem.example.org".into()));
    let doctor = stem.run(&["doctor"]).1;
    assert!(doctor.contains("[warn] Signing in with Stem doesn't work now") && !doctor.contains("[BAD ]"), "{doctor}");
}

#[test]
fn an_app_that_is_there_is_only_taken_over_with_an_answer() {
    let stem = Stem::start();
    // This installation again: the app stays, and only the secret is new.
    assert!(stem.run(&["stem", "connect", &stem.url]).0);
    let first = stem.secret();
    assert!(stem.run(&["stem", "connect", "-y"]).0 && stem.secret() != first);
    assert!(stem.inside.lock().unwrap().apps.len() == 1 && stem.count("POST /api/admin/apps/mint/secrets") == 1);

    let elsewhere = json!({ "id": "mint", "kind": "web", "enabled": true, "homepage": "https://music.example.org", "redirectUris": ["https://music.example.org/api/auth/stem/callback"], "backchannelLogoutUri": null });
    stem.set(|inside| drop(inside.apps.insert("mint".into(), elsewhere.clone())));
    let (good, text) = stem.run(&["stem", "connect", "-y"]);
    assert!(!good && text.contains("at https://music.example.org") && text.contains("--client-id mint-2 --register"), "{text}");
    let ask = |answer: &str| {
        let mut terminal = Terminal::open(stem.command(&["stem", "connect", "-y"]));
        terminal.on("Which one", answer);
        terminal.end()
    };
    let (good, text) = ask("");
    assert!(!good && text.contains("nothing was changed") && stem.inside.lock().unwrap().apps["mint"] == elsewhere, "{text}");
    let (good, text) = ask("2");
    assert!(good && text.contains("as \"mint-2\"") && stem.inside.lock().unwrap().apps["mint"] == elsewhere, "{text}");
    assert!(stem.run(&["stem", "connect", "-y"]).1.contains("mint-2"), "the id is kept");
    assert!(stem.run(&["stem", "connect", "-y", "--client-id", "mint-7", "--register"]).1.contains("mint-7"));
    assert!(stem.run(&["stem", "disconnect", "-y"]).0);
    let mut terminal = Terminal::open(stem.command(&["stem", "connect", &stem.url]));
    terminal.on("Which one", "1");
    let (good, text) = terminal.end();
    let app = stem.inside.lock().unwrap().apps["mint"].clone();
    assert!(good && app["homepage"] == HERE && app["backchannelLogoutUri"] == format!("{HERE}/api/auth/stem/logout"), "{text}\n{app}");
}

#[test]
fn an_id_and_secret_from_an_administrator_need_no_permission() {
    let stem = Stem::start();
    let give = |secret: &str| {
        let mut child = stem.command(&["stem", "connect", &stem.url, "--client-id", "mint-2"]).stdin(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(secret.as_bytes()).unwrap();
        said(child.wait_with_output().unwrap())
    };
    let (good, text) = give("another secret\n");
    assert!(!good && text.contains("the secret is another one") && !text.contains("another secret") && stem.secret().is_none(), "{text}");
    let (good, text) = give("the/given secret\n");
    assert!(good && !text.contains("the/given secret"), "{text}");
    assert_eq!((stem.secret().as_deref(), stem.count("POST /oauth/device")), (Some("the/given secret"), 0));
}

#[test]
fn the_first_start_asks_once_and_goes_on_whatever_happens() {
    let question = "Do you use Stem";
    let stem = Stem::start();
    // Nobody is there to answer, or doesn't want to be asked.
    assert!(!stem.run(&["start", "--no-build"]).1.contains(question));
    // Somebody who updates an older Mint isn't new.
    let data = stem.folder.path().join("data/postgres");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("PG_VERSION"), "18").unwrap();
    let start = |args: &[&str]| Terminal::open(stem.command(&[&["start", "--no-build"], args].concat()));
    assert!(!start(&["-y"]).end().1.contains(question));
    assert!(!start(&[]).end().1.contains(question));
    std::fs::remove_file(data.join("PG_VERSION")).unwrap();
    // Enter: exactly the settings from before.
    let before = stem.settings();
    let mut terminal = start(&[]);
    terminal.on("Enter to go on without: ", "");
    let (_, text) = terminal.end();
    assert!(text.contains("mint stem connect") && text.contains("error: "), "{text}");
    assert!(stem.settings() == before && stem.secret().is_none() && stem.count("POST /oauth/device") == 0);
    assert!(!start(&[]).end().1.contains(question), "it is asked once");

    // An address that doesn't work doesn't stop anything.
    let stem = Stem::start();
    let mut terminal = Terminal::open(stem.command(&["start", "--no-build"]));
    terminal.on("Enter to go on without: ", "https://stem.example.org");
    let (_, text) = terminal.end();
    assert!(text.contains("server.public_url") && text.contains("goes on without") && text.contains("error: "), "{text}");
    let stem = Stem::start();
    let mut terminal = Terminal::open(stem.command(&["start", "--no-build"]));
    terminal.on("Enter to go on without: ", &stem.url);
    let (_, text) = terminal.end();
    assert!(text.contains("Mint is connected with") && stem.secret().is_some(), "{text}");

    // Scripts answer beforehand, with nothing too.
    let stem = Stem::start();
    let (_, text) = said(stem.command(&["start", "--no-build"]).env("MINT_STEM_ADDRESS", &stem.url).output().unwrap());
    assert!(text.contains("BCDF-GHJK") && text.contains("Mint is connected with") && stem.secret().is_some(), "{text}");
    let stem = Stem::start();
    let mut cmd = stem.command(&["start", "--no-build"]);
    cmd.env("MINT_STEM_ADDRESS", "");
    assert!(!Terminal::open(cmd).end().1.contains(question));
}
