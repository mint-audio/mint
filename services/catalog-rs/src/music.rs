//! Explicitly enabled, source-scoped music plugin metadata reads.

use super::{acquire_slot, error, invalid, unavailable, AppState, Entity, Kind};
use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use mint_plugin::music::{
    in_background, is_background, playlist_browse_id, valid_video_id, Error, Music, MusicItem,
    MusicKind, MAX_PLAYLIST_SONGS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{future::Future, path::PathBuf, sync::Arc, time::Duration};

use mint_cache::{
    stats::{count, Outcome},
    Cache, Kind as CacheKind, Lookup,
};

mod refresh;
pub(crate) use refresh::keep_popular;

pub(crate) const PAGE_TIMEOUT: Duration = Duration::from_secs(15);
const SONGS_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_SONGS_LIMIT: usize = 200;
const LYRICS_TIMEOUT: Duration = Duration::from_secs(6);

// What changes often is asked for often. New releases are looked for every half day; an album is hardly ever edited.
static SEARCHES: CacheKind = CacheKind::hours("Searches", 24, 60, 1);
static ARTISTS: CacheKind = CacheKind::hours("Artists", 12, 90, 1);
static SONGS: CacheKind = CacheKind::hours("Artist songs", 24, 90, 2);
static RELEASES: CacheKind = CacheKind::hours("Releases", 12, 90, 0);
static CHARTED: CacheKind = CacheKind::hours("Charts", 12, 30, 0);
static ALBUMS: CacheKind = CacheKind::hours("Albums", 7 * 24, 365, 3);
static CREDITS: CacheKind = CacheKind::hours("Credits", 30 * 24, 365, 3);

fn cache_kind(key: &str) -> &'static CacheKind {
    match key.split(':').next() {
        Some("artist") => &ARTISTS,
        Some("songs") => &SONGS,
        Some("releases") => &RELEASES,
        Some("chart") => &CHARTED,
        Some("album") => &ALBUMS,
        Some("credits") => &CREDITS,
        _ => &SEARCHES,
    }
}

#[derive(Serialize)]
pub(crate) struct SearchItem {
    #[serde(flatten)]
    entity: Entity,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    evidence: Option<SongEvidence>,
    // Allowlisted upstream image URL; null when absent or rejected.
    thumbnail_url: Option<String>,
}

#[derive(Serialize)]
// Only source=ytmusic&kind=song adds evidence; other result shapes are unchanged.
struct SongEvidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    video_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    music_video_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_seconds: Option<u32>,
    artist_ids: Vec<String>,
    // Official ATV/OMV classification, not proof of audio contents, identity or usage rights.
    audio_verified: bool,
    explicit: bool,
}

pub(crate) fn search_item(mut item: MusicItem) -> SearchItem {
    let kind = match item.kind {
        MusicKind::Artist => Kind::Artist,
        MusicKind::Album => Kind::Album,
        MusicKind::Song => Kind::Song,
        MusicKind::Video => Kind::Video,
    };
    let audio_verified = item.is_audio_verified();
    let thumbnail_url = item.thumbnail_url.take();
    let evidence = matches!(kind, Kind::Song | Kind::Video).then(|| SongEvidence {
        audio_verified,
        explicit: item.explicit,
        video_id: item.video_id,
        music_video_type: item.music_video_type,
        duration_seconds: item.duration_seconds,
        artist_ids: item.artist_ids,
    });
    SearchItem {
        entity: Entity {
            key: format!("ytmusic:global:{}:{}", kind.name(), item.id),
            source: "ytmusic".into(),
            origin: "ytmusic".into(),
            country: "global".into(),
            kind,
            provider_id: item.id.clone(),
            title: item.title,
            artist: item.artist.unwrap_or_default(),
            album: item.album,
            genres: Vec::new(),
            url: url(kind, &item.id),
            popularity: None,
            observed_at: None,
            updated_at: None,
            revision: None,
            indexed_revision: None,
            score: None,
        },
        evidence,
        thumbnail_url,
    }
}

#[derive(Clone)]
pub struct SearchAccess {
    client: Option<Music>,
    pages: Cache,
    kind: fn(&str) -> &'static CacheKind,
}

impl SearchAccess {
    /// Asks `client`, the plugin that looks up music. Without one every read says it is disabled.
    pub fn new(client: Option<Music>) -> Self {
        Self {
            client,
            pages: Cache::default(),
            kind: cache_kind,
        }
    }

