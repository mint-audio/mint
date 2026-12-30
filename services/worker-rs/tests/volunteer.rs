//! The whole program, against a pretended Mint server, with a source of small plugins that really run.

use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path as At, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const TOKEN: &str = "mw_abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
const WAIT: Duration = Duration::from_secs(40);

fn until<T>(what: &str, mut ask: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = ask() {
            return found;
        }
        assert!(started.elapsed() < WAIT, "{what} didn't happen");
        std::thread::sleep(Duration::from_millis(30));
    }
}

// ----- a server --------------------------------------------------------------------------

#[derive(Default)]
struct Seen {
    protocol: u64,
    questions: Vec<Value>,
    jobs: Vec<Value>,
    beats: Vec<Value>,
    waits: usize,
    answers: Vec<Value>,
    uploads: Vec<(String, Value, Vec<u8>)>,
    fails: Vec<(String, Value)>,
}

#[derive(Clone)]
struct Mint(Arc<Mutex<Seen>>, String);

async fn claim(State(mint): State<Mint>, Json(body): Json<Value>) -> Json<Value> {
    let songs = body["kinds"].as_array().unwrap().iter().any(|kind| kind == "acquisition");
    let mut seen = mint.seen();
    let job = if songs && !seen.jobs.is_empty() { seen.jobs.remove(0) } else { Value::Null };
    Json(json!({ "job": job }))
}

async fn wait(State(mint): State<Mint>) -> Response {
    mint.seen().waits += 1;
    if mint.seen().protocol < 3 {
        return StatusCode::NOT_FOUND.into_response();
    }
    for _ in 0..40 {
        {
            let mut seen = mint.seen();
            let questions = std::mem::take(&mut seen.questions);
            if !questions.is_empty() || !seen.jobs.is_empty() {
                return Json(json!({ "questions": questions, "job": !seen.jobs.is_empty() })).into_response();
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Json(json!({ "questions": [], "job": false })).into_response()
}

impl Mint {
    fn new(protocol: u64) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mint = Self(Arc::new(Mutex::new(Seen { protocol, ..Seen::default() })), format!("http://{}", listener.local_addr().unwrap()));
        let routes = Router::new()
            .route("/heartbeat", post(|State(mint): State<Mint>, headers: HeaderMap, Json(beat): Json<Value>| async move {
                assert_eq!(headers["authorization"], format!("Bearer {TOKEN}"));
                mint.seen().beats.push(beat);
                let mut reply = json!({"worker": {"name": "Ada", "kinds": {"acquisition": true, "analysis": false}}, "pollMs": 2000, "heartbeatMs": 30000, "protocol": mint.seen().protocol});
                if mint.seen().protocol > 2 {
                    reply["suggested"] = json!([{"id": "wished", "name": "Wished"}, {"id": "../x", "name": "Bad"}]);
                }
                Json(reply)
            }))
            .route("/claim", post(claim))
            .route("/wait", post(wait))
            .route("/answers", post(|State(mint): State<Mint>, Json(answer): Json<Value>| async move {
                mint.seen().answers.push(answer);
                StatusCode::NO_CONTENT
            }))
            .route("/jobs/{id}/progress", post(|At(id): At<String>| async move { if id == "lost" { StatusCode::CONFLICT.into_response() } else { Json(json!({})).into_response() } }))
            .route("/jobs/{id}/audio", put(|State(mint): State<Mint>, At(id): At<String>, headers: HeaderMap, body: Bytes| async move {
                let meta = URL_SAFE_NO_PAD.decode(&headers["x-mint-meta"]).unwrap();
                mint.seen().uploads.push((id, serde_json::from_slice(&meta).unwrap(), body.to_vec()));
                Json(json!({"ok": true}))
            }))
            .route("/jobs/{id}/fail", post(|State(mint): State<Mint>, At(id): At<String>, Json(body): Json<Value>| async move {
                mint.seen().fails.push((id, body));
                Json(json!({"ok": true}))
            }))
            .route("/version", get(|| async { Json(json!({"version": "9"})) }));
        let app = Router::new().nest("/api/agent/v1", routes).with_state(mint.clone());
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            runtime.block_on(async { axum::serve(tokio::net::TcpListener::from_std(listener).unwrap(), app).await.unwrap() });
        });
        mint
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap()
    }

    /// The plugins of the last heartbeat that can work.
    fn ready(&self) -> Vec<String> {
        let seen = self.seen();
        let Some(beat) = seen.beats.last() else { return Vec::new() };
        let ready = beat["plugins"].as_array().unwrap().iter().filter(|plugin| plugin["ready"] == true);
        ready.map(|plugin| plugin["id"].as_str().unwrap().to_owned()).collect()
    }

    fn ask(&self, id: &str, exact: Value, plugins: Value) {
        let song = json!({"title": "One Song", "artists": ["Ada"], "album": null, "seconds": 200, "isrc": null});
        self.seen().questions.push(json!({"id": id, "expiresInMs": 5000, "song": song, "exact": exact, "plugins": plugins}));
    }

    fn answer(&self, id: &str, about: &str) -> Value {
        until(&format!("an answer to {id} about {about}"), || {
            self.seen().answers.iter().find(|answer| answer["id"] == id && answer.to_string().contains(about)).cloned()
        })
    }

    fn give(&self, id: &str, plugin: &str, item: &str) {
        self.seen().jobs.push(json!({"kind": "fetch", "jobId": id, "leaseId": "l", "leaseExpiresAt": "x", "plugin": plugin, "item": item, "title": "One Song", "artist": "Ada", "maxBytes": 1_000_000}));
    }

    fn failed(&self, id: &str) -> Value {
        until(&format!("the failure of {id}"), || self.seen().fails.iter().find(|fail| fail.0 == id).map(|fail| fail.1.clone()))
    }

    fn upload(&self, id: &str) -> (Value, Vec<u8>) {
        until(&format!("the song of {id}"), || self.seen().uploads.iter().find(|upload| upload.0 == id).map(|upload| (upload.1.clone(), upload.2.clone())))
    }
}

