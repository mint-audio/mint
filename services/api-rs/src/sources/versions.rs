//! Versions: each plugin that has a song, and what its copies have proven to be. Somebody picks one ("Use") in the
//! song's or the album's Versions sheet, and `better` fetches it in the background; the copy that plays keeps playing
//! until the new one is in place. Administrators use one plugin for every song it may improve on the Sources page.
//! Any plugin that is switched on and can supply songs counts, here or at volunteers'; names come from its manifest.
//!
//! Levels are "studio", "lossless", "high", "standard" or "unknown". A plugin's level is what its files have proven:
//! one caught saying more than its files were is `distrusted` while it says that, and Mint won't pick it.
//!
//! API:
//! - `GET /api/sources/songs/{track}/versions` (a member who can see the song) → 200
//!   `{"own", "playing": {"source", "name", "level", "format", "detail"} | null, "versions": [Row], "pick", "askingDone"}`.
//!   `own`: the server's own music, never replaced: `versions` is empty and `playing.source` null. A row:
//!   `{"source", "name", "level", "format": "FLAC 16-bit" | null, "proven": songs that proved its level, "wait": seconds
//!   until a song of it usually plays | null, "state": "playing" | "available" | "asking" | "getting" | "waiting" |
//!   "distrusted", "canUse", "best", "note": string | null}`. `waiting`: picked, but the song plays
//!   somewhere, so the new copy takes over when it stops, or the drive is full; the note says which. Plugins that don't have the song are left out.
//!   `pick`: `{"source", "state": "waiting" | "working" | "done" | "nothing" | "failed", "why"}` of the latest pick of
//!   the song, open or from the last day, or null, also while the song only waits in a run. The plugin of an open pick
//!   always has a row. Mint answers at once from what it knows and asks the plugins in the background; the apps ask
//!   again every 2 s while `askingDone` is false or `pick.state` is "waiting" or "working", and less often while all
//!   they wait for is a row that is `waiting`. A song whose file isn't here yet has `"saving": true`, no `playing`, no
//!   versions and `askingDone` false: the apps ask again until it is.
//! - `POST /api/sources/songs/{track}/versions` `{"source"}` → 202 `{"pick"}`; 403 when it may not be picked (lower
//!   than what plays for a member, distrusted, above the server's highest quality, the server's own music), 404 for a
//!   plugin without the song, 409 while the song is still being saved, while Mint still asks that plugin, when it didn't
//!   answer, or when Mint already gets another version, 429 over a member's daily limit.
//! - `GET /api/sources/albums/versions?kind=plugin|catalog|library&id=` → 200 `{"versions": [{"source", "name",
//!   "level", "has", "of", "best", "canUse", "plays", "getting", "waiting", "note", "distrusted"}], "songs",
//!   "askingDone"}`: songs of the album that each plugin has, those that play from it now, and those picked from it that
//!   are being fetched, and that wait; `note` says what for.
//! - `POST /api/sources/albums/versions` `{"kind", "id", "source"}` → 202 `{"asked", "already", "none"}`: songs put in
//!   line, those that play from it already or can't get better from it, and those it doesn't have; 404 for a plugin
//!   that can't supply songs now, 429 over the limit.
//! - `GET /api/admin/sources/versions` → 200 `{"rows": [{"source", "name", "level", "proven", "better", "estimate",
//!   "space", "plays", "most", "distrusted", "best", "run"}], "free", "whenAdded"}`. `space`: bytes more those copies could
//!   take, at most; `free`: bytes free on the music drive, or null. The apps warn with both before all songs are replaced. `better`: songs below its level, "up to" when `estimate`, as its
//!   files haven't shown a level yet or nobody looked at some of the songs' files. `most`: the plugin that plays most
//!   songs. `distrusted`: its files were often worse than it said. `best` stays while its run goes. `run`: `{"done",
//!   "of", "replaced", "nothing", "failed", "automatic", "startedAt", "paused": null | "storage" | "downloads" |
//!   "turn" | "plugin" | "listening"}` while one goes: "turn" when its songs are still in another plugin's run,
//!   "plugin" while its plugin doesn't answer. A plugin that isn't there any more stays in the table while its run goes.
//! - `POST /api/admin/sources/versions` `{"source"}` → 202 the same with `"queued"`, every song that plugin may improve
//!   is put in line, the worst first, and `"later"`, those still in another plugin's run, which come after that.
//!   `DELETE` with `{"source"}` → 200 with `"stopped"`; members' picks stay.
//! - `GET /api/sources` says `"versions"`: whether any song may have a choice, so whether the apps offer Versions.
//! - `GET`/`PUT /api/admin/sources` carry `"whenAdded": "ask" | "auto" | "never"`, what Mint does when a plugin with
//!   better copies is added: a notice in Health, a run by itself, or nothing. Only "auto" also looks for better copies of
//!   kept songs now and then (`later`); otherwise only picked songs are replaced.
use super::*;
use ask::{Heard, Source};
use axum::extract::{Path, Query};
use better::{beats, plain};
use billing::{admin_body, admin_only, member, member_body};
use browser_auth::{fail, reply};
use choose::Level;
use futures_util::{StreamExt, TryStreamExt};
use sqlx::Row as _;
use std::sync::Mutex;
use tokio::time::Instant;
use views::oops;

