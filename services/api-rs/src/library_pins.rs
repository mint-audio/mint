//! Pins for the albums, artists, stations and Blends in a listener's library. Each pin is a flag on the row that
//! puts the item in the library, so it goes when the item does. Playlists are pinned with their organization.
use super::{music_state_routes as routes, *};
use serde_json::{json, Value};
use sqlx::{Postgres, Row, Transaction};

pub(super) async fn list(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT 'album' AS kind, album_id AS id FROM music_saved_albums WHERE user_id=$1 AND pinned \
         UNION ALL SELECT 'artist', artist_id FROM music_followed_artists WHERE user_id=$1 AND pinned \
         UNION ALL SELECT 'blend', blend_id::text FROM blend_members WHERE user_id=$1 AND pinned \
         UNION ALL SELECT 'station', station_id::text FROM saved_stations WHERE user_id=$1 AND pinned \
         ORDER BY 1,2",
    )
    .bind(user)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(json!({"kind":row.try_get::<&str,_>("kind")?,"id":row.try_get::<&str,_>("id")?}))
        })
        .collect()
}

/// PUT pins, DELETE unpins.
pub(super) async fn pin(
    AxumState(state): AxumState<State>,
    Path((kind, id)): Path<(String, String)>,
    request: Request,
) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let sql = match kind.as_str() {
        "album" => "UPDATE music_saved_albums SET pinned=$3 WHERE user_id=$1 AND album_id=$2",
        "artist" => "UPDATE music_followed_artists SET pinned=$3 WHERE user_id=$1 AND artist_id=$2",
        "blend" => "UPDATE blend_members SET pinned=$3 WHERE user_id=$1 AND blend_id::text=$2",
        "station" => "UPDATE saved_stations SET pinned=$3 WHERE user_id=$1 AND station_id::text=$2",
        _ => return error(StatusCode::BAD_REQUEST, "Invalid pin request."),
    };
    if request.uri().query().is_some() || id.contains('\0') {
        return error(StatusCode::BAD_REQUEST, "Invalid pin request.");
    }
    let pinned = *request.method() == Method::PUT;
    if let Err(response) = routes::empty_body(&state, &session, request).await {
        return response;
    }
    let result = routes::checked(&state, &session, async {
        sqlx::query(sql)
            .bind(session.user_id)
            .bind(&id)
            .bind(pinned)
            .execute(&state.db)
            .await
            .map_err(|_| unavailable())
    })
    .await;
    match result {
        Ok(done) if done.rows_affected() == 0 => error(
            StatusCode::NOT_FOUND,
            "That isn't in your library any more.",
        ),
        Ok(_) => Json(json!({ "pinned": pinned })).into_response(),
        Err(response) => response,
    }
}
