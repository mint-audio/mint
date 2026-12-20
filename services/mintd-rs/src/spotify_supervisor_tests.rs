#![allow(unexpected_cfgs)]

use super::*;
use std::io::{Read, Write};

fn options(
    authorized: bool,
    client_id: Option<&str>,
    client_secret: Option<&str>,
) -> CatalogOptions {
    CatalogOptions {
        worker: false,
        source: false,
        demand: false,
        contact: None,
        max_entities: None,
        interval: None,
        public_sources: None,
        ytmusic: None,
        ytmusic_search_enabled: false,
        music: None,
        ytmusic_cache_dir: None,
        demand_token: None,
        spotify_authorized: authorized,
        spotify_client_id: client_id.map(str::to_owned),
        spotify_client_secret: client_secret.map(str::to_owned),
    }
}

async fn request(app: axum::Router, query: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, rx) = watch::channel(false);
    let task = tokio::spawn(async move {
        mint_catalog_rs::serve_until(listener, app, None, cancelled(rx)).await
    });
    let query = query.to_string();
    let response = tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            socket,
            "GET /v1/search?{query} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        response
    })
    .await
    .unwrap();
    stop.send_replace(true);
    task.await.unwrap().unwrap();
    assert!(response
        .to_ascii_lowercase()
        .contains("cache-control: no-store"));
    assert!(!response.contains("test-secret"));
    assert!(!response.contains("test-id"));
    assert!(!response.contains("token1"));
    response
}

#[tokio::test]
async fn supervisor_search_fails_closed_when_unconfigured_or_not_authorized() {
    let fake_database = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let db = format!(
        "postgres://unused@{}/catalog",
        fake_database.local_addr().unwrap()
    );
    for (settings, code) in [
        (options(false, None, None), "spotify_unconfigured"),
        (
            options(false, Some("test-id"), Some("test-secret")),
            "spotify_authorization_required",
        ),
        (options(true, Some("test-id"), None), "spotify_unconfigured"),
        (
            options(true, Some("test-id"), Some("")),
            "spotify_unconfigured",
        ),
    ] {
        let (app, worker) = settings.build(&db, None).unwrap();
        assert!(worker.is_none());
        let response = request(app, "q=x&source=spotify&kind=song&country=us").await;
        assert!(response.starts_with("HTTP/1.1 503"), "{response}");
        assert!(response.contains(code), "{response}");
    }
    assert!(timeout(Duration::from_millis(100), fake_database.accept())
        .await
        .is_err());
}

#[tokio::test]
async fn supervisor_youtube_music_search_is_explicitly_enabled() {
    let fake_database = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let db = format!(
        "postgres://unused@{}/catalog",
        fake_database.local_addr().unwrap()
    );
    let (app, _) = options(false, None, None).build(&db, None).unwrap();
    let response = request(app, "q=x&source=ytmusic&kind=artist").await;
    assert!(response.starts_with("HTTP/1.1 503"));
    assert!(response.contains("ytmusic_disabled"));

    // Turned on, but no plugin looks up music.
    let mut enabled = options(false, None, None);
    enabled.ytmusic_search_enabled = true;
    let (app, _) = enabled.build(&db, None).unwrap();
    let response = request(app, "q=x&source=ytmusic&kind=artist").await;
    assert!(response.starts_with("HTTP/1.1 503"));
    assert!(response.contains("ytmusic_disabled"));

    let mut enabled = options(false, None, None);
    enabled.ytmusic_search_enabled = true;
    let plugin = mint_plugin::Plugin::new(
        "music",
        "Music",
        "http://127.0.0.1:1",
        "token",
        vec![mint_plugin::MUSIC.into()],
    );
    enabled.music = Local::from(vec![plugin.unwrap()]).music();
    let (app, _) = enabled.build(&db, None).unwrap();
    // Over 256 bytes but not over 256 characters: refused by this provider before any lookup.
    let long = format!("q={}&source=ytmusic", "%C3%A9".repeat(200));
    let response = request(app, &long).await;
    assert!(response.starts_with("HTTP/1.1 422"));
    assert!(response.contains("Invalid music search request"));
    assert!(timeout(Duration::from_millis(100), fake_database.accept())
        .await
        .is_err());
}

