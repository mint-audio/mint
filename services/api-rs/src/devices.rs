//! Device registration, control and handoff HTTP routes.
use std::{collections::HashSet, time::Duration};

use axum::{
    body::to_bytes,
    extract::{Path, Request, State as AxumState},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, RngCore};
use serde_json::{json, Map, Value};
use sha2::Sha256;
use sqlx::{postgres::PgRow, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::{
    browser_auth, browser_session,
    device_commands::{self, CommandError},
    device_poll, error, guarded_playback_mutation, hash, limit, music_state_routes, unavailable,
    Engine, PlaybackSession, State, IO_TIMEOUT, URL_SAFE_NO_PAD,
};

const BODY_LIMIT: usize = 3 * 1024 * 1024;
const MAX_SAFE_INT: f64 = 9_007_199_254_740_991.0;

type Tx = Transaction<'static, Postgres>;

fn device_session<'a>(
    state: &'a State,
    request: &Request,
) -> impl std::future::Future<Output = Result<PlaybackSession, Response>> + Send + 'a {
    let headers = request.headers().clone();
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    async move {
        if !browser_auth::origin_allowed(state, &headers, method != Method::GET)
            || headers.get_all("sec-fetch-site").iter().any(|value| {
                value.to_str().map_or(true, |v| {
                    v.split(',')
                        .any(|site| site.trim().eq_ignore_ascii_case("cross-site"))
                })
            })
        {
            return Err(error(StatusCode::FORBIDDEN, "Same-origin requests only."));
        }
        if method != Method::GET && !browser_auth::json_content_type(&headers) {
            return Err(error(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Send JSON for device actions.",
            ));
        }
        let session = browser_session(state, &headers, "Approved membership required.").await?;
        if headers.contains_key(header::AUTHORIZATION) {
            return Err(error(
                StatusCode::FORBIDDEN,
                "Browser credentials required.",
            ));
        }
        // Separate heartbeat/read traffic from mutations so normal polling does not
        // consume the admission budget for commands.
        let (class, max) = if path.ends_with("/poll") {
            ("poll", 1800)
        } else if path.ends_with("/position") {
            ("preview", 900)
        } else if method == Method::GET {
            ("read", 1800)
        } else {
            ("write", 120)
        };
        match limit(
            state,
            &format!("browser-device:{class}:{}", session.hash),
            max,
            60,
        )
        .await
        {
            Ok(true) => Ok(session),
            Ok(false) => Err(error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many device requests. Try again shortly.",
            )),
            Err(()) => Err(unavailable()),
        }
    }
}

