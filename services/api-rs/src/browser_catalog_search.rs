//! Read-only, provider-scoped browser discovery through the configured Rust catalog.
use super::*;
use std::sync::OnceLock;
use tower::ServiceExt;

const AUTH: &str = "Approved membership required.";
const MAX_BODY: usize = 128 * 1024;
pub(super) static SEARCH_SLOTS: Semaphore = Semaphore::const_new(8);
const SLOT_WAIT: Duration = Duration::from_secs(20);

tokio::task_local! {
    static BACKGROUND: ();
}

/// Marks every catalog lookup `work` makes as something nobody is waiting for: listeners go first.
pub(super) async fn in_background<F: Future>(work: F) -> F::Output {
    BACKGROUND.scope((), work).await
}

/// Whether this runs inside [`in_background`].
pub(super) fn unhurried() -> bool {
    BACKGROUND.try_with(|_| ()).is_ok()
}

/// A catalog read, carrying the background mark of [`in_background`].
pub(super) fn catalog_request(url: &url::Url) -> axum::http::request::Builder {
    let request = axum::http::Request::builder()
        .method(Method::GET)
        .uri(url.as_str())
        .header(header::ACCEPT, "application/json");
    if unhurried() {
        request.header("x-mint-background", "1")
    } else {
        request
    }
}

/// Queues behind in-flight lookups instead of rejecting; only a long stall gives up.
pub(super) async fn acquire_slot() -> Option<tokio::sync::SemaphorePermit<'static>> {
    timeout(SLOT_WAIT, SEARCH_SLOTS.acquire()).await.ok()?.ok()
}
static CATALOG_ORIGIN: OnceLock<Option<url::Url>> = OnceLock::new();
static DEMAND_TOKEN: OnceLock<Option<String>> = OnceLock::new();

/// Whether no plugin runs that looks music up for the catalog. mintd says so.
pub(super) fn music_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| std::env::var("CATALOG_RS_YTMUSIC_SEARCH_ENABLED").is_ok_and(|value| value.eq_ignore_ascii_case("false")))
}

/// The catalog, for everything that a music plugin has to look up.
pub(super) fn catalog_origin() -> Option<&'static url::Url> {
    if music_off() {
        return None;
    }
    CATALOG_ORIGIN
        .get_or_init(|| {
            std::env::var("MINT_CATALOG_URL")
                .ok()
                .and_then(|value| origin(&value))
        })
        .as_ref()
}

fn valid_uuid(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|id| id.to_string() == value)
}

fn valid_album_key(key: &str) -> bool {
    key.strip_prefix("musicbrainz:global:album:")
        .is_some_and(valid_uuid)
}

