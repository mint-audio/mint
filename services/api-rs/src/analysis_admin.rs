//! Browser administrator controls and sanitized analysis diagnostics.
use super::*;
use chrono::SecondsFormat;
use mint_analysis_lease::{Backfill, BackfillMode, Controls, Coordinator, EnqueueOptions};
use serde_json::{json, Map, Value};
use sqlx::postgres::PgRow;

const BODY_LIMIT: usize = 8192;
const SETTINGS_LIMIT: i32 = 8192;
const AUTH_MESSAGE: &str = "Approved membership required";
const ADMIN_MESSAGE: &str = "Administrator access required";
const DIAGNOSTICS_ERROR: &str =
    "Analysis diagnostics unavailable. Apply the analysis migration and check database connectivity.";
const CHANGE_ERROR: &str = "Analysis change failed. Check migrations and worker/database health.";
const TRACK_ERROR: &str = "Analysis could not be changed. Check database and worker health.";
const RATE_ERROR: &str = "Too many analysis changes; wait one minute";
const SCAN_ERROR: &str =
    "A library scan is already queuing files. Wait for it to finish or cancel it first.";

enum Action {
    Settings(Controls),
    Enqueue(EnqueueOptions),
    Cancel(Option<Uuid>),
    Backfill(BackfillMode),
}

fn remote_only() -> bool {
    std::env::var("ANALYSIS_REMOTE_ONLY").as_deref() == Ok("true")
}

fn valid_controls(value: &Value, remote_only: bool) -> Option<Controls> {
    let object = value.as_object()?;
    object.get("enabled")?.as_bool()?;
    object.get("paused")?.as_bool()?;
    if let Some(mode) = object.get("executionMode") {
        if !matches!(
            mode.as_str(),
            Some("remote-only" | "prefer-remote" | "hybrid")
        ) {
            return None;
        }
    }
    for (name, min, max) in [
        ("concurrency", 1.0, 4.0),
        ("maxDurationSec", 10.0, 7200.0),
        ("timeoutSec", 10.0, 900.0),
        ("intervalSec", 5.0, 3600.0),
        ("startHourUtc", 0.0, 23.0),
        ("endHourUtc", 0.0, 24.0),
    ] {
        let number = object.get(name)?.as_f64()?;
        if !number.is_finite() || number.fract() != 0.0 || !(min..=max).contains(&number) {
            return None;
        }
    }
    Some(Controls::from_json(
        Some(value),
        remote_only && !object.contains_key("executionMode"),
    ))
}

fn parse_action(value: &Value, track: Option<Uuid>, user: Uuid) -> Option<Action> {
    let object = value.as_object()?;
    let name = object.get("action")?.as_str()?;
    if let Some(track) = track {
        if object.len() != 1 {
            return None;
        }
        return match name {
            "cancel" => Some(Action::Cancel(Some(track))),
            "retry" | "refresh" => Some(Action::Enqueue(EnqueueOptions {
                track_id: Some(track),
                requested_by: Some(user),
                retry_failed: true,
                refresh: true,
                upgrade_v1: false,
            })),
            _ => None,
        };
    }
    if name == "settings" {
        return (object.len() == 2)
            .then(|| valid_controls(object.get("controls")?, remote_only()))
            .flatten()
            .map(Action::Settings);
    }
    if object.len() != 1 {
        return None;
    }
    match name {
        "cancel-all" => Some(Action::Cancel(None)),
        "process-all" => Some(Action::Backfill(BackfillMode::Missing)),
        "upgrade-v1" => Some(Action::Backfill(BackfillMode::UpgradeV1)),
        "reprocess-all" => Some(Action::Backfill(BackfillMode::All)),
        "backfill" | "retry-failed" | "refresh" => Some(Action::Enqueue(EnqueueOptions {
            requested_by: Some(user),
            retry_failed: name == "retry-failed",
            refresh: name == "refresh",
            ..EnqueueOptions::default()
        })),
        _ => None,
    }
}