fn integer(value: Option<&Value>, min: f64, max: f64) -> bool {
    value
        .and_then(Value::as_f64)
        .is_some_and(|n| n.is_finite() && n.fract() == 0.0 && n >= min && n <= max)
}
fn number(value: Option<&Value>, max: f64) -> bool {
    value
        .and_then(Value::as_f64)
        .is_some_and(|n| n.is_finite() && n >= 0.0 && n <= max)
}
fn uuid(value: &Value) -> bool {
    value.as_str().and_then(music_state_routes::uuid).is_some()
}
fn valid_state(value: &Value) -> Option<Value> {
    let input = value.as_object()?;
    for key in ["playing", "shuffle"] {
        input.get(key)?.as_bool()?;
    }
    for (key, max) in [
        ("time", 604800.0),
        ("duration", 604800.0),
        ("volume", 100.0),
    ] {
        if !number(input.get(key), max) {
            return None;
        }
    }
    if !integer(input.get("currentIndex"), 0.0, 49999.0) || !integer(input.get("repeat"), 0.0, 2.0)
    {
        return None;
    }
    let queue = input.get("queue")?.as_array()?;
    if queue.len() > 50_000 || !queue.iter().all(uuid) {
        return None;
    }
    let track = input.get("trackId")?;
    if !track.is_null() && !uuid(track) {
        return None;
    }
    let index = input
        .get("currentIndex")?
        .as_u64()
        .or_else(|| input.get("currentIndex")?.as_f64().map(|n| n as u64))?
        as usize;
    if (!queue.is_empty() && index >= queue.len())
        || queue.get(index).unwrap_or(&Value::Null) != track
    {
        return None;
    }
    let entries = match input.get("queueEntryIds") {
        Some(Value::Null) | None => None,
        Some(v) => {
            let a = v.as_array()?;
            if a.len() > 100 || !a.iter().all(uuid) {
                return None;
            }
            Some(a)
        }
    };
    let mut context_clean = None;
    if let Some(context) = input.get("queueContext").filter(|v| !v.is_null()) {
        let c = context.as_object()?;
        if !uuid(c.get("id")?)
            || !integer(c.get("total"), 0.0, MAX_SAFE_INT)
            || !integer(c.get("revision"), 1.0, MAX_SAFE_INT)
            || !integer(c.get("offset"), 0.0, MAX_SAFE_INT)
            || !integer(c.get("position"), 0.0, MAX_SAFE_INT)
            || c.get("shuffle")?.as_bool().is_none()
        {
            return None;
        }
        let offset = c.get("offset")?.as_f64()?;
        let position = c.get("position")?.as_f64()?;
        let total = c.get("total")?.as_f64()?;
        let e = entries?;
        if position != offset + index as f64
            || offset + queue.len() as f64 > total
            || c.get("shuffle") != input.get("shuffle")
            || e.len() != queue.len()
            || e.iter()
                .filter_map(Value::as_str)
                .collect::<HashSet<_>>()
                .len()
                != e.len()
        {
            return None;
        }
        let mut clean = Map::new();
        for key in ["id", "total", "revision", "offset", "position", "shuffle"] {
            clean.insert(key.into(), c.get(key)?.clone());
        }
        context_clean = Some(Value::Object(clean));
    }
    let mut clean = Map::new();
    for key in [
        "playing",
        "time",
        "duration",
        "volume",
        "trackId",
        "currentIndex",
        "shuffle",
        "repeat",
        "queue",
    ] {
        clean.insert(key.into(), input.get(key)?.clone());
    }
    // UTC milliseconds at which uninterrupted playback ends; lets listeners anchor their clocks.
    if let Some(v) = input
        .get("endsAt")
        .filter(|v| v.as_f64().is_some_and(f64::is_finite))
    {
        clean.insert("endsAt".into(), v.clone());
    }
    // Missing means this device has no sleep timer, so others don't offer one.
    if let Some(v) = input
        .get("sleepAt")
        .filter(|v| v.is_null() || v.is_number())
    {
        clean.insert("sleepAt".into(), v.clone());
    }
    if let Some(v) = input.get("queueContext") {
        clean.insert(
            "queueContext".into(),
            context_clean.unwrap_or_else(|| v.clone()),
        );
    }
    if let Some(v) = input.get("queueEntryIds") {
        clean.insert("queueEntryIds".into(), v.clone());
    }
    Some(Value::Object(clean))
}
fn parse_registration(value: Value) -> Option<(String, Value)> {
    let object = value.as_object()?;
    let name = object.get("name")?.as_str()?.trim();
    if name.is_empty() || name.encode_utf16().count() > 80 {
        return None;
    }
    // Every session device is stored as a web one, whatever it says it is.
    if !matches!(
        object.get("kind").map(Value::as_str),
        None | Some(Some("native" | "web"))
    ) {
        return None;
    }
    Some((name.to_owned(), valid_state(object.get("state")?)?))
}
fn device(row: PgRow) -> Result<Value, sqlx::Error> {
    let mut state: Value = row.try_get::<sqlx::types::Json<Value>, _>("state")?.0;
    let next = device_poll::next_id(&state);
    let obj = state
        .as_object_mut()
        .ok_or(sqlx::Error::Protocol("invalid device state".into()))?;
    obj.insert("nextId".into(), next);
    let queue = obj
        .remove("queue")
        .ok_or(sqlx::Error::Protocol("invalid device queue".into()))?;
    let length = obj
        .get("queueContext")
        .and_then(|c| c.get("total"))
        .cloned()
        .unwrap_or_else(|| json!(queue.as_array().map_or(0, Vec::len)));
    obj.insert("queueLength".into(), length);
    let seen: DateTime<Utc> = row.try_get("last_seen_at")?;
    Ok(
        json!({"id": row.try_get::<Uuid,_>("id")?, "name":row.try_get::<String,_>("name")?, "kind":row.try_get::<String,_>("kind")?, "state":state, "online":row.try_get::<bool,_>("online")?, "lastSeenAt":seen.to_rfc3339_opts(SecondsFormat::Millis,true)}),
    )
}
async fn prepare(tx: &mut Tx, user: Uuid) -> Result<(), sqlx::Error> {
    // Rust writers serialize with each other; the guard's shared user lock also
    // excludes Next.js writers, which lock that same user FOR UPDATE.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 773))")
        .bind(user.to_string())
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM connected_devices WHERE user_id=$1 AND (revoked_at < clock_timestamp() OR (kind='web' AND (auth_session_id IS NULL OR last_seen_at < clock_timestamp()-interval '25 seconds')) OR (kind='native' AND last_connected_at < clock_timestamp()-interval '30 days'))")
        .bind(user).execute(&mut **tx).await?;
    Ok(())
}
const VIEW: &str = "d.id,d.name,d.kind,d.state,d.last_seen_at,COALESCE(d.revoked_at IS NULL AND d.auth_session_id IS NOT NULL AND d.last_seen_at >= clock_timestamp()-interval '25 seconds' AND s.expires_at > clock_timestamp(),false) AS online";

pub(super) async fn reject_head() -> Response {
    error(StatusCode::NOT_FOUND, "Device route not found.")
}

/// Devices playing together measure the server's clock with this. It answers before anything slow, so the round trip
/// is all that separates the two clocks.
pub(super) async fn clock() -> Json<Value> {
    Json(json!({"now": Utc::now().timestamp_micros() as f64 / 1000.0}))
}

pub(super) async fn list(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match device_session(&state, &request).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let user = session.user_id;
    match guarded_playback_mutation(&state, &session, Duration::from_secs(30), None, move |tx| Box::pin(async move {
        prepare(tx, user).await?;
        let query = format!("SELECT {VIEW} FROM connected_devices d LEFT JOIN sessions s ON s.id=d.auth_session_id WHERE d.user_id=$1 AND d.revoked_at IS NULL AND (d.kind='native' OR s.expires_at>clock_timestamp()) ORDER BY d.last_seen_at DESC LIMIT 30");
        let rows = sqlx::query(&query).bind(user).fetch_all(&mut **tx).await?;
        rows.into_iter().map(device).collect::<Result<Vec<_>, _>>()
    }), |_| unavailable()).await { Ok(v) => Json(v).into_response(), Err(r) => r }
}

/// What a device plays now and next, in queue order. `index` is the current song's place in the whole queue.
fn upcoming(state: &Value) -> Option<Value> {
    const SHOWN: usize = 200;
    let queue = state.get("queue")?.as_array()?;
    let current = state.get("currentIndex")?.as_f64()? as usize;
    let context = state.get("queueContext").filter(|c| !c.is_null());
    let (index, total) = match context {
        Some(c) => (c.get("position")?.clone(), c.get("total")?.clone()),
        None => (json!(current), json!(queue.len())),
    };
    let tracks: Vec<&Value> = queue.iter().skip(current).take(SHOWN).collect();
    Some(json!({"index":index,"total":total,"trackIds":tracks}))
}

