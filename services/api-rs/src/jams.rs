//! Browser-cookie Jams: shared listening sessions with one synchronized queue and playback state.
use super::{music_state_routes as routes, *};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, Row};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Mutex, OnceLock},
};
use tokio::sync::Notify;

#[cfg(test)]
#[path = "jams_tests.rs"]
mod tests;

const MAX_MEMBERS: i64 = 32;
const MAX_QUEUE: usize = 2000;
/// Songs in one add or replace: a whole album or playlist.
const MAX_SONGS: usize = 500;
const MAX_NAME_CHARS: usize = 60;
const MAX_POSITION_MS: i64 = 86_400_000;
const RESTART_AFTER_MS: i64 = 3000;
const IDLE_SECS: i64 = 6 * 60 * 60;
const WAIT: Duration = Duration::from_secs(20);
const RECHECK: Duration = Duration::from_secs(5);
/// What a visitor sees of the queue, from the playing song on.
const VISITOR_SONGS: i64 = 21;
const REACTIONS: [&str; 5] = ["❤️", "🔥", "😂", "🎉", "👏"];
/// How long a reaction waits for members who are between two polls.
const REACTION_MS: i64 = 10_000;
const MAX_REACTIONS: usize = 64;
const CODE_LEN: usize = 8;
const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const JAM_COLUMNS: &str = "id, host_id, name, code, guests_can_add, guests_can_control, visitors_can_add, \
     current_entry_id, playing, position_ms, position_at, revision, expires_at, ended_at";

pub(super) fn routes(trust_forwarded_for: bool) -> Router<State> {
    use axum::routing::post;
    Router::new()
        .route("/api/jams", post(create))
        .route("/api/jams/current", get(current))
        .route("/api/jams/join", post(join))
        .route("/api/jams/preview/{code}", get(preview))
        .route("/api/jams/{id}", get(read))
        .route("/api/jams/{id}/leave", post(leave))
        .route("/api/jams/{id}/end", post(end))
        .route("/api/jams/{id}/queue", post(queue))
        .route("/api/jams/{id}/playback", post(playback))
        .route("/api/jams/{id}/react", post(react))
        .route("/api/jams/{id}/settings", post(settings))
        .route("/api/jams/{id}/code", post(rotate_code))
        .route("/api/jams/{id}/audio-device", post(audio_device))
        .route("/api/jams/{id}/members/{user}/remove", post(remove_member))
        .route("/api/jams/visit/{code}", get(visit))
        .route("/api/jams/visit/{code}/search", get(visit_search))
        .route("/api/jams/visit/{code}/add", post(visit_add))
        .layer(axum::Extension(browser_library::LibraryIpPolicy { trust_forwarded_for }))
        .layer(middleware::from_fn(private_transport))
}

async fn private_transport(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response.headers_mut().insert(
        header::VARY,
        HeaderValue::from_static("Cookie, Authorization, Origin"),
    );
    response
}

// ---- Pure logic -----------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct Settings {
    guests_can_add: bool,
    guests_can_control: bool,
}

fn may_add(is_host: bool, settings: Settings) -> bool {
    is_host || settings.guests_can_add
}

fn may_control(is_host: bool, settings: Settings) -> bool {
    is_host || settings.guests_can_control
}

fn may_edit_entry(is_host: bool, settings: Settings, added_by: Uuid, user: Uuid) -> bool {
    is_host || (settings.guests_can_add && added_by == user)
}

#[derive(Clone, Debug, PartialEq)]
struct Playback {
    entry: Option<i64>,
    playing: bool,
    position_ms: i64,
    updated_at_ms: i64,
}

impl Playback {
    fn position_at(&self, now_ms: i64) -> i64 {
        if self.playing {
            self.position_ms + (now_ms - self.updated_at_ms).max(0)
        } else {
            self.position_ms
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Play(Option<i64>),
    Pause,
    Seek(i64),
    Next,
    Previous,
    Jump(i64),
    Ended(i64),
}

impl Action {
    // Any member may report that the current entry finished; the rest need control.
    fn needs_control(self) -> bool {
        !matches!(self, Action::Ended(_))
    }
}

/// Returns `Ok(None)` when the action is a harmless no-op (a stale or duplicate report).
fn apply(
    state: &Playback,
    order: &[i64],
    action: Action,
    now_ms: i64,
) -> Result<Option<Playback>, ()> {
    let entry = state.entry.filter(|e| order.contains(e));
    let idx = entry.and_then(|e| order.iter().position(|o| *o == e));
    let at = |entry, playing, position_ms| Playback {
        entry,
        playing,
        position_ms,
        updated_at_ms: now_ms,
    };
    let position = state.position_at(now_ms);
    let advance = |idx: Option<usize>| match idx.and_then(|i| order.get(i + 1)) {
        Some(next) => at(Some(*next), true, 0),
        None => at(entry, false, 0),
    };
    match action {
        Action::Play(from) => {
            let entry = entry.or_else(|| order.first().copied()).ok_or(())?;
            let start = from.unwrap_or(if state.entry == Some(entry) { position } else { 0 });
            Ok(Some(at(Some(entry), true, start)))
        }
        Action::Pause => Ok(Some(at(entry, false, position))),
        Action::Seek(to) => {
            entry.ok_or(())?;
            Ok(Some(at(entry, state.playing, to)))
        }
        Action::Next => {
            idx.ok_or(())?;
            Ok(Some(advance(idx)))
        }
        Action::Previous => {
            let idx = idx.ok_or(())?;
            if position > RESTART_AFTER_MS || idx == 0 {
                Ok(Some(at(entry, state.playing, 0)))
            } else {
                Ok(Some(at(Some(order[idx - 1]), true, 0)))
            }
        }
        Action::Jump(id) => {
            order.contains(&id).then_some(()).ok_or(())?;
            Ok(Some(at(Some(id), true, 0)))
        }
        Action::Ended(id) => {
            if entry != Some(id) || !state.playing {
                return Ok(None);
            }
            Ok(Some(advance(idx)))
        }
    }
}

fn insert_entries(order: &[i64], current: Option<i64>, new: &[i64], play_next: bool) -> Vec<i64> {
    let at = if play_next {
        current
            .and_then(|c| order.iter().position(|e| *e == c))
            .map_or(0, |i| i + 1)
    } else {
        order.len()
    };
    let mut out = order[..at].to_vec();
    out.extend_from_slice(new);
    out.extend_from_slice(&order[at..]);
    out
}

/// The new order and, when the removed entry was current, the entry that takes its place.
fn remove_entry(order: &[i64], current: Option<i64>, id: i64) -> Option<(Vec<i64>, Option<i64>)> {
    let idx = order.iter().position(|e| *e == id)?;
    let mut next = order.to_vec();
    next.remove(idx);
    let current = if current == Some(id) {
        next.get(idx)
            .or_else(|| idx.checked_sub(1).and_then(|i| next.get(i)))
            .copied()
    } else {
        current
    };
    Some((next, current))
}

fn move_entry(order: &[i64], id: i64, to: usize) -> Option<Vec<i64>> {
    let from = order.iter().position(|e| *e == id)?;
    let mut next = order.to_vec();
    let entry = next.remove(from);
    next.insert(to.min(next.len()), entry);
    Some(next)
}

fn new_code() -> String {
    let mut bytes = [0u8; CODE_LEN];
    OsRng.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|b| CODE_ALPHABET[(*b & 31) as usize] as char)
        .collect()
}

fn normalize_code(input: &str) -> Option<String> {
    let code: String = input
        .trim()
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == CODE_LEN && code.bytes().all(|b| CODE_ALPHABET.contains(&b))).then_some(code)
}

