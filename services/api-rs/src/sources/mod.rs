//! Where a song's file comes from when several sources have it: plugins here, the one that downloads the catalog's songs,
//! and volunteers' computers. `ask` hears them, `acquisition::choose` decides, and this fetches, writes down how it went
//! and keeps the settings. `later` replaces a kept song by a better copy, `better` fetches the versions that members and
//! administrators picked, `versions` shows each song's versions and takes the picks, `compare` tries a few songs
//! everywhere and `views` has the pages. Songs of the catalog are fetched by the acquisition worker, which comes here through `Suppliers`;
//! those of plugins by `plugins::songs`.
mod ask;
mod better;
mod compare;
mod later;
mod versions;
mod views;
#[cfg(test)]
mod tests;

use super::*;
use ask::{Source, Who};
pub(crate) use ask::{Heard, Hit};
use mint_pipeline_index::acquisition::{self, choose::{self, Highest, Mode, Past, Rules}, offers::{Answer, Outcome, Plan, Wanted}, suppliers::Supplied, volunteer};
use mint_plugin::{catalog::Quality, download::{Progress, ProgressFn}};
use serde_json::{json, Value};
use sqlx::postgres::PgRow;
use std::{collections::{HashMap, HashSet}, path::Path as Folder, sync::OnceLock as Once};

/// How often a song's file is replaced at most. One that an administrator picked counts as done.
const MOST_REPLACED: i32 = 3;
/// The figures that choices are made with.
const LATELY: i32 = 30;
const KEPT_DAYS: i32 = 90;
/// What a source that hasn't said anything yet is taken for, in kbit/s.
const GOOD_KBITS: u32 = 160;
/// Work in the background waits while a member waits for a download.
const NOBODY_WAITS: &str = "NOT EXISTS (SELECT 1 FROM acquisition_jobs w WHERE w.state IN ('queued','running') AND NOT w.background) \
    AND NOT EXISTS (SELECT 1 FROM tracks w WHERE w.catalog_song_key LIKE 'plugin:%' AND w.stage IN ('queued','importing'))";
/// Nor does Mint by itself look for a better copy of a song `t` that somebody listened to lately, and may still be listening to. History knows a play only
/// once it is over; until then the device that plays it says so.
const PLAYED_LATELY: &str = "(EXISTS (SELECT 1 FROM music_history h WHERE h.track_id=t.id AND h.created_at>now()-interval '2 hours') \
    OR EXISTS (SELECT 1 FROM connected_devices d WHERE d.heard_at>now()-interval '2 hours' AND d.state->>'trackId'=t.id::text))";
/// A song `t` that plays somewhere at this moment. Devices say so at least every ten seconds; half a minute also
/// covers a short pause and a lost connection. A copy that somebody asked for is fetched at once all the same, and only
/// takes its place when the song stops. What was played before holds up nothing, nor does a song that stands still on
/// some device since yesterday.
const PLAYS_NOW: &str = "EXISTS (SELECT 1 FROM connected_devices d WHERE d.heard_at>now()-interval '30 seconds' AND d.state->>'trackId'=t.id::text)";
/// The songs `t` whose file plugins could replace: saved ones, but not the server's own music nor songs on another server.
const REPLACEABLE: &str = "t.stage='ready' AND t.file_path IS NOT NULL AND t.existing_file_path IS NULL AND t.remote_at IS NULL \
    AND (t.source='cobalt' AND t.youtube_video_id IS NOT NULL OR t.catalog_song_key LIKE 'plugin:%')";

/// The plugin that the file of a song `t`, with its choice `c`, came from: as it was chosen, or for a song from before
/// Mint compared plugins, the one it was asked from. `$1` is the plugin that downloads the catalog's songs.
const PLAYS_FROM: &str = "coalesce(c.source,t.origin->>'source', \
    CASE WHEN t.catalog_song_key LIKE 'plugin:%' THEN (SELECT p.key FROM plugin_items i JOIN plugins p ON p.id=i.plugin_id WHERE i.id=substring(t.catalog_song_key from 8)) \
      WHEN t.source='cobalt' THEN $1 END)";

