//! Versions of songs, fetched in the background. Each request names one plugin: Mint asks it for the song, fetches its
//! copy and puts that in place of the kept one, if the file is what it was picked for once it arrived. The kept one
//! plays meanwhile, and stays when what came isn't that. There is one file for a song, shared by all members; the song
//! stays the same song, so likes, playlists and history stay with it. The server's own music is never replaced, and
//! nothing above the server's highest quality is ever taken.
//!
//! Songs come into the line in two ways, and members' come first:
//! - Somebody picks a plugin's version of a song or an album in its Versions sheet (`versions`). Members pick only a
//!   version at least as good as what plays, up to [`DAILY`] songs a day; administrators any, also a smaller one.
//! - A run (`server`): an administrator uses one plugin for every song it may improve, worst first, or Mint does that
//!   by itself when a plugin with better copies is added and `whenAdded` is "auto". With "ask" Mint tells the
//!   administrators in Health instead, and with "never" it does nothing.
//!
//! Nothing is fetched while the music drive is full, and a run rests while a member waits for a download. What
//! people pick is fetched at once, several songs next to each other. A song isn't replaced while that very song plays
//! somewhere; it is as soon as it stops.
//!
//! A song is in line once. Songs that wait in one plugin's run are left there when another plugin's begins: that one
//! takes its turn at them after that (`better_runs.waits`). A plugin that can't be asked just then, or doesn't answer,
//! hasn't said that it lacks a song: its run rests for a while and goes on, for up to [`GONE_DAYS`].
use super::*;
use later::{swap, Swap};

/// Songs a member may pick in a day. Administrators have no limit.
pub(super) const DAILY: i64 = 300;
const PAUSE: Duration = Duration::from_secs(5);
/// How many picks of people are fetched at once. One that is here and waits for its song to stop counts too.
const AT_ONCE: usize = 6;
/// Between two songs of a run, so that plugins aren't asked all the time.
const RUN_PAUSE: Duration = Duration::from_secs(20);
/// Nobody waits, so slow plugins get the time too.
const LOOK: Duration = Duration::from_secs(10);
/// Copies of the picked plugin tried at most for one song: its own and volunteers'.
const TRIES: usize = 3;
/// A song left working this long, such as when what came of it couldn't be written down, is begun again.
const STUCK: &str = "3 hours";
/// How often Mint checks by itself whether a plugin with better copies came.
const CHECK: Duration = Duration::from_secs(3600);
/// The same after something went wrong.
const CHECK_AGAIN: Duration = Duration::from_secs(300);
/// How often a run asks a plugin that doesn't answer about one song. Such songs come last.
const ASKS: i16 = 3;
/// How long a run rests when its plugin doesn't answer: at first, at most, and while it isn't there at all.
const REST: f64 = 60.0;
const REST_MOST: f64 = 1800.0;
const REST_AWAY: f64 = 600.0;
/// A run ends when its plugin didn't answer for this long.
const GONE_DAYS: i32 = 3;
/// A plugin isn't asked again about a song that it had nothing for, for this long.
const ASKED_DAYS: f64 = 30.0;

static WAKE: Once<tokio::sync::Notify> = Once::new();

fn waker() -> &'static tokio::sync::Notify { WAKE.get_or_init(tokio::sync::Notify::new) }

/// Told when somebody picked a version, so that it doesn't wait for the pause between two songs of a run.
fn picked() -> &'static tokio::sync::Notify {
    static PICKED: Once<tokio::sync::Notify> = Once::new();
    PICKED.get_or_init(tokio::sync::Notify::new)
}

/// Checks soon whether a plugin with better copies came, such as after one was added or switched on.
pub(super) fn wake() { waker().notify_one(); }

pub(super) async fn run(state: State) {
    // What was begun before Mint stopped is begun again.
    let _ = sqlx::query("UPDATE better_asks SET state='waiting' WHERE state='working'").execute(&state.db).await;
    tokio::spawn(by_itself(state.clone()));
    tokio::spawn(picks(state.clone()));
    loop {
        let pause = match next(&state, true).await {
            Ok(Some(asked)) => finish(&state, &asked).await,
            Ok(None) => PAUSE,
            Err(reason) => {
                eprintln!("The next song of a run could not be found: {reason}");
                PAUSE
            }
        };
        tokio::time::sleep(pause).await;
    }
}

/// What people pick, at once and next to each other, whatever a run is doing.
async fn picks(state: State) {
    let turns = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
    loop {
        let Ok(turn) = turns.clone().acquire_owned().await else { return };
        match next(&state, false).await {
            Ok(Some(asked)) => {
                let state = state.clone();
                tokio::spawn(async move {
                    finish(&state, &asked).await;
                    drop(turn);
                });
                continue;
            }
            Ok(None) => {}
            Err(reason) => eprintln!("The next picked version could not be found: {reason}"),
        }
        drop(turn);
        let _ = timeout(PAUSE, picked().notified()).await;
    }
}

/// Looks whether a plugin with better copies came whenever something changed, and otherwise hourly.
async fn by_itself(state: State) {
    // Mint settles first after it starts.
    let mut wait = Duration::from_secs(600);
    loop {
        let _ = timeout(wait, waker().notified()).await;
        wait = CHECK;
        if let Err(reason) = added(&state).await {
            eprintln!("New plugins’ better copies could not be counted: {reason}");
            wait = CHECK_AGAIN;
        }
    }
}

// ---- What happens when a plugin with better copies is added ---------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum WhenAdded {
    /// The administrators are told in Health.
    #[default]
    Ask,
    /// Mint uses its better copies by itself.
    Auto,
    Never,
}

