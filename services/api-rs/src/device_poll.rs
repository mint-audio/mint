//! Transactional device polling. The caller must fence the user/session and own
//! commit, rollback and cancellation handling around `poll_in`.
use std::{collections::HashSet, time::Duration};

use chrono::{DateTime, SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

const REDIS_DEADLINE: Duration = Duration::from_secs(2);
const MAX_SAFE_INT: f64 = 9_007_199_254_740_991.0;

#[derive(Debug)]
pub(super) enum PollError {
    Invalid,
    NotFound,
    Forbidden,
    Unauthorized,
    Unavailable,
}

pub(super) struct Heartbeat(Value);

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
    let Some(s) = value.as_str() else {
        return false;
    };
    let Ok(id) = Uuid::parse_str(s) else {
        return false;
    };
    let bytes = id.as_bytes();
    id.hyphenated().to_string().eq_ignore_ascii_case(s)
        && (id.is_nil()
            || bytes.iter().all(|b| *b == 0xff)
            || ((1..=8).contains(&(bytes[6] >> 4)) && bytes[8] >> 6 == 2))
}
pub(super) fn parse_state(value: &Value, full: bool) -> Option<Value> {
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
    let track = input.get("trackId")?;
    if !track.is_null() && !uuid(track) {
        return None;
    }
    let queue = match input.get("queue") {
        Some(v) => {
            let a = v.as_array()?;
            if a.len() > 50_000 || !a.iter().all(uuid) {
                return None;
            }
            Some(a)
        }
        None if !full => None,
        None => return None,
    };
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
    let index = input.get("currentIndex")?.as_f64()? as usize;
    if full {
        let q = queue?;
        if (!q.is_empty() && index >= q.len()) || q.get(index).unwrap_or(&Value::Null) != track {
            return None;
        }
    }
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
        if full {
            let q = queue?;
            let e = entries?;
            let offset = c.get("offset")?.as_f64()?;
            if c.get("position")?.as_f64()? != offset + index as f64
                || offset + q.len() as f64 > c.get("total")?.as_f64()?
                || c.get("shuffle") != input.get("shuffle")
                || e.len() != q.len()
                || e.iter()
                    .filter_map(Value::as_str)
                    .collect::<HashSet<_>>()
                    .len()
                    != e.len()
            {
                return None;
            }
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
    ] {
        clean.insert(key.into(), input.get(key)?.clone());
    }
    // UTC milliseconds at which uninterrupted playback ends; lets listeners anchor their clocks.
    if let Some(v) = input.get("endsAt").filter(|v| v.as_f64().is_some_and(f64::is_finite)) {
        clean.insert("endsAt".into(), v.clone());
    }
    // Missing means this device has no sleep timer, so others don't offer one.
    if let Some(v) = input
        .get("sleepAt")
        .filter(|v| v.is_null() || v.is_number())
    {
        clean.insert("sleepAt".into(), v.clone());
    }
    // Playing along with another device, and when this song began on the server's clock (see docs/devices.md).
    if input.get("along").and_then(Value::as_bool) == Some(true) {
        clean.insert("along".into(), json!(true));
    }
    // Playing along with another member, so it is not offered to others as something to join.
    if let Some(v) = input.get("with").filter(|v| uuid(v)) {
        clean.insert("with".into(), v.clone());
    }
    if let Some(v) = input.get("startedAt").filter(|v| v.as_f64().is_some_and(f64::is_finite)) {
        clean.insert("startedAt".into(), v.clone());
    }
    for key in ["queue", "queueEntryIds"] {
        if let Some(v) = input.get(key) {
            clean.insert(key.into(), v.clone());
        }
    }
    if let Some(v) = input.get("queueContext") {
        clean.insert(
            "queueContext".into(),
            context_clean.unwrap_or_else(|| v.clone()),
        );
    }
    Some(Value::Object(clean))
}

