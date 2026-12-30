use super::*;
use anyhow::{ensure, Context, Result};
use std::{
    process::{Child, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::sleep,
};
use tower::ServiceExt;

const USER_A: &str = "00000000-0000-4000-8000-000000000001";
const USER_B: &str = "00000000-0000-4000-8000-000000000011";
const TRACK: &str = "00000000-0000-4000-8000-000000000002";
const ACQUIRED: &str = "00000000-0000-4000-8000-000000000003";
const INVALID_MEDIA: &str = "00000000-0000-4000-8000-000000000004";
const QUEUED: &str = "00000000-0000-4000-8000-000000000005";
const A: &str = "Cookie: mint_session=lyrics-a\r\n";
const B: &str = "Cookie: mint_session=lyrics-b\r\n";
const A_POST: &str = "Cookie: mint_session=lyrics-a\r\nOrigin: https://allowed.example\r\n";
const B_POST: &str = "Cookie: mint_session=lyrics-b\r\nOrigin: https://allowed.example\r\n";
const BEFORE_POST: &str =
    "Cookie: mint_session=lyrics-before\r\nOrigin: https://allowed.example\r\n";
const CANCEL_POST: &str =
    "Cookie: mint_session=lyrics-cancel\r\nOrigin: https://allowed.example\r\n";
const EXPIRE_POST: &str =
    "Cookie: mint_session=lyrics-expire\r\nOrigin: https://allowed.example\r\n";

fn browser_path(id: &str) -> String {
    format!("/api/player/lyrics/{id}/matches")
}

#[test]
fn match_query_and_correction_validation() {
    for query in [None, Some("q="), Some("q=%20a%20"), Some("q=x&q=valid")] {
        assert!(!match_query_valid(query));
    }
    assert!(match_query_valid(Some("q=%EF%BB%BFab%EF%BB%BF")));
    assert!(match_query_valid(Some("q=%F0%9F%98%80")));
    assert!(match_query_valid(Some(&format!("q={}", "x".repeat(150)))));
    assert!(!match_query_valid(Some(&format!("q={}", "x".repeat(151)))));
    assert!(!match_query_valid(Some(&format!(
        "other={}&q=ok",
        "x".repeat(MAX_MATCH_QUERY_BYTES)
    ))));

    let default = correction_input(&json!({"ignored": true})).unwrap();
    assert!(!default.lyrics_id && !default.reset && default.offset_ms == 0);
    for input in [
        json!({"offsetMs": -30001}),
        json!({"offsetMs": 30001}),
        json!({"offsetMs": 0.5}),
        json!({"offsetMs": null}),
        json!({"reset": null}),
        json!({"reset": 1}),
        json!({"lyricsId": null}),
        json!({"lyricsId": 0}),
        json!({"lyricsId": 1.5}),
        json!({"lyricsId": 9_007_199_254_740_992_u64}),
        json!([]),
    ] {
        assert!(correction_input(&input).is_none(), "{input}");
    }
    for offset in [-30_000, 30_000] {
        let parsed = correction_input(&json!({"offsetMs": offset, "lyricsId": 1.0})).unwrap();
        assert_eq!(parsed.offset_ms, offset);
        assert!(parsed.lyrics_id);
    }
}

struct TestProcess(Child);

impl Drop for TestProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct TestServer(JoinHandle<()>);

impl Drop for TestServer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct HttpResponse {
    status: u16,
    headers: String,
    body: Value,
}

async fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &str,
    body: &[u8],
) -> Result<HttpResponse> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n",
        body.len()
    );
    socket.write_all(head.as_bytes()).await?;
    socket.write_all(body).await?;
    read_response(&mut socket).await
}

async fn chunked_request(
    port: u16,
    path: &str,
    headers: &str,
    body: &[u8],
) -> Result<HttpResponse> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n{headers}\r\n{:x}\r\n",
        body.len()
    );
    socket.write_all(head.as_bytes()).await?;
    socket.write_all(body).await?;
    socket.write_all(b"\r\n0\r\n\r\n").await?;
    read_response(&mut socket).await
}