fn clean_name(input: &str) -> Option<String> {
    let name = input.trim();
    (!name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && !name.chars().any(char::is_control))
    .then(|| name.to_owned())
}

fn first_name(user_name: &str) -> String {
    let first = user_name.split_whitespace().next().unwrap_or("Your");
    first.chars().filter(|c| !c.is_control()).take(40).collect()
}

fn default_name(user_name: &str) -> String {
    format!("{}'s Jam", first_name(user_name))
}

// ---- Errors and plumbing --------------------------------------------------

enum JamErr {
    Invalid,
    Forbidden,
    NotFound,
    Gone,
    Full,
    Conflict(&'static str),
    Unprocessable(&'static str),
    Unavailable,
}

impl From<sqlx::Error> for JamErr {
    fn from(e: sqlx::Error) -> Self {
        let unique = e
            .as_database_error()
            .and_then(|d| d.code())
            .is_some_and(|c| c == "23505");
        if unique {
            JamErr::Conflict("You are already in a Jam. Try again.")
        } else {
            JamErr::Unavailable
        }
    }
}

impl JamErr {
    fn response(self) -> Response {
        match self {
            JamErr::Invalid => error(StatusCode::BAD_REQUEST, "Invalid Jam request."),
            JamErr::Forbidden => error(StatusCode::FORBIDDEN, "The host has not allowed that."),
            JamErr::NotFound => error(StatusCode::NOT_FOUND, "Jam not found."),
            JamErr::Gone => (StatusCode::GONE, Json(json!({"ended": true}))).into_response(),
            JamErr::Full => error(StatusCode::CONFLICT, "This Jam is full."),
            JamErr::Conflict(m) => error(StatusCode::CONFLICT, m),
            JamErr::Unprocessable(m) => error(StatusCode::UNPROCESSABLE_ENTITY, m),
            JamErr::Unavailable => unavailable(),
        }
    }
}

type Res<T> = Result<T, JamErr>;

fn notifiers() -> &'static Mutex<HashMap<Uuid, Arc<Notify>>> {
    static MAP: OnceLock<Mutex<HashMap<Uuid, Arc<Notify>>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

/// Everyone waiting on a Jam shares one; those nobody waits on any more are dropped along the way.
fn notifier(id: Uuid) -> Arc<Notify> {
    let mut map = notifiers().lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, n| Arc::strong_count(n) > 1);
    map.entry(id).or_default().clone()
}

pub(super) fn wake(ids: impl IntoIterator<Item = Uuid>) {
    let map = notifiers().lock().unwrap_or_else(|e| e.into_inner());
    for id in ids {
        if let Some(n) = map.get(&id) {
            n.notify_waiters();
        }
    }
}

/// Reactions live only here and only for seconds. Their ids are times, so they keep growing after a restart.
struct Reaction {
    id: i64,
    emoji: &'static str,
    from: String,
}

fn reactions() -> &'static Mutex<HashMap<Uuid, VecDeque<Reaction>>> {
    static MAP: OnceLock<Mutex<HashMap<Uuid, VecDeque<Reaction>>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

fn push_reaction(jam: Uuid, emoji: &'static str, from: String, now_ms: i64) {
    let mut map = reactions().lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, recent| recent.back().is_some_and(|r| r.id > now_ms - REACTION_MS));
    let recent = map.entry(jam).or_default();
    let id = recent.back().map_or(now_ms, |last| now_ms.max(last.id + 1));
    recent.push_back(Reaction { id, emoji, from });
    if recent.len() > MAX_REACTIONS {
        recent.pop_front();
    }
}

fn reactions_after(jam: Uuid, seen: i64, now_ms: i64) -> Vec<Value> {
    let after = seen.max(now_ms - REACTION_MS);
    let map = reactions().lock().unwrap_or_else(|e| e.into_inner());
    map.get(&jam).into_iter().flatten().filter(|r| r.id > after).map(|r| json!({"id": r.id, "emoji": r.emoji, "from": r.from})).collect()
}

fn ms_to_time(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or_else(Utc::now)
}

async fn auth(
    state: &State,
    headers: &HeaderMap,
    method: &Method,
    rate: Option<(&str, i64)>,
) -> Result<PlaybackSession, Response> {
    let session = routes::browser_authorize(state, headers, method).await?;
    if let Some((name, max)) = rate {
        match limit(state, &format!("{name}:{}", session.user_id), max, 60).await {
            Ok(true) => {}
            Ok(false) => {
                let mut response = error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many Jam requests. Wait a moment and try again.",
                );
                response
                    .headers_mut()
                    .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
                return Err(response);
            }
            Err(()) => return Err(unavailable()),
        }
    }
    Ok(session)
}

fn parse_id(id: &str) -> Result<Uuid, Response> {
    routes::uuid(id).ok_or_else(|| JamErr::Invalid.response())
}

async fn drain(state: &State, session: &PlaybackSession, request: Request) -> Result<(), Response> {
    routes::checked(state, session, async {
        match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 64)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(_)) => Err(JamErr::Invalid.response()),
            Err(_) => Err(error(StatusCode::REQUEST_TIMEOUT, "Request body timed out.")),
        }
    })
    .await
}

async fn reply(
    state: &State,
    session: &PlaybackSession,
    status: StatusCode,
    work: impl Future<Output = Res<Value>>,
) -> Response {
    match routes::checked(state, session, async { work.await.map_err(JamErr::response) }).await {
        Ok(body) => (status, Json(body)).into_response(),
        Err(response) => response,
    }
}

// ---- Database -------------------------------------------------------------

struct JamRow {
    id: Uuid,
    host_id: Uuid,
    name: String,
    code: String,
    settings: Settings,
    visitors_can_add: bool,
    current: Option<i64>,
    playing: bool,
    position_ms: i64,
    position_at: DateTime<Utc>,
    revision: i64,
    expires_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
}

impl JamRow {
    fn playback(&self, order: &[i64]) -> Playback {
        Playback {
            entry: self.current.filter(|c| order.contains(c)),
            playing: self.playing,
            position_ms: self.position_ms,
            updated_at_ms: self.position_at.timestamp_millis(),
        }
    }
}

fn jam_row(row: &sqlx::postgres::PgRow) -> Result<JamRow, sqlx::Error> {
    Ok(JamRow {
        id: row.try_get("id")?,
        host_id: row.try_get("host_id")?,
        name: row.try_get("name")?,
        code: row.try_get("code")?,
        settings: Settings {
            guests_can_add: row.try_get("guests_can_add")?,
            guests_can_control: row.try_get("guests_can_control")?,
        },
        visitors_can_add: row.try_get("visitors_can_add")?,
        current: row.try_get("current_entry_id")?,
        playing: row.try_get("playing")?,
        position_ms: row.try_get("position_ms")?,
        position_at: row.try_get("position_at")?,
        revision: row.try_get("revision")?,
        expires_at: row.try_get("expires_at")?,
        ended_at: row.try_get("ended_at")?,
    })
}

