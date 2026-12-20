//! Account-owned saved searches and their durable metadata-enrichment queue.
use super::*;
use chrono::SecondsFormat;
use serde_json::{json, Value};
use sqlx::{postgres::PgRow, Postgres, Transaction};

const BODY_LIMIT: usize = 15_000;
const AUTH_MESSAGE: &str = "Approved membership required.";
const SAVE_ERROR: &str = "Search request could not be saved. Try again.";
const LOAD_ERROR: &str = "Search requests could not be loaded. Try again.";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Track {
    stage: String,
    playable: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchRequest {
    id: Uuid,
    user_id: Uuid,
    query: String,
    normalized_query: String,
    status: String,
    enrichment_status: String,
    enrichment_revision: String,
    music_brainz_recording_id: Option<String>,
    track_id: Option<Uuid>,
    track: Option<Track>,
    created_at: String,
    updated_at: String,
    closed_at: Option<String>,
}

fn timestamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn view(row: PgRow) -> Result<SearchRequest, sqlx::Error> {
    let stage: Option<String> = row.try_get("track_stage")?;
    let track = stage
        .map(|stage| {
            Ok::<_, sqlx::Error>(Track {
                stage,
                playable: row.try_get("track_playable")?,
            })
        })
        .transpose()?;
    let closed_at: Option<DateTime<Utc>> = row.try_get("closed_at")?;
    Ok(SearchRequest {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        query: row.try_get("query")?,
        normalized_query: row.try_get("normalized_query")?,
        status: row.try_get("status")?,
        enrichment_status: row.try_get("enrichment_status")?,
        enrichment_revision: row.try_get("enrichment_revision")?,
        music_brainz_recording_id: row.try_get("musicbrainz_recording_id")?,
        track_id: row.try_get("track_id")?,
        track,
        created_at: timestamp(row.try_get("created_at")?),
        updated_at: timestamp(row.try_get("updated_at")?),
        closed_at: closed_at.map(timestamp),
    })
}

fn view_sql(single: bool) -> String {
    format!(
        "SELECT r.id,r.user_id,r.query,r.normalized_query,r.status::text AS status,
         r.enrichment_status::text AS enrichment_status,r.musicbrainz_recording_id,t.id AS track_id,
         r.enrichment_revision::text AS enrichment_revision,
         r.created_at,r.updated_at,r.closed_at,t.stage::text AS track_stage,
         COALESCE(({}),false) AS track_playable
         FROM search_requests r LEFT JOIN tracks t ON t.id=r.track_id AND {}
         WHERE r.user_id=$3 {}
         ORDER BY r.created_at DESC,r.id DESC LIMIT {}",
        playback_queue::playable(),
        local_track::upload_access("$3"),
        if single { "AND r.id=$4" } else { "" },
        if single { 1 } else { 50 }
    )
}

fn roots(state: &State) -> (String, Option<String>) {
    let indexed = state
        .music_dir
        .to_string_lossy()
        .trim_end_matches('/')
        .to_owned();
    let acquired = state
        .acquired_dir
        .as_ref()
        .map(|root| root.to_string_lossy().trim_end_matches('/').to_owned());
    (indexed, acquired)
}

async fn list(state: &State, user: Uuid) -> Result<Vec<SearchRequest>, sqlx::Error> {
    let (indexed, acquired) = roots(state);
    sqlx::query(&view_sql(false))
        .bind(indexed)
        .bind(acquired)
        .bind(user)
        .fetch_all(&state.db)
        .await?
        .into_iter()
        .map(view)
        .collect()
}

async fn get_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
    indexed: &str,
    acquired: Option<&str>,
) -> Result<SearchRequest, SaveError> {
    let row = sqlx::query(&view_sql(true))
        .bind(indexed)
        .bind(acquired)
        .bind(user)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(SaveError::Storage)?;
    Ok(view(row)?)
}

enum SaveError {
    NotFound,
    Ineligible,
    Storage,
}