pub(super) async fn queue(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = match device_session(&state, &request).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid_poll();
    };
    let user = session.user_id;
    match guarded_playback_mutation(&state, &session, Duration::from_secs(30), None, move |tx| Box::pin(async move {
        sqlx::query_scalar::<_, sqlx::types::Json<Value>>("SELECT state FROM connected_devices WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL")
            .bind(id).bind(user).fetch_optional(&mut **tx).await
    }), |_: sqlx::Error| unavailable()).await {
        Ok(Some(saved)) => upcoming(&saved.0).map_or_else(unavailable, |queue| Json(queue).into_response()),
        Ok(None) => error(StatusCode::NOT_FOUND, "Device not found."),
        Err(r) => r,
    }
}

pub(super) async fn register(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match device_session(&state, &request).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("application/json"))
    {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send JSON for device actions.",
        );
    }
    let body =
        match tokio::time::timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
            Ok(Ok(b)) => b,
            Ok(Err(_)) => return error(StatusCode::PAYLOAD_TOO_LARGE, "Request is too large."),
            Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "Request body timed out."),
        };
    let value: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid JSON."),
    };
    let Some((name, input)) = parse_registration(value) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Invalid device or party action.","details":["Invalid input"]})),
        )
            .into_response();
    };
    let user = session.user_id;
    let session_hash = session.hash.clone();
    let mut secret = [0u8; 32];
    OsRng.fill_bytes(&mut secret);
    let token = URL_SAFE_NO_PAD.encode(secret);
    let token_hash = hash(&token);
    match guarded_playback_mutation(&state, &session, Duration::from_secs(30), None, move |tx| Box::pin(async move {
        prepare(tx, user).await.map_err(|_| false)?;
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM connected_devices WHERE user_id=$1 AND revoked_at IS NULL").bind(user).fetch_one(&mut **tx).await.map_err(|_| false)?;
        if count >= 30 { return Err(true); }
        let id = sqlx::query_scalar::<_, Uuid>("INSERT INTO connected_devices(user_id,auth_session_id,token_hash,kind,name,state,last_seen_at,last_connected_at,heard_at) VALUES($1,$2,$3,'web',$5,$4,clock_timestamp(),clock_timestamp(),CASE WHEN $4::jsonb->>'playing'='true' THEN clock_timestamp() END) RETURNING id")
            .bind(user).bind(&session_hash).bind(&token_hash).bind(sqlx::types::Json(&input)).bind(&name).fetch_one(&mut **tx).await.map_err(|_| false)?;
        let query = format!("SELECT {VIEW} FROM connected_devices d LEFT JOIN sessions s ON s.id=d.auth_session_id WHERE d.id=$1");
        let row = sqlx::query(&query).bind(id).fetch_one(&mut **tx).await.map_err(|_| false)?;
        let mut result = device(row).map_err(|_| false)?;
        result["token"] = json!(token);
        Ok(result)
    }), |limit| if limit { error(StatusCode::TOO_MANY_REQUESTS, "Remove an old device before connecting another.") } else { unavailable() }).await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(), Err(r) => r
    }
}

#[derive(Debug)]
enum DisconnectError {
    NotFound,
    Forbidden,
    Database,
}

fn route_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn token_hash_matches(supplied_hash: &str, stored_hash: &str) -> bool {
    // Mac::verify_slice uses the crypto library's constant-time comparison.
    let mut supplied = Hmac::<Sha256>::new_from_slice(b"mint-device-receiver-comparison")
        .expect("HMAC accepts any key length");
    supplied.update(supplied_hash.as_bytes());
    let mut expected = Hmac::<Sha256>::new_from_slice(b"mint-device-receiver-comparison")
        .expect("HMAC accepts any key length");
    expected.update(stored_hash.as_bytes());
    supplied
        .verify_slice(&expected.finalize().into_bytes())
        .is_ok()
}

