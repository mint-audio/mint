//! Mint Wrapped: a yearly listening recap built from each member's history.
//!
//! Listening from January 1 through November 15 is summarised starting November 16 so every report
//! is ready by December 2, when the recap (and its "Top Songs" playlist) is delivered. The yearly
//! run happens on its own unless an administrator turns it off; administrators can also build and
//! deliver on demand, optionally over a custom window for testing.
//!
//! Someone who started too late for that window gets theirs from everything they played this year,
//! as soon as there is enough of it.
//!
//! "Your listening" shows the same report for this month, last month or this year, worked out when asked.
use super::browser_utilities::{bounded_json, same_origin};
use super::*;
use chrono::{DateTime, Datelike, Duration as Span, NaiveDate, TimeZone, Utc};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

const MIN_PLAYS: i64 = 10;
/// What a late start needs: a report is only made once, so it waits for something worth telling.
const LATE_PLAYS: i64 = 25;
const PLAYLIST_SIZE: i64 = 50;
const FIRST_TICK: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(3600);
const PLAYED: &str = "h.user_id=$1 AND h.created_at>=$2 AND h.created_at<$3 AND (h.completed OR h.listened_ms>=30000)";
static RUNNING: AtomicBool = AtomicBool::new(false);

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route("/api/wrapped", get(member_wrapped))
        .route("/api/music/recap", get(recap))
        .route("/api/music/recap/artist", get(artist_plays))
        .route("/api/admin/wrapped", get(admin_overview))
        .route("/api/admin/wrapped/settings", axum::routing::post(admin_settings))
        .route("/api/admin/wrapped/run", axum::routing::post(admin_run))
}

#[derive(Clone, Copy, PartialEq)]
struct Window {
    year: i32,
    from: NaiveDate,
    through: NaiveDate,
}

fn day(year: i32, month: u32, date: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, date).expect("valid calendar date")
}

fn midnight(date: NaiveDate) -> DateTime<Utc> {
    Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight"))
}

impl Window {
    fn standard(year: i32) -> Self {
        Self { year, from: day(year, 1, 1), through: day(year, 11, 15) }
    }
    /// The whole year, as far as it has come.
    fn late(year: i32, today: NaiveDate) -> Self {
        Self { year, from: day(year, 1, 1), through: today.min(day(year, 12, 31)) }
    }
    fn span(&self) -> Value {
        json!({"from": self.from, "through": self.through})
    }
    fn start(&self) -> DateTime<Utc> {
        midnight(self.from)
    }
    fn end(&self) -> DateTime<Utc> {
        midnight(self.through) + Span::days(1)
    }
}

fn build_on(year: i32) -> DateTime<Utc> {
    midnight(day(year, 11, 16))
}

fn deliver_on(year: i32) -> DateTime<Utc> {
    midnight(day(year, 12, 2))
}

/// Releases the single-run guard even if a run panics.
struct RunGuard;

impl RunGuard {
    fn acquire() -> Option<Self> {
        (!RUNNING.swap(true, Ordering::SeqCst)).then_some(Self)
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

pub(super) fn spawn(state: State) {
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_TICK).await;
        loop {
            let _ = tick(&state).await;
            tokio::time::sleep(TICK).await;
        }
    });
}

async fn auto_enabled(state: &State) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT auto_enabled FROM wrapped_settings WHERE singleton")
        .fetch_one(&state.db)
        .await
}

async fn note(state: &State, text: &str) {
    let _ = sqlx::query("UPDATE wrapped_settings SET last_run_at=now(), last_run_note=$1 WHERE singleton")
        .bind(text)
        .execute(&state.db)
        .await;
}

/// The yearly schedule: build from November 16, deliver from December 2.
async fn tick(state: &State) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    let year = now.year();
    if now < build_on(year) || !auto_enabled(state).await? {
        return Ok(());
    }
    let Some(_guard) = RunGuard::acquire() else {
        return Ok(());
    };
    let window = Window::standard(year);
    let built = build_all(state, window, false).await?;
    let delivered = if now >= deliver_on(year) { deliver(state, year).await? } else { 0 };
    if built > 0 || delivered > 0 {
        note(state, &format!("Automatic run: built {built}, delivered {delivered}.")).await;
    }
    Ok(())
}

