//! Transactional device commands and playback handoff.
use std::collections::HashSet;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgRow, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::device_poll;

const SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

#[derive(Debug, PartialEq, Eq)]
pub enum CommandError {
    Invalid,
    Unauthorized,
    DeviceNotFound,
    CommandNotFound,
    Forbidden,
    WebSessionExpired,
    Asleep,
    ReceiverSessionExpired,
    Busy,
    NotPlayable,
    HandoffUnsupported,
    AckConflict,
    QueueMismatch,
    HandoffMismatch,
    SameDevice,
    NoSource,
    AlreadyPlaying,
    EmptyQueue,
    ActiveParty,
    MoveNotFound,
    MoveUnconfirmed,
    MoveExpired,
    SourceChanged,
    Unavailable,
}

impl From<sqlx::Error> for CommandError {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

fn number(value: &Value, min: f64, max: f64, integral: bool) -> bool {
    value
        .as_f64()
        .is_some_and(|n| n.is_finite() && n >= min && n <= max && (!integral || n.fract() == 0.0))
}

fn valid_uuid(value: &Value) -> bool {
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

fn queue(value: &Value, minimum: usize) -> Option<&Vec<Value>> {
    let queue = value.as_array()?;
    (queue.len() >= minimum && queue.len() <= 50_000 && queue.iter().all(valid_uuid))
        .then_some(queue)
}

fn context(value: &Value) -> Option<Value> {
    if value.is_null() {
        return Some(Value::Null);
    }
    let obj = value.as_object()?;
    if !valid_uuid(obj.get("id")?)
        || !number(obj.get("total")?, 0.0, SAFE_INTEGER, true)
        || !number(obj.get("revision")?, 1.0, SAFE_INTEGER, true)
        || !number(obj.get("offset")?, 0.0, SAFE_INTEGER, true)
        || !number(obj.get("position")?, 0.0, SAFE_INTEGER, true)
        || obj.get("shuffle")?.as_bool().is_none()
    {
        return None;
    }
    let mut clean = Map::new();
    for key in ["id", "total", "revision", "offset", "position", "shuffle"] {
        clean.insert(key.into(), obj.get(key)?.clone());
    }
    Some(Value::Object(clean))
}

fn identity(value: &Value) -> Option<Value> {
    let obj = value.as_object()?;
    for key in ["trackId", "contextId"] {
        let value = obj.get(key)?;
        if !value.is_null() && !valid_uuid(value) {
            return None;
        }
    }
    if !number(obj.get("index")?, 0.0, SAFE_INTEGER, true)
        || (!obj.get("revision")?.is_null()
            && !number(obj.get("revision")?, 1.0, SAFE_INTEGER, true))
    {
        return None;
    }
    let mut clean = Map::new();
    for key in ["trackId", "index", "contextId", "revision"] {
        clean.insert(key.into(), obj.get(key)?.clone());
    }
    Some(Value::Object(clean))
}

fn handoff(value: &Value) -> Option<Value> {
    let obj = value.as_object()?;
    let queue = queue(obj.get("queue")?, 1)?;
    let index = obj.get("currentIndex")?;
    if !number(index, 0.0, 49_999.0, true)
        || index.as_f64()? as usize >= queue.len()
        || !number(obj.get("position")?, 0.0, 604_800.0, false)
        || obj.get("playing")?.as_bool().is_none()
        || obj.get("shuffle")?.as_bool().is_none()
        || !number(obj.get("repeat")?, 0.0, 2.0, true)
    {
        return None;
    }
    let mut clean = Map::new();
    for key in [
        "queue",
        "currentIndex",
        "position",
        "playing",
        "shuffle",
        "repeat",
    ] {
        clean.insert(key.into(), obj.get(key)?.clone());
    }
    if let Some(value) = obj.get("queueContext") {
        clean.insert("queueContext".into(), context(value)?);
    }
    if let Some(value) = obj.get("sleepAt").filter(|v| v.is_number()) {
        clean.insert("sleepAt".into(), value.clone());
    }
    Some(Value::Object(clean))
}

fn parse_command(input: &Value) -> Option<Value> {
    let obj = input.as_object()?;
    let action = obj.get("action")?.as_str()?;
    let mut clean = Map::new();
    clean.insert("action".into(), json!(action));
    match action {
        "play" | "next" | "previous" | "clear" => {}
        "pause" => {
            if let Some(value) = obj.get("expected") {
                clean.insert("expected".into(), identity(value)?);
            }
        }
        "seek" | "volume" => {
            let value = obj.get("value")?;
            if !number(
                value,
                0.0,
                if action == "seek" { 604_800.0 } else { 100.0 },
                false,
            ) {
                return None;
            }
            clean.insert("value".into(), value.clone());
        }
        // Absolute values, so a repeated or crossed tap can never toggle the wrong way.
        "shuffle" | "repeat" | "along" => {
            let value = obj.get("value")?;
            if !number(value, 0.0, if action == "repeat" { 2.0 } else { 1.0 }, true) {
                return None;
            }
            clean.insert("value".into(), value.clone());
        }
        // Minutes, 0 for off, or -1 for the end of the song.
        "sleep" => {
            let value = obj.get("value")?;
            if !number(value, -1.0, 720.0, true) {
                return None;
            }
            clean.insert("value".into(), value.clone());
        }
        "queue" => {
            let tracks = obj.get("trackIds")?;
            let queue = queue(tracks, 0)?;
            let index = obj.get("currentIndex")?;
            if !number(index, 0.0, 49_999.0, true)
                || (!queue.is_empty() && index.as_f64()? as usize >= queue.len())
            {
                return None;
            }
            clean.insert("trackIds".into(), tracks.clone());
            clean.insert("currentIndex".into(), index.clone());
        }
        "handoff" => {
            clean.insert("handoff".into(), handoff(obj.get("handoff")?)?);
        }
        "queue-edit" => {
            let edit = obj.get("edit")?.as_object()?;
            let edit_action = edit.get("action")?.as_str()?;
            // Edits name a shared entry, or a place in the whole queue and the song expected there.
            let placed = edit.contains_key("index");
            let (keys, places): (&[&str], &[&str]) = match (edit_action, placed) {
                ("play" | "remove", true) => (&["trackId"], &["index"]),
                ("move", true) => (&["trackId"], &["index", "before"]),
                ("remove", false) => (&["entryId"], &[]),
                ("move", false) => (&["entryId", "before"], &[]),
                ("append", _) => (&["trackId"], &[]),
                ("clear", _) => (&[], &[]),
                _ => return None,
            };
            let mut result = Map::new();
            result.insert("action".into(), json!(edit_action));
            for key in places {
                let value = edit.get(*key)?;
                if !number(value, 0.0, SAFE_INTEGER, true) {
                    return None;
                }
                result.insert((*key).into(), value.clone());
            }
            if edit_action == "append" {
                if let Some(next) = edit.get("next") {
                    result.insert("next".into(), json!(next.as_bool()?));
                }
            }
            for key in keys {
                let value = edit.get(*key)?;
                if !valid_uuid(value) {
                    return None;
                }
                result.insert((*key).into(), value.clone());
            }
            clean.insert("edit".into(), Value::Object(result));
        }
        _ => return None,
    }
    Some(Value::Object(clean))
}

fn public_command(row: PgRow) -> Result<Value, CommandError> {
    let expires: DateTime<Utc> = row.try_get("expires_at")?;
    Ok(json!({
        "id":row.try_get::<Uuid,_>("id")?,
        "deviceId":row.try_get::<Uuid,_>("device_id")?,
        "sequence":row.try_get::<i32,_>("sequence")?,
        "command":row.try_get::<sqlx::types::Json<Value>,_>("command")?.0,
        "status":row.try_get::<String,_>("status")?,
        "error":row.try_get::<Option<String>,_>("error")?,
        "expiresAt":expires.to_rfc3339_opts(SecondsFormat::Millis,true)
    }))
}

struct Device {
    id: Uuid,
    kind: String,
    receiver: Option<String>,
    token_hash: String,
    state: Value,
}

async fn active_actor(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
) -> Result<(), CommandError> {
    let active = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM users WHERE id=$1 AND status='active' FOR SHARE",
    )
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?;
    if active.is_none() {
        return Err(CommandError::Unauthorized);
    }
    let active = sqlx::query_scalar::<_, String>("SELECT id FROM sessions WHERE id=$1 AND user_id=$2 AND expires_at>clock_timestamp() FOR SHARE")
        .bind(session_hash).bind(user).fetch_optional(&mut **tx).await?;
    if active.is_none() {
        return Err(CommandError::Unauthorized);
    }
    Ok(())
}

async fn lock_device(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
) -> Result<Device, CommandError> {
    let row = sqlx::query("SELECT id,kind,auth_session_id,token_hash,state FROM connected_devices WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL FOR UPDATE")
        .bind(id).bind(user).fetch_optional(&mut **tx).await?
        .ok_or(CommandError::DeviceNotFound)?;
    Ok(Device {
        id: row.try_get("id")?,
        kind: row.try_get("kind")?,
        receiver: row.try_get("auth_session_id")?,
        token_hash: row.try_get("token_hash")?,
        state: row.try_get::<sqlx::types::Json<Value>, _>("state")?.0,
    })
}

async fn receiver_active(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    receiver: &Option<String>,
) -> Result<bool, CommandError> {
    Ok(sqlx::query_scalar::<_, String>(
        "SELECT id FROM sessions WHERE id=$1 AND user_id=$2 AND expires_at>clock_timestamp() FOR SHARE",
    )
    .bind(receiver)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?
    .is_some())
}

async fn check_access(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
    device: &Device,
    receiver_hash: Option<&str>,
) -> Result<(), CommandError> {
    if let Some(receiver_hash) = receiver_hash {
        if device.receiver.as_deref() != Some(session_hash)
            || !device_poll::matches_hash(receiver_hash, &device.token_hash)
        {
            return Err(CommandError::Forbidden);
        }
    } else if device.kind == "web" && !receiver_active(tx, user, &device.receiver).await? {
        return Err(CommandError::WebSessionExpired);
    }
    Ok(())
}

async fn awake(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    device: &Device,
) -> Result<(), CommandError> {
    let online: bool = sqlx::query_scalar("SELECT last_seen_at>=clock_timestamp()-interval '25 seconds' FROM connected_devices WHERE id=$1")
        .bind(device.id).fetch_one(&mut **tx).await?;
    if !online {
        return Err(CommandError::Asleep);
    }
    if !receiver_active(tx, user, &device.receiver).await? {
        return Err(CommandError::ReceiverSessionExpired);
    }
    Ok(())
}

async fn enqueue_locked(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
    device: &Device,
    input: &Value,
    source: Option<Uuid>,
) -> Result<Value, CommandError> {
    let command = parse_command(input).ok_or(CommandError::Invalid)?;
    awake(tx, user, device).await?;
    let tracks = match command["action"].as_str() {
        Some("queue") => command["trackIds"].as_array().cloned(),
        Some("handoff") => command["handoff"]["queue"].as_array().cloned(),
        Some("queue-edit") if command["edit"]["action"] == "append" => {
            Some(vec![command["edit"]["trackId"].clone()])
        }
        _ => None,
    };
    if let Some(tracks) = tracks {
        let unique: HashSet<&str> = tracks.iter().filter_map(Value::as_str).collect();
        let ids = unique
            .iter()
            .map(|s| Uuid::parse_str(s).map_err(|_| CommandError::Invalid))
            .collect::<Result<Vec<_>, _>>()?;
        if !ids.is_empty() {
            let found: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM tracks t WHERE t.id=ANY($1) AND t.stage IN ('ready','analyzing') AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL) AND {}", super::local_track::upload_access("$2")))
                .bind(&ids).bind(user).fetch_one(&mut **tx).await?;
            if found as usize != unique.len() {
                return Err(CommandError::NotPlayable);
            }
        }
    }
    let outstanding: i64 = sqlx::query_scalar("SELECT count(*) FROM device_commands WHERE device_id=$1 AND status IN ('pending','delivered') AND expires_at>clock_timestamp()")
        .bind(device.id).fetch_one(&mut **tx).await?;
    if outstanding >= 8 {
        return Err(CommandError::Busy);
    }
    active_actor(tx, user, session_hash).await?;
    let sequence: i32 = sqlx::query_scalar(
        "UPDATE connected_devices SET sequence=sequence+1 WHERE id=$1 RETURNING sequence",
    )
    .bind(device.id)
    .fetch_one(&mut **tx)
    .await?;
    let row = sqlx::query("INSERT INTO device_commands(device_id,actor_id,actor_session_id,sequence,command,source_device_id,expires_at) VALUES($1,$2,$3,$4,$5,$6,clock_timestamp()+interval '20 seconds') RETURNING id,device_id,sequence,command,status,error,expires_at")
        .bind(device.id).bind(user).bind(session_hash).bind(sequence).bind(sqlx::types::Json(command)).bind(source)
        .fetch_one(&mut **tx).await?;
    active_actor(tx, user, session_hash).await?;
    awake(tx, user, device).await?;
    public_command(row)
}

