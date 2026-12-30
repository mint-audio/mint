use super::*;
use anyhow::{ensure, Context, Result};
use futures_util::FutureExt;
use std::{
    net::SocketAddr,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinHandle,
    time::sleep,
};
use tower::ServiceExt;

const BROWSER: &str = "/api/music/search/requests";
const ORIGIN: &str = "https://allowed.example";
const RECORDING: &str = "00000000-0000-4000-8000-000000000051";

#[test]
fn validation_matches_saved_search_contract() {
    let Some(Input::Create { query, normalized }) =
        input(json!({"query":"\u{feff}  Blue\t  Moon  \u{feff}"}))
    else {
        panic!("valid query rejected");
    };
    assert_eq!(query, "Blue\t  Moon");
    assert_eq!(normalized, "Blue Moon");
    assert!(matches!(
        input(json!({"query":"🎵".repeat(100)})),
        Some(Input::Create { .. })
    ));
    for query in ["a".to_owned(), "🎵".repeat(101), "valid\0query".into()] {
        assert!(input(json!({"query":query})).is_none());
    }
    assert!(matches!(
        input(json!({"query":"x", "id":"00000000-0000-4000-8000-000000000001", "action":"cancel"})),
        Some(Input::Cancel(_))
    ));
    assert!(input(json!({"id":"not-a-uuid","action":"retry"})).is_none());
}

fn fixture_url(input: &str) -> Result<url::Url> {
    let (_, rest) = input
        .split_once("://")
        .context("invalid fixture database URL")?;
    let (authority, path) = rest
        .split_once('/')
        .context("invalid fixture database URL")?;
    let authority = authority.rsplit('@').next().unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    let url =
        url::Url::parse(input).map_err(|_| anyhow::anyhow!("invalid fixture database URL"))?;
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && port.parse::<u16>().is_ok_and(|value| {
                value != 0 && value != 5432 && port.bytes().all(|b| b.is_ascii_digit())
            })
            && path == "mint_library_test"
            && url.host_str() == Some("127.0.0.1")
            && url.path() == "/mint_library_test"
            && url.query().is_none()
            && url.fragment().is_none(),
        "fixture database must use literal loopback, a non-default port and mint_library_test"
    );
    Ok(url)
}

#[test]
fn fixture_url_cannot_target_an_existing_deployment() {
    for invalid in [
        "postgres://u:p@localhost/mint_library_test",
        "postgres://u:p@127.1/mint_library_test",
        "postgres://u:p@127.0.0.1/mint_library_test",
        "postgres://u:p@127.0.0.1:5432/mint_library_test",
        "postgres://u:p@127.0.0.1/other/../mint_library_test",
        "postgres://u:p@127.0.0.1/mint_library_test?host=remote",
        "postgres://u:p@127.0.0.1/mint_library_test#fragment",
    ] {
        assert!(fixture_url(invalid).is_err());
    }
    assert!(fixture_url("postgres://u:p@127.0.0.1:55439/mint_library_test").is_ok());
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    sqlx::query(
        "INSERT INTO users(email,name,password_hash,role,status,approved_at)
         VALUES('search-admin@example.invalid','Fixture admin','x','admin','active',now())",
    )
    .execute(pool)
    .await
    .context("creating fixture administrator")?;
    Ok(())
}

struct TestProcess(Child);

impl Drop for TestProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct TestRedis {
    child: Option<TestProcess>,
    dir: PathBuf,
}

impl Drop for TestRedis {
    fn drop(&mut self) {
        self.child.take();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct TestServer(JoinHandle<()>);

impl Drop for TestServer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn pass_library_path(command: &mut Command) {
    if let Some(value) = std::env::var_os("LD_LIBRARY_PATH") {
        command.env("LD_LIBRARY_PATH", value);
    }
}

fn unused_address() -> Result<SocketAddr> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?)
}