pub(super) async fn disconnect(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if request.method() != Method::POST || !route_uuid(&id) {
        return error(StatusCode::NOT_FOUND, "Device route not found.");
    }
    let session = match device_session(&state, &request).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("application/json"))
    {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send JSON for device actions.",
        );
    }
    let body =
        match tokio::time::timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
            Ok(Ok(b)) => b,
            Ok(Err(_)) => return error(StatusCode::PAYLOAD_TOO_LARGE, "Request is too large."),
            Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "Request body timed out."),
        };
    let input: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid JSON."),
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Invalid device or party action.","details":["Invalid input"]})),
        )
            .into_response();
    };
    let Some(token) = input
        .get("token")
        .and_then(Value::as_str)
        .filter(|v| (32..=100).contains(&v.encode_utf16().count()))
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Invalid device or party action.","details":["Invalid input"]})),
        )
            .into_response();
    };
    let receiver_hash = hash(token);
    let user = session.user_id;
    let session_hash = session.hash.clone();
    let mut secret = [0u8; 32];
    OsRng.fill_bytes(&mut secret);
    let replacement_hash = hash(&URL_SAFE_NO_PAD.encode(secret));
    match guarded_playback_mutation(&state, &session, Duration::from_secs(30), None, move |tx| Box::pin(async move {
        let row = sqlx::query("SELECT kind,auth_session_id,token_hash FROM connected_devices WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL FOR UPDATE")
            .bind(id).bind(user).fetch_optional(&mut **tx).await.map_err(|_| DisconnectError::Database)?
            .ok_or(DisconnectError::NotFound)?;
        let owner: Option<String> = row.try_get("auth_session_id").map_err(|_| DisconnectError::Database)?;
        let stored_hash: String = row.try_get("token_hash").map_err(|_| DisconnectError::Database)?;
        if owner.as_deref() != Some(&session_hash) || !token_hash_matches(&receiver_hash, &stored_hash) {
            return Err(DisconnectError::Forbidden);
        }
        sqlx::query("UPDATE party_sessions SET closed_at=clock_timestamp(),invite_hash=NULL WHERE device_id=$1")
            .bind(id).execute(&mut **tx).await.map_err(|_| DisconnectError::Database)?;
        let kind: String = row.try_get("kind").map_err(|_| DisconnectError::Database)?;
        if kind == "web" {
            sqlx::query("DELETE FROM connected_devices WHERE id=$1").bind(id).execute(&mut **tx).await.map_err(|_| DisconnectError::Database)?;
        } else {
            sqlx::query("UPDATE connected_devices SET last_seen_at=to_timestamp(0),auth_session_id=NULL,token_hash=$2 WHERE id=$1")
                .bind(id).bind(replacement_hash).execute(&mut **tx).await.map_err(|_| DisconnectError::Database)?;
            sqlx::query("UPDATE device_commands SET status='failed',error='Device disconnected.' WHERE device_id=$1 AND status IN ('pending','delivered')")
                .bind(id).execute(&mut **tx).await.map_err(|_| DisconnectError::Database)?;
        }
        Ok(())
    }), |e| match e {
        DisconnectError::NotFound => error(StatusCode::NOT_FOUND, "Device not found."),
        DisconnectError::Forbidden => error(StatusCode::FORBIDDEN, "This device belongs to another browser session."),
        DisconnectError::Database => unavailable(),
    }).await {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(r) => r,
    }
}

pub(super) async fn poll(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if request.method() != Method::POST || !route_uuid(&id) {
        return error(StatusCode::NOT_FOUND, "Device route not found.");
    }
    let session = match device_session(&state, &request).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("application/json"))
    {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send JSON for device actions.",
        );
    }
    let body =
        match tokio::time::timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
            Ok(Ok(b)) => b,
            Ok(Err(_)) => return error(StatusCode::PAYLOAD_TOO_LARGE, "Request is too large."),
            Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "Request body timed out."),
        };
    let input: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid JSON."),
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid_poll();
    };
    let wait = input.get("wait").and_then(Value::as_bool).unwrap_or(false);
    let (receiver_hash, heartbeat) = match device_poll::heartbeat(&input) {
        Ok(v) => v,
        Err(_) => return invalid_poll(),
    };
    let user = session.user_id;
    let mut result =
        match poll_once(&state, &session, user, id, &receiver_hash, Some(heartbeat)).await {
            Ok(result) => result,
            Err(response) => return response,
        };
    // Long poll: hold an idle request open and answer it with the command itself as soon as
    // one is queued, so a controller reaches this device in a single network trip.
    if wait && result["command"].is_null() && wait_for_command(&state, id).await {
        // A failed claim still wakes the device, whose next poll reports what is wrong.
        if let Ok(claimed) = poll_once(&state, &session, user, id, &receiver_hash, None).await {
            result = claimed;
        }
        result["wake"] = json!(true);
    }
    Json(result).into_response()
}

async fn poll_once(
    state: &State,
    session: &PlaybackSession,
    user: Uuid,
    id: Uuid,
    receiver_hash: &str,
    heartbeat: Option<device_poll::Heartbeat>,
) -> Result<Value, Response> {
    let session_hash = session.hash.clone();
    let receiver_hash = receiver_hash.to_owned();
    let redis = state.redis.clone();
    guarded_playback_mutation(
        state,
        session,
        Duration::from_secs(30),
        None,
        move |tx| {
            Box::pin(async move {
                device_poll::poll_in(
                    tx,
                    &redis,
                    user,
                    &session_hash,
                    id,
                    &receiver_hash,
                    heartbeat,
                )
                .await
            })
        },
        |e| match e {
            device_poll::PollError::Invalid => invalid_poll(),
            device_poll::PollError::NotFound => error(StatusCode::NOT_FOUND, "Device not found."),
            device_poll::PollError::Forbidden => error(
                StatusCode::FORBIDDEN,
                "This device belongs to another browser session.",
            ),
            device_poll::PollError::Unauthorized => {
                error(StatusCode::UNAUTHORIZED, "Approved membership required.")
            }
            device_poll::PollError::Unavailable => unavailable(),
        },
    )
    .await
}

/// Bumped after a command is queued or acknowledged, so waiting devices and controllers
/// wake at once instead of polling the database. Another API process's changes are still
/// seen through the slow fallback re-check.
static DEVICE_EPOCH: std::sync::LazyLock<tokio::sync::watch::Sender<u64>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::Sender::new(0));
const FALLBACK_CHECK: Duration = Duration::from_secs(2);

fn signal_devices() {
    DEVICE_EPOCH.send_modify(|epoch| *epoch = epoch.wrapping_add(1));
}