pub(super) async fn check_admin(state: &State, session: &PlaybackSession) -> Result<(), Response> {
    let role = timeout(
        IO_TIMEOUT,
        sqlx::query_scalar::<_, String>(
            "SELECT u.role::text FROM sessions s JOIN users u ON u.id=s.user_id
             WHERE s.id=$1 AND s.user_id=$2 AND s.expires_at>clock_timestamp() AND u.status='active'",
        )
        .bind(&session.hash)
        .bind(session.user_id)
        .fetch_optional(&state.db),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    match role.as_deref() {
        None => Err(error(StatusCode::UNAUTHORIZED, AUTH_MESSAGE)),
        Some("admin") => Ok(()),
        Some(_) => Err(error(StatusCode::FORBIDDEN, ADMIN_MESSAGE)),
    }
}

async fn checked_admin<T, E>(
    state: &State,
    session: &PlaybackSession,
    operation: impl Future<Output = Result<T, E>>,
    map_error: impl FnOnce(E) -> Response,
) -> Result<T, Response> {
    check_admin(state, session).await?;
    tokio::pin!(operation);
    let mut interval = tokio::time::interval(Duration::from_secs(5));
    interval.tick().await;
    loop {
        tokio::select! {
            result = &mut operation => {
                check_admin(state, session).await?;
                return result.map_err(map_error);
            }
            _ = interval.tick() => check_admin(state, session).await?,
        }
    }
}

fn timestamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn backfill_value(backfill: Backfill) -> Value {
    json!({
        "id": backfill.id,
        "mode": backfill.mode,
        "status": backfill.status,
        "cursor": backfill.cursor,
        "upperBound": backfill.upper_bound,
        "total": backfill.total,
        "scanned": backfill.scanned,
        "queued": backfill.queued,
        "requestedBy": backfill.requested_by,
        "startedAt": timestamp(backfill.started_at),
        "updatedAt": timestamp(backfill.updated_at),
    })
}

fn backfill_row(row: PgRow) -> Result<Value, ()> {
    let mode: Option<String> = row.try_get("mode").map_err(|_| ())?;
    let status: Option<String> = row.try_get("status").map_err(|_| ())?;
    let (Some(mode), Some(status)) = (mode, status) else {
        return Err(());
    };
    if !matches!(mode.as_str(), "missing" | "upgrade-v1" | "all")
        || !matches!(status.as_str(), "queuing" | "queued" | "cancelled")
    {
        return Err(());
    }
    Ok(json!({
        "id": "global",
        "mode": mode,
        "status": status,
        "cursor": row.try_get::<Option<Uuid>, _>("cursor").map_err(|_| ())?,
        "upperBound": row.try_get::<Option<Uuid>, _>("upper_bound").map_err(|_| ())?,
        "total": row.try_get::<i32, _>("total").map_err(|_| ())?,
        "scanned": row.try_get::<i32, _>("scanned").map_err(|_| ())?,
        "queued": row.try_get::<i32, _>("queued").map_err(|_| ())?,
        "requestedBy": row.try_get::<Option<Uuid>, _>("requested_by").map_err(|_| ())?,
        "startedAt": timestamp(row.try_get("started_at").map_err(|_| ())?),
        "updatedAt": timestamp(row.try_get("updated_at").map_err(|_| ())?),
    }))
}

fn worker(row: PgRow) -> Result<Value, ()> {
    let mut object = Map::new();
    let id: String = row.try_get("id").map_err(|_| ())?;
    let mode: String = row.try_get("mode").map_err(|_| ())?;
    let seen: DateTime<Utc> = row.try_get("seen_at").map_err(|_| ())?;
    let has_error: bool = row.try_get("has_error").map_err(|_| ())?;
    let has_last_error: bool = row.try_get("has_last_error").map_err(|_| ())?;
    object.insert("id".into(), json!(id));
    object.insert("mode".into(), json!(mode));
    object.insert("seenAt".into(), json!(timestamp(seen)));
    object.insert(
        "online".into(),
        json!(row.try_get::<bool, _>("online").map_err(|_| ())?),
    );
    object.insert(
        "error".into(),
        json!(has_error.then_some("Worker reported an error. Check worker logs.")),
    );
    object.insert(
        "lastError".into(),
        json!(has_last_error.then_some("An analysis error was recorded. Check worker logs.")),
    );
    object.insert(
        "completedCount".into(),
        json!(row.try_get::<i32, _>("completed_count").map_err(|_| ())?),
    );
    object.insert(
        "failedCount".into(),
        json!(row.try_get::<i32, _>("failed_count").map_err(|_| ())?),
    );
    object.insert(
        "avgDurationMs".into(),
        json!(row.try_get::<i32, _>("avg_duration_ms").map_err(|_| ())?),
    );
    object.insert(
        "activeTrackId".into(),
        json!(row
            .try_get::<Option<Uuid>, _>("active_track_id")
            .map_err(|_| ())?),
    );
    if let Some(engine) = row
        .try_get::<Option<String>, _>("engine_version")
        .map_err(|_| ())?
    {
        object.insert("engineVersion".into(), json!(engine));
    }
    if let Some(text) = row
        .try_get::<Option<String>, _>("capabilities")
        .map_err(|_| ())?
    {
        if let Ok(Value::Array(capabilities)) = serde_json::from_str::<Value>(&text) {
            const KNOWN: &[&str] = &[
                "dsp-v2",
                "ebur128",
                "bark12",
                "mfcc13",
                "hpcp-key",
                "genre-mood",
            ];
            let safe: Vec<&str> = capabilities
                .iter()
                .filter_map(Value::as_str)
                .filter(|value| KNOWN.contains(value))
                .collect();
            object.insert("capabilities".into(), json!(safe));
        }
    }
    Ok(Value::Object(object))
}

fn recent(row: PgRow) -> Result<Value, ()> {
    let has_error: bool = row.try_get("has_error").map_err(|_| ())?;
    Ok(json!({
        "trackId": row.try_get::<Uuid, _>("track_id").map_err(|_| ())?,
        "title": row.try_get::<String, _>("title").map_err(|_| ())?,
        "artist": row.try_get::<String, _>("artist").map_err(|_| ())?,
        "status": row.try_get::<String, _>("status").map_err(|_| ())?,
        "attempts": row.try_get::<i32, _>("attempts").map_err(|_| ())?,
        "version": row.try_get::<i32, _>("version").map_err(|_| ())?,
        "updatedAt": timestamp(row.try_get("updated_at").map_err(|_| ())?),
        "error": has_error.then_some("An analysis error was recorded. Check worker logs."),
    }))
}

async fn diagnostics(state: &State, user: Uuid) -> Result<Value, ()> {
    let counts = sqlx::query(
        "SELECT count(*) FILTER (WHERE t.stage IN ('ready','analyzing')
                 AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL))::bigint AS total,
          count(*) FILTER (WHERE t.stage IN ('ready','analyzing')
                 AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL)
                 AND a.status='complete' AND a.version>=2)::bigint AS v2,
          count(*) FILTER (WHERE t.stage IN ('ready','analyzing')
                 AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL)
                 AND ((a.status='complete' AND a.version=1)
                   OR (a.status IN ('pending','running') AND a.result->>'version'='1')))::bigint AS v1
         FROM tracks t LEFT JOIN track_analysis a ON a.track_id=t.id",
    )
    .fetch_one(&state.db)
    .await
    .map_err(|_| ())?;
    let total: i64 = counts.try_get("total").map_err(|_| ())?;
    let v2: i64 = counts.try_get("v2").map_err(|_| ())?;
    let v1: i64 = counts.try_get("v1").map_err(|_| ())?;
    let rows =
        sqlx::query("SELECT status,count(*)::bigint AS count FROM track_analysis GROUP BY status")
            .fetch_all(&state.db)
            .await
            .map_err(|_| ())?;
    let mut statuses = Map::new();
    for row in rows {
        let status: String = row.try_get("status").map_err(|_| ())?;
        if !matches!(
            status.as_str(),
            "pending" | "running" | "complete" | "failed" | "cancelled"
        ) {
            return Err(());
        }
        statuses.insert(
            status,
            json!(row.try_get::<i64, _>("count").map_err(|_| ())?),
        );
    }
    let settings = sqlx::query_scalar::<_, Option<String>>(
        "SELECT CASE WHEN octet_length(controls::text)<=$1 THEN controls::text END
         FROM analysis_settings WHERE id='global'",
    )
    .bind(SETTINGS_LIMIT)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| ())?
    .flatten()
    .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let controls = Controls::from_json(settings.as_ref(), remote_only());
    let workers_sql = format!(
        "SELECT CASE WHEN octet_length(id)<=80 AND id ~ '^[A-Za-z0-9_-]+$'
                     THEN id ELSE 'worker-' || md5(id) END AS id, mode, seen_at,
         seen_at > clock_timestamp()-interval '60 seconds' AS online,
         error IS NOT NULL AND error<>'' AS has_error,
         last_error IS NOT NULL AND last_error<>'' AS has_last_error,
         completed_count,failed_count,avg_duration_ms,
         CASE WHEN active_track_id IS NULL OR EXISTS (
           SELECT 1 FROM tracks t WHERE t.id=analysis_workers.active_track_id AND ({})
         ) THEN active_track_id END AS active_track_id,
         CASE WHEN engine_version IN ('mint-dsp-v1','mint-dsp-v2','mint-dsp-v3','scheduler')
              THEN engine_version END AS engine_version,
         CASE WHEN octet_length(capabilities::text)<=$1
                   AND jsonb_typeof(capabilities)='array'
              THEN capabilities::text END AS capabilities
         FROM analysis_workers WHERE seen_at>now()-interval '24 hours'
         ORDER BY seen_at DESC LIMIT 20",
        local_track::upload_access("$2")
    );
    let workers = sqlx::query(&workers_sql)
        .bind(SETTINGS_LIMIT)
        .bind(user)
        .fetch_all(&state.db)
        .await
        .map_err(|_| ())?
        .into_iter()
        .map(worker)
        .collect::<Result<Vec<_>, _>>()?;
    let recent_sql = format!(
        "SELECT a.track_id,left(t.title,512) AS title,left(t.artist,512) AS artist,
         a.status,a.attempts,a.version,a.updated_at,a.error IS NOT NULL AND a.error<>'' AS has_error
         FROM track_analysis a JOIN tracks t ON t.id=a.track_id
         WHERE ({})
         ORDER BY a.updated_at DESC LIMIT 50",
        local_track::upload_access("$1")
    );
    let recent = sqlx::query(&recent_sql)
        .bind(user)
        .fetch_all(&state.db)
        .await
        .map_err(|_| ())?
        .into_iter()
        .map(recent)
        .collect::<Result<Vec<_>, _>>()?;
    let backfill = sqlx::query(
        "SELECT CASE WHEN octet_length(mode)<=32 THEN mode END AS mode,
         CASE WHEN octet_length(status)<=32 THEN status END AS status,
         cursor,upper_bound,total,scanned,queued,requested_by,started_at,updated_at
         FROM analysis_backfills WHERE id='global'",
    )
    .fetch_optional(&state.db)
    .await
    .map_err(|_| ())?
    .map(backfill_row)
    .transpose()?;
    Ok(json!({
        "version": mint_analysis_lease::ANALYSIS_VERSION,
        "total": total,
        "covered": v2+v1,
        "v2Covered": v2,
        "v1Covered": v1,
        "statuses": statuses,
        "controls": controls,
        "workers": workers,
        "recent": recent,
        "backfill": backfill,
        "notes": [
            "Original media is read-only; connected processors measure audio features.",
            "Existing v1 measurements remain available while tracks are upgraded.",
            "Library scans build a persistent queue in resumable batches of up to 500.",
            "Failed and cancelled jobs require an explicit retry.",
        ],
    }))
}

