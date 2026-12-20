use super::*;
use crate::catalog_pages::{self, AlbumCandidate, Picked, SongContext};
use mint_pipeline_index::acquisition::{enqueue_in, valid_video_id, EnqueueResult, PinnedSong};
use serde_json::json;
use sqlx::{Postgres, Transaction};

const AUTH: &str = "Approved membership required.";
const UNAVAILABLE: &str = "This song can’t be added right now.";
const CONFLICT: &str =
    "The selected song needs verified audio-source information. Refresh the search.";
const EXPLICIT: &str = "This song is explicit, and your account only plays clean songs.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selector {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    album_id: Option<String>,
    #[serde(default)]
    artist_id: Option<String>,
    #[serde(default)]
    chart_id: Option<String>,
    video_id: String,
    /// Fetched ahead of playback: waits until nobody needs a song right now.
    #[serde(default)]
    background: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AlbumSelector {
    album_id: String,
}

const ALBUM_CAP: usize = 100;
// Play-to-import makes each un-imported song a request; downloads stay bounded by the pipeline queue.
const IMPORT_REQUESTS_PER_WINDOW: i64 = 300;
const IMPORT_WINDOW_SECS: u64 = 600;
const ALBUM_DEADLINE: Duration = Duration::from_secs(60);
const NOT_IMPORTABLE: &str = "This song has no verified audio source.";
const ALBUM_LIMIT: &str = "Album import limit reached.";

/// Exactly one server-verifiable context; anything else is rejected before any catalog call.
fn context(selector: &Selector) -> Option<SongContext> {
    if !valid_video_id(&selector.video_id) {
        return None;
    }
    match (
        &selector.query,
        &selector.album_id,
        &selector.artist_id,
        &selector.chart_id,
    ) {
        (Some(query), None, None, None)
            if !query.trim().is_empty()
                && query.len() <= 256
                && !query.chars().any(char::is_control) =>
        {
            Some(SongContext::Search(
                query.split_whitespace().collect::<Vec<_>>().join(" "),
            ))
        }
        (None, Some(id), None, None) if catalog_pages::valid_album_browse_id(id) => {
            Some(SongContext::Album(id.clone()))
        }
        (None, None, Some(id), None) if plugins::artist_id(id) || catalog_pages::valid_artist_browse_id(id) => {
            Some(SongContext::Artist(id.clone()))
        }
        (None, None, None, Some(slug)) if catalog_pages::valid_chart_slug(slug) => {
            Some(SongContext::Chart(slug.clone()))
        }
        _ => None,
    }
}

fn request_allowed(state: &State, headers: &HeaderMap, mutation: bool) -> bool {
    browser_auth::origin_allowed(state, headers, mutation)
        && !headers.contains_key(header::AUTHORIZATION)
        && headers.get_all("sec-fetch-site").iter().all(|value| {
            value
                .to_str()
                .is_ok_and(|value| matches!(value, "same-origin" | "same-site" | "none"))
        })
}