/// Issue a non-handoff command within the caller's guarded transaction.
/// The caller must enforce transport policy, request limits and rollback on error.
pub async fn issue_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
    id: Uuid,
    input: &Value,
) -> Result<Value, CommandError> {
    let command = parse_command(input).ok_or(CommandError::Invalid)?;
    if command["action"] == "handoff" {
        return Err(CommandError::HandoffUnsupported);
    }
    active_actor(tx, user, session_hash).await?;
    let device = lock_device(tx, user, id).await?;
    check_access(tx, user, session_hash, &device, None).await?;
    enqueue_locked(tx, user, session_hash, &device, &command, None).await
}

async fn lock_pair(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    source: Uuid,
    destination: Uuid,
) -> Result<(Device, Device), CommandError> {
    if source == destination {
        return Err(CommandError::SameDevice);
    }
    if source < destination {
        let source = lock_device(tx, user, source).await?;
        let destination = lock_device(tx, user, destination).await?;
        Ok((source, destination))
    } else {
        let destination = lock_device(tx, user, destination).await?;
        let source = lock_device(tx, user, source).await?;
        Ok((source, destination))
    }
}

async fn no_party(
    tx: &mut Transaction<'_, Postgres>,
    source: Uuid,
    destination: Uuid,
) -> Result<(), CommandError> {
    let active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM party_sessions WHERE device_id=ANY($1) AND closed_at IS NULL AND expires_at>clock_timestamp())")
        .bind(vec![source, destination]).fetch_one(&mut **tx).await?;
    if active {
        return Err(CommandError::ActiveParty);
    }
    Ok(())
}

