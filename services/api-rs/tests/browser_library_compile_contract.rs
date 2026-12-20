use axum::{
    body::Body,
    extract::{ConnectInfo, Request, State as AxumState},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::Semaphore, time::timeout};
use tower::ServiceExt;
use uuid::Uuid;

const IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct State {
    db: PgPool,
    keys: Arc<Mutex<Vec<String>>>,
}

async fn limit(state: &State, key: &str, _: i64, _: u64) -> Result<bool, ()> {
    state.keys.lock().unwrap().push(key.to_owned());
    Ok(false)
}

#[path = "../src/browser_library.rs"]
mod browser_library;

#[test]
fn handler_accepts_axum_route() {
    let _: axum::routing::MethodRouter<State> = axum::routing::get(browser_library::library);
}

#[tokio::test]
async fn handler_applies_proxy_policy_to_rate_limit_identity() {
    let keys = Arc::new(Mutex::new(Vec::new()));
    let db = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused@127.0.0.1/unused")
        .unwrap();
    let state = State {
        db,
        keys: keys.clone(),
    };
    let router = axum::Router::new()
        .route("/api/library", axum::routing::get(browser_library::library))
        .with_state(state);
    let make = |forwarded: &str, policy: Option<browser_library::LibraryIpPolicy>| {
        let mut request = Request::builder()
            .uri("/api/library")
            .header("x-forwarded-for", forwarded)
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
        if let Some(policy) = policy {
            request.extensions_mut().insert(policy);
        }
        request
    };
    let default = router
        .clone()
        .oneshot(make("198.51.100.1", None))
        .await
        .unwrap();
    assert_eq!(default.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(keys.lock().unwrap().as_slice(), ["library:127.0.0.1"]);
    keys.lock().unwrap().clear();
    let trusted = browser_library::LibraryIpPolicy {
        trust_forwarded_for: true,
    };
    let forwarded = router
        .clone()
        .oneshot(make("198.51.100.1", Some(trusted)))
        .await
        .unwrap();
    assert_eq!(forwarded.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(keys.lock().unwrap().as_slice(), ["library:198.51.100.1"]);
    keys.lock().unwrap().clear();
    let ambiguous = router
        .clone()
        .oneshot(make("198.51.100.1, 198.51.100.2", Some(trusted)))
        .await
        .unwrap();
    assert_eq!(ambiguous.status(), StatusCode::BAD_REQUEST);
    assert!(keys.lock().unwrap().is_empty());
    let missing_peer = router
        .oneshot(
            Request::builder()
                .uri("/api/library")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_peer.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(keys.lock().unwrap().is_empty());
}
