//! Everybody on this Mint and their own pages: name and photo, public playlists, who they follow and who follows them.
//! A playlist is public (`on_profile`) unless its owner makes it private.
use super::{music_state_routes as routes, *};
use serde_json::{json, Value};
use sqlx::{Postgres, Row, Transaction};

#[cfg(test)]
#[path = "profiles_tests.rs"]
mod tests;

pub(super) fn routes() -> Router<State> {
    use axum::routing::put;
    Router::new()
        .route("/api/people/all", get(all))
        .route("/api/people/find", get(find))
        .route("/api/people/{id}", get(page))
        .route("/api/people/{id}/follow", put(follow).delete(follow))
        .route("/api/people/{id}/followers", get(followers))
        .route("/api/people/{id}/following", get(following))
        .layer(middleware::from_fn(private_transport))
}

const PLAYLISTS: i64 = 200;
const LISTED: i64 = 500;
const ARTISTS: i64 = 10;

/// One member in a list. `$1` is who looks.
const PERSON: &str = "u.id,left(u.name,200) AS name,(u.id=$1) AS me,\
    EXISTS(SELECT 1 FROM user_follows f WHERE f.user_id=$1 AND f.followed_id=u.id) AS following,\
    (SELECT count(*) FROM user_follows f JOIN users x ON x.id=f.user_id AND x.status='active' WHERE f.followed_id=u.id) AS followers,\
    (SELECT count(*) FROM music_collections c WHERE c.owner_id=u.id AND c.on_profile AND (c.rules IS NULL OR c.rules='null'::jsonb)) AS playlists";

fn person(row: &sqlx::postgres::PgRow) -> sqlx::Result<Value> {
    Ok(json!({
        "userId": row.try_get::<Uuid, _>("id")?,
        "name": row.try_get::<String, _>("name")?,
        "me": row.try_get::<bool, _>("me")?,
        "following": row.try_get::<bool, _>("following")?,
        "followers": row.try_get::<i64, _>("followers")?,
        "playlists": row.try_get::<i64, _>("playlists")?,
    }))
}

/// Everybody here: you, the people you follow, then the rest by name.
async fn all(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    answer(&state, &session, async { everyone(&state.db, session.user_id).await.map(|people| Some(json!({"people": people}))) }).await
}

async fn everyone(db: &PgPool, user: Uuid) -> sqlx::Result<Vec<Value>> {
    sqlx::query(&format!("SELECT {PERSON} FROM users u WHERE u.status='active' ORDER BY (u.id=$1) DESC,following DESC,lower(u.name),u.id LIMIT $2"))
        .bind(user)
        .bind(LISTED)
        .fetch_all(db)
        .await?
        .iter()
        .map(person)
        .collect()
}

async fn find(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let query = url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
        .find(|(key, _)| key == "q")
        .map(|(_, value)| value.trim().to_owned())
        .unwrap_or_default();
    if !(2..=100).contains(&query.chars().count()) || query.chars().any(char::is_control) {
        return Json(json!({"people": [], "playlists": []})).into_response();
    }
    match limit(&state, &format!("user-search:{}", session.user_id), 60, 60).await {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::TOO_MANY_REQUESTS, "Too many searches. Wait a minute and try again."),
        Err(()) => return unavailable(),
    }
    answer(&state, &session, async {
        let mut tx = begin(&state.db).await?;
        let playlists = shown(&mut tx, session.user_id, Shown::Named(&query)).await?;
        tx.commit().await?;
        Ok(Some(json!({"people": named(&state.db, session.user_id, &query).await?, "playlists": playlists})))
    }).await
}

