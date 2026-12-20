//! Browser-cookie artist follows: the catalog artists a listener follows.
use super::{music_state_routes as routes, *};
use serde::Deserialize;
use serde_json::json;
use sqlx::Row;

const FOLLOW_LIMIT: i64 = 500;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FollowBody {
    name: String,
    thumbnail_url: Option<String>,
    /// Add all of the artist's music, not only new releases. Stays on until the artist is unfollowed.
    #[serde(default)]
    everything: bool,
}

fn invalid() -> Response {
    error(StatusCode::BAD_REQUEST, "Invalid artist follow request.")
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
            "SELECT artist_id, name, thumbnail_url, everything, created_at FROM music_followed_artists \
             WHERE user_id = $1 ORDER BY created_at DESC, artist_id LIMIT $2",
        )
        .bind(session.user_id)
        .bind(FOLLOW_LIMIT)
        .fetch_all(&state.db)
        .await
        .map_err(|_| unavailable())
    })
    .await;
    match rows {
        Ok(rows) => Json(json!({ "artists": rows.iter().map(|row| json!({
            "id": row.get::<String, _>("artist_id"),
            "name": row.get::<String, _>("name"),
            "thumbnailUrl": row.get::<Option<String>, _>("thumbnail_url"),
            "everything": row.get::<bool, _>("everything"),
            "followedAt": browser_utilities::timestamp(row.get("created_at")),
        })).collect::<Vec<_>>() }))
        .into_response(),
        Err(response) => response,
    }
}

pub(super) async fn follow(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    private(follow_inner(state, id, request).await)
}

async fn follow_inner(state: State, id: String, request: Request) -> Response {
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
            let body: FollowBody = match routes::body(&state, &session, request).await {
                Ok(body) => body,
                Err(response) => return response,
            };
            let name = body.name.trim().to_string();
            let thumbnail = body
                .thumbnail_url
                .filter(|url| url.len() <= 2048 && url.starts_with("https://"));
            if name.is_empty() || name.chars().count() > 200 {
                return invalid();
            }
            if body.everything && !song_requests::enabled() {
                return error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Adding songs isn’t available right now.",
                );
            }
            let result = routes::checked(&state, &session, async {
                // The cap keeps a runaway client from growing the list without bound.
                sqlx::query(
                    "INSERT INTO music_followed_artists (user_id, artist_id, name, thumbnail_url, everything) \
                     SELECT $1, $2, $3, $4, $6 \
                     WHERE (SELECT count(*) FROM music_followed_artists WHERE user_id = $1) < $5 \
                        OR EXISTS (SELECT 1 FROM music_followed_artists WHERE user_id = $1 AND artist_id = $2) \
                     ON CONFLICT (user_id, artist_id) DO UPDATE SET name = EXCLUDED.name, thumbnail_url = EXCLUDED.thumbnail_url, \
                       everything = music_followed_artists.everything OR EXCLUDED.everything",
                )
                .bind(session.user_id)
                .bind(&id)
                .bind(&name)
                .bind(&thumbnail)
                .bind(FOLLOW_LIMIT)
                .bind(body.everything)
                .execute(&state.db)
                .await
                .map_err(|_| unavailable())
            })
            .await;
            match result {
                Ok(done) if done.rows_affected() == 0 => {
                    error(StatusCode::CONFLICT, "You follow too many artists.")
                }
                Ok(_) => {
                    followed_releases::followed(&state.db, &id, body.everything).await;
                    Json(json!({ "following": true })).into_response()
                }
                Err(response) => response,
            }
        }
        Method::DELETE => {
            if let Err(response) = routes::empty_body(&state, &session, request).await {
                return response;
            }
            let result = routes::checked(&state, &session, async {
                sqlx::query(
                    "DELETE FROM music_followed_artists WHERE user_id = $1 AND artist_id = $2",
                )
                .bind(session.user_id)
                .bind(&id)
                .execute(&state.db)
                .await
                .map_err(|_| unavailable())
            })
            .await;
            match result {
                Ok(_) => Json(json!({ "following": false })).into_response(),
                Err(response) => response,
            }
        }
        _ => error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed."),
    }
}
