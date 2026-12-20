//! What administrators can do to songs: pick the right version of one, from its menu or a report,
//! and remove songs, albums or everything nobody uses.
use super::{browser_catalog_search as catalog, library_admin::admin, *};
use mint_pipeline_index::acquisition::{
    import_resolution::{versions, Version},
    pick_version_in, preview, valid_video_id, Downloader, Picked, DownloadError,
};
use serde_json::{json, Value};
use sqlx::Row;
use std::sync::OnceLock;

/// Finding versions asks the catalog twice.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(25);
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(90);
const NO_ANSWER: &str = "Other versions can’t be looked up right now. Try again in a moment.";
/// Each holds one whole song in memory.
static PREVIEWS: Semaphore = Semaphore::const_new(2);
static DOWNLOADER: OnceLock<Downloader> = OnceLock::new();

/// Lets administrators hear a version before picking it. Without this, they pick by name.
pub fn allow_previews(downloader: Downloader) {
    let _ = DOWNLOADER.set(downloader);
}

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route("/api/admin/songs/{id}/versions", get(list_versions).post(pick_version))
        .route("/api/admin/songs/preview/{video}", get(hear))
        .route("/api/admin/songs/removal", get(usage).post(remove))
        .layer(middleware::from_fn(browser_utilities::browser_transport))
}

struct Song {
    title: String,
    artist: String,
    video_id: Option<String>,
    /// Mint downloaded it, so it can download another one instead.
    ours: bool,
    stage: String,
    pending: bool,
    error: Option<String>,
}

async fn song(state: &State, id: &str) -> Result<(Uuid, Song), Response> {
    let id = music_state_routes::uuid(id)
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "Invalid song"))?;
    let found = timeout(
        IO_TIMEOUT,
        sqlx::query(
            "SELECT t.title,t.artist,t.youtube_video_id AS video_id,t.stage::text AS stage,
                    coalesce(t.source='cobalt' AND t.existing_file_path IS NULL AND t.youtube_video_id IS NOT NULL,false) AS ours,
                    coalesce(j.swap_source IS NOT NULL AND j.swap_error IS NULL,false) AS pending,j.swap_error AS error
             FROM tracks t LEFT JOIN acquisition_jobs j ON j.track_id=t.id
             WHERE t.id=$1 AND t.source IS DISTINCT FROM 'upload'",
        )
        .bind(id)
        .fetch_optional(&state.db),
    )
    .await;
    match found {
        Ok(Ok(Some(row))) => Ok((
            id,
            Song {
                title: row.get("title"),
                artist: row.get("artist"),
                video_id: row.get("video_id"),
                ours: row.get("ours"),
                stage: row.get("stage"),
                pending: row.get("pending"),
                error: row.get("error"),
            },
        )),
        Ok(Ok(None)) => Err(error(StatusCode::NOT_FOUND, "That song is no longer in Mint.")),
        _ => Err(unavailable()),
    }
}

/// Every other version the catalog knows; the one this song has is left out.
async fn search(song: &Song) -> Result<Vec<Version>, Response> {
    let failed = || error(StatusCode::BAD_GATEWAY, NO_ANSWER);
    if !song.ours {
        return Err(error(
            StatusCode::CONFLICT,
            "This song plays from your own music folder. Replace the file there.",
        ));
    }
    let origin = catalog::catalog_origin().ok_or_else(failed)?;
    let _slot = catalog::acquire_slot().await.ok_or_else(failed)?;
    let found = timeout(SEARCH_TIMEOUT, versions(origin.as_str(), &song.title, &song.artist))
        .await
        .ok()
        .flatten()
        .ok_or_else(failed)?;
    Ok(found
        .into_iter()
        .filter(|version| Some(&version.source.video_id) != song.video_id.as_ref())
        .collect())
}