impl WhenAdded {
    pub fn named(name: &str) -> Option<Self> { [Self::Ask, Self::Auto, Self::Never].into_iter().find(|when| when.name() == name) }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Never => "never",
        }
    }
}

fn prints(prints: &[String]) -> HashMap<String, u8> {
    prints.iter().filter_map(|print| print.rsplit_once('=').map(|(name, level)| (name.to_owned(), level.parse::<u8>().unwrap_or_default()))).collect()
}

/// The plugins that have something now that they never had before: those that are new, or can count for more than they
/// ever could. Each is `key=level`. A new version alone doesn't count, nor a plugin getting back what it lost.
pub(super) fn risen(before: &[String], now: &[String]) -> Vec<String> {
    let before = prints(before);
    let mut risen: Vec<String> = prints(now).into_iter().filter(|(name, level)| before.get(name).is_none_or(|old| level > old)).map(|(name, _)| name).collect();
    risen.sort_unstable();
    risen
}

/// What to remember of the plugins: the most each could ever count for.
pub(super) fn remembered(before: &[String], now: &[String]) -> Vec<String> {
    let mut most = prints(before);
    for (name, level) in prints(now) { most.entry(name).and_modify(|old| *old = (*old).max(level)).or_insert(level); }
    let mut all: Vec<String> = most.into_iter().map(|(name, level)| format!("{name}={level}")).collect();
    all.sort_unstable();
    all
}

/// The title of the notice in Health about a plugin's better copies.
fn notice_title(name: &str, songs: usize) -> String {
    format!("{name} has better copies of {songs} song{}", if songs == 1 { "" } else { "s" })
}

/// After a plugin with better copies came: what Mint did about each, by key, with the songs it may improve. The first
/// look on a server only remembers the plugins, as nothing was added then. Each is remembered once that is done, so that
/// one for which it fails is tried again. Notices that aren't true any more go too.
pub(super) async fn added(state: &State) -> Result<Vec<(String, usize)>, sqlx::Error> {
    let setup = Setup::read(&state.db).await?;
    let plugins = plugins_now(state, &setup).await;
    // One that is back is asked again at once.
    let here: Vec<&str> = plugins.iter().filter(|plugin| plugin.here).map(|plugin| plugin.key.as_str()).collect();
    sqlx::query("UPDATE better_runs SET rests_until=NULL WHERE source=ANY($1) AND rests_until IS NOT NULL").bind(&here).execute(&state.db).await?;
    let now: Vec<String> = plugins.iter().filter(|plugin| plugin.here).map(print).collect();
    let before: Vec<String> = sqlx::query_scalar("SELECT versions_sources FROM source_settings").fetch_one(&state.db).await?;
    let risen = if before.is_empty() || setup.when_added == WhenAdded::Never { Vec::new() } else { risen(&before, &now) };
    let known: Vec<String> = plugins.iter().filter(|plugin| plugin.here && !risen.contains(&plugin.key)).map(print).collect();
    let mut known = remembered(&before, &known);
    remember(&state.db, &known).await?;
    let told = crate::telemetry::notices(&state.db, NOTICE).await?;
    if risen.is_empty() && told.is_empty() { return Ok(Vec::new()); }
    let songs = kept_songs(state).await?;
    let (mut done, mut failed) = (Vec::new(), None);
    for plugin in plugins.iter().filter(|plugin| risen.contains(&plugin.key)) {
        let better = may_improve(&songs, plugin, setup.highest).len();
        let acted = async {
            match setup.when_added {
                _ if better == 0 => {}
                WhenAdded::Auto => { start(state, &plugin.key, true).await?; }
                _ => crate::telemetry::notice(&state.db, NOTICE, &notice_title(&plugin.name, better), notice(plugin, better)).await?,
            }
            known = remembered(&known, &[print(plugin)]);
            remember(&state.db, &known).await
        };
        match acted.await {
            Ok(()) if better > 0 => done.push((plugin.key.clone(), better)),
            Ok(()) => {}
            Err(reason) => { failed.get_or_insert(reason); }
        }
    }
    for old in &told {
        let Some(source) = old["source"].as_str().filter(|source| !risen.iter().any(|one| one == source)) else { continue };
        let plugin = plugins.iter().find(|plugin| plugin.key == source);
        match plugin.map(|plugin| (plugin, may_improve(&songs, plugin, setup.highest).len())) {
            Some((plugin, better)) if better > 0 && setup.when_added != WhenAdded::Never => {
                if old["songs"] != better { crate::telemetry::notice_again(&state.db, NOTICE, source, &notice_title(&plugin.name, better), notice(plugin, better)).await?; }
            }
            _ => crate::telemetry::settle(&state.db, NOTICE, source).await?,
        }
    }
    failed.map_or(Ok(done), Err)
}

/// What is remembered of a plugin: the most it could count for now.
fn print(plugin: &Plugin) -> String { format!("{}={}", plugin.key, plugin.reach() as u8) }

async fn remember(db: &PgPool, known: &[String]) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE source_settings SET versions_sources=$1 WHERE versions_sources<>$1").bind(known).execute(db).await?;
    Ok(())
}

/// What a notice about a plugin's better copies holds, and where it leads.
fn notice(plugin: &Plugin, songs: usize) -> Value {
    json!({"where": "Sources › Versions", "link": "/app/manage?tab=sources#versions", "source": plugin.key, "songs": songs})
}

/// What the notices about better copies are about, in Health.
const NOTICE: &str = "sources";

// ---- Plugins and the songs they may improve --------------------------------------------------------------------

