//! Browser restoration of a bounded list of playable track IDs.
use super::{
    browser_session, checked_playback_operation, error, media_type, music_state_routes,
    row_media_source, soon, unavailable, State, IO_TIMEOUT, TRACK_MEDIA_FIELDS,
};
use axum::{
    body::{to_bytes, Body},
    extract::{Request, State as AxumState},
    http::{header, StatusCode},
    response::Response,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::timeout,
};
use uuid::Uuid;

const BODY_LIMIT: usize = 2_000_000;
const MAX_IDS: usize = 10_000;
const MAX_FIELD_BYTES: i64 = 65_536;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;
static ITEM_SLOTS: Semaphore = Semaphore::const_new(4);

#[derive(Deserialize)]
struct Input {
    ids: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Item {
    id: Uuid,
    #[serde(rename = "type")]
    kind: &'static str,
    title: String,
    artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thumb: Option<String>,
    artist_id: String,
    album_id: String,
    duration: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    explicit: bool,
}

impl Item {
    pub(super) fn new(id: Uuid, title: String, artist: String, album: Option<String>, artwork: bool, duration_sec: i32, explicit: bool) -> Self {
        let album_json = serde_json::to_vec(&[artist.as_str(), album.as_deref().unwrap_or("")])
            .expect("strings serialize");
        Self {
            id,
            kind: "track",
            title,
            artist_id: format!("ar_{}", URL_SAFE_NO_PAD.encode(artist.as_bytes())),
            album_id: format!("al_{}", URL_SAFE_NO_PAD.encode(album_json)),
            artist,
            album,
            thumb: artwork.then(|| format!("/api/artwork/{id}")),
            duration: i64::from(duration_sec) * 1000,
            explicit,
        }
    }
}

#[derive(Debug)]
enum ItemsError {
    Missing,
    TooLarge,
    Unavailable,
    TimedOut,
}

fn items_error(e: ItemsError) -> Response {
    match e {
        ItemsError::Missing => error(
            StatusCode::CONFLICT,
            "Some songs are no longer available on this server",
        ),
        ItemsError::TooLarge => error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Resolved queue is too large.",
        ),
        ItemsError::Unavailable | ItemsError::TimedOut => unavailable(),
    }
}

struct ReadPermit {
    permit: Option<SemaphorePermit<'static>>,
    finished: Arc<AtomicBool>,
}

impl Drop for ReadPermit {
    fn drop(&mut self) {
        if !self.finished.load(Ordering::Acquire) {
            if let Some(permit) = self.permit.take() {
                // SQLx rolls back a dropped transaction asynchronously; retain
                // its slot until the server-side statement deadline has passed.
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(15)).await;
                    drop(permit);
                });
            }
        }
    }
}

pub(super) async fn browser_items(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    let message = "Approved membership required";
    let session = match browser_session(&state, request.headers(), message).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let origin = origins.next().and_then(|value| value.to_str().ok());
    if origins.next().is_some()
        || !origin.is_some_and(|origin| {
            state
                .browser_origins
                .iter()
                .any(|allowed| allowed == origin)
        })
    {
        return error(StatusCode::FORBIDDEN, "Invalid request origin");
    }
    if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|length| length > BODY_LIMIT as u64)
    {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "Queue too large");
    }
    let Some(permit) = soon(ITEM_SLOTS.acquire()).await else {
        return unavailable();
    };
    let body = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => {
            return error(
                StatusCode::BAD_REQUEST,
                "Invalid JSON or queue exceeds its 2 MB limit",
            )
        }
        Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "Request body timed out."),
    };
    let value: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => {
            return error(
                StatusCode::BAD_REQUEST,
                "Invalid JSON or queue exceeds its 2 MB limit",
            )
        }
    };
    let input: Input = match serde_json::from_value(value) {
        Ok(input) => input,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid track queue"),
    };
    if input.ids.is_empty() || input.ids.len() > MAX_IDS {
        return error(StatusCode::BAD_REQUEST, "Invalid track queue");
    }
    let Some(ids) = input
        .ids
        .iter()
        .map(|id| music_state_routes::uuid(id))
        .collect::<Option<Vec<_>>>()
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid track queue");
    };
    if input
        .ids
        .iter()
        .zip(&ids)
        .any(|(input, id)| input != &id.hyphenated().to_string())
    {
        return items_error(ItemsError::Missing);
    }
    let finished = Arc::new(AtomicBool::new(false));
    let _permit = ReadPermit {
        permit: Some(permit),
        finished: finished.clone(),
    };
    let operation = async {
        let result = resolve(&state, session.user_id, &ids).await;
        if !matches!(result, Err(ItemsError::TimedOut)) {
            finished.store(true, Ordering::Release);
        }
        result
    };
    match checked_playback_operation(&state, &session, operation, items_error, message).await {
        Ok(json) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json))
            .expect("valid items response"),
        Err(response) => response,
    }
}

