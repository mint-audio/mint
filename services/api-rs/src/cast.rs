//! Links that let a speaker or TV fetch one song. It has no sign-in of its own, so the player
//! that sends it a song makes a link that plays only that song, for a few hours, and only while
//! that player stays signed in.
use super::music_state_routes::{browser_authorize, uuid};
use super::*;
use axum::http::Method;
use rand::{rngs::OsRng, RngCore};
use serde_json::json;

/// Long enough to pause a long mix over dinner.
const LIFETIME: Duration = Duration::from_secs(6 * 3600);

pub(super) async fn link(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let session = match browser_authorize(&state, &headers, &Method::POST).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = uuid(&id) else {
        return error(StatusCode::BAD_REQUEST, "Invalid track");
    };
    match limit(&state, &format!("cast:{}", session.user_id), 120, 60).await {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::TOO_MANY_REQUESTS, "Too many songs at once. Try again shortly."),
        Err(()) => return unavailable(),
    }
    let content_type = match playable_media(&state, id, session.user_id).await {
        Ok((_, file)) => media_type(&file),
        Err(response) => return response,
    };
    let mut secret = [0u8; 32];
    if OsRng.try_fill_bytes(&mut secret).is_err() {
        return unavailable();
    }
    let token = URL_SAFE_NO_PAD.encode(secret);
    let grant = format!("{id} {} {}", session.user_id, session.hash);
    let saved: Result<(), ()> = redis_value(&state, redis::cmd("SET").arg(key(&token)).arg(grant).arg("EX").arg(LIFETIME.as_secs())).await;
    if saved.is_err() {
        return unavailable();
    }
    Json(json!({"path": format!("/api/player/cast/{token}"), "type": content_type})).into_response()
}

/// `?format=mp3` is for a speaker that can't play the original.
pub(super) async fn play(
    AxumState(state): AxumState<State>,
    Path(token): Path<String>,
    RawQuery(query): RawQuery,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let expired = || error(StatusCode::NOT_FOUND, "This link has expired.");
    if token.len() != 43 {
        return expired();
    }
    let grant: Option<String> = match redis_value(&state, redis::cmd("GET").arg(key(&token))).await {
        Ok(grant) => grant,
        Err(()) => return unavailable(),
    };
    let Some((id, session)) = grant.as_deref().and_then(granted) else {
        return expired();
    };
    match playback_active(&state, &session).await {
        Ok(true) => {}
        Ok(false) => return expired(),
        Err(()) => return unavailable(),
    }
    let mp3 = (query.as_deref() == Some("format=mp3")).then_some(proto::ConvertedFormat::Mp3);
    serve_audio(state, id, method, headers, session, mp3).await
}

fn granted(grant: &str) -> Option<(Uuid, PlaybackSession)> {
    let mut parts = grant.split(' ');
    let (id, user_id, hash) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.to_owned());
    Some((id, PlaybackSession { user_id, hash }))
}

/// Only the hash is kept, as with sessions.
fn key(token: &str) -> String {
    format!("mint:cast:{}", hash(token))
}

async fn redis_value<T: redis::FromRedisValue>(state: &State, command: &redis::Cmd) -> Result<T, ()> {
    timeout(IO_TIMEOUT, async {
        let mut connection = state.redis.get_multiplexed_async_connection().await?;
        command.query_async(&mut connection).await
    })
    .await
    .map_err(|_| ())?
    .map_err(|_: redis::RedisError| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis_read::tests::{isolated_database, state, uuid as fixture_id};
    use crate::devices::device_control_tests::redis_fixture;

    async fn ask(state: &State, method: &str, path: &str, cookie: Option<&str>) -> anyhow::Result<(StatusCode, serde_json::Value)> {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(cookie) = cookie {
            request = request.header("cookie", format!("mint_session={cookie}")).header("origin", "https://allowed.example");
        }
        let response = tower::ServiceExt::oneshot(router(state.clone()), request.body(Body::empty())?).await?;
        let status = response.status();
        Ok((status, serde_json::from_slice(&to_bytes(response.into_body(), 1 << 16).await?).unwrap_or_default()))
    }

    #[tokio::test]
    #[ignore = "requires API_TEST_REDIS_SERVER"]
    async fn a_link_plays_one_song_while_its_player_is_signed_in() -> anyhow::Result<()> {
        let (scratch, _postgres, db) = isolated_database().await?;
        let (_redis, redis) = redis_fixture().await?;
        let state = State { redis, ..state(db.clone(), &scratch.0) };
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,'ada@example.invalid','Ada','x','active','user')")
            .bind(fixture_id(1)).execute(&db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser fixture')")
            .bind(hash("ada")).bind(fixture_id(1)).execute(&db).await?;
        let root = scratch.0.join("indexed").display().to_string();
        for (n, source) in [(11, None), (12, Some("upload"))] {
            sqlx::query("INSERT INTO tracks(id,title,artist,stage,existing_library_key,existing_file_path,source,ready_at) \
                VALUES($1,'Song','Ada','ready','mint-fs:' || $2,$3 || '/' || $2,$4::text::source,now())")
                .bind(fixture_id(n)).bind(format!("{n}.flac")).bind(&root).bind(source).execute(&db).await?;
        }
        let song = format!("/api/player/cast/{}", fixture_id(11));
        assert_eq!(ask(&state, "POST", &song, None).await?.0, StatusCode::FORBIDDEN);
        assert_eq!(ask(&state, "POST", &song, Some("eve")).await?.0, StatusCode::UNAUTHORIZED);
        // Someone's private upload.
        assert_eq!(ask(&state, "POST", &format!("/api/player/cast/{}", fixture_id(12)), Some("ada")).await?.0, StatusCode::NOT_FOUND);

        let (status, link) = ask(&state, "POST", &song, Some("ada")).await?;
        assert_eq!((status, &link["type"]), (StatusCode::OK, &json!("audio/flac")));
        let path = link["path"].as_str().unwrap();
        // The speaker brings no sign-in. The fixture has no media service, so a good link ends there.
        assert_eq!(ask(&state, "GET", path, None).await?.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(ask(&state, "GET", &format!("{}x", &path[..path.len() - 1]), None).await?.0, StatusCode::NOT_FOUND);
        assert_eq!(ask(&state, "GET", &song, None).await?.0, StatusCode::NOT_FOUND);

        sqlx::query("DELETE FROM sessions").execute(&db).await?;
        assert_eq!(ask(&state, "GET", path, None).await?.0, StatusCode::NOT_FOUND);
        Ok(())
    }
}
