use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{mirror_snapshot, AppState};

const MAX_TRACKS: usize = 200;
const MAX_RESPONSE_BYTES: usize = 1_000_000;

#[derive(Clone)]
struct Gate {
    token: Arc<Vec<u8>>,
    calls: Arc<Mutex<VecDeque<Instant>>>,
}

pub(crate) fn router(token: String) -> Router<AppState> {
    let gate = Gate {
        token: Arc::new(format!("Bearer {token}").into_bytes()),
        calls: Arc::new(Mutex::new(VecDeque::new())),
    };
    Router::new()
        .route("/v1/albums/hydrate", post(hydrate))
        .layer(DefaultBodyLimit::max(4096))
        .route_layer(middleware::from_fn_with_state(gate, guard))
}

fn error(status: StatusCode, detail: &'static str) -> Response {
    (status, Json(serde_json::json!({ "detail": detail }))).into_response()
}

async fn guard(State(gate): State<Gate>, request: Request, next: Next) -> Response {
    let mut headers = request.headers().get_all(header::AUTHORIZATION).iter();
    if !matches!((headers.next(), headers.next()), (Some(value), None) if bool::from(value.as_bytes().ct_eq(gate.token.as_slice())))
    {
        return error(StatusCode::UNAUTHORIZED, "Invalid demand token");
    }
    let mut calls = gate.calls.lock().await;
    let now = Instant::now();
    while calls
        .front()
        .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60))
    {
        calls.pop_front();
    }
    if calls.len() >= 240 {
        let mut response = error(
            StatusCode::TOO_MANY_REQUESTS,
            "Hydration rate limit reached",
        );
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
        return response;
    }
    calls.push_back(now);
    drop(calls);
    next.run(request).await
}

#[derive(Deserialize)]
struct HydrateRequest {
    keys: Vec<String>,
    #[serde(default)]
    wait_ms: u32,
    limit: Option<usize>,
    generation: Option<String>,
    offset: Option<usize>,
}

#[derive(Serialize)]
struct Track {
    key: String,
    source: &'static str,
    provider_id: String,
    title: String,
    artist: String,
    album: String,
    url: String,
    disc: Option<i32>,
    position: Option<i32>,
    duration_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    medium_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    medium_occurrence_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    track_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_data_track: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_pregap: Option<bool>,
    track_artist_id: Option<Uuid>,
    track_artist_identity_status: &'static str,
}

#[derive(Serialize)]
struct Album {
    key: String,
    source: &'static str,
    title: String,
    artist: String,
    url: String,
    expected: Option<i32>,
    observed: usize,
    status: &'static str,
    tracks: Vec<Track>,
    tracks_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    replication_sequence: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    occurrence_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    offset: Option<usize>,
    next_offset: Option<usize>,
    release_title: Option<String>,
    release_artist_id: Option<Uuid>,
    artist_identity_status: &'static str,
}

fn valid_key(key: &str, kind: &str) -> bool {
    let Some(id) = key.strip_prefix(&format!("musicbrainz:global:{kind}:")) else {
        return false;
    };
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}

async fn hydrate(
    State(state): State<AppState>,
    body: Result<Json<HydrateRequest>, JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid request");
    };
    if !(1..=4).contains(&body.keys.len())
        || body.wait_ms > 5000
        || !matches!(body.limit.unwrap_or(32), 1..=32)
        || body.keys.iter().any(|key| {
            key.is_empty()
                || key.chars().count() > 150
                || key
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '/' | '?' | '#'))
        })
    {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid request");
    }
    let continuation = match (body.generation, body.offset) {
        (None, None) => None,
        (Some(generation), Some(offset))
            if body.keys.len() == 1
                && offset < mirror_snapshot::MAX_TRACKS
                && generation.len() == 64
                && generation
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
        {
            Some((generation, offset))
        }
        _ => return error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid continuation"),
    };
    // Unsupported sources are unavailable, not missing: clients must not mistake
    // an unimplemented provider for an authoritative empty catalog.
    if body.keys.iter().any(|key| !valid_key(key, "album")) {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Album source unavailable");
    }
    let Ok(_permit) = state.search_slots.clone().try_acquire_owned() else {
        let mut response = error(StatusCode::SERVICE_UNAVAILABLE, "Catalog capacity reached");
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return response;
    };
    let Some(pool) = state.database else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Metadata database unavailable",
        );
    };
    match read(&pool, body.keys, body.limit.unwrap_or(32), continuation).await {
        Ok(ReadResult::Page(result)) => match serde_json::to_vec(&result) {
            Ok(bytes) if bytes.len() <= MAX_RESPONSE_BYTES => (
                [
                    ("content-type", "application/json"),
                    ("x-catalog-hydration", "snapshot"),
                ],
                bytes,
            )
                .into_response(),
            _ => error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Metadata response unavailable",
            ),
        },
        Ok(ReadResult::Changed) => error(
            StatusCode::CONFLICT,
            "Occurrence snapshot changed or is no longer available; restart",
        ),
        Ok(ReadResult::InvalidOffset) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid continuation offset",
        ),
        Err(()) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Metadata database unavailable",
        ),
    }
}