/// A plugin that can supply songs now, as far as versions go: here, downloading the catalog's songs, or at volunteers'.
pub(super) struct Plugin {
    pub key: String,
    pub name: String,
    /// On this server, not only at volunteers'.
    pub here: bool,
    /// Its figures, of all computers together.
    pub sums: Sums,
    /// The most that one of its copies can count for (see [`choose::Past::ceiling`]).
    pub ceiling: choose::Level,
}

impl Plugin {
    /// What its files have shown, once there are enough of them.
    pub fn shown(&self) -> Option<choose::Level> { shown(&self.sums) }

    /// Whether its files were often worse than it said, and haven't shown that they are usually lossless. Only one song
    /// that was doesn't mark it here: what it says of each song isn't known, and a song's sheet goes by that.
    pub fn distrusted(&self) -> bool { !self.sums.past(&Quality::default(), 200).honest() && self.shown().is_none_or(|shown| shown < choose::Level::Lossless) }

    /// What it may be counted on for in its songs: what its files have shown, or for one that hasn't shown it yet, the
    /// most its copies can count for. Then that is a guess ("up to").
    pub fn reach(&self) -> choose::Level { self.shown().map_or(self.ceiling, |shown| shown.min(self.ceiling)) }
}

/// How many bytes more the drive would hold, at most, if a plugin had a better copy of each of these songs: as big as its
/// files have been, or before it sent any, as big as files of its level usually are.
pub(super) fn more_space<'a>(songs: impl Iterator<Item = &'a Kept>, plugin: &Plugin) -> i64 {
    let usual = match plugin.reach() {
        choose::Level::Studio => 350_000,
        choose::Level::Lossless => 115_000,
        choose::Level::VeryGood => 40_000,
        _ => 20_000,
    };
    let each_second = if shown(&plugin.sums).is_some() && plugin.sums.seconds > 0 { (plugin.sums.bytes / plugin.sums.seconds).max(1) } else { usual };
    songs.map(|song| (i64::from(song.seconds) * each_second - song.bytes).max(0)).sum()
}

/// What a plugin's files have shown, once there are enough of them.
pub(super) fn shown(sums: &Sums) -> Option<choose::Level> { sums.past(&Quality::default(), 200).shown(200) }

/// Songs that proved a plugin's level: lossless ones for a lossless plugin.
pub(super) fn proven(sums: &Sums) -> i64 {
    if shown(sums).is_some_and(|level| level >= choose::Level::Lossless) { sums.lossless } else { sums.saved }
}

/// A plugin's figures, of all computers together.
pub(super) fn sums_of(pasts: &Pasts, key: &str) -> Sums {
    let mut sums = Sums::default();
    for (_, other) in pasts.iter().filter(|((source, _), _)| source == key) {
        sums = Sums { tried: sums.tried + other.tried, saved: sums.saved + other.saved, start_ms: sums.start_ms + other.start_ms, fetch_ms: sums.fetch_ms + other.fetch_ms,
            bytes: sums.bytes + other.bytes, seconds: sums.seconds + other.seconds, lossless: sums.lossless + other.lossless, overstated: sums.overstated + other.overstated };
    }
    sums
}

/// Every plugin that is switched on and can supply songs now, each once, in the server's order.
pub(super) async fn plugins_now(state: &State, setup: &Setup) -> Vec<Plugin> {
    let pasts = pasts(&state.db).await;
    let mut all: Vec<(String, String, bool)> = plugins::supply::all(state).await.iter().map(|plugin| (plugin.key().to_owned(), plugin.name().to_owned(), true)).collect();
    if let Some((program, _)) = ask::downloads(state) { all.push((program.key(), program.name.clone(), true)); }
    all.extend(ask::helpers(&state.db).await.into_iter().map(|helper| (helper.key, helper.name, false)));
    let mut plugins: Vec<Plugin> = Vec::new();
    for (key, name, here) in all.into_iter().filter(|(key, ..)| setup.on(key)) {
        if let Some(known) = plugins.iter_mut().find(|plugin| plugin.key == key) { known.here |= here; continue; }
        let sums = sums_of(&pasts, &key);
        let ceiling = sums.past(&Quality::default(), 200).ceiling(setup.highest);
        plugins.push(Plugin { key, name, here, sums, ceiling });
    }
    plugins.sort_by_key(|plugin| setup.order.iter().position(|source| *source == plugin.key).unwrap_or(setup.order.len()));
    plugins
}

/// A saved song that a plugin may give a better copy of: how good its file is, whether somebody looked at it or its size
/// only tells, where it came from, and the latest request about it.
pub(super) struct Kept { pub track: Uuid, pub level: choose::Level, pub looked_at: bool, pub at_best: bool, pub source: Option<String>, seconds: i32, bytes: i64, last: Option<Last> }

/// `smaller`: an administrator took a smaller file on purpose.
struct Last { source: Option<String>, state: String, server: bool, smaller: bool, days: f64 }

