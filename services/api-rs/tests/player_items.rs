use anyhow::{ensure, Context, Result};
use axum::{
    body::{to_bytes, Body},
    extract::Request,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use futures_util::FutureExt;
use sqlx::{
    postgres::{PgPoolOptions, PgRow},
    PgPool, Row,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use uuid::Uuid;

#[allow(dead_code)]
#[path = "../src/local_track.rs"]
mod local_track;
#[path = "../src/player_items.rs"]
mod player_items;

const IO_TIMEOUT: Duration = Duration::from_secs(5);
#[derive(Clone)]
struct State {
    db: PgPool,
    music_dir: PathBuf,
    acquired_dir: Option<PathBuf>,
    browser_origins: Arc<Vec<String>>,
    active: Arc<AtomicBool>,
}
struct PlaybackSession {
    user_id: Uuid,
}
// This harness tests the resolver's bounded SQL and cancellation; real API
// process tests exercise the production media_source implementation.
const TRACK_MEDIA_FIELDS: &str = r#"
    CASE WHEN octet_length(existing_library_key) <= 4104 THEN existing_library_key END AS existing_library_key,
    CASE WHEN octet_length(existing_file_path) <= 4097 THEN existing_file_path END AS existing_file_path,
    CASE WHEN octet_length(file_path) <= 4097 THEN file_path END AS file_path,
    coalesce(octet_length(file_path) > 4097, false)
      OR (file_path IS NULL AND coalesce(octet_length(existing_file_path) > 4097, false)) AS selected_path_too_long
"#;
fn row_media_source(state: &State, row: &PgRow) -> std::result::Result<((), String), ()> {
    if row.get("selected_path_too_long") {
        return Err(());
    }
    media_source(
        &state.music_dir,
        state.acquired_dir.as_deref(),
        row.get("existing_library_key"),
        row.get("existing_file_path"),
        row.get("file_path"),
    )
}
fn media_source(
    root: &Path,
    _: Option<&Path>,
    key: Option<String>,
    existing: Option<String>,
    file: Option<String>,
) -> std::result::Result<((), String), ()> {
    let id = key
        .ok_or(())?
        .strip_prefix("mint-fs:")
        .ok_or(())?
        .to_owned();
    let path = existing.ok_or(())?;
    if file.as_deref().is_some_and(|value| value != path)
        || root.join(&id) != Path::new(&path)
        || id
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(());
    }
    Ok(((), id))
}
fn media_type(id: &str) -> Option<&'static str> {
    match id.rsplit_once('.')?.1 {
        "mp3" | "flac" => Some("audio"),
        _ => None,
    }
}
mod music_state_routes {
    pub(super) fn uuid(value: &str) -> Option<uuid::Uuid> {
        super::queue_id(value)
    }
}
fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({"error":message}))).into_response()
}
async fn soon<T>(
    place: impl std::future::Future<Output = std::result::Result<T, tokio::sync::AcquireError>>,
) -> Option<T> {
    place.await.ok()
}
fn unavailable() -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
}
async fn browser_session(
    _: &State,
    headers: &HeaderMap,
    message: &'static str,
) -> std::result::Result<PlaybackSession, Response> {
    if headers
        .get(header::COOKIE)
        .is_some_and(|value| value == "mint_session=items-cookie")
    {
        Ok(PlaybackSession {
            user_id: Uuid::nil(),
        })
    } else {
        Err(error(StatusCode::UNAUTHORIZED, message))
    }
}
async fn checked_playback_operation<T, E>(
    state: &State,
    _: &PlaybackSession,
    operation: impl std::future::Future<Output = std::result::Result<T, E>>,
    map_error: impl FnOnce(E) -> Response,
    _: &'static str,
) -> std::result::Result<T, Response> {
    tokio::pin!(operation);
    loop {
        if !state.active.load(Ordering::SeqCst) {
            return Err(error(StatusCode::UNAUTHORIZED, "unauthorized"));
        }
        tokio::select! {
            result = &mut operation => {
                if !state.active.load(Ordering::SeqCst) { return Err(error(StatusCode::UNAUTHORIZED,"unauthorized")); }
                return result.map_err(map_error);
            },
            _ = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
}
fn queue_id(s: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(s).ok()?;
    id.hyphenated()
        .to_string()
        .eq_ignore_ascii_case(s)
        .then_some(id)
}
fn state(pool: PgPool) -> State {
    State {
        db: pool,
        music_dir: PathBuf::from("/synthetic/music"),
        acquired_dir: None,
        browser_origins: Arc::new(vec!["https://allowed.example".into()]),
        active: Arc::new(AtomicBool::new(true)),
    }
}
fn request(body: impl Into<Body>) -> Request {
    Request::builder()
        .method("POST")
        .uri("/api/player/items")
        .header(header::COOKIE, "mint_session=items-cookie")
        .header(header::ORIGIN, "https://allowed.example")
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.into())
        .unwrap()
}
async fn send(state: &State, request: Request) -> (StatusCode, serde_json::Value) {
    let response = player_items::browser_items(axum::extract::State(state.clone()), request).await;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 34 * 1024 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn request_validation() -> Result<()> {
    let pool =
        PgPoolOptions::new().connect_lazy("postgres://unused@127.0.0.1/mint_library_test")?;
    let state = state(pool);
    for body in ["{}", r#"{"ids":[]}"#, r#"{"ids":["abc"]}"#, "not json"] {
        assert_eq!(send(&state, request(body)).await.0, StatusCode::BAD_REQUEST);
    }
    let too_many =
        serde_json::json!({"ids":vec!["00000000-0000-4000-8000-000000000001";10001]}).to_string();
    assert_eq!(
        send(&state, request(too_many)).await.0,
        StatusCode::BAD_REQUEST
    );
    let mut invalid = request("{}");
    invalid
        .headers_mut()
        .insert(header::CONTENT_TYPE, "application/jsonx".parse()?);
    assert_eq!(send(&state, invalid).await.0, StatusCode::BAD_REQUEST);
    let mut forbidden = request("{}");
    forbidden
        .headers_mut()
        .insert(header::ORIGIN, "https://other.example".parse()?);
    assert_eq!(send(&state, forbidden).await.0, StatusCode::FORBIDDEN);
    let mut unauthenticated = request("{}");
    unauthenticated.headers_mut().remove(header::COOKIE);
    assert_eq!(
        send(&state, unauthenticated).await.0,
        StatusCode::UNAUTHORIZED
    );
    let mut large = request("{}");
    large
        .headers_mut()
        .insert(header::CONTENT_LENGTH, "2000001".parse()?);
    assert_eq!(send(&state, large).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        send(&state, request(" ".repeat(2_000_001))).await.0,
        StatusCode::BAD_REQUEST
    );
    Ok(())
}

fn test_url(input: &str) -> Result<url::Url> {
    let url = url::Url::parse(input).map_err(|_| anyhow::anyhow!("invalid test database URL"))?;
    let authority = input
        .split_once("://")
        .map(|(_, v)| v.split('/').next().unwrap_or(""))
        .and_then(|v| v.rsplit('@').next())
        .unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && (port.is_empty() || port.bytes().all(|b| b.is_ascii_digit()))
            && url.host_str() == Some("127.0.0.1")
            && url.path() == "/mint_library_test"
            && url.query().is_none()
            && url.fragment().is_none(),
        "invalid test database target"
    );
    Ok(url)
}

#[test]
fn url_is_strictly_local() {
    for bad in [
        "postgres://u:p@localhost/mint_library_test",
        "postgres://u:p@127.1/mint_library_test",
        "postgres://u:p@127.0.0.1/other",
        "postgres://u:p@127.0.0.1/mint_library_test?host=remote",
    ] {
        assert!(test_url(bad).is_err());
    }
    assert!(test_url("postgres://u:p@127.0.0.1/mint_library_test").is_ok());
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

async fn exercise(pool: &PgPool) -> Result<()> {
    let state = state(pool.clone());
    let tracks: Vec<Uuid> = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,duration_sec,stage,existing_library_key,existing_file_path,file_path) VALUES
        ('A','Å Artist','Album',12,'ready','mint-fs:a.flac','/synthetic/music/a.flac',NULL),
        ('B','Å Artist',NULL,-1,'analyzing','mint-fs:b.mp3','/synthetic/music/b.mp3',NULL),
        ('Traversal','Bad',NULL,0,'ready','mint-fs:../bad.mp3','/synthetic/music/../bad.mp3',NULL),
        ('Override','Bad',NULL,0,'ready','mint-fs:override.mp3','/synthetic/music/override.mp3','/elsewhere'),
        ('Format','Bad',NULL,0,'ready','mint-fs:c.txt','/synthetic/music/c.txt',NULL),
        ('Acquired','Bad',NULL,0,'ready',NULL,NULL,'/synthetic/music/acquired.mp3'),
        ('Queued','Bad',NULL,0,'queued','mint-fs:q.mp3','/synthetic/music/q.mp3',NULL) RETURNING id").fetch_all(pool).await?;
    let (a, b) = (tracks[0], tracks[1]);
    let payload = |ids: Vec<Uuid>| serde_json::json!({"ids":ids}).to_string();
    let (status, result) = send(&state, request(payload(vec![b, a, b]))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["items"][0]["id"], b.to_string());
    assert_eq!(result["items"][1]["id"], a.to_string());
    assert_eq!(result["items"][2]["id"], b.to_string());
    assert_eq!(result["items"][0]["duration"], -1000);
    assert!(result["items"][0].get("album").is_none());
    assert_eq!(result["items"][1]["duration"], 12000);
    assert_eq!(result["items"][1]["type"], "track");
    assert_eq!(result["items"][1]["thumb"], format!("/api/artwork/{a}"));
    assert_eq!(result["items"][1]["artistId"], "ar_w4UgQXJ0aXN0");
    assert!(result["items"][1].get("queueId").is_none());
    for bad in &tracks[2..] {
        assert_eq!(
            send(&state, request(payload(vec![a, *bad]))).await.0,
            StatusCode::CONFLICT
        );
    }
    let missing: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(pool)
        .await?;
    assert_eq!(
        send(&state, request(payload(vec![missing, a]))).await.0,
        StatusCode::CONFLICT
    );
    let (status, result) = send(&state, request(payload(vec![a; 10_000]))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["items"].as_array().unwrap().len(), 10_000);
    sqlx::query("UPDATE tracks SET title=repeat('x',4000) WHERE id=$1")
        .bind(a)
        .execute(pool)
        .await?;
    assert_eq!(
        send(&state, request(payload(vec![a; 10_000]))).await.0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        send(&state, request(payload(vec![a, missing]))).await.0,
        StatusCode::CONFLICT
    );

    let mut locker = pool.begin().await?;
    sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *locker)
        .await?;
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let state = state.clone();
        let payload = payload(vec![b]);
        tasks.push(tokio::spawn(async move {
            send(&state, request(payload)).await.0
        }));
    }
    tokio::time::timeout(Duration::from_secs(5),async {
        loop {
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE 'SELECT t.id,%'")
                .fetch_one(pool).await.unwrap();
            if count == 4 { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.context("items requests did not block")?;
    assert_eq!(
        send(&state, request(payload(vec![b]))).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    state.active.store(false, Ordering::SeqCst);
    for task in tasks {
        assert_eq!(task.await?, StatusCode::UNAUTHORIZED);
    }
    state.active.store(true, Ordering::SeqCst);
    assert_eq!(
        send(&state, request(payload(vec![b]))).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    locker.rollback().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires API_ITEMS_TEST_DATABASE_URL and CREATE DATABASE privileges"]
async fn real_items_contract() -> Result<()> {
    let input = std::env::var("API_ITEMS_TEST_DATABASE_URL")
        .context("API_ITEMS_TEST_DATABASE_URL is required")?;
    let mut url = test_url(&input)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await
        .map_err(|_| anyhow::anyhow!("cannot connect to test database"))?;
    let nonce: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(&admin)
        .await?;
    let db = format!("mint_items_{}", nonce.simple());
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    url.set_path(&db);
    let result = std::panic::AssertUnwindSafe(async {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to isolated test database"))?;
        let result = async {
            migrate(&pool).await?;
            exercise(&pool).await
        }
        .await;
        pool.close().await;
        result
    })
    .catch_unwind()
    .await;
    let cleanup = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await;
    admin.close().await;
    cleanup.context("failed to drop isolated test database")?;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
