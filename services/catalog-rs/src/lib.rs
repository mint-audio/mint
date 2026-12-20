use axum::{
    extract::{OriginalUri, Path, Query, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    PgPool, Row,
};
use std::{
    future::{Future, IntoFuture},
    str::FromStr,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::Mutex;
use uuid::Uuid;

pub mod bootstrap;
mod bridge;
pub use bridge::{list_library_priorities, update_priorities, PriorityError, PriorityResult};
mod demand;
#[cfg(test)]
mod demand_tests;
#[cfg(test)]
mod grouping_tests;
mod hydrate;
#[cfg(test)]
mod hydrate_tests;
pub mod mirror_snapshot;
#[cfg(test)]
mod provider_isolation_tests;
#[cfg(test)]
mod real_schema_tests;
pub mod spotify;
#[cfg(test)]
mod spotify_search_tests;
pub mod tracklist_evidence;
pub mod worker;
pub mod music;

const MAX_UPSTREAM_BYTES: usize = 512 * 1024;
const MAX_SEARCH_CONCURRENCY: usize = 8;

/// Queues behind in-flight lookups instead of rejecting; only a long stall gives up.
pub(crate) async fn acquire_slot(
    slots: Arc<tokio::sync::Semaphore>,
) -> Option<tokio::sync::OwnedSemaphorePermit> {
    tokio::time::timeout(Duration::from_secs(20), slots.acquire_owned())
        .await
        .ok()?
        .ok()
}
const LEXICAL_POOL: i64 = 1000;

#[derive(Clone)]
pub struct AppState {
    musicbrainz: Option<Arc<MusicBrainz>>,
    database: Option<PgPool>,
    write_database: Option<PgPool>,
    search_slots: Arc<tokio::sync::Semaphore>,
}

impl AppState {
    pub fn new(contact: Option<&str>) -> Result<Self, Box<dyn std::error::Error>> {
        Self::new_with_database(contact, None)
    }

    pub fn new_with_database(
        contact: Option<&str>,
        database_url: Option<&str>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::new_with_database_and_bridge(contact, database_url, false)
    }

    pub fn new_with_database_and_bridge(
        contact: Option<&str>,
        database_url: Option<&str>,
        bridge_writes: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let musicbrainz = match contact {
            None => None,
            Some(contact) => {
                // An operator-supplied contact is required by MusicBrainz, not a credential.
                if contact.is_empty()
                    || contact.len() > 200
                    || contact.chars().any(|c| c.is_control() || c.is_whitespace())
                {
                    return Err("MUSICBRAINZ_CONTACT must be a non-empty contact URL or email without whitespace".into());
                }
                let client = reqwest::Client::builder()
                    .user_agent(format!("MintCatalogFoundation/0.1 ({contact})"))
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(8))
                    .build()?;
                Some(Arc::new(MusicBrainz {
                    client,
                    base: "https://musicbrainz.org/ws/2".into(),
                    next: Mutex::new(Some(Instant::now())),
                }))
            }
        };
        let (database, write_database) = match database_url {
            None => (None, None),
            Some(url) => {
                let options = PgConnectOptions::from_str(url)?;
                let read_pool = PgPoolOptions::new()
                    .max_connections(4)
                    .acquire_timeout(Duration::from_secs(1))
                    .connect_lazy_with(
                        options
                            .clone()
                            .options([("default_transaction_read_only", "on")]),
                    );
                let write_pool = bridge_writes.then(|| {
                    PgPoolOptions::new()
                        .max_connections(2)
                        .acquire_timeout(Duration::from_secs(1))
                        .connect_lazy_with(
                            options.options([("default_transaction_read_only", "off")]),
                        )
                });
                (Some(read_pool), write_pool)
            }
        };
        Ok(Self {
            musicbrainz,
            database,
            write_database,
            search_slots: Arc::new(tokio::sync::Semaphore::new(MAX_SEARCH_CONCURRENCY)),
        })
    }
}

struct MusicBrainz {
    client: reqwest::Client,
    base: String,
    next: Mutex<Option<Instant>>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Artist,
    Album,
    Song,
    /// Only the music plugin has these, and only its search offers them.
    Video,
}
impl Kind {
    fn endpoint(self) -> (&'static str, &'static str) {
        match self {
            Self::Artist => ("artist", "artists"),
            Self::Album => ("release-group", "release-groups"),
            Self::Song | Self::Video => ("recording", "recordings"),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Artist => "artist",
            Self::Album => "album",
            Self::Song => "song",
            Self::Video => "video",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchQuery {
    q: String,
    kind: Option<Kind>,
    source: Option<String>,
    country: Option<String>,
    limit: Option<usize>,
    /// `next` of the page before, for music plugin results of one kind.
    page: Option<String>,
    mode: Option<String>,
    group_artists: Option<bool>,
}

#[derive(Serialize)]
struct Entity {
    key: String,
    source: String,
    origin: String,
    country: String,
    kind: Kind,
    provider_id: String,
    title: String,
    artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    album: Option<String>,
    genres: Vec<String>,
    url: String,
    popularity: Option<f64>,
    observed_at: Option<String>,
    updated_at: Option<String>,
    revision: Option<i64>,
    indexed_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    score: Option<f32>,
}

#[derive(Serialize)]
struct SearchResult<T = Entity> {
    query: String,
    source_scope: &'static str,
    mode: &'static str,
    degraded: bool,
    group_artists: bool,
    results: Vec<T>,
    has_more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    /// A better spelling of `query`, when the provider offers one.
    #[serde(skip_serializing_if = "Option::is_none")]
    corrected: Option<String>,
}

#[derive(Serialize)]
struct SpotifySearchResult {
    #[serde(flatten)]
    search: SearchResult,
    limit: usize,
    offset: u8,
    total: u64,
    market: String,
}

#[derive(Serialize)]
struct EntityDetail {
    entity: Entity,
    #[serde(skip_serializing_if = "Option::is_none")]
    canonical_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    providers: Option<Vec<EntityProvider>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    providers_truncated: Option<bool>,
    edges: Vec<EntityEdge>,
    edges_truncated: bool,
    signals: Vec<EntitySignal>,
    links: Vec<EntityLink>,
    annotations: serde_json::Value,
}

#[derive(Serialize, Clone)]
struct EntityProvider {
    key: String,
    source: String,
    country: String,
    provider_id: String,
    title: String,
    url: String,
}

#[derive(Serialize)]
struct EntityEdge {
    source: String,
    target: String,
    relation: String,
}

#[derive(Serialize)]
struct EntitySignal {
    chart: String,
    rank: Option<i32>,
    signal_kind: Option<String>,
    raw_value: Option<i64>,
    observed_at: String,
}

#[derive(Serialize)]
struct EntityLink {
    provider: String,
    kind: String,
    identifier: String,
    url: String,
    canonical_status: Option<String>,
}

#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    detail: &'static str,
}

fn error(status: StatusCode, code: &'static str, detail: &'static str) -> Response {
    (
        status,
        [("cache-control", "no-store")],
        Json(ErrorBody { code, detail }),
    )
        .into_response()
}
fn invalid(detail: &'static str) -> Response {
    error(StatusCode::UNPROCESSABLE_ENTITY, "invalid_request", detail)
}
fn unavailable(detail: &'static str) -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "provider_unavailable",
        detail,
    )
}

async fn response_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

pub fn app(state: AppState) -> Router {
    app_with_bridge(state, None).expect("disabled bridge configuration is valid")
}

/// Configure Spotify for explicit source-scoped searches on an existing catalog router.
/// The caller must independently verify provider approval and usage rights.
pub fn with_spotify_search(router: Router, access: spotify::SearchAccess) -> Router {
    router.layer(Extension(access))
}

/// A caller marks work nobody is waiting for with this header, so listeners' lookups go first.
const BACKGROUND_HEADER: &str = "x-mint-background";

pub fn with_ytmusic_search(router: Router, access: music::SearchAccess) -> Router {
    let app = router
        .layer(Extension(access.clone()))
        .layer(axum::middleware::from_fn(
            |request: axum::extract::Request, next: axum::middleware::Next| async move {
                if request.headers().contains_key(BACKGROUND_HEADER) {
                    mint_plugin::music::in_background(next.run(request)).await
                } else {
                    next.run(request).await
                }
            },
        ));
    music::keep_popular(app.clone(), &access);
    app
}

pub fn app_with_bridge(state: AppState, token: Option<String>) -> Result<Router, &'static str> {
    app_with_tokens(state, token, None)
}

pub fn app_with_tokens(
    state: AppState,
    token: Option<String>,
    demand_token: Option<String>,
) -> Result<Router, &'static str> {
    app_with_demand(state, token, demand_token, false)
}