fn valid_generation(generation: &str) -> bool {
    generation.len() == 64
        && generation
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(super) fn origin(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AlbumRequest {
    key: String,
    generation: Option<String>,
    offset: Option<usize>,
}

#[derive(Deserialize)]
struct AlbumPage {
    albums: Vec<Album>,
    missing: Vec<String>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Album {
    pub(super) key: String,
    pub(super) source: String,
    pub(super) title: String,
    pub(super) artist: String,
    pub(super) status: String,
    pub(super) generation: Option<String>,
    pub(super) release_id: Option<String>,
    pub(super) release_title: Option<String>,
    pub(super) release_artist_id: Option<String>,
    pub(super) artist_identity_status: Option<String>,
    pub(super) album_revision: Option<String>,
    pub(super) replication_sequence: Option<i64>,
    pub(super) media_count: Option<usize>,
    pub(super) occurrence_count: Option<usize>,
    pub(super) offset: Option<usize>,
    pub(super) next_offset: Option<usize>,
    pub(super) tracks: Vec<Track>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Track {
    pub(super) source: String,
    pub(super) provider_id: String,
    pub(super) title: String,
    pub(super) artist: String,
    pub(super) disc: Option<i32>,
    pub(super) position: Option<i32>,
    pub(super) duration_ms: Option<i64>,
    pub(super) medium_id: Option<String>,
    pub(super) medium_occurrence_count: Option<usize>,
    pub(super) track_id: Option<String>,
    pub(super) number: Option<String>,
    pub(super) is_data_track: Option<bool>,
    pub(super) is_pregap: Option<bool>,
    pub(super) track_artist_id: Option<String>,
    pub(super) track_artist_identity_status: Option<String>,
}

fn valid_album_request(request: &AlbumRequest) -> bool {
    valid_album_key(&request.key)
        && match (&request.generation, request.offset) {
            (None, None) => true,
            (Some(generation), Some(offset)) => {
                valid_generation(generation) && (1..=1000).contains(&offset)
            }
            _ => false,
        }
}

fn sanitize_album(page: AlbumPage, request: &AlbumRequest) -> Result<Album, ()> {
    if page.albums.len() != 1 || !page.missing.is_empty() {
        return Err(());
    }
    let album = page.albums.into_iter().next().ok_or(())?;
    let generation = album.generation.as_deref().ok_or(())?;
    let total = album.occurrence_count.ok_or(())?;
    let offset = request.offset.unwrap_or(0);
    if album.key != request.key
        || album.source != "musicbrainz"
        || !valid_text(&album.title, 2048, false)
        || !valid_text(&album.artist, 2048, true)
        || !matches!(album.status.as_str(), "complete" | "partial")
        || !valid_generation(generation)
        || request
            .generation
            .as_deref()
            .is_some_and(|expected| expected != generation)
        || !album.release_id.as_deref().is_some_and(valid_uuid)
        || album
            .release_title
            .as_ref()
            .is_some_and(|s| !valid_text(s, 2048, true))
        || album
            .release_artist_id
            .as_deref()
            .is_some_and(|s| !valid_uuid(s))
        || !matches!(
            album.artist_identity_status.as_deref(),
            Some("verified" | "missing" | "ambiguous")
        )
        || (album.artist_identity_status.as_deref() == Some("verified"))
            != album.release_artist_id.is_some()
        || !album.album_revision.as_ref().is_some_and(|s| {
            !s.is_empty() && s.len() <= 20 && s.bytes().all(|c| c.is_ascii_digit())
        })
        || album.media_count.is_none_or(|n| n > 1000)
        || total > 1000
        || offset > total
        || album.offset != Some(offset)
        || album.tracks.len() > 32
        || offset + album.tracks.len() > total
        || album.next_offset
            != (offset + album.tracks.len() < total).then_some(offset + album.tracks.len())
        || (album.next_offset.is_some() && album.tracks.is_empty())
    {
        return Err(());
    }
    for track in &album.tracks {
        if track.source != "musicbrainz"
            || !valid_uuid(&track.provider_id)
            || !valid_text(&track.title, 2048, false)
            || !valid_text(&track.artist, 2048, true)
            || !track.medium_id.as_deref().is_some_and(valid_uuid)
            || !track.track_id.as_deref().is_some_and(valid_uuid)
            || track.medium_occurrence_count.is_none_or(|n| n > 1000)
            || track
                .number
                .as_ref()
                .is_some_and(|n| !valid_text(n, 64, true))
            || track.is_data_track.is_none()
            || track.is_pregap.is_none()
            || track
                .track_artist_id
                .as_deref()
                .is_some_and(|s| !valid_uuid(s))
            || !matches!(
                track.track_artist_identity_status.as_deref(),
                Some("verified" | "missing" | "ambiguous")
            )
            || (track.track_artist_identity_status.as_deref() == Some("verified"))
                != track.track_artist_id.is_some()
        {
            return Err(());
        }
    }
    Ok(album)
}

async fn hydrate(
    origin: &url::Url,
    token: &str,
    request: &AlbumRequest,
) -> Result<Album, StatusCode> {
    let mut body = serde_json::json!({"keys":[request.key],"wait_ms":0,"limit":32});
    if let (Some(generation), Some(offset)) = (&request.generation, request.offset) {
        body["generation"] = serde_json::json!(generation);
        body["offset"] = serde_json::json!(offset);
    }
    let mut endpoint = Endpoint::from_shared(origin.as_str().to_owned())
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .connect_timeout(IO_TIMEOUT);
    if origin.scheme() == "https" {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    }
    let channel = endpoint
        .connect()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let request_http = axum::http::Request::builder()
        .method(Method::POST)
        .uri(
            origin
                .join("/v1/albums/hydrate")
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .as_str(),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(tonic::body::boxed(Body::from(body.to_string())))
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let response = channel
        .oneshot(request_http)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if response.status() == StatusCode::CONFLICT {
        return Err(StatusCode::CONFLICT);
    }
    if !response.status().is_success() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let bytes = to_bytes(Body::new(response.into_body()), MAX_BODY)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let page = serde_json::from_slice(&bytes).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    sanitize_album(page, request).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

pub(super) async fn hydrate_pinned(
    key: &str,
    generation: &str,
    offset: usize,
) -> Result<Album, StatusCode> {
    if !valid_album_key(key) || !valid_generation(generation) || offset >= 1000 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let origin = CATALOG_ORIGIN
        .get_or_init(|| {
            std::env::var("MINT_CATALOG_URL")
                .ok()
                .and_then(|value| origin(&value))
        })
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let token = DEMAND_TOKEN
        .get_or_init(|| {
            std::env::var("CATALOG_DEMAND_TOKEN").ok().filter(|s| {
                !s.is_empty()
                    && s.len() <= 4096
                    && HeaderValue::from_str(&format!("Bearer {s}")).is_ok()
            })
        })
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let _permit = acquire_slot()
        .await
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    timeout(
        Duration::from_secs(12),
        hydrate(
            origin,
            token,
            &AlbumRequest {
                key: key.to_owned(),
                generation: Some(generation.to_owned()),
                offset: Some(offset),
            },
        ),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

pub(super) async fn album(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match browser_session(&state, request.headers(), AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    if !matches!((origins.next(), origins.next()), (Some(value), None) if value.to_str().ok().is_some_and(|v| state.browser_origins.iter().any(|origin| origin == v)))
    {
        return error(StatusCode::FORBIDDEN, "Request origin not allowed.");
    }
    let Ok(Ok(bytes)) = timeout(IO_TIMEOUT, to_bytes(request.into_body(), 2048)).await else {
        return error(StatusCode::BAD_REQUEST, "Invalid album request.");
    };
    let Ok(request) = serde_json::from_slice::<AlbumRequest>(&bytes) else {
        return error(StatusCode::BAD_REQUEST, "Invalid album request.");
    };
    if !valid_album_request(&request) {
        return error(StatusCode::BAD_REQUEST, "Invalid album request.");
    }
    let Some(origin) = CATALOG_ORIGIN
        .get_or_init(|| {
            std::env::var("MINT_CATALOG_URL")
                .ok()
                .and_then(|value| origin(&value))
        })
        .as_ref()
    else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Catalog search is not configured.",
        );
    };
    let Some(token) = DEMAND_TOKEN
        .get_or_init(|| {
            std::env::var("CATALOG_DEMAND_TOKEN").ok().filter(|s| {
                !s.is_empty()
                    && s.len() <= 4096
                    && HeaderValue::from_str(&format!("Bearer {s}")).is_ok()
            })
        })
        .as_ref()
    else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Album tracklists are not configured.",
        );
    };
    let Ok(_permit) = acquire_slot().await.ok_or(()) else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Catalog search is busy. Try again.",
        );
    };
    match checked_playback_operation(
        &state,
        &session,
        async {
            timeout(Duration::from_secs(12), hydrate(origin, token, &request))
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        },
        |status| {
            if status == StatusCode::CONFLICT {
                error(
                    status,
                    "Album snapshot changed. Search again to reload the tracklist.",
                )
            } else {
                error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Album tracklist is unavailable or not yet hydrated.",
                )
            }
        },
        AUTH,
    )
    .await
    {
        Ok(album) => Json(album).into_response(),
        Err(response) => response,
    }
}

#[derive(Debug)]
struct Search {
    query: String,
    source: String,
    country: Option<String>,
    kind: String,
    page: Option<String>,
}

/// The shape of `next`, which clients send back unchanged.
fn valid_page(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 3000
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_%=+/.".contains(&b))
}

fn input(raw: Option<String>) -> Option<Search> {
    let raw = raw?;
    if raw.len() > 4096 {
        return None;
    }
    let mut query = None;
    let mut source = None;
    let mut country = None;
    let mut kind = None;
    let mut page = None;
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        let target = match key.as_ref() {
            "q" => &mut query,
            "source" => &mut source,
            "country" => &mut country,
            "kind" => &mut kind,
            "page" => &mut page,
            _ => return None,
        };
        if target.replace(value.into_owned()).is_some() {
            return None;
        }
    }
    let query = query?;
    if query.len() > 256 || query.chars().any(char::is_control) {
        return None;
    }
    let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
    if query.is_empty() {
        return None;
    }
    let source = source?;
    if !matches!(source.as_str(), "musicbrainz" | "spotify" | "ytmusic") {
        return None;
    }
    if source == "spotify" {
        if !country
            .as_ref()
            .is_some_and(|s| s.len() == 2 && s.bytes().all(|c| c.is_ascii_lowercase()))
        {
            return None;
        }
    } else if country.is_some() {
        return None;
    }
    let kind = kind.unwrap_or_else(|| "song".into());
    if kind != "song"
        && !(kind == "album" && source == "musicbrainz")
        && !(kind == "artist" && source == "ytmusic")
        && !(matches!(kind.as_str(), "album" | "mixed") && source == "ytmusic")
    {
        return None;
    }
    if page
        .as_deref()
        .is_some_and(|token| source != "ytmusic" || kind == "mixed" || !valid_page(token))
    {
        return None;
    }
    Some(Search {
        query,
        source,
        country,
        kind,
        page,
    })
}

#[derive(Deserialize)]
struct UpstreamPage {
    source_scope: String,
    results: Vec<UpstreamRow>,
    has_more: bool,
    #[serde(default)]
    next: Option<String>,
    #[serde(default)]
    corrected: Option<String>,
}

#[derive(Deserialize)]
struct UpstreamRow {
    key: String,
    source: String,
    kind: String,
    provider_id: String,
    title: String,
    artist: String,
    album: Option<String>,
    #[serde(default)]
    music_video_type: Option<String>,
    #[serde(default)]
    duration_seconds: Option<u32>,
    #[serde(default)]
    artist_ids: Vec<String>,
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    audio_verified: bool,
    #[serde(default)]
    explicit: bool,
}

#[derive(Serialize)]
pub(super) struct Page {
    source: String,
    pub(super) results: Vec<Row>,
    has_more: bool,
    /// Sent back as `page`, this reads the results after these.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    /// The provider's spelling of a misspelled query.
    #[serde(skip_serializing_if = "Option::is_none")]
    corrected: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Row {
    key: String,
    /// Only in mixed results, which hold both artists and albums.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    pub(super) provider_id: String,
    pub(super) title: String,
    pub(super) artist: String,
    pub(super) album: Option<String>,
    pub(super) music_video_type: Option<String>,
    pub(super) duration_seconds: Option<u32>,
    pub(super) artist_ids: Vec<String>,
    pub(super) thumbnail_url: Option<String>,
    // Internal verification evidence; the browser search response shape is unchanged.
    #[serde(skip_serializing)]
    pub(super) audio_verified: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) explicit: bool,
    /// Acquisition state for song rows already in (or being added to) the library.
    #[serde(skip_serializing_if = "Option::is_none")]
    library: Option<super::catalog_pages::LibraryRef>,
    /// Other sources that have it, through plugins' links.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    also: Vec<serde_json::Value>,
}

#[cfg(test)]
impl Row {
    pub(super) fn sample(id: &str, title: &str, artist: &str, seconds: u32, explicit: bool) -> Self {
        Self {
            key: String::new(),
            kind: None,
            provider_id: id.into(),
            title: title.into(),
            artist: artist.into(),
            album: None,
            music_video_type: None,
            duration_seconds: Some(seconds),
            artist_ids: Vec::new(),
            thumbnail_url: None,
            audio_verified: true,
            explicit,
            library: None,
            also: Vec::new(),
        }
    }
}

#[derive(Clone, Deserialize)]
pub(super) struct YtArtist {
    pub(super) source: String,
    pub(super) browse_id: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) thumbnail_url: Option<String>,
    pub(super) items: Vec<YtItem>,
    pub(super) complete: bool,
}

