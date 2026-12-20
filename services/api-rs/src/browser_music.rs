//! Browser-cookie adapters for collections and account-owned music state.
use super::*;
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};

#[cfg(test)]
#[path = "browser_music_tests.rs"]
mod tests;

const QUERY_LIMIT: usize = 4096;
const COLLECTION_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route("/api/music/collections", get(collections).post(create))
        .route("/api/music/collections/{id}", get(detail).patch(mutate))
        .route(
            "/api/music/collections/{id}/invitation",
            axum::routing::post(invitation),
        )
        .route(
            "/api/music/collections/{id}/exclusions",
            axum::routing::put(music_state_routes::browser_playlist_exclusion)
                .delete(music_state_routes::browser_playlist_exclusion),
        )
        .route(
            "/api/music/collections/{id}/organization",
            axum::routing::patch(organization),
        )
        .route(
            "/api/music/shared-playlists/{code}",
            get(shared_playlist).post(shared_playlist),
        )
        .route("/api/music/folders", axum::routing::post(create_folder))
        .route(
            "/api/music/folders/{id}",
            axum::routing::patch(rename_folder).delete(delete_folder),
        )
        .route(
            "/api/music/preferences",
            get(music_state_routes::browser_preferences)
                .patch(music_state_routes::browser_preferences),
        )
        .route("/api/music/likes", get(music_state_routes::browser_likes))
        .route(
            "/api/music/likes/imported",
            get(music_state_routes::browser_imported_likes),
        )
        .route(
            "/api/music/likes/{id}",
            axum::routing::put(music_state_routes::browser_like)
                .delete(music_state_routes::browser_like),
        )
        .route(
            "/api/music/exclusions/{id}",
            axum::routing::put(music_state_routes::browser_exclusion)
                .delete(music_state_routes::browser_exclusion),
        )
        .route(
            "/api/music/exclusions/{id}/artist",
            axum::routing::put(music_state_routes::browser_artist_exclusion)
                .delete(music_state_routes::browser_artist_exclusion),
        )
        .route(
            "/api/music/history",
            get(music_state_routes::browser_history)
                .post(music_state_routes::browser_history)
                .delete(music_state_routes::browser_history),
        )
        .route(
            "/api/music/history/{id}",
            axum::routing::delete(music_state_routes::browser_history_item),
        )
        .route("/api/music/export", get(music_export::export))
        .route("/api/music/taste", get(music_state_routes::browser_taste))
        .route(
            "/api/music/listenbrainz",
            get(listenbrainz::member).put(listenbrainz::member).delete(listenbrainz::member),
        )
        .route("/api/music/artist-follows", get(artist_follows::list))
        .route(
            "/api/music/artist-follows/{id}",
            axum::routing::put(artist_follows::follow).delete(artist_follows::follow),
        )
        .route("/api/music/albums", get(saved_albums::list))
        .route(
            "/api/music/albums/{id}",
            axum::routing::put(saved_albums::save).delete(saved_albums::save),
        )
        .route(
            "/api/music/pins/{kind}/{id}",
            axum::routing::put(library_pins::pin).delete(library_pins::pin),
        )
        .route("/api/music/users/search", get(search_users))
        .route("/api/music/library", get(library))
        .route("/api/music/home", get(browser_home::home))
        .route("/api/music/starters", get(starters::starters).put(starters::starters))
        .layer(middleware::from_fn(private_transport))
}

async fn private_transport(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response.headers_mut().insert(
        header::VARY,
        HeaderValue::from_static("Cookie, Authorization, Origin"),
    );
    response
}

fn invalid() -> Response {
    error(StatusCode::BAD_REQUEST, "Invalid music request.")
}

async fn authorize(
    state: &State,
    headers: &HeaderMap,
    method: &Method,
    query: Option<&str>,
) -> Result<PlaybackSession, Response> {
    let session = music_state_routes::browser_authorize(state, headers, method).await?;
    if query.is_some_and(|query| query.len() > QUERY_LIMIT) {
        return Err(invalid());
    }
    Ok(session)
}