async fn minutes_by_member(state: &State, window: Window) -> Result<HashMap<Uuid, i64>, sqlx::Error> {
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT h.user_id, sum(h.listened_ms)::bigint FROM music_history h
         WHERE h.created_at>=$1 AND h.created_at<$2 AND (h.completed OR h.listened_ms>=30000)
         GROUP BY 1",
    )
    .bind(window.start())
    .bind(window.end())
    .fetch_all(&state.db)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Where a member stands by time listened, and among how many.
fn rank(totals: &HashMap<Uuid, i64>, user: Uuid) -> Option<(i64, i64)> {
    let mine = totals.get(&user)?;
    Some((totals.values().filter(|other| *other > mine).count() as i64 + 1, totals.len() as i64))
}

/// Builds reports for active members; delivered reports are never touched, and a member without enough listening is
/// looked at again every time. Returns how many have something to show.
async fn build_all(state: &State, window: Window, replace: bool) -> Result<usize, sqlx::Error> {
    let members: Vec<Uuid> = sqlx::query_scalar(
        "SELECT u.id FROM users u WHERE u.status='active' AND NOT EXISTS (
           SELECT 1 FROM wrapped_reports r WHERE r.user_id=u.id AND r.year=$1
             AND (($2 = false AND r.status='ready') OR r.delivered_at IS NOT NULL))",
    )
    .bind(window.year)
    .bind(replace)
    .fetch_all(&state.db)
    .await?;
    let totals = minutes_by_member(state, window).await?;
    let now = Utc::now();
    let late = (window == Window::standard(window.year) && now >= deliver_on(window.year))
        .then(|| Window::late(window.year, now.date_naive()));
    let late_totals = match late {
        Some(late) => minutes_by_member(state, late).await?,
        None => HashMap::new(),
    };
    let mut built = 0;
    for user in members {
        let late = late.map(|late| (late, rank(&late_totals, user)));
        // One member's report must not hold up the others'.
        if matches!(build_member(state, user, window, rank(&totals, user), late).await, Ok(true)) {
            built += 1;
        }
    }
    Ok(built)
}

fn longest_streak(days: &[NaiveDate]) -> i64 {
    let (mut best, mut run, mut previous) = (0, 0, None::<NaiveDate>);
    for date in days {
        run = if previous.is_some_and(|last| last + Span::days(1) == *date) { run + 1 } else { 1 };
        best = best.max(run);
        previous = Some(*date);
    }
    best
}

async fn build_member(
    state: &State,
    user: Uuid,
    window: Window,
    rank: Option<(i64, i64)>,
    late: Option<(Window, Option<(i64, i64)>)>,
) -> Result<bool, sqlx::Error> {
    let mut made = report(state, user, window, rank, MIN_PLAYS).await?;
    if let (None, Some((late, rank))) = (&made, late) {
        made = report(state, user, late, rank, LATE_PLAYS).await?;
        // Theirs begins when they did.
        if let Some((data, _)) = &mut made {
            if let Some(began) = data["firstPlay"]["at"].as_str().and_then(|at| at.get(..10)).map(str::to_owned) {
                data["window"]["from"] = json!(began);
            }
        }
    }
    match made {
        Some((data, songs)) => {
            let ids: Vec<Uuid> = songs.iter().map(|(id, _)| *id).collect();
            store(state, user, window.year, "ready", data, &ids).await?;
            Ok(true)
        }
        None => {
            let data = json!({"year": window.year, "window": window.span()});
            store(state, user, window.year, "empty", data, &[]).await?;
            Ok(false)
        }
    }
}

