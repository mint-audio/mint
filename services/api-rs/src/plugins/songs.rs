//! A plugin's song becomes an ordinary one the first time somebody plays or keeps it: Mint saves its audio next to the
//! other downloads, so that skipping, mixing, singing and lyrics work as with any song.
use super::{super::song_requests::{Accepted, AdmissionError}, *};
use crate::spotify_import_upload as audio;
use futures_util::future::BoxFuture;
use mint_pipeline_index::acquisition::{self, offers::{Outcome, Plan, Wanted}, suppliers::{Offer, Offers, Supplied, Suppliers}};
use mint_plugin::{catalog::{Quality, MAX_AUDIO as LARGEST}, download::{Progress, ProgressFn}};
use sqlx::{Postgres, Transaction};
use std::{collections::{HashSet, VecDeque}, path::PathBuf, sync::atomic::{AtomicBool, Ordering}};
use tokio::sync::Notify;

const AT_ONCE: usize = 3;
const TRIES: u32 = 3;
const LONGEST: Duration = Duration::from_secs(20 * 60);

fn key(id: &str) -> String { format!("plugin:{id}") }

/// Which of these songs Mint has or is fetching, the way catalog pages say it. One that failed a while ago may be tried again.
pub(super) async fn here(db: &PgPool, plugin: &Plugin, songs: &[Item]) -> Result<HashMap<String, Value>, sqlx::Error> {
    let keys: Vec<String> = songs.iter().filter(|item| item.kind == "song").map(|song| key(&plugin.id("song", &song.id))).collect();
    if keys.is_empty() { return Ok(HashMap::new()); }
    let rows: Vec<(String, Uuid, String, f32)> = sqlx::query_as(
        "SELECT catalog_song_key,id,stage::text,progress FROM tracks WHERE catalog_song_key=ANY($1) AND (stage<>'failed' OR updated_at>now()-interval '1 hour')",
    ).bind(keys).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(key, id, stage, progress)| (key["plugin:".len()..].to_owned(), json!({"trackId": id, "stage": stage, "progress": progress.clamp(0.0, 1.0)}))).collect())
}

/// A plugin's song by the id that the apps know; `None` for every other song.
pub(crate) async fn find(state: &State, id: &str) -> Result<Option<Picked>, sqlx::Error> {
    Ok(stored(state, id).await?.filter(|(_, item)| item.kind == "song").map(|(plugin, item)| Picked::new(&plugin, item)))
}

/// `poster` is the cover of the song that a link says it is, for a song without one of its own.
pub(crate) struct Picked { id: String, plugin: String, origin: Value, item: Item, poster: Option<String> }

impl Picked {
    fn new(plugin: &Plugin, item: Item) -> Self {
        Self { id: plugin.id("song", &item.id), plugin: plugin.manifest.name.clone(), origin: plugin.origin(&item), item, poster: None }
    }

    pub(crate) fn id(&self) -> &str { &self.id }

    /// A picture on the web, or one of a plugin's that Mint serves (`Plugin::picture`).
    pub(crate) fn linked(self, poster: Option<&str>) -> Self {
        Self { poster: poster.filter(|url| url.len() <= 2048 && (url.starts_with("https://") || url.starts_with("/api/plugins/"))).map(str::to_owned), ..self }
    }
}

/// The songs of a plugin's album, in order.
pub(crate) async fn of_album(state: &State, user: Uuid, album: &str) -> Result<Vec<Picked>, StatusCode> {
    let (plugin, page) = match opened(state, user, album).await {
        Ok(Some(found)) => found,
        Ok(None) | Err(Trouble::Missing) => return Err(StatusCode::NOT_FOUND),
        Err(Trouble::Broken(_)) => return Err(StatusCode::SERVICE_UNAVAILABLE),
    };
    Ok(page.songs.into_iter().map(|item| Picked::new(&plugin, item)).collect())
}

