//! Private metadata for indexed local originals. Lyrics prefer a member's stored correction,
//! then the configured provider chain (see `lyrics_provider`).
use super::*;
use serde_json::{json, Value};

const LYRICS_UNAVAILABLE: &str =
    "Lyrics lookup and match search are unavailable; no lyrics provider is configured.";
const MAX_LYRICS_BYTES: i32 = 1_048_576;
const MAX_METADATA_BYTES: i32 = 262_144;
const MAX_CORRECTION_BYTES: usize = 4096;
const MAX_MATCH_QUERY_BYTES: usize = 4096;

fn track_id(value: &str, strict: bool) -> Option<Uuid> {
    let id = Uuid::parse_str(value).ok()?;
    if !id.hyphenated().to_string().eq_ignore_ascii_case(value) {
        return None;
    }
    let bytes = id.as_bytes();
    if strict
        && !id.is_nil()
        && !bytes.iter().all(|b| *b == 0xff)
        && (!(1..=8).contains(&(bytes[6] >> 4)) || bytes[8] >> 6 != 2)
    {
        return None;
    }
    Some(id)
}

fn has_lyrics(lyrics: &Option<Value>) -> bool {
    lyrics.as_ref().is_some_and(|value| match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    })
}

/// A stored correction wins; otherwise the provider outcome, when the chain is enabled.
fn lyrics_payload(
    lyrics: Option<Value>,
    offset: i32,
    admin: bool,
    outcome: Option<&lyrics_provider::ChainOutcome>,
) -> Value {
    match outcome {
        Some(outcome) if !has_lyrics(&lyrics) => {
            lyrics_provider::outcome_payload(outcome, offset, admin)
        }
        _ => stored_lyrics(lyrics, offset, admin),
    }
}

fn stored_lyrics(lyrics: Option<Value>, offset: i32, admin: bool) -> Value {
    if has_lyrics(&lyrics) {
        json!({"lyrics": lyrics, "offsetMs": offset, "corrected": true, "admin": admin})
    } else {
        json!({"lyrics": null, "alternatives": [], "warnings": [LYRICS_UNAVAILABLE],
            "offsetMs": offset, "admin": admin})
    }
}

const AUTH_MESSAGE: &str = "Approved membership required";

async fn checked<T, E>(
    state: &State,
    session: &PlaybackSession,
    operation: impl Future<Output = Result<T, E>>,
    map_error: impl FnOnce(E) -> Response,
) -> Result<T, Response> {
    checked_playback_operation(state, session, operation, map_error, AUTH_MESSAGE).await
}

fn playable_row(state: &State, row: &sqlx::postgres::PgRow) -> bool {
    row_media_source(state, row)
        .ok()
        .is_some_and(|(_, id)| media_type(&id).is_some())
}

const TRACK_PREDICATE: &str = "t.stage IN ('ready','analyzing') AND $1::text IS NOT NULL";

fn lookup_error() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Lyrics are unavailable right now. Check your connection and try again.",
    )
}

fn matches_unavailable() -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, LYRICS_UNAVAILABLE)
}

fn correction_error() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Lyrics could not be saved. Check the connection and retry.",
    )
}

fn private(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

fn browser_origin_allowed(state: &State, headers: &HeaderMap) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next() else {
        return false;
    };
    origins.next().is_none()
        && origin.to_str().ok().is_some_and(|origin| {
            state
                .browser_origins
                .iter()
                .any(|allowed| allowed == origin)
        })
}

fn match_query_valid(query: Option<&str>) -> bool {
    fn whitespace(c: char) -> bool {
        matches!(
            c,
            '\u{0009}'..='\u{000d}'
                | '\u{0020}'
                | '\u{00a0}'
                | '\u{1680}'
                | '\u{2000}'..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
        )
    }

    let Some(query) = query.filter(|query| query.len() <= MAX_MATCH_QUERY_BYTES) else {
        return false;
    };
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == "q")
        .is_some_and(|(_, value)| {
            (2..=150).contains(&value.trim_matches(whitespace).encode_utf16().count())
        })
}