/// How a member listened, and their top songs with how often each was played. `None` below `least` plays.
/// Songs and artists kept out of recommendations, and songs the member may not hear, count as listening but not as favourites.
async fn report(
    state: &State,
    user: Uuid,
    window: Window,
    rank: Option<(i64, i64)>,
    least: i64,
) -> Result<Option<(Value, Vec<(Uuid, i64)>)>, sqlx::Error> {
    let (from, to) = (window.start(), window.end());
    let (plays, ms, tracks, artists): (i64, i64, i64, i64) = sqlx::query_as(&format!(
        "SELECT count(*), coalesce(sum(h.listened_ms),0)::bigint, count(DISTINCT h.track_id), count(DISTINCT lower(t.artist))
         FROM music_history h JOIN tracks t ON t.id=h.track_id WHERE {PLAYED}"
    ))
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_one(&state.db)
    .await?;
    if plays < least {
        return Ok(None);
    }
    let liked = format!("{} AND {}", taste::allowed("=$1"), local_track::clean_access("=$1"));
    let lead = playback_queue::album_artist("t.artist");
    let songs: Vec<(Uuid, String, String, Option<String>, i64, i64)> = sqlx::query_as(&format!(
        "SELECT t.id, t.title, t.artist, t.album, count(*), sum(h.listened_ms)::bigint
         FROM music_history h JOIN tracks t ON t.id=h.track_id WHERE {PLAYED} AND {liked}
         GROUP BY t.id ORDER BY 5 DESC, 6 DESC, t.title, t.id LIMIT {PLAYLIST_SIZE}"
    ))
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_all(&state.db)
    .await?;
    let top_artists: Vec<(String, i64, i64, Uuid)> = sqlx::query_as(&format!(
        "SELECT {lead}, count(*), sum(h.listened_ms)::bigint, (array_agg(h.track_id ORDER BY h.listened_ms DESC))[1]
         FROM music_history h JOIN tracks t ON t.id=h.track_id WHERE {PLAYED} AND {liked}
         GROUP BY 1 ORDER BY 2 DESC, 3 DESC, 1 LIMIT 5"
    ))
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_all(&state.db)
    .await?;
    let top_albums: Vec<(String, String, i64, Uuid)> = sqlx::query_as(&format!(
        "SELECT t.album, {lead}, count(*), (array_agg(h.track_id ORDER BY h.listened_ms DESC))[1]
         FROM music_history h JOIN tracks t ON t.id=h.track_id WHERE {PLAYED} AND {liked} AND coalesce(t.album,'')<>''
         GROUP BY 1, 2 ORDER BY 3 DESC, t.album LIMIT 5"
    ))
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_all(&state.db)
    .await?;
    let hour_rows: Vec<(i32, i64)> = sqlx::query_as(&format!(
        "SELECT extract(hour FROM h.created_at AT TIME ZONE 'UTC')::int, sum(h.listened_ms)::bigint
         FROM music_history h JOIN tracks t ON t.id=h.track_id WHERE {PLAYED} GROUP BY 1"
    ))
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_all(&state.db)
    .await?;
    let mut hours = [0i64; 24];
    for (hour, listened) in hour_rows {
        if let Some(slot) = usize::try_from(hour).ok().and_then(|hour| hours.get_mut(hour)) {
            *slot = listened / 60_000;
        }
    }
    let day_rows: Vec<(NaiveDate, i64)> = sqlx::query_as(&format!(
        "SELECT (h.created_at AT TIME ZONE 'UTC')::date, sum(h.listened_ms)::bigint
         FROM music_history h JOIN tracks t ON t.id=h.track_id WHERE {PLAYED} GROUP BY 1 ORDER BY 1"
    ))
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_all(&state.db)
    .await?;
    let dates: Vec<NaiveDate> = day_rows.iter().map(|(date, _)| *date).collect();
    let busiest = day_rows.iter().max_by_key(|(date, listened)| (*listened, std::cmp::Reverse(*date)));
    let mut months = [0i64; 12];
    for (date, listened) in &day_rows {
        months[date.month0() as usize] += listened;
    }
    let top_month = months
        .iter()
        .enumerate()
        .max_by_key(|(index, listened)| (**listened, std::cmp::Reverse(*index)))
        .map(|(index, listened)| json!({"month": index + 1, "minutes": listened / 60_000}));
    let new_artists: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT lower(t.artist) FROM music_history h JOIN tracks t ON t.id=h.track_id
           WHERE h.user_id=$1 AND h.created_at<$3 AND (h.completed OR h.listened_ms>=30000)
           GROUP BY 1 HAVING min(h.created_at)>=$2) fresh",
    )
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_one(&state.db)
    .await?;
    let had_history: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM music_history WHERE user_id=$1 AND created_at<$2)")
        .bind(user)
        .bind(from)
        .fetch_one(&state.db)
        .await?;
    let first: Option<(Uuid, String, String, DateTime<Utc>)> = sqlx::query_as(&format!(
        "SELECT t.id, t.title, t.artist, h.created_at
         FROM music_history h JOIN tracks t ON t.id=h.track_id WHERE {PLAYED} ORDER BY h.created_at, h.id LIMIT 1"
    ))
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_optional(&state.db)
    .await?;

    let data = json!({
        "version": 1,
        "year": window.year,
        "window": window.span(),
        "minutes": ms / 60_000,
        "plays": plays,
        "tracks": tracks,
        "artists": artists,
        "topSongs": songs.iter().take(5).map(|(id, title, artist, album, count, listened)| json!({
            "trackId": id, "title": title, "artist": artist, "album": album, "plays": count, "minutes": listened / 60_000,
        })).collect::<Vec<_>>(),
        "topArtists": top_artists.iter().map(|(name, count, listened, track)| json!({
            "id": catalog::artist_id(name), "name": name, "plays": count, "minutes": listened / 60_000, "trackId": track,
        })).collect::<Vec<_>>(),
        "topAlbums": top_albums.iter().map(|(title, artist, count, track)| json!({
            "title": title, "artist": artist, "plays": count, "trackId": track,
        })).collect::<Vec<_>>(),
        "hours": hours,
        "busiestDay": busiest.map(|(date, listened)| json!({"date": date, "minutes": listened / 60_000})),
        "topMonth": top_month,
        "activeDays": dates.len(),
        "streak": longest_streak(&dates),
        "newArtists": new_artists,
        "hadHistoryBefore": had_history,
        "firstPlay": first.map(|(id, title, artist, at)| json!({"trackId": id, "title": title, "artist": artist, "at": at})),
        "listenerRank": rank.map(|(position, listeners)| json!({"rank": position, "listeners": listeners})),
    });
    Ok(Some((data, songs.iter().map(|song| (song.0, song.4)).collect())))
}