pub(crate) async fn admit(tx: &mut Transaction<'_, Postgres>, user: Uuid, picked: &Picked) -> Result<Accepted, AdmissionError> {
    let Picked { id, plugin, origin, item, poster } = picked;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,974123))").bind(key(id)).execute(&mut **tx).await?;
    let found: Option<(Uuid, String)> = sqlx::query_as("SELECT id,stage::text FROM tracks WHERE catalog_song_key=$1 FOR UPDATE").bind(key(id)).fetch_optional(&mut **tx).await?;
    let (track, stage) = match found {
        Some((track, stage)) if stage == "failed" => {
            sqlx::query("UPDATE tracks SET stage='queued',progress=0,error=NULL,origin=$2,updated_at=now() WHERE id=$1").bind(track).bind(origin).execute(&mut **tx).await?;
            (track, "queued".to_owned())
        }
        Some((track, stage)) => {
            // Not over that of a file that another source sent.
            sqlx::query("UPDATE tracks SET origin=$2 WHERE id=$1 AND (origin IS NULL OR origin->>'license' IS NULL AND $2->>'license' IS NOT NULL AND origin->>'source' IS NULL)").bind(track).bind(origin).execute(&mut **tx).await?;
            (track, stage)
        }
        None => (sqlx::query_scalar(
            // A song without a cover of its own gets that of the song it is linked to; undoing the link takes it away.
            "INSERT INTO tracks(title,artist,album,duration_sec,catalog_song_key,artwork_url,explicit,stage,detail,origin) VALUES($1,$2,$3,$4,$5,$6,$7,'queued',$8,$9) RETURNING id",
        ).bind(&item.name).bind(item.artist.as_deref().unwrap_or("Unknown artist")).bind(&item.album).bind(item.duration).bind(key(id)).bind(links::art(item.poster.as_deref(), poster.as_deref()))
            .bind(item.explicit).bind(format!("From {plugin}")).bind(origin).fetch_one(&mut **tx).await?, "queued".to_owned()),
    };
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'request') ON CONFLICT DO NOTHING").bind(user).bind(track).execute(&mut **tx).await?;
    let heard: bool = sqlx::query_scalar(&format!("SELECT {} FROM tracks t WHERE t.id=$1", local_track::clean_access("=$2"))).bind(track).bind(user).fetch_one(&mut **tx).await?;
    if !heard { return Err(AdmissionError::Explicit); }
    let needs_queue = !matches!(stage.as_str(), "ready" | "analyzing");
    if !needs_queue { sources::asked_again(tx, track, user).await?; }
    Ok(Accepted { track_id: track, stage, needs_queue })
}

// ---- Songs for imported lists ----------------------------------------------------------------------------------

/// All plugins that have songs of their own, for the part of Mint that brings lists over.
pub(crate) struct Supply { state: State, admitted: AtomicBool }

impl Supply { pub(crate) fn new(state: State) -> Self { Self { state, admitted: AtomicBool::new(false) } } }

impl Suppliers for Supply {
    fn any(&self) -> BoxFuture<'_, bool> { Box::pin(can_supply(&self.state)) }

    fn search<'a>(&'a self, words: &'a str) -> BoxFuture<'a, Offers> {
        Box::pin(async move {
            let mut offers = Offers::default();
            for (plugin, songs) in search::songs(&self.state, words).await {
                let Some(songs) = songs else { offers.failed += 1; continue };
                offers.answered += 1;
                if remember(&self.state.db, &plugin, &songs).await.is_err() { continue; }
                // Without an artist or a length nobody can tell whether it is the right song.
                offers.songs.extend(songs.into_iter().filter_map(|song| Some(Offer {
                    id: plugin.id("song", &song.id), thumbnail_url: plugin.cover(&song), title: song.name, artist: song.artist?, album: song.album, seconds: song.duration?, explicit: song.explicit == Some(true),
                })));
            }
            offers
        })
    }

