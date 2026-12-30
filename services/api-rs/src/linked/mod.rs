//! Plugins with `link`: they hear what happens in Mint, and do things in it for members. That way one plugin can connect
//! Mint with other apps. What there is to hear and to do stands in `mint_sources::link`, for people in
//! `docs/link-plugins.md`; how both sides talk is `services/link-rs`. Here is what Mint adds: when something happened
//! (`told`), who somebody is (`people`), and what is done for them (`player`, `playlists`), through the same addresses and
//! with the same checks as when they do it themselves.
mod people;
mod player;
mod playlists;
mod told;
#[cfg(test)]
mod tests;

use super::{happened::Happened, *};
use apothecary_link::{Answer, App, Call, Host, Link, Options, Program, Programs, Refusal};
use mint_mcp::{Api, ApiError};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    os::unix::fs::DirBuilderExt,
    path::Path as FsPath,
    sync::{LazyLock, Mutex, OnceLock},
};
use tokio::sync::mpsc;

pub(crate) use told::{cause, watch};

/// How much one answer holds, in bytes of JSON. Nothing at all of a longer one than 128 KiB would arrive.
const ROOM: usize = 120_000;
const PROTOCOL: (&str, &str) = (mint_plugin::PROTOCOL_HEADER, "2");

/// Where Mint says what happened. Cheap to clone; clones share everything. Without the launcher's file nobody listens.
#[derive(Clone, Default)]
pub struct Links(Arc<Inner>);

#[derive(Default)]
struct Inner {
    file: PathBuf,
    /// Where people open this Mint.
    address: OnceLock<String>,
    link: OnceLock<Link>,
    told: OnceLock<mpsc::UnboundedSender<told::Told>>,
    /// Why no plugin hears or does anything.
    trouble: OnceLock<String>,
    paused: Mutex<HashMap<Uuid, player::Paused>>,
}

impl Links {
    /// `file` is where the launcher writes down which plugins run.
    pub(super) fn at(file: PathBuf) -> Self { Self(Arc::new(Inner { file, ..Inner::default() })) }

    /// The address of a page.
    fn page(&self, path: &str) -> String { format!("{}{path}", self.0.address.get().map(String::as_str).unwrap_or_default()) }

    /// What the card of a plugin says that it hears and does.
    pub(super) fn says(&self, plugin: &str) -> Vec<String> {
        let program = Program::read(&self.0.file).into_iter().find(|program| program.id == plugin);
        program.map(|program| mint_sources::link::sentences(&program.asks)).unwrap_or_default()
    }

    /// What the card of a plugin says is wrong with this part of it.
    pub(super) fn trouble(&self, plugin: &str) -> Option<String> {
        if let Some(trouble) = self.0.trouble.get() { return Some(trouble.clone()); }
        let trouble = self.0.link.get()?.status().into_iter().find(|status| status.id == plugin)?.trouble?;
        Some(format!("{}.", trouble.trim_end_matches('.')))
    }
}

/// `GET /.well-known/apothecary.json`: that this is Mint, for apps that are looking for each other. Anybody can read it.
pub(super) async fn well_known() -> Json<Value> { Json(apothecary_link::well_known(mint_sources::link::APP, mint_sources::link::NAME)) }

/// The version people know, which all parts of Mint have together.
fn version() -> &'static str {
    static VERSION: LazyLock<String> = LazyLock::new(|| {
        let package: Value = serde_json::from_str(include_str!("../../../../package.json")).unwrap_or_default();
        package["version"].as_str().unwrap_or(env!("CARGO_PKG_VERSION")).to_owned()
    });
    &VERSION
}

/// Begins to talk to the plugins, once. `router` is all of Mint, for what they do in it.
pub(super) fn start(state: &State, router: &Router) {
    let links = &state.links.0;
    if links.file.as_os_str().is_empty() || !plugins::on() || links.address.set(state.browser_origins.last().cloned().unwrap_or_default()).is_err() { return; }
    // It stays when Mint starts again, with what a plugin hasn't heard yet.
    let folder = links.file.with_file_name("link");
    let app = App { id: mint_sources::link::APP.into(), name: mint_sources::link::NAME.into(), version: version().into(), address: state.links.page("") };
    let options = Options { app, offers: mint_sources::link::offers(), folder: folder.clone(), header: PROTOCOL };
    let here = Here { state: state.clone(), router: router.clone(), known: Arc::default() };
    match writable(&folder).and_then(|()| Link::start(options, here)) {
        Ok(link) => {
            let (sender, told) = mpsc::unbounded_channel();
            tokio::spawn(told::run(state.clone(), link.clone(), told));
            let _ = (links.link.set(link), links.told.set(sender));
        }
        Err(why) => {
            let why = format!("Mint can’t write down what it hears and does, so it does neither ({why}). Look at who owns the folder run/link of this installation.");
            eprintln!("Plugins with \"link\": {why}");
            let _ = links.trouble.set(why);
        }
    }
}