/// The saved songs that plugins could be asked about again: not the server's own music, nor songs on another server.
pub(super) async fn kept_songs(state: &State) -> Result<Vec<Kept>, sqlx::Error> {
    let highest = Setup::read(&state.db).await?.highest;
    let rows = sqlx::query(&format!(
        "SELECT t.id,c.quality,t.duration_sec,t.codec,t.bytes,{PLAYS_FROM} AS source,b.source AS asked,b.state,b.server, \
           b.state='done' AND NOT b.server AND b.new_bytes<b.old_bytes AND EXISTS(SELECT 1 FROM users u WHERE u.id=b.user_id AND u.role='admin') AS smaller,extract(epoch FROM now()-b.at)::float8/86400 AS days \
         FROM tracks t LEFT JOIN song_choices c ON c.track_id=t.id LEFT JOIN better_asks b ON b.track_id=t.id WHERE {REPLACEABLE}",
    )).bind(downloader(state)).fetch_all(&state.db).await?;
    rows.iter().map(|row| {
        let quality: Option<Quality> = row.try_get::<Option<Value>, _>("quality")?.and_then(|quality| serde_json::from_value(quality).ok());
        let seconds = row.try_get::<Option<i32>, _>("duration_sec")?.unwrap_or_default();
        let looked_at = quality.is_some();
        // Each is looked at again when its turn comes.
        let quality = match quality { Some(quality) => quality, None => guessed(row.try_get("codec")?, row.try_get("bytes")?) };
        let (level, at_best) = (choose::level(&quality, seconds), choose::at_best(&quality, seconds, highest));
        let last = match row.try_get::<Option<String>, _>("state")? {
            Some(state) => Some(Last { source: row.try_get("asked")?, state, server: row.try_get("server")?, smaller: row.try_get::<Option<bool>, _>("smaller")?.unwrap_or_default(), days: row.try_get::<Option<f64>, _>("days")?.unwrap_or_default() }),
            None => None,
        };
        Ok(Kept { track: row.try_get("id")?, level, looked_at, at_best, source: row.try_get("source")?, seconds, bytes: row.try_get::<Option<i64>, _>("bytes")?.unwrap_or_default(), last })
    }).collect()
}

/// The songs that a plugin may improve, the worst first. `held`: those still in line for another plugin's run.
pub(super) struct Line<'a> { pub free: Vec<&'a Kept>, pub held: Vec<&'a Kept> }

impl Line<'_> { pub fn len(&self) -> usize { self.free.len() + self.held.len() } }

/// The songs that a plugin may improve: below what it may be counted on for ([`Plugin::reach`]), not from it, not asked of
/// it lately in vain, not picked by somebody right now, and not a smaller copy that an administrator picked. One that
/// failed to download may be tried again. It may not have them all. One that isn't trusted improves none.
pub(super) fn may_improve<'a>(songs: &'a [Kept], plugin: &Plugin, highest: Highest) -> Line<'a> {
    let mut line = Line { free: Vec::new(), held: Vec::new() };
    if plugin.distrusted() { return line; }
    let (top, own) = (choose::top(highest), Some(plugin.key.as_str()));
    for song in songs.iter().filter(|song| !song.at_best && song.level < plugin.reach() && song.level < top && song.source.as_deref() != own) {
        match &song.last {
            Some(last) if last.smaller => {}
            Some(last) if matches!(last.state.as_str(), "waiting" | "working") => if last.server && last.source.as_deref() != own { line.held.push(song); },
            Some(last) if last.source.as_deref() == own && matches!(last.state.as_str(), "done" | "nothing") && last.days < ASKED_DAYS => {}
            _ => line.free.push(song),
        }
    }
    for songs in [&mut line.free, &mut line.held] { songs.sort_by_key(|song| (song.level, song.track)); }
    line
}

// ---- Runs ------------------------------------------------------------------------------------------------------

/// Puts every song that a plugin may improve in line for it, the worst first, and starts its run, or adds to the one
/// that goes on. Songs that wait for a member's pick stay as they are; those in another run are for later, when its turn
/// comes. How many came in line, and how many are for later.
pub(super) async fn start(state: &State, key: &str, automatic: bool) -> Result<(u64, usize), sqlx::Error> {
    let setup = Setup::read(&state.db).await?;
    let Some(plugin) = plugins_now(state, &setup).await.into_iter().find(|plugin| plugin.key == key) else { return Ok((0, 0)) };
    let songs = kept_songs(state).await?;
    let line = may_improve(&songs, &plugin, setup.highest);
    let tracks: Vec<Uuid> = line.free.iter().map(|song| song.track).collect();
    let places: Vec<i16> = line.free.iter().map(|song| song.level as i16).collect();
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "INSERT INTO better_runs AS r(source,automatic,waits) VALUES($1,$2,$3) ON CONFLICT (source) DO UPDATE SET automatic=excluded.automatic,waits=excluded.waits,missed_since=NULL,rests_until=NULL, \
         started_at=CASE WHEN r.waits>0 OR EXISTS (SELECT 1 FROM better_asks b WHERE b.server AND b.source=r.source AND b.state IN ('waiting','working')) THEN r.started_at ELSE now() END",
    ).bind(key).bind(automatic).bind(line.held.len() as i32).execute(&mut *tx).await?;
    let queued = sqlx::query(
        "INSERT INTO better_asks AS b(track_id,server,place,source) SELECT track,true,place,$3 FROM unnest($1::uuid[],$2::smallint[]) AS l(track,place) ORDER BY track \
         ON CONFLICT (track_id) DO UPDATE SET user_id=NULL,server=true,place=excluded.place,source=excluded.source,state='waiting',why=NULL,old_bytes=NULL,new_bytes=NULL,tries=0,asked_at=now(),at=now() \
         WHERE b.state NOT IN ('waiting','working')",
    ).bind(&tracks).bind(&places).bind(key).execute(&mut *tx).await?.rows_affected();
    tx.commit().await?;
    // The notice about its better copies is taken care of.
    let _ = crate::telemetry::settle(&state.db, NOTICE, key).await;
    Ok((queued, line.held.len()))
}

