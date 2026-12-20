#[path = "../src/spotify.rs"]
mod spotify;

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde::Deserialize;
use spotify::{Credentials, Error, SearchAccess, Spotify, UsageRightsConfirmed};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

#[derive(Default)]
struct Mock {
    tokens: AtomicUsize,
    searches: AtomicUsize,
    active: AtomicUsize,
    max_active: AtomicUsize,
    redirects: AtomicUsize,
    mode: AtomicUsize,
}
struct Server {
    address: std::net::SocketAddr,
    state: Arc<Mock>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn server() -> Server {
    let state = Arc::new(Mock::default());
    let app = Router::new()
        .route("/api/token", post(token))
        .route("/v1/search", get(search))
        .route("/leak", get(leak).post(leak))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Server {
        address,
        state,
        task,
    }
}
fn credentials() -> Credentials {
    Credentials::new("test-id".into(), "test-secret".into()).unwrap()
}
fn client(server: &Server) -> Spotify {
    Spotify::for_test(
        Some(UsageRightsConfirmed::after_independent_verification()),
        Some(credentials()),
        server.address,
    )
    .unwrap()
}

async fn token(State(s): State<Arc<Mock>>, headers: HeaderMap, body: String) -> Response {
    assert_eq!(
        headers.get(header::AUTHORIZATION).unwrap(),
        "Basic dGVzdC1pZDp0ZXN0LXNlY3JldA=="
    );
    assert_eq!(body, "grant_type=client_credentials");
    let count = s.tokens.fetch_add(1, Ordering::SeqCst) + 1;
    match s.mode.load(Ordering::SeqCst) {
        1 => (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, "7")], "").into_response(),
        2 => (StatusCode::UNAUTHORIZED, "").into_response(),
        3 => (StatusCode::OK, "not json").into_response(),
        4 => (StatusCode::OK, "x".repeat(16 * 1024 + 1)).into_response(),
        5 => (StatusCode::FOUND, [(header::LOCATION, "/leak")], "").into_response(),
        6 => (StatusCode::OK, "{\"access_token\":\"bad token\",\"token_type\":\"Bearer\",\"expires_in\":3600}".to_string()).into_response(),
        7 => (StatusCode::OK, format!("{{\"access_token\":\"token{count}\",\"token_type\":\"Bearer\",\"expires_in\":1}}")).into_response(),
        _ => (StatusCode::OK, format!("{{\"access_token\":\"token{count}\",\"token_type\":\"Bearer\",\"expires_in\":3600}}")).into_response(),
    }
}
#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    r#type: String,
    limit: u8,
    market: String,
    offset: u8,
}
async fn search(
    State(s): State<Arc<Mock>>,
    Query(q): Query<SearchQuery>,
    headers: HeaderMap,
) -> Response {
    assert_eq!(q.r#type, "track");
    assert!((1..=10).contains(&q.limit));
    assert_eq!(q.market, "US");
    assert_eq!(q.offset, 0);
    let auth = headers
        .get(header::AUTHORIZATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(auth.starts_with("Bearer token"));
    s.searches.fetch_add(1, Ordering::SeqCst);
    let active = s.active.fetch_add(1, Ordering::SeqCst) + 1;
    s.max_active.fetch_max(active, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(if q.q == "hold" { 200 } else { 20 })).await;
    s.active.fetch_sub(1, Ordering::SeqCst);
    match q.q.as_str() {
        "refresh" if auth == "Bearer token1" => (StatusCode::UNAUTHORIZED, "").into_response(),
        "unauthorized" => (StatusCode::UNAUTHORIZED, "").into_response(),
        "auth" => (StatusCode::FORBIDDEN, "").into_response(),
        "throttle" => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "12")],
            "",
        )
            .into_response(),
        "redirect" => (StatusCode::FOUND, [(header::LOCATION, "/leak")], "").into_response(),
        "malformed" => (StatusCode::OK, "{}").into_response(),
        "oversize" => (StatusCode::OK, "x".repeat(256 * 1024 + 1)).into_response(),
        "too-many" => (
            StatusCode::OK,
            page(q.limit, 2, &format!("{},{}", track(), track())),
        )
            .into_response(),
        "short-page" => (StatusCode::OK, page(q.limit, 2, track())).into_response(),
        "bad-item" => (StatusCode::OK, page(q.limit, 1, "{}")).into_response(),
        "bad-url" => (
            StatusCode::OK,
            page(
                q.limit,
                1,
                &track().replace("open.spotify.com", "example.test"),
            ),
        )
            .into_response(),
        "bad-next" => (
            StatusCode::OK,
            page(q.limit, 2, track()).replace("api.spotify.com", "example.test"),
        )
            .into_response(),
        "more" => (StatusCode::OK, page(q.limit, 2, track())).into_response(),
        _ => (StatusCode::OK, page(q.limit, 1, track())).into_response(),
    }
}
fn track() -> &'static str {
    r#"{"id":"0123456789ABCDEFGHIJKL","name":"Song","artists":[{"id":"artist0123456789ABCDEF","name":"Artist"}],"album":{"id":"album0123456789ABCDEFG","name":"Album"},"duration_ms":1234,"external_urls":{"spotify":"https://open.spotify.com/track/0123456789ABCDEFGHIJKL"}}"#
}
fn page(limit: u8, total: u64, items: &str) -> String {
    let next = if total > u64::from(limit) {
        r#""https://api.spotify.com/v1/search?offset=1""#
    } else {
        "null"
    };
    format!(
        r#"{{"tracks":{{"items":[{items}],"limit":{limit},"offset":0,"total":{total},"next":{next}}}}}"#
    )
}
async fn leak(State(s): State<Arc<Mock>>) -> &'static str {
    s.redirects.fetch_add(1, Ordering::SeqCst);
    ""
}

