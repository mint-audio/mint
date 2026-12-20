//! What administrators do with the library as a whole: what is being fetched now, and emptying it. Who counts as an
//! administrator, and how their changes are read, is here for all of their pages.
use super::*;
use serde_json::{json, Map, Value};

const AUTH_MESSAGE: &str = "Approved membership required";
const ADMIN_MESSAGE: &str = "Administrator access required";
const BODY_LIMIT: usize = 32 * 1024;

pub(super) async fn admin(state: &State, headers: &HeaderMap) -> Result<PlaybackSession, Response> {
    let session = browser_session(state, headers, AUTH_MESSAGE).await?;
    let role = timeout(
        IO_TIMEOUT,
        sqlx::query_scalar::<_, String>(
            "SELECT u.role::text FROM users u WHERE u.id=$1 AND u.status='active'",
        )
        .bind(session.user_id)
        .fetch_optional(&state.db),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    match role.as_deref() {
        Some("admin") => Ok(session),
        Some(_) => Err(error(StatusCode::FORBIDDEN, ADMIN_MESSAGE)),
        None => Err(error(StatusCode::UNAUTHORIZED, AUTH_MESSAGE)),
    }
}

pub(super) async fn json_input(state: &State, request: Request) -> Result<Value, Response> {
    if !browser_auth::origin_allowed(state, request.headers(), true) {
        return Err(error(
            StatusCode::FORBIDDEN,
            "Cross-origin changes are not allowed",
        ));
    }
    if !browser_auth::json_content_type(request.headers()) {
        return Err(error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "JSON content required",
        ));
    }
    let bytes = timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT))
        .await
        .map_err(|_| error(StatusCode::BAD_REQUEST, "Invalid JSON request"))?
        .map_err(|_| error(StatusCode::PAYLOAD_TOO_LARGE, "Request too large"))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| error(StatusCode::BAD_REQUEST, "Invalid JSON request"))
}

/// Statements run in order inside one transaction; deleting tracks cascades to likes, history, jobs, analysis and playlist entries.
const RESET_STATEMENTS: [&str; 12] = [
    "DELETE FROM spotify_import_items",
    "DELETE FROM spotify_import_offers",
    "DELETE FROM spotify_import_sources",
    "DELETE FROM spotify_imports",
    "DELETE FROM search_requests",
    "DELETE FROM playback_queues",
    "DELETE FROM playlists",
    "DELETE FROM music_collections",
    "DELETE FROM music_folders",
    "DELETE FROM music_organization",
    "DELETE FROM music_saved_albums",
    "DELETE FROM tracks",
];

/// `POST /api/admin/djx` with `reset-library`, an address from when the DJ's settings were there too.
pub(super) async fn reset(state: &State, request: Request) -> Response {
    let headers = request.headers().clone();
    if let Err(response) = admin(state, &headers).await {
        return response;
    }
    match json_input(state, request).await {
        Ok(input) => match input.as_object() {
            Some(object) => reset_library(state, object).await,
            None => error(StatusCode::BAD_REQUEST, "Invalid request"),
        },
        Err(response) => response,
    }
}

/// Wipes the catalog, acquired audio and all listening data while keeping accounts, invitations, sessions and settings.
async fn reset_library(state: &State, object: &Map<String, Value>) -> Response {
    if object.get("confirm").and_then(Value::as_str) != Some("RESET") {
        return error(StatusCode::BAD_REQUEST, "Type RESET to confirm");
    }
    let Ok(paths) =
        sqlx::query_scalar::<_, String>("SELECT file_path FROM tracks WHERE file_path IS NOT NULL")
            .fetch_all(&state.db)
            .await
    else {
        return unavailable();
    };
    let Ok(mut tx) = state.db.begin().await else {
        return unavailable();
    };
    let mut deleted = 0u64;
    for statement in RESET_STATEMENTS {
        match sqlx::query(statement).execute(&mut *tx).await {
            Ok(done) if statement.ends_with("tracks") => deleted = done.rows_affected(),
            Ok(_) => {}
            Err(_) => {
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "The reset could not be completed",
                )
            }
        }
    }
    if tx.commit().await.is_err() {
        return unavailable();
    }
    // Only audio inside the acquisition directory is removed; library files owned by the listener are never touched.
    let mut files = 0u64;
    if let Some(root) = state
        .acquired_dir
        .as_ref()
        .and_then(|dir| std::fs::canonicalize(dir).ok())
    {
        for path in paths {
            if let Ok(real) = std::fs::canonicalize(&path) {
                if real.starts_with(&root) && std::fs::remove_file(real).is_ok() {
                    files += 1;
                }
            }
        }
    }
    Json(json!({ "reset": true, "tracks": deleted, "files": files })).into_response()
}