/// These songs as a player takes them, for a member Mint already knows. None of them is missing.
pub(super) async fn items(state: &State, user: Uuid, ids: &[Uuid]) -> Option<Vec<serde_json::Value>> {
    let json = resolve(state, user, ids).await.ok()?;
    match serde_json::from_slice::<serde_json::Value>(&json).ok()?["items"].take() {
        serde_json::Value::Array(items) => Some(items),
        _ => None,
    }
}

async fn resolve(state: &State, user: Uuid, ids: &[Uuid]) -> Result<Vec<u8>, ItemsError> {
    let root = state
        .music_dir
        .to_str()
        .filter(|_| state.music_dir.is_absolute())
        .ok_or(ItemsError::Unavailable)?
        .trim_end_matches('/');
    timeout(Duration::from_secs(15), async {
        let mut tx = timeout(IO_TIMEOUT, state.db.begin())
            .await
            .map_err(|_| ItemsError::Unavailable)?
            .map_err(|_| ItemsError::Unavailable)?;
        sqlx::query("SET LOCAL statement_timeout = '12s'")
            .execute(&mut *tx)
            .await
            .map_err(|_| ItemsError::Unavailable)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(|_| ItemsError::Unavailable)?;
        let mut counts = HashMap::<Uuid, usize>::new();
        for id in ids {
            *counts.entry(*id).or_default() += 1;
        }
        let unique: Vec<Uuid> = counts.keys().copied().collect();
        let predicate = "$1::text IS NOT NULL AND t.stage IN ('ready','analyzing') AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL)";
        let size_sql = format!(
            r#"SELECT t.id,octet_length(t.title) AS title_size,
            octet_length(t.artist) AS artist_size,coalesce(octet_length(t.album),0) AS album_size
            FROM tracks t WHERE t.id=ANY($2) AND ({}) AND ({})"#,
            predicate, super::local_track::upload_access("$3")
        );
        let mut sizes = sqlx::query(&size_sql)
            .bind(root)
            .bind(&unique)
            .bind(user)
            .fetch(&mut *tx);
        let mut found = 0;
        let mut raw_size = 0usize;
        let mut oversized = false;
        while let Some(row) = sizes
            .try_next()
            .await
            .map_err(|_| ItemsError::Unavailable)?
        {
            found += 1;
            let id: Uuid = row.try_get("id").map_err(|_| ItemsError::Unavailable)?;
            let lengths = ["title_size", "artist_size", "album_size"].map(|name| {
                row.try_get::<i32, _>(name)
                    .map_err(|_| ItemsError::Unavailable)
            });
            let [title, artist, album] = lengths;
            let lengths = [title?, artist?, album?];
            if lengths
                .iter()
                .any(|length| i64::from(*length) > MAX_FIELD_BYTES)
            {
                oversized = true;
            }
            let bytes = lengths.into_iter().try_fold(0usize, |total, length| {
                total.checked_add(usize::try_from(length).ok()?)
            });
            raw_size = bytes
                .and_then(|n| n.checked_mul(*counts.get(&id)?))
                .and_then(|n| raw_size.checked_add(n))
                .unwrap_or(MAX_OUTPUT + 1);
            oversized |= raw_size > MAX_OUTPUT;
        }
        drop(sizes);
        if found != unique.len() {
            return Err(ItemsError::Missing);
        }
        let sql = format!(
            r#"SELECT t.id,
            CASE WHEN NOT $4 AND octet_length(t.title) <= $3 THEN t.title END AS title,
            CASE WHEN NOT $4 AND octet_length(t.artist) <= $3 THEN t.artist END AS artist,
            CASE WHEN NOT $4 AND octet_length(t.album) <= $3 THEN t.album END AS album,
            coalesce(octet_length(t.album),0) > $3 AS album_too_large,
            {TRACK_MEDIA_FIELDS},
            coalesce(t.duration_sec,t.existing_duration_sec,0) AS duration,
            (coalesce(t.existing_library_key,'') <> '' OR coalesce(t.artwork_url,'') <> '' OR
             coalesce(t.youtube_video_id,'') <> '' OR coalesce(t.mb_release_group_id,'') <> '') AS has_artwork,coalesce(t.explicit,false) AS explicit
            FROM tracks t WHERE t.id=ANY($2) AND ({}) AND ({})"#,
            predicate, super::local_track::upload_access("$5")
        );
        let mut rows = sqlx::query(&sql)
            .bind(root)
            .bind(&unique)
            .bind(MAX_FIELD_BYTES)
            .bind(oversized)
            .bind(user)
            .fetch(&mut *tx);
        let mut items = HashMap::with_capacity(unique.len());
        let mut output_size = b"{\"items\":[]}".len() + ids.len().saturating_sub(1);
        let mut seen = 0;
        let mut too_large = oversized;
        let mut invalid_source = false;
        while let Some(row) = rows.try_next().await.map_err(|_| ItemsError::Unavailable)? {
            seen += 1;
            let id: Uuid = row.try_get("id").map_err(|_| ItemsError::Unavailable)?;
            let source = row_media_source(state, &row);
            if !source
                .as_ref()
                .is_ok_and(|(_, id)| media_type(id).is_some())
            {
                invalid_source = true;
                continue;
            }
            if invalid_source || too_large {
                continue;
            }
            let title: Option<String> =
                row.try_get("title").map_err(|_| ItemsError::Unavailable)?;
            let artist: Option<String> =
                row.try_get("artist").map_err(|_| ItemsError::Unavailable)?;
            let album: Option<String> =
                row.try_get("album").map_err(|_| ItemsError::Unavailable)?;
            let album_too_large: bool = row
                .try_get("album_too_large")
                .map_err(|_| ItemsError::Unavailable)?;
            if title.is_none() || artist.is_none() || album_too_large {
                too_large = true;
                continue;
            }
            let title = title.ok_or(ItemsError::Unavailable)?;
            let artist = artist.ok_or(ItemsError::Unavailable)?;
            let has_artwork = row.try_get("has_artwork").map_err(|_| ItemsError::Unavailable)?;
            let duration = row.try_get("duration").map_err(|_| ItemsError::Unavailable)?;
            let explicit = row.try_get("explicit").map_err(|_| ItemsError::Unavailable)?;
            let item = Item::new(id, title, artist, album, has_artwork, duration, explicit);
            let bytes = serde_json::to_vec(&item).map_err(|_| ItemsError::Unavailable)?;
            let next_size = bytes
                .len()
                .checked_mul(*counts.get(&id).ok_or(ItemsError::Unavailable)?)
                .and_then(|n| output_size.checked_add(n))
                .filter(|n| *n <= MAX_OUTPUT);
            let Some(next_size) = next_size else {
                too_large = true;
                continue;
            };
            output_size = next_size;
            items.insert(id, bytes);
        }
        drop(rows);
        if seen != unique.len() || invalid_source {
            return Err(ItemsError::Missing);
        }
        if too_large {
            return Err(ItemsError::TooLarge);
        }
        tx.commit().await.map_err(|_| ItemsError::Unavailable)?;
        let mut result = Vec::with_capacity(output_size);
        result.extend_from_slice(b"{\"items\":[");
        for (index, id) in ids.iter().enumerate() {
            if index > 0 {
                result.push(b',');
            }
            result.extend_from_slice(items.get(id).ok_or(ItemsError::Missing)?);
        }
        result.extend_from_slice(b"]}");
        Ok(result)
    })
    .await
    .map_err(|_| ItemsError::TimedOut)?
}