impl From<sqlx::Error> for SaveError {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

fn save_error(error_kind: SaveError) -> Response {
    match error_kind {
        SaveError::NotFound => error(StatusCode::NOT_FOUND, "Search request not found."),
        SaveError::Ineligible => error(
            StatusCode::CONFLICT,
            "Search request is not eligible to retry.",
        ),
        SaveError::Storage => error(StatusCode::SERVICE_UNAVAILABLE, SAVE_ERROR),
    }
}

fn whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{d}'
            | '\u{20}'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

enum Input {
    Create { query: String, normalized: String },
    Cancel(Uuid),
    Retry(Uuid),
}

fn input(value: Value) -> Option<Input> {
    let object = value.as_object()?;
    if let Some(raw) = object.get("query").and_then(Value::as_str) {
        let query = raw.trim_matches(whitespace);
        if (2..=100).contains(&query.chars().count()) && !query.contains('\0') {
            let normalized = query
                .split(whitespace)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            return Some(Input::Create {
                query: query.to_owned(),
                normalized,
            });
        }
    }
    let id = music_state_routes::uuid(object.get("id")?.as_str()?)?;
    match object.get("action")?.as_str()? {
        "cancel" => Some(Input::Cancel(id)),
        "retry" => Some(Input::Retry(id)),
        _ => None,
    }
}

async fn create(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    query: &str,
    normalized: &str,
) -> Result<Uuid, SaveError> {
    // A conflicting row can be cancelled between INSERT and SELECT. Retry
    // without updating it: even a no-op UPDATE would invalidate a worker claim.
    for _ in 0..8 {
        let inserted = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO search_requests(user_id,query,normalized_query,status,enrichment_status)
             VALUES($1,$2,$3,'active','queued')
             ON CONFLICT (user_id,normalized_query) WHERE status='active'
             DO NOTHING RETURNING id",
        )
        .bind(user)
        .bind(query)
        .bind(normalized)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(id) = inserted {
            return Ok(id);
        }
        let existing = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM search_requests
             WHERE user_id=$1 AND normalized_query=$2 AND status='active'
             FOR UPDATE",
        )
        .bind(user)
        .bind(normalized)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(id) = existing {
            return Ok(id);
        }
    }
    Err(SaveError::Storage)
}

async fn cancel(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
) -> Result<Uuid, SaveError> {
    sqlx::query_scalar::<_, Uuid>(
        "UPDATE search_requests SET status='cancelled',enrichment_status='failed',
         closed_at=now(),updated_at=now() WHERE user_id=$1 AND id=$2 RETURNING id",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(SaveError::NotFound)
}

async fn retry(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
) -> Result<Uuid, SaveError> {
    let result = sqlx::query_scalar::<_, Uuid>(
        "UPDATE search_requests SET status='active',enrichment_status='queued',
         closed_at=NULL,updated_at=now()
         WHERE user_id=$1 AND id=$2 AND
         (status='closed' OR (status='active' AND track_id IS NULL
          AND enrichment_status IN ('not_found','ambiguous','failed')))
         RETURNING id",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await;
    match result {
        Ok(Some(id)) => Ok(id),
        Ok(None) => Err(SaveError::Ineligible),
        Err(sqlx::Error::Database(error))
            if error.code().as_deref() == Some("23505")
                && error.constraint() == Some("search_requests_active_identity_idx") =>
        {
            Err(SaveError::Ineligible)
        }
        Err(_) => Err(SaveError::Storage),
    }
}

fn valid_browser_origin(state: &State, headers: &HeaderMap) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next().and_then(|value| value.to_str().ok()) else {
        return false;
    };
    origins.next().is_none()
        && state
            .browser_origins
            .iter()
            .any(|allowed| allowed == origin)
}

fn valid_content_type(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::CONTENT_TYPE).iter();
    let Some(content_type) = values.next().and_then(|value| value.to_str().ok()) else {
        return false;
    };
    values.next().is_none()
        && content_type
            .split(';')
            .next()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
}

async fn read(state: State, headers: HeaderMap) -> Response {
    let session = match browser_session(&state, &headers, AUTH_MESSAGE).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let result = checked_playback_operation(
        &state,
        &session,
        async {
            timeout(IO_TIMEOUT, list(&state, session.user_id))
                .await
                .map_err(|_| ())?
                .map_err(|_| ())
        },
        |_| error(StatusCode::SERVICE_UNAVAILABLE, LOAD_ERROR),
        AUTH_MESSAGE,
    )
    .await;
    match result {
        Ok(requests) => Json(json!({ "requests": requests })).into_response(),
        Err(response) => response,
    }
}