/// The plugin that downloads the catalog's songs, whether it can now or not.
fn downloader(state: &State) -> Option<String> { state.programs.first(mint_plugin::DOWNLOAD).map(mint_plugin::Plugin::key) }

/// What a file that nobody looked at is like, as far as its size tells. One in a lossless format counts as lossless.
fn guessed(codec: Option<String>, bytes: Option<i64>) -> Quality {
    let lossless = codec.as_deref().map(|codec| matches!(codec, "flac" | "alac" | "wavpack" | "ape" | "tta" | "pcm" | "truehd"));
    Quality { codec, lossless, bytes: bytes.and_then(|bytes| u64::try_from(bytes).ok()), ..Quality::default() }
}

pub(super) use views::routes;

/// A source was added, updated, switched on or off, or removed: Mint looks soon who has better copies (see `better::added`).
pub(crate) fn sources_changed() { better::wake(); }

pub(super) fn spawn(state: State) {
    tokio::spawn(later::run(state.clone()));
    // Tests call `better` themselves, one step at a time.
    if !cfg!(test) { tokio::spawn(better::run(state.clone())); }
    tokio::spawn(async move {
        loop {
            let _ = sqlx::query("DELETE FROM source_days WHERE day<current_date-$1").bind(KEPT_DAYS).execute(&state.db).await;
            tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
        }
    });
}

// ---- Settings --------------------------------------------------------------------------------------------------

struct Setup {
    mode: Mode,
    members_choose: bool,
    look: Duration,
    highest: Highest,
    /// In the server's order.
    order: Vec<String>,
    off: HashSet<String>,
    /// What Mint does when a plugin with better copies is added.
    when_added: better::WhenAdded,
}

impl Setup {
    async fn read(db: &PgPool) -> Result<Self, sqlx::Error> {
        let (mode, members_choose, look, highest, when_added): (String, bool, i32, String, String) =
            sqlx::query_as("SELECT mode,members_choose,look_ms,highest,versions_when_added FROM source_settings").fetch_one(db).await?;
        let places: Vec<(String, bool)> = sqlx::query_as("SELECT source,enabled FROM source_places ORDER BY place,source").fetch_all(db).await?;
        Ok(Self {
            mode: Mode::named(&mode).unwrap_or_default(), members_choose, look: Duration::from_millis(look.unsigned_abs().into()), highest: Highest::named(&highest).unwrap_or_default(),
            off: places.iter().filter(|(_, on)| !on).map(|(source, _)| source.clone()).collect(), order: places.into_iter().map(|(source, _)| source).collect(),
            when_added: better::WhenAdded::named(&when_added).unwrap_or_default(),
        })
    }

    fn on(&self, source: &str) -> bool { !self.off.contains(source) }

    fn rules(&self, mode: Option<&str>, order: Option<Vec<String>>) -> Rules {
        Rules { mode: mode.and_then(Mode::named).unwrap_or(self.mode), highest: self.highest, order: order.unwrap_or_else(|| self.order.clone()) }
    }

    /// What the members who have this song want, without saying it twice. The server's own choice if nobody wants anything.
    async fn wishes(&self, db: &PgPool, track: &str) -> Vec<Rules> {
        let mut wishes = Vec::new();
        if self.members_choose {
            let rows: Vec<(Option<String>, Option<Vec<String>>)> = sqlx::query_as(
                "SELECT DISTINCT u.source_mode,u.source_order FROM user_tracks t JOIN users u ON u.id=t.user_id WHERE t.track_id=$1::uuid AND u.status='active' LIMIT 50",
            ).bind(track).fetch_all(db).await.unwrap_or_default();
            for (mode, order) in rows {
                let rules = self.rules(mode.as_deref(), order);
                if !wishes.contains(&rules) { wishes.push(rules); }
            }
        }
        if wishes.is_empty() { wishes.push(self.rules(None, None)); }
        wishes
    }
}