pub(super) fn enabled() -> bool {
    // `cobalt` is the deprecated alias mintd maps to the built-in downloader.
    matches!(
        std::env::var("MINT_ACQUISITION_SOURCE").ok().as_deref(),
        Some("native" | "cobalt")
    ) && std::env::var("MINT_ACQUISITION_AUTHORIZED").ok().as_deref() == Some("true")
        && std::env::var("MINTD_ROLES")
            .ok()
            .is_some_and(|roles| roles.split(',').any(|role| role.trim() == "acquisition"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Accepted {
    pub(super) track_id: Uuid,
    pub(super) stage: String,
    pub(super) needs_queue: bool,
}

pub(super) enum AdmissionError {
    Conflict,
    Storage,
    /// Somebody on clean songs only asked for an explicit one.
    Explicit,
}

impl From<sqlx::Error> for AdmissionError {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

fn admission_error(error_kind: AdmissionError) -> Response {
    match error_kind {
        AdmissionError::Conflict => error(StatusCode::CONFLICT, CONFLICT),
        AdmissionError::Storage => error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE),
        AdmissionError::Explicit => error(StatusCode::UNPROCESSABLE_ENTITY, EXPLICIT),
    }
}

pub(super) async fn admit(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    source: PinnedSong,
    artwork_url: Option<String>,
) -> Result<Accepted, AdmissionError> {
    // Its upload may have been replaced since; request the one that plays.
    let source = mint_pipeline_index::acquisition::current_source_in(tx, source)
        .await
        .map_err(|_| AdmissionError::Storage)?;
    let snapshot = source.snapshot();
    let key = source.catalog_key();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('mint-fs-library-index',783))")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,974123))")
        .bind(format!("cobalt:{}", source.video_id))
        .execute(&mut **tx)
        .await?;
    let rows = sqlx::query(
        "SELECT id,stage::text AS stage,title,artist,album,duration_sec,source::text AS source,
         catalog_song_key,youtube_video_id,mb_recording_id,mb_release_group_id,mb_artist_id,
         file_path,existing_file_path,remote_at,source_choices
         FROM tracks WHERE catalog_song_key=$1 OR youtube_video_id=$2 ORDER BY id FOR UPDATE",
    )
    .bind(&key)
    .bind(&source.video_id)
    .fetch_all(&mut **tx)
    .await?;
    if rows.len() > 1 {
        return Err(AdmissionError::Conflict);
    }
    // A different page context for an existing acquisition links the member without rewriting
    // the stored metadata or its source snapshot.
    let mut same_metadata = true;
    let (id, mut stage) = if let Some(row) = rows.first() {
        let id: Uuid = row.try_get("id")?;
        let stage: String = row.try_get("stage")?;
        let ready = matches!(stage.as_str(), "ready" | "analyzing");
        let job = sqlx::query(
            "SELECT state,source_snapshot FROM acquisition_jobs WHERE track_id=$1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
        let Some(job) = job else {
            return Err(AdmissionError::Conflict);
        };
        let duration: Option<i32> = row.try_get("duration_sec")?;
        let stored = job.try_get::<Option<serde_json::Value>, _>("source_snapshot")?;
        // Same cobalt acquisition of the same verified video, whatever page it was chosen from.
        let identity = row.try_get::<Option<String>, _>("source")?.as_deref() == Some("cobalt")
            && row
                .try_get::<Option<String>, _>("catalog_song_key")?
                .as_deref()
                == Some(&key)
            && row
                .try_get::<Option<String>, _>("youtube_video_id")?
                .as_deref()
                == Some(&source.video_id)
            && [
                "mb_recording_id",
                "mb_release_group_id",
                "mb_artist_id",
                "existing_file_path",
            ]
            .iter()
            .all(|column| {
                row.try_get::<Option<String>, _>(*column)
                    .is_ok_and(|value| value.is_none())
            })
            && row
                .try_get::<Option<DateTime<Utc>>, _>("remote_at")?
                .is_none()
            && row
                .try_get::<Option<serde_json::Value>, _>("source_choices")?
                .is_none()
            && stored
                .as_ref()
                .and_then(PinnedSong::from_snapshot)
                .is_some_and(|stored| stored.video_id == source.video_id)
            && (ready || row.try_get::<Option<String>, _>("file_path")?.is_none());
        same_metadata = row.try_get::<String, _>("title")? == source.title
            && row.try_get::<String, _>("artist")? == source.artist
            && row.try_get::<Option<String>, _>("album")? == source.album
            && stored.as_ref() == Some(&snapshot)
            && duration.is_some_and(|duration| {
                if ready {
                    duration.abs_diff(source.duration) <= 2
                } else {
                    duration == source.duration
                }
            });
        let matching = identity;
        if !matching
            || !matches!(
                stage.as_str(),
                "queued"
                    | "matching"
                    | "searching"
                    | "importing"
                    | "tagging"
                    | "failed"
                    | "ready"
                    | "analyzing"
            )
            || (stage == "failed"
                && matches!(job.try_get::<&str, _>("state")?, "queued" | "running"))
        {
            return Err(AdmissionError::Conflict);
        }
        (id, stage)
    } else {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO tracks(title,artist,album,duration_sec,catalog_song_key,youtube_video_id,source,stage,detail)
             VALUES($1,$2,$3,$4,$5,$6,'cobalt','queued','Requested selected audio source') RETURNING id",
        ).bind(&source.title).bind(&source.artist).bind(&source.album).bind(source.duration)
            .bind(&key).bind(&source.video_id).fetch_one(&mut **tx).await?;
        (id, "queued".to_owned())
    };
    if let Some(artwork_url) = artwork_url {
        // Verified provider cover art fills a gap; it never replaces existing artwork.
        sqlx::query("UPDATE tracks SET artwork_url=$2 WHERE id=$1 AND coalesce(artwork_url,'')=''")
            .bind(id)
            .bind(artwork_url)
            .execute(&mut **tx)
            .await?;
    }
    if stage == "failed" {
        sqlx::query("UPDATE tracks SET stage='queued',progress=0,error=NULL,detail='Requested selected audio source',updated_at=now() WHERE id=$1")
            .bind(id).execute(&mut **tx).await?;
        stage = "queued".to_owned();
    }
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'request') ON CONFLICT DO NOTHING")
        .bind(user).bind(id).execute(&mut **tx).await?;
    let result = enqueue_in(tx, &id.to_string(), &user.to_string())
        .await
        .map_err(|_| AdmissionError::Storage)?;
    if result == EnqueueResult::Unauthorized {
        return Err(AdmissionError::Conflict);
    }
    if stage == "ready" {
        sources::asked_again(tx, id, user).await?;
    }
    if result == EnqueueResult::Queued && same_metadata {
        sqlx::query(
            "UPDATE acquisition_jobs SET source_snapshot=$2 WHERE track_id=$1 AND state='queued'",
        )
        .bind(id)
        .bind(snapshot)
        .execute(&mut **tx)
        .await?;
    }
    Ok(Accepted {
        track_id: id,
        stage,
        needs_queue: result == EnqueueResult::Queued,
    })
}