pub(super) fn heartbeat(input: &Value) -> Result<(String, Heartbeat), PollError> {
    let token = input
        .get("token")
        .and_then(Value::as_str)
        .filter(|s| (32..=100).contains(&s.encode_utf16().count()))
        .ok_or(PollError::Invalid)?;
    let state = parse_state(input.get("state").ok_or(PollError::Invalid)?, false)
        .ok_or(PollError::Invalid)?;
    Ok((
        hex::encode(Sha256::digest(token.as_bytes())),
        Heartbeat(state),
    ))
}
pub(super) fn matches_hash(supplied: &str, stored: &str) -> bool {
    let mut a =
        Hmac::<Sha256>::new_from_slice(b"mint-device-receiver-comparison").expect("valid HMAC key");
    let mut b =
        Hmac::<Sha256>::new_from_slice(b"mint-device-receiver-comparison").expect("valid HMAC key");
    a.update(supplied.as_bytes());
    b.update(stored.as_bytes());
    a.verify_slice(&b.finalize().into_bytes()).is_ok()
}

pub(super) fn playback_identity(state: &Value) -> Option<Value> {
    let context = state.get("queueContext").filter(|c| !c.is_null());
    Some(json!({
        "trackId": state.get("trackId")?,
        "index": match context { Some(c) => c.get("position")?, None => state.get("currentIndex")? },
        "contextId": context.and_then(|c| c.get("id")).unwrap_or(&Value::Null),
        "revision": context.and_then(|c| c.get("revision")).unwrap_or(&Value::Null)
    }))
}

pub(super) fn matches_identity(state: &Value, expected: &Value) -> bool {
    fn same_number(a: Option<&Value>, b: Option<&Value>) -> bool {
        a.and_then(Value::as_f64)
            .zip(b.and_then(Value::as_f64))
            .is_some_and(|(a, b)| a == b)
    }
    let Some(actual) = playback_identity(state) else {
        return false;
    };
    actual.get("trackId") == expected.get("trackId")
        && actual.get("contextId") == expected.get("contextId")
        && same_number(actual.get("index"), expected.get("index"))
        && ((actual["revision"].is_null() && expected.get("revision") == Some(&Value::Null))
            || same_number(actual.get("revision"), expected.get("revision")))
}

/// The song after this one, so a device playing along has it ready in time. Null when only the player knows it.
pub(super) fn next_id(state: &Value) -> Value {
    let index = state["currentIndex"].as_f64().unwrap_or(0.0) as usize + 1;
    let next = match state["repeat"].as_f64().unwrap_or(0.0) as u8 {
        1 => state.get("trackId"),
        2 if state["queueContext"].is_null() => state["queue"].get(index).or(state["queue"].get(0)),
        _ => state["queue"].get(index),
    };
    next.cloned().unwrap_or(Value::Null)
}

pub(super) async fn publish(
    redis: &redis::Client,
    user: Uuid,
    id: Uuid,
    name: &str,
    state: &Value,
) -> Result<(), PollError> {
    publish_preview(redis, user, id, name, state, false).await
}

pub(super) async fn publish_preview(
    redis: &redis::Client,
    user: Uuid,
    id: Uuid,
    name: &str,
    state: &Value,
    scrubbing: bool,
) -> Result<(), PollError> {
    let mut event = json!({"type":"playback","data":{
        "deviceId":id,"deviceName":name,"playing":state["playing"],"time":state["time"],
        "duration":state["duration"],"volume":state["volume"],"shuffle":state["shuffle"],
        "repeat":state["repeat"],"trackId":state["trackId"],"scrubbing":scrubbing,"endsAt":state.get("endsAt").cloned().unwrap_or(Value::Null),
        "along":state.get("along").cloned().unwrap_or(json!(false)),"startedAt":if scrubbing { Value::Null } else { state.get("startedAt").cloned().unwrap_or(Value::Null) },
        "nextId":next_id(state),
        "reportedAt":Utc::now().to_rfc3339_opts(SecondsFormat::Millis,true)
    }});
    if let Some(at) = state.get("sleepAt") {
        event["data"]["sleepAt"] = at.clone();
    }
    let event = event.to_string();
    let channel = format!("mint:user:{user}");
    tokio::time::timeout(REDIS_DEADLINE, send(redis, &channel, &event))
        .await
        .map_err(|_| PollError::Unavailable)?
        .map_err(|_| PollError::Unavailable)
}

type Publisher = (String, redis::aio::MultiplexedConnection);
/// One kept-open publishing connection. Opening one per event cost a handshake on every
/// heartbeat and every step of a scrub.
static PUBLISHER: std::sync::Mutex<Option<Publisher>> = std::sync::Mutex::new(None);

