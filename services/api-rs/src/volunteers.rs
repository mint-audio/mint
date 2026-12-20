//! Volunteer workers: admin management plus the token-authenticated agent API
//! that lets outside machines help with downloads and audio analysis. Programs of protocol 3 have plugins of their own
//! and say what those can do (`questions`); older ones take any video that the catalog names.
pub(super) mod questions;

use super::*;
use axum::{
    body::Body,
    extract::{Path, Query},
    response::Redirect,
};
use mint_analysis_lease::{
    Caller, Coordinator, FinishMeta, Telemetry, ValidatedAnalysis, WorkerMode,
};
use mint_pipeline_index::acquisition::volunteer as core;
use serde_json::{json, Map, Value};
use tokio::io::AsyncWriteExt;

const TARGETS: &[&str] = &[
    "linux-x86_64",
    "linux-aarch64",
    "macos-x86_64",
    "macos-aarch64",
    "windows-x86_64.exe",
];
const PROTOCOL: i64 = 3;
const MAX_UPLOAD: u64 = 512 * 1024 * 1024;
const RESULT_LIMIT: usize = 1_048_576;
const LEASE_EXTEND: &str = "5 minutes";
const MAX_FAILURES: i32 = 3;

fn coded(status: StatusCode, message: &str, code: &str) -> Response {
    (status, Json(json!({"error": message, "code": code}))).into_response()
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

struct Agent {
    id: Uuid,
    name: String,
    kinds: (bool, bool),
}

async fn agent(state: &State, headers: &HeaderMap) -> Result<Agent, Response> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| t.starts_with("mw_") && t.len() < 100);
    let Some(token) = token else {
        return Err(coded(
            StatusCode::UNAUTHORIZED,
            "Invalid worker token",
            "unauthorized",
        ));
    };
    let row = timeout(
        IO_TIMEOUT,
        sqlx::query("select id, name, status::text as status, coalesce((kinds->>'acquisition')::boolean,true) as acq, coalesce((kinds->>'analysis')::boolean,true) as ana from workers where token_hash=$1")
            .bind(token_hash(token))
            .fetch_optional(&state.db),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    let Some(row) = row else {
        return Err(coded(
            StatusCode::UNAUTHORIZED,
            "Invalid worker token",
            "unauthorized",
        ));
    };
    if row.get::<String, _>("status") != "active" {
        return Err(coded(
            StatusCode::FORBIDDEN,
            "This worker is disabled",
            "disabled",
        ));
    }
    Ok(Agent {
        id: row.get("id"),
        name: row.get("name"),
        kinds: (row.get("acq"), row.get("ana")),
    })
}

async fn json_body(request: Request, limit: usize) -> Result<Value, Response> {
    if !browser_auth::json_content_type(request.headers()) {
        return Err(coded(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "JSON content required",
            "bad-request",
        ));
    }
    let bytes = timeout(READ_TIMEOUT, to_bytes(request.into_body(), limit))
        .await
        .map_err(|_| coded(StatusCode::BAD_REQUEST, "Invalid request", "bad-request"))?
        .map_err(|_| {
            coded(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request too large",
                "too-large",
            )
        })?;
    serde_json::from_slice(&bytes).map_err(|_| {
        coded(
            StatusCode::BAD_REQUEST,
            "Invalid JSON request",
            "bad-request",
        )
    })
}

fn text(value: &Value, key: &str, max: usize) -> Option<String> {
    let v = value.get(key)?.as_str()?.trim();
    let v: String = v.chars().filter(|c| !c.is_control()).take(max).collect();
    (!v.is_empty()).then_some(v)
}

fn coordinator(state: &State) -> Coordinator {
    Coordinator::new(
        state.db.clone(),
        std::env::var("ANALYSIS_REMOTE_ONLY").as_deref() == Ok("true"),
    )
}

/// How many songs a program with plugins fetches at the same time.
fn at_once(capable: &Value) -> i64 {
    capable["concurrency"].as_i64().unwrap_or(1).clamp(1, 4)
}

/// The version of the program that this Mint was made with.
fn latest_version() -> &'static str {
    let manifest = include_str!("../../worker-rs/Cargo.toml");
    manifest.lines().find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"')).unwrap_or_default()
}

// ---------------------------------------------------------------- agent API

/// A worker repeats its last error with every heartbeat; only a change is news.
fn new_worker_error(worker: Uuid, message: &str) -> bool {
    use std::sync::{LazyLock, Mutex};
    static LAST: LazyLock<Mutex<std::collections::HashMap<Uuid, String>>> = LazyLock::new(Mutex::default);
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    last.insert(worker, message.to_owned()).as_deref() != Some(message)
}