/// How long a plugin is asked about a song for the sheet.
const LOOK: Duration = Duration::from_secs(15);
/// How long what the plugins said about a song is shown before they are asked again.
const KEPT: Duration = Duration::from_secs(600);
/// The same for one that didn't answer or couldn't just then.
const SILENT: Duration = Duration::from_secs(60);
/// How long somebody who picks a plugin waits for it to say again what it has.
const PATIENCE: Duration = Duration::from_secs(6);
/// Somebody who looks again after this long opened the sheet anew; those that have it open ask every few seconds.
const ANEW: Duration = Duration::from_secs(15);
/// Songs that one plugin is asked about at the same time: for the sheets of a song, and apart from those for albums', so
/// that neither an album nor another plugin that is slow holds a song's sheet up.
const SONGS_AT_ONCE: usize = 4;
const ALBUM_AT_ONCE: usize = 3;
/// Songs of an album put together at the same time.
const SHEETS_AT_ONCE: usize = 6;
/// How long the list of an album's songs is used again, as its sheet asks every few seconds.
const ALBUM_KEPT: Duration = Duration::from_secs(30);
/// Songs of an album looked at, at most.
const ALBUM: usize = 100;

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route("/api/sources/songs/{track}/versions", get(song).post(use_song))
        .route("/api/sources/albums/versions", get(album).post(use_album))
        .route("/api/admin/sources/versions", get(admin).post(admin_start).delete(admin_stop))
}

// ---- What the plugins said -------------------------------------------------------------------------------------

type Mark = (String, Option<String>);

/// What the plugins said about one song lately, who is still being asked and whether for a sheet of that song, and when
/// somebody last looked.
#[derive(Default)]
struct Said { begun: Option<Instant>, looked: Option<Instant>, heard: Vec<(Source, Option<Heard>, Instant)>, asking: HashMap<Mark, (Source, bool)> }

fn said() -> std::sync::MutexGuard<'static, HashMap<Uuid, Said>> {
    static SAID: Once<Mutex<HashMap<Uuid, Said>>> = Once::new();
    SAID.get_or_init(Mutex::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The turns at one plugin, for songs' or for albums' sheets.
fn turns(mark: &Mark, song: bool) -> Arc<tokio::sync::Semaphore> {
    type Turns = HashMap<(Mark, bool), Arc<tokio::sync::Semaphore>>;
    static TURNS: Once<Mutex<Turns>> = Once::new();
    let mut all = TURNS.get_or_init(Mutex::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if all.len() > 1000 { all.retain(|_, turns| Arc::strong_count(turns) > 1); }
    all.entry((mark.clone(), song)).or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(if song { SONGS_AT_ONCE } else { ALBUM_AT_ONCE }))).clone()
}

fn mark(source: &Source) -> Mark { (source.key.clone(), source.worker().map(str::to_owned)) }

/// What the plugins said about the song so far, and who is still being asked. Those not asked lately are asked now, in
/// the background, each on its own, so that a slow one holds nobody up. `song`: for that song's own sheet, which doesn't
/// wait behind albums.
fn heard_of(state: &State, track: Uuid, wanted: &Wanted, sources: Vec<Source>, song: bool) -> (Vec<(Source, Option<Heard>)>, Vec<Source>) {
    let mut all = said();
    if all.len() > 2000 { all.retain(|_, said| !said.asking.is_empty() || said.begun.is_some_and(|begun| begun.elapsed() < KEPT)); }
    let said = all.entry(track).or_default();
    if said.asking.is_empty() && said.begun.is_some_and(|begun| begun.elapsed() >= KEPT) { *said = Said::default(); }
    said.begun.get_or_insert_with(Instant::now);
    let anew = said.looked.replace(Instant::now()).is_none_or(|looked| looked.elapsed() > ANEW);
    // What one said counts while it can still be asked, for a copy as good as the server keeps now. One that didn't
    // answer is asked again when a sheet is opened anew, not while one is open, which would never come to an end.
    let still: Vec<(Mark, Highest)> = sources.iter().map(|source| (mark(source), source.highest)).collect();
    let still = |source: &Source| still.contains(&(mark(source), source.highest));
    said.heard.retain(|(source, heard, at)| still(source) && (matches!(heard, Some(Heard::Yes(_) | Heard::No)) || !anew || at.elapsed() < SILENT));
    for source in sources {
        let mark = mark(&source);
        // One still asked for another highest quality is asked again after that; one that an album's sheet asks about, in
        // a long line, is asked at once for the song's.
        if said.asking.get(&mark).is_some_and(|(_, quick)| *quick || !song) || said.heard.iter().any(|(one, ..)| self::mark(one) == mark) { continue; }
        said.asking.insert(mark.clone(), (source.clone(), song));
        let (state, wanted) = (state.clone(), wanted.clone());
        tokio::spawn(async move {
            let turns = turns(&mark, song);
            let _turn = turns.acquire().await;
            // Somebody else may have asked meanwhile.
            if !self::said().get(&track).is_some_and(|said| said.asking.contains_key(&mark)) { return; }
            let heard = ask::gather(&state, &wanted, vec![source], LOOK).await;
            let mut all = self::said();
            let said = all.entry(track).or_default();
            if said.asking.remove(&mark).is_some() { said.heard.extend(heard.into_iter().map(|(source, heard)| (source, heard, Instant::now()))); }
        });
    }
    (said.heard.iter().map(|(source, heard, _)| (source.clone(), heard.clone())).collect(), said.asking.values().filter(|(source, _)| still(source)).map(|(source, _)| source.clone()).collect())
}