pub fn app_with_demand(
    state: AppState,
    token: Option<String>,
    demand_token: Option<String>,
    demand_enabled: bool,
) -> Result<Router, &'static str> {
    if demand_enabled && (demand_token.is_none() || state.write_database.is_none()) {
        return Err("Demand scheduling requires a token and write database");
    }
    let mut router = Router::new()
        .route(
            "/healthz",
            get(|| async { Json(serde_json::json!({"status":"ok"})) }),
        )
        .route("/readyz", get(ready))
        .route("/v1/search", get(search))
        .route("/v1/entities/{key}", get(entity))
        .route("/v1/ytmusic/artists/{id}", get(music::artist))
        .route("/v1/ytmusic/artists/{id}/songs", get(music::artist_songs))
        .route("/v1/ytmusic/artists/{id}/releases", get(music::artist_releases))
        .route("/v1/ytmusic/charts/{slug}", get(music::chart))
        .route("/v1/ytmusic/playlists/{id}", get(music::playlist))
        .route("/v1/ytmusic/albums/{id}", get(music::album))
        .route("/v1/ytmusic/credits/{id}", get(music::credits))
        .route("/v1/ytmusic/lyrics/{id}", get(music::lyrics));
    if let Some(token) = token {
        if !bridge::validate_token(&token) {
            return Err(
                "CATALOG_BRIDGE_TOKEN must contain 32 to 256 printable non-space ASCII characters",
            );
        }
        router = router.merge(bridge::router(token));
    }
    if let Some(token) = demand_token {
        if !bridge::validate_token(&token) {
            return Err(
                "CATALOG_DEMAND_TOKEN must contain 32 to 256 printable non-space ASCII characters",
            );
        }
        router = router.merge(hydrate::router(token.clone()));
        if demand_enabled {
            router = router.merge(demand::router(token));
        }
    }
    Ok(router
        .layer(middleware::from_fn(response_headers))
        .with_state(state))
}

#[derive(Debug)]
pub enum ServiceError {
    Server(std::io::Error),
    Worker(worker::WorkerError),
    UnexpectedServerExit,
    UnexpectedWorkerExit,
    ShutdownTimeout,
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Server(_) => formatter.write_str("catalog HTTP server failed"),
            Self::Worker(error) => write!(formatter, "{error}"),
            Self::UnexpectedServerExit => {
                formatter.write_str("catalog HTTP server exited unexpectedly")
            }
            Self::UnexpectedWorkerExit => {
                formatter.write_str("catalog artist worker exited unexpectedly")
            }
            Self::ShutdownTimeout => formatter.write_str("catalog shutdown timed out"),
        }
    }
}

impl std::error::Error for ServiceError {}

const SERVICE_DRAIN_TIMEOUT: Duration = Duration::from_secs(45);

async fn wait_for_shutdown(mut receiver: tokio::sync::watch::Receiver<bool>) {
    loop {
        if *receiver.borrow() || receiver.changed().await.is_err() {
            return;
        }
    }
}

/// Supervise the HTTP server and optional worker, draining both on shutdown.
pub async fn serve_until<F>(
    listener: tokio::net::TcpListener,
    router: Router,
    artist_worker: Option<worker::ArtistWorker>,
    shutdown: F,
) -> Result<(), ServiceError>
where
    F: Future<Output = ()>,
{
    let (stop, receiver) = tokio::sync::watch::channel(false);
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(wait_for_shutdown(receiver.clone()))
        .into_future();
    let worker = async move {
        match artist_worker {
            Some(worker) => worker.run(receiver).await,
            None => {
                wait_for_shutdown(receiver).await;
                Ok(())
            }
        }
    };
    supervise_roles(stop, server, worker, shutdown, SERVICE_DRAIN_TIMEOUT).await
}

async fn supervise_roles<S, W, H>(
    stop: tokio::sync::watch::Sender<bool>,
    server: S,
    worker: W,
    shutdown: H,
    drain_timeout: Duration,
) -> Result<(), ServiceError>
where
    S: Future<Output = Result<(), std::io::Error>>,
    W: Future<Output = Result<(), worker::WorkerError>>,
    H: Future<Output = ()>,
{
    tokio::pin!(server, worker, shutdown);
    enum First {
        Signal,
        Server(Result<(), std::io::Error>),
        Worker(Result<(), worker::WorkerError>),
    }
    let first = tokio::select! {
        _ = &mut shutdown => First::Signal,
        result = &mut server => First::Server(result),
        result = &mut worker => First::Worker(result),
    };
    let _ = stop.send(true);
    match first {
        First::Signal => {
            let (server_result, worker_result) = tokio::time::timeout(drain_timeout, async {
                tokio::join!(&mut server, &mut worker)
            })
            .await
            .map_err(|_| ServiceError::ShutdownTimeout)?;
            server_result.map_err(ServiceError::Server)?;
            worker_result.map_err(ServiceError::Worker)
        }
        First::Server(result) => {
            let worker_result = tokio::time::timeout(drain_timeout, &mut worker)
                .await
                .map_err(|_| ServiceError::ShutdownTimeout)?;
            result.map_err(ServiceError::Server)?;
            worker_result.map_err(ServiceError::Worker)?;
            Err(ServiceError::UnexpectedServerExit)
        }
        First::Worker(result) => {
            let server_result = tokio::time::timeout(drain_timeout, &mut server)
                .await
                .map_err(|_| ServiceError::ShutdownTimeout)?;
            result.map_err(ServiceError::Worker)?;
            server_result.map_err(ServiceError::Server)?;
            Err(ServiceError::UnexpectedWorkerExit)
        }
    }
}

#[cfg(test)]
mod supervision_tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_cancels_and_drains_both_roles() {
        let (stop, receiver) = tokio::sync::watch::channel(false);
        let worker_receiver = receiver.clone();
        let server = async move {
            wait_for_shutdown(receiver).await;
            Ok(())
        };
        let worker = async move {
            wait_for_shutdown(worker_receiver).await;
            Ok(())
        };
        let result = supervise_roles(
            stop,
            server,
            worker,
            std::future::ready(()),
            Duration::from_secs(1),
        )
        .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn server_failure_cancels_worker_and_propagates() {
        let (stop, receiver) = tokio::sync::watch::channel(false);
        let server = async { Err(std::io::Error::other("synthetic server failure")) };
        let worker = async move {
            wait_for_shutdown(receiver).await;
            Ok(())
        };
        let result = supervise_roles(
            stop,
            server,
            worker,
            std::future::pending(),
            Duration::from_secs(1),
        )
        .await;
        assert!(matches!(result, Err(ServiceError::Server(_))));
    }

    #[tokio::test]
    async fn worker_failure_cancels_server_and_propagates() {
        let (stop, receiver) = tokio::sync::watch::channel(false);
        let server = async move {
            wait_for_shutdown(receiver).await;
            Ok(())
        };
        let worker = async {
            Err(worker::WorkerError::Configuration(
                "synthetic worker failure",
            ))
        };
        let result = supervise_roles(
            stop,
            server,
            worker,
            std::future::pending(),
            Duration::from_secs(1),
        )
        .await;
        assert!(matches!(result, Err(ServiceError::Worker(_))));
    }

    #[tokio::test]
    async fn role_drain_timeout_is_bounded() {
        let (stop, receiver) = tokio::sync::watch::channel(false);
        let server = async move {
            wait_for_shutdown(receiver).await;
            std::future::pending::<Result<(), std::io::Error>>().await
        };
        let worker = async { Ok(()) };
        let result = supervise_roles(
            stop,
            server,
            worker,
            std::future::ready(()),
            Duration::from_millis(10),
        )
        .await;
        assert!(matches!(result, Err(ServiceError::ShutdownTimeout)));
    }
}

async fn ready(State(state): State<AppState>) -> Response {
    let Some(database) = state.database else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [("cache-control", "no-store")],
            Json(serde_json::json!({
                "status": "unavailable",
                "database_search": "unavailable"
            })),
        )
            .into_response();
    };
    match database.begin().await {
        Ok(mut transaction) => {
            let result = async {
                sqlx::query("SET TRANSACTION READ ONLY")
                    .execute(&mut *transaction)
                    .await?;
                sqlx::query("SET LOCAL statement_timeout = '2000ms'")
                    .execute(&mut *transaction)
                    .await?;
                sqlx::query(
                    "SELECT key, source, origin, country, kind, provider_id, title, artist, album, \
                     genres, url, popularity, observed_at, updated_at, revision, indexed_revision, \
                     artist_identity, song_identity, search FROM entities WHERE false",
                )
                    .execute(&mut *transaction)
                    .await?;
                sqlx::query(
                    "SELECT chart, key, weight, rank, signal_kind, raw_value, observed_at \
                     FROM chart_signals WHERE false",
                )
                .execute(&mut *transaction)
                .await?;
                sqlx::query("SELECT source, target, relation FROM edges WHERE false")
                    .execute(&mut *transaction)
                    .await?;
                sqlx::query(
                    "SELECT key, provider, kind, identifier, url, canonical_status \
                     FROM entity_links WHERE false",
                )
                .execute(&mut *transaction)
                .await?;
                sqlx::query("SELECT key, metadata FROM entity_annotations WHERE false")
                    .execute(&mut *transaction)
                    .await?;
                Ok::<_, sqlx::Error>(())
            }
            .await;
            let _ = transaction.rollback().await;
            match result {
                Ok(_) => (
                    [("cache-control", "no-store")],
                    Json(serde_json::json!({
                        "status": "ready",
                        "database_search": "ready"
                    })),
                )
                    .into_response(),
                Err(_) => ready_unavailable(),
            }
        }
        Err(_) => ready_unavailable(),
    }
}

fn ready_unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [("cache-control", "no-store")],
        Json(serde_json::json!({
            "status": "unavailable",
            "database_search": "unavailable"
        })),
    )
        .into_response()
}

