//! Who performed, wrote and produced a song.
use super::browser_catalog_search::{acquire_slot, catalog_origin, valid_text};
use super::catalog_pages::get_json;
use super::*;
use mint_pipeline_index::acquisition::valid_video_id;
use serde_json::json;

const AUTH: &str = "Approved membership required.";

#[derive(Deserialize, Serialize)]
struct Credit {
    role: String,
    names: Vec<String>,
}

#[derive(Deserialize)]
struct Credits {
    credits: Vec<Credit>,
}

/// `GET /api/player/credits/{id}` for a library song. The list is empty when nobody is known.
pub(super) async fn show(
    AxumState(state): AxumState<State>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let find = async {
        let sql = format!(
            "SELECT {} FROM tracks t WHERE t.id=$1 AND ({})",
            plugins::mixed::video(&plugins::mixed::counting(&state).await),
            local_track::upload_access("$2")
        );
        let video: Option<Option<String>> = timeout(
            IO_TIMEOUT,
            sqlx::query_scalar(&sql).bind(id).bind(session.user_id).fetch_optional(&state.db),
        )
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
        let (Some(video), Some(origin)) = (video.flatten().filter(|id| valid_video_id(id)), catalog_origin()) else {
            return Ok(Vec::new());
        };
        let _permit = acquire_slot().await.ok_or(())?;
        let path = format!("/v1/ytmusic/credits/{video}");
        let body = timeout(Duration::from_secs(12), get_json(origin, &path, 64 * 1024)).await.map_err(|_| ())??;
        let mut found: Credits = serde_json::from_slice(&body).map_err(|_| ())?;
        found.credits.retain(|credit| {
            valid_text(&credit.role, 100, false)
                && !credit.names.is_empty()
                && credit.names.iter().all(|name| valid_text(name, 200, false))
        });
        Ok::<_, ()>(found.credits)
    };
    match checked_playback_operation(&state, &session, find, |_| unavailable(), AUTH).await {
        Ok(credits) => Json(json!({"credits": credits})).into_response(),
        Err(response) => response,
    }
}
