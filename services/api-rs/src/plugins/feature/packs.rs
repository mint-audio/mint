//! Fetching the large files of a feature (`packs` in its `plugin.json`). An administrator starts it and can stop it; what
//! is there already is carried on with. `mint_sources::packs` checks and unpacks them.
use super::*;
use mint_sources::packs::{self, downloads, Pack};
use std::{path::{Path as Folder, PathBuf}, sync::atomic::AtomicU64};
use tokio::{io::AsyncWriteExt, task::AbortHandle};

const ARCH: &str = std::env::consts::ARCH;
const TRIES: usize = 6;

/// Where the tests keep the files of `https://models.example`.
#[cfg(test)]
pub(super) static INSTEAD: std::sync::OnceLock<String> = std::sync::OnceLock::new();

enum Job { Fetching { got: Arc<AtomicU64>, stop: AbortHandle }, Failed(String) }

static JOBS: LazyLock<Mutex<HashMap<(Uuid, String), Job>>> = LazyLock::new(Mutex::default);

fn chosen<'a>(feature: &'a Feature, values: &serde_json::Map<String, Value>) -> Vec<&'a Pack> {
    feature.packs.iter().filter(|pack| values.get(&pack.setting).and_then(Value::as_str) == Some(&pack.value)).collect()
}

/// Why it can't be used here, or what it will run on.
async fn judged(pack: &Pack) -> Result<Option<String>, String> {
    if pack.files(ARCH).is_empty() { return Err("This doesn’t run on this computer’s processor.".into()); }
    let Some(card) = pack.card else { return Ok(None) };
    tokio::task::spawn_blocking(move || card.look()).await.map_err(|error| error.to_string())?.map(Some)
}

fn size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 { format!("{gb:.1} GB") } else { format!("{:.0} MB", (bytes as f64 / 1e6).max(1.0)) }
}

/// Every pack as the settings of the plugin show it.
pub(super) async fn view(kit: &Kit, values: &serde_json::Map<String, Value>) -> Vec<Value> {
    let chosen: Vec<&str> = chosen(&kit.feature, values).iter().map(|pack| pack.id.as_str()).collect();
    let mut all = Vec::new();
    for pack in &kit.feature.packs {
        let root = kit.program.places().packs.clone();
        let judged = judged(pack).await.and_then(|note| if root.is_some() { Ok(note) } else { Err("Update Mint in the launcher to use this.".into()) });
        let there = root.as_deref().is_some_and(|root| pack.installed(root, ARCH));
        let job = match locked(&JOBS).get(&(kit.plugin.id, pack.id.clone())) {
            Some(Job::Fetching { got, .. }) => Some(("fetching", Some(got.load(Ordering::Relaxed)), None)),
            Some(Job::Failed(why)) if !there => Some(("failed", None, Some(why.clone()))),
            _ => None,
        };
        let (state, got, note) = match (there, job, judged) {
            (_, Some(job), _) => job,
            (true, _, judged) => ("ready", None, judged.unwrap_or_else(Some)),
            (_, _, Err(why)) => ("unfit", None, Some(why)),
            (_, _, Ok(note)) => ("missing", None, note),
        };
        all.push(json!({"id": pack.id, "name": pack.name, "about": pack.about, "setting": pack.setting, "value": pack.value, "chosen": chosen.contains(&pack.id.as_str()),
            "bytes": pack.bytes(ARCH), "size": size(pack.bytes(ARCH)), "state": state, "got": got, "note": note}));
    }
    all
}