struct Correction {
    lyrics_id: bool,
    offset_ms: i32,
    reset: bool,
}

fn correction_input(value: &Value) -> Option<Correction> {
    let input = value.as_object()?;
    let integer = |value: &Value, min: f64, max: f64| {
        value
            .as_f64()
            .filter(|number| number.is_finite() && number.fract() == 0.0)
            .filter(|number| (min..=max).contains(number))
    };
    let lyrics_id = match input.get("lyricsId") {
        Some(value) => {
            integer(value, 1.0, 9_007_199_254_740_991.0)?;
            true
        }
        None => false,
    };
    let offset_ms = match input.get("offsetMs") {
        Some(value) => integer(value, -30_000.0, 30_000.0)? as i32,
        None => 0,
    };
    let reset = match input.get("reset") {
        Some(value) => value.as_bool()?,
        None => false,
    };
    Some(Correction {
        lyrics_id,
        offset_ms,
        reset,
    })
}

fn track_access_sql(lock: bool) -> String {
    format!(
        "SELECT {} FROM tracks t WHERE t.id=$2 AND ({}) AND ({}){}",
        TRACK_MEDIA_FIELDS,
        TRACK_PREDICATE,
        local_track::upload_access("$3"),
        if lock { " FOR SHARE OF t" } else { "" },
    )
}

fn music_root(state: &State) -> String {
    state
        .music_dir
        .to_string_lossy()
        .trim_end_matches('/')
        .to_owned()
}

async fn match_track_access(
    state: &State,
    session: &PlaybackSession,
    id: Uuid,
) -> Result<(), Response> {
    let sql = track_access_sql(false);
    let row = checked(
        state,
        session,
        async {
            timeout(
                IO_TIMEOUT,
                sqlx::query(&sql)
                    .bind(music_root(state))
                    .bind(id)
                    .bind(session.user_id)
                    .fetch_optional(&state.db),
            )
            .await
            .map_err(|_| ())?
            .map_err(|_| ())
        },
        |_| unavailable(),
    )
    .await?;
    match row {
        Some(row) if playable_row(state, &row) => Ok(()),
        _ => Err(error(StatusCode::NOT_FOUND, "Track unavailable")),
    }
}

enum CorrectionFailure {
    TrackUnavailable,
    SessionExpired,
    Storage,
}

fn map_correction_failure(failure: CorrectionFailure) -> Response {
    match failure {
        CorrectionFailure::TrackUnavailable => error(StatusCode::NOT_FOUND, "Track unavailable"),
        CorrectionFailure::SessionExpired => error(StatusCode::UNAUTHORIZED, AUTH_MESSAGE),
        CorrectionFailure::Storage => correction_error(),
    }
}

async fn save_correction(
    state: &State,
    session: &PlaybackSession,
    id: Uuid,
    input: Correction,
) -> Result<(), Response> {
    let playback = session;
    let session_hash = playback.hash.clone();
    let user_id = playback.user_id;
    let state_for_check = state.clone();
    let sql = track_access_sql(true);
    let root = music_root(state);
    let result = guarded_playback_mutation(
        state,
        playback,
        IO_TIMEOUT,
        Some("4s"),
        move |tx| {
            Box::pin(async move {
                let row = sqlx::query(&sql)
                    .bind(root)
                    .bind(id)
                    .bind(user_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(|_| CorrectionFailure::Storage)?;
                if !row
                    .as_ref()
                    .is_some_and(|row| playable_row(&state_for_check, row))
                {
                    return Err(CorrectionFailure::TrackUnavailable);
                }
                if input.reset {
                    sqlx::query("DELETE FROM lyric_matches WHERE user_id=$1 AND track_id=$2")
                        .bind(user_id)
                        .bind(id)
                        .execute(&mut **tx)
                        .await
                        .map_err(|_| CorrectionFailure::Storage)?;
                } else {
                    sqlx::query(
                        "INSERT INTO lyric_matches(user_id,track_id,offset_ms) VALUES($1,$2,$3) \
                         ON CONFLICT(user_id,track_id) DO UPDATE \
                         SET offset_ms=EXCLUDED.offset_ms,updated_at=now()",
                    )
                    .bind(user_id)
                    .bind(id)
                    .bind(input.offset_ms)
                    .execute(&mut **tx)
                    .await
                    .map_err(|_| CorrectionFailure::Storage)?;
                }
                let active = sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM sessions s JOIN users u ON u.id=s.user_id \
                     WHERE s.id=$1 AND s.user_id=$2 AND u.status='active' \
                     AND s.expires_at>clock_timestamp())",
                )
                .bind(session_hash)
                .bind(user_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(|_| CorrectionFailure::Storage)?;
                if !active {
                    return Err(CorrectionFailure::SessionExpired);
                }
                Ok(())
            })
        },
        map_correction_failure,
    )
    .await;
    match result {
        Err(response) if response.status() == StatusCode::SERVICE_UNAVAILABLE => {
            Err(correction_error())
        }
        other => other,
    }
}