async fn ready(process: &mut TestProcess, address: SocketAddr, name: &str) -> Result<()> {
    timeout(Duration::from_secs(8), async {
        loop {
            if let Some(status) = process.0.try_wait().context("checking fixture process")? {
                anyhow::bail!("{name} fixture exited: {status}");
            }
            if TcpStream::connect(address).await.is_ok() {
                return Ok(());
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .with_context(|| format!("{name} fixture did not become ready"))?
}

#[tokio::test]
async fn fixture_startup_reports_process_and_exit_status() -> Result<()> {
    let child = Command::new("/bin/sh")
        .args(["-c", "exit 42"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let error = ready(
        &mut TestProcess(child),
        SocketAddr::from(([127, 0, 0, 1], 0)),
        "test",
    )
    .await
    .expect_err("fixture should fail before becoming ready");
    ensure!(error
        .to_string()
        .contains("test fixture exited: exit status: 42"));
    Ok(())
}

async fn runtime_request(
    address: SocketAddr,
    path: &str,
    authentication: &str,
    body: Option<&str>,
) -> Result<Value> {
    let mut stream = TcpStream::connect(address)
        .await
        .context("runtime HTTP connect")?;
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.unwrap_or_default();
    stream
        .write_all(
            format!("{method} {path} HTTP/1.1\r\nHost: allowed.example\r\n{authentication}\r\nOrigin: {ORIGIN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                .as_bytes(),
        )
        .await
        .context("runtime HTTP write")?;
    let mut bytes = Vec::new();
    timeout(
        Duration::from_secs(8),
        stream.take(65_537).read_to_end(&mut bytes),
    )
    .await
    .context("runtime HTTP read timed out")?
    .context("runtime HTTP read")?;
    ensure!(bytes.len() <= 65_536, "runtime response was too large");
    let split = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .context("invalid runtime response")?;
    let headers = std::str::from_utf8(&bytes[..split])?.to_ascii_lowercase();
    ensure!(
        headers.starts_with("http/1.1 200 ")
            && headers.contains("\r\ncache-control: private, no-store"),
        "runtime response was not successful and private"
    );
    Ok(serde_json::from_slice(&bytes[split + 4..])?)
}

#[tokio::test]
async fn runtime_io_error_omits_request_credentials() {
    let error = runtime_request(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        BROWSER,
        "Cookie: mint_session=private-token",
        Some("private-body"),
    )
    .await
    .expect_err("connecting to port zero must fail");
    let message = format!("{error:#}");
    assert!(message.contains("runtime HTTP connect"));
    assert!(!message.contains("private-token"));
    assert!(!message.contains("private-body"));
}

async fn redis(nonce: u128) -> Result<(TestRedis, redis::Client)> {
    let dir =
        std::env::current_dir()?.join(format!(".sr-fixture-{}-{nonce:x}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let socket = dir.join("redis.sock");
    let mut fixture = TestRedis { child: None, dir };
    let mut command =
        Command::new(std::env::var_os("API_TEST_REDIS_SERVER").context("missing Redis binary")?);
    command
        .env_clear()
        .env("TMPDIR", &fixture.dir)
        .args(["--port", "0", "--unixsocket"])
        .arg(&socket)
        .args([
            "--unixsocketperm",
            "700",
            "--save",
            "",
            "--appendonly",
            "no",
            "--daemonize",
            "no",
            "--protected-mode",
            "yes",
            "--dir",
        ])
        .arg(&fixture.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    pass_library_path(&mut command);
    fixture.child = Some(TestProcess(
        command.spawn().context("starting Redis fixture")?,
    ));
    let client = redis::Client::open(format!("redis+unix://{}", socket.display()))?;
    timeout(Duration::from_secs(8), async {
        loop {
            if fixture
                .child
                .as_mut()
                .unwrap()
                .0
                .try_wait()
                .context("checking Redis fixture")?
                .is_some()
            {
                anyhow::bail!("isolated Redis exited");
            }
            if let Ok(mut conn) = client.get_multiplexed_async_connection().await {
                if matches!(
                    redis::cmd("PING").query_async::<String>(&mut conn).await,
                    Ok(value) if value == "PONG"
                ) {
                    return Ok::<(), anyhow::Error>(());
                }
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("isolated Redis did not become ready")??;
    Ok((fixture, client))
}

fn state(pool: PgPool, redis: redis::Client) -> State {
    State {
        db: pool,
        redis,
        media: Endpoint::from_static("http://127.0.0.1:9").connect_lazy(),
        music_dir: "/search-fixture-music".into(),
        acquired_dir: Some("/search-fixture-acquired".into()),
        browser_origins: Arc::new(vec![ORIGIN.into()]),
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
    }
}

fn member_request(method: Method, token: Option<&str>, body: &str) -> Request {
    browser_request(method, token, Some(ORIGIN), body)
}

fn browser_request(
    method: Method,
    token: Option<&str>,
    origin: Option<&str>,
    body: &str,
) -> Request {
    let mut builder = Request::builder().method(method.clone()).uri(BROWSER);
    if let Some(token) = token {
        builder = builder.header(header::COOKIE, format!("mint_session={token}"));
    }
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    if method == Method::POST {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    builder.body(Body::from(body.to_owned())).unwrap()
}

struct Reply {
    status: StatusCode,
    body: Value,
}

async fn send(app: &Router, request: Request) -> Result<Reply> {
    let response = app
        .clone()
        .oneshot(request)
        .await
        .context("in-process router request")?;
    ensure!(
        response.headers().get(header::CACHE_CONTROL)
            == Some(&HeaderValue::from_static("private, no-store")),
        "response was not private"
    );
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1_000_000)
        .await
        .context("in-process router response body")?;
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).context("response was not JSON")?
    };
    Ok(Reply { status, body })
}

fn member_token(device: &str, secret: char) -> String {
    format!("member-{device}-{}", secret.to_string().repeat(43))
}

async fn add_session(
    pool: &PgPool,
    user: Uuid,
    token: &str,
    agent: &str,
    expiry: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO sessions(id,user_id,user_agent,expires_at) VALUES($1,$2,$3,now()+$4::interval)")
        .bind(hash(token)).bind(user).bind(agent).bind(expiry).execute(pool).await?;
    Ok(())
}

fn post(query: &str) -> String {
    json!({ "query": query }).to_string()
}

fn action(id: &str, action: &str) -> String {
    json!({ "id": id, "action": action }).to_string()
}

fn returned_id(reply: &Reply) -> Result<String> {
    ensure!(
        reply.status == StatusCode::OK,
        "unexpected status {}",
        reply.status
    );
    Ok(reply.body["request"]["id"]
        .as_str()
        .context("missing request id")?
        .to_owned())
}

async fn worker_catalog() -> Result<(
    String,
    TestServer,
    mpsc::UnboundedReceiver<()>,
    Arc<Semaphore>,
)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let gate = Arc::new(Semaphore::new(0));
    let (sent, received) = mpsc::unbounded_channel();
    let catalog = Router::new().route(
        "/v1/search",
        get({
            let gate = gate.clone();
            move || {
                let gate = gate.clone();
                let sent = sent.clone();
                async move {
                    let _ = sent.send(());
                    if let Ok(permit) = gate.acquire_owned().await {
                        permit.forget();
                    }
                    Json(json!({
                        "mode": "hybrid",
                        "results": [{
                            "key": "fixture",
                            "source": "musicbrainz",
                            "kind": "song",
                            "provider_id": RECORDING,
                            "title": "Sentinel",
                            "artist": "Artist"
                        }]
                    }))
                }
            }
        }),
    );
    let task = TestServer(tokio::spawn(async move {
        let _ = axum::serve(listener, catalog).await;
    }));
    Ok((origin, task, received, gate))
}

async fn wait_for_status(pool: &PgPool, id: &str, status: &str) -> Result<(i64, Option<String>)> {
    timeout(Duration::from_secs(8), async {
        loop {
            let row = sqlx::query(
                "SELECT enrichment_status::text AS state,enrichment_revision,musicbrainz_recording_id
                 FROM search_requests WHERE id=$1::uuid",
            )
            .bind(id)
            .fetch_one(pool)
            .await
            .context("reading worker request status")?;
            if row.try_get::<String, _>("state")? == status {
                return Ok::<_, anyhow::Error>((
                    row.try_get("enrichment_revision")?,
                    row.try_get("musicbrainz_recording_id")?,
                ));
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("worker did not reach expected state")?
}

#[tokio::test]
#[ignore = "requires disposable loopback PostgreSQL, private Redis and built mintd/media binaries"]
async fn isolated_router_and_scheduler_contract() -> Result<()> {
    let configured =
        std::env::var("API_TEST_DATABASE_URL").context("missing fixture database URL")?;
    let mut url = fixture_url(&configured)?;
    url.set_path("/postgres");
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await
        .context("connecting fixture database administrator")?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let name = format!("mint_api_search_{}_{nonce}", std::process::id());
    sqlx::query(&format!("CREATE DATABASE \"{name}\" TEMPLATE template0"))
        .execute(&admin)
        .await
        .context("creating fixture database")?;
    url.set_path(&format!("/{name}"));
    let result = std::panic::AssertUnwindSafe(async {
        let pool = PgPoolOptions::new()
            .max_connections(12)
            .connect(url.as_str())
            .await
            .context("connecting fixture database")?;
        let result = exercise(&pool, &url, nonce).await;
        pool.close().await;
        result
    })
    .catch_unwind()
    .await;
    sqlx::query(&format!("DROP DATABASE \"{name}\" WITH (FORCE)"))
        .execute(&admin)
        .await
        .context("dropping fixture database")?;
    admin.close().await;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

async fn exercise(pool: &PgPool, database: &url::Url, nonce: u128) -> Result<()> {
    let phase = std::cell::Cell::new("database migration");
    exercise_phases(pool, database, nonce, &phase)
        .await
        .with_context(|| format!("search fixture phase: {}", phase.get()))
}

async fn exercise_phases(
    pool: &PgPool,
    database: &url::Url,
    nonce: u128,
    phase: &std::cell::Cell<&'static str>,
) -> Result<()> {
    migrate(pool).await?;
    phase.set("Redis and account setup");
    let (mut redis_process, redis_client) = redis(nonce).await?;
    let app = router(state(pool.clone(), redis_client.clone()));
    let users: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO users(email,name,password_hash,status) VALUES
         ('search-a@example.invalid','A','x','active'),
         ('search-b@example.invalid','B','x','active'),
         ('search-c@example.invalid','C','x','active'),
         ('search-disabled@example.invalid','Disabled','x','disabled'),
         ('search-pending@example.invalid','Pending','x','pending'),
         ('search-revoked@example.invalid','Revoked','x','active') RETURNING id",
    )
    .fetch_all(pool)
    .await?;
    let (a, b, c, disabled, pending, revoked) =
        (users[0], users[1], users[2], users[3], users[4], users[5]);
    let device_a = "11111111-1111-4111-8111-111111111111";
    let device_b = "22222222-2222-4222-8222-222222222222";
    let device_c = "33333333-3333-4333-8333-333333333333";
    let device_d = "44444444-4444-4444-8444-444444444444";
    let device_p = "55555555-5555-4555-8555-555555555555";
    let device_r = "66666666-6666-4666-8666-666666666666";
    let token_a = member_token(device_a, 'a');
    let token_b = member_token(device_b, 'b');
    let token_c = member_token(device_c, 'c');
    let token_d = member_token(device_d, 'd');
    let token_p = member_token(device_p, 'e');
    let token_r = member_token(device_r, 'f');
    let expired = member_token(device_a, 'z');
    for (user, token, device) in [
        (a, &token_a, device_a),
        (b, &token_b, device_b),
        (c, &token_c, device_c),
        (disabled, &token_d, device_d),
        (pending, &token_p, device_p),
        (revoked, &token_r, device_r),
    ] {
        add_session(
            pool,
            user,
            token,
            &format!("browser:{device}:test"),
            "1 hour",
        )
        .await?;
    }
    add_session(
        pool,
        a,
        &expired,
        &format!("browser:{device_a}:test"),
        "-1 hour",
    )
    .await?;
    for (user, cookie) in [
        (a, "search-web-a"),
        (b, "search-web-b"),
        (c, "search-web-c"),
    ] {
        add_session(pool, user, cookie, "browser", "1 hour").await?;
    }

    phase.set("in-process authorization and request lifecycle");
    for token in [
        None,
        Some(token_d.as_str()),
        Some(token_p.as_str()),
        Some(expired.as_str()),
    ] {
        ensure!(
            send(&app, member_request(Method::GET, token, ""))
                .await?
                .status
                == StatusCode::UNAUTHORIZED
        );
    }
    for origin in [None, Some("https://evil.example")] {
        ensure!(
            send(
                &app,
                browser_request(
                    Method::POST,
                    Some("search-web-a"),
                    origin,
                    &post("Rejected")
                )
            )
            .await?
            .status
                == StatusCode::FORBIDDEN
        );
    }
    let mut bad_origin = member_request(Method::POST, Some(&token_a), &post("Rejected"));
    bad_origin.headers_mut().insert(
        header::ORIGIN,
        HeaderValue::from_static("https://evil.example"),
    );
    ensure!(send(&app, bad_origin).await?.status == StatusCode::FORBIDDEN);
    let mut bad_type = member_request(Method::POST, Some(&token_a), "{}");
    bad_type.headers_mut().remove(header::CONTENT_TYPE);
    ensure!(send(&app, bad_type).await?.status == StatusCode::BAD_REQUEST);
    ensure!(
        send(
            &app,
            member_request(Method::POST, Some(&token_a), &"x".repeat(15_001))
        )
        .await?
        .status
            == StatusCode::PAYLOAD_TOO_LARGE
    );

    let created = send(
        &app,
        member_request(
            Method::POST,
            Some(&token_a),
            &post(" \u{feff}Astral  artist "),
        ),
    )
    .await?;
    let id = returned_id(&created)?;
    ensure!(
        created.body["request"]["query"] == "Astral  artist"
            && created.body["request"]["normalizedQuery"] == "Astral artist"
            && created.body["request"]["status"] == "active"
            && created.body["request"]["enrichmentStatus"] == "queued"
            && created.body["request"]["enrichmentRevision"] == "0"
            && created.body["request"]["track"].is_null()
    );
    let revision: i64 = sqlx::query_scalar(
        "UPDATE search_requests SET enrichment_status='running' WHERE id=$1::uuid RETURNING enrichment_revision",
    )
    .bind(&id).fetch_one(pool).await?;
    let duplicate = send(
        &app,
        member_request(Method::POST, Some(&token_a), &post("Astral\tartist")),
    )
    .await?;
    ensure!(
        returned_id(&duplicate)? == id
            && duplicate.body["request"]["enrichmentStatus"] == "running"
            && duplicate.body["request"]["enrichmentRevision"]
                .as_str()
                .and_then(|value| value.parse::<i64>().ok())
                == Some(revision)
    );
    let unchanged: i64 =
        sqlx::query_scalar("SELECT enrichment_revision FROM search_requests WHERE id=$1::uuid")
            .bind(&id)
            .fetch_one(pool)
            .await?;
    ensure!(
        unchanged == revision,
        "deduplication invalidated a worker claim"
    );

    let other = send(
        &app,
        member_request(Method::POST, Some(&token_b), &post("Astral artist")),
    )
    .await?;
    let other_id = returned_id(&other)?;
    ensure!(id != other_id);
    let list_a = send(&app, member_request(Method::GET, Some(&token_a), "")).await?;
    let list_b = send(&app, member_request(Method::GET, Some(&token_b), "")).await?;
    ensure!(
        list_a.body["requests"]
            .as_array()
            .context("missing list")?
            .len()
            == 1
            && list_a.body["requests"][0]["id"] == id
            && list_b.body["requests"]
                .as_array()
                .context("missing list")?
                .len()
                == 1
            && list_b.body["requests"][0]["id"] == other_id
    );
    ensure!(
        send(
            &app,
            member_request(Method::POST, Some(&token_b), &action(&id, "cancel"))
        )
        .await?
        .status
            == StatusCode::NOT_FOUND
    );
    ensure!(
        send(
            &app,
            member_request(Method::POST, Some(&token_b), &action(&id, "retry"))
        )
        .await?
        .status
            == StatusCode::CONFLICT
    );
    let cancelled = send(
        &app,
        member_request(Method::POST, Some(&token_a), &action(&id, "cancel")),
    )
    .await?;
    ensure!(
        cancelled.status == StatusCode::OK
            && cancelled.body["request"]["status"] == "cancelled"
            && cancelled.body["request"]["enrichmentStatus"] == "failed"
            && cancelled.body["request"]["closedAt"].is_string()
    );
    let stale = sqlx::query(
        "UPDATE search_requests SET enrichment_status='complete',musicbrainz_recording_id=$1
         WHERE id=$2::uuid AND status='active' AND enrichment_status='running' AND enrichment_revision=$3",
    ).bind(RECORDING).bind(&id).bind(revision).execute(pool).await?;
    ensure!(stale.rows_affected() == 0);

    let next = send(
        &app,
        member_request(Method::POST, Some(&token_a), &post("Astral artist")),
    )
    .await?;
    let next_id = returned_id(&next)?;
    ensure!(next_id != id);
    sqlx::query("UPDATE search_requests SET status='closed' WHERE id=$1::uuid")
        .bind(&id)
        .execute(pool)
        .await?;
    ensure!(
        send(
            &app,
            member_request(Method::POST, Some(&token_a), &action(&id, "retry"))
        )
        .await?
        .status
            == StatusCode::CONFLICT
    );
    ensure!(
        send(
            &app,
            member_request(Method::POST, Some(&token_a), &action(&next_id, "cancel"))
        )
        .await?
        .status
            == StatusCode::OK
    );
    let retried = send(
        &app,
        member_request(Method::POST, Some(&token_a), &action(&id, "retry")),
    )
    .await?;
    ensure!(
        retried.status == StatusCode::OK
            && retried.body["request"]["status"] == "active"
            && retried.body["request"]["enrichmentStatus"] == "queued"
            && retried.body["request"]["closedAt"].is_null()
    );
    sqlx::query("UPDATE search_requests SET enrichment_status='failed' WHERE id=$1::uuid")
        .bind(&id)
        .execute(pool)
        .await?;
    let failed_retry = send(
        &app,
        member_request(Method::POST, Some(&token_a), &action(&id, "retry")),
    )
    .await?;
    ensure!(
        failed_retry.status == StatusCode::OK
            && failed_retry.body["request"]["enrichmentStatus"] == "queued"
    );
    ensure!(
        send(
            &app,
            member_request(Method::POST, Some(&token_a), &action(&id, "retry"))
        )
        .await?
        .status
            == StatusCode::CONFLICT
    );

    phase.set("linked track visibility");
    let track: Uuid = sqlx::query_scalar(
        "INSERT INTO tracks(title,artist,stage,existing_library_key,existing_file_path,detail)
         VALUES('Fixture','Artist','ready','mint-fs:song.flac','/search-fixture-music/song.flac','private detail')
         RETURNING id",
    ).fetch_one(pool).await?;
    sqlx::query(
        "UPDATE search_requests SET track_id=$2,enrichment_status='failed' WHERE id=$1::uuid",
    )
    .bind(&id)
    .bind(track)
    .execute(pool)
    .await?;
    let linked = send(
        &app,
        browser_request(Method::GET, Some("search-web-a"), None, ""),
    )
    .await?;
    let row = linked.body["requests"]
        .as_array()
        .context("missing browser list")?
        .iter()
        .find(|row| row["id"] == id)
        .context("missing linked request")?;
    ensure!(
        row["trackId"] == track.to_string()
            && row["track"]["stage"] == "ready"
            && row["track"]["playable"] == true
            && !row.to_string().contains("private detail")
            && !row.to_string().contains("/search-fixture-music")
    );
    ensure!(
        send(
            &app,
            member_request(Method::POST, Some(&token_a), &action(&id, "retry"))
        )
        .await?
        .status
            == StatusCode::CONFLICT
    );
    sqlx::query("UPDATE tracks SET existing_file_path='/search-fixture-music/unsafe.txt',existing_library_key='mint-fs:unsafe.txt' WHERE id=$1")
        .bind(track).execute(pool).await?;
    let linked = send(&app, member_request(Method::GET, Some(&token_a), "")).await?;
    let row = linked.body["requests"]
        .as_array()
        .context("missing list")?
        .iter()
        .find(|row| row["id"] == id)
        .context("missing linked request")?;
    ensure!(row["track"]["playable"] == false);

    let browser_created = send(
        &app,
        browser_request(
            Method::POST,
            Some("search-web-a"),
            Some(ORIGIN),
            &post("Browser fixture"),
        ),
    )
    .await?;
    let browser_id = returned_id(&browser_created)?;
    ensure!(
        send(
            &app,
            browser_request(
                Method::POST,
                Some("search-web-b"),
                Some(ORIGIN),
                &action(&browser_id, "cancel")
            )
        )
        .await?
        .status
            == StatusCode::NOT_FOUND
    );

    // Hold the conflicting insert open so the router must handle PostgreSQL's
    // concurrent unique-index conflict rather than only a sequential duplicate.
    phase.set("concurrent deduplication and list bounds");
    let mut tx = pool.begin().await?;
    let concurrent: Uuid = sqlx::query_scalar(
        "INSERT INTO search_requests(user_id,query,normalized_query) VALUES($1,'Concurrent Song','Concurrent Song') RETURNING id",
    ).bind(a).fetch_one(&mut *tx).await?;
    let waiting = send(
        &app,
        member_request(Method::POST, Some(&token_a), &post("Concurrent Song")),
    );
    tokio::pin!(waiting);
    ensure!(timeout(Duration::from_millis(150), &mut waiting)
        .await
        .is_err());
    tx.commit().await?;
    let duplicate = timeout(Duration::from_secs(5), waiting).await??;
    ensure!(returned_id(&duplicate)? == concurrent.to_string());
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM search_requests WHERE user_id=$1 AND normalized_query='Concurrent Song' AND status='active'",
    ).bind(a).fetch_one(pool).await?;
    ensure!(count == 1);

    let large_revision: Uuid = sqlx::query_scalar(
        "INSERT INTO search_requests(user_id,query,normalized_query,enrichment_status,enrichment_revision)
         VALUES($1,'Large revision','Large revision','not_found',9007199254740993) RETURNING id",
    )
    .bind(b)
    .fetch_one(pool)
    .await?;
    let browser_list = send(
        &app,
        browser_request(Method::GET, Some("search-web-b"), None, ""),
    )
    .await?;
    let revision_row = browser_list.body["requests"]
        .as_array()
        .context("missing list")?
        .iter()
        .find(|row| row["id"] == large_revision.to_string())
        .context("missing large-revision request")?;
    ensure!(revision_row["enrichmentRevision"] == "9007199254740993");

    sqlx::query(
        "INSERT INTO search_requests(user_id,query,normalized_query,enrichment_status)
                 SELECT $1,'padding '||n,'padding '||n,'not_found' FROM generate_series(1,51) n",
    )
    .bind(b)
    .execute(pool)
    .await?;
    let bounded = send(&app, member_request(Method::GET, Some(&token_b), "")).await?;
    ensure!(
        bounded.body["requests"]
            .as_array()
            .context("missing list")?
            .len()
            == 50
    );

    sqlx::query(
        "UPDATE search_requests SET enrichment_status='not_found'
                 WHERE status='active' AND enrichment_status IN ('queued','running')",
    )
    .execute(pool)
    .await?;
    phase.set("media and mintd startup");
    let (catalog_origin, _catalog, mut received, gate) = worker_catalog().await?;
    let media_root = redis_process.dir.join("music");
    let analysis_cache = redis_process.dir.join("analysis");
    std::fs::create_dir(&media_root)?;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&analysis_cache)?;
    let media_address = unused_address()?;
    let mut media =
        Command::new(std::env::var_os("API_TEST_MEDIA").context("missing media binary")?);
    media
        .env_clear()
        .env("MUSIC_DIR", &media_root)
        .env("MEDIA_GRPC_LISTEN", media_address.to_string())
        .env("TMPDIR", &redis_process.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    pass_library_path(&mut media);
    let mut media = TestProcess(media.spawn()?);
    ready(&mut media, media_address, "media").await?;
    let api_address = unused_address()?;
    let mut command =
        Command::new(std::env::var_os("API_TEST_MINTD_BINARY").context("missing mintd binary")?);
    command
        .env_clear()
        .env("MINTD_ROLES", "api")
        .env("API_LISTEN", api_address.to_string())
        .env("MINT_DATABASE_URL", database.as_str())
        .env(
            "REDIS_URL",
            format!(
                "redis+unix://{}",
                redis_process.dir.join("redis.sock").display()
            ),
        )
        .env("PUBLIC_ORIGIN", ORIGIN)
        .env("MEDIA_GRPC_URL", format!("http://{media_address}"))
        .env("EXISTING_MUSIC_DIR", &media_root)
        .env("ANALYSIS_CACHE_DIR", &analysis_cache)
        .env("MINT_CATALOG_URL", catalog_origin)
        .env("TMPDIR", &redis_process.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(value) = std::env::var_os("API_TEST_FFMPEG") {
        command.env("FFMPEG_PATH", value);
    }
    if let Some(value) = std::env::var_os("API_TEST_FFPROBE") {
        command.env("FFPROBE_PATH", value);
    }
    pass_library_path(&mut command);
    let mut worker = TestProcess(command.spawn()?);
    ready(&mut worker, api_address, "mintd").await?;
    phase.set("runtime create request");
    let member_auth = format!("Cookie: mint_session={token_a}");
    let browser_auth = "Cookie: mint_session=search-web-a";
    let work = runtime_request(
        api_address,
        BROWSER,
        &member_auth,
        Some(&post("Sentinel Artist")),
    )
    .await?;
    let work_id = work["request"]["id"]
        .as_str()
        .context("runtime did not create request")?
        .to_owned();
    ensure!(work["request"]["enrichmentStatus"] == "queued");
    for (path, authentication) in [(BROWSER, member_auth.as_str()), (BROWSER, browser_auth)] {
        phase.set("runtime browser list");
        let response = runtime_request(api_address, path, authentication, None).await?;
        ensure!(response["requests"]
            .as_array()
            .context("missing runtime list")?
            .iter()
            .any(|row| row["id"] == work_id));
    }
    phase.set("runtime catalog claim and cancellation");
    timeout(Duration::from_secs(8), received.recv())
        .await?
        .context("worker did not query the fixture catalog")?;
    ensure!(worker.0.try_wait()?.is_none(), "worker exited unexpectedly");
    let (old_revision, old_recording) = wait_for_status(pool, &work_id, "running").await?;
    ensure!(old_recording.is_none());
    let cancelled = runtime_request(
        api_address,
        BROWSER,
        &member_auth,
        Some(&action(&work_id, "cancel")),
    )
    .await?;
    ensure!(cancelled["request"]["status"] == "cancelled");
    sqlx::query("UPDATE search_requests SET status='closed' WHERE id=$1::uuid")
        .bind(&work_id)
        .execute(pool)
        .await?;
    phase.set("runtime retry and catalog completion");
    let retried = runtime_request(
        api_address,
        BROWSER,
        browser_auth,
        Some(&action(&work_id, "retry")),
    )
    .await?;
    ensure!(retried["request"]["enrichmentStatus"] == "queued");
    gate.add_permits(1);
    timeout(Duration::from_secs(8), received.recv())
        .await?
        .context("worker did not reclaim the retried request")?;
    let (new_revision, recording) = wait_for_status(pool, &work_id, "running").await?;
    ensure!(
        new_revision > old_revision && recording.is_none(),
        "stale worker result was published"
    );
    gate.add_permits(1);
    let (_, recording) = wait_for_status(pool, &work_id, "complete").await?;
    ensure!(recording.as_deref() == Some(RECORDING));
    let resolved = send(&app, member_request(Method::GET, Some(&token_a), "")).await?;
    let row = resolved.body["requests"]
        .as_array()
        .context("missing list")?
        .iter()
        .find(|row| row["id"] == work_id)
        .context("missing completed request")?;
    ensure!(row["musicBrainzRecordingId"] == RECORDING && row["track"].is_null());
    drop(worker);
    drop(media);

    phase.set("rate limiting and Redis inspection");
    // Native and browser mutations share the original per-account fixed window.
    for i in 0..30 {
        let request = if i % 2 == 0 {
            member_request(Method::POST, Some(&token_c), &post("x"))
        } else {
            browser_request(Method::POST, Some("search-web-c"), Some(ORIGIN), &post("x"))
        };
        ensure!(send(&app, request).await?.status == StatusCode::BAD_REQUEST);
    }
    ensure!(
        send(
            &app,
            member_request(Method::POST, Some(&token_c), &post("throttled"))
        )
        .await?
        .status
            == StatusCode::TOO_MANY_REQUESTS
    );
    let mut redis = redis_client
        .get_multiplexed_async_connection()
        .await
        .context("connecting to Redis for rate-limit inspection")?;
    let ttl: i64 = redis::cmd("TTL")
        .arg(format!("mint:rl:search-request:{c}"))
        .query_async(&mut redis)
        .await
        .context("reading Redis rate-limit TTL")?;
    let bull_keys: Vec<String> = redis::cmd("KEYS")
        .arg("bull:*")
        .query_async(&mut redis)
        .await
        .context("reading Redis queue keys")?;
    ensure!((1..=600).contains(&ttl) && bull_keys.is_empty());

    phase.set("revocation during mutation");
    let mut revoke = pool.begin().await?;
    sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
        .bind(revoked)
        .execute(&mut *revoke)
        .await?;
    let waiting_app = app.clone();
    let waiting_request = member_request(
        Method::POST,
        Some(&token_r),
        &post("Revoked during mutation"),
    );
    let waiting = tokio::spawn(async move { send(&waiting_app, waiting_request).await });
    timeout(Duration::from_secs(5), async {
        loop {
            let blocked: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database()
                 AND wait_event_type='Lock' AND query LIKE 'SELECT id FROM users WHERE id=$1 AND status=%')",
            ).fetch_one(pool).await?;
            if blocked { return Ok::<_, sqlx::Error>(()); }
            sleep(Duration::from_millis(20)).await;
        }
    }).await.context("mutation did not wait for account lock")??;
    revoke.commit().await?;
    ensure!(waiting.await??.status == StatusCode::UNAUTHORIZED);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM search_requests WHERE user_id=$1")
        .bind(revoked)
        .fetch_one(pool)
        .await?;
    ensure!(count == 0);

    phase.set("Redis outage handling");
    drop(redis);
    redis_process.child.take();
    ensure!(
        send(
            &app,
            member_request(Method::POST, Some(&token_a), &post("Redis unavailable"))
        )
        .await?
        .status
            == StatusCode::SERVICE_UNAVAILABLE
    );
    ensure!(
        send(&app, member_request(Method::GET, Some(&token_a), ""))
            .await?
            .status
            == StatusCode::OK
    );
    Ok(())
}