async fn collections(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    if let Err(response) = music_state_routes::empty_body(&state, &session, request).await {
        return response;
    }
    match music_state_routes::checked(&state, &session, async {
        collections::list(&state, session.user_id)
            .await
            .map_err(|_| unavailable())
    })
    .await
    {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

pub(super) fn like_pattern(value: &str) -> String {
    value
        .chars()
        .flat_map(|c| match c {
            '%' | '_' | '\\' => vec!['\\', c],
            _ => vec![c],
        })
        .collect()
}

/// Finds other active members by display name (or exact email) so playlist owners can add people.
/// Only ids and display names are returned; emails are never listed.
async fn search_users(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let pairs: Vec<(String, String)> =
        url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
            .into_owned()
            .collect();
    let query = match pairs.as_slice() {
        [(key, value)] if key == "q" => value.trim().to_owned(),
        _ => return invalid(),
    };
    let length = query.chars().count();
    if !(2..=100).contains(&length) || query.chars().any(char::is_control) {
        return invalid();
    }
    if let Err(response) = music_state_routes::empty_body(&state, &session, request).await {
        return response;
    }
    match limit(&state, &format!("user-search:{}", session.user_id), 60, 60).await {
        Ok(true) => {}
        Ok(false) => {
            let mut response = error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many searches. Wait a minute and try again.",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
            return response;
        }
        Err(()) => return unavailable(),
    }
    let pattern = like_pattern(&query);
    let user = session.user_id;
    match music_state_routes::checked(&state, &session, async {
        let rows = timeout(
            IO_TIMEOUT,
            sqlx::query(
                "SELECT id,name FROM users \
                 WHERE status='active' AND id<>$1 AND octet_length(name)<=400 \
                   AND (name ILIKE '%' || $2 || '%' ESCAPE '\\' OR lower(email)=lower($3)) \
                 ORDER BY (name ILIKE $2 || '%' ESCAPE '\\') DESC,lower(name),id LIMIT 10",
            )
            .bind(user)
            .bind(&pattern)
            .bind(&query)
            .fetch_all(&state.db),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
        let people: Vec<Value> = rows
            .iter()
            .map(|row| json!({"id":row.get::<Uuid,_>("id"),"name":row.get::<String,_>("name")}))
            .collect();
        Ok(json!({ "users": people }))
    })
    .await
    {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

async fn create(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let input: Value = match music_state_routes::body(&state, &session, request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let user = session.user_id;
    match guarded_playback_mutation(
        &state,
        &session,
        COLLECTION_TIMEOUT,
        None,
        move |tx| {
            Box::pin(collection_store::create_browser_collection_in(
                tx, user, input,
            ))
        },
        |error| operation_error(error.status, error.message),
    )
    .await
    {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(response) => response,
    }
}

async fn detail(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid();
    };
    let paged = match request.uri().query() {
        None => None,
        Some(query) => match music_state_routes::sorted_page(Some(query)) {
            Some(page) => Some(page),
            None => return invalid(),
        },
    };
    if let Err(response) = music_state_routes::empty_body(&state, &session, request).await {
        return response;
    }
    let (paged, sort) = paged.map_or((None, None), |(page, sort)| (Some(page), sort));
    match music_state_routes::checked(&state, &session, async {
        let mut detail =
            collection_store::collection_detail_page(&state.db, session.user_id, id, paged, sort)
                .await
                .map_err(|error| operation_error(error.status, error.message))?;
        collections::add_covers(&state, session.user_id, std::slice::from_mut(&mut detail)).await;
        Ok(detail)
    })
    .await
    {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

async fn mutate(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid();
    };
    let input: Value = match music_state_routes::body(&state, &session, request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let user = session.user_id;
    match guarded_playback_mutation(
        &state,
        &session,
        COLLECTION_TIMEOUT,
        None,
        move |tx| {
            Box::pin(collection_store::mutate_browser_collection_in(
                tx, user, id, input,
            ))
        },
        |error| operation_error(error.status, error.message),
    )
    .await
    {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

/// GET shows what a share link opens; POST puts the member on that playlist.
async fn shared_playlist(
    AxumState(state): AxumState<State>,
    Path(code): Path<String>,
    request: Request,
) -> Response {
    let join = request.method() == Method::POST;
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    if let Err(response) = music_state_routes::empty_body(&state, &session, request).await {
        return response;
    }
    let user = session.user_id;
    match limit(&state, &format!("playlist-link:{user}"), 60, 60).await {
        Ok(true) => {}
        Ok(false) => {
            return error(StatusCode::TOO_MANY_REQUESTS, "Too many tries. Wait a minute and try again.")
        }
        Err(()) => return unavailable(),
    }
    let result = if join {
        guarded_playback_mutation(
            &state,
            &session,
            IO_TIMEOUT,
            Some("4s"),
            move |tx| Box::pin(async move { collection_store::join_shared_in(tx, user, &code).await }),
            |error| operation_error(error.status, error.message),
        )
        .await
    } else {
        music_state_routes::checked(&state, &session, async {
            let mut shared = timeout(IO_TIMEOUT, collection_store::shared_collection(&state.db, user, &code))
                .await
                .map_err(|_| unavailable())?
                .map_err(|error| operation_error(error.status, error.message))?;
            collections::add_covers(&state, user, std::slice::from_mut(&mut shared)).await;
            Ok(shared)
        })
        .await
    };
    match result {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
    accept: bool,
}

async fn invitation(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid();
    };
    let input: Invitation = match music_state_routes::body(&state, &session, request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let user = session.user_id;
    match guarded_playback_mutation(
        &state,
        &session,
        IO_TIMEOUT,
        Some("4s"),
        move |tx| {
            Box::pin(collection_actions::respond_invitation(
                tx,
                user,
                id,
                input.accept,
            ))
        },
        |error| operation_error(error.status, error.message),
    )
    .await
    {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Organization {
    pinned: bool,
    folder_id: Value,
}

async fn organization(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid();
    };
    let input: Organization = match music_state_routes::body(&state, &session, request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let folder = match input.folder_id {
        Value::Null => None,
        Value::String(value) => match music_state_routes::uuid(&value) {
            Some(id) => Some(id),
            None => return invalid(),
        },
        _ => return invalid(),
    };
    let user = session.user_id;
    match guarded_playback_mutation(
        &state,
        &session,
        IO_TIMEOUT,
        Some("4s"),
        move |tx| {
            Box::pin(collection_actions::organize_collection(
                tx,
                user,
                id,
                input.pinned,
                folder,
            ))
        },
        |error| operation_error(error.status, error.message),
    )
    .await
    {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FolderInput {
    title: String,
}

impl FolderInput {
    fn title(self) -> Result<String, Response> {
        let value = self
            .title
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if value.is_empty() || value.contains('\0') || value.encode_utf16().count() > 100 {
            return Err(invalid());
        }
        Ok(value.to_owned())
    }
}

#[derive(Debug)]
enum FolderError {
    NotFound,
    Storage,
}

impl From<sqlx::Error> for FolderError {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

fn folder_error(error: FolderError) -> Response {
    match error {
        FolderError::NotFound => super::error(StatusCode::NOT_FOUND, "Folder not found."),
        FolderError::Storage => unavailable(),
    }
}

async fn write_folder(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Option<Uuid>,
    title: String,
) -> Result<Value, FolderError> {
    let row = if let Some(id) = id {
        sqlx::query("UPDATE music_folders SET title=$3 WHERE id=$1 AND user_id=$2 RETURNING id,user_id,title")
            .bind(id).bind(user).bind(title).fetch_optional(&mut **tx).await?
            .ok_or(FolderError::NotFound)?
    } else {
        sqlx::query(
            "INSERT INTO music_folders(user_id,title) VALUES($1,$2) RETURNING id,user_id,title",
        )
        .bind(user)
        .bind(title)
        .fetch_one(&mut **tx)
        .await?
    };
    Ok(
        json!({"id":row.try_get::<Uuid,_>("id")?, "userId":row.try_get::<Uuid,_>("user_id")?,
        "title":row.try_get::<String,_>("title")?}),
    )
}

async fn folder_write(state: State, id: Option<String>, request: Request) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let id = match id {
        Some(id) => match music_state_routes::uuid(&id) {
            Some(id) => Some(id),
            None => return invalid(),
        },
        None => None,
    };
    let input: FolderInput = match music_state_routes::body(&state, &session, request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let title = match input.title() {
        Ok(title) => title,
        Err(response) => return response,
    };
    let user = session.user_id;
    match guarded_playback_mutation(
        &state,
        &session,
        IO_TIMEOUT,
        Some("4s"),
        move |tx| Box::pin(write_folder(tx, user, id, title)),
        folder_error,
    )
    .await
    {
        Ok(body) if id.is_none() => (StatusCode::CREATED, Json(body)).into_response(),
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

async fn create_folder(AxumState(state): AxumState<State>, request: Request) -> Response {
    folder_write(state, None, request).await
}

async fn rename_folder(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    folder_write(state, Some(id), request).await
}

async fn delete_folder(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return invalid();
    };
    if let Err(response) = music_state_routes::empty_body(&state, &session, request).await {
        return response;
    }
    let user = session.user_id;
    match guarded_playback_mutation(
        &state,
        &session,
        IO_TIMEOUT,
        Some("4s"),
        move |tx| {
            Box::pin(async move {
                sqlx::query("DELETE FROM music_folders WHERE id=$1 AND user_id=$2")
                    .bind(id)
                    .bind(user)
                    .execute(&mut **tx)
                    .await
                    .map(|_| ())
            })
        },
        |_| unavailable(),
    )
    .await
    {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(response) => response,
    }
}

async fn library(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match authorize(
        &state,
        request.headers(),
        request.method(),
        request.uri().query(),
    )
    .await
    {
        Ok(session) => session,
        Err(response) => return response,
    };
    let mut query = None;
    let mut page = None;
    for (key, value) in url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
    {
        match key.as_ref() {
            "q" if query.is_none() => query = Some(value.into_owned()),
            "page" if page.is_none() => page = Some(value.into_owned()),
            _ => {}
        }
    }
    let query = query.unwrap_or_default();
    let Some(page) = music_state_routes::page_value(page.as_deref().unwrap_or("")) else {
        return invalid();
    };
    if let Err(response) = music_state_routes::empty_body(&state, &session, request).await {
        return response;
    }
    match music_state_routes::checked(&state, &session, async {
        music_state::playlist_library_search(&state.db, session.user_id, &query, page)
            .await
            .map_err(music_state_routes::map_error)
    })
    .await
    {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}
