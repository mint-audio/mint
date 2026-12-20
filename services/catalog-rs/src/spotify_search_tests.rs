use super::*;
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::task::JoinHandle;

const ID: &str = "0123456789ABCDEFGHIJKL";
const ARTIST_ID: &str = "artist0123456789ABCDEF";
const ALBUM_ID: &str = "album0123456789ABCDEFG";

#[derive(Default)]
struct Calls {
    token: AtomicUsize,
    search: AtomicUsize,
    leaked: AtomicUsize,
    other: AtomicUsize,
    database: AtomicUsize,
    token_mode: AtomicUsize,
}

struct TestServers {
    provider: std::net::SocketAddr,
    other: std::net::SocketAddr,
    database: std::net::SocketAddr,
    calls: Arc<Calls>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for TestServers {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

async fn servers() -> TestServers {
    let calls = Arc::new(Calls::default());
    let provider = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_addr = provider.local_addr().unwrap();
    let other = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other_addr = other.local_addr().unwrap();
    let database = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let database_addr = database.local_addr().unwrap();
    let mock = Router::new()
        .route("/api/token", post(token))
        .route("/v1/search", get(provider_search))
        .route("/leak", get(leak).post(leak))
        .with_state(calls.clone());
    let other_calls = calls.clone();
    let other_mock = Router::new().fallback(move || {
        let calls = other_calls.clone();
        async move {
            calls.other.fetch_add(1, Ordering::SeqCst);
            StatusCode::INTERNAL_SERVER_ERROR
        }
    });
    let database_calls = calls.clone();
    let tasks = vec![
        tokio::spawn(async move { axum::serve(provider, mock).await.unwrap() }),
        tokio::spawn(async move { axum::serve(other, other_mock).await.unwrap() }),
        tokio::spawn(async move {
            while let Ok((socket, _)) = database.accept().await {
                database_calls.database.fetch_add(1, Ordering::SeqCst);
                drop(socket);
            }
        }),
    ];
    TestServers {
        provider: provider_addr,
        other: other_addr,
        database: database_addr,
        calls,
        tasks,
    }
}

async fn token(State(calls): State<Arc<Calls>>, headers: HeaderMap, body: String) -> Response {
    assert_eq!(
        headers[header::AUTHORIZATION],
        "Basic dGVzdC1pZDp0ZXN0LXNlY3JldA=="
    );
    assert_eq!(body, "grant_type=client_credentials");
    let count = calls.token.fetch_add(1, Ordering::SeqCst) + 1;
    match calls.token_mode.load(Ordering::SeqCst) {
        1 => (StatusCode::UNAUTHORIZED, "test-secret").into_response(),
        2 => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "9")],
            "test-secret",
        )
            .into_response(),
        _ => (
            StatusCode::OK,
            format!(r#"{{"access_token":"token{count}","token_type":"Bearer","expires_in":3600}}"#),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct ProviderQuery {
    q: String,
    r#type: String,
    market: String,
    limit: u8,
    offset: u8,
}

fn track() -> serde_json::Value {
    serde_json::json!({
        "id": ID,
        "name": "Fixture Song",
        "artists": [
            {"id": ARTIST_ID, "name": "Fixture Artist"},
            {"id": "artist1123456789ABCDEF", "name": "Guest"}
        ],
        "album": {"id": ALBUM_ID, "name": "Fixture Album"},
        "duration_ms": 1234,
        "external_urls": {"spotify": format!("https://open.spotify.com/track/{ID}")}
    })
}

fn page(limit: u8, total: u64, items: Vec<serde_json::Value>) -> serde_json::Value {
    let next = if total > u64::from(limit) {
        Some("https://api.spotify.com/v1/search?offset=1")
    } else {
        None
    };
    serde_json::json!({
        "tracks": {"items": items, "limit": limit, "offset": 0, "total": total, "next": next}
    })
}

async fn provider_search(
    State(calls): State<Arc<Calls>>,
    Query(query): Query<ProviderQuery>,
    headers: HeaderMap,
) -> Response {
    assert_eq!(query.r#type, "track");
    assert_eq!(query.market, "US");
    assert_eq!(query.offset, 0);
    let auth = headers[header::AUTHORIZATION].to_str().unwrap();
    assert!(auth == "Bearer token1" || auth == "Bearer token2");
    calls.search.fetch_add(1, Ordering::SeqCst);
    match query.q.as_str() {
        "refresh" if auth == "Bearer token1" => (StatusCode::UNAUTHORIZED, "").into_response(),
        "throttle" => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "12")],
            "test-secret",
        )
            .into_response(),
        "unavailable" => (StatusCode::SERVICE_UNAVAILABLE, "test-secret").into_response(),
        "redirect" => (StatusCode::FOUND, [(header::LOCATION, "/leak")], "").into_response(),
        "malformed" => {
            Json(page(query.limit, 2, vec![track(), serde_json::json!({})])).into_response()
        }
        "partial" => Json(page(query.limit, 2, vec![track()])).into_response(),
        "bad-link" => {
            let mut item = track();
            item["external_urls"]["spotify"] = "https://example.test/track/1".into();
            Json(page(query.limit, 1, vec![item])).into_response()
        }
        "oversized" => (StatusCode::OK, "x".repeat(256 * 1024 + 1)).into_response(),
        "more" => Json(page(query.limit, 2, vec![track()])).into_response(),
        _ => Json(page(query.limit, 1, vec![track()])).into_response(),
    }
}