#[derive(Clone, Deserialize)]
pub(super) struct YtItem {
    pub(super) source: String,
    pub(super) kind: String,
    pub(super) provider_id: String,
    pub(super) title: String,
    pub(super) artist: Option<String>,
    pub(super) album: Option<String>,
    #[serde(default)]
    pub(super) thumbnail_url: Option<String>,
    #[serde(default)]
    pub(super) video_id: Option<String>,
    #[serde(default)]
    pub(super) music_video_type: Option<String>,
    #[serde(default)]
    pub(super) duration_seconds: Option<u32>,
    #[serde(default)]
    pub(super) artist_ids: Vec<String>,
    #[serde(default)]
    pub(super) audio_verified: bool,
    #[serde(default)]
    pub(super) year: Option<String>,
    #[serde(default)]
    pub(super) album_type: Option<String>,
    #[serde(default)]
    pub(super) explicit: bool,
}

const THUMBNAIL_HOSTS: [&str; 4] = [
    "lh3.googleusercontent.com",
    "yt3.ggpht.com",
    "yt3.googleusercontent.com",
    "i.ytimg.com",
];

/// Browser-facing provider image URL: bounded `https`, fixed hosts, no userinfo or port.
/// Invalid values become `None` so a bad image cannot hide otherwise valid metadata.
pub(super) fn safe_thumbnail_url(value: Option<String>) -> Option<String> {
    let value = value?;
    if value.len() > 2048 || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return None;
    }
    let rest = value.strip_prefix("https://")?;
    let host = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let url = url::Url::parse(&value).ok()?;
    (THUMBNAIL_HOSTS.contains(&host)
        && url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(value)
}