pub(super) async fn heartbeat(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let who = match agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let ip = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|v| v.trim().chars().take(64).collect::<String>());
    let body = match json_body(request, 32 * 1024).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let version = text(&body, "version", 40);
    let os = text(&body, "os", 32);
    let arch = text(&body, "arch", 32);
    let host = text(&body, "hostname", 80);
    let last_error = text(&body, "lastError", 300);
    if let Some(message) = last_error.as_deref().filter(|message| new_worker_error(who.id, message)) {
        super::telemetry::record("worker", "error", message, "mint-worker");
    }
    let active = body
        .get("activeJobs")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(0, 64);
    let protocol = body.get("protocol").and_then(Value::as_i64).unwrap_or(2).clamp(1, 1000) as i32;
    let plugins = if protocol >= 3 { questions::plugins(&body) } else { json!([]) };
    let caps = body.get("capabilities").cloned().unwrap_or(Value::Null);
    let can_acq = caps
        .get("acquisition")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let can_ana = caps
        .get("analysis")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let concurrency = caps
        .get("concurrency")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .clamp(1, 16);
    let caps = json!({"acquisition": can_acq, "analysis": can_ana, "concurrency": concurrency});
    let tools = json!({
        "ytdlp": body.pointer("/tools/ytdlp").and_then(Value::as_str).map(|s| s.chars().take(40).collect::<String>()),
        "ffmpeg": body.pointer("/tools/ffmpeg").and_then(Value::as_str).map(|s| s.chars().take(80).collect::<String>()),
    });
    let updated = timeout(
        IO_TIMEOUT,
        sqlx::query("update workers set version=$2, os=$3, arch=$4, hostname=$5, last_error=$6, active_jobs=$7, capabilities=$8, tools=$9, last_seen_at=now(), last_ip=coalesce($10,last_ip), protocol=$11, plugins=$12, updated_at=now() where id=$1")
            .bind(who.id).bind(&version).bind(&os).bind(&arch).bind(&host).bind(&last_error)
            .bind(active as i32).bind(sqlx::types::Json(&caps)).bind(sqlx::types::Json(&tools)).bind(&ip).bind(protocol).bind(&plugins)
            .execute(&state.db),
    )
    .await;
    if !matches!(updated, Ok(Ok(_))) {
        return unavailable();
    }
    if can_ana && who.kinds.1 {
        let _ = coordinator(&state)
            .heartbeat(
                &who.id.to_string(),
                WorkerMode::Remote,
                last_error.as_deref(),
                Telemetry {
                    active_track_id: None,
                    engine_version: version.clone().unwrap_or_default(),
                    capabilities: vec!["analysis".into()],
                    last_error: None,
                },
            )
            .await;
    }
    let has = |id: &str| plugins.as_array().is_some_and(|plugins| plugins.iter().any(|plugin| plugin["id"] == id));
    // Only a hint: volunteers add plugins to their computers themselves. The data of a feature lives here.
    let suggested: Vec<Value> = state.programs.plugins().iter()
        .filter(|program| !program.does(mint_plugin::FEATURE) && [mint_plugin::DOWNLOAD, mint_plugin::CATALOG].iter().any(|what| program.does(what)) && !has(&program.id))
        .map(|program| json!({"id": program.id, "name": program.name})).collect();
    Json(json!({
        "suggested": suggested,
        "worker": {"id": who.id, "name": who.name, "status": "active",
                   "kinds": {"acquisition": who.kinds.0, "analysis": who.kinds.1}},
        "pollMs": 4000,
        "heartbeatMs": 30000,
        "latestVersion": latest_version(),
        "protocol": PROTOCOL,
        // Their plugins leave out what may not be sold, like those here.
        "commercial": billing::on(),
    }))
    .into_response()
}

pub(super) async fn claim(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let who = match agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let body = match json_body(request, 4096).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let wants = |kind: &str| {
        body.get("kinds")
            .and_then(Value::as_array)
            .is_some_and(|k| k.iter().any(|v| v.as_str() == Some(kind)))
    };
    let Ok(settings) = core::settings(&state.db).await else {
        return unavailable();
    };
    let capable =
        sqlx::query_as::<_, (Option<Value>, i32)>("select capabilities, protocol from workers where id=$1")
            .bind(who.id)
            .fetch_one(&state.db)
            .await
            .ok();
    let plugins = capable.as_ref().is_some_and(|(_, protocol)| *protocol >= 3);
    let capable = capable.and_then(|(capable, _)| capable);
    let at_once = capable.as_ref().filter(|_| plugins).map_or(1, at_once);
    let can = |key: &str| {
        capable
            .as_ref()
            .and_then(|c| c.get(key))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };

    if wants("acquisition") && who.kinds.0 && settings.acquisition && can("acquisition") {
        if !plugins {
            core::asks(&who.id.to_string());
        }
        // One with plugins gets only what it said it has; an older one never gets that.
        let row = sqlx::query(
            "update volunteer_tasks t set status='claimed', worker_id=$1, lease_id=gen_random_uuid()::text,
                    lease_expires_at=now() + interval '5 minutes', claimed_at=now(), phase='downloading',
                    progress=0, attempts=t.attempts+1, updated_at=now()
             where t.id=(select id from volunteer_tasks where status='open'
                          and case when $2 then plugin is not null and worker_id=$1 else plugin is null end
                          and (select count(*) from volunteer_tasks c where c.worker_id=$1 and c.status='claimed')<$3
                        order by created_at limit 1 for update skip locked)
             returning t.id::text, t.lease_id, t.lease_expires_at, t.video_id, t.title, t.artist, t.album, t.duration_sec, t.plugin, t.item_id",
        )
        .bind(who.id)
        .bind(plugins)
        .bind(at_once)
        .fetch_optional(&state.db)
        .await;
        match row {
            Ok(Some(r)) => {
                let expires: DateTime<Utc> = r.get("lease_expires_at");
                let mut job = json!({
                    "kind": "acquisition", "jobId": r.get::<String,_>("id"),
                    "leaseId": r.get::<String,_>("lease_id"), "leaseExpiresAt": expires,
                    "title": r.get::<String,_>("title"),
                    "artist": r.get::<String,_>("artist"), "album": r.get::<Option<String>,_>("album"),
                    "durationSec": r.get::<Option<i32>,_>("duration_sec"), "maxBytes": MAX_UPLOAD,
                });
                if let Some(plugin) = r.get::<Option<String>,_>("plugin") {
                    job["kind"] = json!("fetch");
                    job["plugin"] = json!(plugin);
                    job["item"] = json!(r.get::<Option<String>,_>("item_id"));
                } else {
                    job["videoId"] = json!(r.get::<Option<String>,_>("video_id"));
                }
                return Json(json!({"job": job})).into_response();
            }
            Ok(None) => {}
            Err(_) => return unavailable(),
        }
    }

    if wants("analysis") && who.kinds.1 && settings.analysis && can("analysis") {
        let id = who.id.to_string();
        match coordinator(&state).claim(Caller::Remote, Some(&id)).await {
            Ok(Some(lease)) => {
                let _ = sqlx::query(
                    "update analysis_workers set active_track_id=$2, seen_at=now() where id=$1",
                )
                .bind(&id)
                .bind(lease.track_id)
                .execute(&state.db)
                .await;
                let info = sqlx::query("select t.title, t.artist, a.lease_expires_at from tracks t join track_analysis a on a.track_id=t.id where t.id=$1")
                    .bind(lease.track_id)
                    .fetch_optional(&state.db)
                    .await
                    .ok()
                    .flatten();
                let expires: Option<DateTime<Utc>> =
                    info.as_ref().and_then(|r| r.get("lease_expires_at"));
                return Json(json!({"job": {
                    "kind": "analysis", "jobId": lease.track_id, "leaseId": lease.lease_id,
                    "leaseExpiresAt": expires,
                    "title": info.as_ref().map(|r| r.get::<String,_>("title")).unwrap_or_default(),
                    "artist": info.as_ref().map(|r| r.get::<String,_>("artist")).unwrap_or_default(),
                    "controls": {"maxDurationSec": lease.controls.max_duration_sec, "timeoutSec": lease.controls.timeout_sec},
                }}))
                .into_response();
            }
            Ok(None) => {}
            Err(_) => return unavailable(),
        }
    }
    Json(json!({"job": null})).into_response()
}