/// Gives a run that waits for others its turn, once no other has songs in line.
async fn turn(state: &State) -> Result<(), sqlx::Error> {
    let next: Option<(String, bool)> = sqlx::query_as(
        "SELECT r.source,r.automatic FROM better_runs r WHERE r.waits>0 AND (r.rests_until IS NULL OR r.rests_until<now()) \
           AND NOT EXISTS (SELECT 1 FROM better_asks b WHERE b.server AND b.state IN ('waiting','working') AND b.source<>r.source) ORDER BY r.started_at,r.source LIMIT 1",
    ).fetch_optional(&state.db).await?;
    let Some((source, automatic)) = next else { return Ok(()) };
    if !plugins_now(state, &Setup::read(&state.db).await?).await.iter().any(|plugin| plugin.key == source) { return rest(state, &source, REST_AWAY).await; }
    start(state, &source, automatic).await.map(|_| ())
}

/// Lets a run rest because its plugin can't be asked or doesn't answer, for at least this many seconds and longer each
/// time. It ends when that went on for days.
async fn rest(state: &State, key: &str, seconds: f64) -> Result<(), sqlx::Error> {
    let gone: Option<bool> = sqlx::query_scalar(
        "UPDATE better_runs SET missed_since=coalesce(missed_since,now()),rests_until=now()+interval '1 second'*greatest($2,least($3,extract(epoch FROM now()-coalesce(missed_since,now()))::float8)) \
         WHERE source=$1 RETURNING missed_since<now()-$4*interval '1 day'",
    ).bind(key).bind(seconds.min(86_400.0)).bind(REST_MOST).bind(GONE_DAYS).fetch_optional(&state.db).await?;
    if gone == Some(true) { end(&state.db, key, &format!("{} didn’t answer for {GONE_DAYS} days.", name_of(state, key).await)).await?; }
    Ok(())
}

/// Takes the songs still waiting in a plugin's run out of the line. Members' own picks stay; the song being worked on
/// ends. How many.
pub(super) async fn stop(db: &PgPool, key: &str) -> Result<u64, sqlx::Error> { end(db, key, "An administrator stopped this.").await }

async fn end(db: &PgPool, key: &str, why: &str) -> Result<u64, sqlx::Error> {
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE better_runs SET waits=0,missed_since=NULL,rests_until=NULL WHERE source=$1").bind(key).execute(&mut *tx).await?;
    let stopped = sqlx::query("UPDATE better_asks SET state='stopped',why=$2,at=now() WHERE server AND source=$1 AND state='waiting'").bind(key).bind(why).execute(&mut *tx).await?.rows_affected();
    tx.commit().await?;
    Ok(stopped)
}

/// How a plugin's run goes, while it goes. `paused` says why nothing moves: "storage" when the music drive is full,
/// "downloads" while members wait for a download, "turn" while another plugin's run has its songs, "plugin" while its
/// plugin can't be asked or doesn't answer, "listening" while every song left was played lately.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Run {
    /// Songs looked at, of all in line, also those still in another run: replaced ones, those it had nothing better for,
    /// and failures.
    pub done: i64,
    pub of: i64,
    pub replaced: i64,
    pub nothing: i64,
    pub failed: i64,
    pub automatic: bool,
    pub started_at: Option<DateTime<Utc>>,
    pub paused: Option<&'static str>,
}

/// The runs that go on, by plugin.
pub(super) async fn runs(state: &State) -> Result<HashMap<String, Run>, sqlx::Error> {
    let rows = sqlx::query(&format!(
        "SELECT r.source,r.automatic,r.started_at,r.waits,coalesce(r.rests_until>now(),false) AS rests,count(b.track_id) AS songs,count(*) FILTER (WHERE b.state='done') AS replaced, \
           count(*) FILTER (WHERE b.state='nothing') AS nothing,count(*) FILTER (WHERE b.state='failed') AS failed, \
           count(*) FILTER (WHERE b.state IN ('waiting','working') AND NOT {PLAYS_NOW}) AS free FROM better_runs r \
         LEFT JOIN (better_asks b JOIN tracks t ON t.id=b.track_id) ON b.server AND b.source=r.source AND b.asked_at>=r.started_at AND b.state<>'stopped' GROUP BY r.source",
    )).fetch_all(&state.db).await?;
    let paused = paused(state).await?;
    let mut runs = HashMap::new();
    for row in &rows {
        let (replaced, nothing, failed): (i64, i64, i64) = (row.try_get("replaced")?, row.try_get("nothing")?, row.try_get("failed")?);
        let (of, free): (i64, i64) = (row.try_get("songs")?, row.try_get("free")?);
        let (done, waits, rests) = (replaced + nothing + failed, i64::from(row.try_get::<i32, _>("waits")?), row.try_get::<bool, _>("rests")?);
        // Only those that go on.
        if done >= of + waits { continue; }
        // What holds everything up, or else only this one.
        let paused = paused.or(rests.then_some("plugin")).or((done >= of).then_some("turn")).or((free == 0).then_some("listening"));
        let of = of + waits;
        runs.insert(row.try_get("source")?, Run { done, of, replaced, nothing, failed, automatic: row.try_get("automatic")?, started_at: row.try_get("started_at")?, paused });
    }
    Ok(runs)
}

/// Why nothing is fetched now, if so: "storage" or "downloads".
pub(super) async fn paused(state: &State) -> Result<Option<&'static str>, sqlx::Error> {
    if storage_space(state).await.is_some_and(|space| space.full()) { return Ok(Some("storage")); }
    let busy: bool = sqlx::query_scalar(&format!("SELECT NOT ({NOBODY_WAITS})")).fetch_one(&state.db).await?;
    Ok(busy.then_some("downloads"))
}