/// Sees to the folder before anything talks to a plugin: what can't be written down is lost without a word.
fn writable(folder: &FsPath) -> std::io::Result<()> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    let probe = folder.join(".probe");
    std::fs::write(&probe, "")?;
    std::fs::remove_file(probe)
}

struct Here {
    state: State,
    router: Router,
    /// What took part the last time.
    known: Arc<Mutex<Vec<Program>>>,
}

impl Host for Here {
    fn programs(&self) -> Programs {
        let (state, known) = (self.state.clone(), self.known.clone());
        Box::pin(async move { programs(&state, &known).await })
    }

    fn act(&self, call: Call) -> Answer {
        let (state, router) = (self.state.clone(), self.router.clone());
        Box::pin(async move { told::CAUSE.scope(call.id.clone(), act(state, router, &call)).await })
    }
}

/// Those that the launcher runs, without the ones that an administrator switched off.
async fn programs(state: &State, known: &Mutex<Vec<Program>>) -> Vec<Program> {
    let mut programs = Program::read(&state.links.0.file);
    if !programs.is_empty() {
        let keys: Vec<String> = programs.iter().map(|program| format!("program:{}", program.id)).collect();
        let off = sqlx::query_scalar::<_, String>("SELECT key FROM plugins WHERE key=ANY($1) AND NOT enabled").bind(keys).fetch_all(&state.db);
        let Ok(Ok(off)) = timeout(IO_TIMEOUT, off).await else {
            // Whoever took part goes on, as long as it still runs. Nobody comes back by this.
            let before = known.lock().unwrap_or_else(|e| e.into_inner());
            programs.iter_mut().for_each(second);
            return programs.into_iter().filter(|program| before.contains(program)).collect();
        };
        programs.retain(|program| !off.contains(&format!("program:{}", program.id)));
        programs.iter_mut().for_each(second);
    }
    known.lock().unwrap_or_else(|e| e.into_inner()).clone_from(&programs);
    programs
}

/// Everything that Mint asks a program is below /v2/, also this.
fn second(program: &mut Program) {
    if let Some(bare) = program.url.strip_suffix("/v1/") { program.url = format!("{bare}/v2/"); }
}

// ---- What is done for somebody ---------------------------------------------------------------------------------

/// A member for whom a plugin does something, with the API as they may use it. Their session ends with the act.
struct Hand { state: State, user: Uuid, name: String, api: Api }

async fn act(state: State, router: Router, call: &Call) -> Result<Value, Refusal> {
    let person = call.person.as_ref().ok_or_else(Refusal::nobody)?;
    let people::Member { id: user, name } = people::member(&state, person).await.map_err(lost)?.ok_or_else(Refusal::nobody)?;
    let (db, origin) = (state.db.clone(), state.links.page(""));
    mint_mcp::as_member(router, &db, &origin, user, |api| async move {
        let hand = Hand { state, user, name, api };
        match call.act.as_str() {
            "player.now" => hand.now().await,
            "player.pause" => hand.pause().await,
            "player.resume" => hand.resume(call.on("always")).await,
            "song.play" => hand.song(call.text("song").unwrap_or_default(), call.on("queue")).await,
            "playlist.list" => hand.playlists().await,
            "playlist.play" => hand.playlist(given(call)?, call.on("shuffle")).await,
            "playlist.create" => hand.create(call).await,
            "playlist.add" => hand.add(given(call)?, call.text("songs").unwrap_or_default()).await,
            _ => Err(Refusal::missing("Mint can’t do this")),
        }
    })
    .await
    .map_err(refusal)?
}

/// Which playlist is meant. What is no id can't belong to any.
fn given(call: &Call) -> Result<Uuid, Refusal> {
    call.text("playlist").and_then(|id| id.trim().parse().ok()).ok_or_else(|| Refusal::missing("There is no such playlist"))
}

/// What Mint says to its own apps, for a plugin.
fn refusal(error: ApiError) -> Refusal {
    let text = error.message.trim_end_matches('.').to_owned();
    match error.status {
        400 | 413 | 422 => Refusal::wrong(text),
        // Their account was closed in this moment.
        401 => Refusal::nobody(),
        402 | 403 => Refusal::refused(text),
        404 | 410 => Refusal::missing(text),
        408 | 409 | 429 | 502..=504 => Refusal::later(text),
        _ => Refusal::broken(text),
    }
}

fn lost(_: sqlx::Error) -> Refusal { Refusal::later("Mint’s database didn’t answer") }