async fn write(state: State, request: Request) -> Response {
    let session = match browser_session(&state, request.headers(), AUTH_MESSAGE).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if !valid_browser_origin(&state, request.headers()) {
        return error(StatusCode::FORBIDDEN, "Request origin not allowed.");
    }
    if !valid_content_type(request.headers()) {
        return error(StatusCode::BAD_REQUEST, "Send a JSON request.");
    }
    let allowed = checked_playback_operation(
        &state,
        &session,
        limit(
            &state,
            &format!("search-request:{}", session.user_id),
            30,
            600,
        ),
        |_| error(StatusCode::SERVICE_UNAVAILABLE, SAVE_ERROR),
        AUTH_MESSAGE,
    )
    .await;
    match allowed {
        Ok(true) => {}
        Ok(false) => {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many search requests. Try again in ten minutes.",
            )
        }
        Err(response) => return response,
    }
    let body = checked_playback_operation(
        &state,
        &session,
        async {
            match timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
                Ok(Ok(bytes)) => Ok(bytes),
                Ok(Err(_)) => Err(error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Request exceeds the 15000-byte limit.",
                )),
                Err(_) => Err(error(
                    StatusCode::REQUEST_TIMEOUT,
                    "Request body timed out.",
                )),
            }
        },
        |response| response,
        AUTH_MESSAGE,
    )
    .await;
    let value = match body {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).ok().and_then(input),
        Err(response) => return response,
    };
    let Some(value) = value else {
        return error(StatusCode::BAD_REQUEST, "Invalid search request.");
    };
    let user = session.user_id;
    let (indexed, acquired) = roots(&state);
    let result = guarded_playback_mutation(
        &state,
        &session,
        IO_TIMEOUT,
        Some("4s"),
        move |tx| {
            Box::pin(async move {
                let id = match value {
                    Input::Create { query, normalized } => {
                        create(tx, user, &query, &normalized).await?
                    }
                    Input::Cancel(id) => cancel(tx, user, id).await?,
                    Input::Retry(id) => retry(tx, user, id).await?,
                };
                get_in(tx, user, id, &indexed, acquired.as_deref()).await
            })
        },
        save_error,
    )
    .await;
    match result {
        Ok(request) => Json(json!({ "request": request })).into_response(),
        Err(response) => response,
    }
}

pub(super) async fn browser_get(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
) -> Response {
    read(state, headers).await
}

pub(super) async fn browser_post(AxumState(state): AxumState<State>, request: Request) -> Response {
    write(state, request).await
}

#[cfg(test)]
mod tests {
    include!("search_request_tests.rs");

