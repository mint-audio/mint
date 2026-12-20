//! Browser administration of the Rust acquisition queue, not legacy queues.
use super::*;
use chrono::SecondsFormat;
use mint_pipeline_index::acquisition::{enqueue_in, requeue_failed_in, EnqueueResult};
use serde_json::json;
use sqlx::{Postgres, Transaction};

const MESSAGE: &str = "Acquisition jobs are unavailable. Check the database and try again.";
const AUTH: &str = "Approved membership required.";
const ADMIN: &str = "Administrator access required.";
const CONFLICT: &str = "This job changed or its requester is no longer eligible. Refresh and check it before retrying.";

fn request_allowed(state: &State, headers: &HeaderMap, mutation: bool) -> Result<(), Response> {
    if !browser_auth::origin_allowed(state, headers, mutation)
        || !headers.get_all("sec-fetch-site").iter().all(|value| {
            value.to_str().is_ok_and(|value| {
                ["same-origin", "same-site", "none"]
                    .iter()
                    .any(|allowed| value.eq_ignore_ascii_case(allowed))
            })
        })
    {
        return Err(error(StatusCode::FORBIDDEN, "Origin not allowed."));
    }
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Browser credentials required.",
        ));
    }
    Ok(())
}

async fn admin(
    tx: &mut Transaction<'_, Postgres>,
    session: &PlaybackSession,
) -> Result<(), Response> {
    let role = sqlx::query_scalar::<_, String>(
        "SELECT u.role::text FROM users u JOIN sessions s ON s.user_id=u.id
         WHERE u.id=$1 AND u.status='active' AND s.id=$2 AND s.expires_at>clock_timestamp()",
    )
    .bind(session.user_id)
    .bind(&session.hash)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
    match role.as_deref() {
        None => Err(error(StatusCode::UNAUTHORIZED, AUTH)),
        Some("admin") => Ok(()),
        Some(_) => Err(error(StatusCode::FORBIDDEN, ADMIN)),
    }
}

fn stamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

#[derive(Default)]
struct ListQuery {
    state: Option<String>,
    cursor: Option<(DateTime<Utc>, Uuid)>,
}

fn parse_query(raw: Option<String>) -> Option<ListQuery> {
    let mut result = ListQuery::default();
    for (key, value) in url::form_urlencoded::parse(raw.as_deref().unwrap_or("").as_bytes()) {
        match key.as_ref() {
            "state"
                if result.state.is_none()
                    && matches!(
                        value.as_ref(),
                        "queued" | "running" | "complete" | "failed" | "cancelled"
                    ) =>
            {
                result.state = Some(value.into_owned());
            }
            "cursor" if result.cursor.is_none() && value.len() <= 100 => {
                let (date, id) = value.split_once('|')?;
                result.cursor = Some((
                    DateTime::parse_from_rfc3339(date).ok()?.into(),
                    Uuid::parse_str(id).ok()?,
                ));
            }
            _ => return None,
        }
    }
    Some(result)
}