/// Waits until `ready` holds or `limit` passes, re-checking on every device signal.
async fn wait_until<F, Fut>(limit: Duration, mut ready: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + limit;
    let mut epoch = DEVICE_EPOCH.subscribe();
    loop {
        epoch.mark_unchanged();
        if ready().await {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        let _ = tokio::time::timeout(FALLBACK_CHECK.min(deadline - now), epoch.changed()).await;
    }
}

async fn wait_for_command(state: &State, id: Uuid) -> bool {
    wait_until(Duration::from_secs(10), || async {
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM device_commands c WHERE c.device_id=$1 AND c.status='pending' AND c.expires_at>clock_timestamp()) AND NOT EXISTS(SELECT 1 FROM device_commands c WHERE c.device_id=$1 AND c.status='delivered' AND c.expires_at>clock_timestamp())")
            .bind(id).fetch_one(&state.db).await.unwrap_or(true)
    })
    .await
}

pub(super) async fn acknowledge(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if request.method() != Method::POST || !route_uuid(&id) {
        return error(StatusCode::NOT_FOUND, "Device route not found.");
    }
    let session = match device_session(&state, &request).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("application/json"))
    {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send JSON for device actions.",
        );
    }
    let body =
        match tokio::time::timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
            Ok(Ok(b)) => b,
            Ok(Err(_)) => return error(StatusCode::PAYLOAD_TOO_LARGE, "Request is too large."),
            Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "Request body timed out."),
        };
    let input: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid JSON."),
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid_poll();
    };
    let ack = match device_commands::parse_ack(&input) {
        Ok(ack) => ack,
        Err(_) => return invalid_poll(),
    };
    let user = session.user_id;
    let session_hash = session.hash.clone();
    let redis = state.redis.clone();
    match guarded_playback_mutation(
        &state,
        &session,
        Duration::from_secs(30),
        None,
        move |tx| {
            Box::pin(async move {
                device_commands::acknowledge_in(tx, &redis, user, &session_hash, id, ack).await
            })
        },
        command_error,
    )
    .await
    {
        Ok(result) => {
            signal_devices();
            Json(result).into_response()
        }
        Err(response) => response,
    }
}

pub(super) async fn action_json(request: Request) -> Result<Value, Response> {
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("application/json"))
    {
        return Err(error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send JSON for device actions.",
        ));
    }
    if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|v| v > BODY_LIMIT as u64)
    {
        return Err(error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Request is too large.",
        ));
    }
    let body =
        match tokio::time::timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
            Ok(Ok(body)) => body,
            Ok(Err(_)) => {
                return Err(error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Request is too large.",
                ))
            }
            Err(_) => {
                return Err(error(
                    StatusCode::REQUEST_TIMEOUT,
                    "Request body timed out.",
                ))
            }
        };
    serde_json::from_slice(&body).map_err(|_| error(StatusCode::BAD_REQUEST, "Invalid JSON."))
}

fn input_uuid(input: &Value, key: &str) -> Option<Uuid> {
    input.get(key)?.as_str().and_then(music_state_routes::uuid)
}