// ---- Choosing --------------------------------------------------------------------------------------------------

/// How a source did lately, in sums.
#[derive(Clone, Copy, Debug, Default)]
struct Sums { tried: i64, saved: i64, start_ms: i64, fetch_ms: i64, bytes: i64, seconds: i64, lossless: i64, overstated: i64 }

impl Sums {
    fn read(row: &PgRow) -> Result<Self, sqlx::Error> {
        let sum = |name: &str| row.try_get::<i64, _>(name);
        Ok(Self { tried: sum("tried")?, saved: sum("saved")?, start_ms: sum("start_ms")?, fetch_ms: sum("fetch_ms")?, bytes: sum("bytes")?, seconds: sum("seconds")?, lossless: sum("lossless")?, overstated: sum("overstated")? })
    }

    /// Bytes a second while a song comes in.
    fn speed(&self) -> Option<f64> { (self.fetch_ms > 0 && self.bytes > 0).then(|| self.bytes as f64 * 1000.0 / self.fetch_ms as f64) }

    /// In kbit/s.
    fn bitrate(&self) -> Option<f64> { (self.seconds > 0 && self.bytes > 0).then(|| self.bytes as f64 * 8.0 / 1000.0 / self.seconds as f64) }

    /// Only songs that came count, as a failure often has no first byte.
    fn start(&self) -> Option<f64> { (self.saved > 0 && self.start_ms > 0).then(|| self.start_ms as f64 / self.saved as f64) }

    /// What its songs usually are, for a source that doesn't say.
    fn usual(&self) -> Quality {
        Quality { lossless: (self.saved > 0).then_some(self.lossless * 2 > self.saved), bitrate: self.bitrate().map(|kbits| kbits.round() as u32), ..Quality::default() }
    }

    /// With the time that a file like this one takes, because a song only plays once all of it is here.
    fn past(&self, quality: &Quality, seconds: i32) -> Past {
        let said = quality.bitrate.map(f64::from).or_else(|| self.bitrate()).map(|kbits| kbits * 125.0 * f64::from(seconds.max(0)));
        let bytes = quality.bytes.map(|bytes| bytes as f64).or(said).unwrap_or_default();
        let whole = self.speed().map_or(0.0, |speed| bytes / speed * 1000.0);
        let number = |n: i64| u32::try_from(n).unwrap_or(u32::MAX);
        Past { start_ms: self.start().map(|start| (start + whole).min(f64::from(u32::MAX)) as u32), tried: number(self.tried), saved: number(self.saved), overstated: number(self.overstated),
            lossless: number(self.lossless), kbits: self.bitrate().map(|kbits| kbits.round() as u32) }
    }
}

type Pasts = HashMap<(String, Option<String>), Sums>;

/// The figures of the last [`LATELY`] days. What a source said too much counts for [`KEPT_DAYS`], so that one caught
/// sending fakes doesn't get its word back a month later.
async fn pasts(db: &PgPool) -> Pasts {
    sqlx::query(
        "SELECT source,worker_id::text AS worker,coalesce(sum(tried) FILTER (WHERE l),0)::bigint AS tried,coalesce(sum(saved) FILTER (WHERE l),0)::bigint AS saved, \
           coalesce(sum(start_ms) FILTER (WHERE l),0)::bigint AS start_ms,coalesce(sum(fetch_ms) FILTER (WHERE l),0)::bigint AS fetch_ms,coalesce(sum(bytes) FILTER (WHERE l),0)::bigint AS bytes, \
           coalesce(sum(seconds) FILTER (WHERE l),0)::bigint AS seconds,coalesce(sum(lossless) FILTER (WHERE l),0)::bigint AS lossless,sum(overstated)::bigint AS overstated \
         FROM (SELECT *,day>current_date-$1 AS l FROM source_days WHERE day>current_date-$2) d GROUP BY source,worker_id",
    ).bind(LATELY).bind(KEPT_DAYS).fetch_all(db).await.unwrap_or_default().iter()
        .filter_map(|row| Some(((row.try_get("source").ok()?, row.try_get("worker").ok()?), Sums::read(row).ok()?))).collect()
}