async fn search(
    State(state): State<AppState>,
    access: Option<Extension<spotify::SearchAccess>>,
    music_access: Option<Extension<music::SearchAccess>>,
    OriginalUri(uri): OriginalUri,
) -> Response {
    if uri.query().is_some_and(|query| query.len() > 4096) {
        return invalid("Search parameters exceed the size limit");
    }
    let Query(query) = match Query::<SearchQuery>::try_from_uri(&uri) {
        Ok(q) => q,
        Err(_) => return invalid("Invalid search parameters"),
    };
    if query.q.chars().count() > 256 {
        return invalid("Query exceeds 256 characters");
    }
    let text = query.q.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return invalid("Query must contain non-whitespace characters");
    }
    let spotify_search = query.source.as_deref() == Some("spotify");
    let ytmusic_search = query.source.as_deref() == Some("ytmusic");
    let limit = query.limit.unwrap_or(if spotify_search { 10 } else { 20 });
    if spotify_search {
        if !(1..=10).contains(&limit) {
            return invalid("Spotify limit must be between 1 and 10");
        }
        if !matches!(query.kind, Some(Kind::Song)) {
            return invalid("Spotify search requires kind=song");
        }
        if !query
            .country
            .as_deref()
            .is_some_and(|country| country.len() == 2 && valid_country(country))
        {
            return invalid("Spotify search requires a two-letter lowercase market country");
        }
        if query.q.chars().any(char::is_control) || text.len() > 256 {
            return invalid("Invalid Spotify search query");
        }
    } else if !(1..=50).contains(&limit) {
        return invalid("Limit must be between 1 and 50");
    }
    if query.page.is_some() && (!ytmusic_search || query.kind.is_none()) {
        return invalid("This search has no further pages");
    }
    if !ytmusic_search && matches!(query.kind, Some(Kind::Video)) {
        return invalid("Only music search has videos");
    }
    if !matches!(
        query.mode.as_deref(),
        None | Some("hybrid") | Some("lexical")
    ) {
        return invalid("Invalid mode");
    }
    if query
        .country
        .as_deref()
        .is_some_and(|country| !valid_country(country))
    {
        return invalid("Country must be global or a two-letter lowercase code");
    }
    if query.group_artists == Some(true) {
        return invalid("Cross-provider identity grouping is unavailable");
    }
    if let Some(source) = query.source.as_deref() {
        if !valid_provider_name(source) {
            return invalid("Invalid provider");
        }
        if source != "musicbrainz" && source != "spotify" && source != "ytmusic" {
            return unavailable("Provider search is unavailable");
        }
    }
    if !spotify_search
        && query
            .country
            .as_deref()
            .is_some_and(|country| country != "global")
    {
        return invalid("This provider only supports global scope");
    }
    // Music plugin searches take their slot inside the page cache, so only a miss uses capacity.
    let _permit = if ytmusic_search {
        None
    } else {
        match acquire_slot(state.search_slots.clone()).await.ok_or(()) {
            Ok(permit) => Some(permit),
            Err(_) => return unavailable("Search capacity reached"),
        }
    };
    if ytmusic_search {
        let Some(Extension(music)) = music_access.as_ref() else {
            return music::disabled();
        };
        let Some(provider) = music.client().cloned() else {
            return music::disabled();
        };
        if query.q.chars().any(char::is_control) || text.len() > 256 {
            return invalid("Invalid music search request");
        }
        // Without a kind this is one mixed lookup for artists and albums.
        let kind = query.kind.map(|kind| match kind {
            Kind::Artist => mint_plugin::music::MusicKind::Artist,
            Kind::Album => mint_plugin::music::MusicKind::Album,
            Kind::Song => mint_plugin::music::MusicKind::Song,
            Kind::Video => mint_plugin::music::MusicKind::Video,
        });
        let token = query.page;
        let name = query.kind.map_or("mixed", Kind::name);
        let key = music::search_key(name, &text, limit, token.as_deref());
        return music::cached_read(
            music,
            state.search_slots.clone(),
            key,
            music::PAGE_TIMEOUT,
            move || async move {
                let page = match (kind, token) {
                    (Some(kind), Some(token)) => provider.search_more(&token, kind).await?,
                    (Some(kind), None) => provider.search_page(&text, kind).await?,
                    (None, _) => provider.search_mixed(&text).await?,
                };
                let cut = page.items.len() > limit;
                let has_more = page.has_more || cut;
                // Going on after a page that was cut short would skip results.
                let next = page.continuation.filter(|_| !cut);
                let results = page
                    .items
                    .into_iter()
                    .take(limit)
                    .map(music::search_item)
                    .collect::<Vec<_>>();
                serde_json::to_value(SearchResult {
                    query: text,
                    source_scope: "ytmusic",
                    mode: "provider",
                    degraded: false,
                    group_artists: false,
                    results,
                    has_more,
                    next,
                    corrected: page.corrected,
                })
                .map_err(|_| mint_plugin::music::Error::InvalidResponse)
            },
        )
        .await;
    }
    if spotify_search {
        let provider = match access.as_ref().map(|Extension(access)| access.client()) {
            Some(Ok(provider)) => provider,
            Some(Err(error)) => return spotify_error(error),
            None => return spotify_error(spotify::Error::Unconfigured),
        };
        let market = query.country.as_deref().expect("Spotify market validated");
        return match provider.search_tracks(&text, limit as u8, market).await {
            Ok(page) => {
                let results = page
                    .tracks
                    .into_iter()
                    .map(|track| Entity {
                        key: format!("spotify:{market}:song:{}", track.id),
                        source: "spotify".into(),
                        origin: "spotify".into(),
                        country: market.into(),
                        kind: Kind::Song,
                        provider_id: track.id,
                        title: track.name,
                        artist: track
                            .artists
                            .into_iter()
                            .map(|artist| artist.name)
                            .collect::<Vec<_>>()
                            .join(", "),
                        album: Some(track.album.name),
                        genres: Vec::new(),
                        url: track.url,
                        popularity: None,
                        observed_at: None,
                        updated_at: None,
                        revision: None,
                        indexed_revision: None,
                        score: None,
                    })
                    .collect();
                Json(SpotifySearchResult {
                    search: SearchResult {
                        query: text,
                        source_scope: "spotify",
                        mode: "lexical",
                        degraded: true,
                        group_artists: false,
                        results,
                        has_more: page.has_more,
                        next: None,
                        corrected: None,
                    },
                    limit,
                    offset: 0,
                    total: page.total,
                    market: market.into(),
                })
                .into_response()
            }
            Err(error) => spotify_error(error),
        };
    }
    if let Some(database) = state.database {
        return match database_search(
            &database,
            &text,
            query.kind,
            query.source.as_deref(),
            query.country.as_deref(),
            limit,
        )
        .await
        {
            Ok(results) => (
                [("cache-control", "no-store")],
                Json(SearchResult {
                    query: text,
                    source_scope: "musicbrainz",
                    mode: "lexical",
                    degraded: query.mode.as_deref() != Some("lexical"),
                    group_artists: false,
                    results: results.0,
                    has_more: results.1,
                    next: None,
                    corrected: None,
                }),
            )
                .into_response(),
            Err(_) => unavailable("Catalog database search is unavailable"),
        };
    }
    if query.source.as_deref() != Some("musicbrainz") {
        return unavailable(
            "Database search is not configured; MusicBrainz requires explicit selection",
        );
    }
    let Some(kind) = query.kind else {
        return invalid("MusicBrainz search requires a kind");
    };
    let provider = match state.musicbrainz {
        Some(p) => p,
        None => return unavailable("MusicBrainz is not configured"),
    };
    match provider.search(&text, kind, limit).await {
        Ok((results, has_more)) => (
            [("cache-control", "no-store")],
            Json(SearchResult {
                query: text,
                source_scope: "musicbrainz",
                mode: "lexical",
                degraded: query.mode.as_deref() != Some("lexical"),
                group_artists: false,
                results,
                has_more,
                next: None,
                corrected: None,
            }),
        )
            .into_response(),
        Err(detail) => unavailable(detail),
    }
}

fn spotify_error(reason: spotify::Error) -> Response {
    match reason {
        spotify::Error::Disabled => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "spotify_authorization_required",
            "Spotify usage has not been authorized by the operator",
        ),
        spotify::Error::Unconfigured => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "spotify_unconfigured",
            "Spotify credentials are missing or invalid",
        ),
        spotify::Error::InvalidInput => invalid("Invalid Spotify search parameters"),
        spotify::Error::Capacity => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "spotify_busy",
            "Spotify search capacity reached",
        ),
        spotify::Error::Authentication => error(
            StatusCode::BAD_GATEWAY,
            "spotify_authentication_failed",
            "Spotify rejected application authentication or authorization",
        ),
        spotify::Error::RateLimited { retry_after } => {
            let mut response = error(
                StatusCode::TOO_MANY_REQUESTS,
                "spotify_rate_limited",
                "Spotify rate limit reached",
            );
            if let Some(delay) = retry_after {
                let seconds = delay
                    .as_secs()
                    .saturating_add(u64::from(delay.subsec_nanos() != 0));
                if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                    response.headers_mut().insert(header::RETRY_AFTER, value);
                }
            }
            response
        }
        spotify::Error::InvalidResponse | spotify::Error::ResponseTooLarge => error(
            StatusCode::BAD_GATEWAY,
            "spotify_invalid_response",
            "Spotify returned an invalid or oversized response",
        ),
        spotify::Error::Transport | spotify::Error::Upstream { .. } => error(
            StatusCode::BAD_GATEWAY,
            "spotify_unavailable",
            "Spotify is unavailable",
        ),
    }
}