/// Loads a Jam the user is an active member of; optionally row-locks it for a mutation.
async fn member_jam(
    conn: &mut PgConnection,
    id: Uuid,
    user: Uuid,
    now: DateTime<Utc>,
    lock: bool,
) -> Res<(JamRow, bool)> {
    let sql = format!(
        "SELECT {JAM_COLUMNS} FROM jams WHERE id=$1{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    let jam = sqlx::query(&sql).bind(id).fetch_optional(&mut *conn).await?;
    let jam = jam_row(&jam.ok_or(JamErr::NotFound)?)?;
    let member = sqlx::query("SELECT role, left_at FROM jam_members WHERE jam_id=$1 AND user_id=$2")
        .bind(id)
        .bind(user)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(JamErr::NotFound)?;
    let left: Option<DateTime<Utc>> = member.try_get("left_at")?;
    if left.is_some() || jam.ended_at.is_some() || jam.expires_at <= now {
        return Err(JamErr::Gone);
    }
    let is_host = member.try_get::<String, _>("role")? == "host";
    Ok((jam, is_host))
}

async fn queue_order(conn: &mut PgConnection, id: Uuid) -> Res<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT entry_id FROM jam_queue WHERE jam_id=$1 ORDER BY position, entry_id",
    )
    .bind(id)
    .fetch_all(conn)
    .await?)
}

/// The songs everyone in the Jam can play, in the order asked for; an album may have some that are not ready yet.
/// Uploads are private to one person, so they stay out even when that person adds them.
/// Explicit songs do too while somebody in it only gets clean ones.
async fn playable(conn: &mut PgConnection, jam: Uuid, user: Uuid, track_ids: &[Uuid]) -> Res<Vec<Uuid>> {
    let ready: HashMap<Uuid, bool> = sqlx::query_as(&format!(
        "SELECT t.id,{} FROM tracks t WHERE t.id=ANY($1) AND t.stage IN ('ready','analyzing') \
         AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL) AND t.source IS DISTINCT FROM 'upload'",
        local_track::clean_access(" IN (SELECT user_id FROM jam_members WHERE jam_id=$2 AND left_at IS NULL)")
    ))
    .bind(track_ids)
    .bind(jam)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    let wanted: Vec<Uuid> = track_ids.iter().copied().filter(|t| ready.get(t) == Some(&true)).collect();
    if wanted.is_empty() {
        if !ready.is_empty() {
            return Err(JamErr::Unprocessable("Someone in this Jam only gets clean songs, so this can’t play here."));
        }
        let own_upload: bool = sqlx::query_scalar(&format!(
            "SELECT EXISTS(SELECT 1 FROM tracks t WHERE t.id=ANY($1) AND t.source='upload' AND {})",
            local_track::upload_access("$2")
        ))
        .bind(track_ids)
        .bind(user)
        .fetch_one(conn)
        .await?;
        return Err(JamErr::Unprocessable(if own_upload {
            "Songs you uploaded are private, so they can’t play in a Jam."
        } else {
            "Those songs are not available in Mint."
        }));
    }
    Ok(wanted)
}

/// Returns the new entries in the order given; `write_order` places them.
async fn insert_songs(
    conn: &mut PgConnection,
    id: Uuid,
    user: Uuid,
    now: DateTime<Utc>,
    track_ids: &[Uuid],
    visitor: Option<&str>,
) -> Res<Vec<i64>> {
    // Entry ids are assigned in input order, so sorting recovers it.
    let mut added: Vec<i64> = sqlx::query_scalar(
        "INSERT INTO jam_queue (jam_id, track_id, added_by, added_at, position, visitor_name) \
         SELECT $1, t.id, $2, $3, 0, $5 FROM unnest($4::uuid[]) WITH ORDINALITY AS t(id, n) \
         ORDER BY t.n RETURNING entry_id",
    )
    .bind(id)
    .bind(user)
    .bind(now)
    .bind(track_ids)
    .bind(visitor)
    .fetch_all(conn)
    .await?;
    added.sort_unstable();
    Ok(added)
}

async fn write_order(conn: &mut PgConnection, order: &[i64]) -> Res<()> {
    let positions: Vec<i32> = (0..order.len() as i32).collect();
    sqlx::query(
        "UPDATE jam_queue q SET position=u.pos FROM unnest($1::bigint[], $2::int[]) AS u(id, pos) \
         WHERE q.entry_id=u.id",
    )
    .bind(order)
    .bind(positions)
    .execute(conn)
    .await?;
    Ok(())
}

async fn replace_code(conn: &mut PgConnection, id: Uuid) -> Res<()> {
    for _ in 0..8 {
        let done = sqlx::query(
            "UPDATE jams SET code=$2 WHERE id=$1 AND NOT EXISTS (SELECT 1 FROM jams WHERE code=$2)",
        )
        .bind(id)
        .bind(new_code())
        .execute(&mut *conn)
        .await?;
        if done.rows_affected() == 1 {
            return Ok(());
        }
    }
    Err(JamErr::Unavailable)
}

async fn write_playback(conn: &mut PgConnection, id: Uuid, p: &Playback) -> Res<()> {
    sqlx::query(
        "UPDATE jams SET current_entry_id=$2, playing=$3, position_ms=$4, position_at=$5 WHERE id=$1",
    )
    .bind(id)
    .bind(p.entry)
    .bind(p.playing)
    .bind(p.position_ms)
    .bind(ms_to_time(p.updated_at_ms))
    .execute(conn)
    .await?;
    Ok(())
}

/// Bumps the revision and pushes the idle expiry out.
async fn touch(conn: &mut PgConnection, id: Uuid, now: DateTime<Utc>) -> Res<()> {
    sqlx::query(
        "UPDATE jams SET revision=revision+1, last_activity_at=$2, expires_at=$3 WHERE id=$1",
    )
    .bind(id)
    .bind(now)
    .bind(now + chrono::Duration::seconds(IDLE_SECS))
    .execute(conn)
    .await?;
    Ok(())
}

async fn end_jam(conn: &mut PgConnection, id: Uuid, now: DateTime<Utc>) -> Res<()> {
    sqlx::query(
        "UPDATE jams SET ended_at=$2, playing=false, revision=revision+1 \
         WHERE id=$1 AND ended_at IS NULL",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE jam_members SET left_at=$2 WHERE jam_id=$1 AND left_at IS NULL")
        .bind(id)
        .bind(now)
        .execute(conn)
        .await?;
    Ok(())
}

async fn leave_member(
    conn: &mut PgConnection,
    id: Uuid,
    user: Uuid,
    now: DateTime<Utc>,
) -> Res<u64> {
    let done = sqlx::query(
        "UPDATE jam_members SET left_at=$3 WHERE jam_id=$1 AND user_id=$2 AND left_at IS NULL",
    )
    .bind(id)
    .bind(user)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE jams SET revision=revision+1 WHERE id=$1 AND ended_at IS NULL")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(done.rows_affected())
}

/// Ends every Jam whose idle window has passed so stale memberships cannot block new ones.
async fn sweep_expired(conn: &mut PgConnection, now: DateTime<Utc>) -> Res<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "WITH e AS (UPDATE jams SET ended_at=$1, playing=false, revision=revision+1 \
           WHERE ended_at IS NULL AND expires_at<=$1 RETURNING id), \
         m AS (UPDATE jam_members SET left_at=$1 WHERE left_at IS NULL \
           AND jam_id IN (SELECT id FROM e)) \
         SELECT id FROM e",
    )
    .bind(now)
    .fetch_all(conn)
    .await?)
}