pub(super) async fn get(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    let session = match browser_session(&state, &headers, AUTH_MESSAGE).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    match checked_admin(
        &state,
        &session,
        async {
            timeout(IO_TIMEOUT, diagnostics(&state, session.user_id))
                .await
                .map_err(|_| ())?
        },
        |_| error(StatusCode::SERVICE_UNAVAILABLE, DIAGNOSTICS_ERROR),
    )
    .await
    {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

pub(super) async fn post(AxumState(state): AxumState<State>, request: Request) -> Response {
    change(state, None, request).await
}

pub(super) async fn track_post(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    change(state, Some(id), request).await
}

async fn change(state: State, track: Option<String>, request: Request) -> Response {
    let session = match browser_session(&state, request.headers(), AUTH_MESSAGE).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if let Err(response) = check_admin(&state, &session).await {
        return response;
    }
    if !browser_auth::origin_allowed(&state, request.headers(), true) {
        return error(
            StatusCode::FORBIDDEN,
            "Cross-origin changes are not allowed",
        );
    }
    if !browser_auth::json_content_type(request.headers()) {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON content required");
    }
    let track = match track {
        Some(id) => match queue_id(&id) {
            Some(id) => Some(id),
            None => return error(StatusCode::BAD_REQUEST, "Invalid track"),
        },
        None => None,
    };
    let input = match checked_admin(
        &state,
        &session,
        async {
            let bytes = timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT))
                .await
                .map_err(|_| ())?
                .map_err(|_| ())?;
            serde_json::from_slice::<Value>(&bytes).map_err(|_| ())
        },
        |_| error(StatusCode::BAD_REQUEST, "Invalid JSON request"),
    )
    .await
    {
        Ok(input) => input,
        Err(response) => return response,
    };
    let Some(action) = parse_action(&input, track, session.user_id) else {
        return error(
            StatusCode::BAD_REQUEST,
            if track.is_some() {
                "Invalid analysis action"
            } else {
                "Invalid analysis controls"
            },
        );
    };
    let (key, max, fail) = if track.is_some() {
        (
            format!("analysis-change:{}", session.user_id),
            60,
            TRACK_ERROR,
        )
    } else {
        (
            format!("analysis-admin:{}", session.user_id),
            30,
            CHANGE_ERROR,
        )
    };
    match checked_admin(&state, &session, limit(&state, &key, max, 60), |_| {
        error(StatusCode::SERVICE_UNAVAILABLE, fail)
    })
    .await
    {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::TOO_MANY_REQUESTS, RATE_ERROR),
        Err(response) => return response,
    }
    let state = state.clone();
    let session = session.clone();
    let operation = tokio::spawn(async move {
        let mut guard = begin_mutation_guard(&state, &session).await?;
        let admin =
            sqlx::query_scalar::<_, bool>("SELECT role::text='admin' FROM users WHERE id=$1")
                .bind(session.user_id)
                .fetch_one(&mut **guard.tx())
                .await
                .map_err(|_| unavailable())?;
        if !admin {
            return Err(error(StatusCode::FORBIDDEN, ADMIN_MESSAGE));
        }
        if let Some(track) = track {
            let query = format!(
                "SELECT ({}) FROM tracks t WHERE t.id=$1 FOR SHARE OF t",
                local_track::upload_access("$2")
            );
            let visible = sqlx::query_scalar::<_, bool>(&query)
                .bind(track)
                .bind(session.user_id)
                .fetch_optional(&mut **guard.tx())
                .await
                .map_err(|_| unavailable())?;
            if visible == Some(false) {
                return Err(error(StatusCode::NOT_FOUND, "Track unavailable"));
            }
        }
        if let Action::Settings(controls) = action {
            sqlx::query(
                "INSERT INTO analysis_settings(id,controls,updated_by,updated_at)
                 VALUES('global',$1,$2,now())
                 ON CONFLICT(id) DO UPDATE SET controls=excluded.controls,
                   updated_by=excluded.updated_by,updated_at=now()",
            )
            .bind(sqlx::types::Json(&controls))
            .bind(session.user_id)
            .execute(&mut **guard.tx())
            .await
            .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, fail))?;
            guard.commit().await?;
            return Ok((StatusCode::OK, json!({"controls": controls})));
        }
        // Coordinator owns its write transaction. Keep the authorization locks
        // until that transaction has resolved, even after client disconnect.
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(IO_TIMEOUT)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query(
                        "SELECT set_config('statement_timeout','4s',false),
                         set_config('lock_timeout','3s',false)",
                    )
                    .execute(connection)
                    .await?;
                    Ok(())
                })
            })
            .connect_lazy_with((*state.db.connect_options()).clone());
        let coordinator = Coordinator::new(pool.clone(), false);
        let result = match action {
            Action::Enqueue(options) => coordinator.enqueue(options).await.map(|count| {
                if track.is_some() {
                    (StatusCode::OK, json!({"queued":count}))
                } else {
                    (StatusCode::OK, json!({"queued":count,"batchLimit":500}))
                }
            }),
            Action::Cancel(id) => coordinator
                .cancel(id)
                .await
                .map(|rows| (StatusCode::OK, json!({"cancelled":rows.len()}))),
            Action::Backfill(mode) => coordinator
                .start_backfill(mode, Some(session.user_id))
                .await
                .map(|run| match run {
                    Some(run) => (
                        StatusCode::ACCEPTED,
                        json!({"backfill":backfill_value(run)}),
                    ),
                    None => (StatusCode::CONFLICT, json!({"error":SCAN_ERROR})),
                }),
            Action::Settings(_) => unreachable!(),
        };
        pool.close().await;
        let result = result.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, fail))?;
        guard.commit().await?;
        Ok(result)
    });
    match timeout(Duration::from_secs(12), operation).await {
        Ok(Ok(Ok((status, body)))) => (status, Json(body)).into_response(),
        Ok(Ok(Err(response))) => response,
        _ => error(StatusCode::SERVICE_UNAVAILABLE, fail),
    }
}

#[cfg(test)]
#[path = "analysis_admin_tests.rs"]
pub(crate) mod tests;