async fn list_versions(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = admin(&state, &headers).await {
        return response;
    }
    let (id, song) = match song(&state, &id).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    let mut view = json!({
        "title": song.title, "artist": song.artist, "error": song.error,
        "pending": song.pending || (song.ours && !matches!(song.stage.as_str(), "ready" | "failed")),
        "ready": song.stage == "ready", "previews": DOWNLOADER.get().is_some(),
    });
    // Asked every few seconds while a picked version is on its way.
    if query.as_deref() == Some("status") {
        return Json(view).into_response();
    }
    let found = match search(&song).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    let ids: Vec<&str> = found.iter().map(|version| version.source.video_id.as_str()).collect();
    let taken = sqlx::query_scalar::<_, String>(
        "SELECT video FROM unnest($2::text[]) video WHERE EXISTS(SELECT 1 FROM tracks t
           WHERE t.id<>$1 AND (t.youtube_video_id=video OR t.blocked_video_ids @> ARRAY[video]))",
    )
    .bind(id)
    .bind(&ids)
    .fetch_all(&state.db);
    let Ok(Ok(taken)) = timeout(IO_TIMEOUT, taken).await else {
        return unavailable();
    };
    view["versions"] = found
        .iter()
        .map(|Version { source, thumbnail_url, explicit }| {
            json!({
                "videoId": source.video_id, "title": source.title, "artist": source.artist,
                "album": source.album, "durationSec": source.duration, "explicit": explicit,
                "artworkUrl": thumbnail_url, "inMint": taken.contains(&source.video_id),
            })
        })
        .collect::<Vec<Value>>()
        .into();
    Json(view).into_response()
}