// ---- One song --------------------------------------------------------------------------------------------------

/// The level as the apps name it.
fn level_name(level: Level) -> &'static str {
    match level {
        Level::Studio => "studio",
        Level::Lossless => "lossless",
        Level::VeryGood => "high",
        Level::Good | Level::Basic => "standard",
        Level::Unknown => "unknown",
    }
}

/// Such as "FLAC 16-bit" or "MP3 320 kbps".
fn format_of(quality: &Quality) -> Option<String> {
    let codec = quality.codec.as_deref()?;
    let name = match codec {
        "mp3" => "MP3".to_owned(),
        "aac" => "AAC".to_owned(),
        "flac" => "FLAC".to_owned(),
        "alac" => "ALAC".to_owned(),
        "opus" => "Opus".to_owned(),
        "vorbis" => "Vorbis".to_owned(),
        other => other.to_uppercase(),
    };
    Some(match (quality.lossless, quality.bit_depth, quality.sample_rate, quality.bitrate) {
        (Some(true), Some(bits), Some(rate), _) if rate > 48_000 => format!("{name} {bits}-bit/{} kHz", rate / 1000),
        (Some(true), Some(bits), ..) => format!("{name} {bits}-bit"),
        (Some(true), ..) => name,
        (_, _, _, Some(kbits)) => format!("{name} {kbits} kbps"),
        _ => name,
    })
}