/// Takes a member out of a Jam whose row the caller has locked. When the host goes, whoever has been there longest
/// takes over, and the Jam ends only when nobody is left.
async fn depart(conn: &mut PgConnection, id: Uuid, user: Uuid, now: DateTime<Utc>) -> Res<()> {
    leave_member(&mut *conn, id, user, now).await?;
    let host: Uuid = sqlx::query_scalar("SELECT host_id FROM jams WHERE id=$1").bind(id).fetch_one(&mut *conn).await?;
    if host != user {
        return Ok(());
    }
    let next: Option<Uuid> = sqlx::query_scalar(
        "UPDATE jam_members SET role='host' WHERE jam_id=$1 AND user_id=(SELECT user_id FROM jam_members \
         WHERE jam_id=$1 AND left_at IS NULL ORDER BY joined_at, user_id LIMIT 1) RETURNING user_id",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(next) = next else {
        return end_jam(conn, id, now).await;
    };
    sqlx::query("UPDATE jams SET host_id=$2 WHERE id=$1").bind(id).bind(next).execute(conn).await?;
    Ok(())
}

/// A user can be in one Jam, so they leave the prior one.
async fn leave_prior(conn: &mut PgConnection, user: Uuid, now: DateTime<Utc>) -> Res<Vec<Uuid>> {
    let prior: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM jams WHERE id IN (SELECT jam_id FROM jam_members WHERE user_id=$1 AND left_at IS NULL) FOR UPDATE",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    for id in &prior {
        depart(&mut *conn, *id, user, now).await?;
    }
    Ok(prior)
}

/// Takes a member whose account is being deleted out of their Jam. The songs they added stay, in the
/// host's name. Returns the Jams to wake once that is committed.
pub(super) async fn leave_all(conn: &mut PgConnection, user: Uuid) -> Result<Vec<Uuid>, ()> {
    let prior = leave_prior(&mut *conn, user, Utc::now()).await.map_err(|_| ())?;
    sqlx::query(
        "UPDATE jam_queue q SET added_by=j.host_id FROM jams j WHERE j.id=q.jam_id AND q.added_by=$1 AND j.host_id<>$1",
    )
    .bind(user)
    .execute(conn)
    .await
    .map_err(|_| ())?;
    Ok(prior)
}

async fn lock_user(conn: &mut PgConnection, user: Uuid) -> Res<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,785))")
        .bind(user.to_string())
        .execute(conn)
        .await?;
    Ok(())
}

async fn view(conn: &mut PgConnection, id: Uuid, user: Uuid, now: DateTime<Utc>) -> Res<Value> {
    let (jam, is_host) = member_jam(&mut *conn, id, user, now, false).await?;
    let members = sqlx::query(
        "SELECT m.user_id, u.name, m.role, m.joined_at, m.audio_device, m.audio_device_name FROM jam_members m \
         JOIN users u ON u.id=m.user_id WHERE m.jam_id=$1 AND m.left_at IS NULL \
         ORDER BY (m.role='host') DESC, m.joined_at, m.user_id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let entries = sqlx::query(
        "SELECT q.entry_id, q.track_id, t.title, t.artist, \
         coalesce(t.duration_sec, t.existing_duration_sec) AS duration, \
         (coalesce(t.existing_library_key,'') <> '' OR coalesce(t.artwork_url,'') <> '' OR \
          coalesce(t.youtube_video_id,'') <> '' OR coalesce(t.mb_release_group_id,'') <> '') AS has_artwork, coalesce(t.explicit,false) AS explicit, \
         q.added_by, u.name AS added_by_name, q.visitor_name, q.added_at \
         FROM jam_queue q JOIN tracks t ON t.id=q.track_id JOIN users u ON u.id=q.added_by \
         WHERE q.jam_id=$1 ORDER BY q.position, q.entry_id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let mut order = Vec::with_capacity(entries.len());
    let mut queue = Vec::with_capacity(entries.len());
    for row in &entries {
        let entry: i64 = row.try_get("entry_id")?;
        let track: Uuid = row.try_get("track_id")?;
        let visitor: Option<String> = row.try_get("visitor_name")?;
        let added_by = match visitor {
            // Not a member's id, so the song counts as nobody's but the host's to change.
            Some(name) => json!({"userId": format!("visitor:{name}"), "name": name}),
            None => json!({"userId": row.try_get::<Uuid, _>("added_by")?, "name": row.try_get::<String, _>("added_by_name")?}),
        };
        order.push(entry);
        queue.push(json!({
            "entryId": entry,
            "trackId": track,
            "title": row.try_get::<String, _>("title")?,
            "artist": row.try_get::<String, _>("artist")?,
            "artworkUrl": row.try_get::<bool, _>("has_artwork")?.then(|| format!("/api/artwork/{track}")),
            "explicit": row.try_get::<bool, _>("explicit")?,
            "durationSec": row.try_get::<Option<i32>, _>("duration")?,
            "addedBy": added_by,
            "addedAt": row.try_get::<DateTime<Utc>, _>("added_at")?.to_rfc3339(),
        }));
    }
    let playback = jam.playback(&order);
    let members = members
        .iter()
        .map(|row| {
            Ok(json!({
                "userId": row.try_get::<Uuid, _>("user_id")?,
                "name": row.try_get::<String, _>("name")?,
                "role": row.try_get::<String, _>("role")?,
                "joinedAt": row.try_get::<DateTime<Utc>, _>("joined_at")?.to_rfc3339(),
                "audioDevice": row.try_get::<Option<String>, _>("audio_device")?.map(|id| json!({
                    "id": id,
                    "name": row.try_get::<Option<String>, _>("audio_device_name").ok().flatten().unwrap_or_default(),
                })),
            }))
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    let next_host = members.iter().find(|m| m["role"] != "host").map(|m| m["userId"].clone());
    Ok(json!({
        "id": jam.id,
        "code": jam.code,
        "name": jam.name,
        "hostId": jam.host_id,
        "isHost": is_host,
        "nextHostId": next_host,
        "role": if is_host { "host" } else { "guest" },
        "settings": {
            "guestsCanAdd": jam.settings.guests_can_add,
            "guestsCanControl": jam.settings.guests_can_control,
            "visitorsCanAdd": jam.visitors_can_add,
        },
        "members": members,
        "queue": queue,
        "playback": {
            "entryId": playback.entry,
            "playing": playback.playing,
            "positionMs": playback.position_ms,
            "updatedAtMs": playback.updated_at_ms,
        },
        "reactions": REACTIONS,
        "serverNowMs": now.timestamp_millis(),
        "revision": jam.revision,
        "expiresAt": jam.expires_at.to_rfc3339(),
    }))
}

// ---- Operations -----------------------------------------------------------

async fn create_jam(state: &State, user: Uuid, name: Option<String>) -> Res<Value> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    lock_user(&mut tx, user).await?;
    let mut touched = sweep_expired(&mut tx, now).await?;
    touched.extend(leave_prior(&mut tx, user, now).await?);
    let name = match name {
        Some(name) => name,
        None => {
            let user_name: String = sqlx::query_scalar("SELECT name FROM users WHERE id=$1")
                .bind(user)
                .fetch_one(&mut *tx)
                .await?;
            default_name(&user_name)
        }
    };
    let mut id = None;
    for _ in 0..8 {
        id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO jams (host_id, name, code, position_at, created_at, last_activity_at, expires_at) \
             VALUES ($1, $2, $3, $4, $4, $4, $5) ON CONFLICT (code) DO NOTHING RETURNING id",
        )
        .bind(user)
        .bind(&name)
        .bind(new_code())
        .bind(now)
        .bind(now + chrono::Duration::seconds(IDLE_SECS))
        .fetch_optional(&mut *tx)
        .await?;
        if id.is_some() {
            break;
        }
    }
    let id = id.ok_or(JamErr::Unavailable)?;
    sqlx::query("INSERT INTO jam_members (jam_id, user_id, role, joined_at) VALUES ($1, $2, 'host', $3)")
        .bind(id)
        .bind(user)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    let body = view(&mut tx, id, user, now).await?;
    tx.commit().await?;
    wake(touched);
    Ok(body)
}

async fn current_jam(state: &State, user: Uuid) -> Res<Value> {
    let now = Utc::now();
    let mut conn = state.db.acquire().await?;
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT m.jam_id FROM jam_members m JOIN jams j ON j.id=m.jam_id \
         WHERE m.user_id=$1 AND m.left_at IS NULL AND j.ended_at IS NULL AND j.expires_at>$2",
    )
    .bind(user)
    .bind(now)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(id) = id else {
        return Ok(json!({"jam": null}));
    };
    match view(&mut conn, id, user, now).await {
        Ok(jam) => Ok(json!({"jam": jam})),
        Err(JamErr::Gone | JamErr::NotFound) => Ok(json!({"jam": null})),
        Err(e) => Err(e),
    }
}