async fn enqueue_handoff(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
    source: &Device,
    destination: &Device,
    state: &Value,
) -> Result<Value, CommandError> {
    awake(tx, user, source).await?;
    awake(tx, user, destination).await?;
    if state["queue"].as_array().is_none_or(Vec::is_empty) {
        return Err(CommandError::EmptyQueue);
    }
    no_party(tx, source.id, destination.id).await?;
    let mut target = Map::new();
    for (from, to) in [
        ("queue", "queue"),
        ("currentIndex", "currentIndex"),
        ("time", "position"),
        ("playing", "playing"),
        ("shuffle", "shuffle"),
        ("repeat", "repeat"),
    ] {
        target.insert(
            to.into(),
            state.get(from).ok_or(CommandError::Invalid)?.clone(),
        );
    }
    if let Some(context) = state.get("queueContext") {
        target.insert("queueContext".into(), context.clone());
    }
    // A sleep timer moves along with the music.
    if state["playing"] == true {
        if let Some(at) = state.get("sleepAt").filter(|v| v.is_number()) {
            target.insert("sleepAt".into(), at.clone());
        }
    }
    let mut result = enqueue_locked(
        tx,
        user,
        session_hash,
        destination,
        &json!({"action":"handoff","handoff":target}),
        Some(source.id),
    )
    .await?;
    awake(tx, user, source).await?;
    result["sourceId"] = json!(source.id);
    Ok(result)
}