/// Lets every song somebody is waiting for go before this one.
pub(super) async fn background_in(
    tx: &mut Transaction<'_, Postgres>,
    track: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE acquisition_jobs SET background=true WHERE track_id=$1 AND state='queued'")
        .bind(track)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Shared admission gate: origin, session, feature flag, JSON content type, one rate-limit hit
/// and a small body.
async fn preflight(
    state: &State,
    request: Request,
) -> Result<(PlaybackSession, axum::body::Bytes), Response> {
    if !request_allowed(state, request.headers(), true) {
        return Err(error(StatusCode::FORBIDDEN, "Request origin not allowed."));
    }
    let session = browser_session(state, request.headers(), AUTH).await?;
    if !enabled() && !plugins::on() {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE));
    }
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return Err(error(StatusCode::BAD_REQUEST, "Send a JSON request."));
    }
    match checked_playback_operation(
        state,
        &session,
        limit(
            state,
            &format!("cobalt-request:{}", session.user_id),
            IMPORT_REQUESTS_PER_WINDOW,
            IMPORT_WINDOW_SECS,
        ),
        |_| error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE),
        AUTH,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => {
            return Err(error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many import requests.",
            ))
        }
        Err(response) => return Err(response),
    }
    match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 2048)).await {
        Ok(Ok(bytes)) => Ok((session, bytes)),
        _ => Err(error(StatusCode::BAD_REQUEST, "Invalid import request.")),
    }
}

fn verification_error(status: StatusCode) -> Response {
    error(
        status,
        if status == StatusCode::CONFLICT {
            CONFLICT
        } else {
            UNAVAILABLE
        },
    )
}

pub(super) async fn post(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (session, bytes) = match preflight(&state, request).await {
        Ok(admitted) => admitted,
        Err(response) => return response,
    };
    let Some((context, video_id, background)) = serde_json::from_slice::<Selector>(&bytes)
        .ok()
        .and_then(|selector| {
            context(&selector).map(|context| (context, selector.video_id, selector.background))
        })
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid import request.");
    };
    match plugins::songs::find(&state, &video_id).await {
        Ok(None) if enabled() => {}
        // Mint can't fetch the catalog's songs itself, but a plugin linked to this one has its file.
        Ok(None) => match plugins::mixed::stand_in(&state, session.user_id, &video_id).await {
            Some(picked) => return match admit_plugin(&state, &session, picked, !background).await {
                Ok(accepted) => Json(accepted).into_response(),
                Err(response) => told(response),
            },
            None => return error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE),
        },
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE),
        Ok(Some(picked)) => {
            return match admit_plugin(&state, &session, picked, !background).await {
                Ok(accepted) => Json(accepted).into_response(),
                Err(response) => told(response),
            }
        }
    }
    let picked = match checked_playback_operation(
        &state,
        &session,
        async {
            let clean = clean_songs::only(&state.db, session.user_id).await;
            catalog_pages::verified_source(&context, &video_id, clean).await
        },
        verification_error,
        AUTH,
    )
    .await
    {
        Ok(picked) => picked,
        Err(response) => return told(response),
    };
    let user = session.user_id;
    match guarded_playback_mutation(
        &state,
        &session,
        IO_TIMEOUT,
        Some("4s"),
        move |tx| {
            Box::pin(async move {
                let accepted = clean_songs::admit_picked(tx, user, picked).await?;
                if background && accepted.needs_queue {
                    background_in(tx, accepted.track_id).await?;
                }
                Ok(accepted)
            })
        },
        admission_error,
    )
    .await
    {
        Ok(accepted) => Json(accepted).into_response(),
        Err(response) => told(response),
    }
}

/// The same for a plugin that asks in a member's name, counted with what they ask for themselves: the song, and whether
/// it is here already.
pub(super) async fn ask_for(state: &State, user: Uuid, artist: &str, video_id: &str) -> Option<(Uuid, bool)> {
    if !enabled() && !plugins::on() || !limit(state, &format!("cobalt-request:{user}"), IMPORT_REQUESTS_PER_WINDOW, IMPORT_WINDOW_SECS).await.ok()? {
        return None;
    }
    let accepted = if enabled() {
        let clean = clean_songs::only(&state.db, user).await;
        let picked = catalog_pages::verified_source(&SongContext::Artist(artist.into()), video_id, clean).await.ok()?;
        let mut tx = state.db.begin().await.ok()?;
        let accepted = clean_songs::admit_picked(&mut tx, user, picked).await.ok()?;
        tx.commit().await.ok()?;
        accepted
    } else {
        let picked = plugins::mixed::stand_in(state, user, video_id).await?;
        let mut tx = state.db.begin().await.ok()?;
        let accepted = plugins::songs::admit(&mut tx, user, &picked).await.ok()?;
        tx.commit().await.ok()?;
        if accepted.needs_queue {
            plugins::songs::fetch(accepted.track_id, true);
        }
        accepted
    };
    Some((accepted.track_id, matches!(accepted.stage.as_str(), "ready" | "analyzing")))
}