async fn matches_for_session(
    state: State,
    id: String,
    session: PlaybackSession,
    request: Request,
) -> Response {
    let Some(id) = track_id(&id, true) else {
        return error(StatusCode::BAD_REQUEST, "Invalid track");
    };
    if let Err(response) = match_track_access(&state, &session, id).await {
        return response;
    }
    let search = matches!(*request.method(), Method::GET | Method::HEAD);
    if search {
        if !match_query_valid(request.uri().query()) {
            return error(
                StatusCode::BAD_REQUEST,
                "Enter a title and artist (2–150 characters)",
            );
        }
    } else if !browser_origin_allowed(&state, request.headers()) {
        return error(StatusCode::FORBIDDEN, "Invalid request origin");
    }
    let input = if search {
        None
    } else {
        let body = checked(
            &state,
            &session,
            async {
                timeout(
                    IO_TIMEOUT,
                    to_bytes(request.into_body(), MAX_CORRECTION_BYTES),
                )
                .await
                .map_err(|_| ())?
                .map_err(|_| ())
            },
            |_| {
                error(
                    StatusCode::BAD_REQUEST,
                    "Invalid JSON or correction exceeds its 4 KB limit",
                )
            },
        )
        .await;
        let body = match body {
            Ok(body) => body,
            Err(response) => return response,
        };
        let value: Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) => {
                return error(
                    StatusCode::BAD_REQUEST,
                    "Invalid JSON or correction exceeds its 4 KB limit",
                )
            }
        };
        let Some(input) = correction_input(&value) else {
            return error(StatusCode::BAD_REQUEST, "Invalid lyrics correction");
        };
        Some(input)
    };
    if input.as_ref().is_none_or(|input| !input.reset) {
        match checked(
            &state,
            &session,
            limit(&state, &format!("lyrics-match:{}", session.user_id), 10, 60),
            |_| {
                if search {
                    matches_unavailable()
                } else {
                    correction_error()
                }
            },
        )
        .await
        {
            Ok(true) => {}
            Ok(false) => {
                return error(
                    StatusCode::TOO_MANY_REQUESTS,
                    if search {
                        "Too many searches. Wait one minute."
                    } else {
                        "Too many corrections. Wait one minute."
                    },
                )
            }
            Err(response) => return response,
        }
    }
    let Some(input) = input else {
        return matches_unavailable();
    };
    if input.lyrics_id {
        return matches_unavailable();
    }
    match save_correction(&state, &session, id, input).await {
        Ok(()) => Json(json!({"saved": true})).into_response(),
        Err(response) => response,
    }
}