async fn store(
    state: &State,
    user: Uuid,
    year: i32,
    status: &str,
    data: Value,
    playlist: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO wrapped_reports(user_id,year,status,data,playlist_track_ids) VALUES($1,$2,$3,$4,$5)
         ON CONFLICT (user_id,year) DO UPDATE SET status=EXCLUDED.status, data=EXCLUDED.data,
           playlist_track_ids=EXCLUDED.playlist_track_ids, built_at=now()
         WHERE wrapped_reports.delivered_at IS NULL",
    )
    .bind(user)
    .bind(year)
    .bind(status)
    .bind(data)
    .bind(playlist)
    .execute(&state.db)
    .await
    .map(|_| ())
}

/// Builds anything missing, then delivers each ready report with its playlist. Returns how many were delivered.
async fn deliver(state: &State, year: i32) -> Result<usize, sqlx::Error> {
    build_all(state, Window::standard(year), false).await?;
    let pending: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(
        "SELECT user_id, playlist_track_ids FROM wrapped_reports WHERE year=$1 AND status='ready' AND delivered_at IS NULL",
    )
    .bind(year)
    .fetch_all(&state.db)
    .await?;
    let mut delivered = 0;
    for (user, tracks) in pending {
        // One member's report must not hold up the others'; the next hour tries it again.
        if deliver_member(&state.db, user, year, &tracks).await.is_ok() {
            delivered += 1;
        }
    }
    Ok(delivered)
}

async fn deliver_member(db: &PgPool, user: Uuid, year: i32, tracks: &[Uuid]) -> Result<(), sqlx::Error> {
    let mut tx = db.begin().await?;
    // Songs may have been deleted or blocked in the weeks since the report was built.
    let tracks: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT t.id FROM unnest($2::uuid[]) WITH ORDINALITY AS p(id,n) JOIN tracks t ON t.id=p.id
         WHERE {} AND {} ORDER BY p.n FOR KEY SHARE OF t",
        taste::allowed("=$1"),
        local_track::clean_access("=$1")
    ))
    .bind(user)
    .bind(tracks)
    .fetch_all(&mut *tx)
    .await?;
    let playlist: Option<Uuid> = if let Some(cover) = tracks.first() {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO music_collections(owner_id,title,description,artwork_url) VALUES($1,$2,$3,$4) RETURNING id",
        )
        .bind(user)
        .bind(format!("Your Top Songs {year}"))
        .bind(format!("The songs you played most in {year}. Made by Mint Wrapped."))
        .bind(format!("/api/artwork/{cover}"))
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO music_entries(collection_id,track_id,position)
             SELECT $1,p.id,(p.n-1)::int FROM unnest($2::uuid[]) WITH ORDINALITY AS p(id,n)",
        )
        .bind(id)
        .bind(&tracks)
        .execute(&mut *tx)
        .await?;
        Some(id)
    } else {
        None
    };
    sqlx::query("UPDATE wrapped_reports SET delivered_at=now(), playlist_id=$3 WHERE user_id=$1 AND year=$2")
        .bind(user)
        .bind(year)
        .bind(playlist)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