/// Who and what an invite leads to, for a signed-in user who holds its code.
async fn preview_jam(state: &State, code: &str) -> Res<Value> {
    let code = normalize_code(code).ok_or(JamErr::NotFound)?;
    let mut conn = state.db.acquire().await?;
    let sql = format!("SELECT {JAM_COLUMNS} FROM jams WHERE code=$1 AND ended_at IS NULL AND expires_at>$2");
    let jam = sqlx::query(&sql).bind(&code).bind(Utc::now()).fetch_optional(&mut *conn).await?;
    let jam = jam_row(&jam.ok_or(JamErr::NotFound)?)?;
    let members = sqlx::query(
        "SELECT m.user_id, u.name FROM jam_members m JOIN users u ON u.id=m.user_id \
         WHERE m.jam_id=$1 AND m.left_at IS NULL ORDER BY (m.role='host') DESC, m.joined_at, m.user_id",
    )
    .bind(jam.id)
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|row| Ok(json!({"userId": row.try_get::<Uuid, _>("user_id")?, "name": row.try_get::<String, _>("name")?})))
    .collect::<Result<Vec<_>, sqlx::Error>>()?;
    Ok(json!({
        "id": jam.id,
        "name": jam.name,
        "hostId": jam.host_id,
        "guestsCanAdd": jam.settings.guests_can_add,
        "members": members,
    }))
}

async fn join_jam(state: &State, user: Uuid, code: &str) -> Res<Value> {
    let code = normalize_code(code).ok_or(JamErr::NotFound)?;
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    lock_user(&mut tx, user).await?;
    let mut touched = sweep_expired(&mut tx, now).await?;
    let id: Uuid = sqlx::query_scalar(
        "SELECT id FROM jams WHERE code=$1 AND ended_at IS NULL AND expires_at>$2 FOR UPDATE",
    )
    .bind(&code)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(JamErr::NotFound)?;
    let already: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM jam_members WHERE jam_id=$1 AND user_id=$2 AND left_at IS NULL)",
    )
    .bind(id)
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if !already {
        touched.extend(leave_prior(&mut tx, user, now).await?);
        let members: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM jam_members WHERE jam_id=$1 AND left_at IS NULL",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if members >= MAX_MEMBERS {
            return Err(JamErr::Full);
        }
        sqlx::query(
            "INSERT INTO jam_members (jam_id, user_id, role, joined_at) VALUES ($1, $2, 'guest', $3) \
             ON CONFLICT (jam_id, user_id) DO UPDATE SET role='guest', joined_at=$3, left_at=NULL, \
             audio_device=NULL, audio_device_name=NULL",
        )
        .bind(id)
        .bind(user)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        touch(&mut tx, id, now).await?;
        touched.push(id);
    }
    sqlx::query("DELETE FROM member_invites WHERE user_id=$1 AND jam_id=$2").bind(user).bind(id).execute(&mut *tx).await?;
    let body = view(&mut tx, id, user, now).await?;
    tx.commit().await?;
    wake(touched);
    Ok(body)
}

enum Poll {
    Full(Value),
    Unchanged(Value),
    Wait,
}

async fn read_jam(
    state: &State,
    user: Uuid,
    id: Uuid,
    since: Option<i64>,
    wait: bool,
    seen: Option<i64>,
) -> Res<Value> {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let notify = notifier(id);
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let polled = {
            let now = Utc::now();
            let mut conn = state.db.acquire().await?;
            let revision = match member_jam(&mut conn, id, user, now, false).await {
                Ok((jam, _)) => jam.revision,
                Err(e) => return Err(e),
            };
            let reacted = seen.map(|seen| reactions_after(id, seen, now.timestamp_millis())).filter(|r| !r.is_empty());
            if since != Some(revision) {
                let mut body = view(&mut conn, id, user, now).await?;
                if let Some(reacted) = reacted {
                    body["reacted"] = reacted.into();
                }
                Poll::Full(body)
            } else if let Some(reacted) = reacted {
                Poll::Unchanged(
                    json!({"unchanged": true, "revision": revision, "serverNowMs": now.timestamp_millis(), "reacted": reacted}),
                )
            } else if wait && tokio::time::Instant::now() < deadline {
                Poll::Wait
            } else {
                Poll::Unchanged(
                    json!({"unchanged": true, "revision": revision, "serverNowMs": now.timestamp_millis()}),
                )
            }
        };
        match polled {
            Poll::Full(body) | Poll::Unchanged(body) => return Ok(body),
            Poll::Wait => {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                tokio::select! {
                    _ = &mut notified => {}
                    _ = tokio::time::sleep(remaining.min(RECHECK)) => {}
                }
            }
        }
    }
}

async fn leave_jam(state: &State, user: Uuid, id: Uuid, end_only: bool) -> Res<Value> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    let (_, is_host) = member_jam(&mut tx, id, user, now, true).await?;
    if end_only && !is_host {
        return Err(JamErr::Forbidden);
    }
    if end_only {
        end_jam(&mut tx, id, now).await?;
    } else {
        depart(&mut tx, id, user, now).await?;
    }
    tx.commit().await?;
    wake([id]);
    Ok(json!({"ok": true}))
}

enum QueueOp {
    Add { track_ids: Vec<Uuid>, play_next: bool },
    Remove(i64),
    Move(i64, usize),
    Replace { track_ids: Vec<Uuid>, start: usize },
    /// Drops everything after the playing song.
    Clear,
}

/// Adds playable songs for a member, or for a visitor by the name they typed. The caller holds the Jam's row lock.
async fn add_songs(
    conn: &mut PgConnection,
    jam: &JamRow,
    by: (Uuid, Option<&str>),
    now: DateTime<Utc>,
    wanted: &[Uuid],
    play_next: bool,
) -> Res<()> {
    let order = queue_order(&mut *conn, jam.id).await?;
    let current = jam.current.filter(|c| order.contains(c));
    if order.len() + wanted.len() > MAX_QUEUE {
        return Err(JamErr::Conflict("The Jam queue is full."));
    }
    let added = insert_songs(&mut *conn, jam.id, by.0, now, wanted, by.1).await?;
    let next = insert_entries(&order, current, &added, play_next);
    write_order(&mut *conn, &next).await?;
    if current.is_none() {
        let first = Playback {
            entry: next.first().copied(),
            playing: false,
            position_ms: 0,
            updated_at_ms: now.timestamp_millis(),
        };
        write_playback(conn, jam.id, &first).await?;
    }
    Ok(())
}