pub(super) fn valid_yt_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

pub(super) fn valid_yt_artist_id(id: &str) -> bool {
    valid_yt_id(id) && id.strip_prefix("MPLA").unwrap_or(id).starts_with("UC")
}

pub(super) async fn query_artist(origin: &url::Url, id: &str) -> Result<YtArtist, ()> {
    let url = origin
        .join(&format!("/v1/ytmusic/artists/{id}"))
        .map_err(|_| ())?;
    let mut endpoint = Endpoint::from_shared(origin.as_str().to_owned())
        .map_err(|_| ())?
        .connect_timeout(IO_TIMEOUT);
    if origin.scheme() == "https" {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(|_| ())?;
    }
    let channel = endpoint.connect().await.map_err(|_| ())?;
    let request = catalog_request(&url)
        .body(tonic::body::empty_body())
        .map_err(|_| ())?;
    let response = channel.oneshot(request).await.map_err(|_| ())?;
    if !response.status().is_success() {
        return Err(());
    }
    let bytes = to_bytes(Body::new(response.into_body()), MAX_BODY)
        .await
        .map_err(|_| ())?;
    let mut artist: YtArtist = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if artist.source != "ytmusic"
        || artist.browse_id != id
        || artist.complete
        || !valid_text(&artist.name, 512, false)
        || artist.items.len() > 200
    {
        return Err(());
    }
    for item in &artist.items {
        if item.source != "ytmusic"
            || !matches!(item.kind.as_str(), "artist" | "album" | "song" | "video")
            || !valid_yt_id(&item.provider_id)
            || !valid_text(&item.title, 512, false)
            || item
                .artist
                .as_ref()
                .is_some_and(|s| !valid_text(s, 512, true))
            || item
                .album
                .as_ref()
                .is_some_and(|s| !valid_text(s, 512, true))
            || item.video_id.as_deref().is_some_and(|id| !valid_yt_id(id))
            || item
                .music_video_type
                .as_deref()
                .is_some_and(|kind| !valid_text(kind, 64, false))
            || item
                .duration_seconds
                .is_some_and(|duration| duration == 0 || duration > 86400)
            || item.artist_ids.len() > 16
            || item.artist_ids.iter().any(|id| !valid_yt_artist_id(id))
            || item.year.as_ref().is_some_and(|s| !valid_text(s, 32, true))
            || item
                .album_type
                .as_deref()
                .is_some_and(|kind| !matches!(kind, "album" | "single" | "ep"))
        {
            return Err(());
        }
    }
    artist.thumbnail_url = safe_thumbnail_url(artist.thumbnail_url.take());
    for item in &mut artist.items {
        item.thumbnail_url = safe_thumbnail_url(item.thumbnail_url.take());
    }
    Ok(artist)
}

pub(super) fn valid_text(value: &str, max: usize, empty: bool) -> bool {
    value.len() <= max
        && (empty || !value.trim().is_empty())
        && !value.chars().any(char::is_control)
}