pub(crate) async fn handoff_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
    source_id: Uuid,
    receiver_hash: &str,
    destination_id: Uuid,
    state: &Value,
) -> Result<Value, CommandError> {
    let state = device_poll::parse_state(state, true).ok_or(CommandError::Invalid)?;
    let (source, destination) = lock_pair(tx, user, source_id, destination_id).await?;
    check_access(tx, user, session_hash, &source, Some(receiver_hash)).await?;
    check_access(tx, user, session_hash, &destination, None).await?;
    enqueue_handoff(tx, user, session_hash, &source, &destination, &state).await
}

pub(crate) async fn transfer_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
    destination_id: Uuid,
) -> Result<Value, CommandError> {
    let rows = sqlx::query("SELECT d.id,d.last_seen_at>=clock_timestamp()-interval '25 seconds' AS online,CASE WHEN jsonb_typeof(d.state->'playing')='boolean' THEN (d.state->>'playing')::boolean END AS playing,COALESCE(d.state->'along','false')='true'::jsonb AS along,CASE WHEN jsonb_typeof(d.state->'queue')='array' THEN jsonb_array_length(d.state->'queue') END AS queue_length FROM connected_devices d JOIN sessions s ON s.id=d.auth_session_id AND s.user_id=d.user_id WHERE d.user_id=$1 AND d.revoked_at IS NULL AND s.expires_at>clock_timestamp() ORDER BY d.last_seen_at DESC,d.id")
        .bind(user).fetch_all(&mut **tx).await?;
    let mut candidates = Vec::with_capacity(rows.len());
    for row in rows {
        let queue_length = row
            .try_get::<Option<i32>, _>("queue_length")?
            .filter(|length| *length <= 50_000)
            .ok_or(CommandError::Unavailable)?;
        // A device playing along has no music of its own to move away, but may take over.
        let along = row.try_get::<bool, _>("along")?;
        if along && row.try_get::<Uuid, _>("id")? != destination_id {
            continue;
        }
        candidates.push((
            row.try_get::<Uuid, _>("id")?,
            row.try_get::<bool, _>("online")?,
            row.try_get::<Option<bool>, _>("playing")?
                .ok_or(CommandError::Unavailable)? && !along,
            queue_length,
        ));
    }
    let destination = candidates
        .iter()
        .find(|(id, _, _, _)| *id == destination_id);
    let available = |online: bool, queue_length: i32| online && queue_length > 0;
    let source = candidates
        .iter()
        .find(|(id, online, playing, queue_length)| {
            *id != destination_id && *playing && available(*online, *queue_length)
        })
        .or_else(|| {
            if destination.is_some_and(|(_, online, playing, queue_length)| {
                *playing && available(*online, *queue_length)
            }) {
                None
            } else {
                candidates.iter().find(|(id, online, _, queue_length)| {
                    *id != destination_id && available(*online, *queue_length)
                })
            }
        });
    let source_id = match source {
        Some((id, _, _, _)) => *id,
        None if destination.is_some_and(|(_, _, playing, _)| *playing) => {
            return Err(CommandError::AlreadyPlaying)
        }
        None => return Err(CommandError::NoSource),
    };
    let (source, destination) = lock_pair(tx, user, source_id, destination_id).await?;
    check_access(tx, user, session_hash, &source, None).await?;
    check_access(tx, user, session_hash, &destination, None).await?;
    let mut state =
        device_poll::parse_state(&source.state, true).ok_or(CommandError::Unavailable)?;
    let age: f64 = sqlx::query_scalar("SELECT EXTRACT(EPOCH FROM clock_timestamp()-last_seen_at)::float8 FROM connected_devices WHERE id=$1")
        .bind(source.id).fetch_one(&mut **tx).await?;
    advance(&mut state, age);
    enqueue_handoff(tx, user, session_hash, &source, &destination, &state).await
}