#[derive(Deserialize)]
pub(super) struct LeaseQuery {
    #[serde(rename = "leaseId")]
    lease_id: String,
}

fn lease_lost() -> Response {
    coded(
        StatusCode::CONFLICT,
        "The lease is no longer valid",
        "lease-lost",
    )
}

pub(super) async fn progress(
    AxumState(state): AxumState<State>,
    Path(job): Path<String>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let who = match agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let body = match json_body(request, 4096).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(lease) = text(&body, "leaseId", 64) else {
        return coded(StatusCode::BAD_REQUEST, "leaseId required", "bad-request");
    };
    let phase = text(&body, "phase", 20).unwrap_or_else(|| "downloading".into());
    let phase = if ["downloading", "uploading", "analyzing"].contains(&phase.as_str()) {
        phase
    } else {
        "downloading".into()
    };
    let pct = body
        .get("progress")
        .and_then(Value::as_f64)
        .map(|p| p.clamp(0.0, 1.0));
    let bytes = body
        .get("bytes")
        .and_then(Value::as_i64)
        .filter(|b| *b >= 0);
    if let Ok(id) = Uuid::parse_str(&job) {
        let acq = sqlx::query(&format!("update volunteer_tasks set lease_expires_at=now() + interval '{LEASE_EXTEND}', phase=$4, progress=coalesce($5,progress), bytes=coalesce($6,bytes), updated_at=now() where id=$1 and worker_id=$2 and lease_id=$3 and status='claimed' returning lease_expires_at"))
            .bind(id).bind(who.id).bind(&lease).bind(&phase).bind(pct.map(|p| p as f32)).bind(bytes)
            .fetch_optional(&state.db).await;
        match acq {
            Ok(Some(r)) => {
                return Json(json!({"ok": true, "leaseExpiresAt": r.get::<DateTime<Utc>, _>("lease_expires_at")})).into_response();
            }
            Ok(None) => {}
            Err(_) => return unavailable(),
        }
        if let Ok(lease_uuid) = Uuid::parse_str(&lease) {
            let ana = sqlx::query(&format!("update track_analysis set lease_expires_at=now() + interval '{LEASE_EXTEND}', updated_at=now() where lease_id=$1 and track_id=$2 and status='running' and lease_expires_at > now() returning lease_expires_at"))
                .bind(lease_uuid).bind(id).fetch_optional(&state.db).await;
            if let Ok(Some(r)) = ana {
                return Json(json!({"ok": true, "leaseExpiresAt": r.get::<Option<DateTime<Utc>>, _>("lease_expires_at")})).into_response();
            }
        }
    }
    lease_lost()
}

fn container_of(head: &[u8]) -> Option<&'static str> {
    if head.len() >= 4 && head[..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        Some("webm")
    } else if head.len() >= 8 && &head[4..8] == b"ftyp" {
        Some("mp4")
    } else {
        None
    }
}

/// Whether it begins like any music file; what it really is shows when Mint decodes it.
fn looks_like_music(head: &[u8]) -> bool {
    container_of(head).is_some()
        || [&b"fLaC"[..], b"OggS", b"RIFF", b"ID3", b"wvpk", b"MAC "].iter().any(|start| head.starts_with(start))
        || matches!(head, [0xFF, second, ..] if second & 0xE0 == 0xE0)
}