    #[tokio::test]
    #[ignore = "requires disposable loopback PostgreSQL"]
    async fn private_upload_links_are_redacted() -> Result<()> {
        let configured = std::env::var("API_TEST_DATABASE_URL")?;
        let mut url = fixture_url(&configured)?;
        url.set_path("/postgres");
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(url.as_str())
            .await?;
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let name = format!("mint_api_search_privacy_{}_{nonce}", std::process::id());
        sqlx::query(&format!("CREATE DATABASE \"{name}\" TEMPLATE template0"))
            .execute(&admin)
            .await?;
        url.set_path(&format!("/{name}"));
        let result = std::panic::AssertUnwindSafe(async {
            let pool = PgPoolOptions::new()
                .max_connections(1)
                .connect(url.as_str())
                .await?;
            let result = exercise_private_upload_links(&pool).await;
            pool.close().await;
            result
        })
        .catch_unwind()
        .await;
        sqlx::query(&format!("DROP DATABASE \"{name}\" WITH (FORCE)"))
            .execute(&admin)
            .await?;
        admin.close().await;
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    async fn exercise_private_upload_links(pool: &PgPool) -> Result<()> {
        sqlx::raw_sql(
            "CREATE TABLE tracks(id uuid PRIMARY KEY, source text, stage text,
                existing_library_key text, existing_file_path text, file_path text, explicit boolean);
             CREATE TABLE users(id uuid PRIMARY KEY, clean_only boolean);
             CREATE TABLE user_tracks(user_id uuid, track_id uuid, origin text);
             CREATE TABLE spotify_imports(id uuid PRIMARY KEY, user_id uuid);
             CREATE TABLE spotify_import_items(import_id uuid, user_track_id uuid);
             CREATE TABLE search_requests(id uuid PRIMARY KEY, user_id uuid, query text,
                normalized_query text, status text, enrichment_status text,
                musicbrainz_recording_id text, track_id uuid, enrichment_revision text,
                created_at timestamptz, updated_at timestamptz, closed_at timestamptz);",
        )
        .execute(pool)
        .await?;
        let owner = Uuid::parse_str("aaaaaaaa-0000-4000-8000-000000000001")?;
        let other = Uuid::parse_str("bbbbbbbb-0000-4000-8000-000000000002")?;
        let import = Uuid::parse_str("cccccccc-0000-4000-8000-000000000003")?;
        let track = Uuid::parse_str("dddddddd-0000-4000-8000-000000000004")?;
        let request = Uuid::parse_str("eeeeeeee-0000-4000-8000-000000000005")?;
        sqlx::query("INSERT INTO tracks(id,source,stage,existing_library_key,existing_file_path,file_path) VALUES($1,'upload','ready','mint-fs:song.flac','/music/song.flac',NULL)")
            .bind(track).execute(pool).await?;
        sqlx::query("INSERT INTO spotify_imports VALUES($1,$2)")
            .bind(import)
            .bind(owner)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO spotify_import_items VALUES($1,$2)")
            .bind(import)
            .bind(track)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO user_tracks VALUES($1,$2,'request')")
            .bind(other)
            .bind(track)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO search_requests VALUES($1,$2,'song','song','active','complete',NULL,$3,'1',now(),now(),NULL)")
            .bind(request).bind(other).bind(track).execute(pool).await?;

        for single in [false, true] {
            let sql = view_sql(single);
            let mut query = sqlx::query(&sql)
                .bind("/music")
                .bind(None::<String>)
                .bind(other);
            if single {
                query = query.bind(request);
            }
            let value = serde_json::to_value(view(query.fetch_one(pool).await?)?)?;
            ensure!(value["trackId"].is_null() && value["track"].is_null());
        }

        sqlx::query("UPDATE search_requests SET user_id=$1 WHERE id=$2")
            .bind(owner)
            .bind(request)
            .execute(pool)
            .await?;
        let row = sqlx::query(&view_sql(true))
            .bind("/music")
            .bind(None::<String>)
            .bind(owner)
            .bind(request)
            .fetch_one(pool)
            .await?;
        let value = serde_json::to_value(view(row)?)?;
        ensure!(value["trackId"] == track.to_string() && value["track"]["playable"] == true);

        sqlx::query("DELETE FROM spotify_import_items")
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO user_tracks VALUES($1,$2,'upload')")
            .bind(owner)
            .bind(track)
            .execute(pool)
            .await?;
        let row = sqlx::query(&view_sql(true))
            .bind("/music")
            .bind(None::<String>)
            .bind(owner)
            .bind(request)
            .fetch_one(pool)
            .await?;
        ensure!(serde_json::to_value(view(row)?)?["trackId"] == track.to_string());

        sqlx::query("UPDATE tracks SET source=NULL WHERE id=$1")
            .bind(track)
            .execute(pool)
            .await?;
        sqlx::query("UPDATE search_requests SET user_id=$1 WHERE id=$2")
            .bind(other)
            .bind(request)
            .execute(pool)
            .await?;
        let row = sqlx::query(&view_sql(true))
            .bind("/music")
            .bind(None::<String>)
            .bind(other)
            .bind(request)
            .fetch_one(pool)
            .await?;
        let value = serde_json::to_value(view(row)?)?;
        ensure!(value["trackId"] == track.to_string() && value["track"]["playable"] == true);
        Ok(())
    }
}
