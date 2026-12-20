//! Replaces a kept song by a better copy of the same recording, in the background: one at a time, while nobody waits for a
//! download or listens to the song, at most monthly and a few times in all, and only on a server that uses better copies by
//! itself (`WhenAdded::Auto`): otherwise only the songs that somebody picks are replaced. While a plugin is used for every song it may
//! improve (a run of `better`), this rests, as that does more. `swap` is what both use to put a copy in place of another.
use super::*;

const PAUSE: Duration = Duration::from_secs(60);
/// How long a copy that is here waits for its song to stop.
const PATIENCE: Duration = Duration::from_secs(3600);
/// Nobody waits, so slow sources get the time too.
const LOOK: Duration = Duration::from_secs(10);

pub(super) async fn run(state: State) {
    loop {
        tokio::time::sleep(PAUSE).await;
        if storage_space(&state).await.is_some_and(|space| space.full()) { continue; }
        if let Err(reason) = one(&state).await { eprintln!("A better copy of a song could not be looked for: {reason}"); }
    }
}

struct Song { path: String, source: String, worker: Option<String>, quality: Quality, wanted: Wanted }

/// The next song that is due. Its next turn is in a month, whatever comes of this one.
async fn due(state: &State) -> Result<Option<Song>, sqlx::Error> {
    // A song somebody asked the best copy of is `better`'s.
    let row = sqlx::query(&format!(
        "UPDATE song_choices c SET look_again_at=now()+$1*interval '1 day' FROM tracks t WHERE t.id=c.track_id AND c.track_id=(SELECT c.track_id FROM song_choices c JOIN tracks t ON t.id=c.track_id \
           LEFT JOIN acquisition_jobs j ON j.track_id=t.id \
           WHERE c.look_again_at<=now() AND c.replaced<$2 AND c.quality IS NOT NULL AND t.stage='ready' AND t.file_path IS NOT NULL AND t.existing_file_path IS NULL AND t.remote_at IS NULL \
             AND (t.source='cobalt' AND j.state='complete' OR t.catalog_song_key LIKE 'plugin:%') AND (j.swap_source IS NULL OR j.swap_error IS NOT NULL) \
             AND {NOBODY_WAITS} AND NOT {PLAYED_LATELY} \
             AND NOT EXISTS (SELECT 1 FROM better_asks b WHERE b.track_id=t.id AND b.state IN ('waiting','working')) \
           ORDER BY c.look_again_at,c.track_id LIMIT 1 FOR UPDATE OF c SKIP LOCKED) \
         RETURNING t.id,t.file_path,t.title,t.artist,t.album,t.duration_sec,t.explicit,t.youtube_video_id,t.catalog_song_key,c.source,c.worker_id::text AS worker,c.quality",
    )).bind(LATELY).bind(MOST_REPLACED).fetch_optional(&state.db).await?;
    let Some(row) = row else { return Ok(None) };
    let track: Uuid = row.try_get("id")?;
    let Some(wanted) = wanted(state, track).await else { return Ok(None) };
    Ok(Some(Song { path: row.try_get("file_path")?, source: row.try_get("source")?, worker: row.try_get("worker")?, quality: serde_json::from_value(row.try_get("quality")?).unwrap_or_default(), wanted }))
}

/// A song in Mint as something to ask sources for. One whose plugin is off or gone can still be asked of the others, by
/// its title, artist and length as Mint knows them. None for a song that isn't from any source.
pub(super) async fn wanted(state: &State, track: Uuid) -> Option<Wanted> {
    if let Some((.., wanted)) = plugins::supply::wanted(state, track).await { return Some(wanted); }
    let row = sqlx::query(
        // Unknown, it stays clean for a member who wants only clean songs.
        "SELECT t.title,t.artist,t.album,t.duration_sec,coalesce(t.explicit,CASE WHEN EXISTS(SELECT 1 FROM user_tracks m JOIN users u ON u.id=m.user_id WHERE m.track_id=t.id AND u.clean_only) THEN false END) AS explicit, \
           t.catalog_song_key LIKE 'plugin:%' AS described,t.youtube_video_id,p.key,i.item_id \
         FROM tracks t LEFT JOIN plugin_items i ON t.catalog_song_key LIKE 'plugin:%' AND i.id=substring(t.catalog_song_key from 8) LEFT JOIN plugins p ON p.id=i.plugin_id \
         WHERE t.id=$1 AND (t.source='cobalt' AND t.youtube_video_id IS NOT NULL OR t.catalog_song_key LIKE 'plugin:%')",
    ).bind(track).fetch_optional(&state.db).await.ok()??;
    let artists = acquisition::import_resolution::credited(&row.try_get::<String, _>("artist").ok()?);
    let seconds = row.try_get::<Option<i32>, _>("duration_sec").ok()?;
    let song = acquisition::import_resolution::ImportMetadata { title: row.try_get("title").ok()?, artists, album: row.try_get("album").ok()?, duration_ms: seconds.and_then(|seconds| seconds.checked_mul(1000)), isrc: None };
    let (source, item): (Option<String>, Option<String>) = match row.try_get::<Option<bool>, _>("described").ok()? {
        Some(true) => (row.try_get("key").ok()?, row.try_get("item_id").ok()?),
        _ => (downloader(state), row.try_get("youtube_video_id").ok()?),
    };
    // Nobody is called nothing, so a song whose plugin is gone is asked of everybody alike.
    Some(Wanted { track: track.to_string(), source: source.unwrap_or_default(), item: item.unwrap_or_default(), quality: Quality::default(), song, explicit: row.try_get("explicit").ok()? })
}

