//! Themes members make, share with each other, and the one this server opens with.
//! A theme is only stored here; every client reads it through the same strict schema (`packages/client/src/theme.ts`).
use super::browser_utilities::{
    bounded_json, browser_credentials, browser_transport, locked_operation, same_origin, UtilityError,
};
use super::{music_state_routes as routes, *};
use serde_json::{json, Value};
use sqlx::postgres::PgRow;

const BODY_LIMIT: usize = 64 * 1024;
const OWN_LIMIT: i64 = 50;
const SHARED_SHOWN: i64 = 100;

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route("/api/themes", get(list).post(create))
        .route("/api/themes/{id}", axum::routing::put(update).delete(remove))
        .route("/api/admin/theme", axum::routing::put(set_server))
        .route("/api/themes/game", get(game))
        .route("/api/themes/game/phone", get(game_on_phone))
        .layer(middleware::from_fn(browser_transport))
        .route("/api/themes/server", get(server))
}

/// Enough to know it is a theme at all; what it says is up to the clients.
fn theme(body: &Value) -> Option<&Value> {
    let theme = body.get("theme")?;
    let name = theme.get("name")?.as_str()?.trim();
    let colors = theme.get("colors")?.as_object()?;
    let hex = |value: &Value| {
        value.as_str().is_some_and(|color| {
            color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    };
    (!name.is_empty() && name.chars().count() <= 40 && !colors.is_empty() && colors.len() <= 20 && colors.values().all(hex))
        .then_some(theme)
}

fn refused(failure: UtilityError) -> Response {
    let (status, message) = match failure {
        UtilityError::Unauthenticated => (StatusCode::UNAUTHORIZED, "Sign in again."),
        UtilityError::Forbidden => (StatusCode::FORBIDDEN, "Admin access required."),
        UtilityError::NotFound => (StatusCode::NOT_FOUND, "That theme is gone."),
        UtilityError::RateLimited => (StatusCode::CONFLICT, "You have 50 themes. Delete one to make room."),
        UtilityError::Storage => (StatusCode::SERVICE_UNAVAILABLE, "Themes are unavailable. Try again later."),
    };
    browser_auth::fail(status, message)
}

async fn signed_in(state: &State, headers: &HeaderMap, method: &Method) -> Result<PlaybackSession, Response> {
    let change = !matches!(*method, Method::GET | Method::HEAD);
    if !same_origin(state, headers, change) {
        return Err(browser_auth::fail(StatusCode::FORBIDDEN, "Same-origin requests only."));
    }
    browser_credentials(headers)?;
    browser_session(state, headers, "Sign in again.").await
}

async fn changed(state: &State, request: Request) -> Result<(PlaybackSession, Value), Response> {
    let session = signed_in(state, request.headers(), request.method()).await?;
    if !browser_auth::json_content_type(request.headers()) {
        return Err(browser_auth::fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Send JSON."));
    }
    let body = bounded_json(request, BODY_LIMIT, "That theme is too large.", "That isn’t a theme.").await?;
    Ok((session, body))
}

fn view(row: &PgRow) -> Result<Value, sqlx::Error> {
    Ok(json!({
        "id": row.try_get::<Uuid, _>("id")?,
        "theme": row.try_get::<Value, _>("data")?,
        "shared": row.try_get::<bool, _>("shared")?,
        "by": row.try_get::<Option<String>, _>("by")?,
    }))
}

async fn server_theme(db: &sqlx::PgPool) -> Result<Option<Value>, sqlx::Error> {
    sqlx::query_scalar("SELECT data FROM server_theme").fetch_optional(db).await
}

/// Also for people who haven't signed in: the sign-in page wears it too.
async fn server(AxumState(state): AxumState<State>) -> Response {
    match server_theme(&state.db).await {
        Ok(theme) => browser_auth::reply(StatusCode::OK, json!({"theme": theme})),
        Err(_) => refused(UtilityError::Storage),
    }
}

/// The pictures the launcher gathered for the Blocks theme (`game_textures`), for members only.
async fn game(AxumState(state): AxumState<State>, request: Request) -> Response {
    if let Err(response) = signed_in(&state, request.headers(), request.method()).await {
        return response;
    }
    let none = || browser_auth::fail(StatusCode::NOT_FOUND, "This Mint has no game textures.");
    let Some(path) = std::env::var_os("MINT_GAME_TEXTURES") else { return none() };
    let Ok(about) = tokio::fs::metadata(&path).await else { return none() };
    let made = about.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |at| at.as_secs());
    let tag = format!("\"{made:x}-{:x}\"", about.len());
    let mut response = if request.headers().get(header::IF_NONE_MATCH).is_some_and(|known| known.as_bytes() == tag.as_bytes()) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        match tokio::fs::read(&path).await {
            Ok(bytes) => ([(header::CONTENT_TYPE, "application/zip")], bytes).into_response(),
            Err(_) => return none(),
        }
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    if let Ok(tag) = HeaderValue::from_str(&tag) {
        headers.insert(header::ETAG, tag);
    }
    response
}

/// The same pictures ready to show on a phone, which can't put a block together itself.
async fn game_on_phone(AxumState(state): AxumState<State>, request: Request) -> Response {
    if let Err(response) = signed_in(&state, request.headers(), request.method()).await {
        return response;
    }
    let pack = match std::env::var_os("MINT_GAME_TEXTURES") {
        Some(path) => tokio::fs::read(path).await.ok(),
        None => None,
    };
    let made = match pack {
        Some(pack) => tokio::task::spawn_blocking(move || looks::phone(&pack)).await.ok().flatten(),
        None => None,
    };
    browser_auth::reply(StatusCode::OK, json!({"pictures": made}))
}

async fn list(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match signed_in(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let found = routes::checked(&state, &session, async {
        let rows = sqlx::query(
            "(SELECT t.id,t.data,t.shared,NULL::text AS by,t.updated_at FROM themes t WHERE t.owner_id=$1) UNION ALL \
             (SELECT t.id,t.data,t.shared,u.name AS by,t.updated_at FROM themes t JOIN users u ON u.id=t.owner_id \
              WHERE t.shared AND t.owner_id<>$1 AND u.status='active' ORDER BY t.updated_at DESC LIMIT $2) \
             ORDER BY updated_at DESC",
        )
        .bind(session.user_id)
        .bind(SHARED_SHOWN)
        .fetch_all(&state.db)
        .await
        .map_err(|_| refused(UtilityError::Storage))?;
        let themes: Result<Vec<_>, _> = rows.iter().map(view).collect();
        let themes = themes.map_err(|_| refused(UtilityError::Storage))?;
        let server = server_theme(&state.db).await.map_err(|_| refused(UtilityError::Storage))?;
        Ok(json!({"themes": themes, "server": server}))
    })
    .await;
    match found {
        Ok(value) => browser_auth::reply(StatusCode::OK, value),
        Err(response) => response,
    }
}

async fn create(AxumState(state): AxumState<State>, request: Request) -> Response {
    save(state, None, request).await
}

async fn update(AxumState(state): AxumState<State>, Path(id): Path<Uuid>, request: Request) -> Response {
    save(state, Some(id), request).await
}

async fn save(state: State, id: Option<Uuid>, request: Request) -> Response {
    let (session, body) = match changed(&state, request).await {
        Ok(ready) => ready,
        Err(response) => return response,
    };
    let Some(theme) = theme(&body).cloned() else {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "That isn’t a theme.");
    };
    let shared = body.get("shared").and_then(Value::as_bool).unwrap_or(false);
    let owner = session.user_id;
    let saved = locked_operation(&state, &session, false, move |tx| {
        Box::pin(async move {
            let Some(id) = id else {
                // One at a time per member, so the limit holds.
                sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('themes:'||$1::text,0))").bind(owner).execute(&mut **tx).await?;
                let count: i64 = sqlx::query_scalar("SELECT count(*) FROM themes WHERE owner_id=$1").bind(owner).fetch_one(&mut **tx).await?;
                if count >= OWN_LIMIT {
                    return Err(UtilityError::RateLimited);
                }
                return Ok(sqlx::query_scalar::<_, Uuid>("INSERT INTO themes(owner_id,data,shared) VALUES ($1,$2,$3) RETURNING id")
                    .bind(owner).bind(theme).bind(shared).fetch_one(&mut **tx).await?);
            };
            sqlx::query_scalar::<_, Uuid>("UPDATE themes SET data=$3,shared=$4,updated_at=now() WHERE id=$1 AND owner_id=$2 RETURNING id")
                .bind(id).bind(owner).bind(theme).bind(shared).fetch_optional(&mut **tx).await?.ok_or(UtilityError::NotFound)
        })
    })
    .await;
    match saved {
        Ok(saved) => browser_auth::reply(if id.is_some() { StatusCode::OK } else { StatusCode::CREATED }, json!({"id": saved})),
        Err(failure) => refused(failure),
    }
}

async fn remove(AxumState(state): AxumState<State>, Path(id): Path<Uuid>, request: Request) -> Response {
    let session = match signed_in(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let owner = session.user_id;
    let done = locked_operation(&state, &session, false, move |tx| {
        Box::pin(async move {
            let done = sqlx::query("DELETE FROM themes WHERE id=$1 AND owner_id=$2").bind(id).bind(owner).execute(&mut **tx).await?;
            if done.rows_affected() == 0 { Err(UtilityError::NotFound) } else { Ok(()) }
        })
    })
    .await;
    match done {
        Ok(()) => browser_auth::reply(StatusCode::OK, json!({"ok": true})),
        Err(failure) => refused(failure),
    }
}

/// `{"theme": null}` goes back to Mint's own look.
async fn set_server(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (session, body) = match changed(&state, request).await {
        Ok(ready) => ready,
        Err(response) => return response,
    };
    let given = theme(&body).cloned();
    if given.is_none() && body.get("theme") != Some(&Value::Null) {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "That isn’t a theme.");
    }
    let done = locked_operation(&state, &session, true, move |tx| {
        Box::pin(async move {
            match given {
                Some(theme) => sqlx::query("INSERT INTO server_theme(data) VALUES ($1) ON CONFLICT (only_one) DO UPDATE SET data=excluded.data,updated_at=now()")
                    .bind(theme).execute(&mut **tx).await?,
                None => sqlx::query("DELETE FROM server_theme").execute(&mut **tx).await?,
            };
            Ok(())
        })
    })
    .await;
    match done {
        Ok(()) => browser_auth::reply(StatusCode::OK, json!({"ok": true})),
        Err(failure) => refused(failure),
    }
}

#[cfg(test)]
#[path = "themes_tests.rs"]
pub(crate) mod tests;