/// Lets a song this member asked for go before others.
pub(super) async fn hurry(state: &State, user: Uuid, track: Uuid) {
    plugins::songs::hurry(track);
    let _ = timeout(IO_TIMEOUT, sqlx::query(PRIORITIZE).bind(track).bind(user).execute(&state.db)).await;
}

/// Adds a song that a plugin offers.
async fn admit_plugin(
    state: &State,
    session: &PlaybackSession,
    picked: plugins::songs::Picked,
    soon: bool,
) -> Result<Accepted, Response> {
    let user = session.user_id;
    let accepted = guarded_playback_mutation(
        state,
        session,
        IO_TIMEOUT,
        Some("4s"),
        move |tx| Box::pin(async move { plugins::songs::admit(tx, user, &picked).await }),
        admission_error,
    )
    .await?;
    if accepted.needs_queue {
        plugins::songs::fetch(accepted.track_id, soon);
    }
    Ok(accepted)
}

/// The listener only sees the song dimmed, so administrators hear about a refusal.
fn told(response: Response) -> Response {
    if matches!(response.status(), StatusCode::CONFLICT | StatusCode::NOT_FOUND) {
        telemetry::record_critical(
            &format!("A song could not be added: the request was refused ({})", response.status().as_u16()),
            "Adding a song",
        );
    }
    response
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AlbumTrackResult {
    video_id: String,
    track_id: Option<Uuid>,
    stage: Option<String>,
    error: Option<&'static str>,
}

impl AlbumTrackResult {
    fn failed(video_id: String, error: &'static str) -> Self {
        Self {
            video_id,
            track_id: None,
            stage: None,
            error: Some(error),
        }
    }
}

/// Admits each verified track in its own transaction so one conflict cannot fail the album.
/// Total work is bounded by the track cap and an overall deadline.
async fn admit_album(
    state: &State,
    session: &PlaybackSession,
    candidates: Vec<AlbumCandidate>,
    deadline: tokio::time::Instant,
) -> Result<Vec<AlbumTrackResult>, Response> {
    let mut results = Vec::with_capacity(candidates.len());
    let mut admitted = 0;
    for candidate in candidates {
        let Some((source, artwork)) = candidate.source else {
            results.push(AlbumTrackResult::failed(candidate.video_id, NOT_IMPORTABLE));
            continue;
        };
        if admitted == ALBUM_CAP {
            results.push(AlbumTrackResult::failed(candidate.video_id, ALBUM_LIMIT));
            continue;
        }
        admitted += 1;
        if tokio::time::Instant::now() >= deadline {
            results.push(AlbumTrackResult::failed(candidate.video_id, UNAVAILABLE));
            continue;
        }
        let user = session.user_id;
        let picked = Picked { source, artwork, explicit: candidate.explicit };
        match guarded_playback_mutation(
            state,
            session,
            IO_TIMEOUT,
            Some("4s"),
            move |tx| Box::pin(async move { clean_songs::admit_picked(tx, user, picked).await }),
            admission_error,
        )
        .await
        {
            Ok(accepted) => results.push(AlbumTrackResult {
                video_id: candidate.video_id,
                track_id: Some(accepted.track_id),
                stage: Some(accepted.stage),
                error: None,
            }),
            Err(response) if response.status() == StatusCode::UNAUTHORIZED => return Err(response),
            Err(response) => results.push(AlbumTrackResult::failed(
                candidate.video_id,
                match response.status() {
                    StatusCode::CONFLICT => CONFLICT,
                    StatusCode::UNPROCESSABLE_ENTITY => EXPLICIT,
                    _ => UNAVAILABLE,
                },
            )),
        }
    }
    Ok(results)
}

pub(super) async fn album_post(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (session, bytes) = match preflight(&state, request).await {
        Ok(admitted) => admitted,
        Err(response) => return response,
    };
    let album_id = match serde_json::from_slice::<AlbumSelector>(&bytes) {
        Ok(selector) if catalog_pages::valid_album_browse_id(&selector.album_id) => {
            selector.album_id
        }
        _ => return error(StatusCode::BAD_REQUEST, "Invalid import request."),
    };
    let from_plugins = if plugins::album_id(&album_id) {
        match plugins::songs::of_album(&state, session.user_id, &album_id).await {
            Ok(songs) => Some(songs.into_iter().map(|picked| (picked.id().to_owned(), picked)).collect()),
            Err(status) => return error(status, "This album’s plugin isn’t answering."),
        }
    } else if !enabled() {
        // Mint can't fetch the catalog's songs itself, but plugins linked to them have their files.
        let songs = plugins::mixed::stand_ins(&state, session.user_id, &album_id).await;
        if songs.is_empty() { return error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE); }
        Some(songs)
    } else {
        None
    };
    if let Some(songs) = from_plugins {
        let mut tracks = Vec::with_capacity(songs.len());
        for (at, (id, picked)) in songs.into_iter().enumerate() {
            if at >= ALBUM_CAP {
                tracks.push(AlbumTrackResult::failed(id, ALBUM_LIMIT));
                continue;
            }
            tracks.push(match admit_plugin(&state, &session, picked, false).await {
                Ok(accepted) => AlbumTrackResult { video_id: id, track_id: Some(accepted.track_id), stage: Some(accepted.stage), error: None },
                Err(response) if response.status() == StatusCode::UNAUTHORIZED => return response,
                Err(_) => AlbumTrackResult::failed(id, UNAVAILABLE),
            });
        }
        return Json(json!({ "albumId": album_id, "tracks": tracks })).into_response();
    }
    let deadline = tokio::time::Instant::now() + ALBUM_DEADLINE;
    let candidates = match checked_playback_operation(
        &state,
        &session,
        async {
            let clean = clean_songs::only(&state.db, session.user_id).await;
            catalog_pages::verified_album_candidates(&album_id, deadline, clean).await
        },
        verification_error,
        AUTH,
    )
    .await
    {
        Ok(candidates) => candidates,
        Err(response) => return response,
    };
    match admit_album(&state, &session, candidates, deadline).await {
        Ok(tracks) => Json(json!({ "albumId": album_id, "tracks": tracks })).into_response(),
        Err(response) => response,
    }
}