/// A playing device has moved on since its last report; a move continues from where it is now.
fn advance(state: &mut Value, seconds: f64) {
    let (Some(time), Some(duration)) = (state["time"].as_f64(), state["duration"].as_f64()) else {
        return;
    };
    if state["playing"] == true && seconds.is_finite() && time < duration {
        state["time"] = json!((time + seconds.max(0.0)).min(duration));
    }
}

pub(crate) async fn complete_transfer_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
    command_id: Uuid,
) -> Result<Value, CommandError> {
    // Discover the pair without locking the command, then lock devices in the
    // same order as admission and polling before rechecking the command.
    let row = sqlx::query("SELECT device_id,source_device_id FROM device_commands WHERE id=$1 AND actor_id=$2 AND actor_session_id=$3")
        .bind(command_id).bind(user).bind(session_hash).fetch_optional(&mut **tx).await?
        .ok_or(CommandError::MoveNotFound)?;
    let source_id: Uuid = row
        .try_get::<Option<Uuid>, _>("source_device_id")?
        .ok_or(CommandError::MoveNotFound)?;
    let destination_id: Uuid = row.try_get("device_id")?;
    let (source, destination) = lock_pair(tx, user, source_id, destination_id).await?;
    active_actor(tx, user, session_hash).await?;
    let row = sqlx::query("SELECT command,status,source_device_id,expires_at>clock_timestamp() AS active,acknowledged_at IS NOT NULL AND acknowledged_at<expires_at AS valid_ack FROM device_commands WHERE id=$1 AND actor_id=$2 AND actor_session_id=$3 AND device_id=$4 FOR UPDATE")
        .bind(command_id).bind(user).bind(session_hash).bind(destination_id)
        .fetch_optional(&mut **tx).await?.ok_or(CommandError::MoveNotFound)?;
    active_actor(tx, user, session_hash).await?;
    if row.try_get::<Option<Uuid>, _>("source_device_id")? != Some(source_id) {
        return Err(CommandError::MoveNotFound);
    }
    let command = row.try_get::<sqlx::types::Json<Value>, _>("command")?.0;
    let target = if command["action"] == "handoff" {
        handoff(&command["handoff"]).ok_or(CommandError::MoveNotFound)?
    } else {
        return Err(CommandError::MoveNotFound);
    };
    if row.try_get::<String, _>("status")? != "succeeded" || !row.try_get::<bool, _>("valid_ack")? {
        return Err(CommandError::MoveUnconfirmed);
    }
    if !row.try_get::<bool, _>("active")? {
        return Err(CommandError::MoveExpired);
    }
    check_access(tx, user, session_hash, &source, None).await?;
    check_access(tx, user, session_hash, &destination, None).await?;
    awake(tx, user, &source).await?;
    awake(tx, user, &destination).await?;
    no_party(tx, source_id, destination_id).await?;
    let source_state =
        device_poll::parse_state(&source.state, true).ok_or(CommandError::Unavailable)?;
    let context = target.get("queueContext").filter(|c| !c.is_null());
    let index = target["currentIndex"]
        .as_f64()
        .ok_or(CommandError::Invalid)? as usize;
    let expected = json!({
        "trackId": target["queue"].get(index).ok_or(CommandError::Invalid)?,
        "index": context.and_then(|c| c.get("position")).unwrap_or(&target["currentIndex"]),
        "contextId": context.and_then(|c| c.get("id")).unwrap_or(&Value::Null),
        "revision": context.and_then(|c| c.get("revision")).unwrap_or(&Value::Null)
    });
    if !device_poll::matches_identity(&source_state, &expected) {
        return Err(CommandError::SourceChanged);
    }
    let pause = json!({"action":"pause","expected":device_poll::playback_identity(&source_state).ok_or(CommandError::Invalid)?});
    let result = enqueue_locked(tx, user, session_hash, &source, &pause, None).await?;
    let consumed = sqlx::query("UPDATE device_commands SET source_device_id=NULL WHERE id=$1 AND expires_at>clock_timestamp()")
        .bind(command_id).execute(&mut **tx).await?;
    if consumed.rows_affected() != 1 {
        return Err(CommandError::MoveExpired);
    }
    active_actor(tx, user, session_hash).await?;
    awake(tx, user, &source).await?;
    awake(tx, user, &destination).await?;
    Ok(result)
}