    /// Persists cached pages under `dir` (see [`cache_dir_setting`]) so they survive restarts.
    /// A directory that cannot be used leaves the cache in memory only, with a warning.
    pub fn with_cache_dir(mut self, dir: Option<PathBuf>) -> Self {
        let (Some(dir), Some(_)) = (dir, self.client.as_ref()) else {
            return self;
        };
        match self.pages.clone().with_disk(dir.clone()) {
            Ok(pages) => self.pages = pages,
            Err(reason) => eprintln!(
                "Music page cache stays in memory: {} is not usable: {reason}",
                dir.display()
            ),
        }
        self
    }

    pub fn cache_dir(&self) -> Option<&std::path::Path> {
        self.pages.disk_dir()
    }

    pub(crate) fn client(&self) -> Option<&Music> {
        self.client.as_ref()
    }
}

pub fn enabled_setting(value: Option<&str>) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some(value) if value.eq_ignore_ascii_case("false") => Ok(false),
        Some(value) if value.eq_ignore_ascii_case("true") => Ok(true),
        Some(_) => Err("CATALOG_RS_YTMUSIC_SEARCH_ENABLED must be true or false"),
    }
}

/// `CATALOG_RS_YTMUSIC_CACHE_DIR`: a directory for the persistent page cache, or `off` for
/// memory only. Unset uses `$XDG_CACHE_HOME/mint/ytmusic`, else `$HOME/.cache/mint/ytmusic`.
pub fn cache_dir_setting(
    value: Option<&str>,
    xdg_cache_home: Option<&str>,
    home: Option<&str>,
) -> Result<Option<PathBuf>, &'static str> {
    let absolute = |value: &str| {
        let path = PathBuf::from(value);
        path.is_absolute().then_some(path)
    };
    match value.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("off") => Ok(None),
        Some(value) if !value.is_empty() => absolute(value)
            .map(Some)
            .ok_or("CATALOG_RS_YTMUSIC_CACHE_DIR must be an absolute path or off"),
        _ => Ok(xdg_cache_home
            .and_then(absolute)
            .or_else(|| home.and_then(absolute).map(|home| home.join(".cache")))
            .map(|root| root.join("mint").join("ytmusic"))),
    }
}

pub(crate) fn disabled() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "ytmusic_disabled",
        "Music search is off",
    )
}

pub(crate) fn provider_error(reason: Error) -> Response {
    match reason {
        Error::InvalidInput(_) => invalid("Invalid music search request"),
        Error::Http {
            status,
            retry_after_seconds,
        } if matches!(status, 401 | 403 | 429 | 503) => {
            let mut response = error(
                if status == 429 {
                    StatusCode::TOO_MANY_REQUESTS
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                },
                "ytmusic_deferred",
                "Music search is busy. Try again later",
            );
            if let Some(value) = retry_after_seconds
                .and_then(|seconds| HeaderValue::from_str(&seconds.to_string()).ok())
            {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
            response
        }
        Error::ResponseTooLarge | Error::InvalidResponse => error(
            StatusCode::BAD_GATEWAY,
            "ytmusic_invalid_response",
            "Music search returned unsupported or oversized details",
        ),
        Error::Timeout => unavailable("Music search timed out"),
        Error::Transport | Error::Http { .. } => error(
            StatusCode::BAD_GATEWAY,
            "ytmusic_unavailable",
            "Music search is unavailable",
        ),
    }
}

pub(crate) fn url(kind: Kind, id: &str) -> String {
    match kind {
        Kind::Song | Kind::Video => format!("https://music.youtube.com/watch?v={id}"),
        Kind::Artist | Kind::Album => format!("https://music.youtube.com/browse/{id}"),
    }
}

fn render_item(item: MusicItem) -> Value {
    let audio_verified = item.is_audio_verified();
    let kind = match item.kind {
        MusicKind::Artist => "artist",
        MusicKind::Album => "album",
        MusicKind::Song => "song",
        MusicKind::Video => "video",
    };
    let mut value = json!({ "source":"ytmusic", "kind":kind, "provider_id":item.id,
        "title":item.title, "artist":item.artist, "album":item.album,
        "thumbnail_url":item.thumbnail_url });
    match item.kind {
        MusicKind::Song | MusicKind::Video => {
            let evidence = SongEvidence {
                audio_verified,
                explicit: item.explicit,
                video_id: item.video_id,
                music_video_type: item.music_video_type,
                duration_seconds: item.duration_seconds,
                artist_ids: item.artist_ids,
            };
            if let (Some(object), Ok(Value::Object(evidence))) =
                (value.as_object_mut(), serde_json::to_value(evidence))
            {
                object.extend(evidence);
            }
        }
        MusicKind::Album => {
            value["year"] = json!(item.year);
            value["album_type"] = json!(item.album_type);
        }
        MusicKind::Artist => {}
    }
    value
}

fn cached_json(body: axum::body::Bytes, state: &'static str) -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (
                header::HeaderName::from_static("x-mint-cache"),
                HeaderValue::from_static(state),
            ),
        ],
        body,
    )
        .into_response()
}