async fn leak(State(calls): State<Arc<Calls>>) -> StatusCode {
    calls.leaked.fetch_add(1, Ordering::SeqCst);
    StatusCode::OK
}

fn state(servers: &TestServers) -> AppState {
    let database = format!("postgres://unused@{}/catalog", servers.database);
    let mut state = AppState::new_with_database(None, Some(&database)).unwrap();
    state.musicbrainz = Some(Arc::new(MusicBrainz {
        client: reqwest::Client::builder().no_proxy().build().unwrap(),
        base: format!("http://{}", servers.other),
        next: Mutex::new(Some(Instant::now())),
    }));
    state
}

fn mock_access(servers: &TestServers) -> spotify::SearchAccess {
    let client = spotify::Spotify::for_test(
        Some(spotify::UsageRightsConfirmed::after_independent_verification()),
        Some(spotify::Credentials::new("test-id".into(), "test-secret".into()).unwrap()),
        servers.provider,
    )
    .unwrap();
    spotify::SearchAccess::from_test_client(client)
}

struct Catalog {
    address: std::net::SocketAddr,
    task: JoinHandle<()>,
    client: reqwest::Client,
}

impl Drop for Catalog {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Catalog {
    async fn start(router: Router) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            address,
            task,
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap(),
        }
    }

    async fn get(&self, query: &str) -> (StatusCode, HeaderMap, serde_json::Value) {
        let response = self
            .client
            .get(format!("http://{}/v1/search?{query}", self.address))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        let body = response.text().await.unwrap();
        assert!(!body.contains("test-secret"));
        assert!(!body.contains("test-id"));
        assert!(!body.contains("token1"));
        (status, headers, serde_json::from_str(&body).unwrap())
    }
}

fn assert_no_other_calls(servers: &TestServers) {
    assert_eq!(servers.calls.other.load(Ordering::SeqCst), 0);
    assert_eq!(servers.calls.database.load(Ordering::SeqCst), 0);
    assert_eq!(servers.calls.leaked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn spotify_search_is_explicit_and_never_uses_historical_rows() {
    let servers = servers().await;
    let catalog = Catalog::start(app(state(&servers))).await;
    let (status, _, body) = catalog
        .get("q=fixture&source=spotify&kind=song&country=us")
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["code"], "spotify_unconfigured");
    assert_eq!(servers.calls.token.load(Ordering::SeqCst), 0);
    assert_no_other_calls(&servers);

    for (rights, id, secret, code) in [
        (
            None,
            Some("test-id"),
            Some("test-secret"),
            "spotify_authorization_required",
        ),
        (Some("true"), Some("test-id"), None, "spotify_unconfigured"),
        (
            Some("true"),
            Some("test-id"),
            Some(""),
            "spotify_unconfigured",
        ),
    ] {
        let access = spotify::SearchAccess::from_operator_credentials(
            spotify::usage_rights_setting(rights).unwrap(),
            id.map(str::to_owned),
            secret.map(str::to_owned),
        );
        let catalog = Catalog::start(with_spotify_search(app(state(&servers)), access)).await;
        let (status, _, body) = catalog
            .get("q=fixture&source=spotify&kind=song&country=us")
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["code"], code);
    }
    assert_eq!(servers.calls.token.load(Ordering::SeqCst), 0);
    assert_no_other_calls(&servers);
}

#[tokio::test]
async fn spotify_search_preserves_envelope_and_attribution_without_other_sources() {
    let servers = servers().await;
    let catalog = Catalog::start(with_spotify_search(
        app(state(&servers)),
        mock_access(&servers),
    ))
    .await;
    let (status, _, body) = catalog
        .get("q=fixture&source=spotify&kind=song&country=us&limit=2&mode=hybrid")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["query"], "fixture");
    assert_eq!(body["source_scope"], "spotify");
    assert_eq!(body["mode"], "lexical");
    assert_eq!(body["degraded"], true);
    assert_eq!(body["group_artists"], false);
    assert_eq!(body["limit"], 2);
    assert_eq!(body["offset"], 0);
    assert_eq!(body["total"], 1);
    assert_eq!(body["market"], "us");
    assert_eq!(body["has_more"], false);
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    let row = &results[0];
    assert_eq!(row["key"], format!("spotify:us:song:{ID}"));
    assert_eq!(row["provider_id"], ID);
    assert_eq!(row["source"], "spotify");
    assert_eq!(row["origin"], "spotify");
    assert_eq!(row["country"], "us");
    assert_eq!(row["kind"], "song");
    assert_eq!(row["title"], "Fixture Song");
    assert_eq!(row["artist"], "Fixture Artist, Guest");
    assert_eq!(row["album"], "Fixture Album");
    assert_eq!(row["url"], format!("https://open.spotify.com/track/{ID}"));
    let (status, _, more) = catalog
        .get("q=more&source=spotify&kind=song&country=us&limit=1")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(more["has_more"], true);
    assert_eq!(more["total"], 2);
    let (status, _, default_limit) = catalog
        .get("q=fixture&source=spotify&kind=song&country=us")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(default_limit["limit"], 10);
    assert_no_other_calls(&servers);
}