async fn pick_version(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = match admin(&state, request.headers()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let input = match library_admin::json_input(&state, request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let Some(wanted) = input["videoId"].as_str().filter(|id| valid_video_id(id)) else {
        return error(StatusCode::BAD_REQUEST, "Choose a version");
    };
    let (id, song) = match song(&state, &id).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    // Only what the catalog says right now counts, never what the browser sent.
    let found = match search(&song).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    let Some(version) = found.into_iter().find(|version| version.source.video_id == wanted) else {
        return error(StatusCode::CONFLICT, "That version is no longer offered. Look again.");
    };
    let picked = async {
        let mut tx = state.db.begin().await?;
        let picked = pick_version_in(
            &mut tx,
            &id.to_string(),
            &session.user_id.to_string(),
            &version.source,
            version.thumbnail_url.as_deref(),
        )
        .await?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(picked)
    };
    match timeout(Duration::from_secs(10), picked).await {
        Ok(Ok(Picked::Coming)) => Json(json!({"pending": true})).into_response(),
        Ok(Ok(Picked::Taken)) => error(
            StatusCode::CONFLICT,
            "That version is already in Mint as its own song.",
        ),
        Ok(Ok(Picked::Unavailable)) => error(
            StatusCode::CONFLICT,
            "This song is still downloading. Try again when it’s done.",
        ),
        _ => unavailable(),
    }
}

async fn hear(
    AxumState(state): AxumState<State>,
    Path(video): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = admin(&state, &headers).await {
        return response;
    }
    let (Some(downloader), true) = (DOWNLOADER.get(), valid_video_id(&video)) else {
        return error(StatusCode::NOT_FOUND, "This version can’t be played here.");
    };
    let heard = timeout(PREVIEW_TIMEOUT, async {
        let _slot = PREVIEWS.acquire().await.ok();
        preview(downloader, &video).await
    });
    match heard.await {
        Ok(Ok((audio, content_type))) => {
            ([(header::CONTENT_TYPE, content_type)], audio).into_response()
        }
        Ok(Err(DownloadError::AgeRestricted | DownloadError::Unavailable | DownloadError::Unplayable)) => {
            error(StatusCode::BAD_GATEWAY, "This version can’t be played. Try another one.")
        }
        _ => error(StatusCode::BAD_GATEWAY, "This version didn’t load. Try again."),
    }
}

/// Songs per request, so nobody waits behind one long change. The browser asks until none are left.
const REMOVE_AT_ONCE: i64 = 500;
/// The audio folder is Mint's own for these. Music folders and personal uploads are never touched.
const REMOVABLE: &str = "t.existing_file_path IS NULL AND t.source IS DISTINCT FROM 'upload'";
/// Nobody played, liked, saved or queued it in its first month here.
const UNUSED: &str = "t.stage IN ('ready','failed') AND greatest(t.created_at,t.ready_at)<now()-interval '30 days'
    AND NOT EXISTS(SELECT 1 FROM music_history x WHERE x.track_id=t.id)
    AND NOT EXISTS(SELECT 1 FROM music_likes x WHERE x.track_id=t.id)
    AND NOT EXISTS(SELECT 1 FROM music_entries x WHERE x.track_id=t.id)
    AND NOT EXISTS(SELECT 1 FROM playlist_tracks x WHERE x.track_id=t.id)
    AND NOT EXISTS(SELECT 1 FROM playback_queue_entries x WHERE x.track_id=t.id)
    AND NOT EXISTS(SELECT 1 FROM jam_queue x WHERE x.track_id=t.id)
    AND NOT EXISTS(SELECT 1 FROM blend_tracks x WHERE x.track_id=t.id)
    AND NOT EXISTS(SELECT 1 FROM user_tracks x WHERE x.track_id=t.id AND x.origin='youtube')
    AND NOT EXISTS(SELECT 1 FROM music_saved_albums x WHERE lower(x.title)=lower(t.album)
                   AND starts_with(lower(t.artist),lower(x.artist)))";

/// Which songs: one, the library album with this id, or the unused ones.
enum Target {
    Song(Uuid),
    Album(String, String),
    Unused,
}

impl Target {
    fn read(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        if let Some(song) = get("song") {
            return music_state_routes::uuid(&song).map(Self::Song);
        }
        if let Some(album) = get("album") {
            return match super::catalog::scope("album", Some(&album))? {
                (Some(artist), Some(title)) => Some(Self::Album(artist, title)),
                _ => None,
            };
        }
        (get("unused")? == "true").then_some(Self::Unused)
    }

    /// Matches tracks `t`; `$1` and `$2` are [`Self::binds`].
    fn condition(&self) -> String {
        match self {
            Self::Song(_) => "t.id=$1::uuid AND $2::text IS NULL".into(),
            Self::Album(..) => format!(
                "t.album=$2 AND {}={}",
                playback_queue::album_artist("t.artist"),
                playback_queue::album_artist("$1::text")
            ),
            Self::Unused => format!("$1::text IS NULL AND $2::text IS NULL AND {UNUSED}"),
        }
    }

    fn binds(&self) -> (Option<String>, Option<&str>) {
        match self {
            Self::Song(id) => (Some(id.to_string()), None),
            Self::Album(artist, title) => (Some(artist.clone()), Some(title)),
            Self::Unused => (None, None),
        }
    }
}

/// What would go, and who would miss it.
async fn usage(
    AxumState(state): AxumState<State>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = admin(&state, &headers).await {
        return response;
    }
    let query: Vec<(String, String)> =
        url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()).into_owned().collect();
    let Some(target) = Target::read(|key| {
        query.iter().find(|(name, _)| name == key).map(|(_, value)| value.clone())
    }) else {
        return error(StatusCode::BAD_REQUEST, "Choose what to remove");
    };
    let (first, second) = target.binds();
    let sql = format!(
        "WITH picked AS MATERIALIZED (SELECT t.id,t.bytes,({REMOVABLE}) AS ours FROM tracks t WHERE {}),
              gone AS (SELECT id,bytes FROM picked WHERE ours)
         SELECT (SELECT count(*) FROM gone) AS songs,
                (SELECT coalesce(sum(bytes),0)::bigint FROM gone) AS bytes,
                (SELECT count(*) FROM picked WHERE NOT ours) AS kept,
                (SELECT count(DISTINCT l.user_id) FROM music_likes l JOIN gone g ON g.id=l.track_id) AS likes,
                (SELECT count(DISTINCT e.collection_id) FROM music_entries e JOIN gone g ON g.id=e.track_id) AS playlists,
                (SELECT count(DISTINCT h.user_id) FROM music_history h JOIN gone g ON g.id=h.track_id) AS listeners",
        target.condition()
    );
    let found = sqlx::query(&sql).bind(first).bind(second).fetch_one(&state.db);
    match timeout(SEARCH_TIMEOUT, found).await {
        Ok(Ok(row)) => {
            let count = |name: &str| row.get::<i64, _>(name);
            Json(json!({
                "songs": count("songs"), "bytes": count("bytes"), "kept": count("kept"),
                "likes": count("likes"), "playlists": count("playlists"), "listeners": count("listeners"),
            }))
            .into_response()
        }
        _ => unavailable(),
    }
}

async fn remove(AxumState(state): AxumState<State>, request: Request) -> Response {
    if let Err(response) = admin(&state, request.headers()).await {
        return response;
    }
    let input = match library_admin::json_input(&state, request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let Some(target) = Target::read(|key| match &input[key] {
        Value::String(text) => Some(text.clone()),
        Value::Bool(true) => Some("true".into()),
        _ => None,
    }) else {
        return error(StatusCode::BAD_REQUEST, "Choose what to remove");
    };
    let Ok(Ok((songs, files))) =
        timeout(Duration::from_secs(60), remove_songs(&state.db, &target)).await
    else {
        return unavailable();
    };
    remove_files(&state, files).await;
    Json(json!({"removed": songs, "more": songs as i64 == REMOVE_AT_ONCE})).into_response()
}

/// Only what is inside Mint's own folder, as a full reset does.
pub(super) async fn remove_files(state: &State, files: Vec<String>) {
    let root = state.acquired_dir.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let Some(root) = root.and_then(|dir| std::fs::canonicalize(dir).ok()) else {
            return;
        };
        for file in files {
            if let Some(real) = std::fs::canonicalize(file).ok().filter(|real| real.starts_with(&root)) {
                let _ = std::fs::remove_file(real);
            }
        }
    })
    .await;
}