pub(crate) async fn status_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    session_hash: &str,
    id: Uuid,
) -> Result<Value, CommandError> {
    let row = sqlx::query("SELECT id,device_id,sequence,command,status,error,expires_at,expires_at<=clock_timestamp() AS expired FROM device_commands WHERE id=$1 AND actor_id=$2 AND actor_session_id=$3 FOR UPDATE")
        .bind(id).bind(user).bind(session_hash).fetch_optional(&mut **tx).await?
        .ok_or(CommandError::CommandNotFound)?;
    active_actor(tx, user, session_hash).await?;
    let expired: bool = row.try_get("expired")?;
    let status: String = row.try_get("status")?;
    let mut result = public_command(row)?;
    if expired && matches!(status.as_str(), "pending" | "delivered") {
        sqlx::query("UPDATE device_commands SET status='expired',error='Device did not confirm the command.' WHERE id=$1")
            .bind(id).execute(&mut **tx).await?;
        result["status"] = json!("expired");
        result["error"] = json!("Device did not confirm the command.");
    }
    active_actor(tx, user, session_hash).await?;
    Ok(result)
}

pub(crate) struct Ack {
    id: Uuid,
    sequence: i64,
    success: bool,
    error: Option<String>,
    state: Value,
    receiver_hash: String,
}

pub(crate) fn parse_ack(input: &Value) -> Result<Ack, CommandError> {
    let id = input.get("id").ok_or(CommandError::Invalid)?;
    if !valid_uuid(id) {
        return Err(CommandError::Invalid);
    }
    let id = Uuid::parse_str(id.as_str().ok_or(CommandError::Invalid)?)
        .map_err(|_| CommandError::Invalid)?;
    let sequence = input.get("sequence").ok_or(CommandError::Invalid)?;
    if !number(sequence, 1.0, SAFE_INTEGER, true) {
        return Err(CommandError::Invalid);
    }
    let success = input
        .get("success")
        .and_then(Value::as_bool)
        .ok_or(CommandError::Invalid)?;
    let error = match input.get("error") {
        None => None,
        Some(value) => {
            let text = value.as_str().ok_or(CommandError::Invalid)?;
            if text.encode_utf16().count() > 500 {
                return Err(CommandError::Invalid);
            }
            Some(text.to_owned())
        }
    };
    let token = input
        .get("token")
        .and_then(Value::as_str)
        .filter(|s| (32..=100).contains(&s.encode_utf16().count()))
        .ok_or(CommandError::Invalid)?;
    let state = device_poll::parse_state(input.get("state").ok_or(CommandError::Invalid)?, true)
        .ok_or(CommandError::Invalid)?;
    Ok(Ack {
        id,
        sequence: sequence.as_f64().ok_or(CommandError::Invalid)? as i64,
        success,
        error,
        state,
        receiver_hash: hex::encode(Sha256::digest(token.as_bytes())),
    })
}

fn same_number(a: Option<&Value>, b: Option<&Value>) -> bool {
    a.and_then(Value::as_f64)
        .zip(b.and_then(Value::as_f64))
        .is_some_and(|(a, b)| a == b)
}

fn confirms_handoff(state: &Value, target: &Value) -> bool {
    let Some(target_queue) = target.get("queue").and_then(Value::as_array) else {
        return false;
    };
    let Some(index) = target.get("currentIndex").and_then(Value::as_f64) else {
        return false;
    };
    if index < 0.0 || index.fract() != 0.0 || index as usize >= target_queue.len() {
        return false;
    }
    let target_context = target.get("queueContext").filter(|c| !c.is_null());
    let state_context = state.get("queueContext").filter(|c| !c.is_null());
    let queue_matches = if let Some(context) = target_context {
        state_context.is_some_and(|s| {
            s.get("id").is_some()
                && s.get("id") == context.get("id")
                && same_number(s.get("revision"), context.get("revision"))
                && same_number(s.get("position"), context.get("position"))
        })
    } else {
        state_context.is_none()
            && same_number(state.get("currentIndex"), target.get("currentIndex"))
            && state.get("queue") == target.get("queue")
    };
    let time_matches = state
        .get("time")
        .and_then(Value::as_f64)
        .zip(target.get("position").and_then(Value::as_f64))
        .is_some_and(|(a, b)| (a - b).abs() <= 5.0);
    queue_matches
        && state.get("playing") == target.get("playing")
        && state.get("trackId") == target_queue.get(index as usize)
        && time_matches
        && state.get("shuffle") == target.get("shuffle")
        && same_number(state.get("repeat"), target.get("repeat"))
}