/// Looks for a better copy of one song. Whether it was replaced.
pub(super) async fn one(state: &State) -> Result<bool, sqlx::Error> {
    let (setup, Some(folder)) = (Setup::read(&state.db).await?, &state.acquired_dir) else { return Ok(false) };
    if setup.when_added != better::WhenAdded::Auto { return Ok(false); }
    let running: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM better_asks b JOIN better_runs r ON r.source=b.source WHERE b.server AND b.state IN ('waiting','working') AND (r.rests_until IS NULL OR r.rests_until<now()))").fetch_one(&state.db).await?;
    if running { return Ok(false); }
    // Nobody is asked about a song that can't get better; it comes again in a month, in case the limit changed.
    let song = loop {
        let Some(song) = due(state).await? else { return Ok(false) };
        if !choose::at_best(&song.quality, song.wanted.song.duration_ms.unwrap_or_default() / 1000, setup.highest) { break song; }
    };
    let Song { path, source, worker, quality, wanted } = &song;
    let mut sources = ask::who(state, wanted, &setup, true).await;
    // The file is already what this one had.
    sources.retain(|other| other.key != *source || other.worker() != worker.as_deref());
    if sources.is_empty() { return Ok(false); }
    let seconds = wanted.song.duration_ms.unwrap_or_default() / 1000;
    let (asked, pasts) = tokio::join!(ask::gather(state, wanted, sources, LOOK), pasts(&state.db));
    let (offers, answers) = heard(wanted, &pasts, asked);
    let rules = Rules { mode: Mode::Best, highest: setup.highest, order: setup.order.clone() };
    let Some(choice) = choose::choose(&offers, &rules) else { return Ok(false) };
    for at in choice.order.into_iter().take(2) {
        let offer = &offers[at];
        if !offer.past.honest() || !choose::replaces(quality, &offer.quality, seconds, setup.highest) { continue; }
        let reason = format!("{} had a better copy than the first one, so it took its place.", offer.name);
        match swap(state, folder, wanted, path, &offers, &answers, at, choose::Take::Better, setup.highest, &reason).await? {
            Swap::Replaced(_) => return Ok(true),
            Swap::Listened => {
                sqlx::query("UPDATE song_choices SET look_again_at=now()+interval '3 hours' WHERE track_id=$1::uuid").bind(&wanted.track).execute(&state.db).await?;
                return Ok(false);
            }
            _ => {}
        }
    }
    Ok(false)
}

/// How taking one offer in place of the kept file went.
pub(super) enum Swap {
    /// With the new file's size.
    Replaced(i64),
    /// What came wasn't what it was taken for after all, or the kept file couldn't be looked at, and the kept file stays.
    Worse,
    /// With the reason, in words for people.
    Failed(String),
    /// Another copy of the song is being put in place right now; nothing was fetched.
    Busy,
    /// Somebody began to listen to the song meanwhile, so the kept file stays for now.
    Listened,
}

/// The songs whose file is being replaced right now, so that two never work on the same.
fn busy() -> std::sync::MutexGuard<'static, HashSet<String>> {
    static BUSY: Once<std::sync::Mutex<HashSet<String>>> = Once::new();
    BUSY.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The songs whose file is being replaced right now.
pub(super) fn all_replacing() -> Vec<String> { busy().iter().cloned().collect() }

/// Whether a song's file is being replaced right now.
pub(super) fn replacing(track: &str) -> bool { busy().contains(track) }

struct Claim(String);

impl Claim {
    fn new(track: &str) -> Option<Self> { busy().insert(track.to_owned()).then(|| Self(track.to_owned())) }
}

/// As if another copy of the song were being put in place, until it is dropped.
#[cfg(test)]
pub(super) fn hold(track: &str) -> impl Drop { Claim::new(track).expect("nobody else works on it") }

impl Drop for Claim {
    fn drop(&mut self) { busy().remove(&self.0); }
}