pub(super) async fn upload(
    AxumState(state): AxumState<State>,
    Path(job): Path<String>,
    Query(query): Query<LeaseQuery>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let who = match agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Ok(id) = Uuid::parse_str(&job) else {
        return lease_lost();
    };
    let task = sqlx::query("select duration_sec, plugin is not null as chosen from volunteer_tasks where id=$1 and worker_id=$2 and lease_id=$3 and status='claimed' and lease_expires_at > now()")
        .bind(id).bind(who.id).bind(&query.lease_id).fetch_optional(&state.db).await;
    let (expected, chosen): (Option<i32>, bool) = match task {
        Ok(Some(r)) => (r.get("duration_sec"), r.get("chosen")),
        Ok(None) => return lease_lost(),
        Err(_) => return unavailable(),
    };
    let meta: Value = headers
        .get("x-mint-meta")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() < 4096)
        .and_then(|v| URL_SAFE_NO_PAD.decode(v.trim_end_matches('=')).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    if let (Some(want), Some(got)) = (expected, meta.get("durationSec").and_then(Value::as_f64)) {
        let tolerance = (want as f64 * 0.15).max(15.0);
        if want > 0 && (got - want as f64).abs() > tolerance {
            let _ = sqlx::query("update volunteer_tasks set status='failed', error='Downloaded audio length does not match the track.', updated_at=now() where id=$1 and status='claimed'")
                .bind(id).execute(&state.db).await;
            return coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Duration mismatch",
                "invalid-media",
            );
        }
    }
    if let Some(len) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
    {
        if len > MAX_UPLOAD {
            return coded(StatusCode::PAYLOAD_TOO_LARGE, "File too large", "too-large");
        }
    }
    let dir = match core::prepare_staging() {
        Ok(d) => d,
        Err(_) => return unavailable(),
    };
    let part = dir.join(format!("{id}.part"));
    let done = dir.join(format!("{id}.audio"));
    let mut file = match tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode_0600()
        .open(&part)
        .await
    {
        Ok(f) => f,
        Err(_) => return unavailable(),
    };
    let mut stream = request.into_body().into_data_stream();
    let mut total = 0u64;
    let mut head = Vec::with_capacity(16);
    let outcome: Result<(), Response> = async {
        use futures_util::StreamExt;
        loop {
            let next = timeout(Duration::from_secs(60), stream.next())
                .await
                .map_err(|_| coded(StatusCode::REQUEST_TIMEOUT, "Upload stalled", "timeout"))?;
            let Some(chunk) = next else { break };
            let chunk = chunk
                .map_err(|_| coded(StatusCode::BAD_REQUEST, "Upload interrupted", "bad-request"))?;
            total += chunk.len() as u64;
            if total > MAX_UPLOAD {
                return Err(coded(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "File too large",
                    "too-large",
                ));
            }
            if head.len() < 12 {
                let need = 12 - head.len();
                head.extend_from_slice(&chunk[..chunk.len().min(need)]);
            }
            file.write_all(&chunk).await.map_err(|_| unavailable())?;
        }
        file.flush().await.map_err(|_| unavailable())?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(response) = outcome {
        let _ = tokio::fs::remove_file(&part).await;
        return response;
    }
    let music = if chosen { looks_like_music(&head) } else { container_of(&head).is_some() };
    if total == 0 || !music {
        let _ = tokio::fs::remove_file(&part).await;
        let _ = sqlx::query("update volunteer_tasks set status='failed', error='The upload was not an audio file that Mint plays.', updated_at=now() where id=$1 and status='claimed'")
            .bind(id).execute(&state.db).await;
        return coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Not an audio file that Mint plays",
            "invalid-media",
        );
    }
    if tokio::fs::rename(&part, &done).await.is_err() {
        return unavailable();
    }
    let marked = sqlx::query("update volunteer_tasks set status='uploaded', staged_path=$4, bytes=$5, meta=$6, phase='uploading', progress=1, updated_at=now() where id=$1 and worker_id=$2 and lease_id=$3 and status='claimed'")
        .bind(id).bind(who.id).bind(&query.lease_id).bind(done.to_string_lossy().to_string())
        .bind(total as i64).bind(sqlx::types::Json(&meta))
        .execute(&state.db).await;
    match marked {
        Ok(r) if r.rows_affected() == 1 => {
            let _ = sqlx::query("update workers set acquisition_done=acquisition_done+1, bytes=bytes+$2, completed=completed+1 where id=$1")
                .bind(who.id).bind(total as i64).execute(&state.db).await;
            Json(json!({"ok": true})).into_response()
        }
        _ => {
            let _ = tokio::fs::remove_file(&done).await;
            lease_lost()
        }
    }
}

trait Mode600 {
    fn mode_0600(&mut self) -> &mut Self;
}
impl Mode600 for tokio::fs::OpenOptions {
    fn mode_0600(&mut self) -> &mut Self {
        self.mode(0o600)
    }
}

