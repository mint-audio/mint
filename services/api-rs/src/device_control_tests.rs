use super::*;
use crate::{browser_auth, router};
use anyhow::{anyhow, ensure, Context, Result};
use axum::{body::Body, http::HeaderMap, Router};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::{
    process::{Child, Command, Stdio},
    str::FromStr,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Semaphore, time::sleep};
use tonic::transport::Endpoint;
use tower::ServiceExt;

const USER: &str = "00000000-0000-4000-8000-000000000001";
const OTHER_USER: &str = "00000000-0000-4000-8000-000000000002";
const SOURCE_INSTALLATION: &str = "11111111-1111-4111-8111-111111111111";
const DEST_INSTALLATION: &str = "22222222-2222-4222-8222-222222222222";
const CONTROLLER_INSTALLATION: &str = "33333333-3333-4333-8333-333333333333";
const ALT_INSTALLATION: &str = "44444444-4444-4444-8444-444444444444";
const FOREIGN_INSTALLATION: &str = "55555555-5555-4555-8555-555555555555";
const TRACK: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const OTHER_TRACK: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const UNPLAYABLE: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const CONTEXT_ID: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
const ENTRY_A: &str = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";
const ENTRY_B: &str = "ffffffff-ffff-4fff-8fff-ffffffffffff";
const ENTRY_C: &str = "99999999-9999-4999-8999-999999999999";
const COOKIE: &str = "device-browser-fixture";
const OTHER_COOKIE: &str = "device-browser-other-session";
const FOREIGN_COOKIE: &str = "device-browser-foreign";
const ORIGIN: &str = "https://allowed.example";

fn id(value: &str) -> Uuid {
    Uuid::parse_str(value).expect("fixture UUID")
}

fn device_cookie(installation: &str) -> String {
    format!("device-fixture-{installation}")
}

pub(crate) struct RedisProcess(Child);

impl Drop for RedisProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) async fn redis_fixture() -> Result<(RedisProcess, redis::Client)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let server = std::env::var("DEVICE_TEST_REDIS_SERVER")
        .or_else(|_| std::env::var("API_TEST_REDIS_SERVER"))
        .context("a task-owned Redis server binary is required")?;
    let mut process = RedisProcess(
        Command::new(server)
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
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if process.0.try_wait()?.is_some() {
                return Err(anyhow!("task-owned Redis exited before becoming ready"));
            }
            if let Ok(mut connection) = client.get_multiplexed_async_connection().await {
                if redis::cmd("PING")
                    .query_async::<String>(&mut connection)
                    .await
                    .as_deref()
                    == Ok("PONG")
                {
                    let info: String = redis::cmd("INFO")
                        .arg("SERVER")
                        .query_async(&mut connection)
                        .await?;
                    let owner = format!("process_id:{}", process.0.id());
                    ensure!(
                        info.lines().any(|line| line.trim_end() == owner),
                        "Redis port belongs to another process"
                    );
                    return Ok(());
                }
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await??;
    Ok((process, client))
}

fn admin_options() -> Result<PgConnectOptions> {
    let raw = std::env::var("DEVICE_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("API_TEST_DATABASE_URL"))
        .context("a disposable PostgreSQL test URL is required")?;
    let url = url::Url::parse(&raw).map_err(|_| anyhow!("invalid disposable database URL"))?;
    let authority = raw
        .split_once("://")
        .and_then(|(_, rest)| rest.split_once('/'))
        .map(|(authority, _)| authority.rsplit('@').next().unwrap_or(""))
        .unwrap_or("");
    let host = authority.split(':').next().unwrap_or("");
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some_and(|port| port != 5432)
            && matches!(url.path(), "/mint_library_test" | "/postgres")
            && url.query().is_none()
            && url.fragment().is_none(),
        "device tests require literal loopback, a non-default port, and /mint_library_test or /postgres"
    );
    let mut options = PgConnectOptions::from_str(&raw)
        .map_err(|_| anyhow!("invalid disposable database configuration"))?;
    if let Ok(file) = std::env::var("DEVICE_TEST_DATABASE_PASSWORD_FILE") {
        let password = std::fs::read_to_string(file).context("cannot read test password file")?;
        options = options.password(password.trim_end());
    }
    Ok(options)
}

async fn migrate(pool: &sqlx::PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

fn test_state(db: sqlx::PgPool, redis: redis::Client) -> State {
    State {
        db,
        redis,
        media: Endpoint::from_static("http://127.0.0.1:50051").connect_lazy(),
        music_dir: "/music".into(),
        acquired_dir: None,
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

async fn seed(pool: &sqlx::PgPool) -> Result<()> {
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'devices-a@example.invalid','A','unused','active'),($2,'devices-b@example.invalid','B','unused','active')")
        .bind(id(USER)).bind(id(OTHER_USER)).execute(pool).await?;
    for (installation, user) in [
        (SOURCE_INSTALLATION, USER),
        (DEST_INSTALLATION, USER),
        (CONTROLLER_INSTALLATION, USER),
        (ALT_INSTALLATION, USER),
        (FOREIGN_INSTALLATION, OTHER_USER),
    ] {
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,clock_timestamp()+interval '1 hour',$3)")
            .bind(hash(&device_cookie(installation)))
            .bind(id(user))
            .bind(format!("native:{installation}:Fixture"))
            .execute(pool).await?;
    }
    for (cookie, user) in [
        (COOKIE, USER),
        (OTHER_COOKIE, USER),
        (FOREIGN_COOKIE, OTHER_USER),
    ] {
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,clock_timestamp()+interval '1 hour','browser')")
            .bind(hash(cookie)).bind(id(user)).execute(pool).await?;
    }
    sqlx::query("INSERT INTO tracks(id,title,artist,stage,file_path,existing_file_path) VALUES($1,'Ready','Fixture','ready','/device-fixture',NULL),($2,'Analyzing','Fixture','analyzing',NULL,'/device-fixture'),($3,'Queued','Fixture','queued','/device-fixture',NULL)")
        .bind(id(TRACK)).bind(id(OTHER_TRACK)).bind(id(UNPLAYABLE)).execute(pool).await?;
    Ok(())
}

fn playback() -> Value {
    json!({"playing":true,"time":30,"duration":180,"volume":65,"trackId":TRACK,
        "queue":[TRACK,OTHER_TRACK],"currentIndex":0,"shuffle":false,"repeat":0})
}

fn progressive() -> Value {
    json!({"playing":true,"time":30,"duration":180,"volume":65,"trackId":TRACK,
        "queue":[TRACK,TRACK,OTHER_TRACK],"currentIndex":1,"shuffle":false,"repeat":1,
        "queueContext":{"id":CONTEXT_ID,"total":11,"revision":4,"offset":8,"position":9,"shuffle":false},
        "queueEntryIds":[ENTRY_A,ENTRY_B,ENTRY_C]})
}

fn hydrated_destination() -> Value {
    json!({"playing":true,"time":33,"duration":180,"volume":65,"trackId":TRACK,
        "queue":[TRACK,OTHER_TRACK],"currentIndex":0,"shuffle":false,"repeat":1,
        "queueContext":{"id":CONTEXT_ID,"total":11,"revision":4,"offset":9,"position":9,"shuffle":false},
        "queueEntryIds":[ENTRY_B,ENTRY_C]})
}

fn empty() -> Value {
    json!({"playing":false,"time":0,"duration":0,"volume":50,"trackId":null,
        "queue":[],"currentIndex":0,"shuffle":false,"repeat":0})
}

fn changed() -> Value {
    json!({"playing":true,"time":1,"duration":180,"volume":65,"trackId":OTHER_TRACK,
        "queue":[OTHER_TRACK],"currentIndex":0,"shuffle":false,"repeat":0})
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

async fn call(app: &Router, request: Request) -> Result<Reply> {
    let route = format!("{} {}", request.method(), request.uri());
    let response = app.clone().oneshot(request).await?;
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, BODY_LIMIT + 10_000).await?;
    let body = if bytes.is_empty()
        || (parts.status == StatusCode::NOT_FOUND && bytes == "Not found")
    {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .with_context(|| format!("non-JSON device response for {route}: {}", parts.status))?
    };
    Ok(Reply {
        status: parts.status,
        headers: parts.headers,
        body,
    })
}

fn request(
    method: Method,
    path: &str,
    bearer: Option<&str>,
    cookie: Option<&str>,
    origin: Option<&str>,
    fetch_site: Option<&str>,
    input: Option<Value>,
) -> Request {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, format!("mint_session={cookie}"));
    }
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    if let Some(fetch_site) = fetch_site {
        builder = builder.header("sec-fetch-site", fetch_site);
    }
    let body = if let Some(input) = input {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(input.to_string())
    } else {
        Body::empty()
    };
    builder.body(body).expect("fixture request")
}