#[tokio::test]
async fn disabled_and_input_validation() {
    let server = server().await;
    assert!(matches!(
        Spotify::new(None, Some(credentials())),
        Err(Error::Disabled)
    ));
    assert!(matches!(
        Spotify::new(
            Some(UsageRightsConfirmed::after_independent_verification()),
            None
        ),
        Err(Error::Unconfigured)
    ));
    assert!(matches!(
        Credentials::new("".into(), "x".into()),
        Err(Error::Unconfigured)
    ));
    assert!(matches!(
        SearchAccess::from_operator_credentials(
            None,
            Some("test-id".into()),
            Some("test-secret".into())
        )
        .client(),
        Err(Error::Disabled)
    ));
    assert!(matches!(
        SearchAccess::from_operator_credentials(None, None, None).client(),
        Err(Error::Unconfigured)
    ));
    assert!(spotify::usage_rights_setting(Some("yes")).is_err());
    assert!(spotify::usage_rights_setting(Some("true"))
        .unwrap()
        .is_some());
    assert!(matches!(
        Spotify::for_test(
            Some(UsageRightsConfirmed::after_independent_verification()),
            Some(credentials()),
            "8.8.8.8:80".parse().unwrap()
        ),
        Err(Error::InvalidInput)
    ));
    let c = client(&server);
    assert!(SearchAccess::from_test_client(c.clone()).client().is_ok());
    for (q, n) in [("", 1), ("  ", 1), ("line\n", 1), ("x", 0), ("x", 11)] {
        assert_eq!(c.search_tracks(q, n, "us").await, Err(Error::InvalidInput));
    }
    assert_eq!(
        c.search_tracks(&"x".repeat(257), 1, "us").await,
        Err(Error::InvalidInput)
    );
    assert_eq!(
        c.search_tracks("x", 1, "US").await,
        Err(Error::InvalidInput)
    );
    assert_eq!(server.state.tokens.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn success_refresh_and_cache() {
    let server = server().await;
    let c = client(&server);
    let result = c.search_tracks("hello & 世界", 2, "us").await.unwrap();
    assert_eq!(result.tracks[0].name, "Song");
    assert_eq!(result.tracks[0].artists[0].name, "Artist");
    assert_eq!(result.tracks[0].album.name, "Album");
    assert_eq!(result.tracks[0].duration_ms, 1234);
    assert_eq!(
        result.tracks[0].url,
        "https://open.spotify.com/track/0123456789ABCDEFGHIJKL"
    );
    assert_eq!(result.total, 1);
    assert!(!result.has_more);
    let more = c.search_tracks("more", 1, "us").await.unwrap();
    assert!(more.has_more);
    assert_eq!(more.total, 2);
    c.search_tracks("refresh", 1, "us").await.unwrap();
    c.search_tracks("again", 1, "us").await.unwrap();
    assert_eq!(server.state.tokens.load(Ordering::SeqCst), 2);
    assert_eq!(server.state.searches.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn expired_token_is_replaced() {
    let server = server().await;
    server.state.mode.store(7, Ordering::SeqCst);
    let c = client(&server);
    c.search_tracks("first", 1, "us").await.unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    c.search_tracks("second", 1, "us").await.unwrap();
    assert_eq!(server.state.tokens.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn errors_bounds_and_redirects() {
    let server = server().await;
    for (mode, expected) in [
        (
            1,
            Error::RateLimited {
                retry_after: Some(Duration::from_secs(7)),
            },
        ),
        (2, Error::Authentication),
        (3, Error::InvalidResponse),
        (4, Error::ResponseTooLarge),
        (5, Error::Upstream { status: 302 }),
        (6, Error::InvalidResponse),
    ] {
        server.state.mode.store(mode, Ordering::SeqCst);
        assert_eq!(
            client(&server).search_tracks("x", 1, "us").await,
            Err(expected)
        );
    }
    server.state.mode.store(0, Ordering::SeqCst);
    for (q, expected) in [
        ("auth", Error::Authentication),
        (
            "throttle",
            Error::RateLimited {
                retry_after: Some(Duration::from_secs(12)),
            },
        ),
        ("redirect", Error::Upstream { status: 302 }),
        ("malformed", Error::InvalidResponse),
        ("oversize", Error::ResponseTooLarge),
        ("too-many", Error::InvalidResponse),
        ("bad-item", Error::InvalidResponse),
        ("bad-url", Error::InvalidResponse),
        ("bad-next", Error::InvalidResponse),
    ] {
        let c = client(&server);
        assert_eq!(c.search_tracks(q, 1, "us").await, Err(expected));
    }
    let c = client(&server);
    assert_eq!(
        c.search_tracks("short-page", 2, "us").await,
        Err(Error::InvalidResponse)
    );
    assert_eq!(server.state.redirects.load(Ordering::SeqCst), 0);
    let c = client(&server);
    let before = server.state.tokens.load(Ordering::SeqCst);
    assert_eq!(
        c.search_tracks("unauthorized", 1, "us").await,
        Err(Error::Authentication)
    );
    assert_eq!(server.state.tokens.load(Ordering::SeqCst), before + 2);

    let c = client(&server);
    assert!(matches!(
        c.search_tracks("throttle", 1, "us").await,
        Err(Error::RateLimited { .. })
    ));
    let searches = server.state.searches.load(Ordering::SeqCst);
    assert!(matches!(
        c.search_tracks("again", 1, "us").await,
        Err(Error::RateLimited { retry_after: Some(delay) }) if delay > Duration::from_secs(11)
    ));
    assert_eq!(server.state.searches.load(Ordering::SeqCst), searches);
}

#[tokio::test]
async fn concurrent_calls_share_token_and_bound_requests() {
    let server = server().await;
    let c = client(&server);
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let c = c.clone();
        tasks.push(tokio::spawn(async move {
            c.search_tracks("hold", 1, "us").await.unwrap()
        }));
    }
    tokio::time::timeout(Duration::from_secs(2), async {
        while server.state.active.load(Ordering::SeqCst) != 4 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        c.search_tracks("extra", 1, "us").await,
        Err(Error::Capacity)
    );
    for task in tasks {
        assert_eq!(task.await.unwrap().tracks.len(), 1);
    }
    assert_eq!(server.state.tokens.load(Ordering::SeqCst), 1);
    assert_eq!(server.state.searches.load(Ordering::SeqCst), 4);
    assert_eq!(server.state.max_active.load(Ordering::SeqCst), 4);

    let mut tasks = Vec::new();
    for _ in 0..4 {
        let c = c.clone();
        tasks.push(tokio::spawn(async move {
            c.search_tracks("refresh", 1, "us").await.unwrap()
        }));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap().tracks.len(), 1);
    }
    assert_eq!(server.state.tokens.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn chunked_body_is_bounded_without_content_length() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        for request in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            let mut buf = [0; 1024];
            while !headers.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut buf).await.unwrap();
                assert!(n > 0 && headers.len() < 8192);
                headers.extend_from_slice(&buf[..n]);
            }
            if request == 0 {
                let body = r#"{"access_token":"token1","token_type":"Bearer","expires_in":3600}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            } else {
                socket.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").await.unwrap();
                let chunk = "x".repeat(150_000);
                for _ in 0..2 {
                    if socket
                        .write_all(format!("{:x}\r\n{}\r\n", chunk.len(), chunk).as_bytes())
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });
    let c = Spotify::for_test(
        Some(UsageRightsConfirmed::after_independent_verification()),
        Some(credentials()),
        address,
    )
    .unwrap();
    assert_eq!(
        c.search_tracks("chunked", 1, "us").await,
        Err(Error::ResponseTooLarge)
    );
    task.await.unwrap();
}