// Cargo builds dependencies without cfg(test), so this synthetic-only loopback
// fixture is compiled only for the explicit cross-crate supervisor test build.
#[cfg(mint_spotify_test)]
mod fixture {
    use super::*;
    use axum::{
        extract::{RawQuery, State},
        http::{header, HeaderMap, StatusCode},
        response::{IntoResponse, Response},
        routing::{get, post},
        Router,
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    #[derive(Default)]
    struct Calls {
        tokens: AtomicUsize,
        searches: AtomicUsize,
        leaked: AtomicUsize,
    }

    async fn token(State(calls): State<Arc<Calls>>, headers: HeaderMap, body: String) -> Response {
        assert_eq!(
            headers[header::AUTHORIZATION],
            "Basic dGVzdC1pZDp0ZXN0LXNlY3JldA=="
        );
        assert_eq!(body, "grant_type=client_credentials");
        let n = calls.tokens.fetch_add(1, Ordering::SeqCst) + 1;
        (
            StatusCode::OK,
            format!(r#"{{"access_token":"token{n}","token_type":"Bearer","expires_in":3600}}"#),
        )
            .into_response()
    }

    async fn search(
        State(calls): State<Arc<Calls>>,
        RawQuery(query): RawQuery,
        headers: HeaderMap,
    ) -> Response {
        let query = format!("http://localhost/?{}", query.unwrap());
        let url = Url::parse(&query).unwrap();
        let pairs = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(pairs.get("type").unwrap(), "track");
        assert_eq!(pairs.get("market").unwrap(), "US");
        assert_eq!(pairs.get("limit").unwrap(), "1");
        assert_eq!(pairs.get("offset").unwrap(), "0");
        let auth = headers[header::AUTHORIZATION].to_str().unwrap();
        assert!(auth == "Bearer token1" || auth == "Bearer token2");
        calls.searches.fetch_add(1, Ordering::SeqCst);
        match pairs.get("q").unwrap().as_ref() {
            "refresh" if auth == "Bearer token1" => {
                (StatusCode::UNAUTHORIZED, "test-secret").into_response()
            }
            "throttle" => (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, "11")],
                "test-secret",
            )
                .into_response(),
            "unavailable" => (StatusCode::SERVICE_UNAVAILABLE, "test-secret").into_response(),
            "malformed" => (StatusCode::OK, r#"{"tracks":{"items":[{},null]}}"#).into_response(),
            "redirect" => (StatusCode::FOUND, [(header::LOCATION, "/leak")], "").into_response(),
            _ => (StatusCode::OK, r#"{"tracks":{"limit":1,"offset":0,"total":2,"next":"https://api.spotify.com/v1/search?offset=1","items":[{"id":"0123456789ABCDEFGHIJKL","name":"Fixture Song","artists":[{"id":"artist0123456789ABCDEF","name":"Fixture Artist"}],"album":{"id":"album0123456789ABCDEFG","name":"Fixture Album"},"duration_ms":1234,"external_urls":{"spotify":"https://open.spotify.com/track/0123456789ABCDEFGHIJKL"}}]}}"#).into_response(),
        }
    }

    async fn leak(State(calls): State<Arc<Calls>>) -> StatusCode {
        calls.leaked.fetch_add(1, Ordering::SeqCst);
        StatusCode::OK
    }

    #[tokio::test]
    async fn configured_supervisor_routes_real_search_to_loopback_only() {
        let calls = Arc::new(Calls::default());
        let provider = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider_addr = provider.local_addr().unwrap();
        let provider_app = Router::new()
            .route("/api/token", post(token))
            .route("/v1/search", get(search))
            .route("/leak", get(leak).post(leak))
            .with_state(calls.clone());
        let provider_task =
            tokio::spawn(async move { axum::serve(provider, provider_app).await.unwrap() });
        let database = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let db = format!(
            "postgres://unused@{}/catalog",
            database.local_addr().unwrap()
        );
        let settings = options(true, Some("test-id"), Some("test-secret"));
        let (app, worker) = settings
            .build_with_spotify(&db, None, |rights, id, secret| {
                SearchAccess::for_supervisor_test(rights, id, secret, provider_addr)
            })
            .unwrap();
        assert!(worker.is_none());
        let response = request(
            app.clone(),
            "q=refresh&source=spotify&kind=song&country=us&limit=1",
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        for expected in [
            r#""source":"spotify""#,
            r#""provider_id":"0123456789ABCDEFGHIJKL""#,
            r#""artist":"Fixture Artist""#,
            r#""album":"Fixture Album""#,
            r#""url":"https://open.spotify.com/track/0123456789ABCDEFGHIJKL""#,
            r#""limit":1"#,
            r#""total":2"#,
            r#""has_more":true"#,
        ] {
            assert!(response.contains(expected), "{response}");
        }
        assert_eq!(calls.tokens.load(Ordering::SeqCst), 2);
        for (q, status, code) in [
            ("unavailable", 502, "spotify_unavailable"),
            ("malformed", 502, "spotify_invalid_response"),
            ("redirect", 502, "spotify_unavailable"),
            ("throttle", 429, "spotify_rate_limited"),
        ] {
            let response = request(
                app.clone(),
                &format!("q={q}&source=spotify&kind=song&country=us&limit=1"),
            )
            .await;
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status}")),
                "{response}"
            );
            assert!(response.contains(code), "{response}");
            if q == "throttle" {
                assert!(response.to_ascii_lowercase().contains("retry-after: 11"));
            }
        }
        let searches = calls.searches.load(Ordering::SeqCst);
        let response = request(
            app.clone(),
            "q=again&source=spotify&kind=song&country=us&limit=1",
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 429"), "{response}");
        assert_eq!(calls.searches.load(Ordering::SeqCst), searches);
        assert_eq!(calls.leaked.load(Ordering::SeqCst), 0);
        assert!(timeout(Duration::from_millis(100), database.accept())
            .await
            .is_err());
        provider_task.abort();
    }
}