async fn device_post(app: &Router, path: &str, bearer: &str, input: Value) -> Result<Reply> {
    call(
        app,
        request(
            Method::POST,
            path,
            None,
            Some(bearer),
            Some(ORIGIN),
            None,
            Some(input),
        ),
    )
    .await
}

async fn device_get(app: &Router, path: &str, bearer: &str) -> Result<Reply> {
    call(
        app,
        request(Method::GET, path, None, Some(bearer), None, None, None),
    )
    .await
}

async fn browser_post(app: &Router, path: &str, cookie: &str, input: Value) -> Result<Reply> {
    call(
        app,
        request(
            Method::POST,
            path,
            None,
            Some(cookie),
            Some(ORIGIN),
            None,
            Some(input),
        ),
    )
    .await
}

fn expect(reply: &Reply, status: StatusCode, context: &str) -> Result<()> {
    ensure!(
        reply.status == status,
        "{context}: expected {status}, got {} ({})",
        reply.status,
        reply.body["error"].as_str().unwrap_or("no error")
    );
    Ok(())
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| anyhow!("missing response field {key}"))
}

#[derive(Clone)]
struct Receiver {
    id: String,
    token: String,
    bearer: String,
}

async fn register(app: &Router, installation: &str, state: Value) -> Result<Receiver> {
    let bearer = device_cookie(installation);
    let reply = device_post(
        app,
        "/api/devices",
        &bearer,
        json!({"name":"Fixture","kind":"web","state":state}),
    )
    .await?;
    expect(&reply, StatusCode::CREATED, "register receiver")?;
    Ok(Receiver {
        id: text(&reply.body, "id")?.to_owned(),
        token: text(&reply.body, "token")?.to_owned(),
        bearer,
    })
}

async fn reset(pool: &sqlx::PgPool) -> Result<()> {
    sqlx::query("DELETE FROM connected_devices")
        .execute(pool)
        .await?;
    Ok(())
}

async fn pair(app: &Router, state: Value) -> Result<(Receiver, Receiver)> {
    Ok((
        register(app, SOURCE_INSTALLATION, state).await?,
        register(app, DEST_INSTALLATION, empty()).await?,
    ))
}

async fn poll(app: &Router, receiver: &Receiver, state: Value) -> Result<Reply> {
    device_post(
        app,
        &format!("/api/devices/{}/poll", receiver.id),
        &receiver.bearer,
        json!({"token":receiver.token,"state":state}),
    )
    .await
}

async fn ack(
    app: &Router,
    receiver: &Receiver,
    command: &Value,
    success: bool,
    state: Value,
) -> Result<Reply> {
    device_post(
        app,
        &format!("/api/devices/{}/ack", receiver.id),
        &receiver.bearer,
        json!({"token":receiver.token,"id":command["id"],"sequence":command["sequence"],
            "success":success,"state":state}),
    )
    .await
}

async fn transfer(app: &Router, destination: &Receiver) -> Result<Reply> {
    device_post(
        app,
        "/api/devices/transfer",
        &device_cookie(CONTROLLER_INSTALLATION),
        json!({"destinationId":destination.id}),
    )
    .await
}

async fn complete(app: &Router, bearer: &str, command: &Value) -> Result<Reply> {
    device_post(
        app,
        "/api/devices/complete-transfer",
        bearer,
        json!({"commandId":command["id"]}),
    )
    .await
}

async fn pauses(pool: &sqlx::PgPool, receiver: &Receiver) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM device_commands WHERE device_id=$1 AND command->>'action'='pause'",
    )
    .bind(id(&receiver.id))
    .fetch_one(pool)
    .await?)
}

async fn happy_transfer(app: &Router, pool: &sqlx::PgPool) -> Result<()> {
    reset(pool).await?;
    let mut original = progressive();
    original["sleepAt"] = json!(1_900_000_000_000_i64);
    let (source, destination) = pair(app, original.clone()).await?;
    let controller = device_cookie(CONTROLLER_INSTALLATION);
    let admitted = transfer(app, &destination).await?;
    expect(&admitted, StatusCode::ACCEPTED, "transfer")?;
    ensure!(admitted.body["command"]["handoff"]["sleepAt"] == original["sleepAt"]);
    ensure!(admitted.body["sourceId"] == source.id);
    ensure!(admitted.body["command"]["handoff"]["queue"] == original["queue"]);
    ensure!(admitted.body["command"]["handoff"]["queueContext"] == original["queueContext"]);
    expect(
        &complete(app, &controller, &admitted.body).await?,
        StatusCode::CONFLICT,
        "completion before acknowledgement",
    )?;
    ensure!(pauses(pool, &source).await? == 0);
    ensure!(poll(app, &source, original.clone()).await?.body["command"].is_null());

    let delivery = poll(app, &destination, empty()).await?;
    expect(&delivery, StatusCode::OK, "destination poll")?;
    ensure!(delivery.body["command"]["id"] == admitted.body["id"]);
    let mut mismatch = hydrated_destination();
    mismatch["playing"] = json!(false);
    expect(
        &ack(app, &destination, &admitted.body, true, mismatch).await?,
        StatusCode::CONFLICT,
        "mismatched success acknowledgement",
    )?;
    let delivered = device_get(
        app,
        &format!(
            "/api/devices/commands/{}",
            admitted.body["id"].as_str().unwrap_or("")
        ),
        &controller,
    )
    .await?;
    ensure!(delivered.body["status"] == "delivered");
    expect(
        &ack(
            app,
            &destination,
            &admitted.body,
            true,
            hydrated_destination(),
        )
        .await?,
        StatusCode::OK,
        "destination acknowledgement",
    )?;
    ensure!(pauses(pool, &source).await? == 0);
    ensure!(poll(app, &source, original.clone()).await?.body["command"].is_null());
    let paused = complete(app, &controller, &admitted.body).await?;
    expect(&paused, StatusCode::ACCEPTED, "complete transfer")?;
    ensure!(paused.body["deviceId"] == source.id && paused.body["command"]["action"] == "pause");
    ensure!(
        paused.body["command"]["expected"]
            == json!({
                "trackId":TRACK,"index":9,"contextId":CONTEXT_ID,"revision":4
            })
    );
    expect(
        &complete(app, &controller, &admitted.body).await?,
        StatusCode::NOT_FOUND,
        "completion replay",
    )?;
    let delivery = poll(app, &source, original.clone()).await?;
    ensure!(delivery.body["command"]["id"] == paused.body["id"]);
    let mut stopped = original;
    stopped["playing"] = json!(false);
    expect(
        &ack(app, &source, &paused.body, true, stopped.clone()).await?,
        StatusCode::OK,
        "source acknowledgement",
    )?;
    expect(
        &ack(app, &source, &paused.body, true, stopped).await?,
        StatusCode::CONFLICT,
        "acknowledgement replay",
    )?;
    let status = device_get(
        app,
        &format!("/api/devices/commands/{}", text(&paused.body, "id")?),
        &controller,
    )
    .await?;
    ensure!(status.body["status"] == "succeeded");
    Ok(())
}