pub(super) async fn fetch(AxumState(state): AxumState<State>, Path((id, pack)): Path<(String, String)>, headers: HeaderMap) -> Response {
    let work = async {
        admin_only(&state, &headers, true).await?;
        let kit = settings::kit_for_admins(&state, &id).await?;
        let values = settings::server_values(&state.db, &kit).await.map_err(oops)?;
        let no = |why: &str| reply(StatusCode::CONFLICT, json!({"error": why}));
        let pack = chosen(&kit.feature, &values).into_iter().find(|known| known.id == pack).ok_or_else(|| no("Choose it in the settings first."))?;
        judged(pack).await.map_err(|why| no(&why))?;
        begin(&state, &kit, pack).await.map_err(|why| no(&why))?;
        Ok(reply(StatusCode::OK, settings::server_view(&state, &kit).await?))
    };
    work.await.unwrap_or_else(|response: Response| response)
}

/// What has arrived stays for the next time.
pub(super) async fn stop(AxumState(state): AxumState<State>, Path((id, pack)): Path<(String, String)>, headers: HeaderMap) -> Response {
    let work = async {
        admin_only(&state, &headers, true).await?;
        let kit = settings::kit_for_admins(&state, &id).await?;
        if let Some(Job::Fetching { stop, .. }) = locked(&JOBS).remove(&(kit.plugin.id, pack)) { stop.abort(); }
        Ok(reply(StatusCode::OK, settings::server_view(&state, &kit).await?))
    };
    work.await.unwrap_or_else(|response: Response| response)
}

async fn begin(state: &State, kit: &Kit, pack: &Pack) -> Result<(), String> {
    let root = kit.program.places().packs.clone().ok_or("Update Mint in the launcher to use this.")?;
    if pack.installed(&root, ARCH) { return Ok(()); }
    std::fs::create_dir_all(downloads(&root)).map_err(|error| error.to_string())?;
    let there: u64 = std::fs::read_dir(downloads(&root)).into_iter().flatten().flatten().filter_map(|file| Some(file.metadata().ok()?.len())).sum();
    // Twice, as the files are unpacked beside what was fetched.
    let needed = pack.bytes(ARCH).saturating_sub(there) + pack.bytes(ARCH);
    if mint_pipeline_index::storage::space(&root).await.is_some_and(|space| space.free < needed.saturating_add(space.reserve())) {
        return Err(format!("There is too little room on this server. This needs {} for a moment.", size(needed)));
    }
    let key = (kit.plugin.id, pack.id.clone());
    let mut jobs = locked(&JOBS);
    if matches!(jobs.get(&key), Some(Job::Fetching { .. })) { return Ok(()); }
    let got = Arc::new(AtomicU64::new(0));
    let (state, kit, pack, counted, done) = (state.clone(), kit.clone(), pack.clone(), got.clone(), key.clone());
    let task = tokio::spawn(async move {
        let result = all_of(&root, &pack, &counted).await;
        match result {
            Ok(()) => {
                locked(&JOBS).remove(&done);
                forget(&state, &kit, &root).await;
                // Only now can it do what it promises, so what waits for that goes on.
                kit.live.back.notify_waiters();
            }
            Err(why) => {
                eprintln!("plugins: could not fetch {} for {}: {why}", pack.name, kit.program.id);
                locked(&JOBS).insert(done, Job::Failed(why));
            }
        }
    });
    jobs.insert(key, Job::Fetching { got, stop: task.abort_handle() });
    Ok(())
}

async fn all_of(root: &Folder, pack: &Pack, got: &AtomicU64) -> Result<(), String> {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| reqwest::Client::builder().user_agent("Mint").connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60)).https_only(!cfg!(test)).build().unwrap_or_default());
    let mut before = 0;
    for file in pack.files(ARCH) {
        let done = downloads(root).join(&file.sha256);
        got.store(before, Ordering::Relaxed);
        if !done.is_file() { one(&CLIENT, &file.url, &file.sha256, file.bytes, &done, &|now| got.store(before + now, Ordering::Relaxed)).await?; }
        before += file.bytes;
    }
    got.store(before, Ordering::Relaxed);
    let (root, pack) = (root.to_owned(), pack.clone());
    tokio::task::spawn_blocking(move || pack.put(&root, ARCH)).await.map_err(|error| error.to_string())?.map_err(|error| format!("{error:#}"))
}