pub(super) async fn send(client: &redis::Client, channel: &str, event: &str) -> Result<(), redis::RedisError> {
    let address = format!("{:?}", client.get_connection_info().addr());
    let open = PUBLISHER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(to, _)| *to == address)
        .map(|(_, connection)| connection.clone());
    if let Some(mut connection) = open {
        let sent = redis::cmd("PUBLISH")
            .arg(channel)
            .arg(event)
            .query_async::<i64>(&mut connection)
            .await;
        if sent.is_ok() {
            return Ok(());
        }
    }
    // First use, or Redis dropped the connection: open a fresh one and keep it.
    let config = redis::AsyncConnectionConfig::new()
        .set_connection_timeout(None)
        .set_response_timeout(Some(REDIS_DEADLINE));
    let mut connection = client
        .get_multiplexed_async_connection_with_config(&config)
        .await?;
    redis::cmd("PUBLISH")
        .arg(channel)
        .arg(event)
        .query_async::<i64>(&mut connection)
        .await?;
    *PUBLISHER.lock().unwrap_or_else(|e| e.into_inner()) = Some((address, connection));
    Ok(())
}

async fn active_receiver(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
) -> Result<(), PollError> {
    let active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=$1 AND s.user_id=$2 AND s.expires_at>clock_timestamp() AND u.status='active')")
        .bind(session_hash).bind(user).fetch_one(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
    if active {
        Ok(())
    } else {
        Err(PollError::Unauthorized)
    }
}

async fn no_command(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
    name: &str,
) -> Result<Value, PollError> {
    active_receiver(tx, user, session_hash).await?;
    // The name tells a browser that another device renamed it.
    Ok(json!({"command":null,"name":name}))
}

/// When a device last played the song it is on, from the state `$2` that it sends: `sources` changes no file under it.
pub(super) const HEARD: &str = "heard_at=CASE WHEN $2::jsonb->>'playing'='true' THEN clock_timestamp() WHEN $2::jsonb->>'trackId' IS NOT DISTINCT FROM state->>'trackId' THEN heard_at END";