async fn read_response(socket: &mut TcpStream) -> Result<HttpResponse> {
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(12), socket.read_to_end(&mut bytes)).await??;
    let split = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .context("invalid HTTP response")?;
    let head = String::from_utf8(bytes[..split].to_vec())?;
    let status = head
        .split_whitespace()
        .nth(1)
        .context("missing HTTP status")?
        .parse()?;
    let body = if bytes.len() == split + 4 {
        Value::Null
    } else {
        serde_json::from_slice(&bytes[split + 4..]).context("invalid response JSON")?
    };
    Ok(HttpResponse {
        status,
        headers: head,
        body,
    })
}

async fn expect(
    port: u16,
    method: &str,
    path: &str,
    headers: &str,
    body: &[u8],
    status: u16,
) -> Result<Value> {
    let response = request(port, method, path, headers, body).await?;
    ensure!(
        response.status == status,
        "{method} {path}: expected {status}, got {}: {}",
        response.status,
        response.body
    );
    ensure!(
        response
            .headers
            .to_ascii_lowercase()
            .contains("cache-control: private, no-store"),
        "response was not private"
    );
    Ok(response.body)
}

fn database_url() -> Result<url::Url> {
    let input = std::env::var("API_TEST_DATABASE_URL")?;
    let url = url::Url::parse(&input).context("invalid disposable database URL")?;
    let rest = input.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    let (authority, raw_path) = rest.split_once('/').unwrap_or(("", ""));
    let authority = authority.rsplit('@').next().unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && (port.is_empty() || port.bytes().all(|byte| byte.is_ascii_digit()))
            && url.host_str() == Some("127.0.0.1")
            && raw_path == "mint_library_test"
            && url.path() == "/mint_library_test"
            && url.query().is_none()
            && url.fragment().is_none(),
        "API_TEST_DATABASE_URL must target literal loopback and mint_library_test"
    );
    Ok(url)
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

async fn free_port() -> Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0").await?.local_addr()?.port())
}

async fn clear_rate(state: &State, user: &str) -> Result<()> {
    let mut conn = state.redis.get_multiplexed_async_connection().await?;
    redis::cmd("DEL")
        .arg(format!("mint:rl:lyrics-match:{user}"))
        .query_async::<i64>(&mut conn)
        .await?;
    Ok(())
}

async fn wait_for_lock(pool: &PgPool, pattern: &str) -> Result<()> {
    timeout(Duration::from_secs(2), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() \
                 AND wait_event_type='Lock' AND query LIKE $1 AND pid<>pg_backend_pid())",
            )
            .bind(pattern)
            .fetch_one(pool)
            .await?;
            if waiting {
                return Ok::<(), sqlx::Error>(());
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("operation did not reach the expected database lock")??;
    Ok(())
}

async fn offset(pool: &PgPool, user: &str) -> Result<Option<i32>> {
    Ok(
        sqlx::query_scalar("SELECT offset_ms FROM lyric_matches WHERE user_id=$1 AND track_id=$2")
            .bind(Uuid::parse_str(user)?)
            .bind(Uuid::parse_str(TRACK)?)
            .fetch_optional(pool)
            .await?,
    )
}

async fn insert_session(pool: &PgPool, token: &str, user: &str, agent: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour',$3)",
    )
    .bind(hash(token))
    .bind(Uuid::parse_str(user)?)
    .bind(agent)
    .execute(pool)
    .await?;
    Ok(())
}