/// The answers, and first among them the offers that `choose` can take.
fn heard(wanted: &Wanted, pasts: &Pasts, asked: Vec<(Source, Option<Heard>)>) -> (Vec<choose::Offer>, Vec<Answer>) {
    let (mut offers, mut said, mut others) = (Vec::new(), Vec::new(), Vec::new());
    for (source, heard) in asked {
        let worker = source.worker().map(str::to_owned);
        let mut answer = Answer { source: source.key.clone(), name: source.name.clone(), worker: worker.clone(), ..Answer::default() };
        let Some(Heard::Yes(mut hit)) = heard else {
            answer.answer = match heard { Some(Heard::No) => "no", Some(Heard::Later(_)) => "later", _ => "silent" };
            others.push(answer);
            continue;
        };
        // Who knows the size knows the bitrate, which says more to people.
        if let (None, Some(bytes), 1..) = (hit.quality.bitrate, hit.quality.bytes, hit.seconds) { hit.quality.bitrate = u32::try_from(bytes / 125 / u64::from(hit.seconds.unsigned_abs())).ok().filter(|kbits| *kbits > 0); }
        let past = pasts.get(&(source.key.clone(), worker.clone())).copied().unwrap_or_default().past(&hit.quality, hit.seconds);
        (answer.answer, answer.item, answer.quality, answer.start_ms) = ("yes", Some(hit.item.clone()), hit.quality.clone(), past.start_ms);
        said.push(answer);
        // A volunteer's plugin of the same name may still be somebody else's.
        offers.push(choose::Offer { asked: source.key == wanted.source && worker.is_none(), source: source.key, name: source.name, volunteer: worker, item: hit.item, seconds: hit.seconds, quality: hit.quality, past });
    }
    said.extend(others);
    (offers, said)
}

/// What the members want is weighed one by one; where they differ, the better copy is for everybody.
fn decide(offers: &[choose::Offer], wishes: &[Rules]) -> Option<(choose::Choice, Mode)> {
    let mut best: Option<(choose::Choice, Mode, choose::Level)> = None;
    for rules in wishes {
        let Some(choice) = choose::choose(offers, rules) else { continue };
        let level = choice.order.first().and_then(|at| offers.get(*at)).map_or(choose::Level::Unknown, choose::Offer::level);
        if best.as_ref().is_none_or(|(.., other)| level > *other) { best = Some((choice, rules.mode, level)); }
    }
    best.map(|(choice, mode, _)| (choice, mode))
}

/// Where to fetch a song. None when only its own source is there, and then nobody was asked and no time went by.
pub(crate) async fn plan(state: &State, wanted: &Wanted) -> Option<Plan> {
    let setup = Setup::read(&state.db).await.ok()?;
    let own = setup.on(&wanted.source);
    let sources = ask::who(state, wanted, &setup, false).await;
    if sources.is_empty() { return (!own).then(Plan::default); }
    let (asked, pasts, wishes) = tokio::join!(ask::gather(state, wanted, sources, setup.look), pasts(&state.db), setup.wishes(&state.db, &wanted.track));
    let (mut offers, mut answers) = heard(wanted, &pasts, asked);
    if own {
        let seconds = wanted.song.duration_ms.unwrap_or_default() / 1000;
        let sums = pasts.get(&(wanted.source.clone(), None)).copied().unwrap_or_default();
        let name = name_of(state, &wanted.source).await;
        // Said by the source, or what its songs usually were. Until it has sent any, it counts as good, so that
        // a stand-in has to be better than that.
        let quality = match (plugins::supply::says(&wanted.quality), sums.saved > 0) {
            (true, _) => wanted.quality.clone(),
            (false, true) => sums.usual(),
            (false, false) => Quality { lossless: Some(false), bitrate: Some(GOOD_KBITS), ..Quality::default() },
        };
        let past = sums.past(&quality, seconds);
        answers.insert(0, Answer { source: wanted.source.clone(), name: name.clone(), worker: None, item: Some(wanted.item.clone()), answer: "yes", quality: wanted.quality.clone(), start_ms: past.start_ms });
        offers.insert(0, choose::Offer { source: wanted.source.clone(), name, volunteer: None, item: wanted.item.clone(), seconds, quality, past, asked: true });
    }
    let Some((choice, mode)) = decide(&offers, &wishes) else { return Some(Plan { answers, ..Plan::default() }) };
    Some(Plan { offers, order: choice.order, own: own.then_some(0), mode, reason: choice.reason, later: choice.later.is_some(), answers })
}