/// The caller must use an active, locked user/session transaction and roll back
/// on *every* error. A successful publish may still precede a later rollback.
/// Without a heartbeat only a waiting command is claimed: a long poll that was woken up
/// answers with it directly, and its stale playhead must not be reported again.
pub(super) async fn poll_in(
    tx: &mut Transaction<'_, Postgres>,
    redis: &redis::Client,
    user: Uuid,
    session_hash: &str,
    id: Uuid,
    receiver_hash: &str,
    heartbeat: Option<Heartbeat>,
) -> Result<Value, PollError> {
    let row = sqlx::query("SELECT auth_session_id,token_hash,name,state FROM connected_devices WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL FOR UPDATE")
        .bind(id).bind(user).fetch_optional(&mut **tx).await.map_err(|_| PollError::Unavailable)?.ok_or(PollError::NotFound)?;
    let owner: Option<String> = row
        .try_get("auth_session_id")
        .map_err(|_| PollError::Unavailable)?;
    let stored: String = row
        .try_get("token_hash")
        .map_err(|_| PollError::Unavailable)?;
    if owner.as_deref() != Some(session_hash) || !matches_hash(receiver_hash, &stored) {
        return Err(PollError::Forbidden);
    }
    active_receiver(tx, user, session_hash).await?;
    let name: String = row.try_get("name").map_err(|_| PollError::Unavailable)?;
    let old: Value = row
        .try_get::<sqlx::types::Json<Value>, _>("state")
        .map_err(|_| PollError::Unavailable)?
        .0;
    let state = if let Some(Heartbeat(mut merged)) = heartbeat {
        if merged.get("queue").is_none() {
            merged["queue"] = old.get("queue").cloned().ok_or(PollError::Invalid)?;
        }
        let state = parse_state(&merged, true).ok_or(PollError::Invalid)?;
        sqlx::query("DELETE FROM device_commands WHERE device_id=$1 AND created_at<clock_timestamp()-interval '24 hours'").bind(id).execute(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
        sqlx::query(&format!("UPDATE connected_devices SET state=$2,last_seen_at=clock_timestamp(),last_connected_at=clock_timestamp(),{HEARD} WHERE id=$1")).bind(id).bind(sqlx::types::Json(&state)).execute(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
        publish(redis, user, id, &name, &state).await?;
        state
    } else {
        old
    };
    active_receiver(tx, user, session_hash).await?;
    sqlx::query("UPDATE device_commands SET status='expired',error='Device did not acknowledge before the deadline.' WHERE device_id=$1 AND status IN ('pending','delivered') AND expires_at<clock_timestamp()")
        .bind(id).execute(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
    let inflight: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM device_commands WHERE device_id=$1 AND status='delivered' AND expires_at>clock_timestamp())")
        .bind(id).fetch_one(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
    if inflight {
        return no_command(tx, user, session_hash, &name).await;
    }
    let row = sqlx::query("SELECT c.id,c.command FROM device_commands c WHERE c.device_id=$1 AND c.status='pending' AND c.expires_at>clock_timestamp() ORDER BY c.sequence LIMIT 1 FOR UPDATE")
        .bind(id).fetch_optional(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
    let Some(row) = row else {
        return no_command(tx, user, session_hash, &name).await;
    };
    let command_id: Uuid = row.try_get("id").map_err(|_| PollError::Unavailable)?;
    active_receiver(tx, user, session_hash).await?;
    let active: bool =
        sqlx::query_scalar("SELECT expires_at>clock_timestamp() FROM device_commands WHERE id=$1")
            .bind(command_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(|_| PollError::Unavailable)?;
    if !active {
        sqlx::query("UPDATE device_commands SET status='expired',error='Device did not acknowledge before the deadline.' WHERE id=$1 AND status='pending'")
            .bind(command_id).execute(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
        return no_command(tx, user, session_hash, &name).await;
    }
    let controller_active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM device_commands c JOIN sessions s ON s.id=c.actor_session_id AND s.user_id=c.actor_id JOIN users u ON u.id=c.actor_id WHERE c.id=$1 AND s.expires_at>clock_timestamp() AND u.status='active')")
        .bind(command_id).fetch_one(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
    if !controller_active {
        sqlx::query("UPDATE device_commands SET status='failed',error='Controller session expired.' WHERE id=$1").bind(command_id).execute(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
        return no_command(tx, user, session_hash, &name).await;
    }
    let command = row
        .try_get::<sqlx::types::Json<Value>, _>("command")
        .map_err(|_| PollError::Unavailable)?
        .0;
    if command["action"] == "pause"
        && command
            .get("expected")
            .is_some_and(|expected| !matches_identity(&state, expected))
    {
        sqlx::query("UPDATE device_commands SET status='failed',error='The song changed during the move. Pause one of the devices.' WHERE id=$1")
            .bind(command_id).execute(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
        return no_command(tx, user, session_hash, &name).await;
    }
    let claimed = sqlx::query("UPDATE device_commands SET status='delivered',delivered_at=clock_timestamp() WHERE id=$1 AND status='pending' AND expires_at>clock_timestamp() AND EXISTS(SELECT 1 FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=device_commands.actor_session_id AND s.user_id=device_commands.actor_id AND s.expires_at>clock_timestamp() AND u.status='active') RETURNING id,device_id,sequence,command,status,error,expires_at")
        .bind(command_id).fetch_optional(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
    let Some(c) = claimed else {
        sqlx::query("UPDATE device_commands SET status='expired',error='Device did not acknowledge before the deadline.' WHERE id=$1 AND status='pending' AND expires_at<=clock_timestamp()")
            .bind(command_id).execute(&mut **tx).await.map_err(|_| PollError::Unavailable)?;
        return no_command(tx, user, session_hash, &name).await;
    };
    active_receiver(tx, user, session_hash).await?;
    let expires: DateTime<Utc> = c
        .try_get("expires_at")
        .map_err(|_| PollError::Unavailable)?;
    Ok(
        json!({"command": {"id":c.try_get::<Uuid,_>("id").map_err(|_| PollError::Unavailable)?,"deviceId":c.try_get::<Uuid,_>("device_id").map_err(|_| PollError::Unavailable)?,"sequence":c.try_get::<i32,_>("sequence").map_err(|_| PollError::Unavailable)?,"command":c.try_get::<sqlx::types::Json<Value>,_>("command").map_err(|_| PollError::Unavailable)?.0,"status":c.try_get::<String,_>("status").map_err(|_| PollError::Unavailable)?,"error":c.try_get::<Option<String>,_>("error").map_err(|_| PollError::Unavailable)?,"expiresAt":expires.to_rfc3339_opts(SecondsFormat::Millis,true)}}),
    )
}