async fn run_contract(pool: &PgPool) -> Result<()> {
    sqlx::raw_sql(
        "INSERT INTO users(id,email,name,password_hash,status,role) VALUES \
         ('00000000-0000-4000-8000-000000000001','a@example.test','A','fixture','active','admin'), \
         ('00000000-0000-4000-8000-000000000011','b@example.test','B','fixture','active','user'), \
         ('00000000-0000-4000-8000-000000000012','disabled@example.test','D','fixture','disabled','user'); \
         INSERT INTO tracks(id,title,artist,existing_library_key,existing_file_path,file_path,stage) VALUES \
         ('00000000-0000-4000-8000-000000000002','Title','Artist','mint-fs:song.mp3','/lyrics-test-music/song.mp3',NULL,'ready'), \
         ('00000000-0000-4000-8000-000000000003','Acquired','Artist',NULL,NULL,'/lyrics-test-acquired/song.flac','ready'), \
         ('00000000-0000-4000-8000-000000000004','Invalid','Artist',NULL,NULL,'/lyrics-test-acquired/song.txt','ready'), \
         ('00000000-0000-4000-8000-000000000005','Queued','Artist','mint-fs:queued.mp3','/lyrics-test-music/queued.mp3',NULL,'queued'); \
         INSERT INTO lyric_matches(user_id,track_id,lyrics,offset_ms) VALUES \
         ('00000000-0000-4000-8000-000000000001','00000000-0000-4000-8000-000000000002','{\"plainLyrics\":\"A saved\"}',1250), \
         ('00000000-0000-4000-8000-000000000011','00000000-0000-4000-8000-000000000002','{\"plainLyrics\":\"B saved\"}',700)",
    )
    .execute(pool)
    .await?;
    for token in ["lyrics-a", "lyrics-before", "lyrics-cancel"] {
        insert_session(pool, token, USER_A, "browser").await?;
    }
    insert_session(pool, "lyrics-b", USER_B, "browser").await?;
    insert_session(
        pool,
        "lyrics-disabled",
        "00000000-0000-4000-8000-000000000012",
        "browser",
    )
    .await?;
    let redis_port = free_port().await?;
    let mut redis_password = [0_u8; 32];
    OsRng.fill_bytes(&mut redis_password);
    let redis_password = hex::encode(redis_password);
    let mut redis = TestProcess(
        Command::new(std::env::var("API_TEST_REDIS_SERVER")?)
            .args([
                "--bind",
                "127.0.0.1",
                "--port",
                &redis_port.to_string(),
                "--save",
                "",
                "--appendonly",
                "no",
                "--requirepass",
                &redis_password,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let redis_client =
        redis::Client::open(format!("redis://:{redis_password}@127.0.0.1:{redis_port}/"))?;
    timeout(Duration::from_secs(10), async {
        loop {
            if let Some(status) = redis.0.try_wait()? {
                anyhow::bail!("test-owned Redis exited before readiness: {status}");
            }
            if let Ok(mut conn) = redis_client.get_multiplexed_async_connection().await {
                if matches!(
                    redis::cmd("PING").query_async::<String>(&mut conn).await,
                    Ok(value) if value == "PONG"
                ) {
                    return Ok::<(), anyhow::Error>(());
                }
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .context("test-owned Redis did not start")??;

    let media_canary = TcpListener::bind("127.0.0.1:0").await?;
    let media_url = format!("http://{}", media_canary.local_addr()?);
    let state = State {
        db: pool.clone(),
        redis: redis_client,
        media: Endpoint::from_shared(media_url)?.connect_lazy(),
        music_dir: "/lyrics-test-music".into(),
        acquired_dir: Some("/lyrics-test-acquired".into()),
        browser_origins: Arc::new(vec![
            "https://allowed.example".into(),
            "https://also-allowed.example".into(),
        ]),
        password_slots: Arc::new(Semaphore::new(1)),
        login_slots: Arc::new(Semaphore::new(1)),
        stream_slots: Arc::new(Semaphore::new(1)),
        artwork_slots: Arc::new(Semaphore::new(1)),
        dummy_hash: Arc::new(String::new()),
        browser_audio: true,
        browser_queue: false,
        browser_auth: false,
        browser_auth_policy: browser_auth::BrowserAuthPolicy::default(),
        public_library: false,
        trust_proxy: false,
        programs: Default::default(),
        stem: None,
        links: Default::default(),
    };
    let app = router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = TestServer(tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    }));
    let browser = browser_path(TRACK);
    for credentials in [
        "",
        "Cookie: mint_session=lyrics-disabled\r\n",
        "Authorization: Bearer fixture\r\n",
    ] {
        expect(port, "GET", &browser, credentials, b"", 401).await?;
    }
    let options = request(port, "OPTIONS", &browser, "", b"").await?;
    ensure!(
        options.status == 204
            && options
                .headers
                .to_ascii_lowercase()
                .contains("allow: get, head, options, post")
    );
    expect(port, "HEAD", &browser, A, b"", 400).await?;
    ensure!(
        expect(port, "HEAD", &format!("{browser}?q=artist"), A, b"", 503,)
            .await?
            .is_null()
    );
    expect(port, "DELETE", &browser, A, b"", 405).await?;
    expect(port, "POST", &browser, A, b"{}", 403).await?;
    expect(
        port,
        "POST",
        &browser,
        "Cookie: mint_session=lyrics-a\r\nOrigin: https://evil.example\r\n",
        b"{}",
        403,
    )
    .await?;
    expect(
        port,
        "POST",
        &browser,
        "Cookie: mint_session=lyrics-a\r\nOrigin: https://allowed.example\r\nOrigin: https://allowed.example\r\n",
        b"{}",
        403,
    )
    .await?;
    expect(
        port,
        "POST",
        &browser,
        "Cookie: mint_session=lyrics-a\r\nOrigin: https://also-allowed.example\r\n",
        br#"{"offsetMs":-500}"#,
        200,
    )
    .await?;
    let saved = expect(
        port,
        "GET",
        &format!("/api/player/lyrics/{TRACK}"),
        A,
        b"",
        200,
    )
    .await?;
    ensure!(saved["lyrics"]["plainLyrics"] == "A saved" && saved["offsetMs"] == -500);
    let other = expect(
        port,
        "GET",
        &format!("/api/player/lyrics/{TRACK}"),
        B,
        b"",
        200,
    )
    .await?;
    ensure!(other["lyrics"]["plainLyrics"] == "B saved" && other["offsetMs"] == 700);
    for path in [
        browser_path("invalid"),
        browser_path("aaaaaaaa-aaaa-0aaa-aaaa-aaaaaaaaaaaa"),
    ] {
        expect(port, "GET", &path, A, b"", 400).await?;
    }
    for id in [
        INVALID_MEDIA,
        QUEUED,
        "00000000-0000-4000-8000-000000000099",
    ] {
        expect(port, "GET", &browser_path(id), A, b"", 404).await?;
        expect(port, "POST", &browser_path(id), A_POST, b"{}", 404).await?;
    }
    expect(
        port,
        "GET",
        &format!("{}?q=artist", browser_path(ACQUIRED)),
        A,
        b"",
        503,
    )
    .await?;

    clear_rate(&state, USER_A).await?;
    for suffix in ["", "?q=", "?q=x", "?q=x&q=valid", "?q=%20x%20"] {
        let body = expect(port, "GET", &format!("{browser}{suffix}"), A, b"", 400).await?;
        ensure!(body["error"] == "Enter a title and artist (2–150 characters)");
    }
    for query in [
        "q=artist+title".to_owned(),
        "q=%F0%9F%98%80".to_owned(),
        format!("q={}", "x".repeat(150)),
    ] {
        let body = expect(port, "GET", &format!("{browser}?{query}"), A, b"", 503).await?;
        ensure!(body["error"] == LYRICS_UNAVAILABLE);
    }
    expect(
        port,
        "GET",
        &format!("{browser}?q={}", "x".repeat(151)),
        A,
        b"",
        400,
    )
    .await?;
    clear_rate(&state, USER_A).await?;
    for malformed in [b"".as_slice(), b"{".as_slice(), b"\xff".as_slice()] {
        let body = expect(port, "POST", &browser, A_POST, malformed, 400).await?;
        ensure!(body["error"] == "Invalid JSON or correction exceeds its 4 KB limit");
    }
    for invalid in [
        br#"[]"#.as_slice(),
        br#"{"lyricsId":null}"#.as_slice(),
        br#"{"lyricsId":0}"#.as_slice(),
        br#"{"lyricsId":1.5}"#.as_slice(),
        br#"{"offsetMs":30001}"#.as_slice(),
        br#"{"offsetMs":-30001}"#.as_slice(),
        br#"{"offsetMs":1.5}"#.as_slice(),
        br#"{"offsetMs":null}"#.as_slice(),
        br#"{"reset":"true"}"#.as_slice(),
    ] {
        let body = expect(port, "POST", &browser, A_POST, invalid, 400).await?;
        ensure!(body["error"] == "Invalid lyrics correction");
    }
    let body_4096 = format!(r#"{{"ignored":"{}"}}"#, "x".repeat(4096 - 14));
    ensure!(body_4096.len() == 4096);
    expect(port, "POST", &browser, A_POST, body_4096.as_bytes(), 200).await?;
    let body_4097 = format!("{body_4096} ");
    let too_large = expect(port, "POST", &browser, A_POST, body_4097.as_bytes(), 400).await?;
    ensure!(too_large["error"] == "Invalid JSON or correction exceeds its 4 KB limit");
    let chunked = chunked_request(port, &browser, A_POST, body_4097.as_bytes()).await?;
    ensure!(
        chunked.status == 400
            && chunked.body["error"] == "Invalid JSON or correction exceeds its 4 KB limit"
            && chunked
                .headers
                .to_ascii_lowercase()
                .contains("cache-control: private, no-store")
    );
    for offset in [-30_000, 30_000] {
        let body = format!(r#"{{"offsetMs":{offset}}}"#);
        expect(port, "POST", &browser, A_POST, body.as_bytes(), 200).await?;
        ensure!(self::offset(pool, USER_A).await? == Some(offset));
    }
    let before = sqlx::query_scalar::<_, String>(
        "SELECT lyrics::text FROM lyric_matches WHERE user_id=$1 AND track_id=$2",
    )
    .bind(Uuid::parse_str(USER_A)?)
    .bind(Uuid::parse_str(TRACK)?)
    .fetch_one(pool)
    .await?;
    for body in [
        br#"{"lyricsId":99,"offsetMs":0}"#.as_slice(),
        br#"{"lyricsId":99,"reset":true}"#.as_slice(),
    ] {
        let result = expect(port, "POST", &browser, A_POST, body, 503).await?;
        ensure!(result["error"] == LYRICS_UNAVAILABLE);
        ensure!(offset(pool, USER_A).await? == Some(30_000));
    }
    let after = sqlx::query_scalar::<_, String>(
        "SELECT lyrics::text FROM lyric_matches WHERE user_id=$1 AND track_id=$2",
    )
    .bind(Uuid::parse_str(USER_A)?)
    .bind(Uuid::parse_str(TRACK)?)
    .fetch_one(pool)
    .await?;
    ensure!(before == after && after.contains("A saved"));
    expect(port, "POST", &browser, B_POST, br#"{"reset":true}"#, 200).await?;
    ensure!(offset(pool, USER_B).await?.is_none() && offset(pool, USER_A).await? == Some(30_000));
    expect(port, "POST", &browser, B_POST, br#"{}"#, 200).await?;
    ensure!(offset(pool, USER_B).await? == Some(0));
    let missing = expect(
        port,
        "GET",
        &format!("/api/player/lyrics/{TRACK}"),
        B,
        b"",
        200,
    )
    .await?;
    ensure!(
        missing["lyrics"].is_null()
            && missing["offsetMs"] == 0
            && missing["warnings"][0] == LYRICS_UNAVAILABLE
    );

    clear_rate(&state, USER_A).await?;
    for _ in 0..4 {
        expect(port, "GET", &format!("{browser}?q=artist"), A, b"", 503).await?;
        expect(port, "POST", &browser, A_POST, br#"{"offsetMs":8}"#, 200).await?;
    }
    expect(port, "GET", &format!("{browser}?q=artist"), A, b"", 503).await?;
    expect(port, "POST", &browser, A_POST, br#"{"lyricsId":99}"#, 503).await?;
    let limited_search = expect(port, "GET", &format!("{browser}?q=artist"), A, b"", 429).await?;
    ensure!(limited_search["error"] == "Too many searches. Wait one minute.");
    let limited_write = expect(port, "POST", &browser, A_POST, b"{}", 429).await?;
    ensure!(limited_write["error"] == "Too many corrections. Wait one minute.");
    let mut redis_conn = state.redis.get_multiplexed_async_connection().await?;
    let ttl: i64 = redis::cmd("TTL")
        .arg(format!("mint:rl:lyrics-match:{USER_A}"))
        .query_async(&mut redis_conn)
        .await?;
    ensure!((1..=60).contains(&ttl));
    expect(
        port,
        "POST",
        &browser,
        A_POST,
        br#"{"lyricsId":99,"reset":true}"#,
        503,
    )
    .await?;
    ensure!(offset(pool, USER_A).await? == Some(8));
    expect(port, "POST", &browser, A_POST, br#"{"reset":true}"#, 200).await?;
    ensure!(offset(pool, USER_A).await?.is_none() && offset(pool, USER_B).await? == Some(0));
    sqlx::query("INSERT INTO lyric_matches(user_id,track_id,lyrics,offset_ms) VALUES($1,$2,'{\"plainLyrics\":\"A saved\"}',100)")
        .bind(Uuid::parse_str(USER_A)?)
        .bind(Uuid::parse_str(TRACK)?)
        .execute(pool)
        .await?;
    clear_rate(&state, USER_A).await?;

    let mut track_lock = pool.begin().await?;
    sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *track_lock)
        .await?;
    let pending_path = browser.clone();
    let pending = tokio::spawn(async move {
        request(
            port,
            "POST",
            &pending_path,
            BEFORE_POST,
            br#"{"offsetMs":111}"#,
        )
        .await
    });
    wait_for_lock(pool, "%FROM tracks t WHERE%").await?;
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(hash("lyrics-before"))
        .execute(pool)
        .await?;
    track_lock.rollback().await?;
    ensure!(pending.await??.status == 401);
    ensure!(offset(pool, USER_A).await? == Some(100));

    let mut track_update = pool.begin().await?;
    sqlx::query("UPDATE tracks SET stage='queued' WHERE id=$1")
        .bind(Uuid::parse_str(TRACK)?)
        .execute(&mut *track_update)
        .await?;
    let pending_path = browser.clone();
    let pending = tokio::spawn(async move {
        request(port, "POST", &pending_path, A_POST, br#"{"offsetMs":222}"#).await
    });
    wait_for_lock(pool, "%FOR SHARE OF t%").await?;
    track_update.commit().await?;
    ensure!(pending.await??.status == 404);
    ensure!(offset(pool, USER_A).await? == Some(100));
    sqlx::query("UPDATE tracks SET stage='ready' WHERE id=$1")
        .bind(Uuid::parse_str(TRACK)?)
        .execute(pool)
        .await?;

    let mut row_lock = pool.begin().await?;
    sqlx::query("SELECT offset_ms FROM lyric_matches WHERE user_id=$1 AND track_id=$2 FOR UPDATE")
        .bind(Uuid::parse_str(USER_A)?)
        .bind(Uuid::parse_str(TRACK)?)
        .fetch_one(&mut *row_lock)
        .await?;
    let cancel_request = Request::builder()
        .method(Method::POST)
        .uri(&browser)
        .header(header::COOKIE, "mint_session=lyrics-cancel")
        .header(header::ORIGIN, "https://allowed.example")
        .body(Body::from(r#"{"offsetMs":333}"#))?;
    let canceled = tokio::spawn(router(state.clone()).oneshot(cancel_request));
    wait_for_lock(pool, "%INSERT INTO lyric_matches%").await?;
    canceled.abort();
    let _ = canceled.await;
    let revoke_pool = pool.clone();
    let revoke = tokio::spawn(async move {
        sqlx::query("DELETE FROM sessions WHERE id=$1")
            .bind(hash("lyrics-cancel"))
            .execute(&revoke_pool)
            .await
    });
    sleep(Duration::from_millis(100)).await;
    ensure!(
        !revoke.is_finished(),
        "cancellation released the session guard"
    );
    row_lock.rollback().await?;
    timeout(Duration::from_secs(5), revoke).await???;
    ensure!(offset(pool, USER_A).await? == Some(333));
    expect(port, "POST", &browser, CANCEL_POST, b"{}", 401).await?;

    insert_session(pool, "lyrics-expire", USER_A, "browser").await?;
    sqlx::query(
        "UPDATE sessions SET expires_at=clock_timestamp()+interval '2 seconds' WHERE id=$1",
    )
    .bind(hash("lyrics-expire"))
    .execute(pool)
    .await?;
    let mut row_lock = pool.begin().await?;
    sqlx::query("SELECT offset_ms FROM lyric_matches WHERE user_id=$1 AND track_id=$2 FOR UPDATE")
        .bind(Uuid::parse_str(USER_A)?)
        .bind(Uuid::parse_str(TRACK)?)
        .fetch_one(&mut *row_lock)
        .await?;
    let pending_path = browser.clone();
    let pending = tokio::spawn(async move {
        request(
            port,
            "POST",
            &pending_path,
            EXPIRE_POST,
            br#"{"offsetMs":444}"#,
        )
        .await
    });
    wait_for_lock(pool, "%INSERT INTO lyric_matches%").await?;
    sleep(Duration::from_millis(2200)).await;
    row_lock.rollback().await?;
    ensure!(
        pending.await??.status == 401,
        "expired correction committed"
    );
    ensure!(offset(pool, USER_A).await? == Some(333));

    let mut row_lock = pool.begin().await?;
    sqlx::query("SELECT offset_ms FROM lyric_matches WHERE user_id=$1 AND track_id=$2 FOR UPDATE")
        .bind(Uuid::parse_str(USER_B)?)
        .bind(Uuid::parse_str(TRACK)?)
        .fetch_one(&mut *row_lock)
        .await?;
    let pending_path = browser.clone();
    let pending_auth = B_POST.to_owned();
    let pending = tokio::spawn(async move {
        request(
            port,
            "POST",
            &pending_path,
            &pending_auth,
            br#"{"offsetMs":4321}"#,
        )
        .await
    });
    wait_for_lock(pool, "%INSERT INTO lyric_matches%").await?;
    let disable_pool = pool.clone();
    let user_b = Uuid::parse_str(USER_B)?;
    let disable = tokio::spawn(async move {
        sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
            .bind(user_b)
            .execute(&disable_pool)
            .await
    });
    sleep(Duration::from_millis(100)).await;
    ensure!(
        !disable.is_finished(),
        "membership revocation bypassed the browser mutation guard"
    );
    row_lock.rollback().await?;
    ensure!(timeout(Duration::from_secs(5), pending).await???.status == 200);
    timeout(Duration::from_secs(5), disable).await???;
    ensure!(offset(pool, USER_B).await? == Some(4321));
    expect(port, "POST", &browser, B_POST, b"{}", 401).await?;
    sqlx::query("UPDATE users SET status='active' WHERE id=$1")
        .bind(Uuid::parse_str(USER_B)?)
        .execute(pool)
        .await?;
    sqlx::query("UPDATE lyric_matches SET offset_ms=0 WHERE user_id=$1 AND track_id=$2")
        .bind(Uuid::parse_str(USER_B)?)
        .bind(Uuid::parse_str(TRACK)?)
        .execute(pool)
        .await?;

    let mut row_lock = pool.begin().await?;
    sqlx::query("SELECT offset_ms FROM lyric_matches WHERE user_id=$1 AND track_id=$2 FOR UPDATE")
        .bind(Uuid::parse_str(USER_A)?)
        .bind(Uuid::parse_str(TRACK)?)
        .fetch_one(&mut *row_lock)
        .await?;
    let pending_path = browser.clone();
    let pending = tokio::spawn(async move {
        request(port, "POST", &pending_path, A_POST, br#"{"offsetMs":555}"#).await
    });
    wait_for_lock(pool, "%INSERT INTO lyric_matches%").await?;
    let timed_out = timeout(Duration::from_secs(5), pending).await???;
    ensure!(timed_out.status == 503, "blocked write was not bounded");
    row_lock.rollback().await?;
    sleep(Duration::from_millis(100)).await;
    ensure!(offset(pool, USER_A).await? == Some(333));

    clear_rate(&state, USER_A).await?;
    sqlx::query("ALTER TABLE lyric_matches RENAME TO lyric_matches_fixture_hidden")
        .execute(pool)
        .await?;
    let failed = request(port, "POST", &browser, A_POST, br#"{"offsetMs":555}"#).await?;
    sqlx::query("ALTER TABLE lyric_matches_fixture_hidden RENAME TO lyric_matches")
        .execute(pool)
        .await?;
    ensure!(
        failed.status == 503
            && failed.body["error"] == "Lyrics could not be saved. Check the connection and retry."
            && !failed.body.to_string().contains("lyric_matches")
    );
    ensure!(offset(pool, USER_A).await? == Some(333));

    redis.0.kill()?;
    redis.0.wait()?;
    let failed_search = expect(port, "GET", &format!("{browser}?q=artist"), A, b"", 503).await?;
    ensure!(failed_search["error"] == LYRICS_UNAVAILABLE);
    let failed = expect(port, "POST", &browser, A_POST, br#"{"offsetMs":666}"#, 503).await?;
    ensure!(failed["error"] == "Lyrics could not be saved. Check the connection and retry.");
    ensure!(offset(pool, USER_A).await? == Some(333));
    expect(port, "POST", &browser, A_POST, br#"{"reset":true}"#, 200).await?;
    ensure!(offset(pool, USER_A).await?.is_none() && offset(pool, USER_B).await? == Some(0));
    ensure!(
        timeout(Duration::from_millis(150), media_canary.accept())
            .await
            .is_err(),
        "lyrics correction unexpectedly contacted the media service"
    );
    drop(server);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a disposable loopback PostgreSQL base and task-owned Redis binary"]
async fn stored_lyrics_corrections_http_storage_contract() -> Result<()> {
    let mut url = database_url()?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let database = format!("mint_lyrics_correction_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!(
        "CREATE DATABASE \"{database}\" TEMPLATE template0"
    ))
    .execute(&admin)
    .await?;
    let result: Result<()> = async {
        url.set_path(&database);
        let pool = PgPoolOptions::new()
            .max_connections(16)
            .connect(url.as_str())
            .await?;
        let result = async {
            migrate(&pool).await?;
            run_contract(&pool).await
        }
        .await;
        pool.close().await;
        result
    }
    .await;
    let cleanup = sqlx::query(&format!("DROP DATABASE \"{database}\" WITH (FORCE)"))
        .execute(&admin)
        .await;
    admin.close().await;
    result?;
    cleanup?;
    Ok(())
}