// ---- Looking ---------------------------------------------------------------------------------------------------

/// What came of one look.
enum Came {
    /// With the reason, and the file's size before and after.
    Done(String, i64, i64),
    Nothing(String),
    Failed(String),
    /// The song is busy, or somebody listens to it: it comes again.
    Again,
    /// The plugin can't be asked or didn't answer, so whether it has the song isn't known. In a run it is asked again
    /// after at least so many seconds. `here`: it was asked.
    Away { why: String, here: bool, seconds: f64 },
}

async fn done(state: &State, asked: &Asked, came: Came) -> Result<(), sqlx::Error> {
    let db = &state.db;
    let write = async |state: &str, why: Option<String>, bytes: Option<(i64, i64)>, tries: i16| {
        sqlx::query("UPDATE better_asks SET state=$2,why=left($3,1000),old_bytes=$4,new_bytes=$5,tries=$6,at=now() WHERE track_id=$1 AND state='working'")
            .bind(asked.track).bind(state).bind(why).bind(bytes.map(|(old, _)| old)).bind(bytes.map(|(_, new)| new)).bind(tries).execute(db).await
    };
    if asked.server && !matches!(came, Came::Away { .. } | Came::Again) {
        sqlx::query("UPDATE better_runs SET missed_since=NULL,rests_until=NULL WHERE source=$1 AND missed_since IS NOT NULL").bind(&asked.source).execute(db).await?;
    }
    match came {
        Came::Done(why, old, new) => write("done", Some(why), Some((old, new)), 0).await?,
        Came::Nothing(why) => write("nothing", Some(why), None, 0).await?,
        Came::Failed(why) => write("failed", Some(why), None, 0).await?,
        Came::Again => write("waiting", None, None, asked.tries).await?,
        Came::Away { why, .. } if !asked.server => write("failed", Some(why), None, 0).await?,
        Came::Away { why, here, seconds } => {
            let tries = asked.tries + i16::from(here);
            if tries < ASKS { write("waiting", None, None, tries).await?; } else { write("failed", Some(why), None, tries).await?; }
            return rest(state, &asked.source, seconds).await;
        }
    };
    Ok(())
}

/// Fetches the version of the next song in line that is saved by now. Whether there was one.
#[cfg(test)]
pub(super) async fn one(state: &State) -> Result<bool, sqlx::Error> {
    for server in [false, true] {
        let Some(asked) = next(state, server).await? else { continue };
        let came = came_of(state, &asked).await;
        done(state, &asked, came).await?;
        return Ok(true);
    }
    Ok(false)
}

/// A request as the worker takes it: the plugin, and whether it belongs to a run or was picked by an administrator.
struct Asked { track: Uuid, source: String, server: bool, admin: bool, tries: i16 }

/// The next song in line, of a run (`server`) or of what people picked, taken to work on.
async fn next(state: &State, server: bool) -> Result<Option<Asked>, sqlx::Error> {
    if state.acquired_dir.is_none() { return Ok(None); }
    if storage_space(state).await.is_some_and(|space| space.full()) { return Ok(None); }
    // One left working, such as when what came of it couldn't be written down, begins again.
    sqlx::query(&format!("UPDATE better_asks SET state='waiting',at=now() WHERE state='working' AND at<now()-interval '{STUCK}'")).execute(&state.db).await?;
    // One whose saving failed waits no more.
    sqlx::query("UPDATE better_asks b SET state='nothing',why='This song couldn’t be saved, so there was nothing to replace.',at=now() FROM tracks t WHERE t.id=b.track_id AND b.state='waiting' AND t.stage='failed'")
        .execute(&state.db).await?;
    turn(state).await?;
    // A song that isn't saved yet waits until it is, one while another version of it is put in place, and one that
    // plays somewhere right now: its file would change under a listener; the next one comes meanwhile. So
    // does a run whose plugin doesn't answer. Picks of people wait for neither downloads nor listeners: see `swap`.
    let row = sqlx::query(&format!(
        "UPDATE better_asks b SET state='working',at=now() WHERE b.track_id=(SELECT b.track_id FROM better_asks b JOIN tracks t ON t.id=b.track_id \
           WHERE b.state='waiting' AND b.source IS NOT NULL AND t.stage='ready' AND t.file_path IS NOT NULL AND t.remote_at IS NULL AND b.server=$2 AND (NOT b.server OR {NOBODY_WAITS} AND NOT {PLAYS_NOW}) \
             AND NOT EXISTS (SELECT 1 FROM acquisition_jobs j WHERE j.track_id=t.id AND j.swap_source IS NOT NULL AND j.swap_error IS NULL) AND t.id::text<>ALL($1) \
             AND NOT (b.server AND EXISTS (SELECT 1 FROM better_runs r WHERE r.source=b.source AND r.rests_until>now())) \
           ORDER BY b.tries,b.place,b.asked_at,b.track_id LIMIT 1 FOR UPDATE OF b SKIP LOCKED) \
         RETURNING b.track_id,b.server,b.source,b.tries,coalesce((SELECT role='admin' FROM users u WHERE u.id=b.user_id),false) AS admin",
    )).bind(later::all_replacing()).bind(server).fetch_optional(&state.db).await?;
    let Some(row) = row else { return Ok(None) };
    Ok(Some(Asked { track: row.try_get("track_id")?, source: row.try_get("source")?, server: row.try_get("server")?, admin: row.try_get("admin")?, tries: row.try_get("tries")? }))
}