    fn admit<'a>(&'a self, tx: &'a mut Transaction<'_, Postgres>, member_id: &'a str, offer: &'a str) -> BoxFuture<'a, anyhow::Result<Option<String>>> {
        Box::pin(async move {
            let Some(picked) = find(&self.state, offer).await? else { return Ok(None) };
            // What a refusal has written must not stay.
            let mut inner = sqlx::Connection::begin(&mut **tx).await?;
            match admit(&mut inner, Uuid::parse_str(member_id)?, &picked).await {
                Ok(accepted) => {
                    inner.commit().await?;
                    self.admitted.store(true, Ordering::Relaxed);
                    Ok(Some(accepted.track_id.to_string()))
                }
                Err(AdmissionError::Explicit) => { inner.rollback().await?; Ok(None) }
                Err(_) => anyhow::bail!("the song could not be added"),
            }
        })
    }

    fn fetch(&self) {
        if !self.admitted.swap(false, Ordering::Relaxed) { return; }
        let db = self.state.db.clone();
        tokio::spawn(async move { unfinished(&db).await });
    }

    fn compare<'a>(&'a self, wanted: &'a Wanted) -> BoxFuture<'a, Option<Plan>> { Box::pin(sources::plan(&self.state, wanted)) }

    fn download<'a>(&'a self, wanted: &'a Wanted, plan: &'a Plan, at: usize, told: ProgressFn) -> BoxFuture<'a, Result<Supplied, String>> {
        Box::pin(async move { sources::download(&self.state, wanted, plan.offers.get(at).ok_or("There is no such offer.")?, told).await })
    }

    fn settled<'a>(&'a self, outcome: Outcome<'a>) -> BoxFuture<'a, ()> { Box::pin(sources::settled(&self.state, outcome)) }
}

// ---- Fetching the audio ----------------------------------------------------------------------------------------

#[derive(Default)]
struct Queue { waiting: Mutex<(VecDeque<Uuid>, HashSet<Uuid>)>, more: Notify }

fn queue() -> &'static Queue {
    static QUEUE: OnceLock<Queue> = OnceLock::new();
    QUEUE.get_or_init(Queue::default)
}

/// Puts a song in line: first when somebody waits for it, last when it is only fetched ahead.
pub(crate) fn fetch(track: Uuid, soon: bool) {
    let mut held = queue().waiting.lock().unwrap_or_else(|e| e.into_inner());
    let (waiting, running) = &mut *held;
    if running.contains(&track) { return; }
    let known = waiting.iter().position(|other| *other == track);
    if known.is_some() && !soon { return; }
    if let Some(at) = known { waiting.remove(at); }
    if soon { waiting.push_front(track) } else { waiting.push_back(track) }
    queue().more.notify_one();
}

/// Moves a song that is still waiting to the front.
pub(crate) fn hurry(track: Uuid) {
    let waits = queue().waiting.lock().unwrap_or_else(|e| e.into_inner()).0.contains(&track);
    if waits { fetch(track, true); }
}

async fn next() -> Uuid {
    loop {
        {
            let mut held = queue().waiting.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(track) = held.0.pop_front() {
                held.1.insert(track);
                if !held.0.is_empty() { queue().more.notify_one(); }
                return track;
            }
        }
        queue().more.notified().await;
    }
}

pub(super) fn spawn(state: State) {
    for _ in 0..AT_ONCE {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                let track = next().await;
                run(&state, track).await;
                queue().waiting.lock().unwrap_or_else(|e| e.into_inner()).1.remove(&track);
            }
        });
    }
    tokio::spawn(async move {
        // What was on its way when Mint stopped.
        unfinished(&state.db).await;
    });
}

async fn unfinished(db: &PgPool) {
    let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM tracks WHERE catalog_song_key LIKE 'plugin:%' AND stage IN ('queued','importing') ORDER BY created_at").fetch_all(db).await.unwrap_or_default();
    left.into_iter().for_each(|track| fetch(track, false));
}

#[cfg(test)]
pub(crate) async fn run_now(state: &State, track: Uuid) { run(state, track).await }