fn json_response(body: Value) -> Response {
    let mut response = Json(body).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}

async fn member_wrapped(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    if !same_origin(&state, &headers, false) {
        return error(StatusCode::FORBIDDEN, "Same-origin requests only.");
    }
    let session = match browser_session(&state, &headers, "Sign in again.").await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let row: Result<Option<(i32, Value, Option<Uuid>, DateTime<Utc>)>, _> = sqlx::query_as(
        "SELECT year, data, playlist_id, delivered_at FROM wrapped_reports
         WHERE user_id=$1 AND status='ready' AND delivered_at IS NOT NULL ORDER BY year DESC LIMIT 1",
    )
    .bind(session.user_id)
    .fetch_optional(&state.db)
    .await;
    match row {
        Ok(row) => json_response(json!({
            "wrapped": row.map(|(year, data, playlist, delivered)| json!({
                "year": year, "data": data, "playlistId": playlist, "deliveredAt": delivered,
            })),
        })),
        Err(_) => unavailable(),
    }
}

/// The windows of "Your listening", shortest first.
fn recap_windows(today: NaiveDate) -> [(&'static str, Window); 3] {
    let year = today.year();
    let month = day(year, today.month(), 1);
    let before = month - Span::days(1);
    [
        ("month", Window { year, from: month, through: today }),
        ("last", Window { year: before.year(), from: day(before.year(), before.month(), 1), through: before }),
        ("year", Window { year, from: day(year, 1, 1), through: today }),
    ]
}

/// The first window with enough different songs to play; early in a month that is the last one.
async fn usual_window(state: &State, user: Uuid, windows: [(&'static str, Window); 3]) -> Result<(&'static str, Window), sqlx::Error> {
    for (period, window) in windows {
        let songs: i64 = sqlx::query_scalar(&format!("SELECT count(DISTINCT h.track_id) FROM music_history h WHERE {PLAYED}"))
            .bind(user)
            .bind(window.start())
            .bind(window.end())
            .fetch_one(&state.db)
            .await?;
        if songs >= browser_home::MIX_SONGS {
            return Ok((period, window));
        }
    }
    Ok(windows[0])
}

async fn recap(AxumState(state): AxumState<State>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let session = match music_state_routes::browser_authorize(&state, &headers, &Method::GET).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let windows = recap_windows(Utc::now().date_naive());
    let asked = match query.as_deref().unwrap_or("") {
        "" => None,
        query => match windows.iter().find(|(period, _)| query.strip_prefix("period=") == Some(period)) {
            Some(window) => Some(*window),
            None => return error(StatusCode::BAD_REQUEST, "Pick month, last or year."),
        },
    };
    let work = async {
        let (period, window) = match asked {
            Some(window) => window,
            None => usual_window(&state, session.user_id, windows).await.map_err(|_| ())?,
        };
        let (report, songs) = report(&state, session.user_id, window, None, 1).await.map_err(|_| ())?.unzip();
        let items = played_items(&state, session.user_id, songs.unwrap_or_default()).await?;
        Ok::<_, ()>(json!({"period": period, "report": report, "items": items}))
    };
    match timeout(Duration::from_secs(20), work).await {
        Ok(Ok(body)) => json_response(body),
        _ => unavailable(),
    }
}

async fn played_items(state: &State, user: Uuid, songs: Vec<(Uuid, i64)>) -> Result<Vec<discovery::DiscoveryItem>, ()> {
    let songs = songs.into_iter()
        .map(|(id, plays)| (id, if plays == 1 { "1 play".to_owned() } else { format!("{plays} plays") }))
        .collect();
    discovery::pick(&state.db, user, &state.music_dir, state.acquired_dir.as_deref(), songs).await.map_err(|_| ())
}

/// How often a member ever played an artist, and their top songs by them.
async fn artist_report(state: &State, user: Uuid, artist: &str) -> Result<(i64, Vec<(Uuid, i64)>), sqlx::Error> {
    // Counted per song first, so the artist's name is worked out once for each song instead of each play.
    let rows: Vec<(Uuid, i64, i64)> = sqlx::query_as(&format!(
        "SELECT t.id, p.plays, sum(p.plays) OVER ()::bigint FROM (
           SELECT h.track_id, count(*) AS plays, max(h.created_at) AS last FROM music_history h
           WHERE h.user_id=$1 AND {} GROUP BY 1) p JOIN tracks t ON t.id=p.track_id
         WHERE {}={} ORDER BY p.plays DESC, p.last DESC, t.id LIMIT {PLAYLIST_SIZE}",
        taste::HEARD,
        taste::artist_key("t.artist"),
        taste::artist_key("$2::text")
    ))
    .bind(user)
    .bind(artist)
    .fetch_all(&state.db)
    .await?;
    Ok((rows.first().map_or(0, |row| row.2), rows.into_iter().map(|row| (row.0, row.1)).collect()))
}

async fn artist_plays(AxumState(state): AxumState<State>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let session = match music_state_routes::browser_authorize(&state, &headers, &Method::GET).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let query = query.unwrap_or_default();
    let name = url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key == "name").map(|(_, name)| name);
    let Some(name) = name.filter(|name| !name.trim().is_empty() && name.len() <= 1000 && !name.contains('\0')) else {
        return error(StatusCode::BAD_REQUEST, "Pick an artist.");
    };
    let work = async {
        let (plays, songs) = artist_report(&state, session.user_id, &name).await.map_err(|_| ())?;
        Ok::<_, ()>(json!({"plays": plays, "items": played_items(&state, session.user_id, songs).await?}))
    };
    match timeout(Duration::from_secs(20), work).await {
        Ok(Ok(body)) => json_response(body),
        _ => unavailable(),
    }
}

async fn admin_session(state: &State, headers: &HeaderMap, mutating: bool) -> Result<PlaybackSession, Response> {
    if !same_origin(state, headers, mutating) {
        return Err(error(StatusCode::FORBIDDEN, "Same-origin requests only."));
    }
    let session = browser_session(state, headers, "Sign in again.").await?;
    analysis_admin::check_admin(state, &session).await?;
    Ok(session)
}

async fn admin_overview(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    if let Err(response) = admin_session(&state, &headers, false).await {
        return response;
    }
    let year = Utc::now().year();
    let overview: Result<_, sqlx::Error> = async {
        let settings: (bool, Option<DateTime<Utc>>, Option<String>) = sqlx::query_as(
            "SELECT auto_enabled, last_run_at, last_run_note FROM wrapped_settings WHERE singleton",
        )
        .fetch_one(&state.db)
        .await?;
        let counts: (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM users WHERE status='active'),
                    count(*) FILTER (WHERE status='ready'),
                    count(*) FILTER (WHERE status='empty'),
                    count(*) FILTER (WHERE delivered_at IS NOT NULL)
             FROM wrapped_reports WHERE year=$1",
        )
        .bind(year)
        .fetch_one(&state.db)
        .await?;
        Ok((settings, counts))
    }
    .await;
    match overview {
        Ok(((auto, last_at, last_note), (members, ready, empty, delivered))) => json_response(json!({
            "settings": {"autoEnabled": auto},
            "schedule": {
                "year": year,
                "from": day(year, 1, 1), "through": day(year, 11, 15),
                "buildOn": day(year, 11, 16), "deliverOn": day(year, 12, 2),
            },
            "running": RUNNING.load(Ordering::SeqCst),
            "lastRun": last_at.map(|at| json!({"at": at, "note": last_note})),
            "counts": {"members": members, "ready": ready, "empty": empty, "delivered": delivered},
        })),
        Err(_) => unavailable(),
    }
}