/// A song isn't left working when looking failed.
async fn came_of(state: &State, asked: &Asked) -> Came {
    let Some(folder) = &state.acquired_dir else { return Came::Again };
    look(state, folder, asked).await.unwrap_or_else(|reason| {
        eprintln!("A version of a song could not be fetched: {reason}");
        Came::Failed("Mint couldn’t get this version this time. Try again later.".to_owned())
    })
}

/// Works on one song and writes down what came of it. Gives how long a run pauses after it.
async fn finish(state: &State, asked: &Asked) -> Duration {
    let came = came_of(state, asked).await;
    let again = matches!(came, Came::Again);
    // It is back in line only after a moment, so that nothing goes round in circles.
    if again && !asked.server { tokio::time::sleep(PAUSE).await; }
    if let Err(reason) = done(state, asked, came).await { eprintln!("What came of a version of a song could not be written down: {reason}"); }
    if again { PAUSE } else { RUN_PAUSE }
}

/// A song's file, its size, the server's own file, and where it came from.
type File = (String, Option<i64>, Option<String>, Option<String>, Option<String>);

async fn look(state: &State, folder: &Folder, asked: &Asked) -> Result<Came, sqlx::Error> {
    let setup = Setup::read(&state.db).await?;
    let (path, bytes, existing, playing, worker): File = sqlx::query_as(&format!(
        "SELECT t.file_path,t.bytes,t.existing_file_path,{PLAYS_FROM},c.worker_id::text FROM tracks t LEFT JOIN song_choices c ON c.track_id=t.id WHERE t.id=$2",
    )).bind(downloader(state)).bind(asked.track).fetch_one(&state.db).await?;
    let nothing = |why: String| Ok(Came::Nothing(why));
    if existing.is_some() { return nothing("This song is from the server’s own music, which Mint never replaces.".into()); }
    let name = name_of(state, &asked.source).await;
    if playing.as_deref() == Some(asked.source.as_str()) && worker.is_none() { return nothing(format!("The version from {name} plays already.")); }
    let Some(wanted) = later::wanted(state, asked.track).await else { return Ok(Came::Failed("No plugin can be asked about this song.".into())) };
    if later::replacing(&wanted.track) { return Ok(Came::Again); }
    let seconds = wanted.song.duration_ms.unwrap_or_default() / 1000;
    let take = if asked.server { choose::Take::Better } else if asked.admin { choose::Take::Any } else { choose::Take::AsGood };
    // The file as it is now: what was written down of it may be out of date.
    let kept = match std::fs::File::open(&path) { Ok(file) => acquisition::inspect(file).await, Err(_) => None }.filter(|kept| choose::known(kept, seconds));
    // Only an administrator may replace a file whose quality can't be told: it may be better than anything.
    let kept = match (kept, take) {
        (Some(kept), _) => kept,
        (None, choose::Take::Any) => Quality::default(),
        (None, _) => return nothing("Mint couldn’t tell how good this copy is, so it kept it.".into()),
    };
    if take == choose::Take::Better && choose::at_best(&kept, seconds, setup.highest) { return nothing("This copy is already as good as this server keeps.".into()); }
    let sources: Vec<_> = ask::who(state, &wanted, &setup, true).await.into_iter().filter(|source| source.key == asked.source).collect();
    if sources.is_empty() { return Ok(Came::Away { why: format!("{name} can’t be asked right now, so Mint kept this copy. Try again later."), here: false, seconds: REST_AWAY }); }
    let (heard_now, pasts) = tokio::join!(ask::gather(state, &wanted, sources, LOOK), pasts(&state.db));
    // Only "no" says that it doesn't have the song. One that asks to be left alone says for how long.
    let unsure = heard_now.iter().any(|(_, heard)| !matches!(heard, Some(Heard::Yes(_) | Heard::No)));
    let seconds_alone = heard_now.iter().filter_map(|(_, heard)| match heard { Some(Heard::Later(wait)) => Some(wait.as_secs_f64()), _ => None }).fold(REST, f64::max);
    let away = || Ok(Came::Away { why: format!("{name} didn’t answer, so Mint kept this copy. Try again later."), here: true, seconds: seconds_alone });
    let (offers, answers) = heard(&wanted, &pasts, heard_now);
    if offers.is_empty() && unsure { return away(); }
    if offers.is_empty() { return nothing(format!("{name} doesn’t have this song, so Mint kept this copy.")); }
    let fits = |offer: &choose::Offer| {
        let level = offer.proven().0;
        !offer.caught() && choose::allowed(offer.level(), setup.highest) && match take {
            choose::Take::Better => beats(&kept, seconds, level, true),
            choose::Take::AsGood => beats(&kept, seconds, level, false),
            choose::Take::Any => true,
        }
    };
    let mut order: Vec<usize> = (0..offers.len()).filter(|&at| fits(&offers[at])).collect();
    if order.is_empty() && unsure { return away(); }
    if order.is_empty() {
        return nothing(match offers.iter().find(|offer| offer.caught()) {
            Some(offer) => format!("{name} says {}, but its files weren’t, so Mint kept this copy.", plain(choose::level(&offer.quality, offer.seconds))),
            None if offers.iter().all(|offer| !choose::allowed(offer.level(), setup.highest)) => format!("{name}’s copy is above this server’s highest quality, so Mint kept this one."),
            None => format!("{name}’s copy isn’t as good as the one that plays, so Mint kept it."),
        });
    }
    order.sort_by_key(|&at| (std::cmp::Reverse(offers[at].proven()), offers[at].volunteer.is_some(), offers[at].past.start_ms.unwrap_or(u32::MAX), at));
    let old_bytes = bytes.or_else(|| std::fs::metadata(&path).ok().map(|meta| meta.len() as i64)).unwrap_or_default();
    let (mut worse, mut failed) = (None, None::<String>);
    for at in order.into_iter().take(TRIES) {
        let reason = choose::best_reason(&offers[at], if asked.server { "Used for every song it may improve" } else { "Picked in Versions" });
        match swap(state, folder, &wanted, &path, &offers, &answers, at, take, setup.highest, &reason).await? {
            Swap::Replaced(new) => return Ok(Came::Done(reason, old_bytes, new)),
            Swap::Worse => { worse.get_or_insert_with(|| offers[at].label()); }
            Swap::Failed(reason) => { failed.get_or_insert(reason); }
            Swap::Busy | Swap::Listened => return Ok(Came::Again),
        }
    }
    Ok(match worse {
        Some(label) => Came::Nothing(format!("The copy from {label} wasn’t really as good once it arrived, so Mint kept this one.")),
        None => Came::Failed(format!("The copy from {name} didn’t arrive, so Mint kept this one. {}", failed.map(|reason| reason.chars().take(200).collect::<String>()).filter(|reason| !reason.trim().is_empty()).unwrap_or_else(|| "Try again later.".into()))),
    })
}