pub(super) async fn browser_matches(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let head = request.method() == Method::HEAD;
    let response = async {
        if request.method() == Method::OPTIONS {
            return (
                StatusCode::NO_CONTENT,
                [(header::ALLOW, "GET, HEAD, OPTIONS, POST")],
            )
                .into_response();
        }
        if !matches!(*request.method(), Method::GET | Method::HEAD | Method::POST) {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let session = match browser_session(&state, request.headers(), AUTH_MESSAGE).await {
            Ok(session) => session,
            Err(response) => return response,
        };
        matches_for_session(state, id, session, request).await
    }
    .await;
    if head {
        let (parts, _) = response.into_parts();
        private(Response::from_parts(parts, Body::empty()))
    } else {
        private(response)
    }
}

#[cfg(test)]
#[path = "player_metadata_lyrics_corrections_tests.rs"]
mod lyrics_corrections_tests;

pub(super) async fn browser_info(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if method != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let session = match browser_session(&state, &headers, AUTH_MESSAGE).await {
        Ok(s) => s,
        Err(response) => return response,
    };
    info_for_session(state, id, session).await
}

async fn info_for_session(state: State, id: String, session: PlaybackSession) -> Response {
    let Some(id) = track_id(&id, true) else {
        return error(StatusCode::BAD_REQUEST, "Invalid track");
    };
    let root = state
        .music_dir
        .to_string_lossy()
        .trim_end_matches('/')
        .to_owned();
    let counting = plugins::mixed::counting(&state).await;
    let sql = format!(
        r#"SELECT
          CASE WHEN coalesce(octet_length(t.title),0)::bigint+coalesce(octet_length(t.artist),0)
             +coalesce(octet_length(t.album),0)+coalesce(octet_length(t.codec),0)
             +coalesce(octet_length(t.existing_codec),0)+coalesce(octet_length(t.mb_recording_id),0)
             +coalesce(octet_length(t.mb_release_group_id),0) <= $3::integer
          THEN json_build_object('id',t.id,'title',t.title,'artist',t.artist,'album',t.album,
               'year',t.year,'source',t.source::text,'codec',t.codec,'existingCodec',t.existing_codec,
               'duration',t.duration_sec,'existingDuration',t.existing_duration_sec,'bytes',t.bytes,
               'musicbrainzRecordingId',t.mb_recording_id,
               'musicbrainzReleaseGroupId',t.mb_release_group_id)::text END AS metadata,
          t.origin-'source' AS origin,
          {} AS described, {} AS linked_video,
          t.created_at, {}
          FROM tracks t WHERE t.id=$2 AND ({}) AND ({})"#,
        plugins::mixed::layer(&counting),
        plugins::mixed::video(&counting),
        TRACK_MEDIA_FIELDS,
        TRACK_PREDICATE,
        local_track::upload_access("$4")
    );
    let result = checked(
        &state,
        &session,
        async {
            timeout(
                IO_TIMEOUT,
                sqlx::query(&sql)
                    .bind(&root)
                    .bind(id)
                    .bind(MAX_METADATA_BYTES)
                    .bind(session.user_id)
                    .fetch_optional(&state.db),
            )
            .await
            .map_err(|_| ())?
            .map_err(|_| ())
        },
        |_| unavailable(),
    )
    .await;
    let row = match result {
        Ok(Some(row)) => row,
        Ok(None) => return error(StatusCode::NOT_FOUND, "Track unavailable"),
        Err(response) => return response,
    };
    if !playable_row(&state, &row) {
        return error(StatusCode::NOT_FOUND, "Track unavailable");
    }
    let metadata: Option<String> = match row.try_get("metadata") {
        Ok(v) => v,
        Err(_) => return unavailable(),
    };
    let created: DateTime<Utc> = match row.try_get("created_at") {
        Ok(v) => v,
        Err(_) => return unavailable(),
    };
    let Some(mut metadata) = metadata.and_then(|v| serde_json::from_str::<Value>(&v).ok()) else {
        return unavailable();
    };
    metadata["createdAt"] = created
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        .into();
    metadata["origin"] = row.try_get::<Option<Value>, _>("origin").ok().flatten().unwrap_or_default();
    // What another source says about a plugin's song: its lyrics, credits, radio and artist come from there.
    let described = row.try_get::<Option<Value>, _>("described").ok().flatten();
    let video = row.try_get::<Option<String>, _>("linked_video").ok().flatten();
    (metadata["described"], metadata["also"]) = plugins::mixed::details(&state, session.user_id, described, video).await;
    Json(json!({"track": metadata})).into_response()
}

pub(super) async fn browser_lyrics(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if method != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let session = match browser_session(&state, &headers, AUTH_MESSAGE).await {
        Ok(s) => s,
        Err(response) => return response,
    };
    match lyrics_for_session(&state, id, &session, "lyrics").await {
        Ok(mut body) => {
            if lyrics_translation::enabled()
                && !lyrics_translation::lines(&body["lyrics"]).is_empty()
            {
                body["translate"] = true.into();
            }
            Json(body).into_response()
        }
        Err(response) => response,
    }
}

#[derive(Deserialize)]
pub(super) struct TranslationQuery {
    to: String,
}

/// The same lyrics line by line in the listener's language.
pub(super) async fn browser_lyrics_translation(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<TranslationQuery>,
    headers: HeaderMap,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH_MESSAGE).await {
        Ok(s) => s,
        Err(response) => return response,
    };
    if !lyrics_translation::enabled() {
        return error(StatusCode::NOT_FOUND, "Translation is not set up.");
    }
    let Some(target) = lyrics_translation::language(&query.to) else {
        return error(StatusCode::BAD_REQUEST, "Invalid language");
    };
    let body = match lyrics_for_session(&state, id, &session, "lyrics-translation").await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let lines = lyrics_translation::lines(&body["lyrics"]);
    if lines.is_empty() {
        return error(
            StatusCode::NOT_FOUND,
            "This song has no lyrics to translate.",
        );
    }
    match lyrics_translation::translate(&state, lines, &target).await {
        Ok(translation) => Json(translation).into_response(),
        // Not 502-504: the phone takes those to mean Mint itself is gone and goes offline.
        Err(_) => error(
            StatusCode::FAILED_DEPENDENCY,
            "The translation isn’t available right now.",
        ),
    }
}