async fn admin_settings(AxumState(state): AxumState<State>, request: Request) -> Response {
    if let Err(response) = admin_session(&state, request.headers(), true).await {
        return response;
    }
    let body = match bounded_json(request, 1024, "Request is too large.", "Invalid request.").await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(enabled) = body.get("autoEnabled").and_then(Value::as_bool) else {
        return error(StatusCode::BAD_REQUEST, "autoEnabled must be true or false.");
    };
    match sqlx::query("UPDATE wrapped_settings SET auto_enabled=$1, updated_at=now() WHERE singleton")
        .bind(enabled)
        .execute(&state.db)
        .await
    {
        Ok(_) => json_response(json!({"settings": {"autoEnabled": enabled}})),
        Err(_) => unavailable(),
    }
}

/// Removes a year's reports and the playlists they delivered so it can be built again.
async fn reset(state: &State, year: i32) -> Result<u64, sqlx::Error> {
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "DELETE FROM music_collections WHERE id IN
         (SELECT playlist_id FROM wrapped_reports WHERE year=$1 AND playlist_id IS NOT NULL)",
    )
    .bind(year)
    .execute(&mut *tx)
    .await?;
    let removed = sqlx::query("DELETE FROM wrapped_reports WHERE year=$1")
        .bind(year)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    note(state, &format!("Reset {year}: removed {removed} reports.")).await;
    Ok(removed)
}