/// Whether a version of this level is as good as the kept file, or (`better`) better. A copy remade from a compressed
/// one gives way only to a lossless one, and one whose quality can't be told to none.
pub(super) fn beats(kept: &Quality, seconds: i32, level: choose::Level, better: bool) -> bool {
    match choose::level(kept, seconds) {
        choose::Level::Unknown if choose::known(kept, seconds) => level >= choose::Level::Lossless,
        choose::Level::Unknown => false,
        old if better => level > old,
        old => level >= old,
    }
}

/// A level in plain words, as the apps say it.
pub(super) fn plain(level: choose::Level) -> &'static str {
    match level {
        choose::Level::Studio => "studio quality",
        choose::Level::Lossless => "lossless",
        choose::Level::VeryGood => "high quality",
        choose::Level::Good | choose::Level::Basic => "standard quality",
        choose::Level::Unknown => "an unknown quality",
    }
}

// ---- Members' picks --------------------------------------------------------------------------------------------

/// The songs of an album that are in Mint, as this member may see them. None for an album that isn't known.
pub(super) async fn album(state: &State, user: Uuid, kind: &str, id: &str) -> Option<Vec<Uuid>> {
    match kind {
        "plugin" => plugins::album_tracks(state, user, id).await,
        "catalog" if plugins::album_id(id) => plugins::album_tracks(state, user, id).await,
        "catalog" if catalog_pages::valid_album_browse_id(id) => {
            let origin = browser_catalog_search::catalog_origin()?;
            let album = timeout(Duration::from_secs(12), catalog_pages::query_album(origin, id)).await.ok()?.ok()?;
            let view = serde_json::to_value(catalog_pages::album_view(&state.db, user, album).await.ok()?).ok()?;
            Some(view["tracks"].as_array()?.iter().filter_map(|track| track["library"]["trackId"].as_str()?.parse().ok()).collect())
        }
        "library" => {
            let (Some(artist), Some(album)) = catalog::scope("album", Some(id))? else { return None };
            // As the album's page groups them, with the songs where others are credited too.
            sqlx::query_scalar(&format!(
                "SELECT t.id FROM tracks t WHERE (t.artist=$2 OR {}={}) AND coalesce(t.album,'')=$3 AND {} ORDER BY t.id LIMIT 500",
                playback_queue::album_artist("t.artist"), playback_queue::album_artist("$2::text"), local_track::upload_access("$1"),
            ))
                .bind(user).bind(artist).bind(album).fetch_all(&state.db).await.ok()
        }
        _ => None,
    }
}

/// Puts the songs in line for a plugin, as one person's pick. None when that would be more than a member may pick
/// today; administrators have no limit. A song that waits in a run moves to the front, as the person's; one being
/// worked on stays as it is. How many came in line: only those count for the day.
pub(super) async fn pick(db: &PgPool, user: Uuid, source: &str, songs: &[Uuid]) -> Result<Option<u64>, sqlx::Error> {
    let mut tx = db.begin().await?;
    let admin: bool = sqlx::query_scalar("SELECT role='admin' FROM users WHERE id=$1").bind(user).fetch_one(&mut *tx).await?;
    let queued = sqlx::query(
        "INSERT INTO better_asks AS b(track_id,user_id,source) SELECT DISTINCT track,$2::uuid,$3::text FROM unnest($1::uuid[]) AS l(track) ORDER BY track \
         ON CONFLICT (track_id) DO UPDATE SET user_id=excluded.user_id,source=excluded.source,server=false,place=0,tries=0,state='waiting',why=NULL,old_bytes=NULL,new_bytes=NULL,asked_at=now(),at=now() \
         WHERE b.state<>'working'",
    ).bind(songs).bind(user).bind(source).execute(&mut *tx).await?.rows_affected();
    let today: i32 = sqlx::query_scalar(
        "INSERT INTO better_days AS d(user_id,day,songs) VALUES($1,current_date,$2) ON CONFLICT (user_id,day) DO UPDATE SET songs=d.songs+excluded.songs RETURNING songs",
    ).bind(user).bind(queued as i32).fetch_one(&mut *tx).await?;
    if !admin && i64::from(today) > DAILY { return Ok(None); }
    tx.commit().await?;
    picked().notify_one();
    Ok(Some(queued))
}