pub(super) async fn analysis_audio(
    AxumState(state): AxumState<State>,
    Path(job): Path<String>,
    Query(query): Query<LeaseQuery>,
    headers: HeaderMap,
) -> Response {
    let who = match agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (Ok(lease), Ok(track)) = (Uuid::parse_str(&query.lease_id), Uuid::parse_str(&job)) else {
        return lease_lost();
    };
    let _ = who;
    match coordinator(&state).active(lease).await {
        Ok(Some(active)) if active.track_id == track => {}
        Ok(_) => return lease_lost(),
        Err(_) => return unavailable(),
    }
    let q = format!("SELECT {TRACK_MEDIA_FIELDS} FROM tracks WHERE id=$1 AND (file_path IS NOT NULL OR existing_file_path IS NOT NULL)");
    let Ok(Ok(Some(row))) = timeout(
        IO_TIMEOUT,
        sqlx::query(&q).bind(track).fetch_optional(&state.db),
    )
    .await
    else {
        return error(StatusCode::NOT_FOUND, "Track is not available");
    };
    let Ok((root, id)) = row_media_source(&state, &row) else {
        return error(StatusCode::NOT_FOUND, "Track is not available");
    };
    let Some(content_type) = media_type(&id) else {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "This format is not supported.",
        );
    };
    let Ok(permit) = state.stream_slots.clone().try_acquire_owned() else {
        return unavailable();
    };
    let mut client = proto::media_client::MediaClient::new(state.media.clone())
        .max_decoding_message_size(1024 * 1024 + 4096);
    let request = proto::ReadFileRequest {
        id,
        offset: 0,
        length: None,
        http: Some(proto::HttpReadOptions {
            range: None,
            head_only: false,
        }),
        root: root.into(),
    };
    let Ok(Ok(response)) = timeout(READ_TIMEOUT, client.read_file(request)).await else {
        return unavailable();
    };
    let mut stream = response.into_inner();
    let first = match timeout(READ_TIMEOUT, stream.message()).await {
        Ok(Ok(Some(v))) => v,
        _ => return unavailable(),
    };
    let Some(proto::read_file_response::Part::Header(header)) = first.part else {
        return unavailable();
    };
    if header.size_bytes == 0
        || header.size_bytes > MAX_FILE
        || header.offset != 0
        || header.length != header.size_bytes
    {
        return unavailable();
    }
    let expected = header.length;
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(2);
    tokio::spawn(async move {
        let _permit = permit;
        let mut total = 0u64;
        loop {
            match timeout(READ_TIMEOUT, stream.message()).await {
                Ok(Ok(Some(proto::ReadFileResponse {
                    part: Some(proto::read_file_response::Part::Data(data)),
                }))) if !data.is_empty()
                    && data.len() <= 65536
                    && total + data.len() as u64 <= expected =>
                {
                    total += data.len() as u64;
                    if tx.send(Ok(data.into())).await.is_err() {
                        break;
                    }
                }
                Ok(Ok(None)) if total == expected => break,
                _ => {
                    let _ = tx
                        .send(Err(std::io::Error::other("media stream failed")))
                        .await;
                    break;
                }
            }
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, expected.to_string())
        .header("x-content-type-options", "nosniff")
        .body(Body::from_stream(
            tokio_stream::wrappers::ReceiverStream::new(rx),
        ))
        .unwrap()
}

pub(super) async fn result(
    AxumState(state): AxumState<State>,
    Path(job): Path<String>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let who = match agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let body = match json_body(request, RESULT_LIMIT + 4096).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (Some(lease), Ok(track)) = (text(&body, "leaseId", 64), Uuid::parse_str(&job)) else {
        return coded(StatusCode::BAD_REQUEST, "leaseId required", "bad-request");
    };
    let Ok(lease) = Uuid::parse_str(&lease) else {
        return lease_lost();
    };
    match coordinator(&state).active(lease).await {
        Ok(Some(active)) if active.track_id == track => {}
        Ok(_) => return lease_lost(),
        Err(_) => return unavailable(),
    }
    let Some(raw) = body
        .get("result")
        .map(Value::to_string)
        .filter(|r| r.len() <= RESULT_LIMIT)
    else {
        return coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Missing or oversized result",
            "invalid-result",
        );
    };
    let Ok(validated) = ValidatedAnalysis::from_json_str(&raw) else {
        return coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Analysis result failed validation",
            "invalid-result",
        );
    };
    let id = who.id.to_string();
    let engine = text(&body, "engineVersion", 40);
    match coordinator(&state)
        .finish(
            lease,
            Some(&validated),
            None,
            FinishMeta {
                worker_id: Some(&id),
                duration_ms: body.get("durationMs").and_then(Value::as_f64),
                engine_version: engine.as_deref(),
            },
        )
        .await
    {
        Ok(rows) if !rows.is_empty() => Json(json!({"ok": true})).into_response(),
        Ok(_) => lease_lost(),
        Err(_) => unavailable(),
    }
}

pub(super) async fn fail(
    AxumState(state): AxumState<State>,
    Path(job): Path<String>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let who = match agent(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let body = match json_body(request, 8192).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(lease) = text(&body, "leaseId", 64) else {
        return coded(StatusCode::BAD_REQUEST, "leaseId required", "bad-request");
    };
    let message =
        text(&body, "error", 300).unwrap_or_else(|| "The worker reported a failure.".into());
    let release = body
        .get("release")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let Ok(id) = Uuid::parse_str(&job) else {
        return lease_lost();
    };
    // Acquisition: a returned task goes back to the pool once, else it fails and
    // the core falls back to downloading itself. One for a plugin was this worker's own offer.
    let acq = sqlx::query(
        "update volunteer_tasks set status=case when $4 and attempts < $5 and plugin is null then 'open' else 'failed' end,
                worker_id=case when $4 and attempts < $5 and plugin is null then null else worker_id end,
                lease_id=null, lease_expires_at=null, phase=null, progress=null, error=$6, updated_at=now()
         where id=$1 and worker_id=$2 and lease_id=$3 and status='claimed' returning status",
    )
    .bind(id).bind(who.id).bind(&lease).bind(release).bind(MAX_FAILURES).bind(&message)
    .fetch_optional(&state.db).await;
    match acq {
        Ok(Some(_)) => {
            if !release {
                let _ = sqlx::query("update workers set acquisition_failed=acquisition_failed+1, failed=failed+1, last_error=$2 where id=$1")
                    .bind(who.id).bind(&message).execute(&state.db).await;
            }
            return Json(json!({"ok": true})).into_response();
        }
        Ok(None) => {}
        Err(_) => return unavailable(),
    }
    let Ok(lease) = Uuid::parse_str(&lease) else {
        return lease_lost();
    };
    let wid = who.id.to_string();
    let coordinator = coordinator(&state);
    let outcome = if release {
        coordinator
            .release(lease, Some(&wid))
            .await
            .map(|r| r.len())
            .map_err(|_| ())
    } else {
        coordinator
            .finish(
                lease,
                None,
                Some(&message),
                FinishMeta {
                    worker_id: Some(&wid),
                    ..Default::default()
                },
            )
            .await
            .map(|r| r.len())
            .map_err(|_| ())
    };
    match outcome {
        Ok(n) if n > 0 => Json(json!({"ok": true})).into_response(),
        Ok(_) => lease_lost(),
        Err(_) => unavailable(),
    }
}

// --------------------------------------------------- public install/download

pub(super) async fn version() -> Response {
    Json(json!({"version": latest_version(), "targets": TARGETS})).into_response()
}

fn dist_dir() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("MINT_WORKER_DIST") {
        return Some(dir.into());
    }
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.parent()?.join("worker-dist"))
}