/// Bump when the cached search response shape changes: old entries stop matching and age out.
const SEARCH_SCHEMA: u32 = 3;

/// Cache key for one search; case and whitespace are normalized so equivalent queries share an entry.
pub(crate) fn search_key(kind: &str, query: &str, limit: usize, page: Option<&str>) -> String {
    let normalized = query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let page = page.unwrap_or_default();
    format!("search:v{SEARCH_SCHEMA}:{kind}:{limit}:{page}:{normalized}")
}

/// Serves `key` from the page cache, reading upstream with `fetch` on a miss (one read per key
/// at a time) and refreshing stale entries in the background without delaying the response.
pub(crate) async fn cached_read<F, Fut>(
    access: &SearchAccess,
    slots: Arc<tokio::sync::Semaphore>,
    key: String,
    timeout: Duration,
    fetch: F,
) -> Response
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = Result<Value, Error>> + Send + 'static,
{
    let pages = &access.pages;
    let kind = (access.kind)(&key);
    // Jobs read pages too, but only people make them popular, and only they wait for an answer.
    let waiting = !is_background();
    let tell = |outcome| count(kind.name, outcome);
    let mut lookup = pages.lookup(kind, &key);
    if matches!(lookup, Lookup::Miss) && pages.load(kind, &key).await {
        lookup = pages.lookup(kind, &key);
    }
    if waiting && !matches!(lookup, Lookup::Miss) {
        pages.used(&key);
        tell(if matches!(lookup, Lookup::Fresh(_)) { Outcome::Hit } else { Outcome::Stale });
    }
    match lookup {
        Lookup::Fresh(body) => return cached_json(body, "hit"),
        Lookup::Stale { body, refresh } => {
            if refresh {
                let pages = pages.clone();
                tokio::spawn(in_background(async move {
                    let _turn = pages.refreshing.lock().await;
                    let refreshed = match acquire_slot(slots.clone()).await.ok_or(()) {
                        Ok(_permit) => match tokio::time::timeout(timeout, fetch()).await {
                            Ok(Ok(value)) => serde_json::to_vec(&value).ok(),
                            _ => None,
                        },
                        Err(_) => None,
                    };
                    match refreshed {
                        Some(body) => {
                            count(kind.name, Outcome::Refreshed);
                            pages.store(key, body.into())
                        }
                        None => pages.refresh_failed(&key),
                    }
                }));
            }
            return cached_json(body, "stale");
        }
        Lookup::Miss => {}
    }
    let flight = pages.flight(&key);
    let guard = flight.lock.lock().await;
    let response = match pages.fresh(kind, &key) {
        Some(body) => {
            if waiting {
                tell(Outcome::Hit);
            }
            cached_json(body, "hit")
        }
        None => match acquire_slot(slots.clone()).await.ok_or(()) {
            Err(_) => unavailable("Search capacity reached"),
            Ok(_permit) => match tokio::time::timeout(timeout, fetch()).await {
                Ok(Ok(value)) => match serde_json::to_vec(&value) {
                    Ok(body) => {
                        let body = axum::body::Bytes::from(body);
                        pages.store(key.clone(), body.clone());
                        if waiting {
                            pages.used(&key);
                        }
                        tell(if waiting { Outcome::Miss } else { Outcome::Refreshed });
                        cached_json(body, "miss")
                    }
                    Err(_) => provider_error(Error::InvalidResponse),
                },
                Ok(Err(reason)) => {
                    tell(Outcome::Failed);
                    provider_error(reason)
                }
                Err(_) => {
                    tell(Outcome::Failed);
                    unavailable("Music search timed out")
                }
            },
        },
    };
    drop(guard);
    response
}