pub(super) async fn list(
    AxumState(state): AxumState<State>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = request_allowed(&state, &headers, false) {
        return response;
    }
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(query) = parse_query(query) else {
        return error(StatusCode::BAD_REQUEST, "Invalid jobs filter.");
    };
    let user = session.clone();
    match guarded_playback_mutation(&state, &session, Duration::from_secs(8), Some("5s"), move |tx| Box::pin(async move {
        admin(tx, &user).await?;
        let rows = sqlx::query(
            "SELECT j.track_id, j.state, j.attempts, j.updated_at,
                    left(t.title,300) AS title, left(t.artist,300) AS artist,
                    CASE WHEN j.state='failed' THEN left(t.error,300) END AS reason,
                    CASE WHEN j.state='failed' THEN j.retry_at END AS retry_at,
                    (j.state='failed' AND t.stage='failed' AND EXISTS (
                       SELECT 1 FROM users u JOIN user_tracks ut ON ut.user_id=u.id
                       WHERE u.id=j.requested_by AND u.status='active' AND ut.track_id=j.track_id
                    )) AS retry_allowed
             FROM acquisition_jobs j JOIN tracks t ON t.id=j.track_id
             WHERE ($1::text IS NULL OR j.state=$1)
               AND ($2::timestamptz IS NULL OR (j.updated_at,j.track_id)<($2,$3))
             ORDER BY j.updated_at DESC,j.track_id DESC LIMIT 51"
        )
        .bind(query.state).bind(query.cursor.map(|c| c.0)).bind(query.cursor.map(|c| c.1))
        .fetch_all(&mut **tx).await.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
        let mut jobs = Vec::new();
        let mut next = None;
        for (index, row) in rows.iter().enumerate() {
            if index == 50 { break; }
            let id: Uuid = row.try_get("track_id").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
            let updated: DateTime<Utc> = row.try_get("updated_at").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
            jobs.push(json!({
                "trackId": id,
                "title": row.try_get::<String,_>("title").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?,
                "artist": row.try_get::<String,_>("artist").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?,
                "state": row.try_get::<String,_>("state").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?,
                "attempts": row.try_get::<i32,_>("attempts").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?,
                "updatedAt": stamp(updated),
                "reason": row.try_get::<Option<String>,_>("reason").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?,
                "retryAt": row.try_get::<Option<DateTime<Utc>>,_>("retry_at").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?.map(stamp),
                "retryAllowed": row.try_get::<bool,_>("retry_allowed").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?,
            }));
            if index == 49 && rows.len() > 50 { next = Some(format!("{}|{}", stamp(updated), id)); }
        }
        admin(tx, &user).await?;
        Ok::<_, Response>(json!({"jobs": jobs, "nextCursor": next}))
    }), |response| response).await {
        Ok(data) => Json(data).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RetryBody {
    updated_at: DateTime<Utc>,
}

pub(super) async fn retry(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if let Err(response) = request_allowed(&state, request.headers(), true) {
        return response;
    }
    let session = match browser_session(&state, request.headers(), AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if !browser_auth::json_content_type(request.headers()) {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON content required.");
    }
    let id = match Uuid::parse_str(&id) {
        Ok(id) => id,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid track."),
    };
    let body = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 1024)).await {
        Ok(Ok(bytes)) => match serde_json::from_slice::<RetryBody>(&bytes) {
            Ok(body) => body,
            Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid retry request."),
        },
        _ => return error(StatusCode::BAD_REQUEST, "Invalid retry request."),
    };
    let user = session.clone();
    match guarded_playback_mutation(&state, &session, Duration::from_secs(8), Some("5s"), move |tx| Box::pin(async move {
        admin(tx, &user).await?;
        // The acquisition worker and producers always lock track before job.
        let track = sqlx::query_scalar::<_, String>("SELECT stage::text FROM tracks WHERE id=$1 FOR UPDATE")
            .bind(id).fetch_optional(&mut **tx).await.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
        let job = sqlx::query("SELECT requested_by,state,updated_at FROM acquisition_jobs WHERE track_id=$1 FOR UPDATE")
            .bind(id).fetch_optional(&mut **tx).await.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
        let Some(job) = job else { return Err(error(StatusCode::CONFLICT, CONFLICT)); };
        let job_state: String = job.try_get("state").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
        let updated: DateTime<Utc> = job.try_get("updated_at").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
        let requester: Uuid = job.try_get("requested_by").map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
        if track.as_deref() != Some("failed") || job_state != "failed" || updated != body.updated_at {
            return Err(error(StatusCode::CONFLICT, CONFLICT));
        }
        sqlx::query("UPDATE tracks SET stage='queued',progress=0,detail='Retry requested',error=NULL,updated_at=clock_timestamp() WHERE id=$1")
            .bind(id).execute(&mut **tx).await.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
        match enqueue_in(tx, &id.to_string(), &requester.to_string()).await {
            Ok(EnqueueResult::Queued) => {},
            Ok(_) => return Err(error(StatusCode::CONFLICT, CONFLICT)),
            Err(_) => return Err(error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE)),
        }
        sqlx::query("INSERT INTO track_events(track_id,stage,message) VALUES($1,'queued','Retry requested')")
            .bind(id).execute(&mut **tx).await.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))?;
        admin(tx, &user).await?;
        Ok::<_, Response>(())
    }), |response| response).await {
        Ok(()) => Json(json!({"queued": true})).into_response(),
        Err(response) => response,
    }
}

/// Queues every failed song somebody still wants, whatever it failed for.
pub(super) async fn retry_failed(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = request_allowed(&state, &headers, true) {
        return response;
    }
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let user = session.clone();
    match guarded_playback_mutation(
        &state,
        &session,
        Duration::from_secs(8),
        Some("5s"),
        move |tx| {
            Box::pin(async move {
                admin(tx, &user).await?;
                requeue_failed_in(tx, true)
                    .await
                    .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, MESSAGE))
            })
        },
        |response| response,
    )
    .await
    {
        Ok(queued) => Json(json!({ "queued": queued })).into_response(),
        Err(response) => response,
    }
}

#[cfg(test)]
#[path = "acquisition_admin_tests.rs"]
mod tests;