pub(super) async fn download(Path(target): Path<String>) -> Response {
    if !TARGETS.contains(&target.as_str()) {
        return error(StatusCode::NOT_FOUND, "Unknown target");
    }
    if let Some(path) = dist_dir().map(|d| d.join(format!("mint-worker-{target}"))) {
        if let Ok(bytes) = tokio::fs::read(&path).await {
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .header(header::CONTENT_LENGTH, bytes.len().to_string())
                .header(
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"mint-worker-{target}\""),
                )
                .body(Body::from(bytes))
                .unwrap();
        }
    }
    Redirect::temporary(&format!(
        "https://github.com/mint-audio/mint/releases/latest/download/mint-worker-{target}"
    ))
    .into_response()
}

const INSTALL_SH: &str = include_str!("../../worker-rs/install/install.sh");
const INSTALL_PS1: &str = include_str!("../../worker-rs/install/install.ps1");

fn public_origin(state: &State, headers: &HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    if host.len() > 255
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
    {
        return None;
    }
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .filter(|p| *p == "http" || *p == "https")
        .unwrap_or("https");
    let origin = format!("{proto}://{host}");
    let _ = state;
    Some(origin)
}

pub(super) async fn install_sh(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    install(&state, &headers, INSTALL_SH, "text/x-shellscript")
}
pub(super) async fn install_ps1(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
) -> Response {
    install(&state, &headers, INSTALL_PS1, "text/plain")
}

fn install(state: &State, headers: &HeaderMap, template: &str, kind: &str) -> Response {
    let Some(origin) = public_origin(state, headers) else {
        return error(StatusCode::BAD_REQUEST, "Invalid host");
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, format!("{kind}; charset=utf-8"))
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(template.replace("{{SERVER}}", &origin)))
        .unwrap()
}

// ----------------------------------------------------------------- admin API