/// Puts a waiting song ahead of every other.
const PRIORITIZE: &str =
    "WITH front AS (SELECT min(next_attempt_at) AS m FROM acquisition_jobs WHERE state='queued' AND NOT background AND NOT bulk)
     UPDATE acquisition_jobs j SET next_attempt_at=least(j.next_attempt_at,coalesce(front.m,j.next_attempt_at)-interval '1 millisecond'),background=false,bulk=false,updated_at=clock_timestamp()
     FROM front WHERE j.track_id=$1 AND j.state='queued' AND (j.background OR j.bulk OR j.next_attempt_at>front.m)
       AND EXISTS (SELECT 1 FROM user_tracks ut WHERE ut.track_id=j.track_id AND ut.user_id=$2)";

/// `POST /api/music/acquisition/cobalt/{id}/prioritize`: the member is waiting on this song (play or queue),
/// so its queued job jumps ahead of everything else still waiting.
pub(super) async fn prioritize(
    AxumState(state): AxumState<State>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    if id.is_nil() || !request_allowed(&state, &headers, true) {
        return error(StatusCode::FORBIDDEN, "Request origin not allowed.");
    }
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    match limit(
        &state,
        &format!("cobalt-prioritize:{}", session.user_id),
        120,
        60,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::TOO_MANY_REQUESTS, "Too many requests."),
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE),
    }
    plugins::songs::hurry(id);
    let moved = timeout(
        IO_TIMEOUT,
        sqlx::query(PRIORITIZE)
            .bind(id)
            .bind(session.user_id)
            .execute(&state.db),
    )
    .await;
    match moved {
        Ok(Ok(done)) => {
            Json(json!({ "trackId": id, "prioritized": done.rows_affected() > 0 })).into_response()
        }
        _ => error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE),
    }
}