impl MusicBrainz {
    async fn search(
        &self,
        query: &str,
        kind: Kind,
        limit: usize,
    ) -> Result<(Vec<Entity>, bool), &'static str> {
        // Reject excess concurrent work rather than accumulating an unbounded request queue.
        let mut next = self
            .next
            .try_lock()
            .map_err(|_| "MusicBrainz request capacity reached")?;
        if next.is_none_or(|deadline| Instant::now() < deadline) {
            return Err("MusicBrainz rate limit or upstream backoff in effect");
        }
        *next = Some(Instant::now() + Duration::from_secs(1));
        let (endpoint, field) = kind.endpoint();
        let response = self
            .client
            .get(format!("{}/{endpoint}", self.base))
            .query(&[
                ("query", query),
                ("fmt", "json"),
                ("dismax", "true"),
                ("limit", &limit.to_string()),
            ])
            .send()
            .await
            .map_err(|_| "MusicBrainz request failed")?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS
            || response.status() == StatusCode::SERVICE_UNAVAILABLE
        {
            let wait = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(retry_after)
                .unwrap_or(Duration::from_secs(60))
                .max(Duration::from_secs(1));
            *next = Instant::now().checked_add(wait);
            return Err("MusicBrainz is throttled or unavailable");
        }
        if !response.status().is_success() {
            return Err("MusicBrainz returned an error");
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_UPSTREAM_BYTES as u64)
        {
            return Err("MusicBrainz response exceeded the size limit");
        }
        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "MusicBrainz response failed")?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_UPSTREAM_BYTES {
                return Err("MusicBrainz response exceeded the size limit");
            }
            bytes.extend_from_slice(&chunk);
        }
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| "MusicBrainz returned invalid JSON")?;
        let count = value
            .get("count")
            .and_then(|x| x.as_u64())
            .ok_or("MusicBrainz response is missing count")?;
        let rows = value
            .get(field)
            .and_then(|x| x.as_array())
            .ok_or("MusicBrainz response is missing results")?;
        if rows.len() > limit || count < rows.len() as u64 {
            return Err("MusicBrainz returned too many results");
        }
        let mut results = Vec::with_capacity(rows.len());
        for row in rows {
            results.push(parse_row(row, kind)?);
        }
        Ok((results, count > rows.len() as u64))
    }
}

fn retry_after(value: &str) -> Option<Duration> {
    value
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
        .or_else(|| {
            httpdate::parse_http_date(value)
                .ok()
                .map(|date| date.duration_since(SystemTime::now()).unwrap_or_default())
        })
}

fn valid_country(country: &str) -> bool {
    country == "global"
        || (country.len() == 2 && country.bytes().all(|byte| byte.is_ascii_lowercase()))
}