/// Fetches an offer and puts it in place of the kept file at `path` if it really is what `take` wants, with the figures
/// and `reason` written down. Both files are looked at here, as what was written down of the kept one may be out of date.
///
/// Nothing is lost if Mint stops at any step: the new file is saved under a new name first, the song moves to it in one
/// transaction only if it still plays from `path`, and the old file is deleted last, only when it is in Mint's folder of
/// downloads and nothing else plays from it. A file left behind by a stop is only taking room until the music folder
/// is next checked.
#[allow(clippy::too_many_arguments)]
pub(super) async fn swap(state: &State, folder: &Folder, wanted: &Wanted, path: &str, offers: &[choose::Offer], answers: &[Answer], at: usize, take: choose::Take, highest: Highest, reason: &str) -> Result<Swap, sqlx::Error> {
    let (offer, track, seconds) = (&offers[at], wanted.track.as_str(), wanted.song.duration_ms.unwrap_or_default() / 1000);
    let Some(_claim) = Claim::new(track) else { return Ok(Swap::Busy) };
    let outcome = Outcome { track, plan: None, at: Some(at), source: &offer.source, worker: offer.volunteer.as_deref(), start_ms: 0, fetch_ms: 0, saved: None, picked: false };
    let supplied = match download(state, wanted, offer, Arc::new(|_| {})).await {
        Ok(supplied) => supplied,
        Err(reason) => {
            tried(&state.db, &outcome, None).await;
            return Ok(Swap::Failed(reason));
        }
    };
    let outcome = Outcome { start_ms: supplied.start_ms, fetch_ms: supplied.fetch_ms, ..outcome };
    let new = match acquisition::keep(folder, supplied.file, supplied.bytes, track, &Uuid::new_v4().to_string(), &wanted.song.title, seconds).await {
        Ok(new) => new,
        Err(reason) => {
            tried(&state.db, &outcome, None).await;
            return Ok(Swap::Failed(reason.to_string()));
        }
    };
    tried(&state.db, &Outcome { saved: Some((&new.quality, new.seconds)), ..outcome }, Some(&offer.said())).await;
    // What arrived counts, not only what was announced, next to the file that is there now. One that can't be looked at
    // stays, unless an administrator picked any copy.
    let kept = match std::fs::File::open(path) { Ok(file) => acquisition::inspect(file).await, Err(_) => None };
    if !kept.or((take == choose::Take::Any).then(Quality::default)).is_some_and(|kept| choose::takes(take, &kept, &new.quality, &offer.said(), seconds, highest)) {
        let _ = std::fs::remove_file(&new.path);
        return Ok(Swap::Worse);
    }
    // It is here. What somebody asked for takes its place the moment the song stops; what the server looks for itself
    // comes another time.
    let patient = tokio::time::Instant::now() + PATIENCE;
    let listened = loop {
        let listened = sqlx::query_scalar::<_, bool>(&format!("SELECT {PLAYS_NOW} FROM tracks t WHERE t.id=$1::uuid")).bind(track).fetch_optional(&state.db).await;
        if !matches!(listened, Ok(Some(true))) || take == choose::Take::Better || tokio::time::Instant::now() >= patient { break listened; }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    if !matches!(listened, Ok(Some(false))) {
        let _ = std::fs::remove_file(&new.path);
        return listened.map(|_| Swap::Listened);
    }
    let Ok(moved) = acquisition::replace_file(&state.db, track, path, &new).await else {
        // Unless the song plays from it after all, as when only the answer to the commit was lost.
        if used(&state.db, &new.path).await.is_ok_and(|used| !used) { let _ = std::fs::remove_file(&new.path); }
        return Err(sqlx::Error::WorkerCrashed);
    };
    if !moved {
        let _ = std::fs::remove_file(&new.path);
        return Ok(Swap::Failed("The song changed meanwhile.".into()));
    }
    if Folder::new(path).parent() == Some(folder) && !used(&state.db, path).await.unwrap_or(true) { let _ = std::fs::remove_file(path); }
    plugins::supply::sent(state, track, &offer.source, offer.volunteer.as_deref(), &offer.name, Some(&offer.item), offer.source == wanted.source && offer.volunteer.is_none()).await;
    let offers: Vec<Value> = answers.iter().enumerate().map(|(one, answer)| view(answer, one == at)).collect();
    // Any copy that an administrator picked is final: a smaller one isn't a mistake to put right. The file is in place
    // whatever comes of the note.
    let noted = sqlx::query(
        "INSERT INTO song_choices AS c(track_id,source,worker_id,mode,reason,offers,quality,replaced) VALUES($1::uuid,$2,(SELECT id FROM workers WHERE id=$3::uuid),'best',left($4,1000),$5,$6,CASE WHEN $8 THEN $7 ELSE 1 END) \
         ON CONFLICT (track_id) DO UPDATE SET source=excluded.source,worker_id=excluded.worker_id,reason=excluded.reason,offers=excluded.offers,quality=excluded.quality,chosen_at=now(),replaced=CASE WHEN $8 THEN greatest(c.replaced+1,$7) ELSE c.replaced+1 END, \
         look_again_at=CASE WHEN $8 OR c.replaced+1>=$7 THEN NULL ELSE c.look_again_at END",
    ).bind(track).bind(&offer.source).bind(&offer.volunteer).bind(reason).bind(Value::Array(offers)).bind(json!(new.quality)).bind(MOST_REPLACED).bind(take == choose::Take::Any).execute(&state.db).await;
    if let Err(reason) = noted { eprintln!("A replaced song’s new copy could not be noted: {reason}"); }
    Ok(Swap::Replaced(new.bytes))
}

/// Whether a song or video still plays from a file.
async fn used(db: &PgPool, path: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tracks WHERE file_path=$1 OR existing_file_path=$1) OR EXISTS(SELECT 1 FROM music_videos WHERE file_path=$1)").bind(path).fetch_one(db).await
}