/// Null is somebody who isn't here.
async fn answer(state: &State, session: &PlaybackSession, work: impl Future<Output = sqlx::Result<Option<Value>>>) -> Response {
    let work = async {
        match work.await {
            Ok(Some(body)) => Ok(body),
            Ok(None) => Err(error(StatusCode::NOT_FOUND, "That person isn’t on this Mint any more.")),
            Err(_) => Err(unavailable()),
        }
    };
    match routes::checked(state, session, work).await {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

/// By the beginning of any word of their name, never by email.
async fn named(db: &PgPool, user: Uuid, query: &str) -> sqlx::Result<Vec<Value>> {
    sqlx::query(&format!(
        "SELECT {PERSON} FROM users u WHERE u.status='active' AND (u.name ILIKE $2 || '%' ESCAPE '\\' OR u.name ILIKE '% ' || $2 || '%' ESCAPE '\\') \
         ORDER BY (u.id=$1),following DESC,(u.name ILIKE $2 || '%' ESCAPE '\\') DESC,lower(u.name),u.id LIMIT 20"
    ))
    .bind(user)
    .bind(browser_music::like_pattern(query))
    .fetch_all(db)
    .await?
    .iter()
    .map(person)
    .collect()
}

async fn page(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = routes::uuid(&id) else {
        return error(StatusCode::BAD_REQUEST, "Invalid request.");
    };
    answer(&state, &session, read(&state.db, session.user_id, id)).await
}

async fn begin(db: &PgPool) -> sqlx::Result<Transaction<'_, Postgres>> {
    let mut tx = db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").execute(&mut *tx).await?;
    sqlx::query("SET LOCAL statement_timeout = '4s'").execute(&mut *tx).await?;
    Ok(tx)
}

async fn read(db: &PgPool, user: Uuid, id: Uuid) -> sqlx::Result<Option<Value>> {
    let mut tx = begin(db).await?;
    let row = sqlx::query(&format!(
        "SELECT {PERSON},u.share_artists,u.created_at,\
           (SELECT count(*) FROM user_follows f JOIN users x ON x.id=f.followed_id AND x.status='active' WHERE f.user_id=u.id) AS follows \
         FROM users u WHERE u.id=$2 AND u.status='active'"
    ))
    .bind(user)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let mut body = person(&row)?;
    let playlists = shown(&mut tx, user, Shown::Of(id)).await?;
    let artists = if row.try_get::<bool, _>("share_artists")? { artists(&mut tx, user, id).await? } else { Vec::new() };
    tx.commit().await?;
    let more = json!({
        "follows": row.try_get::<i64, _>("follows")?,
        "since": row.try_get::<DateTime<Utc>, _>("created_at")?.timestamp_millis(),
        "playlists": playlists,
        "artists": artists,
    });
    body.as_object_mut().expect("a person is an object").extend(more.as_object().expect("an object").clone());
    Ok(Some(body))
}

enum Shown<'a> {
    /// All of one member's.
    Of(Uuid),
    /// Anybody's with these words at the start of a word of the title, except those in your library, which has them already.
    Named(&'a str),
}

/// Public playlists, as their cards need them.
async fn shown(tx: &mut Transaction<'_, Postgres>, user: Uuid, which: Shown<'_>) -> sqlx::Result<Vec<Value>> {
    let (owner, title, most) = match which {
        Shown::Of(id) => (Some(id), None, PLAYLISTS),
        Shown::Named(query) => (None, Some(browser_music::like_pattern(query)), 20),
    };
    let playlists = sqlx::query(&format!(
        "SELECT c.id,c.owner_id,left(u.name,200) AS owner_name,left(c.title,200) AS title,left(c.description,1000) AS description,\
           CASE WHEN octet_length(c.artwork_url)<=4096 THEN c.artwork_url END AS artwork_url,mine.saved,\
           (SELECT count(*) FROM music_entries e JOIN tracks t ON t.id=e.track_id WHERE e.collection_id=c.id AND {}) AS songs \
         FROM music_collections c JOIN users u ON u.id=c.owner_id AND u.status='active' \
         CROSS JOIN LATERAL (SELECT (c.owner_id=$1 OR EXISTS(SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$1 AND m.accepted)) AS saved) mine \
         WHERE c.on_profile AND (c.rules IS NULL OR c.rules='null'::jsonb) AND ($2::uuid IS NULL OR c.owner_id=$2) \
           AND ($3::text IS NULL OR (NOT mine.saved AND (c.title ILIKE $3 || '%' ESCAPE '\\' OR c.title ILIKE '% ' || $3 || '%' ESCAPE '\\'))) \
         ORDER BY c.updated_at DESC,c.id LIMIT $4",
        local_track::upload_access("$1")
    ))
    .bind(user)
    .bind(owner)
    .bind(title)
    .bind(most)
    .fetch_all(&mut **tx)
    .await?;
    let ids = playlists.iter().map(|row| row.try_get("id")).collect::<sqlx::Result<Vec<Uuid>>>()?;
    let mut covers = collections::fixed_covers(tx, user, &ids).await?;
    playlists
        .iter()
        .map(|row| {
            let id: Uuid = row.try_get("id")?;
            Ok(json!({
                "id": id,
                "ownerId": row.try_get::<Uuid, _>("owner_id")?,
                "ownerName": row.try_get::<String, _>("owner_name")?,
                "title": row.try_get::<String, _>("title")?,
                "description": row.try_get::<String, _>("description")?,
                "artworkUrl": row.try_get::<Option<String>, _>("artwork_url")?,
                "artworkUrls": covers.remove(&id).unwrap_or_default(),
                "songs": row.try_get::<i64, _>("songs")?,
                "saved": row.try_get::<bool, _>("saved")?,
            }))
        })
        .collect()
}

/// Who they played most in the last four weeks. Songs the visitor can't hear, such as private uploads, don't count.
async fn artists(tx: &mut Transaction<'_, Postgres>, user: Uuid, id: Uuid) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<(String, Uuid)> = sqlx::query_as(&format!(
        "SELECT t.artist,(array_agg(t.id ORDER BY h.created_at DESC,t.id))[1] FROM music_history h JOIN tracks t ON t.id=h.track_id \
         WHERE h.user_id=$2 AND h.created_at>now()-interval '28 days' AND t.artist<>'' AND octet_length(t.artist)<=400 AND {} \
         GROUP BY t.artist ORDER BY count(*) DESC,t.artist LIMIT $3",
        local_track::upload_access("$1")
    ))
    .bind(user)
    .bind(id)
    .bind(ARTISTS)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows.into_iter().map(|(name, track)| json!({"name": name, "artworkUrl": format!("/api/artwork/{track}?variant=artist")})).collect())
}