#[derive(Serialize)]
struct ResultBody {
    albums: Vec<Album>,
    missing: Vec<String>,
}

enum ReadResult {
    Page(ResultBody),
    Changed,
    InvalidOffset,
}

async fn read(
    pool: &PgPool,
    keys: Vec<String>,
    limit: usize,
    continuation: Option<(String, usize)>,
) -> Result<ReadResult, ()> {
    let mut tx = pool.begin().await.map_err(|_| ())?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(|_| ())?;
    sqlx::query("SET LOCAL statement_timeout = '5000ms'")
        .execute(&mut *tx)
        .await
        .map_err(|_| ())?;
    // A partially installed schema must not look like a missing snapshot.
    let tables: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM unnest(ARRAY[
           'catalog_rs_mirror_generations','catalog_rs_mirror_media',
           'catalog_rs_mirror_occurrences','catalog_rs_mirror_current'
           ]) name WHERE to_regclass(name) IS NOT NULL"#,
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| ())?;
    if tables != 0 && tables != 4 {
        return Err(());
    }
    let mut result = ResultBody {
        albums: Vec::new(),
        missing: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    for key in keys {
        if !seen.insert(key.clone()) {
            continue;
        }
        let album = sqlx::query(
            r#"SELECT title,artist,url FROM entities WHERE key=$1 AND source='musicbrainz'
               AND origin='musicbrainz' AND country='global' AND kind='album'
               AND provider_id=substring($1 from 26)
               AND octet_length(title)<=2000 AND octet_length(artist)<=2000 AND octet_length(url)<=200"#,
        ).bind(&key).fetch_optional(&mut *tx).await.map_err(|_| ())?;
        let Some(album) = album else {
            if continuation.is_some() {
                return Ok(ReadResult::Changed);
            }
            // A present but inconsistent key is not an authoritative absence.
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM entities WHERE key=$1)")
                    .bind(&key)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|_| ())?;
            if exists {
                return Err(());
            }
            result.missing.push(key);
            continue;
        };
        let title: String = album.try_get("title").map_err(|_| ())?;
        let artist: String = album.try_get("artist").map_err(|_| ())?;
        if title.encode_utf16().count() > 500 || artist.encode_utf16().count() > 500 {
            return Err(());
        }
        let album_url: String = album.try_get("url").map_err(|_| ())?;
        if tables == 4 {
            let group = Uuid::parse_str(key.strip_prefix("musicbrainz:global:album:").ok_or(())?)
                .map_err(|_| ())?;
            if let Some(snapshot) = mirror_snapshot::read_in_transaction(&mut tx, group)
                .await
                .map_err(|_| ())?
            {
                let generation = mirror_snapshot::generation_fingerprint(&snapshot);
                let offset = continuation.as_ref().map_or(0, |(_, offset)| *offset);
                if continuation
                    .as_ref()
                    .is_some_and(|(expected, _)| *expected != generation)
                {
                    return Ok(ReadResult::Changed);
                }
                let release = &snapshot.release;
                let occurrences: Vec<_> = release
                    .media()
                    .iter()
                    .flat_map(|medium| medium.tracks.iter().map(move |track| (medium, track)))
                    .collect();
                if offset >= occurrences.len() {
                    return Ok(ReadResult::InvalidOffset);
                }
                let end = (offset + limit).min(occurrences.len());
                let ids: Vec<Uuid> = occurrences.iter().map(|(_, t)| t.recording_id).collect();
                let titles: Vec<&str> = occurrences.iter().map(|(_, t)| t.title.as_str()).collect();
                let resolved: i64 = sqlx::query_scalar(
                    r#"SELECT count(*) FROM unnest($1::uuid[],$2::text[]) AS r(id,title)
                       JOIN entities e ON e.key COLLATE "C"=
                           ('musicbrainz:global:song:'||r.id::text) COLLATE "C"
                       WHERE e.source COLLATE "C"='musicbrainz'
                         AND e.origin COLLATE "C"='musicbrainz'
                         AND e.country COLLATE "C"='global' AND e.kind COLLATE "C"='song'
                         AND e.provider_id COLLATE "C"=r.id::text COLLATE "C"
                         AND e.url COLLATE "C"=('https://musicbrainz.org/recording/'||r.id::text) COLLATE "C"
                         AND e.title COLLATE "C"=r.title COLLATE "C"
                         AND octet_length(e.title)<=1000 AND octet_length(e.artist)<=1000
                         AND octet_length(e.album)<=1000 AND cardinality(e.genres)<=50
                         AND e.title ~ '[A-Za-z0-9]' AND e.artist ~ '[A-Za-z0-9]'
                         AND NOT EXISTS (SELECT 1 FROM unnest(e.genres) genre WHERE char_length(genre)>100)"#,
                )
                .bind(&ids)
                .bind(&titles)
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| ())?;
                let mut unique_ids = std::collections::HashSet::new();
                let mut unique_titles = std::collections::HashSet::new();
                let mut compatible =
                    occurrences.len() <= 60 && resolved == occurrences.len() as i64;
                let mut tracks = Vec::with_capacity(end - offset);
                for (index, (medium, track)) in occurrences.iter().enumerate() {
                    if track.title.encode_utf16().count() > 500
                        || track.artist_credit.encode_utf16().count() > 500
                    {
                        return Err(());
                    }
                    // Existing consumers key and deduplicate recordings and normalized
                    // titles, accept positive positions only and cap album expansion.
                    let simple_title = !track.title.is_empty()
                        && track
                            .title
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b' ')
                        && !track.title.split_ascii_whitespace().any(|word| {
                            ["feat", "ft", "featuring", "with"]
                                .iter()
                                .any(|credit| word.eq_ignore_ascii_case(credit))
                        });
                    let normalized = track
                        .title
                        .split_ascii_whitespace()
                        .map(str::to_ascii_lowercase)
                        .collect::<Vec<_>>()
                        .join(" ");
                    compatible &= track.position > 0
                        && !track.is_data_track
                        && simple_title
                        && !normalized.is_empty()
                        && unique_ids.insert(track.recording_id)
                        && unique_titles.insert(normalized);
                    if (offset..end).contains(&index) {
                        let id = track.recording_id.to_string();
                        tracks.push(Track {
                            key: format!("musicbrainz:global:song:{id}"),
                            source: "musicbrainz",
                            provider_id: id.clone(),
                            title: track.title.clone(),
                            artist: track.artist_credit.clone(),
                            album: title.clone(),
                            url: format!("https://musicbrainz.org/recording/{id}"),
                            disc: Some(medium.position),
                            position: Some(track.position),
                            duration_ms: track.duration_ms.map(i64::from),
                            medium_id: Some(medium.medium_id),
                            medium_occurrence_count: Some(medium.tracks.len()),
                            track_id: Some(track.track_id),
                            number: Some(track.number.clone()),
                            is_data_track: Some(track.is_data_track),
                            is_pregap: Some(track.position == 0),
                            track_artist_id: track.artist_identity.id(),
                            track_artist_identity_status: track.artist_identity.status(),
                        });
                    }
                }
                result.albums.push(Album {
                    key,
                    source: "musicbrainz",
                    title,
                    artist,
                    url: album_url,
                    expected: Some(occurrences.len() as i32),
                    observed: occurrences.len(),
                    status: if compatible && offset == 0 && end == occurrences.len() {
                        "complete"
                    } else {
                        "partial"
                    },
                    tracks,
                    tracks_truncated: offset != 0 || end < occurrences.len(),
                    release_id: Some(release.release_id()),
                    replication_sequence: Some(release.replication_sequence()),
                    generation: Some(generation),
                    album_revision: Some(snapshot.album_revision.to_string()),
                    media_count: Some(release.media().len()),
                    occurrence_count: Some(occurrences.len()),
                    offset: Some(offset),
                    next_offset: (end < occurrences.len()).then_some(end),
                    release_title: release.title().map(str::to_owned),
                    release_artist_id: release.artist_identity().id(),
                    artist_identity_status: release.artist_identity().status(),
                });
                continue;
            }
        }
        if continuation.is_some() {
            return Ok(ReadResult::Changed);
        }
        let expected: Option<i32> =
            sqlx::query_scalar("SELECT expected FROM album_tracklists WHERE album_key=$1")
                .bind(&key)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|_| ())?
                .flatten();
        let listed_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM album_tracks WHERE album_key=$1")
                .bind(&key)
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| ())?;
        let rows = sqlx::query(
            r#"SELECT CASE WHEN octet_length(e.key)<=100 THEN e.key END AS key,
               CASE WHEN octet_length(e.provider_id)<=36 THEN e.provider_id END AS provider_id,
               CASE WHEN octet_length(e.title)<=2000 THEN e.title END AS title,
               CASE WHEN octet_length(e.artist)<=2000 THEN e.artist END AS artist,
               CASE WHEN octet_length(e.album)<=2000 THEN e.album END AS album,
               CASE WHEN octet_length(e.url)<=200 THEN e.url END AS url,t.disc,t.position,
               CASE WHEN a.metadata->>'discovery_source'='musicbrainz_dump'
                         AND jsonb_typeof(a.metadata->'duration_ms')='number'
                         AND (a.metadata->>'duration_ms') ~ '^[0-9]{1,8}$'
                    THEN (a.metadata->>'duration_ms')::bigint END AS duration_ms
               FROM (
                 SELECT song_key,disc,position FROM album_tracks WHERE album_key=$1
                 UNION ALL
                 SELECT source,NULL::integer,NULL::integer FROM edges g
                 WHERE g.target=$1 AND g.relation='album'
                   AND NOT EXISTS (SELECT 1 FROM album_tracks x WHERE x.album_key=$1 AND x.song_key=g.source)
               ) t JOIN entities e ON e.key=t.song_key
               LEFT JOIN entity_annotations a ON a.key=e.key AND octet_length(a.metadata::text)<=65536
               WHERE e.source='musicbrainz' AND e.origin='musicbrainz'
                 AND e.country='global' AND e.kind='song'
               ORDER BY t.position IS NULL,coalesce(t.disc,1),t.position,e.title COLLATE "C",e.key COLLATE "C"
               LIMIT 201"#,
        ).bind(&key).fetch_all(&mut *tx).await.map_err(|_| ())?;
        let mut tracks = Vec::new();
        for row in rows {
            let track_key: String = row.try_get("key").map_err(|_| ())?;
            let id: String = row.try_get("provider_id").map_err(|_| ())?;
            let title: String = row.try_get("title").map_err(|_| ())?;
            let artist: String = row.try_get("artist").map_err(|_| ())?;
            let album_name: String = row.try_get("album").map_err(|_| ())?;
            let url: String = row.try_get("url").map_err(|_| ())?;
            if !valid_key(&track_key, "song")
                || track_key != format!("musicbrainz:global:song:{id}")
                || title.encode_utf16().count() > 500
                || artist.encode_utf16().count() > 500
                || album_name.len() > 2000
                || url.len() > 200
            {
                return Err(());
            }
            tracks.push(Track {
                key: track_key,
                source: "musicbrainz",
                provider_id: id,
                title,
                artist,
                album: album_name,
                url,
                disc: row.try_get("disc").map_err(|_| ())?,
                position: row.try_get("position").map_err(|_| ())?,
                duration_ms: row.try_get("duration_ms").map_err(|_| ())?,
                medium_id: None,
                medium_occurrence_count: None,
                track_id: None,
                number: None,
                is_data_track: None,
                is_pregap: None,
                track_artist_id: None,
                track_artist_identity_status: "missing",
            });
        }
        let truncated = tracks.len() > MAX_TRACKS;
        let listed = tracks
            .iter()
            .filter(|track| track.position.is_some())
            .count();
        let observed = if listed > 0 { listed } else { tracks.len() };
        // The legacy tables do not identify a release or a completed snapshot.
        // Matching counts alone cannot distinguish mixed or partially replaced pages.
        let status = if tracks.is_empty() && listed_count == 0 && expected.is_none_or(|n| n == 0) {
            "empty"
        } else {
            "partial"
        };
        tracks.truncate(MAX_TRACKS);
        result.albums.push(Album {
            key,
            source: "musicbrainz",
            title,
            artist,
            url: album_url,
            expected,
            observed,
            status,
            tracks,
            tracks_truncated: truncated,
            release_id: None,
            replication_sequence: None,
            generation: None,
            album_revision: None,
            media_count: None,
            occurrence_count: None,
            offset: None,
            next_offset: None,
            release_title: None,
            release_artist_id: None,
            artist_identity_status: "missing",
        });
    }
    tx.commit().await.map_err(|_| ())?;
    Ok(ReadResult::Page(result))
}
