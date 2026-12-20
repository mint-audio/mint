//! The other members: their names and photos, what they are playing when they share it, and invites by
//! name to a Jam or Blend. Playlist invites live in `collections` and are only listed here, so Home has
//! one place to look.
use super::{music_state_routes as routes, *};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;

#[cfg(test)]
#[path = "people_tests.rs"]
mod tests;

pub(super) fn routes() -> Router<State> {
    use axum::routing::{delete, patch, post, put};
    Router::new()
        .route("/api/people", get(read))
        .route("/api/people/invites", post(invite))
        .route("/api/people/invites/{id}", delete(decline))
        .route("/api/people/{id}/playing", get(playing))
        .route("/api/profile", patch(change_profile))
        .route("/api/profile/photo", put(set_photo).delete(remove_photo))
        .layer(middleware::from_fn(private_transport))
        .route("/api/photos/{token}", get(photo))
}

async fn read(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    answer(&state, &session, async { overview(&state.db, session.user_id).await.map_err(|_| unavailable()) }).await
}

async fn answer(state: &State, session: &PlaybackSession, work: impl Future<Output = Result<Value, Response>>) -> Response {
    match routes::checked(state, session, work).await {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

async fn overview(db: &PgPool, user: Uuid) -> sqlx::Result<Value> {
    let me = sqlx::query("SELECT name,share_listening,share_artists FROM users WHERE id=$1").bind(user).fetch_one(db).await?;
    let photos: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT p.user_id,p.token FROM user_photos p JOIN users u ON u.id=p.user_id WHERE u.status='active' ORDER BY (u.id=$1) DESC LIMIT 1000",
    )
    .bind(user)
    .fetch_all(db)
    .await?;
    let photos: serde_json::Map<String, Value> = photos.into_iter().map(|(id, token)| (id.to_string(), json!(token))).collect();
    Ok(json!({
        "me": {"name": me.try_get::<String, _>("name")?, "shareListening": me.try_get::<bool, _>("share_listening")?, "shareArtists": me.try_get::<bool, _>("share_artists")?},
        "photos": photos,
        "listening": listening(db, user).await?,
        "invites": invites(db, user).await?,
    }))
}

/// `$1` may hear and join `u`: they share what they play and are not in a private session.
const SHARES: &str = "u.status='active' AND u.share_listening AND u.id<>$1 \
     AND NOT EXISTS(SELECT 1 FROM music_preferences p WHERE p.user_id=u.id AND p.private_session)";

/// The device someone is listening on. One that plays along with another device or member doesn't count.
const PLAYER: &str = "SELECT d.state,d.last_seen_at FROM connected_devices d JOIN sessions s ON s.id=d.auth_session_id AND s.expires_at>now() \
     WHERE d.user_id=u.id AND d.revoked_at IS NULL AND d.last_seen_at>=clock_timestamp()-interval '25 seconds' \
       AND NOT d.state ? 'along' AND d.state->>'trackId' IS NOT NULL \
     ORDER BY (d.state->>'playing')::boolean DESC,d.last_seen_at DESC LIMIT 1";

///
/// Someone who was in a Jam before gets no way back in: its host may have removed them.
async fn listening(db: &PgPool, user: Uuid) -> sqlx::Result<Vec<Value>> {
    let rows = sqlx::query(&format!(
        "SELECT u.id,u.name,t.id AS track,t.title,t.artist,coalesce(t.explicit,false) AS explicit, \
           (SELECT j.code FROM jam_members m JOIN jams j ON j.id=m.jam_id \
            WHERE m.user_id=u.id AND m.left_at IS NULL AND j.ended_at IS NULL AND j.expires_at>now() \
              AND NOT EXISTS(SELECT 1 FROM jam_members x WHERE x.jam_id=j.id AND x.user_id=$1) LIMIT 1) AS code \
         FROM users u JOIN LATERAL ({PLAYER}) d ON (d.state->>'playing')::boolean AND NOT d.state ? 'with' \
         JOIN tracks t ON t.id=(d.state->>'trackId')::uuid AND {access} \
         WHERE {SHARES} AND NOT EXISTS(SELECT 1 FROM jam_members a JOIN jam_members b ON b.jam_id=a.jam_id AND b.user_id=$1 AND b.left_at IS NULL \
           WHERE a.user_id=u.id AND a.left_at IS NULL) \
         ORDER BY lower(u.name),u.id LIMIT 20",
        access = local_track::upload_access("$1"),
    ))
    .bind(user)
    .fetch_all(db)
    .await?;
    rows.iter()
        .map(|row| {
            let track: Uuid = row.try_get("track")?;
            Ok(json!({
                "userId": row.try_get::<Uuid, _>("id")?,
                "name": row.try_get::<String, _>("name")?,
                "track": {
                    "id": track,
                    "title": row.try_get::<String, _>("title")?,
                    "artist": row.try_get::<String, _>("artist")?,
                    "artworkUrl": format!("/api/artwork/{track}"),
                    "explicit": row.try_get::<bool, _>("explicit")?,
                },
                "jamCode": row.try_get::<Option<String>, _>("code")?,
            }))
        })
        .collect()
}

/// What someone plays right now, for a player that plays along with them (`packages/client/src/along.ts`).
async fn playing(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = routes::uuid(&id) else {
        return error(StatusCode::BAD_REQUEST, "Invalid request.");
    };
    answer(&state, &session, async { report(&state.db, session.user_id, id).await.map_err(|_| unavailable()) }).await
}

/// Null when they stopped sharing or are gone, or play something this member can't hear.
async fn report(db: &PgPool, user: Uuid, id: Uuid) -> sqlx::Result<Value> {
    let row = sqlx::query(&format!(
        "SELECT d.state,d.last_seen_at FROM users u JOIN LATERAL ({PLAYER}) d ON true \
         JOIN tracks t ON t.id=(d.state->>'trackId')::uuid AND {access} WHERE u.id=$2 AND {SHARES}",
        access = local_track::upload_access("$1"),
    ))
    .bind(user)
    .bind(id)
    .fetch_optional(db)
    .await?;
    let Some(row) = row else {
        return Ok(json!({"playing": null}));
    };
    let state = row.try_get::<sqlx::types::Json<Value>, _>("state")?.0;
    Ok(json!({"playing": {
        "playing": state["playing"],
        "time": state["time"],
        "duration": state["duration"],
        "trackId": state["trackId"],
        "nextId": device_poll::next_id(&state),
        "startedAt": state.get("startedAt"),
        "reportedAt": row.try_get::<DateTime<Utc>, _>("last_seen_at")?.timestamp_millis(),
    }}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProfileBody {
    name: Option<String>,
    share_listening: Option<bool>,
    share_artists: Option<bool>,
}

async fn change_profile(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let body: ProfileBody = match routes::body(&state, &session, request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let name = match body.name.as_deref().map(profile_name) {
        Some(None) => return error(StatusCode::UNPROCESSABLE_ENTITY, "Enter a name of at most 80 characters."),
        name => name.flatten(),
    };
    answer(&state, &session, async {
        sqlx::query("UPDATE users SET name=coalesce($2,name),share_listening=coalesce($3,share_listening),share_artists=coalesce($4,share_artists),updated_at=now() WHERE id=$1")
            .bind(session.user_id)
            .bind(name)
            .bind(body.share_listening)
            .bind(body.share_artists)
            .execute(&state.db)
            .await
            .map_err(|_| unavailable())?;
        Ok(json!({"ok": true}))
    })
    .await
}

/// The same limits as when asking for an account.
fn profile_name(input: &str) -> Option<String> {
    let name = input.trim();
    (!name.is_empty() && name.encode_utf16().count() <= 80 && !name.chars().any(char::is_control)).then(|| name.to_owned())
}

/// A photo straight from a phone's camera fits.
const MAX_PHOTO_BYTES: usize = 20 * 1024 * 1024;
const PHOTO_SIZE: u32 = 320;

async fn set_photo(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    match limit(&state, &format!("photo:{}", session.user_id), 10, 60).await {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::TOO_MANY_REQUESTS, "Wait a minute and try again."),
        Err(()) => return unavailable(),
    }
    // Opening a large photo takes a lot of memory, so one at a time.
    static ONE: Semaphore = Semaphore::const_new(1);
    answer(&state, &session, async {
        let bytes = match timeout(Duration::from_secs(60), to_bytes(request.into_body(), MAX_PHOTO_BYTES)).await {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(_)) => return Err(error(StatusCode::PAYLOAD_TOO_LARGE, "That photo is too big. Pick a smaller one.")),
            Err(_) => return Err(error(StatusCode::REQUEST_TIMEOUT, "That took too long. Try again.")),
        };
        let Ok(_slot) = ONE.acquire().await else { return Err(unavailable()) };
        let image = tokio::task::spawn_blocking(move || small_square(&bytes)).await.ok().flatten();
        let Some(image) = image else {
            return Err(error(StatusCode::UNPROCESSABLE_ENTITY, "Mint can’t open that picture. Pick a JPEG, PNG or WebP."));
        };
        sqlx::query(
            "INSERT INTO user_photos(user_id,image) VALUES($1,$2) \
             ON CONFLICT(user_id) DO UPDATE SET image=excluded.image,token=excluded.token",
        )
        .bind(session.user_id)
        .bind(image)
        .execute(&state.db)
        .await
        .map_err(|_| unavailable())?;
        Ok(json!({"ok": true}))
    })
    .await
}

/// The middle of the picture, the right way up and without what a camera writes into it, such as the place.
fn small_square(bytes: &[u8]) -> Option<Vec<u8>> {
    use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, DynamicImage, ImageDecoder, ImageReader, Limits};
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let picture = DynamicImage::from_decoder(decoder).ok()?;
    let side = picture.width().min(picture.height());
    let mut picture = picture.crop_imm((picture.width() - side) / 2, (picture.height() - side) / 2, side, side)
        .resize_exact(PHOTO_SIZE, PHOTO_SIZE, FilterType::Triangle);
    if let Some(orientation) = orientation {
        picture.apply_orientation(orientation);
    }
    let mut out = Vec::new();
    picture.to_rgb8().write_with_encoder(JpegEncoder::new_with_quality(&mut out, 85)).ok()?;
    Some(out)
}

async fn remove_photo(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    answer(&state, &session, async {
        sqlx::query("DELETE FROM user_photos WHERE user_id=$1").bind(session.user_id).execute(&state.db).await.map_err(|_| unavailable())?;
        Ok(json!({"ok": true}))
    })
    .await
}

/// Like covers, photos need no sign-in, so an `<img>` on the phone can show them. Only members learn the address.
async fn photo(AxumState(state): AxumState<State>, Path(token): Path<String>) -> Response {
    let Some(token) = routes::uuid(&token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let found = timeout(
        IO_TIMEOUT,
        sqlx::query_scalar::<_, Vec<u8>>("SELECT p.image FROM user_photos p JOIN users u ON u.id=p.user_id WHERE p.token=$1 AND u.status='active'")
            .bind(token)
            .fetch_optional(&state.db),
    )
    .await;
    match found {
        Ok(Ok(Some(image))) => (
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            image,
        )
            .into_response(),
        Ok(Ok(None)) => StatusCode::NOT_FOUND.into_response(),
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn invites(db: &PgPool, user: Uuid) -> sqlx::Result<Vec<Value>> {
    let rows = sqlx::query(
        "SELECT i.*,u.name FROM ( \
           SELECT m.id,'jam' AS kind,j.name AS title,j.code,m.from_id,m.created_at FROM member_invites m \
             JOIN jams j ON j.id=m.jam_id AND j.ended_at IS NULL AND j.expires_at>now() WHERE m.user_id=$1 \
             AND NOT EXISTS(SELECT 1 FROM jam_members x WHERE x.jam_id=j.id AND x.user_id=$1 AND x.left_at IS NULL) \
           UNION ALL SELECT m.id,'blend',b.name,b.code,m.from_id,m.created_at FROM member_invites m \
             JOIN blends b ON b.id=m.blend_id WHERE m.user_id=$1 \
             AND NOT EXISTS(SELECT 1 FROM blend_members x WHERE x.blend_id=b.id AND x.user_id=$1) \
           UNION ALL SELECT c.id,'playlist',c.title,NULL,c.owner_id,NULL FROM music_members m \
             JOIN music_collections c ON c.id=m.collection_id WHERE m.user_id=$1 AND NOT m.accepted \
         ) i JOIN users u ON u.id=i.from_id AND u.status='active' \
         ORDER BY (i.kind='jam') DESC,i.created_at DESC NULLS LAST,i.id LIMIT 20",
    )
    .bind(user)
    .fetch_all(db)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(json!({
                "id": row.try_get::<Uuid, _>("id")?,
                "kind": row.try_get::<String, _>("kind")?,
                "title": row.try_get::<String, _>("title")?,
                "code": row.try_get::<Option<String>, _>("code")?,
                "from": {"userId": row.try_get::<Uuid, _>("from_id")?, "name": row.try_get::<String, _>("name")?},
            }))
        })
        .collect()
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Place {
    Jam,
    Blend,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InviteBody {
    kind: Place,
    id: Uuid,
    user_id: Uuid,
}

async fn invite(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let body: InviteBody = match routes::body(&state, &session, request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    match limit(&state, &format!("member-invite:{}", session.user_id), 30, 60).await {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::TOO_MANY_REQUESTS, "Too many invites. Wait a minute and try again."),
        Err(()) => return unavailable(),
    }
    answer(&state, &session, async {
        match add_invite(&state.db, session.user_id, body).await {
            Ok(true) => Ok(json!({"ok": true})),
            Ok(false) => Err(error(StatusCode::NOT_FOUND, "That person can’t be invited. Try again.")),
            Err(_) => Err(unavailable()),
        }
    })
    .await
}

/// Only someone in the Jam or Blend can ask others in. False when they aren't, or when there is nobody to ask.
async fn add_invite(db: &PgPool, from: Uuid, InviteBody { kind, id, user_id }: InviteBody) -> sqlx::Result<bool> {
    let (column, inside) = match kind {
        Place::Jam => ("jam_id", "SELECT 1 FROM jam_members m JOIN jams j ON j.id=m.jam_id WHERE j.id=$3 AND m.user_id=$2 \
            AND m.left_at IS NULL AND j.ended_at IS NULL AND j.expires_at>now()"),
        Place::Blend => ("blend_id", "SELECT 1 FROM blend_members m WHERE m.blend_id=$3 AND m.user_id=$2"),
    };
    let done = sqlx::query(&format!(
        "INSERT INTO member_invites(user_id,from_id,{column}) SELECT u.id,$2,$3 FROM users u \
         WHERE u.id=$1 AND u.id<>$2 AND u.status='active' AND EXISTS({inside}) \
         ON CONFLICT(user_id,{column}) DO UPDATE SET from_id=excluded.from_id,created_at=now()"
    ))
    .bind(user_id)
    .bind(from)
    .bind(id)
    .execute(db)
    .await?;
    Ok(done.rows_affected() == 1)
}

async fn decline(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = match routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = routes::uuid(&id) else {
        return error(StatusCode::BAD_REQUEST, "Invalid request.");
    };
    answer(&state, &session, async {
        // One that is already gone is declined too.
        sqlx::query("DELETE FROM member_invites WHERE id=$1 AND user_id=$2")
            .bind(id)
            .bind(session.user_id)
            .execute(&state.db)
            .await
            .map_err(|_| unavailable())?;
        Ok(json!({"ok": true}))
    })
    .await
}
