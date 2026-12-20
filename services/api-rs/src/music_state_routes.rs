//! Browser-cookie music-state HTTP handlers.
use super::{music_state, *};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::json;
use std::{future::Future, pin::Pin};

const BODY_LIMIT: usize = 200_000;
const QUERY_LIMIT: usize = 4096;

pub(super) fn private(mut response: Response) -> Response {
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

pub(super) fn map_error(e: music_state::MusicStateError) -> Response {
    match e {
        music_state::MusicStateError::Invalid(message) => error(StatusCode::BAD_REQUEST, message),
        music_state::MusicStateError::NotFound(message) => error(StatusCode::NOT_FOUND, message),
        music_state::MusicStateError::Unavailable => unavailable(),
    }
}

pub(super) async fn browser_authorize(
    state: &State,
    headers: &HeaderMap,
    method: &Method,
) -> Result<PlaybackSession, Response> {
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Browser credentials required.",
        ));
    }
    let mutation = !matches!(*method, Method::GET | Method::HEAD);
    if !browser_auth::origin_allowed(state, headers, mutation) {
        return Err(error(StatusCode::FORBIDDEN, "Request origin not allowed."));
    }
    if mutation {
        let mut sites = headers.get_all("sec-fetch-site").iter();
        if let Some(site) = sites.next() {
            if sites.next().is_some()
                || !site.to_str().ok().is_some_and(|site| {
                    site.eq_ignore_ascii_case("same-origin") || site.eq_ignore_ascii_case("none")
                })
            {
                return Err(error(StatusCode::FORBIDDEN, "Request origin not allowed."));
            }
        }
    }
    browser_session(state, headers, "Approved membership required.").await
}

async fn active(state: &State, session: &PlaybackSession) -> Result<(), Response> {
    let active = timeout(
        Duration::from_secs(2),
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=$1 AND s.user_id=$2 AND s.expires_at>now() AND u.status='active')")
            .bind(&session.hash).bind(session.user_id)
            .fetch_one(&state.db),
    ).await;
    match active {
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => Err(error(
            StatusCode::UNAUTHORIZED,
            "Approved membership required.",
        )),
        _ => Err(unavailable()),
    }
}

pub(super) async fn checked<T>(
    state: &State,
    session: &PlaybackSession,
    operation: impl Future<Output = Result<T, Response>>,
) -> Result<T, Response> {
    tokio::pin!(operation);
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.tick().await;
    loop {
        tokio::select! {
            result = &mut operation => {
                active(state, session).await?;
                return result;
            }
            _ = interval.tick() => active(state, session).await?,
        }
    }
}

async fn mutate<T: Send + 'static>(
    state: &State,
    session: &PlaybackSession,
    operation: impl for<'a> FnOnce(
            &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        ) -> Pin<Box<dyn Future<Output = music_state::Result<T>> + Send + 'a>>
        + Send
        + 'static,
) -> Result<T, Response> {
    guarded_playback_mutation(state, session, IO_TIMEOUT, Some("4s"), operation, map_error).await
}

pub(super) async fn body<T: DeserializeOwned>(
    state: &State,
    session: &PlaybackSession,
    request: Request,
) -> Result<T, Response> {
    let mut types = request.headers().get_all(header::CONTENT_TYPE).iter();
    let valid_type = types.next().and_then(|v| v.to_str().ok()).is_some_and(|v| {
        v.split(';')
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
    }) && types.next().is_none();
    if !valid_type {
        return Err(error(StatusCode::BAD_REQUEST, "Send a JSON request."));
    }
    let bytes = checked(state, session, async {
        match timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
            Ok(Ok(bytes)) => Ok(bytes),
            Ok(Err(_)) => Err(error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request body is too large.",
            )),
            Err(_) => Err(error(
                StatusCode::REQUEST_TIMEOUT,
                "Request body timed out.",
            )),
        }
    })
    .await?;
    serde_json::from_slice::<T>(&bytes).map_err(|_| invalid())
}