async fn one(client: &reqwest::Client, url: &str, sha256: &str, bytes: u64, done: &Folder, tell: &(dyn Fn(u64) + Sync)) -> Result<(), String> {
    let part = done.with_extension("part");
    let mut why = String::new();
    for round in 0..TRIES {
        if round > 0 { tokio::time::sleep(Duration::from_secs(if cfg!(test) { 0 } else { 5 << round })).await; }
        match more(client, url, bytes, &part, tell).await {
            Ok(()) => {}
            Err(error) => { why = error; continue; }
        }
        let (look, sha) = (part.clone(), sha256.to_owned());
        if tokio::task::spawn_blocking(move || packs::is_right(&look, &sha)).await.unwrap_or(false) {
            return tokio::fs::rename(&part, done).await.map_err(|error| error.to_string());
        }
        let _ = tokio::fs::remove_file(&part).await;
        why = "what arrived is not the right file".into();
    }
    let host = Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default();
    Err(format!("Downloading from {host} didn’t work: {why}."))
}

/// Carries on where the file stops.
async fn more(client: &reqwest::Client, url: &str, bytes: u64, part: &PathBuf, tell: &(dyn Fn(u64) + Sync)) -> Result<(), String> {
    let words = |error: reqwest::Error| if error.is_timeout() { "it took too long".to_owned() } else { "the connection broke".to_owned() };
    let mut have = tokio::fs::metadata(part).await.map_or(0, |meta| meta.len());
    if have == bytes { return Ok(()); }
    if have > bytes { have = 0; }
    #[cfg(test)]
    let url = &url.replace("https://models.example", INSTEAD.get().ok_or("no tests here")?);
    let mut request = client.get(url);
    if have > 0 { request = request.header(reqwest::header::RANGE, format!("bytes={have}-")); }
    let mut answer = request.send().await.map_err(words)?;
    if !answer.status().is_success() { return Err(format!("it answered {}", answer.status().as_u16())); }
    let carries_on = answer.status().as_u16() == 206 && have > 0;
    if !carries_on { have = 0; }
    let text = |error: std::io::Error| error.to_string();
    let mut file = tokio::fs::File::options().create(true).write(true).append(carries_on).truncate(!carries_on).open(part).await.map_err(text)?;
    while let Some(piece) = answer.chunk().await.map_err(words)? {
        have += piece.len() as u64;
        if have > bytes { break; }
        file.write_all(&piece).await.map_err(text)?;
        tell(have);
    }
    file.flush().await.map_err(text)?;
    if have == bytes { Ok(()) } else { let _ = tokio::fs::remove_file(part).await.ok().filter(|_| have > bytes); Err("the connection broke".into()) }
}

async fn forget(state: &State, kit: &Kit, root: &Folder) {
    let Ok(values) = settings::server_values(&state.db, kit).await else { return };
    let (root, feature) = (root.to_owned(), kit.feature.clone());
    let _ = tokio::task::spawn_blocking(move || packs::forget(&root, &chosen(&feature, &values))).await;
}

/// When Mint starts: what isn't chosen any more goes, and a pack whose files a newer plugin changed is fetched anew.
pub(super) async fn tidy(state: &State, program: &mint_plugin::Plugin) {
    let Some(root) = program.places().packs.clone().filter(|root| root.is_dir()) else { return };
    let Ok(Some(kit)) = find(state, &program.id).await else { return };
    if !kit.feature.works() { return; }
    forget(state, &kit, &root).await;
    let Ok(values) = settings::server_values(&state.db, &kit).await else { return };
    for pack in chosen(&kit.feature, &values) {
        if root.join(&pack.id).join("ready").is_file() && !pack.installed(&root, ARCH) && judged(pack).await.is_ok() { let _ = begin(state, &kit, pack).await; }
    }
}
