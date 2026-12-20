//! Browser-cookie album saves: the catalog artists a listener follows.
use super::{music_state_routes as routes, *};
use serde::Deserialize;
use serde_json::json;
use sqlx::Row;

const SAVE_LIMIT: i64 = 500;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SaveBody {
    title: String,
    artist: String,
    artwork_url: Option<String>,
}

fn invalid() -> Response {
    error(StatusCode::BAD_REQUEST, "Invalid album save request.")
}

fn valid_id(id: &str) -> bool {
    (10..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn private(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

pub(super) async fn list(AxumState(state): AxumState<State>, request: Request) -> Response {
    private(list_inner(state, request).await)
}

async fn list_inner(state: State, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    if request.uri().query().is_some() {
        return invalid();
    }
    if let Err(response) = routes::empty_body(&state, &session, request).await {
        return response;
    }
    let rows = routes::checked(&state, &session, async {
        sqlx::query(
            "SELECT a.album_id, a.title, a.artist, a.created_at, \
             COALESCE(a.artwork_url, (SELECT t.artwork_url FROM tracks t \
               WHERE t.album = a.title AND t.artwork_url LIKE 'https://%' AND coalesce(t.catalog_song_key,'') NOT LIKE 'plugin:%' \
                 AND (t.artist = a.artist OR t.artist LIKE a.artist || '%') \
               ORDER BY t.id LIMIT 1)) AS artwork_url \
             FROM music_saved_albums a \
             WHERE a.user_id = $1 ORDER BY a.created_at DESC, a.album_id LIMIT $2",
        )
        .bind(session.user_id)
        .bind(SAVE_LIMIT)
        .fetch_all(&state.db)
        .await
        .map_err(|_| unavailable())
    })
    .await;
    match rows {
        Ok(rows) => Json(json!({ "albums": rows.iter().map(|row| json!({
            "id": row.get::<String, _>("album_id"),
            "title": row.get::<String, _>("title"),
            "artist": row.get::<String, _>("artist"),
            "artworkUrl": row.get::<Option<String>, _>("artwork_url"),
            "savedAt": browser_utilities::timestamp(row.get("created_at")),
        })).collect::<Vec<_>>() }))
        .into_response(),
        Err(response) => response,
    }
}

pub(super) async fn save(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    private(save_inner(state, id, request).await)
}

async fn save_inner(state: State, id: String, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    if request.uri().query().is_some() || !valid_id(&id) {
        return invalid();
    }
    match *request.method() {
        Method::PUT => {
            let body: SaveBody = match routes::body(&state, &session, request).await {
                Ok(body) => body,
                Err(response) => return response,
            };
            let title = body.title.trim().to_string();
            let artist = body.artist.trim().to_string();
            let thumbnail = body
                .artwork_url
                .filter(|url| url.len() <= 2048 && (url.starts_with("https://") || url.starts_with("/api/plugins/")));
            if title.is_empty()
                || artist.chars().count() > 200
                || title.chars().count() > 200
            {
                return invalid();
            }
            let result = routes::checked(&state, &session, async {
                // The cap keeps a runaway client from growing the list without bound.
                sqlx::query(
                    "INSERT INTO music_saved_albums (user_id, album_id, title, artist, artwork_url) \
                     SELECT $1, $2, $3, $4, $5 \
                     WHERE (SELECT count(*) FROM music_saved_albums WHERE user_id = $1) < $6 \
                        OR EXISTS (SELECT 1 FROM music_saved_albums WHERE user_id = $1 AND album_id = $2) \
                     ON CONFLICT (user_id, album_id) DO UPDATE SET title = EXCLUDED.title, artist = EXCLUDED.artist, artwork_url = EXCLUDED.artwork_url",
                )
                .bind(session.user_id)
                .bind(&id)
                .bind(&title)
                .bind(&artist)
                .bind(&thumbnail)
                .bind(SAVE_LIMIT)
                .execute(&state.db)
                .await
                .map_err(|_| unavailable())
            })
            .await;
            match result {
                Ok(done) if done.rows_affected() == 0 => {
                    error(StatusCode::CONFLICT, "You saved too many albums.")
                }
                Ok(_) => Json(json!({ "saved": true })).into_response(),
                Err(response) => response,
            }
        }
        Method::DELETE => {
            if let Err(response) = routes::empty_body(&state, &session, request).await {
                return response;
            }
            let result = routes::checked(&state, &session, async {
                sqlx::query(
                    "DELETE FROM music_saved_albums WHERE user_id = $1 AND album_id = $2",
                )
                .bind(session.user_id)
                .bind(&id)
                .execute(&state.db)
                .await
                .map_err(|_| unavailable())
            })
            .await;
            match result {
                Ok(_) => Json(json!({ "saved": false })).into_response(),
                Err(response) => response,
            }
        }
        _ => error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed."),
    }
}