async fn queue_jam(state: &State, user: Uuid, id: Uuid, op: QueueOp) -> Res<Value> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    let (jam, is_host) = member_jam(&mut tx, id, user, now, true).await?;
    let order = queue_order(&mut tx, id).await?;
    let current = jam.current.filter(|c| order.contains(c));
    match op {
        QueueOp::Add { track_ids, play_next } => {
            if !may_add(is_host, jam.settings) {
                return Err(JamErr::Forbidden);
            }
            let wanted = playable(&mut tx, id, user, &track_ids).await?;
            add_songs(&mut tx, &jam, (user, None), now, &wanted, play_next).await?;
        }
        QueueOp::Clear => {
            if !may_control(is_host, jam.settings) {
                return Err(JamErr::Forbidden);
            }
            let keep = current.and_then(|c| order.iter().position(|e| *e == c)).map_or(0, |at| at + 1);
            let dropped: Vec<i64> = order[keep..].to_vec();
            sqlx::query("DELETE FROM jam_queue WHERE jam_id=$1 AND entry_id=ANY($2)")
                .bind(id)
                .bind(&dropped)
                .execute(&mut *tx)
                .await?;
            if current.is_none() {
                write_playback(&mut tx, id, &Playback { entry: None, playing: false, position_ms: 0, updated_at_ms: now.timestamp_millis() }).await?;
            }
        }
        QueueOp::Replace { track_ids, start } => {
            if !may_control(is_host, jam.settings) {
                return Err(JamErr::Forbidden);
            }
            let wanted = playable(&mut tx, id, user, &track_ids).await?;
            // The requested start may itself be unavailable; begin at the first playable song at or after it.
            let begin = track_ids
                .iter()
                .skip(start)
                .find_map(|t| wanted.iter().position(|w| w == t))
                .unwrap_or(0);
            sqlx::query("DELETE FROM jam_queue WHERE jam_id=$1").bind(id).execute(&mut *tx).await?;
            let added = insert_songs(&mut tx, id, user, now, &wanted, None).await?;
            write_order(&mut tx, &added).await?;
            let first = Playback {
                entry: added.get(begin).copied(),
                playing: true,
                position_ms: 0,
                updated_at_ms: now.timestamp_millis(),
            };
            write_playback(&mut tx, id, &first).await?;
        }
        QueueOp::Remove(entry) | QueueOp::Move(entry, _) => {
            // A visitor's song is nobody's: only the host may change it.
            let added_by: Option<Uuid> =
                sqlx::query_scalar("SELECT CASE WHEN visitor_name IS NULL THEN added_by END FROM jam_queue WHERE entry_id=$1 AND jam_id=$2")
                    .bind(entry)
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(JamErr::NotFound)?;
            if !may_edit_entry(is_host, jam.settings, added_by.unwrap_or_default(), user) {
                return Err(JamErr::Forbidden);
            }
            if let QueueOp::Move(_, to) = op {
                let next = move_entry(&order, entry, to).ok_or(JamErr::NotFound)?;
                write_order(&mut tx, &next).await?;
            } else {
                let (next, new_current) =
                    remove_entry(&order, current, entry).ok_or(JamErr::NotFound)?;
                sqlx::query("DELETE FROM jam_queue WHERE entry_id=$1 AND jam_id=$2")
                    .bind(entry)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                write_order(&mut tx, &next).await?;
                if current == Some(entry) {
                    let replaced = Playback {
                        entry: new_current,
                        // Without a song after it the music stops, rather than playing the one before again.
                        playing: jam.playing && order.last() != Some(&entry),
                        position_ms: 0,
                        updated_at_ms: now.timestamp_millis(),
                    };
                    write_playback(&mut tx, id, &replaced).await?;
                }
            }
        }
    }
    touch(&mut tx, id, now).await?;
    let body = view(&mut tx, id, user, now).await?;
    tx.commit().await?;
    wake([id]);
    Ok(body)
}

async fn playback_jam(state: &State, user: Uuid, id: Uuid, action: Action) -> Res<Value> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    let (jam, is_host) = member_jam(&mut tx, id, user, now, true).await?;
    if action.needs_control() && !may_control(is_host, jam.settings) {
        return Err(JamErr::Forbidden);
    }
    let order = queue_order(&mut tx, id).await?;
    let changed = apply(&jam.playback(&order), &order, action, now.timestamp_millis())
        .map_err(|()| JamErr::Invalid)?;
    if let Some(next) = &changed {
        write_playback(&mut tx, id, next).await?;
        touch(&mut tx, id, now).await?;
    }
    let body = view(&mut tx, id, user, now).await?;
    tx.commit().await?;
    if changed.is_some() {
        wake([id]);
    }
    Ok(body)
}

struct SettingsPatch {
    name: Option<String>,
    guests_can_add: Option<bool>,
    guests_can_control: Option<bool>,
    visitors_can_add: Option<bool>,
}

async fn host_jam(state: &State, user: Uuid, id: Uuid, change: HostChange) -> Res<Value> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    let (_, is_host) = member_jam(&mut tx, id, user, now, true).await?;
    if !is_host {
        return Err(JamErr::Forbidden);
    }
    match change {
        HostChange::Settings(patch) => {
            sqlx::query(
                "UPDATE jams SET name=coalesce($2, name), guests_can_add=coalesce($3, guests_can_add), \
                 guests_can_control=coalesce($4, guests_can_control), \
                 visitors_can_add=coalesce($5, visitors_can_add) WHERE id=$1",
            )
            .bind(id)
            .bind(patch.name)
            .bind(patch.guests_can_add)
            .bind(patch.guests_can_control)
            .bind(patch.visitors_can_add)
            .execute(&mut *tx)
            .await?;
        }
        HostChange::RotateCode => replace_code(&mut tx, id).await?,
        HostChange::Remove(target) => {
            if target == user {
                return Err(JamErr::Invalid);
            }
            if leave_member(&mut tx, id, target, now).await? == 0 {
                return Err(JamErr::NotFound);
            }
            // Otherwise they could walk straight back in.
            replace_code(&mut tx, id).await?;
            sqlx::query("DELETE FROM member_invites WHERE user_id=$1 AND jam_id=$2").bind(target).bind(id).execute(&mut *tx).await?;
        }
    }
    touch(&mut tx, id, now).await?;
    let body = view(&mut tx, id, user, now).await?;
    tx.commit().await?;
    wake([id]);
    Ok(body)
}

enum HostChange {
    Settings(SettingsPatch),
    RotateCode,
    Remove(Uuid),
}