/// Takes up to [`REMOVE_AT_ONCE`] songs out of likes, playlists and queues too. Returns how many,
/// and the files they leave behind.
async fn remove_songs(db: &PgPool, target: &Target) -> sqlx::Result<(usize, Vec<String>)> {
    let (first, second) = target.binds();
    let condition = target.condition();
    let mut tx = db.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='10s'").execute(&mut *tx).await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT t.id FROM tracks t WHERE ({condition}) AND {REMOVABLE} ORDER BY t.id LIMIT $3 FOR UPDATE OF t"
    ))
    .bind(&first)
    .bind(second)
    .bind(REMOVE_AT_ONCE)
    .fetch_all(&mut *tx)
    .await?;
    let queues: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM playback_queues WHERE id IN (SELECT queue_id FROM playback_queue_entries WHERE track_id=ANY($1))
         ORDER BY id FOR UPDATE",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    // Asked again now that the songs are held: somebody may have liked one a moment ago.
    let removed: Vec<(Option<String>, Option<String>)> = sqlx::query_as(&format!(
        "DELETE FROM tracks t WHERE t.id=ANY($3) AND ({condition})
         RETURNING t.file_path,(SELECT v.file_path FROM music_videos v WHERE v.track_id=t.id)"
    ))
    .bind(&first)
    .bind(second)
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    // Listening queues are numbered without gaps. Their revision stays: edits name entries, so
    // whoever is listening carries on.
    sqlx::query(
        "UPDATE playback_queue_entries e SET position=o.position FROM (
           SELECT id,(row_number() OVER (PARTITION BY queue_id ORDER BY position,id)-1)::int AS position
           FROM playback_queue_entries WHERE queue_id=ANY($1)) o
         WHERE e.id=o.id AND e.position<>o.position",
    )
    .bind(&queues)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE playback_queues q SET total=(SELECT count(*) FROM playback_queue_entries e WHERE e.queue_id=q.id) WHERE id=ANY($1)",
    )
    .bind(&queues)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let songs = removed.len();
    Ok((songs, removed.into_iter().flat_map(|(song, video)| [song, video]).flatten().collect()))
}