pub(crate) async fn artist(
    State(state): State<AppState>,
    access: Option<Extension<SearchAccess>>,
    Path(id): Path<String>,
) -> Response {
    let Some(Extension(access)) = access else {
        return disabled();
    };
    let Some(client) = access.client().cloned() else {
        return disabled();
    };
    let key = format!("artist:{id}");
    cached_read(&access, state.search_slots.clone(), key, PAGE_TIMEOUT, || async move {
        let artist = client.get_artist(&id).await?;
        Ok(json!({ "source":"ytmusic", "browse_id":artist.browse_id,
            "name":artist.name, "radio_playlist_id":artist.radio_playlist_id,
            "thumbnail_url":artist.thumbnail_url,
            "items":artist.items.into_iter().map(render_item).collect::<Vec<_>>(), "complete":false }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SongsQuery {
    limit: Option<usize>,
}

/// An artist's full songs list: the artist page's songs-shelf playlist, followed for at most
/// `limit` songs (default 200, max 500) within a bounded time. Successes are cached.
/// Without a songs playlist, the artist page's own song rows are returned.
pub(crate) async fn artist_songs(
    State(state): State<AppState>,
    access: Option<Extension<SearchAccess>>,
    Path(id): Path<String>,
    query: Result<Query<SongsQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Some(Extension(access)) = access else {
        return disabled();
    };
    let Some(client) = access.client().cloned() else {
        return disabled();
    };
    let Ok(Query(query)) = query else {
        return invalid("Invalid songs request");
    };
    let limit = query.limit.unwrap_or(DEFAULT_SONGS_LIMIT);
    if !(1..=MAX_PLAYLIST_SONGS).contains(&limit) {
        return invalid("Invalid songs limit");
    }
    let key = format!("songs:{id}:{limit}");
    cached_read(
        &access,
        state.search_slots.clone(),
        key,
        SONGS_TIMEOUT,
        move || async move {
            let artist = client.get_artist(&id).await?;
            let (songs_browse_id, items, complete) = match artist.songs_browse_id.as_deref() {
                Some(list) => {
                    let songs = client.get_playlist_songs(list, limit).await?;
                    (Some(songs.browse_id), songs.items, songs.complete)
                }
                None => {
                    let items: Vec<_> = artist
                        .items
                        .into_iter()
                        .filter(|item| item.kind == MusicKind::Song)
                        .take(limit)
                        .collect();
                    (None, items, false)
                }
            };
            Ok(json!({ "source":"ytmusic", "browse_id":artist.browse_id,
            "name":artist.name, "songs_browse_id":songs_browse_id,
            "items":items.into_iter().map(render_item).collect::<Vec<_>>(), "complete":complete }))
        },
    )
    .await
}

/// Every album, single and EP of an artist, newest first.
pub(crate) async fn artist_releases(
    State(state): State<AppState>,
    access: Option<Extension<SearchAccess>>,
    Path(id): Path<String>,
) -> Response {
    let Some(Extension(access)) = access else {
        return disabled();
    };
    let Some(client) = access.client().cloned() else {
        return disabled();
    };
    let key = format!("releases:{id}");
    cached_read(&access, state.search_slots.clone(), key, SONGS_TIMEOUT, || async move {
        let releases = client.get_artist_releases(&id).await?;
        Ok(json!({ "source":"ytmusic", "browse_id":releases.browse_id, "name":releases.name,
            "items":releases.items.into_iter().map(render_item).collect::<Vec<_>>(), "complete":releases.complete }))
    })
    .await
}

/// The source's own public chart playlists, keyed by the slug the browser asks for.
const CHARTS: &[(&str, &str, &str)] = &[
    ("global", "Top 100 Songs Global", "VLPL4fGSI1pDJn6puJdseH2Rt9sMvt9E2M4i"),
    ("us", "Top 100 Songs United States", "VLPL4fGSI1pDJn6O1LS0XSdF3RyO0Rq_LDeI"),
    ("kr", "Top 100 Songs South Korea", "VLPL4fGSI1pDJn6jXS_Tv_N9B8Z0HTRVJE0m"),
    ("au", "Top 100 Songs Australia", "VLPL4fGSI1pDJn7xvYy-bP6UFeG5tITQgScd"),
    ("ar", "Top 100 Songs Argentina", "VLPL4fGSI1pDJn4Kd7YEG9LbUqvt64PLs9Fo"),
    ("br", "Top 100 Songs Brazil", "VLPL4fGSI1pDJn7rGBE8kEC0CqTa1nMh9AKB"),
    ("ca", "Top 100 Songs Canada", "VLPL4fGSI1pDJn57Q7WbODbmXjyjgXi0BTyD"),
    ("fr", "Top 100 Songs France", "VLPL4fGSI1pDJn7bK3y1Hx-qpHBqfr6cesNs"),
    ("de", "Top 100 Songs Germany", "VLPL4fGSI1pDJn6KpOXlp0MH8qA9tngXaUJ-"),
    ("in", "Top 100 Songs India", "VLPL4fGSI1pDJn4pTWyM3t61lOyZ6_4jcNOw"),
    ("id", "Top 100 Songs Indonesia", "VLPL4fGSI1pDJn5ObxTlEPlkkornHXUiKX1z"),
    ("ie", "Top 100 Songs Ireland", "VLPL4fGSI1pDJn5S_UFt83P-RlBC4CR3JYuo"),
    ("it", "Top 100 Songs Italy", "VLPL4fGSI1pDJn5JiDypHxveEplQrd7XQMlX"),
    ("jp", "Top 100 Songs Japan", "VLPL4fGSI1pDJn4-UIb6RKHdxam-oAUULIGB"),
    ("mx", "Top 100 Songs Mexico", "VLPL4fGSI1pDJn6fko1AmNa_pdGPZr5ROFvd"),
    ("nl", "Top 100 Songs Netherlands", "VLPL4fGSI1pDJn7CXu1B1U0lYQ0qfPB9TVfa"),
    ("ng", "Top 100 Songs Nigeria", "VLPL4fGSI1pDJn6Au0oeuQPsd1iFyiU8Br9I"),
    ("pl", "Top 100 Songs Poland", "VLPL4fGSI1pDJn68fmsRw9f6g-NzU5UA45v1"),
    ("za", "Top 100 Songs South Africa", "VLPL4fGSI1pDJn7xvqMZR_9OgljLcMQpuKXN"),
    ("es", "Top 100 Songs Spain", "VLPL4fGSI1pDJn6sMPCoD7PdSlEgyUylgxuT"),
    ("se", "Top 100 Songs Sweden", "VLPL4fGSI1pDJn7S_JFSuBHol2RH9WphaqzS"),
    ("ch", "Top 100 Songs Switzerland", "VLPL4fGSI1pDJn6Nhmcqn4xr769wwoMmS3DI"),
    ("tr", "Top 100 Songs Turkey", "VLPL4fGSI1pDJn5tdVDtIAZArERm_vv4uFCR"),
    ("ua", "Top 100 Songs Ukraine", "VLPL4fGSI1pDJn4E_HoW5HB-w5vFPkYfo3dB"),
    ("gb", "Top 100 Songs United Kingdom", "VLPL4fGSI1pDJn6_f5P3MnzXg9l3GDfnSlXa"),
];

/// A chart's ranked songs in upstream order. Cached like any page: served instantly while stale
/// and refreshed in the background, so the ranking stays current without blocking readers.
pub(crate) async fn chart(
    State(state): State<AppState>,
    access: Option<Extension<SearchAccess>>,
    Path(slug): Path<String>,
) -> Response {
    let Some(Extension(access)) = access else {
        return disabled();
    };
    let Some(client) = access.client().cloned() else {
        return disabled();
    };
    let Some((slug, name, list)) = CHARTS.iter().find(|(known, ..)| *known == slug) else {
        return invalid("Unknown chart");
    };
    cached_read(
        &access,
        state.search_slots.clone(),
        format!("chart:{slug}"),
        SONGS_TIMEOUT,
        move || async move {
            let songs = client.get_playlist_songs(list, 100).await?;
            Ok(json!({ "source":"ytmusic", "browse_id":slug, "name":name,
            "songs_browse_id":songs.browse_id,
            "items":songs.items.into_iter().map(render_item).collect::<Vec<_>>(),
            "complete":songs.complete }))
        },
    )
    .await
}

/// A member's public playlist, for a one-time import. Not cached: it is read once, as it is now.
pub(crate) async fn playlist(
    State(state): State<AppState>,
    access: Option<Extension<SearchAccess>>,
    Path(id): Path<String>,
) -> Response {
    let Some(client) = access
        .as_ref()
        .and_then(|Extension(access)| access.client())
    else {
        return disabled();
    };
    let list = format!("VL{id}");
    if !playlist_browse_id(&list) {
        return invalid("Invalid playlist");
    }
    let Some(_permit) = acquire_slot(state.search_slots.clone()).await else {
        return unavailable("Search capacity reached");
    };
    match tokio::time::timeout(
        SONGS_TIMEOUT,
        client.get_playlist_songs(&list, MAX_PLAYLIST_SONGS),
    )
    .await
    {
        Ok(Ok(songs)) => Json(json!({ "source":"ytmusic", "browse_id":id,
            "name":songs.title.as_deref().unwrap_or("Playlist"), "songs_browse_id":songs.browse_id,
            "items":songs.items.into_iter().map(render_item).collect::<Vec<_>>(),
            "complete":songs.complete }))
        .into_response(),
        Ok(Err(reason)) => provider_error(reason),
        Err(_) => unavailable("Music search timed out"),
    }
}

pub(crate) async fn album(
    State(state): State<AppState>,
    access: Option<Extension<SearchAccess>>,
    Path(id): Path<String>,
) -> Response {
    let Some(Extension(access)) = access else {
        return disabled();
    };
    let Some(client) = access.client().cloned() else {
        return disabled();
    };
    let key = format!("album:v2:{id}");
    cached_read(
        &access,
        state.search_slots.clone(),
        key,
        PAGE_TIMEOUT,
        || async move {
            let album = client.get_album(&id).await?;
            let tracks = album
                .tracks
                .into_iter()
                .map(|track| {
                    json!({"position":track.position, "video_id":track.video_id,
                    "title":track.title, "unavailable":track.unavailable,
                    "audio_verified":track.is_audio_verified(),
                    "music_video_type":track.music_video_type,
                    "duration_seconds":track.duration_seconds, "artist":track.artist,
                    "artist_ids":track.artist_ids, "explicit":track.explicit, "thumbnail_url":album.thumbnail_url})
                })
                .collect::<Vec<_>>();
            Ok(
                json!({ "source":"ytmusic", "browse_id":album.browse_id, "title":album.title,
            "artist":album.artist, "artist_ids":album.artist_ids, "year":album.year,
            "album_type":album.album_type, "thumbnail_url":album.thumbnail_url,
            "tracks":tracks, "complete":false }),
            )
        },
    )
    .await
}

/// Who performed, wrote and produced one song; empty when the plugin doesn't say.
pub(crate) async fn credits(
    State(state): State<AppState>,
    access: Option<Extension<SearchAccess>>,
    Path(id): Path<String>,
) -> Response {
    let Some(Extension(access)) = access else {
        return disabled();
    };
    let Some(client) = access.client().cloned() else {
        return disabled();
    };
    if !valid_video_id(&id) {
        return invalid("Invalid music search request");
    }
    let key = format!("credits:{id}");
    cached_read(&access, state.search_slots.clone(), key, PAGE_TIMEOUT, || async move {
        let credits = client.get_credits(&id).await?;
        Ok(json!({ "source":"ytmusic", "video_id":id, "credits":credits.into_iter()
            .map(|credit| json!({"role":credit.role,"names":credit.names})).collect::<Vec<_>>() }))
    })
    .await
}

/// Plain lyrics (and licensor attribution) for one song of the music plugin; `lyrics` is null when
/// the plugin offers none. Not cached here: callers cache by their own track identity.
pub(crate) async fn lyrics(
    State(state): State<AppState>,
    access: Option<Extension<SearchAccess>>,
    Path(id): Path<String>,
) -> Response {
    let Some(client) = access
        .as_ref()
        .and_then(|Extension(access)| access.client())
    else {
        return disabled();
    };
    if !valid_video_id(&id) {
        return invalid("Invalid music search request");
    }
    let Ok(_permit) = acquire_slot(state.search_slots.clone()).await.ok_or(()) else {
        return unavailable("Search capacity reached");
    };
    match tokio::time::timeout(LYRICS_TIMEOUT, client.get_lyrics(&id)).await {
        Ok(Ok(lyrics)) => Json(json!({ "source":"ytmusic", "video_id":id,
            "lyrics":lyrics.map(|lyrics| json!({"plain":lyrics.plain,
                "synced_lrc":lyrics.synced_lrc, "attribution":lyrics.source})) }))
        .into_response(),
        Ok(Err(reason)) => provider_error(reason),
        Err(_) => unavailable("Music search timed out"),
    }
}

#[cfg(test)]
mod tests;