async fn run(state: &State, track: Uuid) {
    let mut trouble = Trouble::new("");
    let mut name = String::from("a plugin");
    for attempt in 1..=TRIES {
        let song: Result<Option<(String, String)>, _> = sqlx::query_as("UPDATE tracks SET stage='importing',progress=0,updated_at=now() WHERE id=$1 AND stage IN ('queued','importing') RETURNING substring(catalog_song_key from 8),title").bind(track).fetch_optional(&state.db).await;
        let Ok(song) = song else { tokio::time::sleep(Duration::from_secs(5)).await; continue };
        if song.is_none() { return }
        let Some((plugin, item, wanted)) = supply::wanted(state, track).await else { trouble = Trouble::new("Its plugin is off or gone."); break };
        name = plugin.manifest.name.clone();
        match from_any(state, track, &plugin, &item, &wanted).await {
            Ok(()) => return,
            Err(reason) => trouble = reason,
        }
        if trouble == Trouble::Missing { break; }
        if attempt < TRIES { tokio::time::sleep(Duration::from_secs(2 * u64::from(attempt))).await; }
    }
    let _ = sqlx::query("UPDATE tracks SET stage='failed',error=$2,updated_at=now() WHERE id=$1 AND stage IN ('queued','importing')").bind(track).bind(trouble.text()).execute(&state.db).await;
    telemetry::record_critical(&format!("A song from the plugin “{name}” could not be fetched: {}", trouble.text()), "Plugins");
}

/// The song from whoever has it, the best choice first. What its own plugin says about a failure counts most.
async fn from_any(state: &State, track: Uuid, plugin: &Plugin, item: &Item, wanted: &Wanted) -> Result<(), Trouble> {
    let plan = sources::plan(state, wanted).await;
    let id = track.to_string();
    let mut trouble = None;
    let order = plan.as_ref().map_or_else(|| vec![None], |plan| plan.order.iter().copied().map(Some).collect());
    if order.is_empty() { return Err(Trouble::new("No source that is switched on has this song.")); }
    for at in order {
        let offer = plan.as_ref().zip(at).filter(|(plan, at)| plan.own != Some(*at)).and_then(|(plan, at)| plan.offers.get(at));
        let work = async {
            match offer {
                None => save(state, track, plugin, item).await,
                Some(offer) => save_other(state, track, wanted, offer).await,
            }
        };
        let saved = timeout(LONGEST, work).await.unwrap_or_else(|_| Err(Trouble::new("The song took too long.")));
        let (source, worker) = offer.map_or((plugin.key(), None), |offer| (offer.source.as_str(), offer.volunteer.as_deref()));
        let outcome = Outcome { track: &id, plan: plan.as_ref(), at, source, worker, start_ms: 0, fetch_ms: 0, saved: None, picked: false };
        if offer.is_none() { note(&state.db, plugin.id, saved.as_ref().err()).await; }
        match saved {
            Ok(Saved { quality, seconds, start_ms, fetch_ms }) => {
                sources::settled(state, Outcome { start_ms, fetch_ms, saved: Some((&quality, seconds)), ..outcome }).await;
                return Ok(());
            }
            Err(reason) => {
                sources::settled(state, outcome).await;
                if offer.is_none() || trouble.is_none() { trouble = Some(reason); }
            }
        }
    }
    Err(trouble.unwrap_or(Trouble::Missing))
}

/// A song that is in its place now.
struct Saved { quality: Quality, seconds: i32, start_ms: u64, fetch_ms: u64 }

/// Shows how far a download is, every now and then.
fn progress(db: &PgPool, track: Uuid) -> ProgressFn {
    let (db, told) = (db.clone(), Mutex::new(tokio::time::Instant::now()));
    Arc::new(move |now: Progress| {
        let Some(total) = now.total.filter(|total| *total > 0) else { return };
        let mut told = told.lock().unwrap_or_else(|e| e.into_inner());
        if told.elapsed() < Duration::from_millis(700) { return; }
        *told = tokio::time::Instant::now();
        let (db, share) = (db.clone(), (now.downloaded as f32 / total as f32).min(0.95));
        tokio::spawn(async move { sqlx::query("UPDATE tracks SET progress=$2,updated_at=now() WHERE id=$1 AND stage='importing' AND progress<$2").bind(track).bind(share).execute(&db).await });
    })
}

/// Puts a finished file under the song. False when the song is gone or somebody else was quicker.
async fn ready(db: &PgPool, track: Uuid, path: &str, bytes: i64, codec: &str, seconds: i32) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("UPDATE tracks SET stage='ready',progress=1,error=NULL,file_path=$2,bytes=$3,codec=$4,duration_sec=$5,ready_at=now(),updated_at=now() WHERE id=$1 AND stage='importing'")
        .bind(track).bind(path).bind(bytes).bind(codec).bind(seconds).execute(db).await?;
    Ok(done.rows_affected() == 1)
}