fn clean_server(value: &str) -> Option<String> {
    let url = url::Url::parse(value.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

fn issue(server: &str, token: &str) -> Value {
    let code = format!(
        "mintw1.{}",
        URL_SAFE_NO_PAD.encode(json!({"u": server, "t": token}).to_string())
    );
    let downloads: Map<String, Value> = TARGETS
        .iter()
        .map(|t| {
            (
                (*t).to_owned(),
                Value::String(format!("{server}/api/agent/v1/download/{t}")),
            )
        })
        .collect();
    let mut commands = json!({
        "unix": format!("curl -fsSL {server}/install.sh | MINT_INVITE={code} sh"),
        "windows": format!("$env:MINT_INVITE='{code}'; irm {server}/install.ps1 | iex"),
    });
    // Nobody publishes an image, so only a server that names its own offers this.
    if let Some(image) = std::env::var("MINT_WORKER_IMAGE").ok().filter(|image| !image.trim().is_empty()) {
        commands["docker"] = json!(format!("docker run -d --name mint-worker --restart unless-stopped -e MINT_INVITE={code} {}", image.trim()));
    }
    json!({ "token": token, "inviteCode": code, "commands": commands, "downloads": downloads })
}

fn new_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    format!("mw_{}", URL_SAFE_NO_PAD.encode(bytes))
}

const VIEW: &str = "select w.id, w.name, w.status::text as status, w.version, w.os, w.arch, w.hostname, w.token_hint, w.last_seen_at, w.created_at,
    (w.last_seen_at is not null and w.last_seen_at > now() - interval '90 seconds') as online,
    coalesce((w.kinds->>'acquisition')::boolean,true) as k_acq, coalesce((w.kinds->>'analysis')::boolean,true) as k_ana,
    w.capabilities, w.tools, w.protocol, w.plugins, w.active_jobs, w.last_error, w.acquisition_done, w.acquisition_failed, w.bytes,
    coalesce(a.completed_count,0) as a_done, coalesce(a.failed_count,0) as a_failed, coalesce(a.avg_duration_ms,0) as a_avg,
    a.active_track_id, at.title as a_title, at.artist as a_artist
  from workers w
  left join analysis_workers a on a.id=w.id::text
  left join tracks at on at.id=a.active_track_id";

async fn views(state: &State, only: Option<Uuid>) -> Result<Vec<Value>, Response> {
    let query = format!("{VIEW} where ($1::uuid is null or w.id=$1) order by w.created_at");
    let rows = timeout(
        READ_TIMEOUT,
        sqlx::query(&query).bind(only).fetch_all(&state.db),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    let tasks = timeout(
        READ_TIMEOUT,
        sqlx::query("select id::text, worker_id, title, artist, phase, progress, claimed_at from volunteer_tasks where status='claimed'")
            .fetch_all(&state.db),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    let mut out = Vec::new();
    for row in rows {
        let id: Uuid = row.get("id");
        let mut current: Vec<Value> = tasks
            .iter()
            .filter(|t| t.get::<Option<Uuid>, _>("worker_id") == Some(id))
            .map(|t| {
                json!({"kind": "acquisition", "jobId": t.get::<String,_>("id"),
                    "title": t.get::<String,_>("title"), "artist": t.get::<String,_>("artist"),
                    "phase": t.get::<Option<String>,_>("phase").unwrap_or_else(|| "downloading".into()),
                    "progress": t.get::<Option<f32>,_>("progress"),
                    "startedAt": t.get::<Option<DateTime<Utc>>,_>("claimed_at")})
            })
            .collect();
        if let Some(track) = row.get::<Option<Uuid>, _>("active_track_id") {
            current.push(json!({"kind": "analysis", "jobId": track,
                "title": row.get::<Option<String>,_>("a_title").unwrap_or_default(),
                "artist": row.get::<Option<String>,_>("a_artist").unwrap_or_default(),
                "phase": "analyzing", "progress": null, "startedAt": null}));
        }
        let caps: Option<Value> = row.get("capabilities");
        let tools: Option<Value> = row.get("tools");
        let tool = |k: &str| {
            tools
                .as_ref()
                .and_then(|t| t.get(k))
                .cloned()
                .unwrap_or(Value::Null)
        };
        out.push(json!({
            "id": id, "name": row.get::<String,_>("name"), "status": row.get::<String,_>("status"),
            "online": row.get::<bool,_>("online"),
            "lastSeenAt": row.get::<Option<DateTime<Utc>>,_>("last_seen_at"),
            "createdAt": row.get::<DateTime<Utc>,_>("created_at"),
            "version": row.get::<Option<String>,_>("version"), "os": row.get::<Option<String>,_>("os"),
            "arch": row.get::<Option<String>,_>("arch"), "hostname": row.get::<Option<String>,_>("hostname"),
            "tokenHint": row.get::<String,_>("token_hint"),
            "kinds": {"acquisition": row.get::<bool,_>("k_acq"), "analysis": row.get::<bool,_>("k_ana")},
            "capabilities": caps, "protocol": row.get::<i32,_>("protocol"), "plugins": row.get::<Value,_>("plugins"),
            "tools": {"ytdlp": tool("ytdlp"), "ffmpeg": tool("ffmpeg")},
            "activeJobs": current.len().max(row.get::<i32,_>("active_jobs") as usize),
            "current": current,
            "stats": {"acquisitionDone": row.get::<i32,_>("acquisition_done"),
                "acquisitionFailed": row.get::<i32,_>("acquisition_failed"), "bytes": row.get::<i64,_>("bytes"),
                "analysisDone": row.get::<i32,_>("a_done"), "analysisFailed": row.get::<i32,_>("a_failed"),
                "avgAnalysisMs": row.get::<i32,_>("a_avg")},
            "lastError": row.get::<Option<String>,_>("last_error"),
        }));
    }
    Ok(out)
}

async fn count(state: &State, sql: &str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&state.db)
        .await
        .unwrap_or(0)
}

async fn settings_json(state: &State) -> Value {
    match core::settings(&state.db).await {
        Ok(s) => {
            json!({"acquisition": s.acquisition, "analysis": s.analysis, "pickupSeconds": s.pickup_seconds})
        }
        Err(_) => json!({"acquisition": true, "analysis": true, "pickupSeconds": 20}),
    }
}

pub(super) async fn list(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    if let Err(r) = library_admin::admin(&state, &headers).await {
        return r;
    }
    let workers = match views(&state, None).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let online = workers.iter().filter(|w| w["online"] == true).count();
    let sum = |f: &dyn Fn(&Value) -> i64| workers.iter().map(f).sum::<i64>();
    let eligible = core::eligible_acquisition_workers(&state.db)
        .await
        .unwrap_or(0);
    Json(json!({
        "workers": workers,
        "summary": {
            "total": workers.len(), "online": online,
            "activeJobs": sum(&|w| w["activeJobs"].as_i64().unwrap_or(0)),
            "acquisitionDone": sum(&|w| w["stats"]["acquisitionDone"].as_i64().unwrap_or(0)),
            "analysisDone": sum(&|w| w["stats"]["analysisDone"].as_i64().unwrap_or(0)),
            "bytes": sum(&|w| w["stats"]["bytes"].as_i64().unwrap_or(0)),
        },
        "pool": {
            "acquisition": {
                "open": count(&state, "select count(*) from volunteer_tasks where status='open'").await,
                "claimed": count(&state, "select count(*) from volunteer_tasks where status='claimed'").await,
            },
            "analysis": {
                "pending": count(&state, "select count(*) from track_analysis where status='pending'").await,
                "running": count(&state, "select count(*) from track_analysis where status='running'").await,
            },
            "eligibleOnlineAcquisition": eligible,
        },
        "settings": settings_json(&state).await,
        "serverVersion": env!("CARGO_PKG_VERSION"),
        "latestWorkerVersion": latest_version(),
    }))
    .into_response()
}

fn kinds_of(value: &Value) -> (bool, bool) {
    (
        value
            .pointer("/kinds/acquisition")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        value
            .pointer("/kinds/analysis")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    )
}

pub(super) async fn create(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let session = match library_admin::admin(&state, &headers).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let body = match library_admin::json_input(&state, request).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(name) = text(&body, "name", 60) else {
        return error(StatusCode::BAD_REQUEST, "Give the worker a name.");
    };
    let Some(server) = text(&body, "serverUrl", 200).and_then(|s| clean_server(&s)) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Enter the server address volunteers should use, like https://mint.example.com.",
        );
    };
    let count: i64 = count(&state, "select count(*) from workers").await;
    if count >= 200 {
        return error(StatusCode::CONFLICT, "Worker limit reached.");
    }
    let token = new_token();
    let (acq, ana) = kinds_of(&body);
    let inserted = sqlx::query_scalar::<_, Uuid>(
        "insert into workers(user_id,name,token_hash,token_hint,status,kinds,approved_at) values($1,$2,$3,$4,'active',$5,now()) returning id",
    )
    .bind(session.user_id)
    .bind(&name)
    .bind(token_hash(&token))
    .bind(&token[token.len() - 4..])
    .bind(sqlx::types::Json(json!({"acquisition": acq, "analysis": ana})))
    .fetch_one(&state.db)
    .await;
    let Ok(id) = inserted else {
        return unavailable();
    };
    let mut worker = match views(&state, Some(id)).await {
        Ok(mut v) if !v.is_empty() => v.remove(0),
        _ => return unavailable(),
    };
    let mut out = issue(&server, &token);
    out["worker"] = std::mem::take(&mut worker);
    (StatusCode::CREATED, Json(out)).into_response()
}