/// PUT follows, DELETE stops. Doing either twice is fine.
async fn follow(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let on = request.method() == Method::PUT;
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = routes::uuid(&id) else {
        return error(StatusCode::BAD_REQUEST, "Invalid request.");
    };
    answer(&state, &session, set_follow(&state.db, session.user_id, id, on)).await
}

async fn set_follow(db: &PgPool, user: Uuid, id: Uuid, on: bool) -> sqlx::Result<Option<Value>> {
    if on {
        let there: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1 AND id<>$2 AND status='active')").bind(id).bind(user).fetch_one(db).await?;
        if !there {
            return Ok(None);
        }
        sqlx::query("INSERT INTO user_follows(user_id,followed_id) VALUES($1,$2) ON CONFLICT DO NOTHING").bind(user).bind(id).execute(db).await?;
    } else {
        sqlx::query("DELETE FROM user_follows WHERE user_id=$1 AND followed_id=$2").bind(user).bind(id).execute(db).await?;
    }
    Ok(Some(json!({"following": on})))
}

async fn followers(state: AxumState<State>, id: Path<String>, request: Request) -> Response {
    around(state, id, request, "u.id=x.user_id AND x.followed_id=$2").await
}

async fn following(state: AxumState<State>, id: Path<String>, request: Request) -> Response {
    around(state, id, request, "u.id=x.followed_id AND x.user_id=$2").await
}

async fn around(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request, joined: &'static str) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = routes::uuid(&id) else {
        return error(StatusCode::BAD_REQUEST, "Invalid request.");
    };
    answer(&state, &session, list(&state.db, session.user_id, id, joined)).await
}

async fn list(db: &PgPool, user: Uuid, id: Uuid, joined: &str) -> sqlx::Result<Option<Value>> {
    let name: Option<String> = sqlx::query_scalar("SELECT left(name,200) FROM users WHERE id=$1 AND status='active'").bind(id).fetch_optional(db).await?;
    let Some(name) = name else { return Ok(None) };
    let rows = sqlx::query(&format!("SELECT {PERSON} FROM user_follows x JOIN users u ON {joined} AND u.status='active' ORDER BY x.created_at DESC,u.id LIMIT $3"))
        .bind(user)
        .bind(id)
        .bind(LISTED)
        .fetch_all(db)
        .await?;
    // A list of your own needs no name.
    Ok(Some(json!({"name": (id != user).then_some(name), "people": rows.iter().map(person).collect::<sqlx::Result<Vec<_>>>()?})))
}