/// What a file is like, looked at once for a while: what was written down of it may be missing.
async fn inspected(path: &str) -> Quality {
    static SEEN: Once<Mutex<HashMap<String, Quality>>> = Once::new();
    let seen = || SEEN.get_or_init(Mutex::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(quality) = seen().get(path) { return quality.clone(); }
    let quality = match std::fs::File::open(path) { Ok(file) => acquisition::inspect(file).await.unwrap_or_default(), Err(_) => Quality::default() };
    let mut seen = seen();
    if seen.len() > 5000 { seen.clear(); }
    seen.insert(path.to_owned(), quality.clone());
    quality
}

struct Playing { source: Option<String>, name: String, quality: Quality, level: Level, detail: Option<String> }

struct Row { source: String, name: String, level: Level, format: Option<String>, proven: i64, wait: Option<u32>, state: &'static str, can_use: bool, best: bool, note: Option<String> }

struct Pick { source: String, state: String, why: Option<String> }

/// One song's versions, as one person sees them. `silent`: the plugins that didn't answer, by key and name. `saving`: its
/// file isn't here yet.
#[derive(Default)]
struct Sheet { own: bool, saving: bool, admin: bool, playing: Option<Playing>, rows: Vec<Row>, silent: Vec<(String, String)>, pick: Option<Pick>, asking_done: bool }

/// What all sheets of one request share, read once: the settings, who can send songs and how they did, and what holds
/// up everything.
struct Round { setup: Setup, sources: Vec<Source>, pasts: Pasts, paused: Option<&'static str> }

impl Round {
    async fn read(state: &State) -> Result<Self, sqlx::Error> {
        let setup = Setup::read(&state.db).await?;
        let (sources, pasts, paused) = tokio::join!(ask::everybody(state, &setup), pasts(&state.db), better::paused(state));
        Ok(Self { setup, sources, pasts, paused: paused? })
    }

    async fn name_of(&self, state: &State, key: &str) -> String {
        match self.sources.iter().find(|source| source.key == key) { Some(source) => source.name.clone(), None => name_of(state, key).await }
    }
}

impl Sheet {
    fn view(&self) -> Value {
        json!({
            "own": self.own, "saving": self.saving,
            "playing": self.playing.as_ref().map(|playing| json!({"source": playing.source, "name": playing.name, "level": level_name(playing.level),
                "format": format_of(&playing.quality), "detail": playing.detail})),
            "versions": self.rows.iter().map(Row::view).collect::<Vec<_>>(),
            "pick": self.pick.as_ref().map(Pick::view),
            "askingDone": self.asking_done,
        })
    }
}

impl Row {
    fn view(&self) -> Value {
        json!({"source": self.source, "name": self.name, "level": level_name(self.level), "format": self.format, "proven": self.proven, "wait": self.wait,
            "state": self.state, "canUse": self.can_use, "best": self.best, "note": self.note})
    }
}

impl Pick {
    fn view(&self) -> Value { json!({"source": self.source, "state": self.state, "why": self.why}) }
}

/// Why a picked version waits, if something holds it up.
async fn held_up(state: &State, round: &Round, track: Uuid, pick: &Pick) -> Result<Option<&'static str>, sqlx::Error> {
    Ok(match round.paused {
        Some("storage") if pick.state == "waiting" => Some("Waiting for room on the server"),
        // Downloads that members wait for hold up only what the server does by itself.
        _ => sqlx::query_scalar::<_, bool>(&format!("SELECT {PLAYS_NOW} FROM tracks t WHERE t.id=$1")).bind(track).fetch_one(&state.db).await?.then_some("Takes over as soon as the song stops playing"),
    })
}

/// None for a song this person can't see. `close`: the sheet of this song, not of its album: a file that nobody looked at
/// yet is looked at now, which takes a moment; else its size has to tell.
async fn sheet(state: &State, round: &Round, user: Uuid, track: Uuid, close: bool) -> Result<Option<Sheet>, sqlx::Error> {
    let row = sqlx::query(&format!(
        "SELECT t.file_path,t.existing_file_path,t.remote_at IS NOT NULL AS elsewhere,t.duration_sec,t.codec,t.bytes,{PLAYS_FROM} AS source,c.quality,c.reason,u.role='admin' AS admin \
         FROM tracks t JOIN users u ON u.id=$3 LEFT JOIN song_choices c ON c.track_id=t.id WHERE t.id=$2 AND t.stage<>'failed' AND {}",
        local_track::upload_access("$3"),
    )).bind(downloader(state)).bind(track).bind(user).fetch_optional(&state.db).await?;
    let Some(row) = row else { return Ok(None) };
    let admin: bool = row.try_get("admin")?;
    let seconds = row.try_get::<Option<i32>, _>("duration_sec")?.unwrap_or_default();
    if let Some(own) = row.try_get::<Option<String>, _>("existing_file_path")? {
        let quality = if close { inspected(&own).await } else { Quality::default() };
        let playing = Playing { source: None, name: "Your server’s own file".into(), level: choose::level(&quality, seconds), quality, detail: None };
        return Ok(Some(Sheet { own: true, admin, playing: Some(playing), asking_done: true, ..Sheet::default() }));
    }
    let (path, elsewhere): (Option<String>, bool) = (row.try_get("file_path")?, row.try_get("elsewhere")?);
    if path.is_none() && !elsewhere { return Ok(Some(Sheet { saving: true, admin, ..Sheet::default() })); }
    let Round { setup, pasts, .. } = round;
    let wanted = if elsewhere { None } else { later::wanted(state, track).await };
    // The copy in place: as written down when it was chosen, or else as the file is.
    let noted: Option<Quality> = row.try_get::<Option<Value>, _>("quality")?.and_then(|quality| serde_json::from_value(quality).ok()).filter(|quality| choose::known(quality, seconds));
    let quality = match (noted, path) {
        (Some(quality), _) => quality,
        (None, Some(path)) if close => inspected(&path).await,
        (None, Some(_)) => guessed(row.try_get("codec")?, row.try_get("bytes")?),
        (None, None) => Quality::default(),
    };
    let playing_key: Option<String> = row.try_get("source")?;
    let name = match &playing_key { Some(key) => round.name_of(state, key).await, None => "Mint".into() };
    let playing = Playing { source: playing_key.clone(), name, level: choose::level(&quality, seconds), quality, detail: row.try_get("reason")? };
    // A song that only waits in a run, which may take days, can still be picked, and then comes first.
    let pick: Option<Pick> = sqlx::query_as::<_, (String, String, Option<String>)>(
        "SELECT source,state,why FROM better_asks WHERE track_id=$1 AND source IS NOT NULL AND (state='working' OR state='waiting' AND NOT server OR state IN ('done','nothing','failed') AND at>now()-interval '1 day')",
    ).bind(track).fetch_optional(&state.db).await?.map(|(source, state, why)| Pick { source, state, why });
    let open = pick.as_ref().filter(|pick| matches!(pick.state.as_str(), "waiting" | "working"));
    let held = match open { Some(pick) => held_up(state, round, track, pick).await?, None => None };

    let mut rows = Vec::new();
    if let Some(key) = &playing_key {
        let sums = better::sums_of(pasts, key);
        rows.push(Row { source: key.clone(), name: playing.name.clone(), level: playing.level, format: format_of(&playing.quality), proven: better::proven(&sums),
            wait: None, state: "playing", can_use: false, best: false, note: None });
    }
    let (heard_now, asking) = match &wanted {
        Some(wanted) => heard_of(state, track, wanted, ask::for_song(state, wanted, round.sources.clone()).await, close),
        None => (Vec::new(), Vec::new()),
    };
    let silent: Vec<(String, String)> = heard_now.iter().filter(|(_, heard)| !matches!(heard, Some(Heard::Yes(_) | Heard::No))).map(|(source, _)| (source.key.clone(), source.name.clone())).collect();
    let offers = match &wanted { Some(wanted) => heard(wanted, pasts, heard_now).0, None => Vec::new() };
    // One offer for each plugin but the one that plays: this server's own, else the volunteer's that is proven best.
    let mut each: Vec<usize> = Vec::new();
    for at in 0..offers.len() {
        let offer = &offers[at];
        if Some(&offer.source) == playing_key.as_ref() { continue; }
        match each.iter_mut().find(|other| offers[**other].source == offer.source) {
            Some(other) if (offers[*other].volunteer.is_some(), std::cmp::Reverse(offers[*other].proven())) > (offer.volunteer.is_some(), std::cmp::Reverse(offer.proven())) => *other = at,
            Some(_) => {}
            None => each.push(at),
        }
    }
    let best = choose::best_proven(&offers, &playing.quality, seconds, setup.highest).into_iter().find(|at| each.contains(at) && !offers[*at].caught());
    let working = open.is_some_and(|pick| pick.state == "working");
    for &at in &each {
        let offer = &offers[at];
        let caught = offer.caught();
        let (level, _) = offer.proven();
        let mut row = Row {
            source: offer.source.clone(), name: offer.name.clone(), level: if caught { choose::level(&offer.quality, offer.seconds) } else { level }, format: format_of(&offer.quality),
            proven: better::proven(&better::sums_of(pasts, &offer.source)), wait: offer.past.start_ms.map(|ms| ms.div_ceil(1000)), state: "available", can_use: false, best: false, note: None,
        };
        if caught {
            row.state = "distrusted";
            row.note = Some(format!("Says {}, but its files weren’t. Mint won’t pick it.", plain(row.level)));
        } else if let Some(pick) = pick.as_ref().filter(|pick| pick.source == offer.source) {
            match pick.state.as_str() {
                "waiting" | "working" => (row.state, row.note) = on_its_way(held),
                "nothing" | "failed" => row.note = pick.why.clone(),
                _ => {}
            }
        }
        if row.state == "available" {
            let fits = choose::allowed(offer.level(), setup.highest);
            let good_enough = admin || beats(&playing.quality, seconds, level, false);
            row.can_use = fits && good_enough && !working;
            if !fits { row.note.get_or_insert_with(|| "Above this server’s highest quality.".into()); }
            else if !good_enough { row.note.get_or_insert_with(|| "Not as good as the copy that plays.".into()); }
            row.best = row.can_use && best == Some(at);
        }
        rows.push(row);
    }
    for source in &asking {
        if rows.iter().any(|row| row.source == source.key) { continue; }
        rows.push(Row { source: source.key.clone(), name: source.name.clone(), level: Level::Unknown, format: None, proven: 0, wait: None, state: "asking", can_use: false, best: false, note: None });
    }
    // What somebody picked is shown as such, also when its plugin doesn't answer now or isn't there.
    if let Some(pick) = open.filter(|pick| rows.iter().all(|row| row.source != pick.source || row.state == "asking")) {
        rows.retain(|row| row.source != pick.source);
        let (state_now, note) = on_its_way(held);
        let sums = better::sums_of(pasts, &pick.source);
        rows.push(Row { source: pick.source.clone(), name: round.name_of(state, &pick.source).await, level: better::shown(&sums).unwrap_or(Level::Unknown), format: None, proven: better::proven(&sums),
            wait: None, state: state_now, can_use: false, best: false, note });
    }
    // The copy that plays first, then the best; those Mint won't pick and those still asked last.
    let rank = |row: &Row| match row.state { "playing" => 0, "asking" => 3, "distrusted" => 2, _ => 1 };
    rows.sort_by_key(|row| (rank(row), std::cmp::Reverse(row.level), row.wait.unwrap_or(u32::MAX)));
    Ok(Some(Sheet { admin, playing: Some(playing), rows, silent, pick, asking_done: asking.is_empty(), ..Sheet::default() }))
}

/// The state and the note of the row of a pick that is still open.
fn on_its_way(held: Option<&str>) -> (&'static str, Option<String>) {
    match held { Some(held) => ("waiting", Some(held.to_owned())), None => ("getting", None) }
}

async fn song(AxumState(state): AxumState<State>, Path(track): Path<Uuid>, headers: HeaderMap) -> Response {
    let session = match member(&state, &headers, false).await { Ok(session) => session, Err(response) => return response };
    let found = async { sheet(&state, &Round::read(&state).await?, session.user_id, track, true).await };
    match found.await {
        Ok(Some(sheet)) => reply(StatusCode::OK, sheet.view()),
        Ok(None) => fail(StatusCode::NOT_FOUND, "Mint couldn’t find this song."),
        Err(reason) => oops(reason),
    }
}

fn source_in(body: &Value) -> Option<String> {
    body["source"].as_str().filter(|source| (1..=200).contains(&source.chars().count()) && !source.chars().any(char::is_control)).map(str::to_owned)
}

const LIMIT: &str = "You picked versions of many songs today. Try again tomorrow.";

async fn use_song(AxumState(state): AxumState<State>, Path(track): Path<Uuid>, request: Request) -> Response {
    let (session, body) = match member_body(&state, request, 4096).await { Ok(given) => given, Err(response) => return response };
    let Some(source) = source_in(&body) else { return fail(StatusCode::BAD_REQUEST, "Pick a plugin.") };
    let until = Instant::now() + PATIENCE;
    let sheet = loop {
        let found = async { sheet(&state, &Round::read(&state).await?, session.user_id, track, true).await };
        let sheet = match found.await {
            Ok(Some(sheet)) => sheet,
            Ok(None) => return fail(StatusCode::NOT_FOUND, "Mint couldn’t find this song."),
            Err(reason) => return oops(reason),
        };
        // What it said a while ago is forgotten, so it is asked again.
        if Instant::now() >= until || !sheet.rows.iter().any(|row| row.source == source && row.state == "asking") { break sheet; }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    if sheet.own { return fail(StatusCode::FORBIDDEN, "Mint never replaces your server’s own music."); }
    if sheet.saving { return fail(StatusCode::CONFLICT, "This song is still being saved. Try again when it is here."); }
    let no = |status, why: &str| reply(status, json!({"error": why}));
    let Some(row) = sheet.rows.iter().find(|row| row.source == source) else {
        return match sheet.silent.iter().find(|(key, _)| *key == source) {
            Some((_, name)) => no(StatusCode::CONFLICT, &format!("{name} didn’t answer. Try again in a moment.")),
            None => fail(StatusCode::NOT_FOUND, "That plugin doesn’t have this song."),
        };
    };
    match row.state {
        "playing" => return fail(StatusCode::CONFLICT, "This version plays already."),
        "asking" => return no(StatusCode::CONFLICT, &format!("Mint is still asking {}.", row.name)),
        "getting" | "waiting" => return reply(StatusCode::ACCEPTED, json!({"pick": sheet.pick.as_ref().map(Pick::view)})),
        "distrusted" => return no(StatusCode::FORBIDDEN, &format!("{} says more than its files were, so Mint won’t pick it.", row.name)),
        _ => {}
    }
    const BUSY: &str = "Mint is getting another version of this song right now.";
    if sheet.pick.as_ref().is_some_and(|pick| pick.state == "working") { return fail(StatusCode::CONFLICT, BUSY); }
    if !row.can_use { return no(StatusCode::FORBIDDEN, row.note.as_deref().unwrap_or(if sheet.admin { "Mint can’t use this version." } else { "You can pick a version at least as good as the one that plays." })); }
    match better::pick(&state.db, session.user_id, &source, &[track]).await {
        // Another version's turn came just now.
        Ok(Some(0)) => fail(StatusCode::CONFLICT, BUSY),
        Ok(Some(_)) => reply(StatusCode::ACCEPTED, json!({"pick": {"source": source, "state": "waiting", "why": null}})),
        Ok(None) => fail(StatusCode::TOO_MANY_REQUESTS, LIMIT),
        Err(reason) => oops(reason),
    }
}

// ---- Albums ----------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct Album { kind: String, id: String }

fn album_of(kind: &str, id: &str) -> bool { ["plugin", "catalog", "library"].contains(&kind) && (1..=20_000).contains(&id.len()) }

/// The songs of an album, from what its page said a moment ago where that has to be asked elsewhere.
async fn songs_of(state: &State, user: Uuid, kind: &str, id: &str) -> Option<Vec<Uuid>> {
    type Albums = HashMap<(Uuid, String), (Instant, Vec<Uuid>)>;
    static ALBUMS: Once<Mutex<Albums>> = Once::new();
    let albums = || ALBUMS.get_or_init(Mutex::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = (user, id.to_owned());
    if kind != "catalog" { return better::album(state, user, kind, id).await; }
    if let Some((_, songs)) = albums().get(&key).filter(|(at, _)| at.elapsed() < ALBUM_KEPT) { return Some(songs.clone()); }
    let songs = better::album(state, user, kind, id).await?;
    let mut albums = albums();
    albums.retain(|_, (at, _)| at.elapsed() < ALBUM_KEPT);
    albums.insert(key, (Instant::now(), songs.clone()));
    Some(songs)
}

/// The songs of an album with their sheets, as this person sees them: None for those they can't see.
async fn sheets(state: &State, round: &Round, user: Uuid, kind: &str, id: &str) -> Result<Option<Vec<(Uuid, Option<Sheet>)>>, sqlx::Error> {
    let Some(mut songs) = songs_of(state, user, kind, id).await else { return Ok(None) };
    songs.truncate(ALBUM);
    let looks = songs.into_iter().map(|song| async move { Ok((song, sheet(state, round, user, song, false).await?)) });
    futures_util::stream::iter(looks).buffered(SHEETS_AT_ONCE).try_collect().await.map(Some)
}

async fn album(AxumState(state): AxumState<State>, Query(album): Query<Album>, headers: HeaderMap) -> Response {
    let session = match member(&state, &headers, false).await { Ok(session) => session, Err(response) => return response };
    if !album_of(&album.kind, &album.id) { return fail(StatusCode::BAD_REQUEST, "Pick an album."); }
    let found = async { sheets(&state, &Round::read(&state).await?, session.user_id, &album.kind, &album.id).await };
    let sheets = match found.await {
        Ok(Some(sheets)) => sheets,
        Ok(None) => return fail(StatusCode::NOT_FOUND, "Mint couldn’t find this album."),
        Err(reason) => return oops(reason),
    };
    let songs = sheets.iter().filter_map(|(_, sheet)| sheet.as_ref()).count();
    /// A plugin's copies: the best level, songs it has, and how many of those may be used, play, come, or aren't trusted.
    struct One { source: String, name: String, level: Level, has: usize, useful: usize, plays: usize, getting: usize, waiting: usize, note: Option<String>, distrusted: usize }
    let mut each: Vec<One> = Vec::new();
    for row in sheets.iter().filter_map(|(_, sheet)| sheet.as_ref()).flat_map(|sheet| &sheet.rows).filter(|row| row.state != "asking") {
        let at = each.iter().position(|one| one.source == row.source).unwrap_or_else(|| {
            each.push(One { source: row.source.clone(), name: row.name.clone(), level: Level::Unknown, has: 0, useful: 0, plays: 0, getting: 0, waiting: 0, note: None, distrusted: 0 });
            each.len() - 1
        });
        let one = &mut each[at];
        if row.state != "distrusted" { one.level = one.level.max(row.level); }
        one.has += 1;
        one.useful += usize::from(row.can_use);
        one.plays += usize::from(row.state == "playing");
        one.getting += usize::from(row.state == "getting");
        if row.state == "waiting" {
            one.waiting += 1;
            one.note = one.note.take().or_else(|| row.note.clone());
        }
        one.distrusted += usize::from(row.state == "distrusted");
    }
    each.sort_by_key(|one| (std::cmp::Reverse(one.level), std::cmp::Reverse(one.has)));
    let best = each.iter().position(|one| one.useful > 0);
    let versions: Vec<Value> = each.iter().enumerate().map(|(at, one)| json!({
        "source": one.source, "name": one.name, "level": level_name(one.level), "has": one.has, "of": songs, "best": best == Some(at), "canUse": one.useful > 0,
        "plays": one.plays, "getting": one.getting, "waiting": one.waiting, "note": one.note, "distrusted": one.distrusted == one.has,
    })).collect();
    let asking_done = sheets.iter().filter_map(|(_, sheet)| sheet.as_ref()).all(|sheet| sheet.asking_done);
    reply(StatusCode::OK, json!({"versions": versions, "songs": songs, "askingDone": asking_done}))
}

async fn use_album(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (session, body) = match member_body(&state, request, 64 * 1024).await { Ok(given) => given, Err(response) => return response };
    let (Some(kind), Some(id), Some(source)) = (body["kind"].as_str(), body["id"].as_str(), source_in(&body)) else { return fail(StatusCode::BAD_REQUEST, "Pick an album and a plugin.") };
    if !album_of(kind, id) { return fail(StatusCode::BAD_REQUEST, "Pick an album."); }
    let round = match Round::read(&state).await { Ok(round) => round, Err(reason) => return oops(reason) };
    let sheets = match sheets(&state, &round, session.user_id, kind, id).await {
        Ok(Some(sheets)) => sheets,
        Ok(None) => return fail(StatusCode::NOT_FOUND, "Mint couldn’t find this album."),
        Err(reason) => return oops(reason),
    };
    if !round.sources.iter().any(|one| one.key == source) && !sheets.iter().filter_map(|(_, sheet)| sheet.as_ref()).any(|sheet| sheet.rows.iter().any(|row| row.source == source)) {
        return fail(StatusCode::NOT_FOUND, "That plugin can’t supply songs now.");
    }
    let (mut asked, mut already, mut none) = (Vec::new(), 0, 0);
    for (song, sheet) in &sheets {
        let Some(sheet) = sheet.as_ref().filter(|sheet| !sheet.own) else { none += 1; continue };
        let working = sheet.pick.as_ref().is_some_and(|pick| pick.state == "working");
        match sheet.rows.iter().find(|row| row.source == source) {
            // Saved or asked about only now: whether the plugin has it is found out when its turn comes.
            None if sheet.saving => asked.push(*song),
            Some(row) if row.state == "asking" && !working => asked.push(*song),
            Some(row) if row.can_use && !working => asked.push(*song),
            Some(row) if row.state == "distrusted" => none += 1,
            Some(_) => already += 1,
            None => none += 1,
        }
    }
    if asked.is_empty() { return reply(StatusCode::ACCEPTED, json!({"asked": 0, "already": already, "none": none})); }
    match better::pick(&state.db, session.user_id, &source, &asked).await {
        // Those whose turn came just now get another version first.
        Ok(Some(queued)) => reply(StatusCode::ACCEPTED, json!({"asked": queued, "already": already + asked.len().saturating_sub(queued as usize), "none": none})),
        Ok(None) => fail(StatusCode::TOO_MANY_REQUESTS, LIMIT),
        Err(reason) => oops(reason),
    }
}

// ---- Administrators --------------------------------------------------------------------------------------------

async fn table(state: &State) -> Result<Value, sqlx::Error> {
    let setup = Setup::read(&state.db).await?;
    let (mut plugins, songs, runs) = (better::plugins_now(state, &setup).await, better::kept_songs(state).await?, better::runs(state).await?);
    // One that is gone stays while its run goes, so that it can be stopped.
    for key in runs.keys() {
        if plugins.iter().any(|plugin| plugin.key == *key) { continue; }
        plugins.push(better::Plugin { key: key.clone(), name: name_of(state, key).await, here: false, sums: Sums::default(), ceiling: Level::Unknown });
    }
    let mut plays: HashMap<&str, usize> = HashMap::new();
    for source in songs.iter().filter_map(|song| song.source.as_deref()) { *plays.entry(source).or_default() += 1; }
    let plays = |plugin: &better::Plugin| plays.get(plugin.key.as_str()).copied().unwrap_or_default();
    let most = plugins.iter().map(|plugin| (plays(plugin), &plugin.key)).filter(|(plays, _)| *plays > 0).max().map(|(_, key)| key.clone());
    // How many, and whether that is a guess: its files haven't shown a level yet, or nobody looked at some of the songs'.
    let better: Vec<(usize, bool, i64)> = plugins.iter().map(|plugin| {
        let line = better::may_improve(&songs, plugin, setup.highest);
        // Those for later are in its run already.
        let held = if runs.contains_key(&plugin.key) { &[][..] } else { &line.held[..] };
        (line.free.len() + held.len(), plugin.shown().is_none() || line.free.iter().chain(held).any(|song| !song.looked_at),
            better::more_space(line.free.iter().chain(held).copied(), plugin))
    }).collect();
    let best = plugins.iter().enumerate().filter(|(at, plugin)| (better[*at].0 > 0 || runs.contains_key(&plugin.key)) && !plugin.distrusted() && most.as_ref() != Some(&plugin.key))
        .max_by_key(|(at, plugin)| (plugin.reach(), better::proven(&plugin.sums), std::cmp::Reverse(*at))).map(|(at, _)| at);
    let rows: Vec<Value> = plugins.iter().enumerate().map(|(at, plugin)| json!({
        "source": plugin.key, "name": plugin.name, "level": level_name(plugin.shown().unwrap_or(Level::Unknown)), "proven": better::proven(&plugin.sums),
        "better": better[at].0, "estimate": better[at].1, "space": better[at].2, "plays": plays(plugin),
        "most": most.as_ref() == Some(&plugin.key), "distrusted": plugin.distrusted(), "best": best == Some(at), "run": runs.get(&plugin.key),
    })).collect();
    let free = storage_space(state).await.map(|space| space.free);
    Ok(json!({"rows": rows, "free": free, "whenAdded": setup.when_added.name()}))
}

async fn admin(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, false).await { return response; }
    table(&state).await.map_or_else(oops, |body| reply(StatusCode::OK, body))
}

async fn admin_start(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (_, body) = match admin_body(&state, request, 4096).await { Ok(given) => given, Err(response) => return response };
    let Some(source) = source_in(&body) else { return fail(StatusCode::BAD_REQUEST, "Pick a plugin.") };
    let started = async {
        let setup = Setup::read(&state.db).await?;
        if !better::plugins_now(&state, &setup).await.iter().any(|plugin| plugin.key == source) { return Ok(None); }
        let (queued, later) = better::start(&state, &source, false).await?;
        let mut table = table(&state).await?;
        (table["queued"], table["later"]) = (json!(queued), json!(later));
        Ok::<_, sqlx::Error>(Some(table))
    };
    match started.await {
        Ok(Some(body)) => reply(StatusCode::ACCEPTED, body),
        Ok(None) => fail(StatusCode::NOT_FOUND, "That plugin can’t supply songs now."),
        Err(reason) => oops(reason),
    }
}

async fn admin_stop(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (_, body) = match admin_body(&state, request, 4096).await { Ok(given) => given, Err(response) => return response };
    let Some(source) = source_in(&body) else { return fail(StatusCode::BAD_REQUEST, "Pick a plugin.") };
    let stopped = async {
        let stopped = better::stop(&state.db, &source).await?;
        let mut table = table(&state).await?;
        table["stopped"] = json!(stopped);
        Ok::<_, sqlx::Error>(table)
    };
    stopped.await.map_or_else(oops, |body| reply(StatusCode::OK, body))
}