pub(super) async fn transfer(AxumState(state): AxumState<State>, request: Request) -> Response {
    if request.method() != Method::POST {
        return error(StatusCode::NOT_FOUND, "Device route not found.");
    }
    let session = match device_session(&state, &request).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let input = match action_json(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let Some(destination) = input_uuid(&input, "destinationId") else {
        return invalid_poll();
    };
    let user = session.user_id;
    let session_hash = session.hash.clone();
    match guarded_playback_mutation(
        &state,
        &session,
        Duration::from_secs(30),
        None,
        move |tx| {
            Box::pin(async move {
                device_commands::transfer_in(tx, user, &session_hash, destination).await
            })
        },
        command_error,
    )
    .await
    {
        Ok(result) => {
            signal_devices();
            (StatusCode::ACCEPTED, Json(result)).into_response()
        }
        Err(response) => response,
    }
}

pub(super) async fn complete_transfer(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    if request.method() != Method::POST {
        return error(StatusCode::NOT_FOUND, "Device route not found.");
    }
    let session = match device_session(&state, &request).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let input = match action_json(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let Some(command) = input_uuid(&input, "commandId") else {
        return invalid_poll();
    };
    let user = session.user_id;
    let session_hash = session.hash.clone();
    match guarded_playback_mutation(
        &state,
        &session,
        Duration::from_secs(30),
        None,
        move |tx| {
            Box::pin(async move {
                device_commands::complete_transfer_in(tx, user, &session_hash, command).await
            })
        },
        command_error,
    )
    .await
    {
        Ok(result) => {
            signal_devices();
            (StatusCode::ACCEPTED, Json(result)).into_response()
        }
        Err(response) => response,
    }
}

pub(super) async fn handoff(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if request.method() != Method::POST || !route_uuid(&id) {
        return error(StatusCode::NOT_FOUND, "Device route not found.");
    }
    let session = match device_session(&state, &request).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let input = match action_json(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let Some(source) = music_state_routes::uuid(&id) else {
        return invalid_poll();
    };
    let Some(destination) = input_uuid(&input, "destinationId") else {
        return invalid_poll();
    };
    let Some(token) = input
        .get("token")
        .and_then(Value::as_str)
        .filter(|value| (32..=100).contains(&value.encode_utf16().count()))
    else {
        return invalid_poll();
    };
    let Some(playback) = input.get("state").cloned() else {
        return invalid_poll();
    };
    let receiver_hash = hash(token);
    let user = session.user_id;
    let session_hash = session.hash.clone();
    match guarded_playback_mutation(
        &state,
        &session,
        Duration::from_secs(30),
        None,
        move |tx| {
            Box::pin(async move {
                device_commands::handoff_in(
                    tx,
                    user,
                    &session_hash,
                    source,
                    &receiver_hash,
                    destination,
                    &playback,
                )
                .await
            })
        },
        command_error,
    )
    .await
    {
        Ok(result) => {
            signal_devices();
            (StatusCode::ACCEPTED, Json(result)).into_response()
        }
        Err(response) => response,
    }
}

pub(super) async fn browser_resume(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let response = async {
        if request.method() != Method::POST {
            return error(StatusCode::NOT_FOUND, "Action not found.");
        }
        let session = match device_session(&state, &request).await {
            Ok(session) => session,
            Err(response) => return response,
        };
        let input = match action_json(request).await {
            Ok(input) => input,
            Err(response) => return response,
        };
        if !input.as_object().is_some_and(|object| object.is_empty()) {
            return invalid_poll();
        }
        let Some(id) = music_state_routes::uuid(&id) else { return invalid_poll() };
        let user = session.user_id;
        let owner = session.hash.clone();
        let mut secret = [0u8; 32];
        if OsRng.try_fill_bytes(&mut secret).is_err() { return unavailable(); }
        let token = URL_SAFE_NO_PAD.encode(secret);
        let token_hash = hash(&token);
        match guarded_playback_mutation(&state, &session, Duration::from_secs(30), None, move |tx| Box::pin(async move {
            let updated = sqlx::query("UPDATE connected_devices SET token_hash=$4,last_seen_at=clock_timestamp() WHERE id=$1 AND user_id=$2 AND auth_session_id=$3 AND kind='web' AND revoked_at IS NULL AND last_seen_at>=clock_timestamp()-interval '25 seconds' RETURNING id")
                .bind(id).bind(user).bind(&owner).bind(&token_hash).fetch_optional(&mut **tx).await?;
            if updated.is_none() { return Ok::<_, sqlx::Error>(None); }
            let query = format!("SELECT {VIEW} FROM connected_devices d LEFT JOIN sessions s ON s.id=d.auth_session_id WHERE d.id=$1");
            let row = sqlx::query(&query).bind(id).fetch_one(&mut **tx).await?;
            let mut result = device(row)?;
            result["token"] = json!(token);
            Ok(Some(result))
        }), |_| unavailable()).await {
            Ok(Some(result)) => Json(result).into_response(),
            Ok(None) => error(StatusCode::NOT_FOUND, "Device not found."),
            Err(response) => response,
        }
    }.await;
    private_browser(response)
}

pub(super) async fn browser_position(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let response = async {
        if request.method() != Method::POST { return error(StatusCode::NOT_FOUND, "Action not found."); }
        let session = match device_session(&state, &request).await {
            Ok(session) => session,
            Err(response) => return response,
        };
        let input = match action_json(request).await {
            Ok(input) => input,
            Err(response) => return response,
        };
        let Some(id) = music_state_routes::uuid(&id) else { return invalid_poll() };
        if !number(input.get("time"), 604800.0) { return invalid_poll(); }
        let Some(scrubbing) = input.get("scrubbing").and_then(Value::as_bool) else { return invalid_poll() };
        let time = input["time"].clone();
        let user = session.user_id;
        let redis = state.redis.clone();
        match guarded_playback_mutation(&state, &session, Duration::from_secs(30), None, move |tx| Box::pin(async move {
            let row = sqlx::query("SELECT d.name,d.state FROM connected_devices d LEFT JOIN sessions s ON s.id=d.auth_session_id AND s.user_id=d.user_id WHERE d.id=$1 AND d.user_id=$2 AND d.revoked_at IS NULL AND (d.kind='native' OR s.expires_at>clock_timestamp()) FOR UPDATE OF d")
                .bind(id).bind(user).fetch_optional(&mut **tx).await.map_err(|_| device_poll::PollError::Unavailable)?
                .ok_or(device_poll::PollError::NotFound)?;
            let name: String = row.try_get("name").map_err(|_| device_poll::PollError::Unavailable)?;
            let mut playback = row.try_get::<sqlx::types::Json<Value>, _>("state").map_err(|_| device_poll::PollError::Unavailable)?.0;
            // The stored end time belongs to the old position; a drag has none and a release re-anchors from the new position.
            let ends_at = match (scrubbing, playback["playing"].as_bool(), playback["duration"].as_f64(), time.as_f64()) {
                (false, Some(true), Some(duration), Some(at)) if duration > 0.0 => json!(Utc::now().timestamp_millis() + ((duration - at).max(0.0) * 1000.0).round() as i64),
                _ => Value::Null,
            };
            playback["time"] = time;
            playback["endsAt"] = ends_at;
            playback["startedAt"] = Value::Null;
            device_poll::publish_preview(&redis, user, id, &name, &playback, scrubbing).await?;
            Ok(())
        }), |e| match e {
            device_poll::PollError::NotFound => error(StatusCode::NOT_FOUND, "Device not found."),
            _ => unavailable(),
        }).await {
            Ok(()) => Json(json!({"ok":true})).into_response(),
            Err(response) => response,
        }
    }.await;
    private_browser(response)
}

pub(super) async fn browser_rename(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    browser_manage(state, id, request, false).await
}

pub(super) async fn browser_revoke(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    browser_manage(state, id, request, true).await
}

async fn browser_manage(state: State, id: String, request: Request, revoke: bool) -> Response {
    let response = async {
        if request.method() != Method::POST {
            return error(StatusCode::NOT_FOUND, "Action not found.");
        }
        let session = match device_session(&state, &request).await {
            Ok(session) => session,
            Err(response) => return response,
        };
        let input = match action_json(request).await {
            Ok(input) => input,
            Err(response) => return response,
        };
        let Some(id) = music_state_routes::uuid(&id) else {
            return invalid_poll();
        };
        let name = if revoke {
            if !input.as_object().is_some_and(|object| object.is_empty()) {
                return invalid_poll();
            }
            None
        } else {
            let Some(name) = input.get("name").and_then(Value::as_str).map(str::trim)
                .filter(|name| !name.is_empty() && name.encode_utf16().count() <= 80) else {
                    return invalid_poll();
                };
            Some(name.to_owned())
        };
        let user = session.user_id;
        let own_session = session.hash.clone();
        match guarded_playback_mutation(&state, &session, Duration::from_secs(30), None, move |tx| Box::pin(async move {
            let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM connected_devices WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL)")
                .bind(id).bind(user).fetch_one(&mut **tx).await?;
            if !exists { return Ok::<_, sqlx::Error>(false); }
            if let Some(name) = name {
                let result = sqlx::query("UPDATE connected_devices SET name=$3 WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL")
                    .bind(id).bind(user).bind(name).execute(&mut **tx).await?;
                return Ok(result.rows_affected() == 1);
            }
            // Sign the device out, unless it is another tab of the caller's own session.
            // Sessions are locked before devices, as in every device write.
            sqlx::query("DELETE FROM sessions WHERE user_id=$2 AND id<>$3 AND id=(SELECT auth_session_id FROM connected_devices WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL)")
                .bind(id).bind(user).bind(&own_session).execute(&mut **tx).await?;
            let result = sqlx::query("UPDATE connected_devices SET revoked_at=clock_timestamp() WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL")
                .bind(id).bind(user).execute(&mut **tx).await?;
            if result.rows_affected() != 1 { return Ok(false); }
            sqlx::query("UPDATE device_commands SET status='failed',error='Device disconnected.' WHERE device_id=$1 AND status IN ('pending','delivered')").bind(id).execute(&mut **tx).await?;
            sqlx::query("UPDATE party_sessions SET closed_at=clock_timestamp(),invite_hash=NULL WHERE device_id=$1").bind(id).execute(&mut **tx).await?;
            Ok(true)
        }), |_| unavailable()).await {
            Ok(true) => Json(json!({"ok":true})).into_response(),
            Ok(false) => error(StatusCode::NOT_FOUND, "Device not found."),
            Err(response) => response,
        }
    }.await;
    private_browser(response)
}

pub(super) fn browser_origin_allowed(state: &State, request: &Request) -> bool {
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let origin = origins.next().and_then(|value| value.to_str().ok());
    origins.next().is_none()
        && origin.is_some_and(|origin| {
            state
                .browser_origins
                .iter()
                .any(|allowed| allowed == origin)
        })
        && request
            .headers()
            .get_all("sec-fetch-site")
            .iter()
            .all(|value| {
                value.to_str().is_ok_and(|value| {
                    value
                        .split(',')
                        .all(|site| !site.trim().eq_ignore_ascii_case("cross-site"))
                })
            })
}

pub(super) fn private_browser(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Cookie"));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

pub(super) async fn browser_transport(request: Request, next: Next) -> Response {
    private_browser(next.run(request).await)
}

pub(super) async fn browser_command(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    private_browser(browser_command_inner(state, id, request).await)
}

async fn browser_command_inner(state: State, id: String, request: Request) -> Response {
    if request.method() != Method::POST {
        return error(StatusCode::NOT_FOUND, "Action not found.");
    }
    if !browser_origin_allowed(&state, &request) {
        return error(StatusCode::FORBIDDEN, "Same-origin requests only.");
    }
    let session = match device_session(&state, &request).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let input = match action_json(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid_poll();
    };
    let user = session.user_id;
    let session_hash = session.hash.clone();
    match guarded_playback_mutation(
        &state,
        &session,
        Duration::from_secs(30),
        None,
        move |tx| {
            Box::pin(
                async move { device_commands::issue_in(tx, user, &session_hash, id, &input).await },
            )
        },
        command_error,
    )
    .await
    {
        Ok(result) => {
            signal_devices();
            (StatusCode::ACCEPTED, Json(result)).into_response()
        }
        Err(response) => response,
    }
}

pub(super) async fn browser_command_status(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    private_browser(browser_command_status_inner(state, id, request).await)
}

async fn browser_command_status_inner(state: State, id: String, request: Request) -> Response {
    if request.method() != Method::GET {
        return error(StatusCode::NOT_FOUND, "Action not found.");
    }
    let session = match device_session(&state, &request).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid_poll();
    };
    // `?wait=1` holds the request until the command settles (or 10 s), so controllers learn
    // the outcome the moment the receiver acknowledges instead of polling.
    let wait = request
        .uri()
        .query()
        .is_some_and(|q| q.split('&').any(|p| p == "wait=1"));
    let user = session.user_id;
    let status = || {
        let session_hash = session.hash.clone();
        guarded_playback_mutation(
            &state,
            &session,
            Duration::from_secs(30),
            None,
            move |tx| {
                Box::pin(
                    async move { device_commands::status_in(tx, user, &session_hash, id).await },
                )
            },
            command_error,
        )
    };
    let mut last = status().await;
    if wait {
        let settled = |r: &Result<Value, Response>| match r {
            Ok(v) => !matches!(
                v.get("status").and_then(Value::as_str),
                Some("pending" | "delivered")
            ),
            Err(_) => true,
        };
        if !settled(&last) {
            let slot = std::sync::Mutex::new(None);
            wait_until(Duration::from_secs(10), || async {
                let next = status().await;
                let done = settled(&next);
                *slot.lock().expect("status slot") = Some(next);
                done
            })
            .await;
            if let Some(next) = slot.into_inner().expect("status slot") {
                last = next;
            }
        }
    }
    match last {
        Ok(result) => Json(result).into_response(),
        Err(response) => response,
    }
}

pub(super) fn command_error(e: CommandError) -> Response {
    match e {
        CommandError::Invalid => invalid_poll(),
        CommandError::Unauthorized => {
            error(StatusCode::UNAUTHORIZED, "Approved membership required.")
        }
        CommandError::DeviceNotFound => error(StatusCode::NOT_FOUND, "Device not found."),
        CommandError::CommandNotFound => error(StatusCode::NOT_FOUND, "Command not found."),
        CommandError::Forbidden => error(
            StatusCode::FORBIDDEN,
            "This device belongs to another browser session.",
        ),
        CommandError::WebSessionExpired => error(
            StatusCode::CONFLICT,
            "Device session expired. Reopen Mint on that device.",
        ),
        CommandError::Asleep => error(
            StatusCode::CONFLICT,
            "Device is asleep or disconnected. Open Mint on that device first.",
        ),
        CommandError::ReceiverSessionExpired => error(
            StatusCode::CONFLICT,
            "Device session expired. Open Mint on that device first.",
        ),
        CommandError::Busy => error(
            StatusCode::TOO_MANY_REQUESTS,
            "This device is busy. Wait for its current commands.",
        ),
        CommandError::NotPlayable => error(
            StatusCode::BAD_REQUEST,
            "The queue contains tracks that are not available in Mint.",
        ),
        CommandError::HandoffUnsupported => {
            error(StatusCode::BAD_REQUEST, "Use the explicit handoff action.")
        }
        CommandError::AckConflict => error(
            StatusCode::CONFLICT,
            "Acknowledgment expired or was already accepted.",
        ),
        CommandError::QueueMismatch => error(
            StatusCode::CONFLICT,
            "Device did not confirm the requested queue.",
        ),
        CommandError::HandoffMismatch => error(
            StatusCode::CONFLICT,
            "The other device did not start the music.",
        ),
        CommandError::SameDevice => error(StatusCode::BAD_REQUEST, "Choose another device."),
        CommandError::NoSource => error(
            StatusCode::BAD_REQUEST,
            "Play a song on one device before moving it.",
        ),
        CommandError::AlreadyPlaying => error(
            StatusCode::BAD_REQUEST,
            "Playback is already on that device.",
        ),
        CommandError::EmptyQueue => error(
            StatusCode::BAD_REQUEST,
            "Start a track before moving playback.",
        ),
        CommandError::ActiveParty => error(
            StatusCode::CONFLICT,
            "End the party before moving its playback device.",
        ),
        CommandError::MoveNotFound => error(StatusCode::NOT_FOUND, "Playback move not found."),
        CommandError::MoveUnconfirmed => error(
            StatusCode::CONFLICT,
            "The other device did not start. The music stays where it is.",
        ),
        CommandError::MoveExpired => error(
            StatusCode::CONFLICT,
            "The other device did not answer in time. The music stays where it is.",
        ),
        CommandError::SourceChanged => error(
            StatusCode::CONFLICT,
            "The song changed during the move. Pause one of the devices.",
        ),
        CommandError::Unavailable => unavailable(),
    }
}

fn invalid_poll() -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":"Invalid device or party action.","details":["Invalid input"]})),
    )
        .into_response()
}