fn sanitize(page: UpstreamPage, source: &str, kind: &str) -> Result<Page, ()> {
    let mixed = kind == "mixed";
    if page.source_scope != source || page.results.len() > result_limit(source) {
        return Err(());
    }
    let mut results = Vec::with_capacity(page.results.len());
    for item in page.results {
        let kind = match item.kind.as_str() {
            found @ ("artist" | "album") if mixed => found,
            found if found == kind => kind,
            _ => return Err(()),
        };
        if item.source != source
            || item
                .music_video_type
                .as_deref()
                .is_some_and(|kind| !valid_text(kind, 64, false))
            || item
                .duration_seconds
                .is_some_and(|duration| duration == 0 || duration > 86400)
            || item.artist_ids.len() > 16
            || item.artist_ids.iter().any(|id| !valid_yt_artist_id(id))
            || (kind == "album"
                && source == "musicbrainz"
                && (!valid_album_key(&item.key)
                    || item.key != format!("musicbrainz:global:album:{}", item.provider_id)))
            || (source == "ytmusic" && kind == "artist" && !valid_yt_artist_id(&item.provider_id))
            || (source == "ytmusic"
                && kind == "album"
                && !super::catalog_pages::valid_album_browse_id(&item.provider_id))
            || (source == "ytmusic"
                && item.key != format!("ytmusic:global:{kind}:{}", item.provider_id))
            || !valid_text(&item.provider_id, 128, false)
            || !valid_text(&item.title, 512, false)
            || !valid_text(&item.artist, 512, true)
            || item
                .album
                .as_ref()
                .is_some_and(|s| !valid_text(s, 512, true))
        {
            return Err(());
        }
        results.push(Row {
            key: if kind == "album" && source == "musicbrainz" {
                item.key
            } else {
                String::new()
            },
            kind: mixed.then_some(item.kind),
            provider_id: item.provider_id,
            title: item.title,
            artist: item.artist,
            album: item.album,
            music_video_type: item.music_video_type,
            duration_seconds: item.duration_seconds,
            artist_ids: item.artist_ids,
            thumbnail_url: safe_thumbnail_url(item.thumbnail_url),
            audio_verified: item.audio_verified,
            explicit: item.explicit,
            library: None,
            also: Vec::new(),
        });
    }

    Ok(Page {
        source: source.to_owned(),
        results,
        has_more: page.has_more,
        next: page.next.filter(|token| valid_page(token)),
        corrected: page.corrected.filter(|text| valid_text(text, 256, false)),
    })
}

/// A whole page of the music plugin; Spotify allows no more than ten.
fn result_limit(source: &str) -> usize {
    if source == "ytmusic" {
        20
    } else {
        10
    }
}

/// Internal provider search used by import verification and library links.
pub(super) async fn ytmusic_search(origin: &url::Url, query: &str, kind: &str) -> Result<Page, ()> {
    query_catalog(
        origin,
        &Search {
            query: query.to_owned(),
            source: "ytmusic".to_owned(),
            country: None,
            kind: kind.to_owned(),
            page: None,
        },
    )
    .await
}

async fn query_catalog(origin: &url::Url, search: &Search) -> Result<Page, ()> {
    let mut url = origin.join("/v1/search").map_err(|_| ())?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("q", &search.query)
            .append_pair("source", &search.source)
            .append_pair("limit", &result_limit(&search.source).to_string())
            .append_pair("mode", "lexical");
        if search.kind != "mixed" {
            query.append_pair("kind", &search.kind);
        }
        if let Some(country) = &search.country {
            query.append_pair("country", country);
        }
        if let Some(page) = &search.page {
            query.append_pair("page", page);
        }
    }
    let mut endpoint = Endpoint::from_shared(origin.as_str().to_owned())
        .map_err(|_| ())?
        .connect_timeout(IO_TIMEOUT);
    if origin.scheme() == "https" {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(|_| ())?;
    }
    let channel = endpoint.connect().await.map_err(|_| ())?;
    let request = catalog_request(&url)
        .body(tonic::body::empty_body())
        .map_err(|_| ())?;
    let response = channel.oneshot(request).await.map_err(|_| ())?;
    if !response.status().is_success() {
        return Err(());
    }
    let bytes = to_bytes(Body::new(response.into_body()), MAX_BODY)
        .await
        .map_err(|_| ())?;
    sanitize(
        serde_json::from_slice(&bytes).map_err(|_| ())?,
        &search.source,
        &search.kind,
    )
}