pub(super) const OVERVIEW_SQL: &str = r#"
SELECT json_build_object(
  'now', now(),
  'stats', (SELECT json_build_object(
      'queued', count(*) FILTER (WHERE state='queued'),
      'backgroundQueued', count(*) FILTER (WHERE state='queued' AND background),
      'queuedDue', count(*) FILTER (WHERE state='queued' AND next_attempt_at<=now()),
      'running', count(*) FILTER (WHERE state='running'),
      'completed24h', count(*) FILTER (WHERE state='complete' AND updated_at>now()-interval '24 hours'),
      'completed1h', count(*) FILTER (WHERE state='complete' AND updated_at>now()-interval '1 hour'),
      'completedTotal', count(*) FILTER (WHERE state='complete'),
      'failed24h', count(*) FILTER (WHERE state='failed' AND updated_at>now()-interval '24 hours'),
      'failedTotal', count(*) FILTER (WHERE state='failed'),
      'oldestQueuedSecs', (extract(epoch FROM now()-min(created_at) FILTER (WHERE state='queued')))::int,
      'avgSecs', (avg(extract(epoch FROM updated_at-created_at)) FILTER (WHERE state='complete' AND updated_at>now()-interval '24 hours'))::int
    ) FROM acquisition_jobs),
  'active', (SELECT coalesce(json_agg(a ORDER BY a.ord, a.pos), '[]'::json) FROM (
      SELECT CASE j.state WHEN 'running' THEN 0 ELSE 1 END AS ord,
             row_number() OVER (PARTITION BY j.state ORDER BY j.background, j.bulk, j.turn, j.next_attempt_at, j.track_id) AS pos,
             j.background,
             j.track_id AS "trackId", j.state, j.attempts, j.created_at AS "createdAt",
             j.next_attempt_at AS "nextAttemptAt", j.lease_expires_at AS "leaseExpiresAt", j.updated_at AS "updatedAt",
             left(t.title,200) AS title, left(t.artist,200) AS artist, left(coalesce(t.album,''),200) AS album,
             t.stage, t.progress, left(coalesce(t.detail,''),200) AS detail, t.artwork_url AS "artworkUrl",
             coalesce(j.source_snapshot->>'provider','') AS provider, left(coalesce(u.name,''),80) AS "requestedBy"
      FROM (
        -- People with many songs waiting take turns.
        SELECT *, CASE WHEN bulk THEN row_number() OVER (
          PARTITION BY state, background, bulk, requested_by ORDER BY next_attempt_at, track_id) END AS turn
        FROM acquisition_jobs WHERE state IN ('running','queued')
      ) j JOIN tracks t ON t.id=j.track_id LEFT JOIN users u ON u.id=j.requested_by
      ORDER BY ord, pos LIMIT 60) a),
  'recent', (SELECT coalesce(json_agg(r), '[]'::json) FROM (
      SELECT j.track_id AS "trackId", j.state, j.attempts, j.updated_at AS "updatedAt",
             extract(epoch FROM j.updated_at-j.created_at)::int AS "tookSecs",
             left(t.title,200) AS title, left(t.artist,200) AS artist, t.artwork_url AS "artworkUrl",
             CASE WHEN j.state='failed' THEN left(coalesce(t.error,''),200) ELSE '' END AS error
      FROM acquisition_jobs j JOIN tracks t ON t.id=j.track_id
      WHERE j.state IN ('complete','failed','cancelled') ORDER BY j.updated_at DESC LIMIT 12) r)
)::text
"#;

/// `GET /api/admin/acquisition-overview`: live queue snapshot for the Activity tab.
pub(super) async fn acquisition_overview(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = admin(&state, &headers).await {
        return response;
    }
    let text = timeout(
        IO_TIMEOUT,
        sqlx::query_scalar::<_, String>(OVERVIEW_SQL).fetch_one(&state.db),
    )
    .await;
    match text
        .ok()
        .and_then(Result::ok)
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        Some(value) => Json(value).into_response(),
        None => unavailable(),
    }
}
