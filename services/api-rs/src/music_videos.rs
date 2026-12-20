//! The optional Song/Video switch: whether a song has an official music video, fetching it once
//! someone asks for it, and streaming it. Songs themselves always play the album audio.
use super::{browser_catalog_search as catalog, *};
use mint_pipeline_index::acquisition::videos;
use serde_json::json;
use sqlx::Row;

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route(
            "/api/player/video/{id}",
            get(look).post(want).layer(middleware::from_fn(private_transport)),
        )
        .route("/api/player/video/{id}/file", get(file))
}

/// The member and a song they may play.
async fn song(
    state: &State,
    id: &str,
    method: &Method,
    headers: &HeaderMap,
) -> Result<(PlaybackSession, Uuid, sqlx::postgres::PgRow), Response> {
    let session = music_state_routes::browser_authorize(state, headers, method).await?;
    let id = music_state_routes::uuid(id)
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "Invalid track"))?;
    let access = local_track::upload_access("$2");
    let query = format!(
        "SELECT t.title,t.artist,t.duration_sec,t.source::text AS source,v.file_path FROM tracks t \
         LEFT JOIN music_videos v ON v.track_id=t.id WHERE t.id=$1 AND ({access})"
    );
    match timeout(
        IO_TIMEOUT,
        sqlx::query(&query).bind(id).bind(session.user_id).fetch_optional(&state.db),
    )
    .await
    {
        Ok(Ok(Some(row))) => Ok((session, id, row)),
        Ok(Ok(None)) => Err(error(StatusCode::NOT_FOUND, "Track is not available")),
        _ => Err(unavailable()),
    }
}

fn answer(state: &str) -> Response {
    Json(json!({ "state": state })).into_response()
}

async fn look(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let (_, id, row) = match song(&state, &id, &method, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    if !videos::enabled() {
        return answer("none");
    }
    // A listener's own upload is private; its name is not sent to the catalog.
    let (Some(origin), false) = (
        catalog::catalog_origin(),
        row.get::<Option<String>, _>("source").as_deref() == Some("upload"),
    ) else {
        return answer("none");
    };
    let Some(_slot) = catalog::acquire_slot().await else {
        return unavailable();
    };
    let id = id.to_string();
    let found = videos::state(
        &state.db,
        origin.as_str(),
        &id,
        row.get("title"),
        row.get("artist"),
        row.get::<Option<i32>, _>("duration_sec").unwrap_or(0),
    );
    match timeout(Duration::from_secs(15), found).await {
        Ok(Ok(state)) => answer(&state),
        _ => unavailable(),
    }
}

async fn want(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let (_, id, _) = match song(&state, &id, &method, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    if !videos::enabled() {
        return answer("none");
    }
    match timeout(IO_TIMEOUT, videos::want(&state.db, &id.to_string())).await {
        Ok(Ok(state)) => answer(state.as_deref().unwrap_or("none")),
        _ => unavailable(),
    }
}

async fn file(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let (session, _, row) = match song(&state, &id, &method, &headers).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    let Some(path) = row.get::<Option<String>, _>("file_path") else {
        return error(StatusCode::NOT_FOUND, "The video is not ready");
    };
    let Ok((root, name)) =
        media_source(&state.music_dir, state.acquired_dir.as_deref(), None, None, Some(path))
    else {
        return unavailable();
    };
    let mut response = serve_file(state, root, name, method, headers, session, None).await;
    // The file service knows MP4 as audio.
    if response.status().is_success() {
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
    }
    response
}
