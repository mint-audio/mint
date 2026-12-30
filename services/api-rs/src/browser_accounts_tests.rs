use super::*;
use anyhow::{anyhow, ensure, Context, Result};
use argon2::PasswordVerifier;
use futures_util::StreamExt;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::{
    process::{Child, Command, Stdio},
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    task::JoinHandle,
    time::sleep,
};
use tonic::transport::Endpoint;

const ORIGIN: &str = "https://allowed.example";
const ADMIN: &str = "00000000-0000-4000-8000-000000000001";
const MEMBER: &str = "00000000-0000-4000-8000-000000000002";
const ADMIN2: &str = "00000000-0000-4000-8000-000000000003";
const ADMIN_COOKIE: &str = "account-test-admin";
const ADMIN2_COOKIE: &str = "account-test-second-admin";
const MEMBER_COOKIE: &str = "account-test-member";
const PASSWORD: &str = "correct horse battery";

fn uuid(value: &str) -> Uuid {
    Uuid::parse_str(value).expect("fixture UUID")
}

fn access(email: &str) -> String {
    json!({
        "name":"  Alice Example  ", "email":email,
        "password":PASSWORD, "confirm":PASSWORD,
        "note":"  Hello admin  ", "website":""
    })
    .to_string()
}

fn headers(ip: &str, cookie: Option<&str>) -> String {
    let cookie = cookie
        .map(|value| format!("Cookie: mint_session={value}\r\n"))
        .unwrap_or_default();
    format!(
        "Origin: {ORIGIN}\r\nContent-Type: application/json\r\nX-Forwarded-For: {ip}\r\n{cookie}"
    )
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
    body: &str,
) -> Result<HttpResponse> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    socket
        .write_all(
            format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await?;
    let mut wire = Vec::new();
    timeout(Duration::from_secs(16), socket.read_to_end(&mut wire)).await??;
    let split = wire
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .context("missing HTTP headers")?;
    let headers = String::from_utf8(wire[..split].to_vec())?;
    let status = headers
        .split_whitespace()
        .nth(1)
        .context("missing status")?
        .parse()?;
    let body = serde_json::from_slice(&wire[split + 4..]).context("non-JSON response")?;
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

fn expect(response: &HttpResponse, status: u16) -> Result<()> {
    ensure!(
        response.status == status,
        "expected HTTP {status}, got {}: {}",
        response.status,
        response.body
    );
    ensure!(
        response
            .headers
            .to_ascii_lowercase()
            .contains("cache-control: private, no-store"),
        "private no-store missing from HTTP {status}"
    );
    Ok(())
}

fn response_cookie(response: &HttpResponse) -> Result<String> {
    let line = response
        .headers
        .lines()
        .find(|line| line.to_ascii_lowercase().starts_with("set-cookie:"))
        .context("missing cookie")?;
    Ok(line
        .split_once("mint_session=")
        .context("missing session cookie")?
        .1
        .split(';')
        .next()
        .context("invalid session cookie")?
        .to_owned())
}

pub(crate) struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Server(JoinHandle<()>);

impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) async fn redis_fixture() -> Result<(Process, redis::Client, u16)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let executable = std::env::var("ACCOUNT_TEST_REDIS_SERVER")
        .context("ACCOUNT_TEST_REDIS_SERVER must name the task-owned Redis binary")?;
    let mut process = Process(
        Command::new(executable)
            .args([
                "--bind",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--save",
                "",
                "--appendonly",
                "no",
                "--daemonize",
                "no",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let client = redis::Client::open(format!("redis://127.0.0.1:{port}/"))?;
    timeout(Duration::from_secs(10), async {
        loop {
            if process.0.try_wait()?.is_some() {
                return Err(anyhow!("task-owned Redis exited before readiness"));
            }
            if let Ok(mut connection) = client.get_multiplexed_async_connection().await {
                let info: String = redis::cmd("INFO")
                    .arg("server")
                    .query_async(&mut connection)
                    .await?;
                ensure!(
                    info.lines()
                        .any(|line| line.trim() == format!("process_id:{}", process.0.id())),
                    "Redis listener is not the task-owned process"
                );
                let pong: String = redis::cmd("PING").query_async(&mut connection).await?;
                ensure!(pong == "PONG", "Redis did not respond");
                return Ok::<_, anyhow::Error>(());
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await??;
    Ok((process, client, port))
}

fn admin_options() -> Result<PgConnectOptions> {
    let raw = std::env::var("ACCOUNT_TEST_DATABASE_URL")
        .context("ACCOUNT_TEST_DATABASE_URL must identify an isolated PostgreSQL server")?;
    let url = url::Url::parse(&raw).map_err(|_| anyhow!("invalid test PostgreSQL URL"))?;
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && url.username() == "ubuntu"
            && url.password().is_none()
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some_and(|port| port != 5432)
            && url.path() == "/postgres"
            && url.query().is_none()
            && url.fragment().is_none(),
        "test PostgreSQL must use literal loopback, a non-default port, and /postgres"
    );
    let password_file = std::env::var("ACCOUNT_TEST_DATABASE_PASSWORD_FILE")?;
    let password =
        std::fs::read_to_string(password_file).context("cannot read test password file")?;
    Ok(PgConnectOptions::from_str(&raw)
        .map_err(|_| anyhow!("invalid test PostgreSQL options"))?
        .password(password.trim_end()))
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

fn test_state(db: PgPool, redis: redis::Client, phc: String, trusted: bool, auth: bool) -> State {
    State {
        db,
        redis,
        media: Endpoint::from_static("http://127.0.0.1:50051").connect_lazy(),
        music_dir: "/music".into(),
        acquired_dir: None,
        browser_origins: Arc::new(vec![ORIGIN.into()]),
        password_slots: Arc::new(Semaphore::new(4)),
        login_slots: Arc::new(Semaphore::new(32)),
        stream_slots: Arc::new(Semaphore::new(1)),
        artwork_slots: Arc::new(Semaphore::new(1)),
        dummy_hash: Arc::new(phc),
        browser_audio: false,
        browser_queue: false,
        browser_auth: auth,
        browser_auth_policy: browser_auth::BrowserAuthPolicy {
            secure_cookie: true,
            trust_forwarded_for: trusted,
        },
        public_library: false,
        trust_proxy: trusted,
        programs: Default::default(),
        stem: None,
        links: Default::default(),
    }
}

async fn server(state: State) -> Result<(Server, u16)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let app = crate::router(state);
    let task = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    Ok((Server(task), port))
}

async fn event(subscriber: &mut redis::aio::PubSub) -> Result<Value> {
    let message = timeout(Duration::from_secs(4), subscriber.on_message().next())
        .await?
        .context("missing admin notification")?;
    let payload: String = message.get_payload()?;
    Ok(serde_json::from_str(&payload)?)
}

async fn wait_for_user_lock(pool: &PgPool, pattern: &str) -> Result<()> {
    timeout(Duration::from_secs(4), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE $1)",
            )
            .bind(pattern)
            .fetch_one(pool)
            .await?;
            if waiting {
                return Ok::<_, anyhow::Error>(());
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await?
}

#[test]
fn strict_fields_and_page_boundaries() -> Result<()> {
    for query in [
        "limit=0",
        "limit=101",
        "limit=1&limit=2",
        "status=pending&status=active",
        "status=unknown",
        "cursor=1",
        "offset=0",
    ] {
        ensure!(page(Some(query)).is_none(), "accepted {query}");
    }
    let parsed = page(Some(&format!("status=pending&limit=100&cursor={ADMIN}")))
        .context("valid page rejected")?;
    ensure!(
        parsed.limit == 100
            && parsed.cursor == Some(uuid(ADMIN))
            && parsed.status.as_deref() == Some("pending")
    );
    ensure!(serde_json::from_str::<AccessInput>(r#"{"email":"a","email":"b"}"#).is_err());
    ensure!(serde_json::from_str::<AccessInput>(r#"{"note":null}"#).is_err());
    ensure!(serde_json::from_str::<DecisionInput>(r#"{"approve":true,"extra":1}"#).is_err());
    ensure!(serde_json::from_str::<StatusInput>(r#"{"status":"pending"}"#).is_err());
    ensure!(serde_json::from_str::<RoleInput>(r#"{"role":"root"}"#).is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "requires isolated loopback PostgreSQL and a task-owned Redis binary"]
async fn browser_accounts_real_router_contract() -> Result<()> {
    let options = admin_options()?;
    let control = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let database = format!("mint_account_test_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!(
        "CREATE DATABASE \"{database}\" TEMPLATE template0"
    ))
    .execute(&control)
    .await?;
    let result = async {
        let pool = PgPoolOptions::new()
            .max_connections(16)
            .connect_with(options.clone().database(&database))
            .await?;
        migrate(&pool).await?;
        exercise(&pool).await?;
        pool.close().await;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    sqlx::query(&format!("DROP DATABASE \"{database}\" WITH (FORCE)"))
        .execute(&control)
        .await?;
    control.close().await;
    result
}

async fn exercise(pool: &PgPool) -> Result<()> {
    let salt = SaltString::encode_b64(b"account-test-salt").map_err(|_| anyhow!("fixture salt"))?;
    let phc = Argon2::default()
        .hash_password(PASSWORD.as_bytes(), &salt)
        .map_err(|_| anyhow!("fixture hash"))?
        .to_string();
    for (id, email, role) in [
        (ADMIN, "admin@example.com", "admin"),
        (ADMIN2, "admin2@example.com", "admin"),
        (MEMBER, "member@example.com", "user"),
    ] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Fixture',$3,'active',$4::role)")
            .bind(uuid(id)).bind(email).bind(&phc).bind(role).execute(pool).await?;
    }
    for (token, user) in [
        (ADMIN_COOKIE, ADMIN),
        (ADMIN2_COOKIE, ADMIN2),
        (MEMBER_COOKIE, MEMBER),
    ] {
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,ip,user_agent) VALUES($1,$2,clock_timestamp()+interval '1 hour','private-ip','private-agent')")
            .bind(hash(token)).bind(uuid(user)).execute(pool).await?;
    }
    let (mut redis_process, redis, redis_port) = redis_fixture().await?;
    let mut subscriber = redis.get_async_pubsub().await?;
    subscriber.subscribe("mint:admin").await?;
    let state = test_state(pool.clone(), redis.clone(), phc.clone(), true, true);
    let (_server, port) = server(state.clone()).await?;
    let admin = headers("192.0.2.1", Some(ADMIN_COOKIE));
    let user = headers("192.0.2.2", Some(MEMBER_COOKIE));
    let registration = "/api/browser-auth/request-access";
    let accounts = "/api/admin/accounts";

    // Both request and management routes are independent of the legacy auth flag.
    let (_unflagged_server, unflagged_port) = server(test_state(
        pool.clone(),
        redis.clone(),
        phc.clone(),
        true,
        false,
    ))
    .await?;
    let unflagged = request(unflagged_port, "GET", accounts, &admin, "").await?;
    expect(&unflagged, 200)?;
    let origin_missing = request(
        unflagged_port,
        "POST",
        registration,
        "Content-Type: application/json\r\n",
        &access("missing@example.com"),
    )
    .await?;
    expect(&origin_missing, 403)?;

    for bad_headers in [
        "Content-Type: application/json\r\n",
        "Origin: https://evil.example\r\nContent-Type: application/json\r\n",
        "Origin: https://allowed.example\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n",
        "Origin: https://allowed.example\r\nSec-Fetch-Site: cross-site\r\nContent-Type: application/json\r\n",
    ] {
        expect(&request(port, "POST", registration, bad_headers, &access("bad-origin@example.com")).await?, 403)?;
    }
    expect(
        &request(
            port,
            "POST",
            registration,
            "Origin: https://allowed.example\r\nContent-Type: text/plain\r\n",
            &access("plain@example.com"),
        )
        .await?,
        415,
    )?;
    expect(
        &request(
            port,
            "POST",
            registration,
            &headers("192.0.2.3", None),
            &" ".repeat(REGISTRATION_BODY_LIMIT + 1),
        )
        .await?,
        413,
    )?;
    let malformed = request(
        port,
        "POST",
        registration,
        &headers("192.0.2.3", None),
        r#"{"email":"one","email":"two"}"#,
    )
    .await?;
    expect(&malformed, 400)?;
    let invalid = request(port, "POST", registration, &headers("192.0.2.3", None),
        r#"{"name":" ","email":"invalid","password":"short","confirm":"wrong","note":"","website":"bot"}"#).await?;
    expect(&invalid, 400)?;
    for field in ["name", "email", "password", "confirm", "website"] {
        ensure!(
            invalid.body["fieldErrors"][field].is_string(),
            "missing validation for {field}"
        );
    }
    ensure!(
        !invalid.body.to_string().contains("short") && !invalid.body.to_string().contains("wrong"),
        "password echoed"
    );

    let first = request(
        port,
        "POST",
        registration,
        &headers("192.0.2.10", None),
        &access("Alice@example.com"),
    )
    .await?;
    expect(&first, 200)?;
    ensure!(first.body == json!({"ok":true}));
    ensure!(
        event(&mut subscriber).await?
            == json!({"type":"access-request","data":{"pending":1,"requested":true}})
    );
    let alice: (Uuid, String, String, Option<String>, String) = sqlx::query_as(
        "SELECT id,name,email,request_note,password_hash FROM users WHERE lower(email)='alice@example.com'",
    ).fetch_one(pool).await?;
    ensure!(
        alice.1 == "Alice Example"
            && alice.2 == "Alice@example.com"
            && alice.3.as_deref() == Some("Hello admin")
    );
    ensure!(alice.4.starts_with("$argon2id$") && !alice.4.contains(PASSWORD));
    let parsed = PasswordHash::new(&alice.4).map_err(|_| anyhow!("invalid stored PHC"))?;
    ensure!(
        Argon2::default()
            .verify_password(PASSWORD.as_bytes(), &parsed)
            .is_ok(),
        "stored password incompatible with browser login"
    );
    let duplicate = request(
        port,
        "POST",
        registration,
        &headers("192.0.2.11", None),
        &access("ALICE@EXAMPLE.COM"),
    )
    .await?;
    expect(&duplicate, 200)?;
    ensure!(
        duplicate.body == first.body,
        "duplicate response enumerates account"
    );
    ensure!(event(&mut subscriber).await? == json!({"type":"access-request","data":{"pending":1}}));
    let unchanged: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1")
        .bind(alice.0)
        .fetch_one(pool)
        .await?;
    ensure!(unchanged == alice.4, "duplicate overwrote password");
    let active_duplicate = request(
        port,
        "POST",
        registration,
        &headers("192.0.2.12", None),
        &access("MEMBER@EXAMPLE.COM"),
    )
    .await?;
    expect(&active_duplicate, 200)?;
    ensure!(active_duplicate.body == first.body);
    let _ = event(&mut subscriber).await?;

    let left = tokio::spawn(async move {
        request(
            port,
            "POST",
            registration,
            &headers("192.0.2.20", None),
            &access("race@example.com"),
        )
        .await
    });
    let right = tokio::spawn(async move {
        request(
            port,
            "POST",
            registration,
            &headers("192.0.2.21", None),
            &access("RACE@example.com"),
        )
        .await
    });
    let (left, right) = (left.await??, right.await??);
    expect(&left, 200)?;
    expect(&right, 200)?;
    ensure!(left.body == right.body && left.body == first.body);
    ensure!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM users WHERE lower(email)='race@example.com'"
        )
        .fetch_one(pool)
        .await?
            == 1
    );
    let _ = event(&mut subscriber).await?;
    let _ = event(&mut subscriber).await?;

    exercise_management(pool, port, &admin, &user, alice.0, &mut subscriber).await?;
    exercise_passwords(pool, port, &admin).await?;
    exercise_invites(pool, port, &admin, &user, &mut subscriber).await?;
    exercise_deletion(pool, port, &admin).await?;
    exercise_rate_limits(pool, state.clone(), port, &redis, &mut subscriber).await?;
    exercise_failures(pool, port, redis_port, state, &admin, &mut subscriber).await?;

    redis_process.0.kill()?;
    redis_process.0.wait()?;
    let before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM users WHERE lower(email)='redis-down@example.com'",
    )
    .fetch_one(pool)
    .await?;
    let unavailable = request(
        port,
        "POST",
        registration,
        &headers("192.0.2.250", None),
        &access("redis-down@example.com"),
    )
    .await?;
    expect(&unavailable, 503)?;
    ensure!(unavailable.body == json!({"error": REQUEST_UNAVAILABLE}));
    let after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM users WHERE lower(email)='redis-down@example.com'",
    )
    .fetch_one(pool)
    .await?;
    ensure!(
        before == after && after == 0,
        "Redis outage admitted an unthrottled request"
    );
    pool.close().await;
    let db_unavailable = request(port, "GET", accounts, &admin, "").await?;
    expect(&db_unavailable, 503)?;
    ensure!(db_unavailable.body == json!({"error":ADMIN_UNAVAILABLE}));
    Ok(())
}

async fn exercise_passwords(pool: &PgPool, port: u16, admin: &str) -> Result<()> {
    const ID: &str = "00000000-0000-4000-8000-0000000000a1";
    const EMAIL: &str = "passwords@example.com";
    const NEXT: &str = "a brand new password";
    let phc: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1")
        .bind(uuid(ADMIN))
        .fetch_one(pool)
        .await?;
    sqlx::query(
        "INSERT INTO users(id,email,name,password_hash,status) VALUES($1,$2,'Fixture',$3,'active')",
    )
    .bind(uuid(ID))
    .bind(EMAIL)
    .bind(&phc)
    .execute(pool)
    .await?;
    for token in ["password-here", "password-phone"] {
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,clock_timestamp()+interval '1 hour')")
            .bind(hash(token)).bind(uuid(ID)).execute(pool).await?;
    }
    let sessions = || async {
        Ok::<Vec<String>, anyhow::Error>(
            sqlx::query_scalar("SELECT id FROM sessions WHERE user_id=$1")
                .bind(uuid(ID))
                .fetch_all(pool)
                .await?,
        )
    };
    let login = |password: String| async move {
        request(
            port,
            "POST",
            "/api/browser-auth/login",
            &headers("192.0.2.140", None),
            &json!({"email":EMAIL,"password":password}).to_string(),
        )
        .await
    };
    let others = "/api/browser-auth/sign-out-others";
    let phone = headers("192.0.2.141", Some("password-phone"));
    let member_before: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id<>$1")
        .bind(uuid(ID))
        .fetch_one(pool)
        .await?;
    expect(
        &request(port, "POST", others, &headers("192.0.2.141", None), "{}").await?,
        401,
    )?;
    expect(&request(port, "POST", others, &phone, "{}").await?, 200)?;
    ensure!(
        sessions().await? == [hash("password-phone")],
        "only the calling session should stay signed in"
    );
    let member_after: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id<>$1")
        .bind(uuid(ID))
        .fetch_one(pool)
        .await?;
    ensure!(
        member_before == member_after,
        "another member was signed out"
    );
    sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,clock_timestamp()+interval '1 hour')")
        .bind(hash("password-here")).bind(uuid(ID)).execute(pool).await?;

    let path = "/api/browser-auth/password";
    let body = |current: &str, next: &str, confirm: &str| {
        json!({"current":current,"password":next,"confirm":confirm}).to_string()
    };
    let here = headers("192.0.2.141", Some("password-here"));
    let good = body(PASSWORD, NEXT, NEXT);

    expect(
        &request(port, "POST", path, &headers("192.0.2.141", None), &good).await?,
        401,
    )?;
    expect(
        &request(
            port,
            "POST",
            path,
            "Origin: https://evil.example\r\nContent-Type: application/json\r\nCookie: mint_session=password-here\r\n",
            &good,
        )
        .await?,
        403,
    )?;
    for (input, field) in [
        (body(PASSWORD, "short", "short"), "password"),
        (body(PASSWORD, NEXT, "something else"), "confirm"),
        (body("not the password", NEXT, NEXT), "current"),
    ] {
        let refused = request(port, "POST", path, &here, &input).await?;
        expect(&refused, 400)?;
        ensure!(
            refused.body["fieldErrors"][field].is_string(),
            "missing {field} error"
        );
    }
    ensure!(
        sessions().await?.len() == 2,
        "refused change ended a session"
    );

    expect(&request(port, "POST", path, &here, &good).await?, 200)?;
    ensure!(
        sessions().await? == [hash("password-here")],
        "only this session should survive a password change"
    );
    expect(&login(PASSWORD.into()).await?, 401)?;
    expect(&login(NEXT.into()).await?, 200)?;

    // The app's bearer session may change its own password but never reach admin routes.
    let app = "Content-Type: application/json\r\nAuthorization: Bearer ma_password-here\r\n";
    expect(
        &request(port, "POST", path, app, &body(NEXT, PASSWORD, PASSWORD)).await?,
        200,
    )?;

    let reset = |id: &str| format!("/api/admin/accounts/{id}/reset-password");
    let admin_app =
        format!("Content-Type: application/json\r\nAuthorization: Bearer ma_{ADMIN_COOKIE}\r\n");
    for (caller, target, status) in [
        (headers("192.0.2.141", None).as_str(), ID, 401),
        (here.as_str(), MEMBER, 403),
        (admin_app.as_str(), ID, 403),
        (admin, ADMIN, 400),
        (admin, "00000000-0000-4000-8000-000000000099", 404),
        (admin, "not-a-uuid", 400),
    ] {
        expect(
            &request(port, "POST", &reset(target), caller, "{}").await?,
            status,
        )?;
    }
    for status in ["pending", "disabled", "denied"] {
        sqlx::query("UPDATE users SET status=$2::user_status WHERE id=$1")
            .bind(uuid(ID))
            .bind(status)
            .execute(pool)
            .await?;
        expect(&request(port, "POST", &reset(ID), admin, "{}").await?, 409)?;
    }
    sqlx::query("UPDATE users SET status='active' WHERE id=$1")
        .bind(uuid(ID))
        .execute(pool)
        .await?;
    ensure!(
        sessions().await? == [hash("password-here")],
        "refused reset ended a session"
    );
    // A member locked out by wrong guesses can sign in as soon as they are reset.
    for _ in 0..8 {
        login("not the password".into()).await?;
    }
    expect(&login(PASSWORD.into()).await?, 429)?;
    let done = request(port, "POST", &reset(ID), admin, "{}").await?;
    expect(&done, 200)?;
    let temporary = done.body["password"]
        .as_str()
        .context("no temporary password")?
        .to_owned();
    ensure!(temporary.len() == 16);
    ensure!(
        sessions().await?.is_empty(),
        "reset left a session signed in"
    );
    expect(&login(PASSWORD.into()).await?, 401)?;
    expect(&login(temporary).await?, 200)?;

    // Guessing the current password from an open session is limited.
    let cookie = "password-guesser";
    sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,clock_timestamp()+interval '1 hour')")
        .bind(hash(cookie)).bind(uuid(ID)).execute(pool).await?;
    for attempt in 1..=9 {
        let guess = request(
            port,
            "POST",
            path,
            &headers("192.0.2.142", Some(cookie)),
            &body("wrong password", NEXT, NEXT),
        )
        .await?;
        expect(&guess, if attempt == 9 { 429 } else { 400 })?;
    }
    sqlx::query("DELETE FROM users WHERE id=$1")
        .bind(uuid(ID))
        .execute(pool)
        .await?;
    Ok(())
}

async fn exercise_invites(
    pool: &PgPool,
    port: u16,
    admin: &str,
    user: &str,
    subscriber: &mut redis::aio::PubSub,
) -> Result<()> {
    let path = "/api/admin/invites";
    let cancel = "/api/admin/invites/cancel";
    for route in [path, cancel] {
        expect(&request(port, "POST", route, user, "{}").await?, 403)?;
        let guest = headers("192.0.2.60", None);
        expect(&request(port, "POST", route, &guest, "{}").await?, 401)?;
    }
    let invite = || async {
        let made = request(port, "POST", path, admin, "{}").await?;
        expect(&made, 200)?;
        Ok::<_, anyhow::Error>(
            made.body["invite"]
                .as_str()
                .context("no invite")?
                .to_owned(),
        )
    };
    // One address may only ask five times an hour, so every attempt here comes from a new one.
    let mut ip = 60;
    let mut join = |email: &str, invite: &str| {
        ip += 1;
        let mut body: Value = serde_json::from_str(&access(email)).expect("fixture");
        body["invite"] = json!(invite);
        let headers = headers(&format!("192.0.2.{ip}"), None);
        async move {
            let register = "/api/browser-auth/request-access";
            request(port, "POST", register, &headers, &body.to_string()).await
        }
    };
    let status = |email: &'static str| {
        sqlx::query_scalar::<_, String>(
            "SELECT status::text||' '||role::text FROM users WHERE lower(email)=$1",
        )
        .bind(email)
        .fetch_optional(pool)
    };

    let first = invite().await?;
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM invites WHERE token_hash=$1")
            .bind(&first)
            .fetch_one(pool)
            .await?
            == 0,
        "invite stored readable"
    );
    // An account that already exists is never touched, and the invite is still good afterwards.
    expect(&join("MEMBER@example.com", &first).await?, 409)?;
    let (left, right) = tokio::join!(
        join("guest-a@example.com", &first),
        join("guest-b@example.com", &first)
    );
    let mut codes = [left?.status, right?.status];
    codes.sort();
    ensure!(codes == [200, 410], "one invite let in {codes:?}");
    let _ = event(subscriber).await?;
    let joined = [
        status("guest-a@example.com").await?,
        status("guest-b@example.com").await?,
    ];
    ensure!(joined.iter().flatten().collect::<Vec<_>>() == ["active user"]);
    expect(&join("guest-c@example.com", "made-up").await?, 410)?;

    // Someone already waiting can use an invite, and signs in with the password they just chose.
    sqlx::query(
        "INSERT INTO users(email,name,password_hash) VALUES('waiting@example.com','W','x')",
    )
    .execute(pool)
    .await?;
    expect(&join("waiting@example.com", &invite().await?).await?, 200)?;
    let _ = event(subscriber).await?;
    // So can someone who was turned down, but never as more than a member.
    sqlx::query("UPDATE users SET status='denied',role='admin' WHERE email='waiting@example.com'")
        .execute(pool)
        .await?;
    expect(&join("waiting@example.com", &invite().await?).await?, 200)?;
    let _ = event(subscriber).await?;
    ensure!(status("waiting@example.com").await?.as_deref() == Some("active user"));
    let login = json!({"email":"waiting@example.com","password":PASSWORD}).to_string();
    let signed_in = request(
        port,
        "POST",
        "/api/browser-auth/login",
        &headers("192.0.2.59", None),
        &login,
    )
    .await?;
    expect(&signed_in, 200)?;

    // Cancelled, expired, and from someone who is no longer an admin.
    let cancelled = invite().await?;
    expect(&request(port, "POST", cancel, admin, "{}").await?, 200)?;
    expect(&join("late@example.com", &cancelled).await?, 410)?;
    let expired = invite().await?;
    sqlx::query("UPDATE invites SET expires_at=clock_timestamp()")
        .execute(pool)
        .await?;
    expect(&join("late@example.com", &expired).await?, 410)?;
    let orphaned = invite().await?;
    sqlx::query("UPDATE invites SET created_by=$1")
        .bind(uuid(MEMBER))
        .execute(pool)
        .await?;
    expect(&join("late@example.com", &orphaned).await?, 410)?;
    ensure!(status("late@example.com").await?.is_none());
    sqlx::query("DELETE FROM users WHERE email LIKE 'guest-%' OR email='waiting@example.com'")
        .execute(pool)
        .await?;
    Ok(())
}

async fn exercise_deletion(pool: &PgPool, port: u16, admin: &str) -> Result<()> {
    const LEAVER: &str = "00000000-0000-4000-8000-0000000000d1";
    const FRIEND: &str = "00000000-0000-4000-8000-0000000000d2";
    const LISTENER: &str = "00000000-0000-4000-8000-0000000000d3";
    let phc: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1")
        .bind(uuid(ADMIN))
        .fetch_one(pool)
        .await?;
    let fill = || async {
        for (id, email) in [(LEAVER, "leaver"), (FRIEND, "friend"), (LISTENER, "listener")] {
            sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,$2||'@example.com','Fixture',$3,'active')")
                .bind(uuid(id)).bind(email).bind(&phc).execute(pool).await?;
        }
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,clock_timestamp()+interval '1 hour')")
            .bind(hash("leaver")).bind(uuid(LEAVER)).execute(pool).await?;
        // The same letters name everything: s(hared), p(rivate), i(nvited), u(pload), a(cquired).
        sqlx::raw_sql(&format!(
            "INSERT INTO tracks(id,title,artist,source,stage,file_path) VALUES
               ('00000000-0000-4000-8000-00000000aa01','=u','x','upload','ready','/acquired/u.mp3'),
               ('00000000-0000-4000-8000-00000000aa02','a','x',NULL,'ready','/acquired/a.mp3');
             INSERT INTO user_tracks(user_id,track_id,origin) VALUES
               ('{LEAVER}','00000000-0000-4000-8000-00000000aa01','upload'),
               ('{LEAVER}','00000000-0000-4000-8000-00000000aa02','request'),
               ('{FRIEND}','00000000-0000-4000-8000-00000000aa02','request');
             INSERT INTO acquisition_jobs(track_id,requested_by,state) VALUES('00000000-0000-4000-8000-00000000aa02','{LEAVER}','complete');
             INSERT INTO music_likes(user_id,track_id) VALUES('{LEAVER}','00000000-0000-4000-8000-00000000aa02');
             INSERT INTO music_collections(id,owner_id,title) VALUES
               ('00000000-0000-4000-8000-00000000cc01','{LEAVER}','s'),
               ('00000000-0000-4000-8000-00000000cc02','{LEAVER}','p'),
               ('00000000-0000-4000-8000-00000000cc03','{LEAVER}','i');
             INSERT INTO music_members(collection_id,user_id,accepted,can_edit) VALUES
               ('00000000-0000-4000-8000-00000000cc01','{LISTENER}',true,false),
               ('00000000-0000-4000-8000-00000000cc01','{FRIEND}',true,true),
               ('00000000-0000-4000-8000-00000000cc03','{FRIEND}',false,true);
             INSERT INTO music_collections(owner_id,title,rules) VALUES('{FRIEND}','z','{{\"order\":\"artist\",\"limit\":5,\"title\":\"a\"}}');
             INSERT INTO music_entries(collection_id,track_id,position) VALUES
               ('00000000-0000-4000-8000-00000000cc01','00000000-0000-4000-8000-00000000aa02',0),
               ('00000000-0000-4000-8000-00000000cc01','00000000-0000-4000-8000-00000000aa01',1);
             INSERT INTO music_history(user_id,track_id,listened_ms,created_at) VALUES('{LEAVER}','00000000-0000-4000-8000-00000000aa02',9,'2026-01-02T03:04:05Z');
             UPDATE tracks SET album='The \"best\", so far',duration_sec=60 WHERE id::text LIKE '%aa02';
             INSERT INTO blends(id,creator_id,name,code,status,refreshed_at) VALUES('00000000-0000-4000-8000-00000000bb01','{LEAVER}','b','deletion','active',now());
             INSERT INTO blend_members(blend_id,user_id) SELECT '00000000-0000-4000-8000-00000000bb01',unnest(ARRAY['{LEAVER}','{FRIEND}','{LISTENER}']::uuid[]);
             INSERT INTO jams(id,host_id,name,code,expires_at) VALUES('00000000-0000-4000-8000-00000000dd01','{LEAVER}','j','deletion',now()+interval '1 hour');
             INSERT INTO jam_members(jam_id,user_id,role) VALUES
               ('00000000-0000-4000-8000-00000000dd01','{LEAVER}','host'),('00000000-0000-4000-8000-00000000dd01','{FRIEND}','guest');
             INSERT INTO jam_queue(jam_id,track_id,added_by,position) VALUES
               ('00000000-0000-4000-8000-00000000dd01','00000000-0000-4000-8000-00000000aa02','{LEAVER}',0);"
        ))
        .execute(pool)
        .await?;
        Ok::<_, anyhow::Error>(())
    };
    let check = || async {
        ensure!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM users WHERE id=$1")
                .bind(uuid(LEAVER)).fetch_one(pool).await? == 0
        );
        let lists: Vec<(String, Uuid, i64)> = sqlx::query_as(
            "SELECT title,owner_id,(SELECT count(*) FROM music_members m WHERE m.collection_id=c.id) FROM music_collections c WHERE id::text LIKE '%cc0_'",
        )
        .fetch_all(pool)
        .await?;
        ensure!(lists == [("s".into(), uuid(FRIEND), 1)], "playlists left: {lists:?}");
        let left: (Vec<String>, Uuid, Uuid, bool, Uuid, Uuid) = sqlx::query_as(
            "SELECT (SELECT array_agg(title) FROM tracks WHERE id::text LIKE '%aa0_'),
               (SELECT requested_by FROM acquisition_jobs WHERE track_id::text LIKE '%aa02'),
               (SELECT creator_id FROM blends WHERE code='deletion'),
               (SELECT refreshed_at IS NULL FROM blends WHERE code='deletion'),
               (SELECT host_id FROM jams WHERE code='deletion' AND ended_at IS NULL),
               (SELECT q.added_by FROM jam_queue q JOIN jams j ON j.id=q.jam_id WHERE j.code='deletion')",
        )
        .fetch_one(pool)
        .await?;
        let friend = uuid(FRIEND);
        ensure!(left == (vec!["a".into()], friend, friend, true, friend, friend), "left: {left:?}");
        sqlx::raw_sql(&format!(
            "DELETE FROM users WHERE id IN ('{FRIEND}','{LISTENER}'); DELETE FROM tracks WHERE id::text LIKE '%aa02'"
        ))
        .execute(pool)
        .await?;
        Ok(())
    };

    let own = "/api/browser-auth/delete-account";
    let leaver = headers("192.0.2.150", Some("leaver"));
    let body = json!({"current":PASSWORD}).to_string();
    fill().await?;
    // What they can take along: their own upload too, but a friend can't.
    const HEAD: &str = "\u{feff}Playlist Name,Track Name,Artist Name(s),Album Name,Track Duration (ms),Played At\r\n";
    const SONG: &str = r#"a,x,"The ""best"", so far",60000,"#;
    let taken = music_export::build(pool, uuid(LEAVER)).await?;
    ensure!(
        taken == format!("{HEAD}Liked Songs,{SONG}\r\ns,{SONG}\r\ns,'=u,x,,,\r\nListening history,{SONG}2026-01-02T03:04:05Z\r\n"),
        "{taken}"
    );
    let taken = music_export::build(pool, uuid(FRIEND)).await?;
    ensure!(taken == format!("{HEAD}s,{SONG}\r\nz,{SONG}\r\n"), "{taken}");
    expect(&request(port, "POST", own, &headers("192.0.2.150", None), &body).await?, 401)?;
    let wrong = request(port, "POST", own, &leaver, r#"{"current":"not my password"}"#).await?;
    expect(&wrong, 400)?;
    ensure!(wrong.body["fieldErrors"]["current"].is_string());
    expect(&request(port, "POST", own, &leaver, &body).await?, 200)?;
    check().await?;
    expect(&request(port, "POST", own, &leaver, &body).await?, 401)?;

    // An admin can only delete someone who already can't sign in, and never themselves.
    fill().await?;
    let delete = |id: &str| format!("/api/admin/accounts/{id}/delete");
    expect(&request(port, "POST", &delete(FRIEND), &leaver, "{}").await?, 403)?;
    expect(&request(port, "POST", &delete(LEAVER), admin, "{}").await?, 409)?;
    expect(&request(port, "POST", &delete(ADMIN), admin, "{}").await?, 400)?;
    sqlx::query("UPDATE users SET status='disabled' WHERE id=$1").bind(uuid(LEAVER)).execute(pool).await?;
    expect(&request(port, "POST", &delete(LEAVER), admin, "{}").await?, 200)?;
    check().await?;
    expect(&request(port, "POST", &delete(LEAVER), admin, "{}").await?, 404)?;

    // The last admin has to stay.
    let others: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE users SET role='user' WHERE role='admin' AND id<>$1 RETURNING id",
    )
    .bind(uuid(ADMIN))
    .fetch_all(pool)
    .await?;
    expect(&request(port, "POST", own, admin, &body).await?, 409)?;
    sqlx::query("UPDATE users SET role='admin' WHERE id=ANY($1)").bind(others).execute(pool).await?;
    Ok(())
}

async fn exercise_management(
    pool: &PgPool,
    port: u16,
    admin: &str,
    user: &str,
    alice: Uuid,
    subscriber: &mut redis::aio::PubSub,
) -> Result<()> {
    let accounts = "/api/admin/accounts";
    let decide = format!("{accounts}/{alice}/decision");
    let status = format!("{accounts}/{alice}/status");
    let member_role = format!("{accounts}/{MEMBER}/role");
    expect(&request(port, "GET", accounts, "", "").await?, 401)?;
    expect(&request(port, "GET", accounts, user, "").await?, 403)?;
    expect(
        &request(port, "POST", &decide, user, r#"{"approve":true}"#).await?,
        403,
    )?;
    let clean = format!("{accounts}/{MEMBER}/clean");
    expect(&request(port, "POST", &clean, user, r#"{"only":false}"#).await?, 403)?;
    for only in [true, false] {
        expect(&request(port, "POST", &clean, admin, &format!(r#"{{"only":{only}}}"#)).await?, 200)?;
        let listed = request(port, "GET", accounts, admin, "").await?;
        let member = listed.body["users"].as_array().and_then(|users| users.iter().find(|user| user["id"] == MEMBER));
        ensure!(member.is_some_and(|member| member["cleanOnly"] == only), "{:?}", listed.body);
    }
    expect(
        &request(
            port,
            "POST",
            &decide,
            "Content-Type: application/json\r\n",
            r#"{"approve":true}"#,
        )
        .await?,
        403,
    )?;
    expect(
        &request(
            port,
            "POST",
            &decide,
            &format!("{admin}Sec-Fetch-Site: cross-site\r\n"),
            r#"{"approve":true}"#,
        )
        .await?,
        403,
    )?;
    expect(
        &request(
            port,
            "GET",
            accounts,
            &format!("{admin}Authorization: Bearer token\r\n"),
            "",
        )
        .await?,
        400,
    )?;
    expect(
        &request(
            port,
            "GET",
            accounts,
            &format!("{admin}Cookie: mint_session=other\r\n"),
            "",
        )
        .await?,
        400,
    )?;
    expect(
        &request(
            port,
            "GET",
            accounts,
            &format!("Cookie: mint_session={ADMIN_COOKIE}\r\nOrigin: https://evil.example\r\n"),
            "",
        )
        .await?,
        403,
    )?;
    expect(
        &request(
            port,
            "GET",
            accounts,
            &format!("Cookie: mint_session={ADMIN_COOKIE}\r\n"),
            "",
        )
        .await?,
        200,
    )?;

    for query in [
        "limit=0",
        "limit=101",
        "limit=2&limit=1",
        "status=pending&status=active",
        "cursor=bad",
        "offset=1",
    ] {
        expect(
            &request(port, "GET", &format!("{accounts}?{query}"), admin, "").await?,
            400,
        )?;
    }
    let page_one = request(port, "GET", &format!("{accounts}?limit=2"), admin, "").await?;
    expect(&page_one, 200)?;
    ensure!(page_one.body["users"]
        .as_array()
        .is_some_and(|users| users.len() == 2));
    let cursor = page_one.body["nextCursor"]
        .as_str()
        .context("missing next page")?;
    let page_two = request(
        port,
        "GET",
        &format!("{accounts}?limit=2&cursor={cursor}"),
        admin,
        "",
    )
    .await?;
    expect(&page_two, 200)?;
    ensure!(page_two.body["users"]
        .as_array()
        .is_some_and(|users| !users.is_empty()));
    let first_ids: Vec<_> = page_one.body["users"]
        .as_array()
        .context("users")?
        .iter()
        .map(|value| value["id"].as_str().unwrap_or_default())
        .collect();
    ensure!(
        page_two.body["users"]
            .as_array()
            .context("users")?
            .iter()
            .all(|value| {
                value["id"]
                    .as_str()
                    .is_some_and(|id| !first_ids.contains(&id))
            }),
        "pagination repeated an account"
    );
    let pending = request(
        port,
        "GET",
        &format!("{accounts}?status=pending&limit=100"),
        admin,
        "",
    )
    .await?;
    expect(&pending, 200)?;
    ensure!(pending.body["pending"] == 2);
    ensure!(pending.body["users"].as_array().is_some_and(
        |users| users.len() == 2 && users.iter().all(|row| row["status"] == "pending")
    ));
    for response in [&page_one, &page_two, &pending] {
        let body = response.body.to_string();
        for secret in [
            "password",
            "password_hash",
            "private-ip",
            "private-agent",
            ADMIN_COOKIE,
            MEMBER_COOKIE,
        ] {
            ensure!(
                !body.contains(secret),
                "admin list leaked private credential or session data"
            );
        }
    }
    let self_status = format!("{accounts}/{ADMIN}/status");
    let self_role = format!("{accounts}/{ADMIN}/role");
    expect(
        &request(
            port,
            "POST",
            &self_status,
            admin,
            r#"{"status":"disabled"}"#,
        )
        .await?,
        400,
    )?;
    expect(
        &request(port, "POST", &self_status, admin, r#"{"status":"active"}"#).await?,
        400,
    )?;
    expect(
        &request(port, "POST", &self_role, admin, r#"{"role":"user"}"#).await?,
        400,
    )?;
    expect(
        &request(port, "POST", &status, admin, r#"{"status":"active"}"#).await?,
        409,
    )?;
    let pending_role = format!("{accounts}/{alice}/role");
    expect(
        &request(port, "POST", &pending_role, admin, r#"{"role":"admin"}"#).await?,
        200,
    )?;
    expect(
        &request(port, "POST", &pending_role, admin, r#"{"role":"user"}"#).await?,
        200,
    )?;
    expect(
        &request(port, "POST", &decide, admin, r#"{"approve":"yes"}"#).await?,
        400,
    )?;
    expect(
        &request(
            port,
            "POST",
            &decide,
            admin,
            r#"{"approve":true,"other":true}"#,
        )
        .await?,
        400,
    )?;
    expect(
        &request(
            port,
            "POST",
            &format!("{accounts}/not-a-uuid/role"),
            admin,
            r#"{"role":"user"}"#,
        )
        .await?,
        400,
    )?;
    expect(
        &request(
            port,
            "POST",
            &format!("{accounts}/00000000-0000-4000-8000-000000000099/role"),
            admin,
            r#"{"role":"user"}"#,
        )
        .await?,
        404,
    )?;

    let login = json!({"email":"ALICE@EXAMPLE.COM","password":PASSWORD}).to_string();
    let login_headers = headers("192.0.2.30", None);
    let pending_login = request(
        port,
        "POST",
        "/api/browser-auth/login",
        &login_headers,
        &login,
    )
    .await?;
    expect(&pending_login, 403)?;
    ensure!(pending_login.body["error"]
        .as_str()
        .is_some_and(|message| message.contains("waiting for approval")));
    let approved = request(port, "POST", &decide, admin, r#"{"approve":true}"#).await?;
    expect(&approved, 200)?;
    ensure!(approved.body == json!({"ok":true}));
    ensure!(event(subscriber).await? == json!({"type":"access-request","data":{"pending":1}}));
    let approval: (String, Option<Uuid>, bool) = sqlx::query_as(
        "SELECT status::text,approved_by,approved_at IS NOT NULL FROM users WHERE id=$1",
    )
    .bind(alice)
    .fetch_one(pool)
    .await?;
    ensure!(approval == ("active".into(), Some(uuid(ADMIN)), true));
    let logged_in = request(
        port,
        "POST",
        "/api/browser-auth/login",
        &login_headers,
        &login,
    )
    .await?;
    expect(&logged_in, 200)?;
    let alice_cookie = response_cookie(&logged_in)?;
    expect(
        &request(
            port,
            "GET",
            "/api/browser-auth/session",
            &format!("Cookie: mint_session={alice_cookie}\r\n"),
            "",
        )
        .await?,
        200,
    )?;

    expect(
        &request(port, "POST", &member_role, admin, r#"{"role":"admin"}"#).await?,
        200,
    )?;
    expect(&request(port, "GET", accounts, user, "").await?, 200)?;
    expect(
        &request(port, "POST", &member_role, admin, r#"{"role":"user"}"#).await?,
        200,
    )?;
    expect(&request(port, "GET", accounts, user, "").await?, 403)?;
    ensure!(
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)")
            .bind(hash(MEMBER_COOKIE))
            .fetch_one(pool)
            .await?,
        "role change unexpectedly revoked member login"
    );

    // Authorization is checked after acquiring the actor and target locks.
    let mut demoting = pool.begin().await?;
    sqlx::query("UPDATE users SET role='user' WHERE id=$1")
        .bind(uuid(ADMIN2))
        .execute(&mut *demoting)
        .await?;
    let second_admin = headers("192.0.2.31", Some(ADMIN2_COOKIE));
    let second_admin_copy = second_admin.clone();
    let member_path = member_role.clone();
    let attempted = tokio::spawn(async move {
        request(
            port,
            "POST",
            &member_path,
            &second_admin_copy,
            r#"{"role":"admin"}"#,
        )
        .await
    });
    wait_for_user_lock(
        pool,
        "%SELECT id,role::text AS role,status::text AS status FROM users%FOR UPDATE%",
    )
    .await?;
    demoting.commit().await?;
    expect(&attempted.await??, 403)?;
    ensure!(
        sqlx::query_scalar::<_, String>("SELECT role::text FROM users WHERE id=$1")
            .bind(uuid(MEMBER))
            .fetch_one(pool)
            .await?
            == "user"
    );
    sqlx::query("UPDATE users SET role='admin' WHERE id=$1")
        .bind(uuid(ADMIN2))
        .execute(pool)
        .await?;

    // A session revoked between discovery and the locked check cannot authorize.
    let mut revoking = pool.begin().await?;
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(hash(ADMIN2_COOKIE))
        .execute(&mut *revoking)
        .await?;
    let member_path = member_role.clone();
    let attempted = tokio::spawn(async move {
        request(
            port,
            "POST",
            &member_path,
            &second_admin,
            r#"{"role":"admin"}"#,
        )
        .await
    });
    wait_for_user_lock(
        pool,
        "%SELECT id FROM sessions WHERE id=$1 AND user_id=$2%FOR SHARE%",
    )
    .await?;
    revoking.commit().await?;
    expect(&attempted.await??, 401)?;
    ensure!(
        sqlx::query_scalar::<_, String>("SELECT role::text FROM users WHERE id=$1")
            .bind(uuid(MEMBER))
            .fetch_one(pool)
            .await?
            == "user"
    );

    sqlx::raw_sql(
        "CREATE FUNCTION account_test_fail_revoke() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN RAISE EXCEPTION 'TEST_INTERNAL_SENTINEL'; END $$; \
         CREATE TRIGGER account_test_fail_revoke BEFORE DELETE ON sessions \
         FOR EACH ROW EXECUTE FUNCTION account_test_fail_revoke();",
    )
    .execute(pool)
    .await?;
    let failed = request(port, "POST", &status, admin, r#"{"status":"disabled"}"#).await?;
    expect(&failed, 503)?;
    ensure!(
        failed.body == json!({"error":ADMIN_UNAVAILABLE})
            && !failed.body.to_string().contains("TEST_INTERNAL_SENTINEL")
    );
    let rollback: (String, i64) = sqlx::query_as(
        "SELECT status::text,(SELECT count(*) FROM sessions WHERE user_id=users.id) FROM users WHERE id=$1",
    ).bind(alice).fetch_one(pool).await?;
    ensure!(
        rollback == ("active".into(), 1),
        "disable and revocation did not roll back together"
    );
    sqlx::raw_sql("DROP TRIGGER account_test_fail_revoke ON sessions; DROP FUNCTION account_test_fail_revoke();").execute(pool).await?;

    // The disabling writer wins the row lock before an in-flight browser login.
    let mut lock = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(alice)
        .execute(&mut *lock)
        .await?;
    let status_path = status.clone();
    let admin_copy = admin.to_owned();
    let disabling = tokio::spawn(async move {
        request(
            port,
            "POST",
            &status_path,
            &admin_copy,
            r#"{"status":"disabled"}"#,
        )
        .await
    });
    wait_for_user_lock(
        pool,
        "%SELECT id,role::text AS role,status::text AS status FROM users%FOR UPDATE%",
    )
    .await?;
    let login_copy = login.clone();
    let logging_in = tokio::spawn(async move {
        request(
            port,
            "POST",
            "/api/browser-auth/login",
            &headers("192.0.2.32", None),
            &login_copy,
        )
        .await
    });
    wait_for_user_lock(
        pool,
        "%SELECT id,name,email,role::text AS role,status::text AS status,%FOR SHARE%",
    )
    .await?;
    lock.commit().await?;
    expect(&disabling.await??, 200)?;
    expect(&logging_in.await??, 403)?;
    ensure!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sessions WHERE user_id=$1")
            .bind(alice)
            .fetch_one(pool)
            .await?
            == 0
    );
    expect(
        &request(
            port,
            "GET",
            "/api/browser-auth/session",
            &format!("Cookie: mint_session={alice_cookie}\r\n"),
            "",
        )
        .await?,
        401,
    )?;
    let disabled_duplicate = request(
        port,
        "POST",
        "/api/browser-auth/request-access",
        &headers("192.0.2.36", None),
        &access("ALICE@EXAMPLE.COM"),
    )
    .await?;
    expect(&disabled_duplicate, 200)?;
    ensure!(disabled_duplicate.body == json!({"ok":true}));
    ensure!(event(subscriber).await? == json!({"type":"access-request","data":{"pending":1}}));
    ensure!(
        sqlx::query_scalar::<_, String>("SELECT status::text FROM users WHERE id=$1")
            .bind(alice)
            .fetch_one(pool)
            .await?
            == "disabled"
    );
    expect(
        &request(port, "POST", &status, admin, r#"{"status":"active"}"#).await?,
        200,
    )?;
    let relogged = request(
        port,
        "POST",
        "/api/browser-auth/login",
        &headers("192.0.2.33", None),
        &login,
    )
    .await?;
    expect(&relogged, 200)?;
    let new_cookie = response_cookie(&relogged)?;
    expect(
        &request(
            port,
            "POST",
            "/api/browser-auth/logout",
            &headers("192.0.2.33", Some(&new_cookie)),
            "{}",
        )
        .await?,
        200,
    )?;
    expect(
        &request(
            port,
            "GET",
            "/api/browser-auth/session",
            &format!("Cookie: mint_session={new_cookie}\r\n"),
            "",
        )
        .await?,
        401,
    )?;

    let race_id: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE lower(email)='race@example.com'")
            .fetch_one(pool)
            .await?;
    let race_decision = format!("{accounts}/{race_id}/decision");
    expect(
        &request(port, "POST", &race_decision, admin, r#"{"approve":false}"#).await?,
        200,
    )?;
    ensure!(event(subscriber).await? == json!({"type":"access-request","data":{"pending":0}}));
    ensure!(
        sqlx::query_scalar::<_, String>("SELECT status::text FROM users WHERE id=$1")
            .bind(race_id)
            .fetch_one(pool)
            .await?
            == "denied"
    );
    let denied_duplicate = request(
        port,
        "POST",
        "/api/browser-auth/request-access",
        &headers("192.0.2.37", None),
        &access("RACE@EXAMPLE.COM"),
    )
    .await?;
    expect(&denied_duplicate, 200)?;
    ensure!(denied_duplicate.body == json!({"ok":true}));
    ensure!(event(subscriber).await? == json!({"type":"access-request","data":{"pending":0}}));
    ensure!(
        sqlx::query_scalar::<_, String>("SELECT status::text FROM users WHERE id=$1")
            .bind(race_id)
            .fetch_one(pool)
            .await?
            == "denied"
    );
    let denied_login = json!({"email":"race@example.com","password":PASSWORD}).to_string();
    expect(
        &request(
            port,
            "POST",
            "/api/browser-auth/login",
            &headers("192.0.2.34", None),
            &denied_login,
        )
        .await?,
        403,
    )?;
    expect(
        &request(port, "POST", &race_decision, admin, r#"{"approve":false}"#).await?,
        409,
    )?;
    ensure!(event(subscriber).await? == json!({"type":"access-request","data":{"pending":0}}));
    expect(
        &request(
            port,
            "POST",
            &format!("{accounts}/{race_id}/status"),
            admin,
            r#"{"status":"active"}"#,
        )
        .await?,
        200,
    )?;
    ensure!(
        sqlx::query_scalar::<_, bool>(
            "SELECT approved_at IS NOT NULL AND approved_by=$2 FROM users WHERE id=$1"
        )
        .bind(race_id)
        .bind(uuid(ADMIN))
        .fetch_one(pool)
        .await?,
        "letting someone in did not record who approved them"
    );
    expect(
        &request(
            port,
            "POST",
            "/api/browser-auth/login",
            &headers("192.0.2.35", None),
            &denied_login,
        )
        .await?,
        200,
    )?;
    Ok(())
}

async fn exercise_rate_limits(
    pool: &PgPool,
    state: State,
    port: u16,
    redis: &redis::Client,
    subscriber: &mut redis::aio::PubSub,
) -> Result<()> {
    let path = "/api/browser-auth/request-access";
    let body = access("member@example.com");
    for _ in 0..5 {
        expect(
            &request(port, "POST", path, &headers("192.0.2.90", None), &body).await?,
            200,
        )?;
        let _ = event(subscriber).await?;
    }
    let limited = request(port, "POST", path, &headers("192.0.2.90", None), &body).await?;
    expect(&limited, 429)?;
    ensure!(limited
        .headers
        .to_ascii_lowercase()
        .contains("retry-after: 3600"));
    ensure!(limited.body["error"] == "Too many requests from your network. Try again in an hour.");
    ensure!(!limited.body.to_string().contains(PASSWORD));
    let mut connection = redis.get_multiplexed_async_connection().await?;
    let ttl: i64 = redis::cmd("TTL")
        .arg("mint:rl:request:ip:192.0.2.90")
        .query_async(&mut connection)
        .await?;
    ensure!(ttl > 0 && ttl <= 3600);

    let mut untrusted = state.clone();
    untrusted.browser_auth_policy.trust_forwarded_for = false;
    untrusted.trust_proxy = false;
    let (_untrusted_server, untrusted_port) = server(untrusted).await?;
    for index in 1..=5 {
        let spoof = headers(&format!("198.51.100.{index}"), None);
        expect(
            &request(untrusted_port, "POST", path, &spoof, &body).await?,
            200,
        )?;
        let _ = event(subscriber).await?;
    }
    let spoof = headers("198.51.100.200", None);
    expect(
        &request(untrusted_port, "POST", path, &spoof, &body).await?,
        429,
    )?;
    let peer_ttl: i64 = redis::cmd("TTL")
        .arg("mint:rl:request:ip:127.0.0.1")
        .query_async(&mut connection)
        .await?;
    ensure!(
        peer_ttl > 0 && peer_ttl <= 3600,
        "untrusted forwarding bypassed IP limiter"
    );
    ensure!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM users WHERE lower(email)='member@example.com'"
        )
        .fetch_one(pool)
        .await?
            == 1
    );

    let mut saturated = state;
    saturated.password_slots = Arc::new(Semaphore::new(0));
    let (_saturated_server, saturated_port) = server(saturated).await?;
    let failed = request(
        saturated_port,
        "POST",
        path,
        &headers("192.0.2.91", None),
        &access("full@example.com"),
    )
    .await?;
    expect(&failed, 503)?;
    ensure!(failed.body == json!({"error":REQUEST_UNAVAILABLE}));
    ensure!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM users WHERE lower(email)='full@example.com'"
        )
        .fetch_one(pool)
        .await?
            == 0
    );
    Ok(())
}

async fn exercise_failures(
    pool: &PgPool,
    port: u16,
    redis_port: u16,
    state: State,
    admin: &str,
    subscriber: &mut redis::aio::PubSub,
) -> Result<()> {
    let path = "/api/browser-auth/request-access";
    sqlx::raw_sql(
        "CREATE FUNCTION account_test_fail_insert() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN RAISE EXCEPTION 'TEST_PRIVATE_DATABASE_ERROR'; END $$; \
         CREATE TRIGGER account_test_fail_insert BEFORE INSERT ON users \
         FOR EACH ROW EXECUTE FUNCTION account_test_fail_insert();",
    )
    .execute(pool)
    .await?;
    let new_failure = request(
        port,
        "POST",
        path,
        &headers("192.0.2.100", None),
        &access("db-failure@example.com"),
    )
    .await?;
    let old_failure = request(
        port,
        "POST",
        path,
        &headers("192.0.2.101", None),
        &access("member@example.com"),
    )
    .await?;
    expect(&new_failure, 503)?;
    expect(&old_failure, 503)?;
    ensure!(
        new_failure.body == old_failure.body
            && new_failure.body == json!({"error":REQUEST_UNAVAILABLE})
    );
    ensure!(!new_failure
        .body
        .to_string()
        .contains("TEST_PRIVATE_DATABASE_ERROR"));
    ensure!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM users WHERE lower(email)='db-failure@example.com'"
        )
        .fetch_one(pool)
        .await?
            == 0
    );
    sqlx::raw_sql(
        "DROP TRIGGER account_test_fail_insert ON users; DROP FUNCTION account_test_fail_insert();",
    )
    .execute(pool)
    .await?;

    let mut random = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| anyhow!("fixture random"))?;
    let password = hex::encode(random);
    let mut connection = state.redis.get_multiplexed_async_connection().await?;
    redis::cmd("ACL")
        .arg("SETUSER")
        .arg("account-test-no-publish")
        .arg("on")
        .arg(format!(">{password}"))
        .arg("~*")
        .arg("&*")
        .arg("+@all")
        .arg("-publish")
        .query_async::<()>(&mut connection)
        .await?;
    let restricted = redis::Client::open(format!(
        "redis://account-test-no-publish:{password}@127.0.0.1:{redis_port}/"
    ))?;
    let mut limited_state = state;
    limited_state.redis = restricted;
    let (_limited_server, limited_port) = server(limited_state).await?;
    let fail = request(
        limited_port,
        "POST",
        path,
        &headers("192.0.2.110", None),
        &access("retry@example.com"),
    )
    .await?;
    expect(&fail, 503)?;
    ensure!(fail.body == json!({"error":REQUEST_UNAVAILABLE}));
    let retry_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM users WHERE lower(email)='retry@example.com' AND status='pending'",
    )
    .fetch_one(pool)
    .await?;
    let retry = request(
        port,
        "POST",
        path,
        &headers("192.0.2.111", None),
        &access("RETRY@EXAMPLE.COM"),
    )
    .await?;
    expect(&retry, 200)?;
    ensure!(retry.body == json!({"ok":true}));
    ensure!(event(subscriber).await? == json!({"type":"access-request","data":{"pending":1}}));
    ensure!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM users WHERE lower(email)='retry@example.com'"
        )
        .fetch_one(pool)
        .await?
            == 1
    );

    let decision = format!("/api/admin/accounts/{retry_id}/decision");
    let failure = request(
        limited_port,
        "POST",
        &decision,
        admin,
        r#"{"approve":true}"#,
    )
    .await?;
    expect(&failure, 503)?;
    ensure!(failure.body == json!({"error":ADMIN_UNAVAILABLE}));
    ensure!(
        sqlx::query_scalar::<_, String>("SELECT status::text FROM users WHERE id=$1")
            .bind(retry_id)
            .fetch_one(pool)
            .await?
            == "active"
    );
    let retry_decision = request(port, "POST", &decision, admin, r#"{"approve":true}"#).await?;
    expect(&retry_decision, 409)?;
    ensure!(event(subscriber).await? == json!({"type":"access-request","data":{"pending":0}}));
    Ok(())
}