/// What people call a source.
async fn name_of(state: &State, key: &str) -> String {
    if let Some(program) = state.programs.plugins().iter().find(|program| program.key() == key) { return program.name.clone(); }
    if key == "lidarr" { return "Lidarr".into(); }
    let name: Option<String> = sqlx::query_scalar("SELECT manifest->>'name' FROM plugins WHERE key=$1").bind(key).fetch_optional(&state.db).await.ok().flatten();
    if let Some(name) = name { return name; }
    // One that only volunteers have, as their programs call it.
    let name: Option<String> = sqlx::query_scalar(
        "SELECT p->>'name' FROM workers w, jsonb_array_elements(CASE WHEN jsonb_typeof(w.plugins)='array' THEN w.plugins ELSE '[]' END) p \
         WHERE 'program:'||(p->>'id')=$1 AND p->>'name'<>'' ORDER BY w.last_seen_at DESC NULLS LAST LIMIT 1",
    ).bind(key).fetch_optional(&state.db).await.ok().flatten();
    name.unwrap_or_else(|| key.trim_start_matches("program:").to_owned())
}

// ---- Fetching --------------------------------------------------------------------------------------------------

/// A file without a name, which goes when it is closed.
pub(crate) fn nameless(folder: &Folder) -> std::io::Result<std::fs::File> {
    let path = folder.join(format!("{}.source.partial", Uuid::new_v4()));
    let file = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(path)?;
    Ok(file)
}

/// The file of one of the plan's offers.
pub(crate) async fn download(state: &State, wanted: &Wanted, offer: &choose::Offer, told: ProgressFn) -> Result<Supplied, String> {
    let gone = || format!("{} isn’t here any more.", offer.name);
    if let Some(worker) = &offer.volunteer {
        let task = volunteer::Task {
            track: &wanted.track, worker, plugin: offer.source.trim_start_matches("program:"), item: &offer.item, title: &wanted.song.title, artist: &wanted.song.artists.join(", "),
            album: wanted.song.album.as_deref(), seconds: offer.seconds,
        };
        let ring = || volunteers::questions::ring(worker);
        let total = 1000u64;
        let (file, bytes, start, rest) = volunteer::fetch_from(&state.db, &task, ring, |share| told(Progress { downloaded: (share * total as f32) as u64, total: Some(total) })).await?;
        return Ok(Supplied { file, bytes, start_ms: start.as_millis() as u64, fetch_ms: rest.as_millis() as u64 });
    }
    let folder = state.acquired_dir.clone().ok_or("This Mint has no folder for downloads.")?;
    if let Some((_, downloader)) = ask::downloads(state).filter(|(program, _)| program.key() == offer.source) { return pull(&downloader, &offer.item, &folder, told).await; }
    let plugin = plugins::supply::all(state).await.into_iter().find(|plugin| plugin.key() == offer.source).ok_or_else(gone)?;
    plugin.file(&offer.item, &folder, None, &told).await
}