async fn source_selection(app: &Router, pool: &sqlx::PgPool) -> Result<()> {
    let mut paused = playback();
    paused["playing"] = json!(false);

    reset(pool).await?;
    let active = register(app, SOURCE_INSTALLATION, playback()).await?;
    let recent = register(app, ALT_INSTALLATION, paused.clone()).await?;
    let destination = register(app, DEST_INSTALLATION, empty()).await?;
    // When each last played its song: no file changes under somebody who listens, nor right after a pause.
    let heard = async |device: &Receiver| sqlx::query_scalar::<_, bool>("SELECT heard_at IS NOT NULL FROM connected_devices WHERE id=$1").bind(id(&device.id)).fetch_one(pool).await;
    ensure!(heard(&active).await? && !heard(&recent).await?);
    for (state, remembered) in [(playback(), true), (paused.clone(), true), (empty(), false), (paused.clone(), false)] {
        expect(&poll(app, &recent, state).await?, StatusCode::OK, "heartbeat")?;
        ensure!(heard(&recent).await? == remembered);
    }
    sqlx::query("UPDATE connected_devices SET last_seen_at=clock_timestamp()-interval '4 seconds' WHERE id=$1")
        .bind(id(&active.id)).execute(pool).await?;
    sqlx::query("UPDATE connected_devices SET last_seen_at=clock_timestamp()-interval '2 seconds' WHERE id=$1")
        .bind(id(&recent.id)).execute(pool).await?;
    let selected = transfer(app, &destination).await?;
    expect(&selected, StatusCode::ACCEPTED, "playing source selection")?;
    ensure!(selected.body["sourceId"] == active.id);
    ensure!(pauses(pool, &active).await? == 0);

    reset(pool).await?;
    let older = register(app, SOURCE_INSTALLATION, paused.clone()).await?;
    let recent = register(app, ALT_INSTALLATION, paused.clone()).await?;
    let destination = register(app, DEST_INSTALLATION, empty()).await?;
    sqlx::query("UPDATE connected_devices SET last_seen_at=clock_timestamp()-interval '4 seconds' WHERE id=$1")
        .bind(id(&older.id)).execute(pool).await?;
    sqlx::query("UPDATE connected_devices SET last_seen_at=clock_timestamp()-interval '2 seconds' WHERE id=$1")
        .bind(id(&recent.id)).execute(pool).await?;
    let selected = transfer(app, &destination).await?;
    expect(&selected, StatusCode::ACCEPTED, "paused source selection")?;
    ensure!(selected.body["sourceId"] == recent.id);
    ensure!(selected.body["command"]["handoff"]["playing"] == false);

    reset(pool).await?;
    let source = register(app, SOURCE_INSTALLATION, paused).await?;
    let destination = register(app, DEST_INSTALLATION, playback()).await?;
    let already = transfer(app, &destination).await?;
    expect(
        &already,
        StatusCode::BAD_REQUEST,
        "destination already playing",
    )?;
    ensure!(already.body["error"]
        .as_str()
        .is_some_and(|error| error.contains("already")));
    ensure!(pauses(pool, &source).await? == 0);
    Ok(())
}