pub(crate) async fn acknowledge_in(
    tx: &mut Transaction<'_, Postgres>,
    redis: &redis::Client,
    user: Uuid,
    session_hash: &str,
    id: Uuid,
    ack: Ack,
) -> Result<Value, CommandError> {
    let device = sqlx::query("SELECT auth_session_id,token_hash,name FROM connected_devices WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL FOR UPDATE")
        .bind(id).bind(user).fetch_optional(&mut **tx).await?.ok_or(CommandError::DeviceNotFound)?;
    let owner: Option<String> = device.try_get("auth_session_id")?;
    let token: String = device.try_get("token_hash")?;
    if owner.as_deref() != Some(session_hash)
        || !device_poll::matches_hash(&ack.receiver_hash, &token)
    {
        return Err(CommandError::Forbidden);
    }
    let row = sqlx::query("SELECT command,status,expires_at>clock_timestamp() AS active FROM device_commands WHERE id=$1 AND device_id=$2 AND sequence::bigint=$3 FOR UPDATE")
        .bind(ack.id).bind(id).bind(ack.sequence).fetch_optional(&mut **tx).await?
        .ok_or(CommandError::AckConflict)?;
    active_actor(tx, user, session_hash).await?;
    let status: String = row.try_get("status")?;
    let active: bool = row.try_get("active")?;
    if status != "delivered" || !active {
        return Err(CommandError::AckConflict);
    }
    let command = row.try_get::<sqlx::types::Json<Value>, _>("command")?.0;
    if ack.success
        && command["action"] == "handoff"
        && !confirms_handoff(&ack.state, &command["handoff"])
    {
        return Err(CommandError::HandoffMismatch);
    }
    if ack.success && command["action"] == "queue" {
        let actual_queue = &ack.state["queue"];
        if actual_queue != &command["trackIds"]
            || (actual_queue.as_array().is_some_and(|q| !q.is_empty())
                && !same_number(ack.state.get("currentIndex"), command.get("currentIndex")))
        {
            return Err(CommandError::QueueMismatch);
        }
    }
    let error = if ack.success {
        None
    } else {
        Some(ack.error.filter(|s| !s.is_empty()).unwrap_or_else(|| {
            "Playback was blocked. Open Mint and start playback on the destination.".to_owned()
        }))
    };
    let updated = sqlx::query("WITH stamp AS MATERIALIZED (SELECT clock_timestamp() AS instant) UPDATE device_commands SET status=$2,acknowledged_at=stamp.instant,error=$3 FROM stamp WHERE device_commands.id=$1 AND status='delivered' AND expires_at>stamp.instant")
        .bind(ack.id).bind(if ack.success { "succeeded" } else { "failed" }).bind(error)
        .execute(&mut **tx).await?;
    if updated.rows_affected() != 1 {
        return Err(CommandError::AckConflict);
    }
    sqlx::query(&format!("UPDATE connected_devices SET state=$2,last_seen_at=clock_timestamp(),{} WHERE id=$1", device_poll::HEARD))
        .bind(id)
        .bind(sqlx::types::Json(&ack.state))
        .execute(&mut **tx)
        .await?;
    let name: String = device.try_get("name")?;
    device_poll::publish(redis, user, id, &name, &ack.state)
        .await
        .map_err(|_| CommandError::Unavailable)?;
    active_actor(tx, user, session_hash).await?;
    Ok(json!({"ok":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Value {
        json!({
            "playing": true, "time": 12, "duration": 30, "volume": 50,
            "trackId": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
            "queue": ["aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"],
            "currentIndex": 0, "shuffle": false, "repeat": 0
        })
    }

    #[test]
    fn command_validation_strips_unknown_fields_and_checks_queue_and_edits() {
        let command = json!({"action":"pause","ignored":true,"expected":{
            "trackId":null,"index":0,"contextId":null,"revision":null,"ignored":true
        }});
        assert_eq!(
            parse_command(&command).unwrap(),
            json!({"action":"pause","expected":{"trackId":null,"index":0,"contextId":null,"revision":null}})
        );
        assert!(
            parse_command(&json!({"action":"queue","trackIds":[],"currentIndex":30})).is_some()
        );
        assert!(parse_command(&json!({"action":"queue","trackIds":["aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"],"currentIndex":1})).is_none());
        assert!(parse_command(&json!({"action":"seek","value":-1})).is_none());
        assert!(parse_command(&json!({"action":"shuffle","value":1})).is_some());
        assert!(parse_command(&json!({"action":"shuffle","value":2})).is_none());
        assert!(parse_command(&json!({"action":"along","value":2})).is_none());
        assert_eq!(parse_command(&json!({"action":"along","value":1,"extra":1})), Some(json!({"action":"along","value":1})));
        assert!(parse_command(&json!({"action":"repeat","value":2})).is_some());
        for (value, allowed) in [(-1.0, true), (0.0, true), (45.0, true), (-2.0, false), (0.5, false), (721.0, false)] {
            assert_eq!(parse_command(&json!({"action":"sleep","value":value})).is_some(), allowed);
        }
        assert!(parse_command(&json!({"action":"repeat","value":0.5})).is_none());
        assert!(parse_command(&json!({"action":"queue-edit","edit":{"action":"move","entryId":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"}})).is_none());
        assert_eq!(
            parse_command(&json!({"action":"queue-edit","edit":{"action":"remove","entryId":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","extra":1}})).unwrap(),
            json!({"action":"queue-edit","edit":{"action":"remove","entryId":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"}})
        );
        let track = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        for edit in [
            json!({"action":"play","index":3,"trackId":track}),
            json!({"action":"remove","index":3,"trackId":track}),
            json!({"action":"move","index":3,"trackId":track,"before":1}),
            json!({"action":"append","trackId":track,"next":true}),
            json!({"action":"clear"}),
        ] {
            let command = json!({"action":"queue-edit","edit":edit});
            assert_eq!(parse_command(&command), Some(command));
        }
        for edit in [
            json!({"action":"play","trackId":track}),
            json!({"action":"remove","index":-1,"trackId":track}),
            json!({"action":"move","index":1,"trackId":track,"before":track}),
            json!({"action":"append","trackId":track,"next":"yes"}),
        ] {
            assert!(parse_command(&json!({"action":"queue-edit","edit":edit})).is_none());
        }
    }

    #[test]
    fn ack_validation_requires_complete_state_and_utf16_limits() {
        let mut ack = json!({
            "id":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
            "sequence":1,"success":false,"token":"x".repeat(32),
            "error":"🎵".repeat(250),"state":state()
        });
        assert!(parse_ack(&ack).is_ok());
        ack["error"] = json!("🎵".repeat(251));
        assert!(matches!(parse_ack(&ack), Err(CommandError::Invalid)));
        ack["error"] = json!("");
        ack["state"].as_object_mut().unwrap().remove("queue");
        assert!(matches!(parse_ack(&ack), Err(CommandError::Invalid)));
        ack["state"] = state();
        ack["sequence"] = json!(0);
        assert!(matches!(parse_ack(&ack), Err(CommandError::Invalid)));
    }

    #[test]
    fn a_state_says_when_it_plays_along_and_when_the_song_began() {
        let mut value = state();
        value["startedAt"] = json!(1_700_000_000_000.5);
        value["along"] = json!(false);
        let kept = device_poll::parse_state(&value, true).unwrap();
        assert_eq!((&kept["startedAt"], kept.get("along")), (&json!(1_700_000_000_000.5), None));
        value["startedAt"] = Value::Null;
        value["along"] = json!(true);
        let kept = device_poll::parse_state(&value, true).unwrap();
        assert_eq!((kept.get("startedAt"), &kept["along"]), (None, &json!(true)));
        let mut value = json!({"queue":["a","b"],"currentIndex":0,"trackId":"a","repeat":0});
        assert_eq!(device_poll::next_id(&value), "b");
        value["currentIndex"] = json!(1);
        assert_eq!(device_poll::next_id(&value), Value::Null);
        value["repeat"] = json!(2);
        assert_eq!(device_poll::next_id(&value), "a");
    }

    #[test]
    fn a_move_continues_from_the_current_playhead() {
        let mut value = state();
        advance(&mut value, 8.0);
        assert_eq!(value["time"], json!(20.0));
        advance(&mut value, 60.0);
        assert_eq!(value["time"], json!(30.0));
        value["playing"] = json!(false);
        value["time"] = json!(4);
        advance(&mut value, 8.0);
        assert_eq!(value["time"], json!(4));
    }

    #[test]
    fn confirms_explicit_and_progressive_handoffs() {
        let mut value = state();
        let mut target = json!({
            "queue":value["queue"],"currentIndex":0,"position":7,"playing":true,
            "shuffle":false,"repeat":0
        });
        assert!(confirms_handoff(&value, &target));
        target["position"] = json!(6.9);
        assert!(!confirms_handoff(&value, &target));
        target["position"] = json!(12);
        let id = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
        target["queueContext"] =
            json!({"id":id,"total":2,"offset":1,"revision":2,"position":1,"shuffle":false});
        value["queueContext"] =
            json!({"id":id,"total":2,"offset":0,"revision":2,"position":1,"shuffle":false});
        value["queue"] = json!([
            "dddddddd-dddd-4ddd-8ddd-dddddddddddd",
            "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        ]);
        value["queueEntryIds"] = json!([
            "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee",
            "ffffffff-ffff-4fff-8fff-ffffffffffff"
        ]);
        value["currentIndex"] = json!(1);
        assert!(device_poll::parse_state(&value, true).is_some());
        assert!(confirms_handoff(&value, &target));
        value["queueContext"]["revision"] = json!(3);
        assert!(!confirms_handoff(&value, &target));
    }
}