/// A song of the catalog, through the plugin that downloads those.
async fn pull(downloader: &mint_plugin::download::Downloader, item: &str, folder: &Folder, told: ProgressFn) -> Result<Supplied, String> {
    let file = nameless(folder).map_err(|_| "Mint couldn’t save the song.")?;
    let (begun, first) = (tokio::time::Instant::now(), Arc::new(Once::new()));
    let seen = first.clone();
    let progress: ProgressFn = Arc::new(move |now| { seen.get_or_init(|| begun.elapsed()); told(now); });
    let got = timeout(Duration::from_secs(600), downloader.download(item, &file, Some(progress))).await.map_err(|_| "It took too long.")?.map_err(|reason| reason.to_string())?;
    let (whole, start) = (begun.elapsed(), first.get().copied());
    let start = start.unwrap_or(whole);
    Ok(Supplied { file, bytes: got.bytes, start_ms: start.as_millis() as u64, fetch_ms: (whole - start).as_millis() as u64 })
}

// ---- Writing down ----------------------------------------------------------------------------------------------

/// What happened with one source, to be added to its day.
#[derive(Default)]
struct Figures { asked: i32, had: i32, silent: i32, tried: i32, saved: i32, start_ms: i64, fetch_ms: i64, bytes: i64, seconds: i64, lossless: i32, overstated: i32 }

async fn count(db: &PgPool, source: &str, worker: Option<&str>, new: &Figures) {
    let _ = sqlx::query(
        "INSERT INTO source_days AS d(day,source,worker_id,asked,had,silent,tried,saved,start_ms,fetch_ms,bytes,seconds,lossless,overstated) VALUES(current_date,$1,$2::uuid,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) \
         ON CONFLICT (day,source,worker_id) DO UPDATE SET asked=d.asked+$3,had=d.had+$4,silent=d.silent+$5,tried=d.tried+$6,saved=d.saved+$7,start_ms=d.start_ms+$8,fetch_ms=d.fetch_ms+$9,bytes=d.bytes+$10, \
         seconds=d.seconds+$11,lossless=d.lossless+$12,overstated=d.overstated+$13",
    ).bind(source).bind(worker).bind(new.asked).bind(new.had).bind(new.silent).bind(new.tried).bind(new.saved).bind(new.start_ms).bind(new.fetch_ms).bind(new.bytes).bind(new.seconds).bind(new.lossless).bind(new.overstated)
        .execute(db).await;
}

/// The figures of one attempt. `said` is what the source announced.
async fn tried(db: &PgPool, outcome: &Outcome<'_>, said: Option<&Quality>) {
    let mut new = Figures { tried: 1, ..Figures::default() };
    if let Some((found, seconds)) = outcome.saved {
        new = Figures { saved: 1, start_ms: outcome.start_ms.min(600_000) as i64, fetch_ms: outcome.fetch_ms as i64, bytes: found.bytes.unwrap_or_default() as i64, seconds: seconds.into(),
            // Only what really is as good as a CD shows lossless.
            lossless: i32::from(choose::level(found, seconds) >= choose::Level::Lossless),
            overstated: i32::from(said.is_some_and(|said| choose::overstated(said, found, seconds))), ..new };
    }
    count(db, outcome.source, outcome.worker, &new).await;
}

fn view(answer: &Answer, taken: bool) -> Value {
    json!({"source": answer.source, "name": answer.name, "worker": answer.worker, "item": answer.item, "answer": answer.answer,
        "quality": plugins::supply::says(&answer.quality).then_some(&answer.quality), "startMs": answer.start_ms, "taken": taken})
}