// ---- Handlers -------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JoinBody {
    code: String,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum QueueBody {
    Add {
        #[serde(rename = "trackIds")]
        track_ids: Vec<String>,
        #[serde(rename = "playNext", default)]
        play_next: Option<bool>,
    },
    Clear,
    Remove {
        #[serde(rename = "entryId")]
        entry_id: i64,
    },
    Move {
        #[serde(rename = "entryId")]
        entry_id: i64,
        #[serde(rename = "toIndex")]
        to_index: usize,
    },
    Replace {
        #[serde(rename = "trackIds")]
        track_ids: Vec<String>,
        #[serde(rename = "startIndex", default)]
        start_index: Option<usize>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PlaybackBody {
    action: String,
    position_ms: Option<i64>,
    entry_id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReactBody {
    emoji: String,
    /// The device that sent it, which has shown it already.
    from: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SettingsBody {
    name: Option<String>,
    guests_can_add: Option<bool>,
    guests_can_control: Option<bool>,
    visitors_can_add: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeBody {
    rotate: bool,
}

fn parse_action(body: &PlaybackBody) -> Result<Action, JamErr> {
    let position = body
        .position_ms
        .map(|p| (0..=MAX_POSITION_MS).contains(&p).then_some(p).ok_or(JamErr::Invalid))
        .transpose()?;
    Ok(match (body.action.as_str(), body.entry_id) {
        ("play", _) => Action::Play(position),
        ("pause", _) => Action::Pause,
        ("seek", _) => Action::Seek(position.ok_or(JamErr::Invalid)?),
        ("next", _) => Action::Next,
        ("previous", _) => Action::Previous,
        ("jump", Some(id)) => Action::Jump(id),
        ("ended", Some(id)) => Action::Ended(id),
        _ => return Err(JamErr::Invalid),
    })
}

fn parse_queue(body: QueueBody) -> Result<QueueOp, JamErr> {
    Ok(match body {
        QueueBody::Add { track_ids, play_next } => {
            if track_ids.is_empty() || track_ids.len() > MAX_SONGS {
                return Err(JamErr::Invalid);
            }
            let mut seen = HashSet::new();
            let mut ids = Vec::with_capacity(track_ids.len());
            for raw in &track_ids {
                let id = routes::uuid(raw).ok_or(JamErr::Invalid)?;
                if seen.insert(id) {
                    ids.push(id);
                }
            }
            QueueOp::Add { track_ids: ids, play_next: play_next.unwrap_or(false) }
        }
        QueueBody::Replace { track_ids, start_index } => {
            if track_ids.is_empty() || track_ids.len() > MAX_SONGS {
                return Err(JamErr::Invalid);
            }
            let mut ids = Vec::with_capacity(track_ids.len());
            for raw in &track_ids {
                ids.push(routes::uuid(raw).ok_or(JamErr::Invalid)?);
            }
            QueueOp::Replace { track_ids: ids, start: start_index.unwrap_or(0) }
        }
        QueueBody::Clear => QueueOp::Clear,
        QueueBody::Remove { entry_id } => QueueOp::Remove(entry_id),
        QueueBody::Move { entry_id, to_index } => QueueOp::Move(entry_id, to_index),
    })
}

fn no_query(request: &Request) -> Result<(), Response> {
    if request.uri().query().is_some() {
        return Err(JamErr::Invalid.response());
    }
    Ok(())
}

macro_rules! try_response {
    ($e:expr) => {
        match $e {
            Ok(value) => value,
            Err(response) => return response,
        }
    };
}

async fn create(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-create", 10))).await);
    try_response!(no_query(&request));
    let body: CreateBody = try_response!(routes::body(&state, &session, request).await);
    let name = match body.name.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(name) => Some(try_response!(clean_name(name).ok_or_else(|| JamErr::Invalid.response()))),
    };
    reply(&state, &session, StatusCode::CREATED, create_jam(&state, session.user_id, name)).await
}

async fn current(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), None).await);
    try_response!(no_query(&request));
    try_response!(routes::empty_body(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, current_jam(&state, session.user_id)).await
}

async fn join(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-join", 20))).await);
    try_response!(no_query(&request));
    let body: JoinBody = try_response!(routes::body(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, join_jam(&state, session.user_id, &body.code)).await
}

async fn preview(AxumState(state): AxumState<State>, Path(code): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-preview", 60))).await);
    try_response!(no_query(&request));
    try_response!(routes::empty_body(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, preview_jam(&state, &code)).await
}

async fn read(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), None).await);
    let id = try_response!(parse_id(&id));
    let (mut since, mut wait, mut seen) = (None, false, None);
    for pair in request.uri().query().unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        match pair.split_once('=') {
            Some(("since", value)) => match value.parse::<i64>() {
                Ok(v) if v >= 0 => since = Some(v),
                _ => return JamErr::Invalid.response(),
            },
            Some(("seen", value)) => match value.parse::<i64>() {
                Ok(v) if v >= 0 => seen = Some(v),
                _ => return JamErr::Invalid.response(),
            },
            Some(("wait", "1")) => wait = true,
            Some(("wait", "0")) => {}
            _ => return JamErr::Invalid.response(),
        }
    }
    try_response!(routes::empty_body(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, read_jam(&state, session.user_id, id, since, wait, seen)).await
}

async fn simple(
    state: State,
    id: String,
    request: Request,
    end_only: bool,
) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-write", 120))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    try_response!(drain(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, leave_jam(&state, session.user_id, id, end_only)).await
}

async fn leave(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    simple(state, id, request, false).await
}

async fn end(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    simple(state, id, request, true).await
}

async fn queue(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-write", 120))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    let body: QueueBody = try_response!(routes::body(&state, &session, request).await);
    let op = try_response!(parse_queue(body).map_err(JamErr::response));
    reply(&state, &session, StatusCode::OK, queue_jam(&state, session.user_id, id, op)).await
}

async fn playback(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-playback", 240))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    let body: PlaybackBody = try_response!(routes::body(&state, &session, request).await);
    let action = try_response!(parse_action(&body).map_err(JamErr::response));
    reply(&state, &session, StatusCode::OK, playback_jam(&state, session.user_id, id, action)).await
}

async fn react_jam(state: &State, user: Uuid, id: Uuid, emoji: &'static str, from: String) -> Res<Value> {
    let now = Utc::now();
    let mut conn = state.db.acquire().await?;
    member_jam(&mut conn, id, user, now, false).await?;
    push_reaction(id, emoji, from, now.timestamp_millis());
    wake([id]);
    Ok(json!({"ok": true}))
}

async fn react(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-react", 120))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    let body: ReactBody = try_response!(routes::body(&state, &session, request).await);
    let emoji = REACTIONS.into_iter().find(|e| *e == body.emoji);
    let (Some(emoji), true) = (emoji, body.from.len() <= 64) else {
        return JamErr::Invalid.response();
    };
    reply(&state, &session, StatusCode::OK, react_jam(&state, session.user_id, id, emoji, body.from)).await
}

async fn settings(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-write", 120))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    let body: SettingsBody = try_response!(routes::body(&state, &session, request).await);
    let name = match body.name {
        Some(name) => Some(try_response!(clean_name(&name).ok_or_else(|| JamErr::Invalid.response()))),
        None => None,
    };
    if name.is_none() && body.guests_can_add.is_none() && body.guests_can_control.is_none() && body.visitors_can_add.is_none() {
        return JamErr::Invalid.response();
    }
    let patch = SettingsPatch {
        name,
        guests_can_add: body.guests_can_add,
        guests_can_control: body.guests_can_control,
        visitors_can_add: body.visitors_can_add,
    };
    reply(&state, &session, StatusCode::OK, host_jam(&state, session.user_id, id, HostChange::Settings(patch))).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AudioDeviceBody {
    device_id: String,
    name: String,
}

/// Each member plays the Jam's audio on at most one browser; without one they just add songs.
async fn claim_audio(state: &State, user: Uuid, id: Uuid, device: Option<String>, name: String) -> Res<Value> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    member_jam(&mut tx, id, user, now, true).await?;
    sqlx::query(
        "UPDATE jam_members SET audio_device=$3, audio_device_name=$4 \
         WHERE jam_id=$1 AND user_id=$2 AND left_at IS NULL AND audio_device IS DISTINCT FROM $3",
    )
    .bind(id)
    .bind(user)
    .bind(&device)
    .bind(&name)
    .execute(&mut *tx)
    .await?;
    touch(&mut tx, id, now).await?;
    let body = view(&mut tx, id, user, now).await?;
    tx.commit().await?;
    wake([id]);
    Ok(body)
}

async fn audio_device(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-write", 120))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    let body: AudioDeviceBody = try_response!(routes::body(&state, &session, request).await);
    let device = body.device_id.trim().to_owned();
    let name = body.name.trim().to_owned();
    // An empty device id releases the claim.
    if device.chars().count() > 64 || device.chars().any(char::is_control) || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return JamErr::Invalid.response();
    }
    reply(&state, &session, StatusCode::OK, claim_audio(&state, session.user_id, id, (!device.is_empty()).then_some(device), name)).await
}