pub(super) async fn status(
    AxumState(state): AxumState<State>,
    Path(id): Path<Uuid>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if query.is_some() || id.is_nil() {
        return error(StatusCode::BAD_REQUEST, "Invalid import selection.");
    }
    if !request_allowed(&state, &headers, false) {
        return error(StatusCode::FORBIDDEN, "Request origin not allowed.");
    }
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    match checked_playback_operation(&state, &session, async {
        let row = timeout(IO_TIMEOUT, sqlx::query(
            // The stored reason is for administrators.
            "SELECT t.stage::text AS stage,t.progress,t.detail,
               CASE WHEN t.stage<>'failed' THEN NULL
                 WHEN j.state='failed' AND j.retry_at IS NOT NULL THEN 'Couldn’t add this song yet. Mint will try again later.'
                 ELSE 'Couldn’t add this song.' END AS error
             FROM tracks t JOIN user_tracks ut ON ut.track_id=t.id
             LEFT JOIN acquisition_jobs j ON j.track_id=t.id
             WHERE t.id=$1 AND ut.user_id=$2 AND (t.source='cobalt' AND j.source_snapshot IS NOT NULL OR t.catalog_song_key LIKE 'plugin:%')",
        ).bind(id).bind(session.user_id).fetch_optional(&state.db))
            .await.map_err(|_| ())?.map_err(|_| ())?;
        row.map(|row| Ok(json!({
            "trackId": id, "stage": row.try_get::<String, _>("stage")?,
            "progress": row.try_get::<f32, _>("progress")?,
            "detail": row.try_get::<Option<String>, _>("detail")?,
            "error": row.try_get::<Option<String>, _>("error")?
        }))).transpose().map_err(|_: sqlx::Error| ())
    }, |_| error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE), AUTH).await {
        Ok(Some(status)) => Json(status).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "Import not found."),
        Err(response) => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis_read::tests::{isolated_database, state, uuid};
    use anyhow::ensure;
    use tower::ServiceExt;

    fn parsed(value: serde_json::Value) -> Option<SongContext> {
        serde_json::from_value::<Selector>(value)
            .ok()
            .and_then(|selector| context(&selector))
    }

    #[test]
    fn selectors_cannot_supply_metadata_or_arbitrary_urls() {
        let album = "MPREb_fixture01";
        let artist = "UC0000000000000000000000";
        assert!(matches!(
            parsed(json!({"query":"  bea   bad ","videoId":"fixture_001"})),
            Some(SongContext::Search(query)) if query == "bea bad"
        ));
        assert!(matches!(
            parsed(json!({"albumId":album,"videoId":"fixture_001"})),
            Some(SongContext::Album(id)) if id == album
        ));
        assert!(matches!(
            parsed(json!({"artistId":format!("MPLA{artist}"),"videoId":"fixture_001"})),
            Some(SongContext::Artist(_))
        ));
        for invalid in [
            json!({"query":"bea","videoId":"https://example.test/"}),
            json!({"query":"\nbea","videoId":"fixture_001"}),
            json!({"query":"bea","videoId":"fixture_001","title":"Invented title"}),
            json!({"videoId":"fixture_001"}),
            json!({"query":"bea","albumId":album,"videoId":"fixture_001"}),
            json!({"albumId":album,"artistId":artist,"videoId":"fixture_001"}),
            json!({"query":"bea","artistId":artist,"videoId":"fixture_001"}),
            json!({"albumId":"OLAK5uy_fixture","videoId":"fixture_001"}),
            json!({"albumId":format!("MPRE{}", "a".repeat(61)),"videoId":"fixture_001"}),
            json!({"artistId":"UC_short","videoId":"fixture_001"}),
            json!({"artistId":"UC00000000000000000000/.","videoId":"fixture_001"}),
            json!({"albumId":album}),
        ] {
            assert!(parsed(invalid.clone()).is_none(), "{invalid}");
        }
        assert!(serde_json::from_value::<AlbumSelector>(json!({"albumId":album})).is_ok());
        assert!(serde_json::from_value::<AlbumSelector>(
            json!({"albumId":album,"tracks":["fixture_001"]})
        )
        .is_err());
    }

    fn fixture_source(video_id: &str, title: &str) -> PinnedSong {
        PinnedSong::from_snapshot(&json!({
            "version":1,"provider":"ytmusic","video_id":video_id,
            "music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":120,
            "title":title,"artist":"Fixture Artist","album":"Fixture Album",
            "artist_ids":["UC0000000000000000000000"]
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn album_admission_is_per_track_and_idempotent() -> anyhow::Result<()> {
        let (scratch, _postgres, pool) = isolated_database().await?;
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'album@example.test','Fixture','unused','active')")
            .bind(uuid(1)).execute(&pool).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser')")
            .bind(hash("album-1")).bind(uuid(1)).execute(&pool).await?;
        // An unrelated library row already owns this video with different metadata.
        sqlx::query("INSERT INTO tracks(title,artist,youtube_video_id,source,stage) VALUES('Other','Other','fixture_003','cobalt','queued')")
            .execute(&pool).await?;
        let state = state(pool.clone(), &scratch.0);
        let session = PlaybackSession {
            user_id: uuid(1),
            hash: hash("album-1"),
        };
        let candidates = || {
            vec![
                AlbumCandidate {
                    video_id: "fixture_001".into(),
                    source: Some((
                        fixture_source("fixture_001", "One"),
                        Some("https://lh3.googleusercontent.com/album=w544".into()),
                    )),
                    explicit: None,
                },
                AlbumCandidate {
                    video_id: "fixture_002".into(),
                    source: None,
                    explicit: None,
                },
                AlbumCandidate {
                    video_id: "fixture_003".into(),
                    source: Some((fixture_source("fixture_003", "Three"), None)),
                    explicit: None,
                },
                AlbumCandidate {
                    video_id: "fixture_004".into(),
                    source: Some((fixture_source("fixture_004", "Four"), None)),
                    explicit: None,
                },
            ]
        };
        let summary = |results: &[AlbumTrackResult]| {
            results
                .iter()
                .map(|r| (r.video_id.clone(), r.track_id, r.stage.clone(), r.error))
                .collect::<Vec<_>>()
        };
        let first = admit_album(
            &state,
            &session,
            candidates(),
            tokio::time::Instant::now() + ALBUM_DEADLINE,
        )
        .await
        .map_err(|_| anyhow::anyhow!("album admission failed"))?;
        ensure!(first.len() == 4);
        ensure!(first[0].track_id.is_some() && first[0].stage.as_deref() == Some("queued"));
        ensure!(first[1].track_id.is_none() && first[1].error == Some(NOT_IMPORTABLE));
        ensure!(first[2].track_id.is_none() && first[2].error == Some(CONFLICT));
        ensure!(first[3].track_id.is_some() && first[3].error.is_none());
        let second = admit_album(
            &state,
            &session,
            candidates(),
            tokio::time::Instant::now() + ALBUM_DEADLINE,
        )
        .await
        .map_err(|_| anyhow::anyhow!("album re-admission failed"))?;
        ensure!(summary(&first) == summary(&second));
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tracks t JOIN acquisition_jobs j ON j.track_id=t.id
             WHERE t.youtube_video_id IN ('fixture_001','fixture_004') AND j.source_snapshot IS NOT NULL",
        )
        .fetch_one(&pool)
        .await?;
        ensure!(count == 2);
        let artwork: Option<String> =
            sqlx::query_scalar("SELECT artwork_url FROM tracks WHERE id=$1")
                .bind(first[0].track_id)
                .fetch_one(&pool)
                .await?;
        ensure!(artwork.as_deref() == Some("https://lh3.googleusercontent.com/album=w544"));
        pool.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn durable_source_admission_is_idempotent_and_member_status_is_private(
    ) -> anyhow::Result<()> {
        let (scratch, _postgres, pool) = isolated_database().await?;
        for id in 1..=3 {
            sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,$2,'Fixture','unused','active')")
                .bind(uuid(id)).bind(format!("cobalt-{id}@example.test")).execute(&pool).await?;
            sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser')")
                .bind(hash(&format!("cobalt-{id}"))).bind(uuid(id)).execute(&pool).await?;
        }
        let source = PinnedSong::from_snapshot(&json!({
            "version":1,"provider":"ytmusic","video_id":"fixture_001",
            "music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":120,
            "title":"Fixture Song","artist":"Fixture Artist","album":null,
            "artist_ids":["UC0000000000000000000000"]
        }))
        .unwrap();
        let cover = "https://lh3.googleusercontent.com/cover=w544-h544-l90-rj";
        let mut tx = pool.begin().await?;
        let first = admit(&mut tx, uuid(1), source.clone(), Some(cover.into()))
            .await
            .map_err(|_| anyhow::anyhow!("initial admission failed"))?;
        ensure!(first.needs_queue && first.stage == "queued");
        tx.commit().await?;
        let mut tx = pool.begin().await?;
        let second = admit(
            &mut tx,
            uuid(1),
            source.clone(),
            Some("https://i.ytimg.com/vi/fixture_001/hq.jpg".into()),
        )
        .await
        .map_err(|_| anyhow::anyhow!("idempotent admission failed"))?;
        ensure!(first.track_id == second.track_id && !second.needs_queue);
        tx.commit().await?;
        let track_id = first.track_id;
        let artwork = || {
            sqlx::query_scalar::<_, Option<String>>("SELECT artwork_url FROM tracks WHERE id=$1")
                .bind(track_id)
                .fetch_one(&pool)
        };
        ensure!(artwork().await?.as_deref() == Some(cover));
        sqlx::query("UPDATE tracks SET artwork_url='' WHERE id=$1")
            .bind(first.track_id)
            .execute(&pool)
            .await?;
        let mut tx = pool.begin().await?;
        admit(&mut tx, uuid(1), source.clone(), None)
            .await
            .map_err(|_| anyhow::anyhow!("admission without artwork failed"))?;
        tx.commit().await?;
        ensure!(artwork().await?.as_deref() == Some(""));
        let mut tx = pool.begin().await?;
        admit(&mut tx, uuid(1), source.clone(), Some(cover.into()))
            .await
            .map_err(|_| anyhow::anyhow!("artwork refill failed"))?;
        tx.commit().await?;
        ensure!(artwork().await?.as_deref() == Some(cover));
        // Another member picks the same video from a different page (album/artist context).
        let mut other_context = source.clone();
        other_context.title = "Different Title".into();
        other_context.album = Some("Fixture Album".into());
        for _ in 0..2 {
            let mut tx = pool.begin().await?;
            let linked = admit(&mut tx, uuid(3), other_context.clone(), None)
                .await
                .map_err(|_| anyhow::anyhow!("cross-context admission failed"))?;
            ensure!(linked.track_id == first.track_id && !linked.needs_queue);
            tx.commit().await?;
        }
        let links: i64 =
            sqlx::query_scalar("SELECT count(*) FROM user_tracks WHERE user_id=$1 AND track_id=$2")
                .bind(uuid(3))
                .bind(first.track_id)
                .fetch_one(&pool)
                .await?;
        ensure!(links == 1);
        let title: String = sqlx::query_scalar("SELECT title FROM tracks WHERE id=$1")
            .bind(first.track_id)
            .fetch_one(&pool)
            .await?;
        ensure!(title == "Fixture Song");
        sqlx::query("UPDATE tracks SET catalog_song_key=NULL WHERE id=$1")
            .bind(first.track_id)
            .execute(&pool)
            .await?;
        let mut tx = pool.begin().await?;
        ensure!(matches!(
            admit(&mut tx, uuid(1), source.clone(), None).await,
            Err(AdmissionError::Conflict)
        ));
        tx.rollback().await?;
        sqlx::query("UPDATE tracks SET catalog_song_key=$2 WHERE id=$1")
            .bind(first.track_id)
            .bind(source.catalog_key())
            .execute(&pool)
            .await?;
        let row = sqlx::query(
            "SELECT j.source_snapshot,t.catalog_song_key,t.mb_recording_id,t.mb_release_group_id,t.mb_artist_id
             FROM tracks t JOIN acquisition_jobs j ON j.track_id=t.id WHERE t.id=$1",
        ).bind(first.track_id).fetch_one(&pool).await?;
        ensure!(row.get::<serde_json::Value, _>("source_snapshot") == source.snapshot());
        ensure!(row.get::<String, _>("catalog_song_key") == source.catalog_key());
        for column in ["mb_recording_id", "mb_release_group_id", "mb_artist_id"] {
            ensure!(row.get::<Option<String>, _>(column).is_none());
        }
        let app = router(state(pool.clone(), &scratch.0));
        let uri = format!("/api/music/acquisition/cobalt/{}", first.track_id);
        for (token, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some("cobalt-1"), StatusCode::OK),
            (Some("cobalt-2"), StatusCode::NOT_FOUND),
            (Some("cobalt-3"), StatusCode::OK),
        ] {
            let mut request = Request::builder().uri(&uri);
            if let Some(token) = token {
                request = request.header(header::COOKIE, format!("mint_session={token}"));
            }
            let response = app.clone().oneshot(request.body(Body::empty())?).await?;
            ensure!(response.status() == expected);
            ensure!(
                response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .and_then(|header| header.to_str().ok())
                    == Some("private, no-store")
            );
            let bytes = to_bytes(response.into_body(), 8192).await?;
            let body: serde_json::Value = serde_json::from_slice(&bytes)?;
            if expected == StatusCode::OK {
                ensure!(body["stage"] == "queued" && body["trackId"] == first.track_id.to_string());
                ensure!(
                    !body.to_string().contains("source_snapshot")
                        && !body.to_string().contains("file_path")
                );
            }
        }
        // The jobs page lists songs from imports too.
        sqlx::query("UPDATE acquisition_jobs SET bulk=true WHERE track_id=$1")
            .bind(first.track_id)
            .execute(&pool)
            .await?;
        let overview: String = sqlx::query_scalar(crate::library_admin::OVERVIEW_SQL)
            .fetch_one(&pool)
            .await?;
        let overview: serde_json::Value = serde_json::from_str(&overview)?;
        ensure!(overview["active"][0]["trackId"] == first.track_id.to_string());
        // Playing it moves it ahead of the rest, for a member who has it.
        for (member, moved) in [(2, 0), (1, 1)] {
            let done = sqlx::query(PRIORITIZE)
                .bind(first.track_id)
                .bind(uuid(member))
                .execute(&pool)
                .await?;
            ensure!(done.rows_affected() == moved);
        }
        let bulk: bool = sqlx::query_scalar("SELECT bulk FROM acquisition_jobs WHERE track_id=$1")
            .bind(first.track_id)
            .fetch_one(&pool)
            .await?;
        ensure!(!bulk);
        // Members never see the stored reason, only whether Mint will try again.
        sqlx::query("UPDATE tracks SET stage='failed',error='Private reason' WHERE id=$1")
            .bind(first.track_id)
            .execute(&pool)
            .await?;
        sqlx::query(
            "UPDATE acquisition_jobs SET state='failed',retry_at=now()+interval '1 hour' WHERE track_id=$1",
        )
        .bind(first.track_id)
        .execute(&pool)
        .await?;
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&uri)
                    .header(header::COOKIE, "mint_session=cobalt-1")
                    .body(Body::empty())?,
            )
            .await?;
        let body = to_bytes(response.into_body(), 8192).await?;
        let body: serde_json::Value = serde_json::from_slice(&body)?;
        ensure!(body["error"] == "Couldn’t add this song yet. Mint will try again later.");
        sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
            .bind(uuid(1))
            .execute(&pool)
            .await?;
        let response = app
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::COOKIE, "mint_session=cobalt-1")
                    .body(Body::empty())?,
            )
            .await?;
        ensure!(response.status() == StatusCode::UNAUTHORIZED);
        pool.close().await;
        Ok(())
    }
}