/// How an attempt to fetch a song went.
pub(crate) async fn settled(state: &State, outcome: Outcome<'_>) {
    let said = outcome.plan.zip(outcome.at).and_then(|(plan, at)| plan.answers.get(at));
    tried(&state.db, &outcome, said.map(|answer| &answer.quality)).await;
    let Some((found, _)) = outcome.saved else { return };
    // Where the song was asked from has no offer of its own (`at`) once it is taken.
    let offer = outcome.plan.zip(outcome.at).filter(|(plan, at)| plan.own != Some(*at)).and_then(|(plan, at)| plan.offers.get(at));
    let name = offer.map(|offer| offer.name.as_str()).unwrap_or_default();
    plugins::supply::sent(state, outcome.track, outcome.source, outcome.worker, name, offer.map(|offer| offer.item.as_str()), offer.is_none()).await;
    let Ok(setup) = Setup::read(&state.db).await else { return };
    let (mode, reason, offers, sooner) = match outcome.plan.zip(outcome.at) {
        Some((plan, at)) => {
            let place = plan.order.iter().position(|other| *other == at).unwrap_or_default();
            let failed = &plan.order[..place.min(plan.order.len())];
            let offers: Vec<Value> = plan.answers.iter().enumerate().map(|(one, answer)| match failed.contains(&one) {
                true => view(&Answer { answer: "failed", ..answer.clone() }, false),
                false => view(answer, one == at),
            }).collect();
            let name = |at: usize| plan.offers.get(at).map_or_else(|| "It".to_owned(), choose::Offer::label);
            let reason = match failed.first() {
                Some(first) => format!("{} was the first choice, but its download failed. {} was next.", name(*first), name(at)),
                None => plan.reason.clone(),
            };
            (plan.mode, reason, offers, plan.later || ask::came_late(outcome.track, &plan.answers))
        }
        None => {
            let answer = Answer { source: outcome.source.to_owned(), name: name_of(state, outcome.source).await, worker: outcome.worker.map(str::to_owned), answer: "yes", quality: found.clone(), ..Answer::default() };
            let reason = if outcome.picked { format!("This version was picked from {}.", answer.name) } else { format!("{} was the only source for this song.", answer.name) };
            (setup.wishes(&state.db, outcome.track).await.first().map_or(setup.mode, |rules| rules.mode), reason, vec![view(&answer, true)], false)
        }
    };
    // Who wants speed or an order of their own got it; only for the others a better one may follow.
    let again = match mode { Mode::Order | Mode::Fastest => None, _ if sooner => Some(0), _ => Some(LATELY) };
    let _ = sqlx::query(
        "INSERT INTO song_choices AS c(track_id,source,worker_id,mode,reason,offers,quality,look_again_at,replaced) \
         SELECT t.id,$2,(SELECT id FROM workers WHERE id=$3::uuid),$4,left($5,1000),$6,$7,CASE WHEN $9 THEN NULL ELSE now()+$8*interval '1 day' END,CASE WHEN $9 THEN $10 ELSE 0 END FROM tracks t WHERE t.id=$1::uuid \
         ON CONFLICT (track_id) DO UPDATE SET source=excluded.source,worker_id=excluded.worker_id,mode=excluded.mode,reason=excluded.reason,offers=excluded.offers,quality=excluded.quality,chosen_at=now(), \
         replaced=greatest(c.replaced,excluded.replaced),look_again_at=CASE WHEN c.replaced>=$10 THEN NULL ELSE excluded.look_again_at END",
    ).bind(outcome.track).bind(outcome.source).bind(outcome.worker).bind(mode.name()).bind(reason).bind(Value::Array(offers)).bind(json!(found)).bind(again).bind(outcome.picked).bind(MOST_REPLACED)
        .execute(&state.db).await;
}

/// Looks for a better copy soon when somebody who wants the best quality asks for a song that Mint has in a lesser one. After
/// a look in vain, once a week at most.
pub(super) async fn asked_again(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, track: Uuid, user: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE song_choices c SET look_again_at=now() FROM users u,source_settings s WHERE c.track_id=$1 AND u.id=$2 AND u.source_mode='best' AND s.members_choose AND s.highest<>'compressed' AND c.replaced<$3 \
         AND c.quality->>'lossless' IS DISTINCT FROM 'true' AND (c.look_again_at IS NULL OR c.look_again_at>now() AND (c.look_again_at<now()+interval '23 days' OR c.look_again_at<=c.chosen_at+interval '30 days 1 minute'))",
    ).bind(track).bind(user).bind(MOST_REPLACED).execute(&mut **tx).await?;
    Ok(())
}