// ----- a computer ----------------------------------------------------------------------

struct Computer {
    root: PathBuf,
    worker: Option<Child>,
}

impl Computer {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("mint-worker-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("data/bin")).unwrap();
        // So that nothing is downloaded for the analysis.
        #[cfg(unix)]
        for tool in ["ffmpeg", "ffprobe"] {
            use std::os::unix::fs::PermissionsExt;
            let file = root.join("data/bin").join(tool);
            std::fs::write(&file, "#!/bin/sh\necho 'ffmpeg version 1'\necho fd\n").unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self { root, worker: None }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mint-worker"));
        cmd.args(args).stdin(Stdio::null());
        cmd.env("MINT_CONFIG_DIR", self.root.join("config")).env("MINT_DATA_DIR", self.root.join("data"));
        cmd
    }

    fn output(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// What a command that goes well says.
    fn says(&self, args: &[&str]) -> String {
        let output = self.output(args);
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{args:?}: {said}{}", String::from_utf8_lossy(&output.stderr));
        said
    }

    fn refuses(&self, args: &[&str]) -> String {
        let output = self.output(args);
        assert!(!output.status.success(), "{args:?}");
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    fn start(&mut self, mint: &Mint) {
        let log = std::fs::File::create(self.root.join("worker.log")).unwrap();
        let mut cmd = self.command(&["run", "--server", &mint.1, "--token", TOKEN]);
        self.worker = Some(cmd.env("MINT_INVITE", "secret").stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap());
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.join("worker.log")).unwrap_or_default()
    }

    /// Whether a plugin listens where it last said it does.
    fn listens(&self, plugin: &str) -> bool {
        let port = std::fs::read_to_string(self.root.join("data/plugin-cache").join(plugin).join("port")).ok().and_then(|port| port.parse::<u16>().ok());
        port.is_some_and(|port| TcpStream::connect(("127.0.0.1", port)).is_ok())
    }

    fn kill(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            let _ = worker.kill();
            let _ = worker.wait();
        }
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        self.kill();
        if std::thread::panicking() {
            eprintln!("{}", self.log());
        }
        std::thread::sleep(Duration::from_millis(300));
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.root).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

// ----- a source ---------------------------------------------------------------------------

fn tiny() -> Vec<u8> {
    let test = std::env::current_exe().unwrap();
    let name = format!("examples/tiny-plugin{}", std::env::consts::EXE_SUFFIX);
    let file = test.ancestors().map(|dir| dir.join(&name)).find(|file| file.is_file());
    std::fs::read(file.expect("run `cargo test` without --test once")).unwrap()
}

fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

/// Puts `plugins` with their programs into a signed folder.
fn publish(folder: &Path, serial: u64, version: &str, plugins: &[(&str, &[u8])]) {
    let key = key();
    std::fs::create_dir_all(folder).unwrap();
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let entries: Vec<Value> = plugins
        .iter()
        .map(|(id, program)| {
            let does = if *id == "tiny-download" { "download" } else { "catalog" };
            let mut manifest = json!({"id": id, "name": format!("The {id}"), "version": version, "protocol": 2, "does": [does], "runs_for": ["plugins"], "program": id});
            if *id == "tiny-account" {
                manifest["account"] = json!({"label": "Tiny", "file": "config/tiny-account"});
            }
            if *id == "tiny-feature" {
                manifest["does"] = json!(["catalog", "feature"]);
                manifest["feature"] = json!({"contract": 1});
            }
            let file = format!("{id}-{version}.mintplugin");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(folder.join(&file)).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            for (name, bytes) in [("plugin.json".to_owned(), manifest.to_string().as_bytes()), (format!("bin/{id}{}", std::env::consts::EXE_SUFFIX), *program)] {
                zip.start_file(name, options).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
            let bytes = std::fs::read(folder.join(&file)).unwrap();
            manifest["versions"] = json!([{"version": version, "packages": {platform.clone(): {"file": file, "bytes": bytes.len(), "sha256": format!("{:x}", Sha256::digest(&bytes))}}}]);
            manifest
        })
        .collect();
    let list = json!({"format": 1, "name": "Small things", "key": STANDARD.encode(key.verifying_key().as_bytes()), "serial": serial, "plugins": entries}).to_string();
    sign(folder, &list);
}

fn sign(folder: &Path, list: &str) {
    std::fs::write(folder.join("mint-source.json"), list).unwrap();
    std::fs::write(folder.join("mint-source.json.sig"), STANDARD.encode(key().sign(list.as_bytes()).to_bytes())).unwrap();
}

// ----- tests ----------------------------------------------------------------------------

#[test]
fn songs_come_from_the_plugins_the_volunteer_allows() {
    let (mint, mut computer) = (Mint::new(3), Computer::new("new"));
    let source = computer.root.join("source");
    publish(&source, 1, "1.0", &[("tiny-catalog", &tiny()), ("tiny-account", &tiny()), ("tiny-download", &tiny())]);
    let at = source.display().to_string();
    assert!(computer.refuses(&["source", "add", &at]).contains("--yes"));
    assert!(computer.says(&["plugins", "add", &at, "--yes"]).contains("Key:"));
    assert!(computer.says(&["plugins"]).contains("can be installed: mint-worker plugins install tiny-catalog"));
    assert!(computer.says(&["plugins", "install", "tiny-catalog", "--yes"]).contains("may help your Mint server now"));
    assert!(computer.says(&["plugins", "install", "tiny-account", "--yes"]).contains("only once you say so"));
    computer.says(&["plugins", "install", "tiny-download", "--yes"]);
    assert!(computer.refuses(&["plugins", "install", "tiny-catalog", "--yes"]).contains("installed already"));

    computer.start(&mint);
    until("both plugins being ready", || (mint.ready() == ["tiny-catalog", "tiny-download"]).then_some(()));
    let beat = mint.seen().beats.last().unwrap().clone();
    assert_eq!((&beat["protocol"], &beat["capabilities"]["acquisition"], beat["plugins"].as_array().unwrap().len()), (&json!(3), &json!(true), 2), "{beat}");
    assert!(!beat.to_string().contains("tiny-account"), "what isn't allowed stays unknown");
    assert!(computer.says(&["plugins"]).contains("Your Mint server could use: Wished."));

    // Who has it?
    mint.ask("q1", json!([{"plugin": "tiny-download", "item": "abcdefghijk"}]), json!(["tiny-catalog", "tiny-account", "nobody"]));
    let found = mint.answer("q1", "s1");
    assert_eq!(found["offers"].as_array().unwrap().len(), 2, "{found}");
    assert_eq!(found["offers"][0], json!({"plugin": "tiny-catalog", "item": "s1", "title": "One Song", "artist": "Ada", "album": null, "seconds": 200, "isrc": "USABC2400001", "explicit": false,
        "quality": {"codec": "flac", "lossless": true, "bitrate": 900, "bytes": 300_000}}));
    let exact = mint.answer("q1", "abcdefghijk");
    assert_eq!((&exact["offers"][0]["quality"], &exact["offers"][0]["title"]), (&json!({"codec": "opus", "lossless": false, "bytes": 40_000}), &Value::Null));
    assert_eq!(mint.answer("q1", "nobody")["missing"], json!(["nobody"]));
    assert_eq!(mint.answer("q1", "tiny-account")["missing"], json!(["tiny-account"]));
    mint.ask("q2", json!([{"plugin": "tiny-download", "item": "limited_now"}, {"plugin": "tiny-catalog", "item": "s1"}]), json!([]));
    assert_eq!(mint.answer("q2", "tiny-download")["later"], json!([{"plugin": "tiny-download", "seconds": 600}]));
    assert_eq!(mint.answer("q2", "tiny-catalog")["offers"][0]["item"], "s1");

    // Fetching, at once and not at the next poll.
    let asked = Instant::now();
    mint.give("j1", "tiny-catalog", "s1");
    let (meta, song) = mint.upload("j1");
    assert!(asked.elapsed() < Duration::from_millis(1500), "{:?}", asked.elapsed());
    assert_eq!((meta, song), (json!({"plugin": "tiny-catalog", "version": "1.0"}), vec![7u8; 300_000]));
    mint.give("j2", "tiny-catalog", "gone");
    let failed = mint.failed("j2");
    assert_eq!((&failed["code"], &failed["retryable"]), (&json!("missing"), &json!(false)));
    mint.give("j3", "tiny-account", "s1");
    assert_eq!(mint.failed("j3")["code"], "later", "it isn't allowed");
    mint.give("j4", "tiny-download", "abcdefghijk");
    assert_eq!(mint.upload("j4").1.len(), 40_000);
    mint.ask("q3", json!([{"plugin": "tiny-download", "item": "abcdefghijk"}]), json!([]));
    let seconds = mint.answer("q3", "tiny-download")["later"][0]["seconds"].as_u64().unwrap();
    assert!((1..=15).contains(&seconds), "such a source is left alone for a moment");

    // The account, while the worker runs.
    assert!(computer.says(&["plugins", "allow", "tiny-account", "--yes"]).contains("sign in"));
    until("the trouble", || mint.seen().beats.last().filter(|beat| beat.to_string().contains("somebody has to sign in on that computer")).map(drop));
    computer.says(&["plugins", "login", "tiny-account", "--key", "new"]);
    until("the account plugin", || mint.ready().contains(&"tiny-account".to_owned()).then_some(()));
    computer.says(&["plugins", "status", "tiny-account"]);
    computer.says(&["plugins", "forbid", "tiny-account"]);
    until("the account plugin ending", || (!computer.listens("tiny-account") && !mint.ready().contains(&"tiny-account".to_owned())).then_some(()));

    // Limits count at once.
    computer.says(&["limits", "--data", "100KB"]);
    mint.ask("q4", json!([]), json!(["tiny-catalog"]));
    assert!(mint.answer("q4", "tiny-catalog")["later"][0]["seconds"].as_u64().unwrap() > 0);
    assert!(computer.says(&["limits", "--data", "off"]).contains("no limit"));

    // A song nobody wants any more is dropped.
    mint.give("lost", "tiny-catalog", "s2");
    until("the song being dropped", || computer.log().contains("took this job back").then_some(()));
    assert!(!mint.seen().fails.iter().any(|fail| fail.0 == "lost"));

    // However the worker ends, its plugins do too.
    assert!(computer.listens("tiny-catalog"));
    computer.kill();
    until("the plugins ending", || (!computer.listens("tiny-catalog") && !computer.listens("tiny-download")).then_some(()));
}

#[test]
fn a_feature_of_the_server_stays_on_the_server() {
    let computer = Computer::new("feature");
    let source = computer.root.join("source");
    publish(&source, 1, "1.0", &[("tiny-catalog", &tiny()), ("tiny-feature", &tiny())]);
    computer.says(&["source", "add", &source.display().to_string(), "--yes"]);
    let there = computer.says(&["plugins"]);
    assert!(there.contains("tiny-catalog") && !there.contains("tiny-feature"), "{there}");
    assert!(computer.refuses(&["plugins", "install", "tiny-feature", "--yes"]).contains("keeps its data there"));
    // Nor does one that hears what happens in Mint run elsewhere.
    computer.says(&["plugins", "install", "tiny-catalog", "--yes"]);
    publish(&source, 2, "1.1", &[("tiny-catalog", &tiny())]);
    let list = std::fs::read_to_string(source.join("mint-source.json")).unwrap();
    let with = |more: &str| list.replace(r#"["catalog"]"#, &format!(r#"["catalog","{more}"]"#));
    sign(&source, &with("link"));
    assert!(computer.refuses(&["plugins", "update"]).contains("keeps its data there"));
    // One that becomes a feature with an update isn't taken, and the version before goes on.
    sign(&source, &with("feature"));
    assert!(computer.refuses(&["plugins", "update"]).contains("keeps its data there"));
    assert!(computer.says(&["plugins"]).contains("The tiny-catalog 1.0"));
}

#[test]
fn a_server_from_before_only_gets_downloads() {
    let (mint, mut computer) = (Mint::new(2), Computer::new("old"));
    // From when this program downloaded by itself.
    std::fs::write(computer.root.join(format!("data/bin/yt-dlp{}", std::env::consts::EXE_SUFFIX)), "x").unwrap();
    let source = computer.root.join("source");
    publish(&source, 1, "1.0", &[("tiny-catalog", &tiny()), ("tiny-download", &tiny())]);
    computer.says(&["source", "add", &source.display().to_string(), "--yes"]);
    computer.says(&["plugins", "install", "tiny-catalog", "--yes"]);
    computer.start(&mint);
    until("the plugin", || (mint.ready() == ["tiny-catalog"]).then_some(()));
    assert_eq!(mint.seen().beats.last().unwrap()["capabilities"]["acquisition"], false, "such a server can't ask for it");
    assert!(computer.log().contains("Fetching songs has changed") && !computer.log().to_lowercase().contains("youtube"));

    computer.says(&["plugins", "install", "tiny-download", "--yes"]);
    until("the downloads", || mint.seen().beats.last().filter(|beat| beat["capabilities"]["acquisition"] == true).map(drop));
    mint.seen().jobs.push(json!({"kind": "acquisition", "jobId": "j1", "leaseId": "l", "leaseExpiresAt": "x", "videoId": "abcdefghijk", "title": "T", "artist": "A", "album": null, "durationSec": 200, "maxBytes": 1_000_000}));
    let (_, song) = mint.upload("j1");
    assert!(song.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) && song.len() == 40_000);
    assert_eq!(mint.seen().waits, 0, "it is never asked what it doesn't know");
}

#[test]
fn updates_only_stay_if_they_work() {
    let (mint, mut computer) = (Mint::new(3), Computer::new("updates"));
    let source = computer.root.join("source");
    publish(&source, 1, "1.0", &[("tiny-catalog", &tiny())]);
    computer.says(&["source", "add", &source.display().to_string(), "--yes"]);
    computer.says(&["plugins", "install", "tiny-catalog", "--yes"]);
    computer.start(&mint);
    until("the plugin", || (mint.ready() == ["tiny-catalog"]).then_some(()));
    let version = || mint.seen().beats.last().unwrap()["plugins"][0]["version"].as_str().unwrap_or_default().to_owned();

    publish(&source, 2, "1.1", &[("tiny-catalog", b"this is no program")]);
    assert!(computer.refuses(&["plugins", "update"]).contains("doesn't work here, so nothing was changed"));
    assert!(computer.says(&["plugins"]).contains("1.0 · helps your server"));
    publish(&source, 3, "1.2", &[("tiny-catalog", &tiny())]);
    assert!(computer.says(&["plugins", "update"]).contains("updated to 1.2"));
    until("the new version", || (version() == "1.2" && mint.ready() == ["tiny-catalog"]).then_some(()));

    // An old list shown again, and one by somebody else, are refused.
    publish(&source, 2, "1.3", &[("tiny-catalog", &tiny())]);
    assert!(computer.says(&["plugins", "update"]).contains("older than one that was there before"));
    std::fs::write(source.join("mint-source.json"), std::fs::read_to_string(source.join("mint-source.json")).unwrap().replace("\"serial\":2", "\"serial\":9")).unwrap();
    assert!(computer.says(&["plugins", "update"]).contains("signature"));

    assert!(computer.says(&["plugins", "remove", "tiny-catalog"]).contains("Removed"));
    until("the plugin being gone", || (mint.seen().beats.last().unwrap()["plugins"] == json!([])).then_some(()));
    assert!(!computer.listens("tiny-catalog") && !computer.root.join("data/plugins/tiny-catalog").exists());
    assert!(computer.refuses(&["plugins", "remove", "tiny-catalog"]).contains("no plugin"));
    assert!(computer.says(&["source", "remove", "small things"]).contains("Removed Small things"));
}