pub(super) async fn empty_body(
    state: &State,
    session: &PlaybackSession,
    request: Request,
) -> Result<(), Response> {
    checked(state, session, async {
        match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 0)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(_)) => Err(invalid()),
            Err(_) => Err(error(
                StatusCode::REQUEST_TIMEOUT,
                "Request body timed out.",
            )),
        }
    })
    .await
}

pub(super) fn uuid(input: &str) -> Option<Uuid> {
    let parsed = Uuid::parse_str(input).ok()?;
    if !parsed.hyphenated().to_string().eq_ignore_ascii_case(input) {
        return None;
    }
    let bytes = parsed.as_bytes();
    let valid = parsed.is_nil()
        || bytes.iter().all(|b| *b == 0xff)
        || ((1..=8).contains(&(bytes[6] >> 4)) && bytes[8] >> 6 == 2);
    valid.then_some(parsed)
}

fn iso_datetime(input: &str) -> Option<DateTime<Utc>> {
    let b = input.as_bytes();
    if b.len() < 20
        || b[19..].last() != Some(&b'Z')
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || ![0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .into_iter()
            .all(|i| b[i].is_ascii_digit())
        || b[17] > b'5'
    {
        return None;
    }
    let fraction = &b[19..b.len() - 1];
    if !fraction.is_empty()
        && (fraction[0] != b'.'
            || fraction.len() == 1
            || !fraction[1..].iter().all(u8::is_ascii_digit))
    {
        return None;
    }
    let date = chrono::NaiveDateTime::parse_from_str(&input[..19], "%Y-%m-%dT%H:%M:%S").ok()?;
    // JavaScript Date stores milliseconds; Zod accepts any fractional precision.
    let millis = if fraction.is_empty() {
        0
    } else {
        let digits = &fraction[1..];
        let mut ms = 0;
        for i in 0..3 {
            ms = ms * 10 + digits.get(i).map_or(0, |d| u32::from(*d - b'0'));
        }
        ms
    };
    Some(date.and_utc() + chrono::Duration::milliseconds(i64::from(millis)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreferencesBody {
    private_session: bool,
}

fn present_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HistoryBody {
    event_id: String,
    track_id: String,
    listened_ms: f64,
    #[serde(default)]
    completed: bool,
    #[serde(default, deserialize_with = "present_string")]
    started_at: Option<String>,
}

fn history_input(input: HistoryBody) -> Option<music_state::HistoryInput> {
    let event_id = uuid(&input.event_id)?;
    let track_id = uuid(&input.track_id)?;
    let listened = input.listened_ms;
    if !listened.is_finite() || !(0.0..=86_400_000.0).contains(&listened) || listened.fract() != 0.0
    {
        return None;
    }
    let started_at = match input.started_at {
        None => None,
        Some(value) => Some(iso_datetime(&value)?),
    };
    Some(music_state::HistoryInput {
        event_id,
        track_id,
        listened_ms: listened as i64,
        completed: input.completed,
        started_at,
    })
}

pub(super) fn page(query: Option<&str>) -> Option<i64> {
    let query = query.unwrap_or("");
    if query.len() > QUERY_LIMIT {
        return None;
    }
    let mut value = None;
    for (key, item) in url::form_urlencoded::parse(query.as_bytes()) {
        if key != "page" || value.is_some() {
            return None;
        }
        value = Some(item.into_owned());
    }
    page_value(value.as_deref().unwrap_or(""))
}

/// A page number plus an optional `sort`.
pub(super) fn sorted_page(
    query: Option<&str>,
) -> Option<(i64, Option<super::song_sort::SongSort>)> {
    let mut sort = None;
    let mut rest = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in url::form_urlencoded::parse(query.unwrap_or("").as_bytes()) {
        if key == "sort" {
            if sort.is_some() {
                return None;
            }
            sort = Some(super::song_sort::SongSort::parse(&value)?);
        } else {
            rest.append_pair(&key, &value);
        }
    }
    Some((page(Some(&rest.finish()))?, sort))
}

pub(super) fn page_value(value: &str) -> Option<i64> {
    let s = value.trim();
    let number = if s.is_empty() {
        0.0
    } else if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()? as f64
    } else if let Some(binary) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        u64::from_str_radix(binary, 2).ok()? as f64
    } else if let Some(octal) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        u64::from_str_radix(octal, 8).ok()? as f64
    } else {
        s.parse::<f64>().ok()?
    };
    (number.is_finite() && (0.0..=10_000.0).contains(&number) && number.fract() == 0.0)
        .then_some(number as i64)
}

fn cursor(query: Option<&str>) -> Option<Option<String>> {
    let query = query.unwrap_or("");
    if query.len() > QUERY_LIMIT {
        return None;
    }
    let mut value = None;
    for (key, item) in url::form_urlencoded::parse(query.as_bytes()) {
        if key != "cursor" || value.is_some() {
            return None;
        }
        value = Some(item.into_owned());
    }
    if value.as_ref().is_some_and(|s| s.len() > 256) {
        return None;
    }
    Some(value)
}

fn no_query(request: &Request) -> bool {
    request.uri().query().is_none_or(str::is_empty)
}

pub(super) async fn browser_preferences(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    private(preferences_inner(state, request).await)
}
async fn preferences_inner(state: State, request: Request) -> Response {
    let session = match browser_authorize(&state, request.headers(), request.method()).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !no_query(&request) {
        return invalid();
    }
    match *request.method() {
        Method::GET => {
            if let Err(r) = empty_body(&state, &session, request).await {
                return r;
            }
            match checked(&state, &session, async {
                music_state::music_profile(&state.db, session.user_id)
                    .await
                    .map_err(map_error)
            })
            .await
            {
                Ok(profile) => Json(profile).into_response(),
                Err(r) => r,
            }
        }
        Method::PATCH => {
            let value: PreferencesBody = match body(&state, &session, request).await {
                Ok(v) => v,
                Err(r) => return r,
            };
            let private_session = value.private_session;
            let user_id = session.user_id;
            if let Err(r) = mutate(&state, &session, move |tx| {
                Box::pin(music_state::set_private_session_in_tx(
                    tx,
                    user_id,
                    private_session,
                ))
            })
            .await
            {
                return r;
            }
            match checked(&state, &session, async {
                music_state::music_profile(&state.db, session.user_id)
                    .await
                    .map_err(map_error)
            })
            .await
            {
                Ok(profile) => Json(profile).into_response(),
                Err(r) => r,
            }
        }
        _ => error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed."),
    }
}

pub(super) async fn browser_likes(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    private(likes_inner(state, request).await)
}
async fn likes_inner(state: State, request: Request) -> Response {
    let session = match browser_authorize(&state, request.headers(), request.method()).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let paged = if no_query(&request) {
        None
    } else {
        match sorted_page(request.uri().query()) {
            Some(p) => Some(p),
            None => return invalid(),
        }
    };
    if request.method() != Method::GET {
        return error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed.");
    }
    if let Err(r) = empty_body(&state, &session, request).await {
        return r;
    }
    if let Some((p, sort)) = paged {
        let sort = sort.unwrap_or(super::song_sort::SongSort::Recent);
        return match checked(&state, &session, async {
            music_state::list_likes_page(&state.db, session.user_id, p, sort)
                .await
                .map_err(map_error)
        })
        .await
        {
            Ok(page) => Json(page).into_response(),
            Err(r) => r,
        };
    }
    match checked(&state, &session, async {
        music_state::list_likes(&state.db, session.user_id).await.map_err(map_error)
    }).await {
        Ok(tracks) => Json(json!({"tracks": tracks.into_iter().map(|track| json!({"track": track})).collect::<Vec<_>>()})).into_response(),
        Err(r) => r,
    }
}

pub(super) async fn browser_imported_likes(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    private(imported_likes_inner(state, request).await)
}
async fn imported_likes_inner(state: State, request: Request) -> Response {
    let session = match browser_authorize(&state, request.headers(), request.method()).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if request.method() != Method::GET {
        return error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed.");
    }
    let Some(cursor) = cursor(request.uri().query()) else {
        return invalid();
    };
    if let Err(r) = empty_body(&state, &session, request).await {
        return r;
    }
    match checked(&state, &session, async {
        music_state::imported_like_candidates(&state.db, session.user_id, cursor.as_deref())
            .await
            .map_err(map_error)
    })
    .await
    {
        Ok(page) => Json(page).into_response(),
        Err(r) => r,
    }
}

pub(super) async fn browser_like(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    private(track_mutation(state, id, request, Choice::Like).await)
}
pub(super) async fn browser_exclusion(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    private(track_mutation(state, id, request, Choice::ExcludeSong).await)
}
pub(super) async fn browser_artist_exclusion(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    private(track_mutation(state, id, request, Choice::ExcludeArtist).await)
}
pub(super) async fn browser_playlist_exclusion(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    private(track_mutation(state, id, request, Choice::ExcludePlaylist).await)
}
enum Choice {
    Like,
    ExcludeSong,
    ExcludeArtist,
    ExcludePlaylist,
}
async fn track_mutation(state: State, id: String, request: Request, choice: Choice) -> Response {
    let session = match browser_authorize(&state, request.headers(), request.method()).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !no_query(&request) {
        return invalid();
    }
    let Some(id) = uuid(&id) else {
        return invalid();
    };
    let enabled = match *request.method() {
        Method::PUT => true,
        Method::DELETE => false,
        _ => return error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed."),
    };
    if let Err(r) = empty_body(&state, &session, request).await {
        return r;
    }
    let user_id = session.user_id;
    match mutate(&state, &session, move |tx| {
        Box::pin(async move {
            match choice {
                Choice::Like => music_state::set_like_in_tx(tx, user_id, id, enabled).await,
                Choice::ExcludeSong => music_state::set_exclusion_in_tx(tx, user_id, id, enabled).await,
                Choice::ExcludePlaylist => music_state::set_playlist_exclusion_in_tx(tx, user_id, id, enabled).await,
                Choice::ExcludeArtist => music_state::set_artist_exclusion_in_tx(tx, user_id, id, enabled).await,
            }
        })
    })
    .await
    {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(r) => r,
    }
}

pub(super) async fn browser_taste(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    private(taste_inner(state, request).await)
}
async fn taste_inner(state: State, request: Request) -> Response {
    let session = match browser_authorize(&state, request.headers(), request.method()).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !no_query(&request) {
        return invalid();
    }
    if let Err(r) = empty_body(&state, &session, request).await {
        return r;
    }
    match checked(&state, &session, async {
        tokio::try_join!(
            taste::songs(&state.db, session.user_id),
            starters::picked(&state.db, session.user_id)
        )
        .map_err(|error| map_error(error.into()))
    })
    .await
    {
        Ok((songs, picks)) => {
            let picks: Vec<_> = picks.into_iter().map(|pick| pick.name).collect();
            Json(json!({"tracks": songs, "picks": picks})).into_response()
        }
        Err(r) => r,
    }
}
pub(super) async fn browser_history(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    private(history_inner(state, request).await)
}
async fn history_inner(state: State, request: Request) -> Response {
    let session = match browser_authorize(&state, request.headers(), request.method()).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    match *request.method() {
        Method::GET => {
            let Some(page) = page(request.uri().query()) else {
                return invalid();
            };
            if let Err(r) = empty_body(&state, &session, request).await {
                return r;
            }
            match checked(&state, &session, async {
                music_state::list_history(&state.db, session.user_id, page)
                    .await
                    .map_err(map_error)
            })
            .await
            {
                Ok(entries) => Json(json!({"entries": entries})).into_response(),
                Err(r) => r,
            }
        }
        Method::POST => {
            if !no_query(&request) {
                return invalid();
            }
            let value: HistoryBody = match body(&state, &session, request).await {
                Ok(v) => v,
                Err(r) => return r,
            };
            let Some(input) = history_input(value) else {
                return invalid();
            };
            let user_id = session.user_id;
            match mutate(&state, &session, move |tx| {
                Box::pin(music_state::record_history_in_tx(tx, user_id, input))
            })
            .await
            {
                Ok(recorded) => Json(json!({"recorded": recorded})).into_response(),
                Err(r) => r,
            }
        }
        Method::DELETE if !no_query(&request) => invalid(),
        Method::DELETE => {
            if let Err(r) = empty_body(&state, &session, request).await {
                return r;
            }
            let user_id = session.user_id;
            match mutate(&state, &session, move |tx| {
                Box::pin(music_state::delete_history_in_tx(tx, user_id, None))
            })
            .await
            {
                Ok(()) => Json(json!({"ok":true})).into_response(),
                Err(r) => r,
            }
        }
        _ => error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed."),
    }
}

pub(super) async fn browser_history_item(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    private(history_item_inner(state, id, request).await)
}
async fn history_item_inner(state: State, id: String, request: Request) -> Response {
    let session = match browser_authorize(&state, request.headers(), request.method()).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !no_query(&request) {
        return invalid();
    }
    if request.method() != Method::DELETE {
        return error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed.");
    }
    let Some(id) = uuid(&id) else {
        return invalid();
    };
    if let Err(r) = empty_body(&state, &session, request).await {
        return r;
    }
    let user_id = session.user_id;
    match mutate(&state, &session, move |tx| {
        Box::pin(music_state::delete_history_in_tx(tx, user_id, Some(id)))
    })
    .await
    {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(r) => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_match_zod_uuid_not_merely_uuid_parser() {
        for valid in [
            "00000000-0000-0000-0000-000000000000",
            "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF",
            "3d6c6d55-95ef-4ef8-b48f-854b61456bd1",
        ] {
            assert!(uuid(valid).is_some());
        }
        for invalid in [
            "3d6c6d5595ef4ef8b48f854b61456bd1",
            "3d6c6d55-95ef-0ef8-b48f-854b61456bd1",
            "3d6c6d55-95ef-4ef8-748f-854b61456bd1",
        ] {
            assert!(uuid(invalid).is_none());
        }
    }

    #[test]
    fn dates_are_strict_utc_and_truncate_like_js_date() {
        assert_eq!(
            iso_datetime("2024-02-29T23:59:59.123456789012Z")
                .unwrap()
                .timestamp_subsec_millis(),
            123
        );
        for bad in [
            "2023-02-29T12:00:00Z",
            "2024-01-01T00:00:60Z",
            "2024-01-01T00:00:00+00:00",
            "2024-01-01T00:00Z",
            "2024-01-01T00:00:00.Z",
        ] {
            assert!(iso_datetime(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn history_validation_and_page_coercion() {
        let valid = json!({"eventId":"3d6c6d55-95ef-4ef8-b48f-854b61456bd1","trackId":"3d6c6d55-95ef-4ef8-b48f-854b61456bd1","listenedMs":1000.0});
        let parse = |v| {
            serde_json::from_value::<HistoryBody>(v)
                .ok()
                .and_then(history_input)
        };
        assert!(!parse(valid.clone()).unwrap().completed);
        for (key, value) in [
            ("completed", json!(null)),
            ("startedAt", json!(null)),
            ("listenedMs", json!(1.5)),
            ("listenedMs", json!(86_400_001)),
            ("unsupported", json!(true)),
        ] {
            let mut input = valid.clone();
            input[key] = value;
            assert!(parse(input).is_none());
        }
        assert!(
            serde_json::from_str::<PreferencesBody>(r#"{"privateSession":true,"other":true}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<PreferencesBody>(
            r#"{"privateSession":true,"privateSession":false}"#
        )
        .is_err());
        for (query, expected) in [
            (None, Some(0)),
            (Some("page="), Some(0)),
            (Some("page=1e2"), Some(100)),
            (Some("page=0x10"), Some(16)),
            (Some("page=1&page=2"), None),
            (Some("page=1&unknown=2"), None),
            (Some("page=1.5"), None),
            (Some("page=10001"), None),
        ] {
            assert_eq!(page(query), expected);
        }
        assert!(cursor(Some(&format!("cursor={}", "a".repeat(257)))).is_none());
    }

    #[tokio::test]
    async fn a_playlist_is_kept_out_by_its_members_alone() -> anyhow::Result<()> {
        use crate::analysis_read::tests::{isolated_database, uuid};
        use anyhow::ensure;
        use tower::ServiceExt;
        let (scratch, _postgres, pool) = isolated_database().await?;
        for id in 1..=2 {
            sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,$2,'Fixture','unused','active')")
                .bind(uuid(id)).bind(format!("member-{id}@example.test")).execute(&pool).await?;
            sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser')")
                .bind(hex::encode(Sha256::digest(format!("member-{id}")))).bind(uuid(id)).execute(&pool).await?;
        }
        let playlist: Uuid = sqlx::query_scalar("INSERT INTO music_collections(owner_id,title,on_profile) VALUES($1,'Lullabies',false) RETURNING id")
            .bind(uuid(1)).fetch_one(&pool).await?;
        sqlx::query("WITH t AS (INSERT INTO tracks(title,artist,stage) SELECT 'Song '||n,'Artist','ready' FROM generate_series(1,3) n RETURNING id) \
            INSERT INTO music_entries(collection_id,track_id,position) SELECT $1,id,row_number() OVER () FROM t")
            .bind(playlist).execute(&pool).await?;
        let mut state = crate::analysis_read::tests::state(pool.clone(), &scratch.0);
        state.browser_origins = std::sync::Arc::new(vec!["https://mint.example".into()]);
        let app = router(state);
        let send = async |member: i32, method: &str| -> anyhow::Result<(StatusCode, i64)> {
            let request = Request::builder().method(method).uri(format!("/api/music/collections/{playlist}/exclusions"))
                .header(header::COOKIE, format!("mint_session=member-{member}"))
                .header(header::ORIGIN, "https://mint.example").body(Body::empty())?;
            let status = app.clone().oneshot(request).await?.status();
            Ok((status, sqlx::query_scalar("SELECT count(*) FROM music_exclusions WHERE user_id=$1").bind(uuid(member as _)).fetch_one(&pool).await?))
        };
        ensure!(send(2, "PUT").await? == (StatusCode::NOT_FOUND, 0));
        sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) VALUES($1,$2,false)").bind(playlist).bind(uuid(2)).execute(&pool).await?;
        ensure!(send(2, "PUT").await? == (StatusCode::NOT_FOUND, 0), "an invitation isn't enough");
        sqlx::query("UPDATE music_members SET accepted=true").execute(&pool).await?;
        ensure!(send(2, "PUT").await? == (StatusCode::OK, 3));
        ensure!(send(1, "DELETE").await? == (StatusCode::OK, 0));
        ensure!(send(2, "PUT").await? == (StatusCode::OK, 3), "asking twice changes nothing");
        ensure!(send(2, "DELETE").await? == (StatusCode::OK, 0));
        // Past the limit nothing is added, so preferences stay readable.
        sqlx::query("WITH t AS (INSERT INTO tracks(title,artist,stage) SELECT 'Old '||n,'Artist','ready' FROM generate_series(1,9998) n RETURNING id) \
            INSERT INTO music_exclusions(user_id,track_id) SELECT $1,id FROM t")
            .bind(uuid(1)).execute(&pool).await?;
        let (status, total) = send(1, "PUT").await?;
        ensure!(status.is_client_error() && total == 9998, "{status} {total}");
        pool.close().await;
        Ok(())
    }
}