fn valid_provider_name(source: &str) -> bool {
    !source.is_empty()
        && source.len() <= 50
        && source.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn valid_musicbrainz_key(key: &str) -> bool {
    let mut parts = key.split(':');
    let (Some(source), Some(country), Some(kind), Some(id)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    source == "musicbrainz"
        && country == "global"
        && matches!(kind, "artist" | "album" | "song")
        && bridge::valid_mbid(id)
        && parts.next().is_none()
}

fn valid_musicbrainz_identity(
    key: &str,
    country: &str,
    kind: Kind,
    provider_id: &str,
    url: &str,
) -> bool {
    valid_musicbrainz_key(key)
        && country == "global"
        && key == format!("musicbrainz:global:{}:{provider_id}", kind.name())
        && url
            == format!(
                "https://musicbrainz.org/{}/{provider_id}",
                kind.endpoint().0
            )
}

fn valid_musicbrainz_entity(entity: &Entity) -> bool {
    entity.source == "musicbrainz"
        && entity.origin == "musicbrainz"
        && valid_musicbrainz_identity(
            &entity.key,
            &entity.country,
            entity.kind,
            &entity.provider_id,
            &entity.url,
        )
}

async fn entity(State(state): State<AppState>, Path(key): Path<String>) -> Response {
    if key.len() > 150 {
        return invalid("Entity key exceeds 150 characters");
    }
    let Some((source, _)) = key.split_once(':') else {
        return invalid("Invalid entity key");
    };
    if !valid_provider_name(source) {
        return invalid("Invalid provider");
    }
    if source != "musicbrainz" {
        return unavailable("Provider entity details are unavailable");
    }
    if !valid_musicbrainz_key(&key) {
        return invalid("Invalid MusicBrainz entity key");
    }
    let Ok(_permit) = acquire_slot(state.search_slots.clone()).await.ok_or(()) else {
        return unavailable("Search capacity reached");
    };
    let Some(database) = state.database else {
        return unavailable("Catalog database search is not configured");
    };
    match database_entity(&database, &key).await {
        Ok(Some(detail)) => ([("cache-control", "no-store")], Json(detail)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            [("cache-control", "no-store")],
            Json(ErrorBody {
                code: "not_found",
                detail: "Entity not found",
            }),
        )
            .into_response(),
        Err(_) => unavailable("Catalog entity lookup is unavailable"),
    }
}

async fn database_entity(pool: &PgPool, key: &str) -> Result<Option<EntityDetail>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("SET LOCAL statement_timeout = '2000ms'")
        .execute(&mut *transaction)
        .await?;
    let row = sqlx::query(
        r#"
        SELECT e.key, e.source, e.origin, e.country, e.kind, e.provider_id, e.title,
               e.artist, e.album, e.genres, e.url,
               NULL::double precision AS popularity,
               e.observed_at::text AS observed_at, e.updated_at::text AS updated_at,
               e.revision, e.indexed_revision
          FROM entities e
         WHERE e.key COLLATE "C" = $1 COLLATE "C"
           AND e.source COLLATE "C" = 'musicbrainz'
           AND e.origin COLLATE "C" = 'musicbrainz'
        "#,
    )
    .bind(key)
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(row) = row else {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM entities WHERE key COLLATE \"C\" = $1 COLLATE \"C\")",
        )
        .bind(key)
        .fetch_one(&mut *transaction)
        .await?;
        transaction.rollback().await?;
        if exists {
            return Err(sqlx::Error::Protocol(
                "Catalog entity provenance is unavailable".into(),
            ));
        }
        return Ok(None);
    };
    let kind = parse_kind(&row.try_get::<String, _>("kind")?)?;
    let entity = Entity {
        key: bounded_text(row.try_get("key")?, 150)?,
        source: bounded_text(row.try_get("source")?, 50)?,
        origin: bounded_text(row.try_get("origin")?, 50)?,
        country: bounded_text(row.try_get("country")?, 10)?,
        kind,
        provider_id: bounded_text(row.try_get("provider_id")?, 128)?,
        title: bounded_text(row.try_get("title")?, 1000)?,
        artist: bounded_text(row.try_get("artist")?, 1000)?,
        album: Some(bounded_text(row.try_get("album")?, 1000)?),
        genres: row.try_get("genres")?,
        url: bounded_text(row.try_get("url")?, 2048)?,
        popularity: row.try_get("popularity")?,
        observed_at: Some(bounded_text(row.try_get("observed_at")?, 64)?),
        updated_at: Some(bounded_text(row.try_get("updated_at")?, 64)?),
        revision: row.try_get("revision")?,
        indexed_revision: row.try_get("indexed_revision")?,
        score: None,
    };
    if !valid_musicbrainz_entity(&entity)
        || entity.genres.len() > 50
        || entity.popularity.is_some_and(|value| !value.is_finite())
        || entity
            .genres
            .iter()
            .any(|genre| genre.chars().count() > 100)
    {
        return Err(sqlx::Error::Protocol(
            "Catalog entity exceeds the response budget".into(),
        ));
    }

    let edge_rows = sqlx::query(
        r#"
        SELECT edge.source, edge.target, edge.relation
          FROM edges edge
          JOIN entities source_entity ON source_entity.key = edge.source
          JOIN entities target_entity ON target_entity.key = edge.target
         WHERE (edge.source = $1 OR edge.target = $1)
           AND source_entity.source COLLATE "C" = 'musicbrainz'
           AND source_entity.origin COLLATE "C" = 'musicbrainz'
           AND target_entity.source COLLATE "C" = 'musicbrainz'
           AND target_entity.origin COLLATE "C" = 'musicbrainz'
           AND source_entity.key = source_entity.source || ':' || source_entity.country || ':'
               || source_entity.kind || ':' || source_entity.provider_id
           AND target_entity.key = target_entity.source || ':' || target_entity.country || ':'
               || target_entity.kind || ':' || target_entity.provider_id
         ORDER BY edge.source, edge.target
         LIMIT 101
        "#,
    )
    .bind(key)
    .fetch_all(&mut *transaction)
    .await?;
    let edges_truncated = edge_rows.len() > 100;
    let edges = edge_rows
        .into_iter()
        .take(100)
        .map(|row| {
            let edge = EntityEdge {
                source: bounded_text(row.try_get("source")?, 150)?,
                target: bounded_text(row.try_get("target")?, 150)?,
                relation: bounded_text(row.try_get("relation")?, 20)?,
            };
            if !valid_musicbrainz_key(&edge.source) || !valid_musicbrainz_key(&edge.target) {
                return Err(sqlx::Error::Protocol(
                    "Catalog edge identity is inconsistent".into(),
                ));
            }
            Ok(edge)
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;

    let signals = Vec::new();

    let links = sqlx::query(
        "SELECT provider, kind, identifier, url, canonical_status FROM entity_links \
         WHERE key = $1 AND provider = $2 AND $2 = $3 \
           AND kind IN ('artist', 'album', 'song') \
         ORDER BY provider, kind, identifier LIMIT 100",
    )
    .bind(key)
    .bind(&entity.source)
    .bind(&entity.origin)
    .fetch_all(&mut *transaction)
    .await?
    .into_iter()
    .map(|row| {
        let link = EntityLink {
            provider: bounded_text(row.try_get("provider")?, 50)?,
            kind: bounded_text(row.try_get("kind")?, 20)?,
            identifier: bounded_text(row.try_get("identifier")?, 128)?,
            url: bounded_text(row.try_get("url")?, 2048)?,
            canonical_status: row
                .try_get::<Option<String>, _>("canonical_status")?
                .map(|value| bounded_text(value, 50))
                .transpose()?,
        };
        let kind = parse_kind(&link.kind)?;
        if link.provider != "musicbrainz"
            || !bridge::valid_mbid(&link.identifier)
            || link.url
                != format!(
                    "https://musicbrainz.org/{}/{}",
                    kind.endpoint().0,
                    link.identifier
                )
        {
            return Err(sqlx::Error::Protocol(
                "Catalog link identity is inconsistent".into(),
            ));
        }
        Ok(link)
    })
    .collect::<Result<Vec<_>, sqlx::Error>>()?;

    let metadata = if entity.source == "musicbrainz" && entity.origin == "musicbrainz" {
        sqlx::query(
            "SELECT metadata FROM entity_annotations WHERE key = $1 \
             AND octet_length(metadata::text) <= 65536",
        )
        .bind(key)
        .fetch_optional(&mut *transaction)
        .await?
        .map(|row| row.try_get::<serde_json::Value, _>("metadata"))
        .transpose()?
        .filter(|value| {
            value
                .get("discovery_source")
                .and_then(serde_json::Value::as_str)
                == Some("musicbrainz_dump")
        })
        .map(|value| {
            for (name, expected) in [
                (
                    "landing_url",
                    "https://musicbrainz.org/doc/Development/JSON_Data_Dumps",
                ),
                (
                    "license_url",
                    "https://musicbrainz.org/doc/About/Data_License",
                ),
            ] {
                if value
                    .get(name)
                    .is_some_and(|field| field.as_str() != Some(expected))
                {
                    return Err(sqlx::Error::Protocol(
                        "Catalog annotation provenance is inconsistent".into(),
                    ));
                }
            }
            const FIELDS: &[&str] = &[
                "discovery_source",
                "landing_url",
                "core_data_license",
                "genre_data_license",
                "license_url",
                "genre_count",
                "genres_truncated",
                "all_genres",
                "disambiguation",
                "video",
                "duration_ms",
                "primary_type",
                "secondary_types",
                "aliases",
                "aliases_truncated",
            ];
            let mut filtered = serde_json::Map::new();
            for field in FIELDS {
                if let Some(value) = value.get(*field) {
                    filtered.insert((*field).to_owned(), value.clone());
                }
            }
            Ok(serde_json::Value::Object(filtered))
        })
        .transpose()?
        .unwrap_or_else(|| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };

    // Legacy canonical groups may have been linked through excluded providers.
    let canonical_id = match kind {
        Kind::Artist | Kind::Song if entity.source == entity.origin => Some(format!(
            "{}:{}:{}",
            entity.source,
            kind.name(),
            entity.provider_id
        )),
        _ => None,
    };
    let group_rows = if let Some(identity) = canonical_id.as_ref() {
        let query = match kind {
            Kind::Artist => {
                "SELECT key, source, country, provider_id, title, url FROM entities \
                 WHERE artist_identity = $1 AND source = $2 \
                 AND origin = source \
                 ORDER BY key LIMIT 101"
            }
            Kind::Song => {
                "SELECT key, source, country, provider_id, title, url FROM entities \
                 WHERE song_identity = $1 AND source = $2 \
                 AND origin = source \
                 ORDER BY key LIMIT 101"
            }
            Kind::Album | Kind::Video => unreachable!(),
        };
        sqlx::query(query)
            .bind(identity)
            .bind(&entity.source)
            .fetch_all(&mut *transaction)
            .await?
    } else {
        Vec::new()
    };
    let providers_truncated = canonical_id.as_ref().map(|_| group_rows.len() > 100);
    let providers = group_rows
        .into_iter()
        .take(100)
        .map(|row| {
            let provider = EntityProvider {
                key: bounded_text(row.try_get("key")?, 150)?,
                source: bounded_text(row.try_get("source")?, 50)?,
                country: bounded_text(row.try_get("country")?, 10)?,
                provider_id: bounded_text(row.try_get("provider_id")?, 128)?,
                title: bounded_text(row.try_get("title")?, 1000)?,
                url: bounded_text(row.try_get("url")?, 2048)?,
            };
            if provider.source != "musicbrainz"
                || !valid_musicbrainz_identity(
                    &provider.key,
                    &provider.country,
                    kind,
                    &provider.provider_id,
                    &provider.url,
                )
            {
                return Err(sqlx::Error::Protocol(
                    "Catalog provider identity is inconsistent".into(),
                ));
            }
            Ok(provider)
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    let providers = canonical_id.as_ref().map(|_| providers);
    transaction.rollback().await?;
    Ok(Some(EntityDetail {
        entity,
        canonical_id,
        providers,
        providers_truncated,
        edges,
        edges_truncated,
        signals,
        links,
        annotations: metadata,
    }))
}

async fn database_search(
    pool: &PgPool,
    query: &str,
    kind: Option<Kind>,
    source: Option<&str>,
    country: Option<&str>,
    limit: usize,
) -> Result<(Vec<Entity>, bool), sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("SET LOCAL statement_timeout = '2000ms'")
        .execute(&mut *transaction)
        .await?;
    let rows = sqlx::query(
        r#"
        WITH pool AS MATERIALIZED (
            SELECT e.key, e.search,
                   NULL::double precision AS popularity
              FROM entities e
             WHERE e.search @@ websearch_to_tsquery('simple', $1)
               AND e.source COLLATE "C" = 'musicbrainz'
               AND e.origin COLLATE "C" = 'musicbrainz'
               AND ($2::text IS NULL OR e.kind = $2)
               AND ($3::text IS NULL OR e.source = $3)
               AND ($4::text IS NULL OR e.country = $4)
             ORDER BY e.key
             LIMIT $5
        )
        SELECT e.key, e.source, e.origin, e.country, e.kind, e.provider_id, e.title,
               e.artist, e.album, e.genres, e.url, pool.popularity,
               e.observed_at::text AS observed_at, e.updated_at::text AS updated_at,
               e.revision, e.indexed_revision,
               ts_rank_cd(pool.search, websearch_to_tsquery('simple', $1)) AS score
          FROM pool
          JOIN entities e USING (key)
         ORDER BY score DESC, pool.key
          LIMIT $6
        "#,
    )
    .bind(query)
    .bind(kind.map(Kind::name))
    .bind(source)
    .bind(country)
    .bind(LEXICAL_POOL)
    .bind((limit + 1) as i64)
    .fetch_all(&mut *transaction)
    .await?;
    transaction.rollback().await?;
    let has_more = rows.len() > limit;
    let mut results = Vec::with_capacity(rows.len().min(limit));
    for (index, row) in rows.into_iter().enumerate() {
        let lexical_score: f32 = row.try_get("score")?;
        let entity = Entity {
            key: bounded_text(row.try_get("key")?, 150)?,
            source: bounded_text(row.try_get("source")?, 50)?,
            origin: bounded_text(row.try_get("origin")?, 50)?,
            country: bounded_text(row.try_get("country")?, 10)?,
            kind: parse_kind(&row.try_get::<String, _>("kind")?)?,
            provider_id: bounded_text(row.try_get("provider_id")?, 128)?,
            title: bounded_text(row.try_get("title")?, 1000)?,
            artist: bounded_text(row.try_get("artist")?, 1000)?,
            album: Some(bounded_text(row.try_get("album")?, 1000)?),
            genres: row.try_get("genres")?,
            url: bounded_text(row.try_get("url")?, 2048)?,
            popularity: row.try_get("popularity")?,
            observed_at: Some(bounded_text(row.try_get("observed_at")?, 64)?),
            updated_at: Some(bounded_text(row.try_get("updated_at")?, 64)?),
            revision: row.try_get("revision")?,
            indexed_revision: row.try_get("indexed_revision")?,
            score: Some(
                ((1_000_000.0 / (61 + index) as f64).round_ties_even() / 1_000_000.0) as f32,
            ),
        };
        if !valid_musicbrainz_entity(&entity)
            || entity.genres.len() > 50
            || entity
                .genres
                .iter()
                .any(|genre| genre.chars().count() > 100)
            || entity.popularity.is_some_and(|value| !value.is_finite())
            || !lexical_score.is_finite()
        {
            return Err(sqlx::Error::Protocol(
                "Catalog search result exceeded its response bounds".into(),
            ));
        }
        if index < limit {
            results.push(entity);
        }
    }
    Ok((results, has_more))
}

fn bounded_text(value: String, max_chars: usize) -> Result<String, sqlx::Error> {
    if value.chars().count() > max_chars {
        return Err(sqlx::Error::Protocol(
            "Catalog search result exceeded its response bounds".into(),
        ));
    }
    Ok(value)
}

fn parse_kind(value: &str) -> Result<Kind, sqlx::Error> {
    match value {
        "artist" => Ok(Kind::Artist),
        "album" => Ok(Kind::Album),
        "song" => Ok(Kind::Song),
        _ => Err(sqlx::Error::Protocol(
            "Catalog entity has an unsupported kind".into(),
        )),
    }
}

fn parse_row(row: &serde_json::Value, kind: Kind) -> Result<Entity, &'static str> {
    let raw_id = row
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or("MusicBrainz result has an invalid ID")?;
    let id = Uuid::parse_str(raw_id)
        .map_err(|_| "MusicBrainz result has an invalid ID")?
        .to_string();
    if !raw_id.eq_ignore_ascii_case(&id) {
        return Err("MusicBrainz result has a noncanonical ID");
    }
    let title_key = if matches!(kind, Kind::Artist) {
        "name"
    } else {
        "title"
    };
    let title = row
        .get(title_key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty() && s.chars().count() <= 1000)
        .ok_or("MusicBrainz result has an invalid title")?
        .to_string();
    let mut artist = String::new();
    if !matches!(kind, Kind::Artist) {
        if let Some(credits) = row.get("artist-credit") {
            let credits = credits
                .as_array()
                .ok_or("MusicBrainz result has invalid credits")?;
            if credits.len() > 50 {
                return Err("MusicBrainz result has too many credits");
            }
            for credit in credits {
                let name = credit
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or("MusicBrainz result has invalid credits")?;
                let join = credit
                    .get("joinphrase")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                artist.push_str(name);
                artist.push_str(join);
                if artist.chars().count() > 1000 {
                    return Err("MusicBrainz result has oversized credits");
                }
            }
        }
    }
    let (endpoint, _) = kind.endpoint();
    Ok(Entity {
        key: format!("musicbrainz:global:{}:{id}", kind.name()),
        source: "musicbrainz".into(),
        origin: "musicbrainz".into(),
        country: "global".into(),
        kind,
        provider_id: id.clone(),
        title,
        artist,
        album: None,
        genres: Vec::new(),
        url: format!("https://musicbrainz.org/{endpoint}/{id}"),
        popularity: None,
        observed_at: None,
        updated_at: None,
        revision: None,
        indexed_revision: None,
        score: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;

    async fn call(app: Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let res = app
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 1_000_000).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    async fn bridge_call(app: Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let res = app
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header("authorization", format!("Bearer {}", "t".repeat(40)))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 1_000_000).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn bridge_is_opt_in_and_rejects_invalid_configuration() {
        let state = AppState::new(None).unwrap();
        assert!(app_with_bridge(state.clone(), Some("short".into())).is_err());
        let response = app(state)
            .oneshot(
                Request::builder()
                    .uri("/v1/artists/11111111-1111-4111-8111-111111111111/albums")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn error_responses_are_not_cached() {
        let response = app(AppState::new(None).unwrap())
            .oneshot(
                Request::builder()
                    .uri("/unknown")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
    }

    async fn fixture(status: StatusCode, body: &'static str) -> AppState {
        let upstream =
            Router::new().fallback(move || async move { (status, [("retry-after", "90")], body) });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        AppState {
            musicbrainz: Some(Arc::new(MusicBrainz {
                client: reqwest::Client::new(),
                base: format!("http://{address}"),
                next: Mutex::new(Some(Instant::now())),
            })),
            database: None,
            write_database: None,
            search_slots: Arc::new(tokio::sync::Semaphore::new(MAX_SEARCH_CONCURRENCY)),
        }
    }

    #[tokio::test]
    async fn contract_converts_all_three_entity_kinds_without_identity_inference() {
        let cases = [
            (
                "artist",
                r#"{"count":1,"artists":[{"id":"00112233-4455-6677-8899-aabbccddeeff","name":"Example Artist"}]}"#,
                "Example Artist",
                "",
                "artist",
            ),
            (
                "album",
                r#"{"count":2,"release-groups":[{"id":"00112233-4455-6677-8899-aabbccddeeff","title":"Example Album","artist-credit":[{"name":"One","joinphrase":" & "},{"name":"Two"}]}]}"#,
                "Example Album",
                "One & Two",
                "release-group",
            ),
            (
                "song",
                r#"{"count":1,"recordings":[{"id":"00112233-4455-6677-8899-aabbccddeeff","title":"Example Song","artist-credit":[{"name":"Example Artist"}]}]}"#,
                "Example Song",
                "Example Artist",
                "recording",
            ),
        ];
        for (kind, body, title, artist, path) in cases {
            let state = fixture(StatusCode::OK, body).await;
            let (status, result) = call(app(state), &format!("/v1/search?q=Example&kind={kind}&source=musicbrainz&limit=1&mode=hybrid&group_artists=false")).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(result["mode"], "lexical");
            assert_eq!(result["degraded"], true);
            assert_eq!(result["results"][0]["title"], title);
            assert_eq!(result["results"][0]["artist"], artist);
            assert_eq!(
                result["results"][0]["key"],
                format!("musicbrainz:global:{kind}:00112233-4455-6677-8899-aabbccddeeff")
            );
            assert_eq!(
                result["results"][0]["provider_id"],
                "00112233-4455-6677-8899-aabbccddeeff"
            );
            assert_eq!(
                result["results"][0]["url"],
                format!("https://musicbrainz.org/{path}/00112233-4455-6677-8899-aabbccddeeff")
            );
            assert_eq!(result["has_more"], kind == "album");
        }
    }

    #[tokio::test]
    async fn allowlist_validation_and_unavailability_are_not_empty_successes() {
        let state = AppState::new(None).unwrap();
        let (ready_status, ready_body) = call(app(state.clone()), "/readyz").await;
        assert_eq!(ready_status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(ready_body["database_search"], "unavailable");
        for (uri, status) in [
            ("/v1/search?q=x&kind=song", StatusCode::SERVICE_UNAVAILABLE),
            (
                "/v1/search?q=x&kind=song&source=spotify&country=us",
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                "/v1/search?q=x&kind=song&source=soundcloud",
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                "/v1/search?q=x&kind=song&source=ytmusic",
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                "/v1/search?q=x&kind=song&source=musicbrainz",
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                "/v1/search?q=x&kind=song&source=deezer",
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                "/v1/search?q=x&source=musicbrainz",
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                "/v1/search?q=%20%20&kind=song",
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                "/v1/search?q=x&kind=song&limit=51",
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                "/v1/search?q=x&kind=song&source=musicbrainz&country=us",
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                "/v1/search?q=x&kind=song&source=musicbrainz&group_artists=true",
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
        ] {
            assert_eq!(call(app(state.clone()), uri).await.0, status, "{uri}");
        }
        assert_eq!(
            call(
                app(state),
                &format!("/v1/search?q={}&kind=song", "a".repeat(257))
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[tokio::test]
    async fn upstream_failures_invalid_rows_and_backoff_are_explicit() {
        let state = fixture(StatusCode::SERVICE_UNAVAILABLE, "busy").await;
        assert_eq!(
            call(
                app(state.clone()),
                "/v1/search?q=x&kind=song&source=musicbrainz"
            )
            .await
            .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(
            state
                .musicbrainz
                .as_ref()
                .unwrap()
                .next
                .lock()
                .await
                .unwrap()
                .duration_since(Instant::now())
                > Duration::from_secs(80)
        );
        assert_eq!(
            call(app(state), "/v1/search?q=x&kind=song&source=musicbrainz")
                .await
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        let state = fixture(
            StatusCode::OK,
            r#"{"count":1,"recordings":[{"id":"wrong","title":"test"}]}"#,
        )
        .await;
        assert_eq!(
            call(app(state), "/v1/search?q=x&kind=song&source=musicbrainz")
                .await
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        let state = fixture(StatusCode::OK, r#"{"count":0,"recordings":[]}"#).await;
        let (status, body) = call(
            app(state),
            "/v1/search?q=x&kind=song&source=musicbrainz&mode=lexical",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["results"], serde_json::json!([]));
        assert_eq!(body["degraded"], false);
    }

    #[tokio::test]
    async fn request_uses_correct_resource_and_encoded_plain_search_parameters() {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let sender = Arc::new(Mutex::new(Some(sender)));
        let upstream = Router::new().fallback(move |uri: axum::http::Uri| {
            let sender = sender.clone();
            async move {
                if let Some(sender) = sender.lock().await.take() {
                    let _ = sender.send(uri);
                }
                r#"{"count":0,"recordings":[]}"#
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let state = AppState {
            musicbrainz: Some(Arc::new(MusicBrainz {
                client: reqwest::Client::new(),
                base: format!("http://{address}"),
                next: Mutex::new(Some(Instant::now())),
            })),
            database: None,
            write_database: None,
            search_slots: Arc::new(tokio::sync::Semaphore::new(MAX_SEARCH_CONCURRENCY)),
        };
        assert_eq!(
            call(
                app(state),
                "/v1/search?q=AC%2FDC%20%26%20friends&kind=song&source=musicbrainz&limit=2"
            )
            .await
            .0,
            StatusCode::OK
        );
        let uri = receiver.await.unwrap();
        assert_eq!(uri.path(), "/recording");
        let url = reqwest::Url::parse(&format!("http://localhost{uri}")).unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(params["query"], "AC/DC & friends");
        assert_eq!(params["dismax"], "true");
        assert_eq!(params["fmt"], "json");
        assert_eq!(params["limit"], "2");
    }

    #[tokio::test]
    async fn oversized_upstream_response_is_rejected() {
        let upstream = Router::new().fallback(|| async { "x".repeat(MAX_UPSTREAM_BYTES + 1) });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let state = AppState {
            musicbrainz: Some(Arc::new(MusicBrainz {
                client: reqwest::Client::new(),
                base: format!("http://{address}"),
                next: Mutex::new(Some(Instant::now())),
            })),
            database: None,
            write_database: None,
            search_slots: Arc::new(tokio::sync::Semaphore::new(MAX_SEARCH_CONCURRENCY)),
        };
        let (status, body) = call(app(state), "/v1/search?q=x&kind=song&source=musicbrainz").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            body["detail"],
            "MusicBrainz response exceeded the size limit"
        );
    }

    #[test]
    fn retry_after_supports_seconds_and_http_dates() {
        assert_eq!(retry_after("90"), Some(Duration::from_secs(90)));
        let date = httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(120));
        assert!(retry_after(&date).unwrap() > Duration::from_secs(110));
        assert!(retry_after("invalid").is_none());
    }

    #[tokio::test]
    async fn database_failure_is_not_a_success_or_musicbrainz_fallback() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let hits = Arc::new(AtomicUsize::new(0));
        let observed_hits = hits.clone();
        let upstream = Router::new().fallback(move || {
            let hits = observed_hits.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                r#"{"count":0,"recordings":[]}"#
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let mut state = AppState::new_with_database(
            None,
            Some("postgres://catalog:catalog@127.0.0.1:1/mint_catalog_rs_test"),
        )
        .unwrap();
        state.musicbrainz = Some(Arc::new(MusicBrainz {
            client: reqwest::Client::new(),
            base: format!("http://{address}"),
            next: Mutex::new(Some(Instant::now())),
        }));
        let router = app(state);

        let (ready_status, ready_body) = call(router.clone(), "/readyz").await;
        assert_eq!(ready_status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(ready_body["database_search"], "unavailable");
        let (search_status, search_body) = call(
            router,
            "/v1/search?q=x&kind=song&source=musicbrainz&mode=lexical",
        )
        .await;
        assert_eq!(search_status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(search_body["code"], "provider_unavailable");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
    async fn postgres_search_filters_sources_binds_parameters_and_pages() {
        let url = std::env::var("MINT_CATALOG_RS_TEST_DATABASE_URL")
            .expect("set only for a disposable PostgreSQL test database");
        let options = PgConnectOptions::from_str(&url).unwrap();
        assert_eq!(
            options.get_host(),
            "127.0.0.1",
            "integration test must connect through numeric IPv4 loopback"
        );
        crate::real_schema_tests::assert_fixture_database(options.get_database());

        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await
            .unwrap();
        let schema = format!("mint_catalog_rs_fixture_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let setup_pool = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone().options([("search_path", schema.as_str())]))
            .await
            .unwrap();
        sqlx::query(
            r#"
            CREATE TABLE entities (
                key text PRIMARY KEY, source text NOT NULL, origin text NOT NULL,
                country text NOT NULL, kind text NOT NULL, provider_id text NOT NULL,
                title text NOT NULL, artist text NOT NULL, album text NOT NULL,
                genres text[] NOT NULL, url text NOT NULL, popularity double precision NOT NULL,
                observed_at timestamptz NOT NULL, updated_at timestamptz NOT NULL,
                revision bigint NOT NULL, indexed_revision bigint,
                artist_identity text GENERATED ALWAYS AS (
                    CASE WHEN kind = 'artist' THEN source || ':artist:' || provider_id END
                ) STORED,
                song_identity text GENERATED ALWAYS AS (
                    CASE WHEN kind = 'song' THEN source || ':song:' || provider_id END
                ) STORED,
                document text NOT NULL,
                search tsvector GENERATED ALWAYS AS (to_tsvector('simple', document)) STORED
            )
            "#,
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE chart_signals (\
                 chart text NOT NULL, key text NOT NULL REFERENCES entities(key) ON DELETE CASCADE, \
                 rank integer NOT NULL CHECK (rank BETWEEN 1 AND 100), \
                 weight double precision NOT NULL, signal_kind text NOT NULL DEFAULT 'rank', \
                 raw_value bigint, observed_at timestamptz NOT NULL DEFAULT now(), \
                 PRIMARY KEY (chart, key)\
             )",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE edges (\
             source text NOT NULL REFERENCES entities(key) ON DELETE CASCADE, \
             target text NOT NULL, relation text NOT NULL CHECK (relation IN ('artist', 'album')), \
             PRIMARY KEY (source, target)\
         )",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE entity_links (\
             key text NOT NULL REFERENCES entities(key) ON DELETE CASCADE, \
             provider text NOT NULL, kind text NOT NULL, identifier text NOT NULL, \
             url text NOT NULL, canonical_status text NOT NULL DEFAULT 'unreviewed', \
             PRIMARY KEY (key, provider, kind, identifier)\
         )",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE entity_annotations (\
             key text PRIMARY KEY REFERENCES entities(key) ON DELETE CASCADE, \
             metadata jsonb NOT NULL\
         )",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
        "CREATE TABLE canonical_artists (identity text PRIMARY KEY, canonical_id text NOT NULL)",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE canonical_songs (identity text PRIMARY KEY, canonical_id text NOT NULL)",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        for (index, (source, origin)) in [
            ("spotify", "spotify"),
            ("soundcloud", "soundcloud"),
            ("ytmusic", "ytmusic"),
            ("ytmusic", "ytmusic"),
            ("musicbrainz", "musicbrainz"),
            ("youtube", "youtube"),
            ("apple", "apple"),
            ("deezer", "deezer"),
            ("musicbrainz", "listenbrainz"),
            ("ytmusic", "spotify"),
        ]
        .into_iter()
        .enumerate()
        {
            let country = if index == 3 { "us" } else { "global" };
            let id = match index {
                4 => "88888888-8888-4888-8888-888888888888".to_owned(),
                8 => "99999999-9999-4999-8999-999999999999".to_owned(),
                _ => index.to_string(),
            };
            let key = format!("{source}:{country}:song:{id}");
            let url = if source == "musicbrainz" {
                format!("https://musicbrainz.org/recording/{id}")
            } else {
                "https://example.test/song".to_owned()
            };
            sqlx::query(
                r#"
                INSERT INTO entities
                    (key, source, origin, country, kind, provider_id, title, artist, album,
                     genres, url, popularity, observed_at, updated_at, revision, indexed_revision,
                     document)
                VALUES ($1, $2, $3, $4, 'song', $5, 'Night Song', 'Example Artist',
                        'Night Album', ARRAY['rock'], $6,
                        $7, now(), now(), $8, $8, 'song Night Song Example Artist Night Album rock')
                "#,
            )
            .bind(key)
            .bind(source)
            .bind(origin)
            .bind(country)
            .bind(id)
            .bind(url)
            .bind(index as f64)
            .bind(index as i64)
            .execute(&setup_pool)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO chart_signals (chart, key, rank, weight) VALUES \
             ('ytm-chart:global', 'ytmusic:global:song:2', 1, 5), \
             ('lb-chart:global', 'musicbrainz:global:song:88888888-8888-4888-8888-888888888888', 1, 1000), \
             ('ytm-chart:global', 'ytmusic:global:song:9', 1, 1000)",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO edges (source, target, relation) VALUES \
             ('ytmusic:global:song:2', 'ytmusic:us:song:3', 'artist'), \
             ('musicbrainz:global:song:88888888-8888-4888-8888-888888888888', 'apple:global:song:6', 'album')",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO entity_links (key, provider, kind, identifier, url, canonical_status) VALUES \
             ('ytmusic:global:song:2', 'ytmusic', 'song', 'yt-video', 'https://music.youtube.com/watch?v=yt-video', 'accepted'), \
             ('ytmusic:global:song:2', 'discogs', 'song', 'discogs-id', 'https://discogs.com/release/1', 'unreviewed'), \
             ('musicbrainz:global:song:88888888-8888-4888-8888-888888888888', 'musicbrainz', 'song', '88888888-8888-4888-8888-888888888888', 'https://musicbrainz.org/recording/88888888-8888-4888-8888-888888888888', 'accepted'), \
             ('musicbrainz:global:song:88888888-8888-4888-8888-888888888888', 'discogs', 'song', 'discogs-id', 'https://discogs.com/release/1', 'unreviewed')",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO entity_annotations (key, metadata) VALUES \
             ('musicbrainz:global:song:88888888-8888-4888-8888-888888888888', '{\"discovery_source\":\"musicbrainz_dump\",\"core_data_license\":\"CC0-1.0\",\"external_provider\":\"discogs\"}'), \
             ('ytmusic:global:song:2', '{\"discovery_source\":\"musicbrainz_dump\",\"core_data_license\":\"CC0-1.0\"}')",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO canonical_songs (identity, canonical_id) VALUES \
             ('musicbrainz:song:88888888-8888-4888-8888-888888888888', 'ytmusic:song:2'), \
             ('ytmusic:song:2', 'ytmusic:song:2'), \
             ('ytmusic:song:3', 'ytmusic:song:2'), \
             ('apple:song:6', 'ytmusic:song:2')",
        )
        .execute(&setup_pool)
        .await
        .unwrap();

        for (kind, id, origin) in [
            (
                "artist",
                "11111111-1111-4111-8111-111111111111",
                "musicbrainz",
            ),
            (
                "album",
                "22222222-2222-4222-8222-222222222222",
                "musicbrainz",
            ),
            (
                "song",
                "33333333-3333-4333-8333-333333333333",
                "musicbrainz",
            ),
            (
                "song",
                "44444444-4444-4444-8444-444444444444",
                "musicbrainz",
            ),
            (
                "song",
                "55555555-5555-4555-8555-555555555555",
                "listenbrainz",
            ),
            (
                "artist",
                "66666666-6666-4666-8666-666666666666",
                "listenbrainz",
            ),
        ] {
            let resource = match kind {
                "album" => "release-group",
                "song" => "recording",
                _ => "artist",
            };
            sqlx::query(
                "INSERT INTO entities \
                 (key, source, origin, country, kind, provider_id, title, artist, album, \
                  genres, url, popularity, observed_at, updated_at, revision, indexed_revision, document) \
                 VALUES ($1, 'musicbrainz', $2, 'global', $3, $4, 'Bridge Fixture', \
                  'Fixture Artist', '', ARRAY[]::text[], $5, 0, now(), now(), 1, 1, 'bridge fixture')",
            )
            .bind(format!("musicbrainz:global:{kind}:{id}"))
            .bind(origin)
            .bind(kind)
            .bind(id)
            .bind(format!("https://musicbrainz.org/{resource}/{id}"))
            .execute(&setup_pool)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO edges (source, target, relation) VALUES \
             ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222', 'musicbrainz:global:artist:11111111-1111-4111-8111-111111111111', 'artist'), \
             ('musicbrainz:global:song:33333333-3333-4333-8333-333333333333', 'musicbrainz:global:album:22222222-2222-4222-8222-222222222222', 'album'), \
             ('musicbrainz:global:song:44444444-4444-4444-8444-444444444444', 'musicbrainz:global:album:22222222-2222-4222-8222-222222222222', 'album'), \
             ('musicbrainz:global:song:55555555-5555-4555-8555-555555555555', 'musicbrainz:global:album:22222222-2222-4222-8222-222222222222', 'album')",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO entities \
             (key, source, origin, country, kind, provider_id, title, artist, album, genres, url, \
              popularity, observed_at, updated_at, revision, indexed_revision, document) \
             VALUES ('apple:global:song:forged', 'musicbrainz', 'musicbrainz', 'global', \
              'song', 'forged', 'Forged', 'Fixture', '', ARRAY[]::text[], \
              'https://example.test/forged', 0, now(), now(), 1, 1, 'forged identity')",
        )
        .execute(&setup_pool)
        .await
        .unwrap();

        let database = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(1))
            .connect_with(options.options([
                ("search_path", schema.as_str()),
                ("default_transaction_read_only", "on"),
            ]))
            .await
            .unwrap();
        let mut state = AppState::new(None).unwrap();
        state.database = Some(database.clone());
        let database = state.database.as_ref().unwrap().clone();
        let direct_search =
            database_search(&database, "night", Some(Kind::Song), None, None, 2).await;
        assert!(direct_search.is_ok(), "{:?}", direct_search.err());
        let bridge_router = app_with_bridge(state.clone(), Some("t".repeat(40))).unwrap();
        let router = app(state);
        let (ready_status, ready_body) = call(router.clone(), "/readyz").await;
        assert_eq!(ready_status, StatusCode::OK);
        assert_eq!(ready_body["database_search"], "ready");

        let (status, _) = call(
            bridge_router.clone(),
            "/v1/artists/11111111-1111-4111-8111-111111111111/albums",
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, album_page) = bridge_call(
            bridge_router.clone(),
            "/v1/artists/11111111-1111-4111-8111-111111111111/albums?limit=1",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(album_page["items"].as_array().unwrap().len(), 1);
        assert_eq!(
            album_page["items"][0]["id"],
            "22222222-2222-4222-8222-222222222222"
        );
        assert!(album_page["next_cursor"].is_null());

        let (status, first_page) = bridge_call(
            bridge_router.clone(),
            "/v1/albums/22222222-2222-4222-8222-222222222222/recordings?limit=1",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            first_page["items"][0]["id"],
            "33333333-3333-4333-8333-333333333333"
        );
        assert_eq!(first_page["next_cursor"], first_page["items"][0]["id"]);
        let (status, second_page) = bridge_call(
            bridge_router.clone(),
            "/v1/albums/22222222-2222-4222-8222-222222222222/recordings?limit=1&after=33333333-3333-4333-8333-333333333333",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            second_page["items"][0]["id"],
            "44444444-4444-4444-8444-444444444444"
        );
        assert!(second_page["next_cursor"].is_null());
        let (status, _) = bridge_call(
            bridge_router.clone(),
            "/v1/albums/99999999-9999-4999-8999-999999999999/recordings",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = bridge_call(
            bridge_router.clone(),
            "/v1/artists/66666666-6666-4666-8666-666666666666/albums",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        sqlx::query(
            "UPDATE entities SET url = 'https://example.test/invalid' \
             WHERE key = 'musicbrainz:global:album:22222222-2222-4222-8222-222222222222'",
        )
        .execute(&setup_pool)
        .await
        .unwrap();
        let (status, _) = bridge_call(
            bridge_router,
            "/v1/artists/11111111-1111-4111-8111-111111111111/albums",
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

        let (status, page) = call(
            router.clone(),
            "/v1/search?q=night&kind=song&limit=2&mode=lexical",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["results"].as_array().unwrap().len(), 1);
        assert_eq!(page["source_scope"], "musicbrainz");
        assert_eq!(page["mode"], "lexical");
        assert_eq!(page["degraded"], false);
        assert_eq!(page["has_more"], false);
        assert_eq!(page["results"][0]["genres"], serde_json::json!(["rock"]));
        assert!(page["results"][0]["score"].is_number());
        assert!((page["results"][0]["score"].as_f64().unwrap() - 0.016393).abs() < 0.0000001);
        assert_eq!(page["results"][0]["source"], "musicbrainz");
        assert_eq!(page["results"][0]["origin"], "musicbrainz");
        assert!(page["results"][0]["popularity"].is_null());

        let (status, all_allowed) = call(
            router.clone(),
            "/v1/search?q=night&kind=song&limit=50&mode=lexical",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(all_allowed["results"].as_array().unwrap().len(), 1);
        assert!(all_allowed["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["source"] == "musicbrainz" && row["origin"] == "musicbrainz"));
        let (status, mixed_detail) =
            call(router.clone(), "/v1/entities/ytmusic:global:song:9").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(mixed_detail["code"], "provider_unavailable");

        let (status, ytm_detail) = call(router.clone(), "/v1/entities/ytmusic:global:song:2").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(ytm_detail["code"], "provider_unavailable");

        let (status, mb_detail) = call(
            router.clone(),
            "/v1/entities/musicbrainz:global:song:88888888-8888-4888-8888-888888888888",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(mb_detail["entity"]["popularity"].is_null());
        assert!(mb_detail["edges"].as_array().unwrap().is_empty());
        assert!(mb_detail["signals"].as_array().unwrap().is_empty());
        assert_eq!(mb_detail["links"].as_array().unwrap().len(), 1);
        assert_eq!(mb_detail["links"][0]["provider"], "musicbrainz");
        assert_eq!(
            mb_detail["annotations"]["discovery_source"],
            "musicbrainz_dump"
        );
        assert!(mb_detail["annotations"].get("external_provider").is_none());
        assert_eq!(
            mb_detail["canonical_id"],
            "musicbrainz:song:88888888-8888-4888-8888-888888888888"
        );
        assert_eq!(mb_detail["providers"].as_array().unwrap().len(), 1);
        assert_eq!(
            mb_detail["providers"][0]["key"],
            "musicbrainz:global:song:88888888-8888-4888-8888-888888888888"
        );

        let (status, _) = call(router.clone(), "/v1/entities/apple:global:song:6").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let (status, _) = call(router.clone(), "/v1/entities/apple:global:song:forged").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let (status, _) = call(router.clone(), "/v1/search?q=forged&mode=lexical").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

        let (status, scoped) = call(
            router.clone(),
            "/v1/search?q=night&kind=song&source=ytmusic&country=global&limit=5",
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(scoped["code"], "ytmusic_disabled");
        let (status, _) = call(
            router.clone(),
            "/v1/search?q=night&kind=song&source=ytmusic&country=us&limit=5",
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let (status, hybrid) =
            call(router.clone(), "/v1/search?q=night&kind=song&mode=hybrid").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(hybrid["mode"], "lexical");
        assert_eq!(hybrid["degraded"], true);

        let (status, injected) = call(
            router.clone(),
            "/v1/search?q=unmatchable%27%20OR%20TRUE%20--&mode=lexical",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(injected["results"].as_array().unwrap().is_empty());

        let (status, _) = call(
            router.clone(),
            "/v1/search?q=night&source=apple%27%20OR%20TRUE&mode=lexical",
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        let write_attempt = sqlx::query("DELETE FROM entities WHERE key = 'spotify:global:song:0'")
            .execute(&database)
            .await;
        assert!(write_attempt.is_err());

        sqlx::query("DROP TABLE chart_signals")
            .execute(&setup_pool)
            .await
            .unwrap();
        let (ready_status, ready_body) = call(router, "/readyz").await;
        assert_eq!(ready_status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(ready_body["database_search"], "unavailable");
        database.close().await;
        setup_pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}