/// Frees a worker's downloads: any other may take a video, but a plugin's song was only theirs.
async fn give_back(state: &State, worker: Uuid) {
    let _ = sqlx::query(
        "update volunteer_tasks set status=case when plugin is null then 'open' else 'failed' end,
                worker_id=case when plugin is null then null else worker_id end,
                lease_id=null, lease_expires_at=null, phase=null, progress=null, updated_at=now()
         where worker_id=$1 and (status='claimed' or status='open' and plugin is not null)",
    )
    .bind(worker).execute(&state.db).await;
}

pub(super) async fn patch(
    AxumState(state): AxumState<State>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if let Err(r) = library_admin::admin(&state, &headers).await {
        return r;
    }
    let body = match library_admin::json_input(&state, request).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let name = text(&body, "name", 60);
    let status = body.get("status").and_then(Value::as_str);
    if !matches!(status, None | Some("active") | Some("disabled")) {
        return error(StatusCode::BAD_REQUEST, "Invalid status");
    }
    let kinds = body.get("kinds").map(|_| kinds_of(&body));
    let rotate = body
        .get("rotateToken")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let server = if rotate {
        match text(&body, "serverUrl", 200).and_then(|s| clean_server(&s)) {
            Some(s) => Some(s),
            None => {
                return error(
                    StatusCode::BAD_REQUEST,
                    "Enter the server address volunteers should use.",
                )
            }
        }
    } else {
        None
    };
    let token = rotate.then(new_token);
    let updated = sqlx::query(
        "update workers set name=coalesce($2,name), status=coalesce($3::worker_status,status),
                kinds=coalesce($4::jsonb,kinds), token_hash=coalesce($5,token_hash), token_hint=coalesce($6,token_hint),
                updated_at=now() where id=$1",
    )
    .bind(id)
    .bind(&name)
    .bind(status)
    .bind(kinds.map(|(a, b)| sqlx::types::Json(json!({"acquisition": a, "analysis": b}))))
    .bind(token.as_deref().map(token_hash))
    .bind(token.as_deref().map(|t| t[t.len() - 4..].to_owned()))
    .execute(&state.db)
    .await;
    match updated {
        Ok(r) if r.rows_affected() == 1 => {}
        Ok(_) => return error(StatusCode::NOT_FOUND, "Worker not found"),
        Err(_) => return unavailable(),
    }
    if status == Some("disabled") || rotate {
        // Return in-flight acquisition work to the pool immediately.
        give_back(&state, id).await;
    }
    let worker = match views(&state, Some(id)).await {
        Ok(mut v) if !v.is_empty() => v.remove(0),
        _ => return unavailable(),
    };
    let mut out = match (&token, &server) {
        (Some(t), Some(s)) => issue(s, t),
        _ => json!({}),
    };
    out["worker"] = worker;
    Json(out).into_response()
}

pub(super) async fn delete(
    AxumState(state): AxumState<State>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if let Err(r) = library_admin::admin(&state, &headers).await {
        return r;
    }
    if !browser_auth::origin_allowed(&state, request.headers(), true) {
        return error(
            StatusCode::FORBIDDEN,
            "Cross-origin changes are not allowed",
        );
    }
    give_back(&state, id).await;
    let _ = sqlx::query("delete from analysis_workers where id=$1")
        .bind(id.to_string())
        .execute(&state.db)
        .await;
    match sqlx::query("delete from workers where id=$1")
        .bind(id)
        .execute(&state.db)
        .await
    {
        Ok(r) if r.rows_affected() == 1 => Json(json!({"ok": true})).into_response(),
        Ok(_) => error(StatusCode::NOT_FOUND, "Worker not found"),
        Err(_) => unavailable(),
    }
}

pub(super) async fn update_settings(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if let Err(r) = library_admin::admin(&state, &headers).await {
        return r;
    }
    let body = match library_admin::json_input(&state, request).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let _ = core::settings(&state.db).await;
    let r = sqlx::query("update volunteer_settings set acquisition=coalesce($1,acquisition), analysis=coalesce($2,analysis) where id='global'")
        .bind(body.get("acquisition").and_then(Value::as_bool))
        .bind(body.get("analysis").and_then(Value::as_bool))
        .execute(&state.db)
        .await;
    if r.is_err() {
        return unavailable();
    }
    Json(json!({"settings": settings_json(&state).await})).into_response()
}