/// The same song from another source than its plugin.
async fn save_other(state: &State, track: Uuid, wanted: &Wanted, offer: &acquisition::choose::Offer) -> Result<Saved, Trouble> {
    let folder = state.acquired_dir.clone().ok_or_else(|| Trouble::new("This Mint has no folder for downloads."))?;
    if storage_space(state).await.is_some_and(|space| space.full()) { return Err(Trouble::new("The disk is full.")); }
    let Supplied { file, bytes, start_ms, fetch_ms } = sources::download(state, wanted, offer, progress(&state.db, track)).await.map_err(Trouble::new)?;
    let length = wanted.song.duration_ms.unwrap_or_default() / 1000;
    let kept = acquisition::keep(&folder, file, bytes, &wanted.track, &Uuid::new_v4().to_string(), &wanted.song.title, length).await.map_err(Trouble::new)?;
    let mut unfinished = Unfinished(Some(kept.path.clone().into()));
    match ready(&state.db, track, &kept.path, kept.bytes, &kept.codec, kept.seconds).await {
        Ok(true) => unfinished.0 = None,
        Ok(false) => {}
        // It may have been written all the same; the file is then in use.
        Err(_) => { unfinished.0 = None; return Err(Trouble::new("Mint’s database didn’t answer.")) }
    }
    Ok(Saved { quality: kept.quality, seconds: kept.seconds, start_ms, fetch_ms })
}

/// Deletes an unfinished file when the work stops for any reason.
struct Unfinished(Option<PathBuf>);

impl Drop for Unfinished {
    fn drop(&mut self) { if let Some(path) = self.0.take() { let _ = std::fs::remove_file(path); } }
}

async fn save(state: &State, track: Uuid, plugin: &Plugin, item: &Item) -> Result<Saved, Trouble> {
    let disk = |_| Trouble::new("Mint couldn’t save the song.");
    let folder = state.acquired_dir.clone().ok_or_else(|| Trouble::new("This Mint has no folder for downloads."))?;
    if storage_space(state).await.is_some_and(|space| space.full()) { return Err(Trouble::new("The disk is full.")); }
    let begun = tokio::time::Instant::now();
    let mut answer = web::song(&plugin.place, plugin.stream(&item.id).await?.url).await?;
    let size = answer.size();
    if size.is_some_and(|size| size > LARGEST) { return Err(Trouble::new("The song is too large.")); }
    let stem = format!("{track}-{}", Uuid::new_v4());
    let mut unfinished = Unfinished(Some(folder.join(format!("{stem}.plugin.partial"))));
    let path = unfinished.0.clone().unwrap_or_default();
    let mut file = tokio::fs::OpenOptions::new().write(true).read(true).create_new(true).open(&path).await.map_err(disk)?;
    let (bytes, start) = supply::pour(&mut answer, &mut file, None, begun, &progress(&state.db, track)).await?;
    let rest = begun.elapsed() - start;
    file.sync_all().await.map_err(disk)?;
    let file = file.into_std().await;
    let (codec, kind, length) = audio::inspect(&file).await.ok_or_else(|| Trouble::new("What it sent isn’t music that Mint can play."))?;
    // Without a size nothing else tells that an answer ended too early.
    if size.is_none() && item.duration.map(f64::from).is_some_and(|told| length + 10.0 < told && length < told * 0.8) { return Err(Trouble::new("The download broke off.")); }
    let last = folder.join(format!("{stem}.{kind}"));
    tokio::fs::rename(&path, &last).await.map_err(disk)?;
    unfinished.0 = Some(last.clone());
    let seconds = length.round() as i32;
    match ready(&state.db, track, &last.display().to_string(), bytes as i64, &codec, seconds).await {
        Ok(true) => unfinished.0 = None,
        Ok(false) => {}
        // It may have been written all the same; the file is then in use.
        Err(_) => { unfinished.0 = None; return Err(Trouble::new("Mint’s database didn’t answer.")) }
    }
    let quality = acquisition::inspect(file).await.unwrap_or_default();
    Ok(Saved { quality, seconds, start_ms: start.as_millis() as u64, fetch_ms: rest.as_millis() as u64 })
}