pub(super) async fn lyrics_for_session(
    state: &State,
    id: String,
    session: &PlaybackSession,
    bucket: &str,
) -> Result<Value, Response> {
    let Some(id) = track_id(&id, false) else {
        return Err(error(StatusCode::BAD_REQUEST, "Invalid track"));
    };
    match checked(
        state,
        session,
        limit(state, &format!("{bucket}:{}", session.user_id), 30, 60),
        |_| lookup_error(),
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => {
            let mut response = error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many lyrics requests. Try again in a minute.",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
            return Err(response);
        }
        Err(response) => return Err(response),
    }
    let root = state
        .music_dir
        .to_string_lossy()
        .trim_end_matches('/')
        .to_owned();
    let sql = format!(
        r#"SELECT (u.role='admin') AS admin,
          coalesce(l.offset_ms,0) AS offset_ms,
          coalesce(octet_length(l.lyrics::text) > $3,false) AS lyrics_oversized,
          CASE WHEN octet_length(l.lyrics::text) <= $3 THEN l.lyrics::text END AS lyrics,
          left(t.title,512) AS lyrics_title, left(t.artist,512) AS lyrics_artist,
          left(t.album,512) AS lyrics_album, t.duration_sec AS lyrics_duration,
          left({},32) AS lyrics_video_id,
          {}
          FROM tracks t JOIN users u ON u.id=$4
          LEFT JOIN lyric_matches l ON l.track_id=t.id AND l.user_id=u.id
          WHERE t.id=$2 AND ({}) AND ({})"#,
        plugins::mixed::video(&plugins::mixed::counting(state).await),
        TRACK_MEDIA_FIELDS,
        TRACK_PREDICATE,
        local_track::upload_access("$4")
    );
    let result = checked(
        state,
        session,
        async {
            timeout(
                IO_TIMEOUT,
                sqlx::query(&sql)
                    .bind(&root)
                    .bind(id)
                    .bind(MAX_LYRICS_BYTES)
                    .bind(session.user_id)
                    .fetch_optional(&state.db),
            )
            .await
            .map_err(|_| ())?
            .map_err(|_| ())
        },
        |_| lookup_error(),
    )
    .await;
    let row = match result {
        Ok(Some(row)) => row,
        Ok(None) => {
            return Err(error(
                StatusCode::NOT_FOUND,
                "This track is not available for playback.",
            ))
        }
        Err(response) => return Err(response),
    };
    if !playable_row(state, &row) {
        return Err(error(
            StatusCode::NOT_FOUND,
            "This track is not available for playback.",
        ));
    }
    let result = (|| {
        if row.try_get::<bool, _>("lyrics_oversized").map_err(|_| ())? {
            return Err(());
        }
        let lyrics: Option<String> = row.try_get("lyrics").map_err(|_| ())?;
        let lyrics = lyrics
            .map(|v| serde_json::from_str::<Value>(&v).map_err(|_| ()))
            .transpose()?;
        let offset: i32 = row.try_get("offset_ms").map_err(|_| ())?;
        let admin: bool = row.try_get("admin").map_err(|_| ())?;
        let duration: Option<i32> = row.try_get("lyrics_duration").map_err(|_| ())?;
        let query = lyrics_provider::LyricsQuery {
            video_id: row.try_get("lyrics_video_id").map_err(|_| ())?,
            title: row
                .try_get::<Option<String>, _>("lyrics_title")
                .map_err(|_| ())?
                .unwrap_or_default(),
            artist: row
                .try_get::<Option<String>, _>("lyrics_artist")
                .map_err(|_| ())?
                .unwrap_or_default(),
            album: row.try_get("lyrics_album").map_err(|_| ())?,
            duration_sec: duration
                .and_then(|seconds| u32::try_from(seconds).ok())
                .filter(|seconds| *seconds > 0),
            catalog: plugins::catalog_name(state),
        };
        Ok::<_, ()>((lyrics, offset, admin, query))
    })();
    let Ok((lyrics, offset, admin, query)) = result else {
        return Err(lookup_error());
    };
    let outcome =
        if has_lyrics(&lyrics) || query.title.trim().is_empty() || query.artist.trim().is_empty() {
            None
        } else {
            lyrics_provider::lookup(state, id, &query).await
        };
    Ok(lyrics_payload(lyrics, offset, admin, outcome.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_match_the_routes() {
        assert!(track_id("00000000-0000-0000-0000-000000000000", true).is_some());
        assert!(track_id("aaaaaaaa-aaaa-0aaa-aaaa-aaaaaaaaaaaa", true).is_none());
        assert!(track_id("aaaaaaaa-aaaa-0aaa-aaaa-aaaaaaaaaaaa", false).is_some());
        assert!(track_id("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", false).is_none());
    }

    #[test]
    fn stored_lyrics_preserve_corrections_and_offset() {
        let saved = json!({"instrumental":false,"plainLyrics":"line","syncedLyrics":null});
        assert_eq!(
            stored_lyrics(Some(saved.clone()), -1200, true),
            json!({"lyrics":saved,"offsetMs":-1200,"corrected":true,"admin":true})
        );
        assert_eq!(
            stored_lyrics(None, 700, false),
            json!({"lyrics":null,"alternatives":[],"warnings":[LYRICS_UNAVAILABLE],"offsetMs":700,"admin":false})
        );
        assert_eq!(
            stored_lyrics(Some(Value::Null), 0, true)["lyrics"],
            Value::Null
        );
    }

    #[test]
    fn corrections_take_precedence_over_provider_lyrics() {
        use lyrics_provider::{ChainOutcome, ProviderLyrics};
        let saved = json!({"instrumental":false,"plainLyrics":"mine","syncedLyrics":null});
        let provided = ChainOutcome::Found(ProviderLyrics {
            plain: Some("provided".into()),
            source: "LRCLIB".into(),
            ..ProviderLyrics::default()
        });
        assert_eq!(
            lyrics_payload(Some(saved.clone()), 0, false, Some(&provided))["lyrics"],
            saved
        );
        assert_eq!(
            lyrics_payload(None, 300, false, Some(&provided))["lyrics"]["plainLyrics"],
            "provided"
        );
        assert_eq!(
            lyrics_payload(None, 0, false, Some(&ChainOutcome::NotFound))["warnings"],
            json!(["No lyrics found for this song."])
        );
        assert_eq!(
            lyrics_payload(None, 0, false, None)["warnings"],
            json!([LYRICS_UNAVAILABLE])
        );
    }
}