async fn rotate_code(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-write", 120))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    let body: CodeBody = try_response!(routes::body(&state, &session, request).await);
    if !body.rotate {
        return JamErr::Invalid.response();
    }
    reply(&state, &session, StatusCode::OK, host_jam(&state, session.user_id, id, HostChange::RotateCode)).await
}

async fn remove_member(
    AxumState(state): AxumState<State>,
    Path((id, target)): Path<(String, String)>,
    request: Request,
) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("jam-write", 120))).await);
    let id = try_response!(parse_id(&id));
    let target = try_response!(parse_id(&target));
    try_response!(no_query(&request));
    try_response!(drain(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, host_jam(&state, session.user_id, id, HostChange::Remove(target))).await
}

// ---- Visitors: people without an account, who hold nothing but the code ----

/// The Jam a code opens, and whether visitors may add songs to it now.
async fn visited_jam(conn: &mut PgConnection, code: &str, lock: bool) -> Res<(JamRow, bool)> {
    let code = normalize_code(code).ok_or(JamErr::NotFound)?;
    let sql = format!(
        "SELECT {JAM_COLUMNS} FROM jams WHERE code=$1 AND ended_at IS NULL AND expires_at>$2{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    let jam = sqlx::query(&sql).bind(&code).bind(Utc::now()).fetch_optional(conn).await?;
    let jam = jam_row(&jam.ok_or(JamErr::NotFound)?)?;
    let open = jam.visitors_can_add && jam.settings.guests_can_add;
    Ok((jam, open))
}

/// The playing song and what comes after it, with first names only.
async fn visit_jam(state: &State, code: &str) -> Res<Value> {
    let mut conn = state.db.acquire().await?;
    let (jam, open) = visited_jam(&mut conn, code, false).await?;
    if !open {
        return Ok(json!({"open": false}));
    }
    let host: String = sqlx::query_scalar("SELECT name FROM users WHERE id=$1").bind(jam.host_id).fetch_one(&mut *conn).await?;
    let queue = sqlx::query(
        "SELECT q.entry_id, q.track_id, t.title, t.artist, \
         (coalesce(t.existing_library_key,'') <> '' OR coalesce(t.artwork_url,'') <> '' OR \
          coalesce(t.youtube_video_id,'') <> '' OR coalesce(t.mb_release_group_id,'') <> '') AS has_artwork, coalesce(t.explicit,false) AS explicit, \
         u.name AS added_by_name, q.visitor_name \
         FROM jam_queue q JOIN tracks t ON t.id=q.track_id JOIN users u ON u.id=q.added_by \
         WHERE q.jam_id=$1 AND q.position >= coalesce((SELECT position FROM jam_queue WHERE jam_id=$1 AND entry_id=$2), 0) \
         ORDER BY q.position, q.entry_id LIMIT $3",
    )
    .bind(jam.id)
    .bind(jam.current)
    .bind(VISITOR_SONGS)
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|row| {
        let (entry, track): (i64, Uuid) = (row.try_get("entry_id")?, row.try_get("track_id")?);
        Ok(json!({
            "entryId": entry,
            "current": jam.current == Some(entry),
            "title": row.try_get::<String, _>("title")?,
            "artist": row.try_get::<String, _>("artist")?,
            "artworkUrl": row.try_get::<bool, _>("has_artwork")?.then(|| format!("/api/artwork/{track}")),
            "explicit": row.try_get::<bool, _>("explicit")?,
            "addedBy": match row.try_get::<Option<String>, _>("visitor_name")? {
                Some(name) => name,
                None => first_name(&row.try_get::<String, _>("added_by_name")?),
            },
        }))
    })
    .collect::<Result<Vec<_>, sqlx::Error>>()?;
    Ok(json!({"open": true, "name": jam.name, "hostName": first_name(&host), "playing": jam.playing, "queue": queue}))
}

async fn visitor_add(state: &State, code: &str, name: &str, track: Uuid) -> Res<Value> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    let (jam, open) = visited_jam(&mut tx, code, true).await?;
    if !open {
        return Err(JamErr::Forbidden);
    }
    // Asked as nobody: the host's private upload is then refused like a song that doesn't exist.
    let wanted = playable(&mut tx, jam.id, Uuid::nil(), &[track]).await?;
    add_songs(&mut tx, &jam, (jam.host_id, Some(name)), now, &wanted, false).await?;
    touch(&mut tx, jam.id, now).await?;
    tx.commit().await?;
    wake([jam.id]);
    Ok(json!({"ok": true}))
}

/// Visitors have no account to count by, so their requests count by address.
fn visitor(state: &State, request: &Request) -> Result<std::net::IpAddr, Response> {
    let mutation = request.method() != Method::GET && request.method() != Method::HEAD;
    if !browser_auth::origin_allowed(state, request.headers(), mutation) {
        return Err(error(StatusCode::FORBIDDEN, "Request origin not allowed."));
    }
    let policy = request.extensions().get::<browser_library::LibraryIpPolicy>().copied().unwrap_or_default();
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|info| info.0);
    browser_library::client_ip(policy, request.headers(), peer).map_err(|status| error(status, "Invalid Jam request."))
}

async fn visitor_limit(state: &State, name: &str, ip: std::net::IpAddr, max: i64) -> Result<(), Response> {
    match limit(state, &format!("{name}:{ip}"), max, 60).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(error(StatusCode::TOO_MANY_REQUESTS, "That’s a lot at once. Wait a moment and try again.")),
        Err(()) => Err(unavailable()),
    }
}

fn plain(result: Res<Value>) -> Response {
    result.map_or_else(JamErr::response, |body| Json(body).into_response())
}

async fn visit(AxumState(state): AxumState<State>, Path(code): Path<String>, request: Request) -> Response {
    // A whole party may share one address.
    let ip = try_response!(visitor(&state, &request));
    try_response!(visitor_limit(&state, "jam-visit", ip, 300).await);
    try_response!(no_query(&request));
    plain(visit_jam(&state, &code).await)
}

/// The library search visitors of the public library use, open to a Jam's visitors even where that one is off.
async fn visit_search(AxumState(state): AxumState<State>, Path(code): Path<String>, request: Request) -> Response {
    let ip = try_response!(visitor(&state, &request));
    try_response!(visitor_limit(&state, "jam-visit-search", ip, 240).await);
    let open = match state.db.acquire().await {
        Ok(mut conn) => visited_jam(&mut conn, &code, false).await,
        Err(e) => Err(e.into()),
    };
    match open {
        Ok((_, true)) => browser_library::library(AxumState(state), request).await,
        Ok((_, false)) => JamErr::Forbidden.response(),
        Err(e) => e.response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct VisitorBody {
    name: String,
    track_id: String,
}

async fn visit_add(AxumState(state): AxumState<State>, Path(code): Path<String>, request: Request) -> Response {
    let ip = try_response!(visitor(&state, &request));
    try_response!(visitor_limit(&state, "jam-visit-add", ip, 60).await);
    try_response!(no_query(&request));
    if !browser_auth::json_content_type(request.headers()) {
        return JamErr::Invalid.response();
    }
    let body = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 1024)).await {
        Ok(Ok(bytes)) => serde_json::from_slice::<VisitorBody>(&bytes).ok(),
        _ => None,
    };
    let asked = body.and_then(|b| Some((clean_name(&b.name)?, routes::uuid(&b.track_id)?)));
    let Some((name, track)) = asked else {
        return JamErr::Invalid.response();
    };
    plain(visitor_add(&state, &code, &name, track).await)
}