async fn explicit_handoff_and_fencing(app: &Router, pool: &sqlx::PgPool) -> Result<()> {
    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let foreign = register(app, FOREIGN_INSTALLATION, empty()).await?;
    let path = format!("/api/devices/{}/handoff", source.id);
    let input = |token: &str, destination: &str| json!({"token":token,"destinationId":destination,"state":playback()});
    expect(
        &device_post(app, &path, &source.bearer, input(&source.token, &source.id)).await?,
        StatusCode::BAD_REQUEST,
        "same-device handoff",
    )?;
    expect(
        &device_post(
            app,
            &path,
            &source.bearer,
            input(&"z".repeat(43), &destination.id),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "wrong receiver token",
    )?;
    expect(
        &device_post(
            app,
            &path,
            &device_cookie(ALT_INSTALLATION),
            input(&source.token, &destination.id),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "wrong receiver session",
    )?;
    expect(
        &device_post(
            app,
            &path,
            &source.bearer,
            input(&source.token, &foreign.id),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "foreign destination",
    )?;
    expect(
        &device_post(
            app,
            &path,
            &foreign.bearer,
            input(&source.token, &foreign.id),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "foreign source",
    )?;
    let admitted = device_post(
        app,
        &path,
        &source.bearer,
        input(&source.token, &destination.id),
    )
    .await?;
    expect(&admitted, StatusCode::ACCEPTED, "explicit handoff")?;
    ensure!(pauses(pool, &source).await? == 0);
    let status_path = format!("/api/devices/commands/{}", text(&admitted.body, "id")?);
    expect(
        &device_get(app, &status_path, &device_cookie(ALT_INSTALLATION)).await?,
        StatusCode::NOT_FOUND,
        "different actor session status",
    )?;
    expect(
        &device_get(app, &status_path, &foreign.bearer).await?,
        StatusCode::NOT_FOUND,
        "foreign command status",
    )?;
    expect(
        &complete(app, &device_cookie(ALT_INSTALLATION), &admitted.body).await?,
        StatusCode::NOT_FOUND,
        "different actor session completion",
    )?;
    expect(
        &complete(app, &foreign.bearer, &admitted.body).await?,
        StatusCode::NOT_FOUND,
        "foreign completion",
    )?;
    ensure!(poll(app, &destination, empty()).await?.body["command"]["id"] == admitted.body["id"]);
    expect(
        &ack(app, &destination, &admitted.body, true, playback()).await?,
        StatusCode::OK,
        "handoff acknowledgement",
    )?;
    poll(app, &source, changed()).await?;
    expect(
        &complete(app, &source.bearer, &admitted.body).await?,
        StatusCode::CONFLICT,
        "source changed before completion",
    )?;
    ensure!(pauses(pool, &source).await? == 0);
    poll(app, &source, playback()).await?;
    let pause = complete(app, &source.bearer, &admitted.body).await?;
    expect(
        &pause,
        StatusCode::ACCEPTED,
        "source restored before completion",
    )?;
    let delivery = poll(app, &source, changed()).await?;
    ensure!(
        delivery.body["command"].is_null(),
        "changed source received pause"
    );
    let status = device_get(
        app,
        &format!("/api/devices/commands/{}", text(&pause.body, "id")?),
        &source.bearer,
    )
    .await?;
    ensure!(status.body["status"] == "failed");
    ensure!(status.body["error"]
        .as_str()
        .is_some_and(|e| e.contains("song changed")));
    Ok(())
}

async fn failed_and_expired_moves(app: &Router, pool: &sqlx::PgPool) -> Result<()> {
    let controller = device_cookie(CONTROLLER_INSTALLATION);
    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let admitted = transfer(app, &destination).await?;
    expect(&admitted, StatusCode::ACCEPTED, "failed-move admission")?;
    poll(app, &destination, empty()).await?;
    expect(
        &ack(app, &destination, &admitted.body, false, empty()).await?,
        StatusCode::OK,
        "failed destination acknowledgement",
    )?;
    expect(
        &complete(app, &controller, &admitted.body).await?,
        StatusCode::CONFLICT,
        "failed destination completion",
    )?;
    ensure!(pauses(pool, &source).await? == 0);

    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let admitted = transfer(app, &destination).await?;
    poll(app, &destination, empty()).await?;
    sqlx::query(
        "UPDATE device_commands SET expires_at=clock_timestamp()-interval '1 second' WHERE id=$1",
    )
    .bind(id(text(&admitted.body, "id")?))
    .execute(pool)
    .await?;
    expect(
        &ack(app, &destination, &admitted.body, true, playback()).await?,
        StatusCode::CONFLICT,
        "expired acknowledgement",
    )?;
    expect(
        &complete(app, &controller, &admitted.body).await?,
        StatusCode::CONFLICT,
        "expired unacknowledged completion",
    )?;
    ensure!(pauses(pool, &source).await? == 0);

    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let admitted = transfer(app, &destination).await?;
    poll(app, &destination, empty()).await?;
    expect(
        &ack(app, &destination, &admitted.body, true, playback()).await?,
        StatusCode::OK,
        "ack before later expiry",
    )?;
    sqlx::query("UPDATE device_commands SET acknowledged_at=clock_timestamp()-interval '2 seconds',expires_at=clock_timestamp()-interval '1 second' WHERE id=$1")
        .bind(id(text(&admitted.body, "id")?)).execute(pool).await?;
    let expired = complete(app, &controller, &admitted.body).await?;
    expect(&expired, StatusCode::CONFLICT, "expired successful move")?;
    ensure!(expired.body["error"]
        .as_str()
        .is_some_and(|error| error.contains("did not answer in time")));
    ensure!(pauses(pool, &source).await? == 0);

    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let admitted = transfer(app, &destination).await?;
    poll(app, &destination, empty()).await?;
    expect(
        &ack(app, &destination, &admitted.body, true, playback()).await?,
        StatusCode::OK,
        "party-race acknowledgement",
    )?;
    sqlx::query("INSERT INTO party_sessions(host_id,device_id,name,expires_at) VALUES($1,$2,'Fixture',clock_timestamp()+interval '1 hour')")
        .bind(id(USER)).bind(id(&destination.id)).execute(pool).await?;
    expect(
        &complete(app, &controller, &admitted.body).await?,
        StatusCode::CONFLICT,
        "party started before completion",
    )?;
    ensure!(pauses(pool, &source).await? == 0);
    sqlx::query("DELETE FROM party_sessions")
        .execute(pool)
        .await?;

    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let admitted = transfer(app, &destination).await?;
    poll(app, &destination, empty()).await?;
    sqlx::query("UPDATE device_commands SET expires_at=clock_timestamp()+interval '500 milliseconds' WHERE id=$1")
        .bind(id(text(&admitted.body, "id")?)).execute(pool).await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT id FROM device_commands WHERE id=$1 FOR UPDATE")
        .bind(id(text(&admitted.body, "id")?))
        .fetch_one(&mut *blocker)
        .await?;
    let app = app.clone();
    let receiver = destination.clone();
    let command = admitted.body.clone();
    let pending =
        tokio::spawn(async move { ack(&app, &receiver, &command, true, playback()).await });
    sleep(Duration::from_millis(700)).await;
    ensure!(
        !pending.is_finished(),
        "acknowledgement did not wait for command lock"
    );
    blocker.commit().await?;
    expect(
        &pending.await??,
        StatusCode::CONFLICT,
        "acknowledgement expired while waiting",
    )?;
    let (status, acknowledged): (String, Option<chrono::DateTime<Utc>>) =
        sqlx::query_as("SELECT status,acknowledged_at FROM device_commands WHERE id=$1")
            .bind(id(text(&admitted.body, "id")?))
            .fetch_one(pool)
            .await?;
    ensure!(status == "delivered" && acknowledged.is_none());
    ensure!(pauses(pool, &source).await? == 0);
    Ok(())
}

async fn delivery_and_session_expiry_races(app: &Router, pool: &sqlx::PgPool) -> Result<()> {
    let controller = device_cookie(CONTROLLER_INSTALLATION);
    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let admitted = transfer(app, &destination).await?;
    poll(app, &destination, empty()).await?;
    expect(
        &ack(app, &destination, &admitted.body, true, playback()).await?,
        StatusCode::OK,
        "delivery-race acknowledgement",
    )?;
    let pause = complete(app, &controller, &admitted.body).await?;
    expect(&pause, StatusCode::ACCEPTED, "delivery-race completion")?;
    let mut blocker = pool.begin().await?;
    sqlx::query("UPDATE device_commands SET expires_at=clock_timestamp()+interval '500 milliseconds' WHERE id=$1")
        .bind(id(text(&pause.body, "id")?)).execute(&mut *blocker).await?;
    let pending_app = app.clone();
    let receiver = source.clone();
    let pending = tokio::spawn(async move { poll(&pending_app, &receiver, playback()).await });
    sleep(Duration::from_millis(700)).await;
    ensure!(!pending.is_finished(), "poll did not wait for command lock");
    blocker.commit().await?;
    let delivered = pending.await??;
    expect(&delivered, StatusCode::OK, "expired pause poll")?;
    ensure!(
        delivered.body["command"].is_null(),
        "expired pause was delivered after waiting for a command lock"
    );
    let status = device_get(
        app,
        &format!("/api/devices/commands/{}", text(&pause.body, "id")?),
        &controller,
    )
    .await?;
    ensure!(status.body["status"] == "expired");

    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let admitted = transfer(app, &destination).await?;
    poll(app, &destination, empty()).await?;
    sqlx::query(
        "UPDATE sessions SET expires_at=clock_timestamp()+interval '1500 milliseconds' WHERE id=$1",
    )
    .bind(hash(&destination.bearer))
    .execute(pool)
    .await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT id FROM device_commands WHERE id=$1 FOR UPDATE")
        .bind(id(text(&admitted.body, "id")?))
        .fetch_one(&mut *blocker)
        .await?;
    let pending_app = app.clone();
    let receiver = destination.clone();
    let command = admitted.body.clone();
    let pending =
        tokio::spawn(async move { ack(&pending_app, &receiver, &command, true, playback()).await });
    sleep(Duration::from_millis(1700)).await;
    ensure!(!pending.is_finished(), "ack did not wait for command lock");
    blocker.commit().await?;
    expect(
        &pending.await??,
        StatusCode::UNAUTHORIZED,
        "receiver session expired while acknowledging",
    )?;
    ensure!(pauses(pool, &source).await? == 0);
    expect(
        &complete(app, &controller, &admitted.body).await?,
        StatusCode::CONFLICT,
        "completion after expired receiver acknowledgement",
    )?;
    sqlx::query("UPDATE sessions SET expires_at=clock_timestamp()+interval '1 hour' WHERE id=$1")
        .bind(hash(&destination.bearer))
        .execute(pool)
        .await?;

    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let admitted = transfer(app, &destination).await?;
    poll(app, &destination, empty()).await?;
    expect(
        &ack(app, &destination, &admitted.body, true, playback()).await?,
        StatusCode::OK,
        "poll-session-race acknowledgement",
    )?;
    let pause = complete(app, &controller, &admitted.body).await?;
    expect(&pause, StatusCode::ACCEPTED, "poll-session-race completion")?;
    sqlx::query(
        "UPDATE sessions SET expires_at=clock_timestamp()+interval '1500 milliseconds' WHERE id=$1",
    )
    .bind(hash(&source.bearer))
    .execute(pool)
    .await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT id FROM device_commands WHERE id=$1 FOR UPDATE")
        .bind(id(text(&pause.body, "id")?))
        .fetch_one(&mut *blocker)
        .await?;
    let pending_app = app.clone();
    let receiver = source.clone();
    let pending = tokio::spawn(async move { poll(&pending_app, &receiver, playback()).await });
    sleep(Duration::from_millis(1700)).await;
    ensure!(!pending.is_finished(), "poll did not wait for command lock");
    blocker.commit().await?;
    expect(
        &pending.await??,
        StatusCode::UNAUTHORIZED,
        "receiver session expired while polling",
    )?;
    let status: String = sqlx::query_scalar("SELECT status FROM device_commands WHERE id=$1")
        .bind(id(text(&pause.body, "id")?))
        .fetch_one(pool)
        .await?;
    ensure!(status == "pending", "expired receiver claimed pause");
    sqlx::query("UPDATE sessions SET expires_at=clock_timestamp()+interval '1 hour' WHERE id=$1")
        .bind(hash(&source.bearer))
        .execute(pool)
        .await?;
    Ok(())
}

async fn policy_and_browser_control(app: &Router, pool: &sqlx::PgPool) -> Result<()> {
    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let controller = device_cookie(CONTROLLER_INSTALLATION);
    let path = format!("/api/devices/{}/commands", destination.id);
    let foreign = register(app, FOREIGN_INSTALLATION, empty()).await?;

    sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
        .bind(id(USER))
        .execute(pool)
        .await?;
    expect(
        &browser_post(app, &path, COOKIE, json!({"action":"next"})).await?,
        StatusCode::UNAUTHORIZED,
        "disabled browser account",
    )?;
    expect(
        &transfer(app, &destination).await?,
        StatusCode::UNAUTHORIZED,
        "disabled native account",
    )?;
    sqlx::query("UPDATE users SET status='active' WHERE id=$1")
        .bind(id(USER))
        .execute(pool)
        .await?;
    expect(
        &device_post(
            app,
            "/api/devices/transfer",
            &controller,
            json!({"destinationId":foreign.id}),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "cross-account transfer",
    )?;
    expect(
        &call(
            app,
            request(
                Method::POST,
                &path,
                None,
                Some(COOKIE),
                None,
                None,
                Some(json!({"action":"next"})),
            ),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "browser missing origin",
    )?;
    expect(
        &call(
            app,
            request(
                Method::POST,
                &path,
                None,
                Some(COOKIE),
                Some("https://evil.example"),
                None,
                Some(json!({"action":"next"})),
            ),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "browser foreign origin",
    )?;
    expect(
        &call(
            app,
            request(
                Method::POST,
                &path,
                None,
                Some(COOKIE),
                Some(ORIGIN),
                Some("cross-site"),
                Some(json!({"action":"next"})),
            ),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "browser cross-site fetch",
    )?;
    expect(
        &call(
            app,
            request(
                Method::POST,
                &path,
                None,
                Some(COOKIE),
                Some(ORIGIN),
                Some("same-origin, cross-site"),
                Some(json!({"action":"next"})),
            ),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "combined cross-site fetch header",
    )?;
    let duplicate_origin = Request::builder()
        .method(Method::POST)
        .uri(&path)
        .header(header::COOKIE, format!("mint_session={COOKIE}"))
        .header(header::ORIGIN, ORIGIN)
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"action":"next"}"#))?;
    expect(
        &call(app, duplicate_origin).await?,
        StatusCode::FORBIDDEN,
        "duplicate browser origins",
    )?;
    expect(
        &call(
            app,
            request(
                Method::POST,
                &path,
                Some(&controller),
                None,
                Some(ORIGIN),
                None,
                Some(json!({"action":"next"})),
            ),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "browser bearer without cookie",
    )?;
    expect(
        &browser_post(app, &path, FOREIGN_COOKIE, json!({"action":"next"})).await?,
        StatusCode::NOT_FOUND,
        "foreign browser device",
    )?;
    expect(
        &browser_post(app, &path, COOKIE, json!({"action":"handoff","handoff":{
            "queue":[TRACK],"currentIndex":0,"position":30,"playing":true,"shuffle":false,"repeat":0
        }})).await?,
        StatusCode::BAD_REQUEST,
        "browser cannot issue handoff as arbitrary command",
    )?;
    expect(
        &browser_post(
            app,
            &path,
            COOKIE,
            json!({"action":"queue","trackIds":[UNPLAYABLE],"currentIndex":0}),
        )
        .await?,
        StatusCode::BAD_REQUEST,
        "browser unavailable track",
    )?;
    let body = Body::from(vec![b' '; BODY_LIMIT + 1]);
    let oversized = Request::builder()
        .method(Method::POST)
        .uri("/api/devices/transfer")
        .header(header::COOKIE, format!("mint_session={controller}"))
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)?;
    expect(
        &call(app, oversized).await?,
        StatusCode::PAYLOAD_TOO_LARGE,
        "native body limit",
    )?;
    let oversized = Request::builder()
        .method(Method::POST)
        .uri(&path)
        .header(header::COOKIE, format!("mint_session={COOKIE}"))
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, (BODY_LIMIT + 1).to_string())
        .body(Body::empty())?;
    expect(
        &call(app, oversized).await?,
        StatusCode::PAYLOAD_TOO_LARGE,
        "browser content-length limit",
    )?;

    let issued = browser_post(app, &path, COOKIE, json!({"action":"next","ignored":true})).await?;
    expect(&issued, StatusCode::ACCEPTED, "browser command")?;
    ensure!(issued.headers[header::CACHE_CONTROL] == "private, no-store");
    ensure!(issued.headers[header::VARY] == "Cookie");
    ensure!(issued.body["command"] == json!({"action":"next"}));
    let status_path = format!("/api/devices/commands/{}", text(&issued.body, "id")?);
    expect(
        &call(
            app,
            request(
                Method::GET,
                &status_path,
                None,
                Some(OTHER_COOKIE),
                None,
                None,
                None,
            ),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "browser command session isolation",
    )?;
    expect(
        &device_get(
            app,
            &format!("/api/devices/commands/{}", text(&issued.body, "id")?),
            &controller,
        )
        .await?,
        StatusCode::NOT_FOUND,
        "native cannot read browser session command",
    )?;
    ensure!(poll(app, &destination, empty()).await?.body["command"]["id"] == issued.body["id"]);
    expect(
        &ack(app, &destination, &issued.body, true, empty()).await?,
        StatusCode::OK,
        "browser command ack",
    )?;
    let status = call(
        app,
        request(
            Method::GET,
            &status_path,
            None,
            Some(COOKIE),
            None,
            None,
            None,
        ),
    )
    .await?;
    ensure!(status.status == StatusCode::OK && status.body["status"] == "succeeded");

    sqlx::query("UPDATE connected_devices SET last_seen_at=clock_timestamp()-interval '26 seconds' WHERE id=$1")
        .bind(id(&destination.id)).execute(pool).await?;
    expect(
        &transfer(app, &destination).await?,
        StatusCode::CONFLICT,
        "asleep destination",
    )?;
    sqlx::query("UPDATE connected_devices SET last_seen_at=clock_timestamp() WHERE id=$1")
        .bind(id(&destination.id))
        .execute(pool)
        .await?;
    sqlx::query("UPDATE sessions SET expires_at=clock_timestamp()-interval '1 second' WHERE id=$1")
        .bind(hash(&destination.bearer))
        .execute(pool)
        .await?;
    expect(
        &transfer(app, &destination).await?,
        StatusCode::CONFLICT,
        "expired receiver session",
    )?;
    sqlx::query("UPDATE sessions SET expires_at=clock_timestamp()+interval '1 hour' WHERE id=$1")
        .bind(hash(&destination.bearer))
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO party_sessions(host_id,device_id,name,expires_at) VALUES($1,$2,'Fixture',clock_timestamp()+interval '1 hour')")
        .bind(id(USER)).bind(id(&source.id)).execute(pool).await?;
    expect(
        &transfer(app, &destination).await?,
        StatusCode::CONFLICT,
        "active party",
    )?;
    sqlx::query("DELETE FROM party_sessions")
        .execute(pool)
        .await?;
    let mut unplayable = playback();
    unplayable["trackId"] = json!(UNPLAYABLE);
    unplayable["queue"] = json!([UNPLAYABLE]);
    poll(app, &source, unplayable).await?;
    expect(
        &transfer(app, &destination).await?,
        StatusCode::BAD_REQUEST,
        "unplayable handoff queue",
    )?;
    poll(app, &source, playback()).await?;
    ensure!(pauses(pool, &source).await? == 0);
    for _ in 0..8 {
        expect(
            &browser_post(app, &path, COOKIE, json!({"action":"next"})).await?,
            StatusCode::ACCEPTED,
            "bounded command admission",
        )?;
    }
    expect(
        &browser_post(app, &path, COOKIE, json!({"action":"next"})).await?,
        StatusCode::TOO_MANY_REQUESTS,
        "busy device",
    )?;
    expect(
        &transfer(app, &destination).await?,
        StatusCode::TOO_MANY_REQUESTS,
        "busy transfer destination",
    )?;
    ensure!(pauses(pool, &source).await? == 0);
    Ok(())
}

async fn remote_queue(app: &Router, pool: &sqlx::PgPool) -> Result<()> {
    reset(pool).await?;
    let (source, destination) = pair(app, progressive()).await?;
    let controller = device_cookie(CONTROLLER_INSTALLATION);
    let path = format!("/api/devices/{}/queue", source.id);
    let shared = device_get(app, &path, &controller).await?;
    expect(&shared, StatusCode::OK, "shared queue")?;
    ensure!(shared.body == json!({"index":9,"total":11,"trackIds":[TRACK,OTHER_TRACK]}));
    expect(&poll(app, &source, playback()).await?, StatusCode::OK, "plain queue report")?;
    let plain = device_get(app, &path, &controller).await?;
    ensure!(plain.body == json!({"index":0,"total":2,"trackIds":[TRACK,OTHER_TRACK]}));
    let idle = device_get(app, &format!("/api/devices/{}/queue", destination.id), &controller).await?;
    ensure!(idle.body == json!({"index":0,"total":0,"trackIds":[]}));
    expect(
        &device_get(app, &path, FOREIGN_COOKIE).await?,
        StatusCode::NOT_FOUND,
        "another member's queue",
    )?;
    let edit = json!({"action":"queue-edit","edit":{"action":"move","index":1,"trackId":OTHER_TRACK,"before":0}});
    let commands = format!("/api/devices/{}/commands", source.id);
    expect(&browser_post(app, &commands, COOKIE, edit.clone()).await?, StatusCode::ACCEPTED, "queue edit")?;
    let delivered = poll(app, &source, playback()).await?;
    ensure!(delivered.body["command"]["command"] == edit, "queue edit must reach the player unchanged");
    Ok(())
}

async fn concurrent_moves(app: &Router, pool: &sqlx::PgPool) -> Result<()> {
    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT id FROM connected_devices WHERE id=$1 FOR UPDATE")
        .bind(id(&source.id))
        .fetch_one(&mut *blocker)
        .await?;
    let pending_app = app.clone();
    let destination_id = destination.id.clone();
    let pending = tokio::spawn(async move {
        device_post(
            &pending_app,
            "/api/devices/transfer",
            &device_cookie(CONTROLLER_INSTALLATION),
            json!({"destinationId":destination_id}),
        )
        .await
    });
    sleep(Duration::from_millis(200)).await;
    ensure!(
        !pending.is_finished(),
        "transfer did not wait for locked source"
    );
    sqlx::query("UPDATE connected_devices SET state=$2 WHERE id=$1")
        .bind(id(&source.id))
        .bind(sqlx::types::Json(changed()))
        .execute(&mut *blocker)
        .await?;
    blocker.commit().await?;
    let moved = pending.await??;
    expect(&moved, StatusCode::ACCEPTED, "concurrent source update")?;
    ensure!(
        moved.body["command"]["handoff"]["queue"] == json!([OTHER_TRACK]),
        "transfer used the stale pre-lock source state"
    );
    ensure!(pauses(pool, &source).await? == 0);

    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let controller = device_cookie(CONTROLLER_INSTALLATION);
    sqlx::query(
        "UPDATE sessions SET expires_at=clock_timestamp()+interval '2 seconds' WHERE id=$1",
    )
    .bind(hash(&controller))
    .execute(pool)
    .await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT id FROM connected_devices WHERE id=$1 FOR UPDATE")
        .bind(id(&source.id))
        .fetch_one(&mut *blocker)
        .await?;
    let pending_app = app.clone();
    let destination_id = destination.id.clone();
    let pending = tokio::spawn(async move {
        device_post(
            &pending_app,
            "/api/devices/transfer",
            &device_cookie(CONTROLLER_INSTALLATION),
            json!({"destinationId":destination_id}),
        )
        .await
    });
    sleep(Duration::from_millis(2200)).await;
    ensure!(
        !pending.is_finished(),
        "transfer did not wait for the source lock"
    );
    blocker.commit().await?;
    expect(
        &pending.await??,
        StatusCode::UNAUTHORIZED,
        "actor session expired while waiting",
    )?;
    let admitted: i64 = sqlx::query_scalar("SELECT count(*) FROM device_commands")
        .fetch_one(pool)
        .await?;
    ensure!(admitted == 0, "expired controller admitted a command");
    sqlx::query("UPDATE sessions SET expires_at=clock_timestamp()+interval '1 hour' WHERE id=$1")
        .bind(hash(&controller))
        .execute(pool)
        .await?;

    reset(pool).await?;
    let first = register(app, SOURCE_INSTALLATION, playback()).await?;
    let second = register(app, DEST_INSTALLATION, playback()).await?;
    let first_path = format!("/api/devices/{}/handoff", first.id);
    let second_path = format!("/api/devices/{}/handoff", second.id);
    let (a, b) = tokio::join!(
        device_post(
            app,
            &first_path,
            &first.bearer,
            json!({"token":first.token,"destinationId":second.id,"state":playback()})
        ),
        device_post(
            app,
            &second_path,
            &second.bearer,
            json!({"token":second.token,"destinationId":first.id,"state":playback()})
        )
    );
    expect(&a?, StatusCode::ACCEPTED, "first opposing handoff")?;
    expect(&b?, StatusCode::ACCEPTED, "second opposing handoff")?;
    ensure!(pauses(pool, &first).await? == 0 && pauses(pool, &second).await? == 0);

    reset(pool).await?;
    let (source, destination) = pair(app, playback()).await?;
    let admitted = transfer(app, &destination).await?;
    poll(app, &destination, empty()).await?;
    expect(
        &ack(app, &destination, &admitted.body, true, playback()).await?,
        StatusCode::OK,
        "concurrent-completion ack",
    )?;
    let controller = device_cookie(CONTROLLER_INSTALLATION);
    let (a, b) = tokio::join!(
        complete(app, &controller, &admitted.body),
        complete(app, &controller, &admitted.body)
    );
    let statuses = [a?.status, b?.status];
    ensure!(statuses.contains(&StatusCode::ACCEPTED) && statuses.contains(&StatusCode::NOT_FOUND));
    ensure!(
        pauses(pool, &source).await? == 1,
        "completion admitted multiple pauses"
    );
    Ok(())
}

async fn browser_lifecycle(app: &Router, pool: &sqlx::PgPool, redis: &redis::Client) -> Result<()> {
    reset(pool).await?;
    let source = register(app, SOURCE_INSTALLATION, playback()).await?;
    let created = browser_post(
        app,
        "/api/devices",
        COOKIE,
        json!({"name":"Browser","state":empty()}),
    )
    .await?;
    expect(&created, StatusCode::CREATED, "browser registration")?;
    ensure!(created.body["kind"] == "web", "browser must be ephemeral");
    ensure!(created.body["name"] == "Browser", "browser name ignored");
    ensure!(created.headers[header::CACHE_CONTROL] == "private, no-store");
    let device_id = text(&created.body, "id")?;
    let old_token = text(&created.body, "token")?;
    let resume_path = format!("/api/devices/{device_id}/resume");
    let denied = browser_post(app, &resume_path, OTHER_COOKIE, json!({})).await?;
    expect(&denied, StatusCode::NOT_FOUND, "resume from other session")?;
    let resumed = browser_post(app, &resume_path, COOKIE, json!({})).await?;
    expect(&resumed, StatusCode::OK, "resume")?;
    let token = text(&resumed.body, "token")?;
    ensure!(token != old_token, "resume must rotate the receiver secret");
    let clock = call(app, request(Method::GET, "/api/devices/clock", None, None, None, None, None)).await?;
    ensure!((clock.body["now"].as_f64().context("server clock")? - Utc::now().timestamp_millis() as f64).abs() < 5000.0);
    let poll_path = format!("/api/devices/{device_id}/poll");
    expect(
        &browser_post(
            app,
            &poll_path,
            COOKIE,
            json!({"token":old_token,"state":empty()}),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "old receiver secret",
    )?;
    expect(
        &browser_post(
            app,
            &poll_path,
            OTHER_COOKIE,
            json!({"token":token,"state":empty()}),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "other session receiver",
    )?;
    expect(
        &browser_post(
            app,
            &poll_path,
            FOREIGN_COOKIE,
            json!({"token":token,"state":empty()}),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "foreign receiver",
    )?;
    expect(
        &browser_post(
            app,
            &poll_path,
            COOKIE,
            json!({"token":token,"state":empty()}),
        )
        .await?,
        StatusCode::OK,
        "browser heartbeat",
    )?;
    let listing = call(
        app,
        request(
            Method::GET,
            "/api/devices",
            None,
            Some(COOKIE),
            None,
            None,
            None,
        ),
    )
    .await?;
    expect(&listing, StatusCode::OK, "browser list")?;
    ensure!(
        !listing.body.to_string().contains(token),
        "receiver secret leaked"
    );
    let foreign = call(
        app,
        request(
            Method::GET,
            "/api/devices",
            None,
            Some(FOREIGN_COOKIE),
            None,
            None,
            None,
        ),
    )
    .await?;
    expect(&foreign, StatusCode::OK, "foreign list")?;
    ensure!(
        !foreign.body.to_string().contains(device_id),
        "device leaked to foreign member"
    );
    let rename = format!("/api/devices/{device_id}/rename");
    expect(
        &browser_post(app, &rename, FOREIGN_COOKIE, json!({"name":"stolen"})).await?,
        StatusCode::NOT_FOUND,
        "foreign rename",
    )?;
    expect(
        &browser_post(app, &rename, COOKIE, json!({"name":"  "})).await?,
        StatusCode::BAD_REQUEST,
        "empty name",
    )?;
    expect(
        &browser_post(app, &rename, COOKIE, json!({"name":"  Office  "})).await?,
        StatusCode::OK,
        "browser rename",
    )?;
    let renamed = call(
        app,
        request(
            Method::GET,
            "/api/devices",
            None,
            Some(COOKIE),
            None,
            None,
            None,
        ),
    )
    .await?;
    ensure!(renamed
        .body
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["id"] == device_id && d["name"] == "Office"));
    let rejected = call(
        app,
        request(
            Method::POST,
            &poll_path,
            None,
            Some(COOKIE),
            Some(ORIGIN),
            Some("cross-site"),
            Some(json!({"token":token,"state":empty()})),
        ),
    )
    .await?;
    expect(&rejected, StatusCode::FORBIDDEN, "cross-site heartbeat")?;
    let admitted = browser_post(
        app,
        "/api/devices/transfer",
        COOKIE,
        json!({"destinationId":device_id}),
    )
    .await?;
    expect(&admitted, StatusCode::ACCEPTED, "browser transfer")?;
    let premature = browser_post(
        app,
        "/api/devices/complete-transfer",
        COOKIE,
        json!({"commandId":admitted.body["id"]}),
    )
    .await?;
    expect(&premature, StatusCode::CONFLICT, "unconfirmed move")?;
    let delivery = browser_post(
        app,
        &poll_path,
        COOKIE,
        json!({"token":token,"state":empty()}),
    )
    .await?;
    expect(&delivery, StatusCode::OK, "browser command delivery")?;
    let command = &delivery.body["command"];
    ensure!(command["command"]["action"] == "handoff");
    let ack_path = format!("/api/devices/{device_id}/ack");
    let ack_input = json!({"token":token,"id":command["id"],"sequence":command["sequence"],"success":true,"state":playback()});
    expect(
        &browser_post(app, &ack_path, COOKIE, ack_input.clone()).await?,
        StatusCode::OK,
        "browser confirmation",
    )?;
    expect(
        &browser_post(app, &ack_path, COOKIE, ack_input).await?,
        StatusCode::CONFLICT,
        "replayed confirmation",
    )?;
    let (a, b) = tokio::join!(
        browser_post(
            app,
            "/api/devices/complete-transfer",
            COOKIE,
            json!({"commandId":admitted.body["id"]})
        ),
        browser_post(
            app,
            "/api/devices/complete-transfer",
            COOKIE,
            json!({"commandId":admitted.body["id"]})
        )
    );
    let (a, b) = (a?, b?);
    ensure!(
        (a.status == StatusCode::ACCEPTED && b.status == StatusCode::NOT_FOUND)
            || (b.status == StatusCode::ACCEPTED && a.status == StatusCode::NOT_FOUND),
        "concurrent completion must be single-use"
    );
    ensure!(
        pauses(pool, &source).await? == 1,
        "source pause only admitted after confirmation"
    );
    expect(
        &browser_post(
            app,
            "/api/devices/complete-transfer",
            COOKIE,
            json!({"commandId":admitted.body["id"]}),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "move replay",
    )?;
    expect(
        &browser_post(
            app,
            &format!("/api/devices/{device_id}/position"),
            COOKIE,
            json!({"time":12.5,"scrubbing":true}),
        )
        .await?,
        StatusCode::OK,
        "browser preview",
    )?;
    expect(
        &browser_post(
            app,
            &format!("/api/devices/{device_id}/disconnect"),
            COOKIE,
            json!({"token":token}),
        )
        .await?,
        StatusCode::OK,
        "browser disconnect",
    )?;
    expect(
        &browser_post(app, &resume_path, COOKIE, json!({})).await?,
        StatusCode::NOT_FOUND,
        "disconnected browser",
    )?;
    let created = browser_post(
        app,
        "/api/devices",
        COOKIE,
        json!({"name":"Browser","state":playback()}),
    )
    .await?;
    expect(&created, StatusCode::CREATED, "browser source")?;
    let source_id = text(&created.body, "id")?;
    let source_token = text(&created.body, "token")?;
    let destination = register(app, DEST_INSTALLATION, empty()).await?;
    let handoff_path = format!("/api/devices/{source_id}/handoff");
    let input = json!({"token":source_token,"destinationId":destination.id,"state":playback()});
    expect(
        &browser_post(app, &handoff_path, OTHER_COOKIE, input.clone()).await?,
        StatusCode::FORBIDDEN,
        "browser source ownership",
    )?;
    let admitted = browser_post(app, &handoff_path, COOKIE, input).await?;
    expect(&admitted, StatusCode::ACCEPTED, "browser explicit handoff")?;
    let delivery = poll(app, &destination, empty()).await?;
    expect(&delivery, StatusCode::OK, "native receives browser handoff")?;
    expect(
        &ack(
            app,
            &destination,
            &delivery.body["command"],
            true,
            playback(),
        )
        .await?,
        StatusCode::OK,
        "native confirms browser handoff",
    )?;
    let status_path = format!(
        "/api/devices/commands/{}",
        admitted.body["id"].as_str().unwrap()
    );
    let status = call(
        app,
        request(
            Method::GET,
            &status_path,
            None,
            Some(COOKIE),
            None,
            None,
            None,
        ),
    )
    .await?;
    expect(&status, StatusCode::OK, "browser handoff status")?;
    ensure!(status.body["status"] == "succeeded");
    expect(
        &call(
            app,
            request(
                Method::GET,
                &status_path,
                None,
                Some(OTHER_COOKIE),
                None,
                None,
                None,
            ),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "command session isolation",
    )?;
    reset(pool).await?;
    let remote_source = register(app, SOURCE_INSTALLATION, playback()).await?;
    let browser_destination = browser_post(
        app,
        "/api/devices",
        COOKIE,
        json!({"name":"Browser","state":empty()}),
    )
    .await?;
    let dest_id = text(&browser_destination.body, "id")?;
    let dest_token = text(&browser_destination.body, "token")?;
    let move_request = browser_post(
        app,
        "/api/devices/transfer",
        COOKIE,
        json!({"destinationId":dest_id}),
    )
    .await?;
    expect(
        &move_request,
        StatusCode::ACCEPTED,
        "browser stale-source admission",
    )?;
    let delivery = browser_post(
        app,
        &format!("/api/devices/{dest_id}/poll"),
        COOKIE,
        json!({"token":dest_token,"state":empty()}),
    )
    .await?;
    let command = &delivery.body["command"];
    expect(&browser_post(app, &format!("/api/devices/{dest_id}/ack"), COOKIE, json!({"token":dest_token,"id":command["id"],"sequence":command["sequence"],"success":true,"state":playback()})).await?, StatusCode::OK, "browser stale-source confirmation")?;
    expect(
        &poll(app, &remote_source, changed()).await?,
        StatusCode::OK,
        "source changes before completion",
    )?;
    expect(
        &browser_post(
            app,
            "/api/devices/complete-transfer",
            COOKIE,
            json!({"commandId":move_request.body["id"]}),
        )
        .await?,
        StatusCode::CONFLICT,
        "stale-source completion",
    )?;
    ensure!(
        pauses(pool, &remote_source).await? == 0,
        "stale source must not pause"
    );
    let revoke = format!("/api/devices/{dest_id}/revoke");
    expect(
        &browser_post(app, &revoke, FOREIGN_COOKIE, json!({})).await?,
        StatusCode::NOT_FOUND,
        "foreign revoke",
    )?;
    expect(
        &browser_post(app, &revoke, COOKIE, json!({})).await?,
        StatusCode::OK,
        "browser revoke",
    )?;
    expect(
        &browser_post(
            app,
            &format!("/api/devices/{dest_id}/poll"),
            COOKIE,
            json!({"token":dest_token,"state":playback()}),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "revoked receiver",
    )?;
    // Disconnecting another tab of this session must not sign the caller out,
    // while disconnecting another device ends that device's session.
    let other = browser_post(
        app,
        "/api/devices",
        OTHER_COOKIE,
        json!({"name":"Lost phone","state":empty()}),
    )
    .await?;
    let other_id = text(&other.body, "id")?;
    expect(
        &browser_post(
            app,
            &format!("/api/devices/{other_id}/revoke"),
            COOKIE,
            json!({}),
        )
        .await?,
        StatusCode::OK,
        "lost device revoke",
    )?;
    expect(
        &browser_post(
            app,
            "/api/devices",
            OTHER_COOKIE,
            json!({"name":"Lost phone","state":empty()}),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "disconnected device is signed out",
    )?;
    expect(
        &call(
            app,
            request(
                Method::GET,
                "/api/devices",
                None,
                Some(COOKIE),
                None,
                None,
                None,
            ),
        )
        .await?,
        StatusCode::OK,
        "caller stays signed in",
    )?;
    sqlx::query("UPDATE sessions SET expires_at=clock_timestamp()-interval '1 second' WHERE id=$1")
        .bind(hash(COOKIE))
        .execute(pool)
        .await?;
    expect(
        &browser_post(
            app,
            &format!("/api/devices/{source_id}/poll"),
            COOKIE,
            json!({"token":source_token,"state":playback()}),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "revoked browser session",
    )?;
    sqlx::query("UPDATE sessions SET expires_at=clock_timestamp()+interval '1 hour' WHERE id=$1")
        .bind(hash(COOKIE))
        .execute(pool)
        .await?;
    let mut redis = redis.get_multiplexed_async_connection().await?;
    redis::cmd("SET")
        .arg(format!("mint:rl:browser-device:write:{}", hash(COOKIE)))
        .arg(120)
        .arg("EX")
        .arg(60)
        .query_async::<()>(&mut redis)
        .await?;
    expect(
        &browser_post(app, &handoff_path, COOKIE, json!({})).await?,
        StatusCode::TOO_MANY_REQUESTS,
        "browser write rate limit",
    )?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL administrator and task-owned Redis binary"]
async fn device_control_router_contract() -> Result<()> {
    let options = admin_options()?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let database = format!("mint_device_control_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!(
        "CREATE DATABASE \"{database}\" TEMPLATE template0"
    ))
    .execute(&admin)
    .await?;
    let result: Result<()> = async {
        let pool = PgPoolOptions::new()
            .max_connections(12)
            .connect_with(options.database(&database))
            .await?;
        let result: Result<()> = async {
            migrate(&pool).await?;
            seed(&pool).await?;
            let (_redis_process, redis) = redis_fixture().await?;
            let app = router(test_state(pool.clone(), redis.clone()));
            happy_transfer(&app, &pool).await?;
            source_selection(&app, &pool).await?;
            explicit_handoff_and_fencing(&app, &pool).await?;
            failed_and_expired_moves(&app, &pool).await?;
            delivery_and_session_expiry_races(&app, &pool).await?;
            policy_and_browser_control(&app, &pool).await?;
            remote_queue(&app, &pool).await?;
            concurrent_moves(&app, &pool).await?;
            browser_lifecycle(&app, &pool, &redis).await?;
            Ok(())
        }
        .await;
        pool.close().await;
        result
    }
    .await;
    sqlx::query(&format!("DROP DATABASE \"{database}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
}