pub(super) async fn search(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(search) = input(raw) else {
        return error(StatusCode::BAD_REQUEST, "Invalid catalog search.");
    };
    let Some(origin) = CATALOG_ORIGIN
        .get_or_init(|| {
            std::env::var("MINT_CATALOG_URL")
                .ok()
                .and_then(|value| origin(&value))
        })
        .as_ref()
    else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Catalog search is not configured.",
        );
    };
    let Ok(_permit) = acquire_slot().await.ok_or(()) else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Catalog search is busy. Try again.",
        );
    };
    match checked_playback_operation(
        &state,
        &session,
        async {
            timeout(Duration::from_secs(12), query_catalog(origin, &search))
                .await
                .map_err(|_| ())?
        },
        |_| {
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Selected provider search is unavailable. Try again later.",
            )
        },
        AUTH,
    )
    .await
    {
        Ok(mut page) => {
            clean_songs::keep(&state.db, session.user_id, &mut page.results, |row| row.explicit).await;
            if search.source == "ytmusic" && search.kind == "song" {
                let rows: Vec<_> = page
                    .results
                    .iter()
                    .map(|row| super::catalog_pages::PageRow {
                        video_id: Some(row.provider_id.as_str()),
                        title: &row.title,
                        artist: Some(row.artist.as_str()),
                        album: row.album.as_deref(),
                        explicit: row.explicit,
                    })
                    .collect();
                // Best effort: search still works when the library lookup fails.
                if let Ok(refs) =
                    super::catalog_pages::library_refs(&state.db, session.user_id, &rows).await
                {
                    drop(rows);
                    for (row, library) in page.results.iter_mut().zip(refs) {
                        row.library = library;
                    }
                }
            }
            if search.source == "ytmusic" {
                let named: Vec<plugins::mixed::Named> = page.results.iter().map(|row| {
                    let song = row.kind.as_deref().unwrap_or(&search.kind) == "song";
                    (row.provider_id.as_str(), row.title.as_str(), song.then_some(row.artist.as_str()), row.album.as_deref().filter(|_| song), row.explicit)
                }).collect();
                let mut also = plugins::mixed::also_of_songs(&state, session.user_id, &named).await;
                for row in &mut page.results {
                    row.also = also.remove(&row.provider_id).unwrap_or_default();
                }
                // Art the catalog lacks is that of a linked plugin's files.
                let bare = |row: &Row| row.thumbnail_url.as_deref().is_none_or(|url| !plugins::links::real_art(url));
                let lacking: Vec<String> = page.results.iter().filter(|row| bare(row)).map(|row| row.provider_id.clone()).collect();
                if !lacking.is_empty() {
                    let arts = plugins::mixed::arts(&state, session.user_id, &lacking).await;
                    for row in page.results.iter_mut().filter(|row| bare(row)) {
                        if let Some(art) = arts.get(&row.provider_id) { row.thumbnail_url = Some(art.clone()); }
                    }
                }
            }
            Json(page).into_response()
        }
        Err(response) => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        routing::{get, post},
        Router,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn example() -> Search {
        input(Some("q=beabadoobee&source=ytmusic".into())).unwrap()
    }

    #[test]
    fn validates_query_and_origin() {
        assert!(origin("http://127.0.0.1:8080").is_some());
        for value in [
            "http://user:pass@localhost",
            "http://localhost/path",
            "http://localhost/?x=1",
            "file:///x",
        ] {
            assert!(origin(value).is_none());
        }
        for value in [
            "q=x&source=ytmusic&source=spotify",
            "q=x&source=spotify",
            "q=x&source=ytmusic&country=us",
            "q=x&source=ytmusic&url=http://evil",
            "q=%00&source=ytmusic",
        ] {
            assert!(input(Some(value.into())).is_none());
        }
        assert!(input(Some("q=x&source=spotify&country=us".into())).is_some());
        let query = input(Some("q=beabadoobee&source=ytmusic&kind=artist".into())).unwrap();
        let result: UpstreamPage = serde_json::from_value(serde_json::json!({
            "query":"beabadoobee","source_scope":"ytmusic","mode":"provider","degraded":false,"group_artists":false,
            "has_more":false,"results":[{"key":"ytmusic:global:artist:UC_fixture","source":"ytmusic","origin":"ytmusic",
                "country":"global","kind":"artist","provider_id":"UC_fixture","title":"beabadoobee","artist":"",
                "genres":[],"url":"https://music.youtube.com/channel/UC_fixture"}]
        })).unwrap();
        let result = sanitize(result, &query.source, &query.kind).unwrap();
        assert_eq!(result.results[0].provider_id, "UC_fixture");

        let query = input(Some("q=beabadoobee&source=ytmusic&kind=album".into())).unwrap();
        let album = |id: &str| -> UpstreamPage {
            serde_json::from_value(serde_json::json!({
                "source_scope":"ytmusic","has_more":false,"results":[{"key":format!("ytmusic:global:album:{id}"),"source":"ytmusic",
                    "kind":"album","provider_id":id,"title":"Beatopia","artist":"beabadoobee","album":null}]
            }))
            .unwrap()
        };
        let result = sanitize(album("MPREb_fixture"), &query.source, &query.kind).unwrap();
        assert_eq!(result.results[0].provider_id, "MPREb_fixture");
        assert!(sanitize(album("UC_not_an_album"), &query.source, &query.kind).is_err());
    }

    #[tokio::test]
    async fn scoped_response_is_bounded_and_redacted() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let app = Router::new().route("/v1/search", get(move |RawQuery(query): RawQuery| {
            let counted = counted.clone();
            async move {
                counted.fetch_add(1, Ordering::SeqCst);
                let query = query.unwrap();
                assert!(query.contains("q=beabadoobee") && query.contains("source=ytmusic") && query.contains("kind=song"));
                Json(serde_json::json!({"source_scope":"ytmusic","has_more":false,"secret":"omit",
                    "results":[{"key":"ytmusic:global:song:abc","source":"ytmusic","kind":"song","provider_id":"abc","title":"Song","artist":"Artist","album":null,"url":"https://example.invalid/?token=secret",
                        "thumbnail_url":"https://lh3.googleusercontent.com/cover=w544-h544-l90-rj"}]}))
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let page = query_catalog(&origin, &example()).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let json = serde_json::to_string(&page).unwrap();
        assert!(json.contains("Song") && !json.contains("secret") && !json.contains("\"url\""));
        assert_eq!(
            page.results[0].thumbnail_url.as_deref(),
            Some("https://lh3.googleusercontent.com/cover=w544-h544-l90-rj")
        );
        task.abort();
        let wrong: UpstreamPage = serde_json::from_value(serde_json::json!({"source_scope":"ytmusic","has_more":false,
            "results":[{"key":"x","source":"spotify","kind":"song","provider_id":"x","title":"Song","artist":"","album":null}]})).unwrap();
        assert!(sanitize(wrong, "ytmusic", "song").is_err());
    }

    #[tokio::test]
    async fn mixed_search_labels_each_row_and_marks_background_lookups() {
        let app = Router::new().route(
            "/v1/search",
            get(|headers: HeaderMap, RawQuery(query): RawQuery| async move {
                let query = query.unwrap();
                assert!(!query.contains("kind=") && query.contains("limit=20"));
                let row = |kind: &str, id: &str| {
                    serde_json::json!({"key":format!("ytmusic:global:{kind}:{id}"),"source":"ytmusic",
                        "kind":kind,"provider_id":id,"title":"Fixture","artist":"","album":null})
                };
                Json(serde_json::json!({"source_scope":"ytmusic","has_more":false,
                    "corrected": if headers.contains_key("x-mint-background") { "background" } else { "listener" },
                    "results":[row("artist", "UC_band"), row("album", "MPREb_album")]}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let search = input(Some("q=x&source=ytmusic&kind=mixed".into())).unwrap();
        assert!(input(Some("q=x&source=musicbrainz&kind=mixed".into())).is_none());
        let page = serde_json::to_value(query_catalog(&origin, &search).await.unwrap()).unwrap();
        assert_eq!(page["results"][0]["kind"], "artist");
        assert_eq!(page["results"][1]["kind"], "album");
        assert_eq!(page["corrected"], "listener");
        let page = in_background(query_catalog(&origin, &search))
            .await
            .unwrap();
        assert_eq!(page.corrected.as_deref(), Some("background"));
        task.abort();
        let song: UpstreamPage = serde_json::from_value(serde_json::json!({"source_scope":"ytmusic","has_more":false,
            "results":[{"key":"ytmusic:global:song:abc","source":"ytmusic","kind":"song","provider_id":"abc","title":"Song","artist":"","album":null}]})).unwrap();
        assert!(sanitize(song, "ytmusic", "mixed").is_err());
    }

    #[tokio::test]
    async fn a_search_goes_on_where_the_page_before_ended() {
        let app = Router::new().route(
            "/v1/search",
            get(|RawQuery(query): RawQuery| async move {
                let last = query.unwrap().contains("page=more%253D");
                Json(serde_json::json!({"source_scope":"ytmusic","has_more":!last,"results":[],
                    "next": if last { None } else { Some("more%3D") }}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let first = query_catalog(&origin, &example()).await.unwrap();
        assert_eq!(first.next.as_deref(), Some("more%3D"));
        let more = input(Some("q=x&source=ytmusic&kind=song&page=more%253D".into())).unwrap();
        assert_eq!(query_catalog(&origin, &more).await.unwrap().next, None);
        task.abort();
        for bad in ["kind=mixed&page=x", "kind=song&page=", "kind=song&page=a%20b"] {
            assert!(input(Some(format!("q=x&source=ytmusic&{bad}"))).is_none());
        }
    }

    #[tokio::test]
    async fn an_abandoned_search_stops_in_the_catalog_too() {
        struct Stopped(Arc<tokio::sync::Notify>);
        impl Drop for Stopped {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }
        let (started, stopped) = (
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        let (entered, left) = (started.clone(), stopped.clone());
        let app = Router::new().route(
            "/v1/search",
            get(move || async move {
                let _stopped = Stopped(left);
                entered.notify_one();
                std::future::pending::<()>().await;
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let search = tokio::spawn(async move { query_catalog(&origin, &example()).await.is_ok() });
        started.notified().await;
        search.abort();
        timeout(Duration::from_secs(5), stopped.notified())
            .await
            .expect("the catalog kept working on an abandoned search");
        server.abort();
    }

    #[test]
    fn thumbnails_are_revalidated_and_invalid_values_become_null() {
        for valid in [
            "https://lh3.googleusercontent.com/a=w544-h544",
            "https://yt3.ggpht.com/a",
            "https://yt3.googleusercontent.com/a",
            "https://i.ytimg.com/vi/AbCdEfGhI_1/hqdefault.jpg?sqp=x",
        ] {
            assert_eq!(
                safe_thumbnail_url(Some(valid.into())).as_deref(),
                Some(valid)
            );
        }
        for invalid in [
            "http://i.ytimg.com/a",
            "https://user@i.ytimg.com/a",
            "https://i.ytimg.com:8443/a",
            "https://i.ytimg.com.evil.example/a",
            "https://evil.example/i.ytimg.com",
            "https://i.ytimg.com/a b",
            "javascript:alert(1)",
        ] {
            assert_eq!(safe_thumbnail_url(Some(invalid.into())), None, "{invalid}");
        }
        assert_eq!(
            safe_thumbnail_url(Some(format!("https://i.ytimg.com/{}", "a".repeat(2048)))),
            None
        );
        let page: UpstreamPage = serde_json::from_value(serde_json::json!({"source_scope":"ytmusic","has_more":false,
            "results":[{"key":"ytmusic:global:song:abc","source":"ytmusic","kind":"song","provider_id":"abc",
                "title":"Song","artist":"","album":null,"thumbnail_url":"https://evil.example/a.jpg"}]})).unwrap();
        let page = sanitize(page, "ytmusic", "song").unwrap();
        assert_eq!(page.results.len(), 1);
        assert_eq!(page.results[0].thumbnail_url, None);
        assert!(serde_json::to_string(&page)
            .unwrap()
            .contains("\"thumbnail_url\":null"));
    }

    #[tokio::test]
    async fn failures_and_oversized_upstream_are_not_forwarded_or_followed() {
        let app = Router::new().route(
            "/v1/search",
            get(|RawQuery(query): RawQuery| async move {
                if query.unwrap().contains("q=large") {
                    (StatusCode::OK, "x".repeat(MAX_BODY + 1)).into_response()
                } else {
                    (
                        StatusCode::FOUND,
                        [(header::LOCATION, "http://127.0.0.1:1/leak")],
                        "upstream-secret",
                    )
                        .into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert!(query_catalog(&origin, &example()).await.is_err());
        let mut large = example();
        large.query = "large".into();
        assert!(query_catalog(&origin, &large).await.is_err());
        task.abort();
    }

    #[tokio::test]
    async fn youtube_artist_detail_preserves_order_and_rejects_mismatched_identity() {
        assert!(valid_yt_artist_id("UC_fixture"));
        assert!(!valid_yt_artist_id("UC_../secret"));
        let app = Router::new().route("/v1/ytmusic/artists/{id}", get(|Path(id): Path<String>| async move {
            let item = serde_json::json!({"source":"ytmusic","kind":"song","provider_id":"video_1",
                "title":"Song","artist":null,"album":null,"thumbnail_url":"https://i.ytimg.com/vi/video_1/hq.jpg"});
            let mut rejected = item.clone();
            rejected["thumbnail_url"] = serde_json::json!("https://evil.example/a.jpg");
            let returned_id = if id == "UC_other" { "UC_changed" } else { &id };
            Json(serde_json::json!({"source":"ytmusic","browse_id":returned_id,"name":"beabadoobee",
                "radio_playlist_id":"not-exposed","complete":false,"items":[item.clone(),rejected],
                "thumbnail_url":"https://yt3.googleusercontent.com/face=w544-h544-p"}))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let artist = query_artist(&origin, "UC_fixture").await.unwrap();
        assert_eq!(artist.items.len(), 2);
        assert_eq!(artist.items[0].provider_id, artist.items[1].provider_id);
        assert_eq!(
            artist.thumbnail_url.as_deref(),
            Some("https://yt3.googleusercontent.com/face=w544-h544-p")
        );
        assert_eq!(
            artist.items[0].thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/vi/video_1/hq.jpg")
        );
        assert_eq!(artist.items[1].thumbnail_url, None);
        assert!(query_artist(&origin, "UC_other").await.is_err());
        task.abort();
    }

    #[tokio::test]
    async fn anonymous_browser_cannot_search_or_hydrate() {
        let state = State {
            db: PgPoolOptions::new()
                .connect_lazy("postgres://unused@127.0.0.1/unused")
                .unwrap(),
            redis: redis::Client::open("redis://127.0.0.1/").unwrap(),
            media: Endpoint::from_static("http://127.0.0.1:50051").connect_lazy(),
            music_dir: "/music".into(),
            acquired_dir: None,
            browser_origins: Arc::new(vec![]),
            password_slots: Arc::new(Semaphore::new(1)),
            login_slots: Arc::new(Semaphore::new(1)),
            stream_slots: Arc::new(Semaphore::new(1)),
            artwork_slots: Arc::new(Semaphore::new(1)),
            dummy_hash: Arc::new(String::new()),
            browser_audio: false,
            browser_queue: false,
            browser_auth: false,
            browser_auth_policy: browser_auth::BrowserAuthPolicy::default(),
            public_library: false,
            trust_proxy: false,
            programs: Default::default(),
            stem: None,
            links: Default::default(),
        };
        let app = router(state);
        for (method, uri) in [
            (Method::GET, "/api/music/catalog/search?q=x&source=ytmusic"),
            (Method::POST, "/api/music/catalog/album"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "private, no-store"
            );
        }
    }

    #[tokio::test]
    async fn hydrate_pins_pages_and_does_not_expose_token_or_upstream_urls() {
        let key = "musicbrainz:global:album:22222222-2222-4222-8222-222222222222";
        let generation = "a".repeat(64);
        let generation_for_server = generation.clone();
        let app = Router::new().route("/v1/albums/hydrate", post(move |headers: HeaderMap, Json(body): Json<serde_json::Value>| {
            let generation = generation_for_server.clone();
            async move {
                assert_eq!(headers[header::AUTHORIZATION], "Bearer local-fixture-token");
                assert_eq!(body["keys"][0], key);
                assert_eq!(body["generation"], generation);
                assert_eq!(body["offset"], 1);
                Json(serde_json::json!({"missing":[],"albums":[{"key":key,"source":"musicbrainz","title":"Album","artist":"Artist",
                    "status":"partial","generation":generation,"release_id":"33333333-3333-4333-8333-333333333333",
                    "release_title":"Album","release_artist_id":null,"artist_identity_status":"missing",
                    "album_revision":"2","replication_sequence":42,"media_count":1,"occurrence_count":2,"offset":1,"next_offset":null,
                    "url":"https://example.invalid/?secret=local-fixture-token","tracks":[{
                        "source":"musicbrainz","provider_id":"55555555-5555-4555-8555-555555555555",
                        "title":"Song","artist":"Artist","disc":1,"position":1,"duration_ms":1000,
                        "medium_id":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","medium_occurrence_count":2,
                        "track_id":"88888888-8888-4888-8888-888888888888","number":"1","is_data_track":false,"is_pregap":false,
                        "track_artist_id":null,"track_artist_identity_status":"missing"}]}]}))
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let request = AlbumRequest {
            key: key.into(),
            generation: Some(generation),
            offset: Some(1),
        };
        let result = hydrate(&origin, "local-fixture-token", &request)
            .await
            .unwrap();
        let text = serde_json::to_string(&result).unwrap();
        assert!(text.contains("Song") && !text.contains("token") && !text.contains("url"));
        let mut wrong = result;
        wrong.generation = Some("b".repeat(64));
        assert!(sanitize_album(
            AlbumPage {
                albums: vec![wrong],
                missing: vec![]
            },
            &request
        )
        .is_err());
        task.abort();
    }
}