#[tokio::test]
async fn spotify_search_validates_before_egress() {
    let servers = servers().await;
    let catalog = Catalog::start(with_spotify_search(
        app(state(&servers)),
        mock_access(&servers),
    ))
    .await;
    for query in [
        "q=x&source=spotify&kind=artist&country=us",
        "q=x&source=spotify&country=us",
        "q=x&source=spotify&kind=song",
        "q=x&source=spotify&kind=song&country=global",
        "q=x&source=spotify&kind=song&country=US",
        "q=x&source=spotify&kind=song&country=us&limit=0",
        "q=x&source=spotify&kind=song&country=us&limit=11",
        "q=x&source=spotify&kind=song&country=us&group_artists=true",
        "q=x%0Asecret&source=spotify&kind=song&country=us",
        "q=%20%20&source=spotify&kind=song&country=us",
        "q=x&source=spotify&kind=song&country=us&unrecognized=1",
    ] {
        assert_eq!(catalog.get(query).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let long = format!("q={}&source=spotify&kind=song&country=us", "x".repeat(257));
    assert_eq!(catalog.get(&long).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    let oversized_parameters =
        format!("q={}&source=spotify&kind=song&country=us", "x".repeat(4097));
    assert_eq!(
        catalog.get(&oversized_parameters).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(servers.calls.token.load(Ordering::SeqCst), 0);
    assert_no_other_calls(&servers);
}

#[tokio::test]
async fn spotify_refresh_errors_and_partial_pages_are_explicit() {
    let servers = servers().await;
    servers.calls.token_mode.store(1, Ordering::SeqCst);
    let bad_credentials = Catalog::start(with_spotify_search(
        app(state(&servers)),
        mock_access(&servers),
    ))
    .await;
    let (status, _, body) = bad_credentials
        .get("q=x&source=spotify&kind=song&country=us")
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["code"], "spotify_authentication_failed");

    servers.calls.token_mode.store(2, Ordering::SeqCst);
    let throttled = Catalog::start(with_spotify_search(
        app(state(&servers)),
        mock_access(&servers),
    ))
    .await;
    let (status, headers, body) = throttled
        .get("q=x&source=spotify&kind=song&country=us")
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(headers[header::RETRY_AFTER], "9");
    assert_eq!(body["code"], "spotify_rate_limited");

    servers.calls.token.store(0, Ordering::SeqCst);
    servers.calls.token_mode.store(0, Ordering::SeqCst);
    let catalog = Catalog::start(with_spotify_search(
        app(state(&servers)),
        mock_access(&servers),
    ))
    .await;
    let (status, _, _) = catalog
        .get("q=refresh&source=spotify&kind=song&country=us&limit=1")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(servers.calls.token.load(Ordering::SeqCst), 2);
    for (query, expected_status, code) in [
        (
            "unavailable",
            StatusCode::BAD_GATEWAY,
            "spotify_unavailable",
        ),
        ("redirect", StatusCode::BAD_GATEWAY, "spotify_unavailable"),
        (
            "malformed",
            StatusCode::BAD_GATEWAY,
            "spotify_invalid_response",
        ),
        (
            "partial",
            StatusCode::BAD_GATEWAY,
            "spotify_invalid_response",
        ),
        (
            "bad-link",
            StatusCode::BAD_GATEWAY,
            "spotify_invalid_response",
        ),
        (
            "oversized",
            StatusCode::BAD_GATEWAY,
            "spotify_invalid_response",
        ),
        (
            "throttle",
            StatusCode::TOO_MANY_REQUESTS,
            "spotify_rate_limited",
        ),
    ] {
        let (status, headers, body) = catalog
            .get(&format!(
                "q={query}&source=spotify&kind=song&country=us&limit=2"
            ))
            .await;
        assert_eq!(status, expected_status, "{query}");
        assert_eq!(body["code"], code, "{query}");
        if query == "throttle" {
            assert_eq!(headers[header::RETRY_AFTER], "12");
        }
    }
    let calls = servers.calls.search.load(Ordering::SeqCst);
    let (status, _, body) = catalog
        .get("q=again&source=spotify&kind=song&country=us&limit=1")
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "spotify_rate_limited");
    assert_eq!(servers.calls.search.load(Ordering::SeqCst), calls);
    assert_no_other_calls(&servers);
}