fn parse_date(body: &Value, key: &str) -> Result<Option<NaiveDate>, Response> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .map(Some)
            .map_err(|_| error(StatusCode::BAD_REQUEST, "Dates must look like 2026-11-15.")),
        Some(_) => Err(error(StatusCode::BAD_REQUEST, "Dates must look like 2026-11-15.")),
    }
}

async fn admin_run(AxumState(state): AxumState<State>, request: Request) -> Response {
    if let Err(response) = admin_session(&state, request.headers(), true).await {
        return response;
    }
    let body = match bounded_json(request, 2048, "Request is too large.", "Invalid request.").await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let action = body.get("action").and_then(Value::as_str).unwrap_or("");
    if !["build", "deliver", "reset"].contains(&action) {
        return error(StatusCode::BAD_REQUEST, "action must be build, deliver or reset.");
    }
    let year = match body.get("year") {
        None | Some(Value::Null) => Utc::now().year(),
        Some(value) => match value.as_i64().and_then(|year| i32::try_from(year).ok()).filter(|year| (2000..=2200).contains(year)) {
            Some(year) => year,
            None => return error(StatusCode::BAD_REQUEST, "Pick a year between 2000 and 2200."),
        },
    };
    let (from, through) = match (parse_date(&body, "from"), parse_date(&body, "through")) {
        (Ok(from), Ok(through)) => (from, through),
        (Err(response), _) | (_, Err(response)) => return response,
    };
    if action == "reset" {
        return match reset(&state, year).await {
            Ok(removed) => json_response(json!({"removed": removed})),
            Err(_) => unavailable(),
        };
    }
    let standard = Window::standard(year);
    let window = Window { year, from: from.unwrap_or(standard.from), through: through.unwrap_or(standard.through) };
    if window.from > window.through {
        return error(StatusCode::BAD_REQUEST, "The window must start before it ends.");
    }
    let Some(guard) = RunGuard::acquire() else {
        return error(StatusCode::CONFLICT, "Wrapped is already running. Check back in a moment.");
    };
    let deliver_now = action == "deliver";
    tokio::spawn(async move {
        let _guard = guard;
        let outcome = async {
            let built = build_all(&state, window, true).await?;
            let delivered = if deliver_now { deliver(&state, year).await? } else { 0 };
            Ok::<_, sqlx::Error>((built, delivered))
        }
        .await;
        let text = match outcome {
            Ok((built, delivered)) if deliver_now => format!("Manual run for {year}: {built} with enough listening, delivered {delivered}."),
            Ok((built, _)) => format!("Manual build for {year}: {built} with enough listening."),
            Err(_) => format!("Manual run for {year} failed. Check the server log and try again."),
        };
        note(&state, &text).await;
    });
    (StatusCode::ACCEPTED, json_response(json!({"started": true}))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis_read::tests::{isolated_database, state, uuid};

    #[test]
    fn recap_months_cross_the_new_year() {
        let windows = recap_windows(day(2027, 1, 5)).map(|(_, window)| (window.from, window.through));
        assert_eq!(windows[0], (day(2027, 1, 1), day(2027, 1, 5)));
        assert_eq!(windows[1], (day(2026, 12, 1), day(2026, 12, 31)));
        assert_eq!(windows[2], (day(2027, 1, 1), day(2027, 1, 5)));
    }

    #[tokio::test]
    async fn reports_count_everything_but_praise_only_what_is_allowed() -> anyhow::Result<()> {
        let (scratch, _postgres, pool) = isolated_database().await?;
        let app = state(pool.clone(), &scratch.0);
        let user = uuid(1);
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'recap@example.test','Fixture','unused','active')")
            .bind(user).execute(&pool).await?;
        let window = recap_windows(day(2026, 5, 20))[0].1;
        assert!(report(&app, user, window, None, 1).await?.is_none());
        let mut songs = Vec::new();
        for (artist, title, plays) in [("Alpha, Guest", "Loved", 3), ("Alpha", "Also", 1), ("Lullaby", "Sleep", 9)] {
            let id: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,stage) VALUES($1,$2,'One','ready') RETURNING id")
                .bind(title).bind(artist).fetch_one(&pool).await?;
            sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms,completed,created_at) SELECT $1,$2,60000,true,timestamptz '2026-05-10 12:00Z' FROM generate_series(1,$3)")
                .bind(user).bind(id).bind(plays).execute(&pool).await?;
            songs.push(id);
        }
        // Last month, and a skip, stay out.
        sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms,completed,created_at) VALUES($1,$2,60000,true,'2026-04-30 23:59Z'),($1,$2,900,false,'2026-05-10 12:00Z')")
            .bind(user).bind(songs[0]).execute(&pool).await?;
        sqlx::query("INSERT INTO music_exclusions(user_id,track_id) VALUES($1,$2)")
            .bind(user).bind(songs[2]).execute(&pool).await?;
        let (data, top) = report(&app, user, window, None, 1).await?.expect("a report");
        assert_eq!((&data["minutes"], &data["plays"]), (&json!(13), &json!(13)));
        assert_eq!(top, [(songs[0], 3), (songs[1], 1)]);
        assert_eq!(data["topArtists"].as_array().map(Vec::len), Some(1));
        assert_eq!((&data["topArtists"][0]["name"], &data["topArtists"][0]["plays"]), (&json!("Alpha"), &json!(4)));
        // An artist's own count covers all time, their songs with guests, and any spelling of capitals.
        assert_eq!(artist_report(&app, user, " ALPHA").await?, (5, vec![(songs[0], 4), (songs[1], 1)]));
        assert_eq!(artist_report(&app, user, "Alph").await?, (0, vec![]));
        assert_eq!(artist_report(&app, uuid(2), "Alpha").await?, (0, vec![]));
        // A song deleted before December leaves the playlist, not everyone without Wrapped.
        let window = Window { year: 2026, ..window };
        assert!(build_member(&app, user, window, None, None).await?);
        sqlx::query("DELETE FROM tracks WHERE id=$1").bind(songs[0]).execute(&pool).await?;
        assert_eq!(deliver(&app, 2026).await?, 1);
        let kept: Vec<Uuid> = sqlx::query_scalar("SELECT track_id FROM music_entries").fetch_all(&pool).await?;
        assert_eq!(kept, [songs[1]]);
        // Someone who only started in December has nothing in the window, then too little, then their own Wrapped.
        let newcomer = uuid(3);
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'late@example.test','Fixture','unused','active')")
            .bind(newcomer).execute(&pool).await?;
        let play = "INSERT INTO music_history(user_id,track_id,listened_ms,completed,created_at) SELECT $1,$2,60000,true,timestamptz '2026-12-05 12:00Z' FROM generate_series(1,$3)";
        let (standard, late) = (Window::standard(2026), Some((Window::late(2026, day(2027, 2, 1)), None)));
        assert_eq!(late.map(|(late, _)| late.through), Some(day(2026, 12, 31)));
        sqlx::query(play).bind(newcomer).bind(songs[1]).bind(12).execute(&pool).await?;
        assert!(!build_member(&app, newcomer, standard, None, None).await?);
        assert!(!build_member(&app, newcomer, standard, None, late).await?);
        sqlx::query(play).bind(newcomer).bind(songs[1]).bind(13).execute(&pool).await?;
        assert!(build_member(&app, newcomer, standard, None, late).await?);
        let (status, data): (String, Value) = sqlx::query_as("SELECT status,data FROM wrapped_reports WHERE user_id=$1").bind(newcomer).fetch_one(&pool).await?;
        assert_eq!((status.as_str(), &data["plays"], &data["window"]), ("ready", &json!(25), &json!({"from": "2026-12-05", "through": "2026-12-31"})));
        pool.close().await;
        Ok(())
    }
}