#[cfg(test)]
#[path = "device_control_tests.rs"]
pub(crate) mod device_control_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_state() -> Value {
        json!({"playing":false,"time":0,"duration":0,"volume":50,"trackId":null,"currentIndex":0,"shuffle":false,"repeat":0,"queue":[],"unknown":1})
    }

    #[test]
    fn validates_and_strips_device_state() {
        let mut state = empty_state();
        assert!(valid_state(&state).unwrap().get("unknown").is_none());
        state["trackId"] = json!("11111111-1111-4111-8111-111111111111");
        assert!(valid_state(&state).is_none());
        state["queue"] = json!(["11111111-1111-4111-8111-111111111111"]);
        assert!(valid_state(&state).is_some());
        state["queueContext"] = json!({"id":"22222222-2222-4222-8222-222222222222","total":1,"revision":1,"offset":0,"position":0,"shuffle":false,"extra":true});
        assert!(valid_state(&state).is_none());
        state["queueEntryIds"] = json!(["33333333-3333-4333-8333-333333333333"]);
        assert!(valid_state(&state).unwrap()["queueContext"]
            .get("extra")
            .is_none());
        state["queueContext"]["position"] = json!(1);
        assert!(valid_state(&state).is_none());
        state = empty_state();
        assert!(valid_state(&state).unwrap().get("sleepAt").is_none());
        for at in [Value::Null, json!(-1), json!(1_800_000_000_000_i64)] {
            state["sleepAt"] = at.clone();
            assert_eq!(valid_state(&state).unwrap()["sleepAt"], at);
        }
        state["volume"] = json!(101);
        assert!(valid_state(&state).is_none());
    }
}

#[cfg(test)]
mod wake_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[tokio::test]
    async fn a_device_signal_wakes_waiters_before_the_fallback_check() {
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        let flag = ready.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            flag.store(true, Ordering::SeqCst);
            signal_devices();
        });
        let started = tokio::time::Instant::now();
        assert!(
            wait_until(Duration::from_secs(5), || {
                let ready = ready.clone();
                async move { ready.load(Ordering::SeqCst) }
            })
            .await
        );
        assert!(
            started.elapsed() < FALLBACK_CHECK,
            "woke by signal, not by the fallback check"
        );
        assert!(!wait_until(Duration::from_millis(30), || async { false }).await);
    }
}
