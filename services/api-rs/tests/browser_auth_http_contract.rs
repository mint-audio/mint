use anyhow::{ensure, Context, Result};
use argon2::{
    password_hash::{PasswordHash, PasswordHasher, SaltString},
    Argon2, PasswordVerifier,
};
use axum::{
    body::to_bytes,
    extract::{ConnectInfo, Request, State as AxumState},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Utc;
use rand::{rngs::OsRng, RngCore};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
use std::{
    net::SocketAddr,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::Semaphore,
    time::{sleep, timeout},
};
use uuid::Uuid;

const IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct State {
    db: PgPool,
    redis: redis::Client,
    browser_origins: Arc<Vec<String>>,
    password_slots: Arc<Semaphore>,
    login_slots: Arc<Semaphore>,
    dummy_hash: Arc<String>,
}

fn hash(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

async fn limit(state: &State, key: &str, max: i64, window: u64) -> Result<bool, ()> {
    let mut conn = timeout(IO_TIMEOUT, state.redis.get_multiplexed_async_connection())
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    let mut pipe = redis::pipe();
    pipe.atomic()
        .cmd("INCR")
        .arg(format!("mint:rl:{key}"))
        .cmd("EXPIRE")
        .arg(format!("mint:rl:{key}"))
        .arg(window)
        .arg("NX");
    let (count, _): (i64, i64) = timeout(IO_TIMEOUT, pipe.query_async(&mut conn))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    Ok(count <= max)
}

#[path = "../src/browser_auth.rs"]
mod browser_auth;

#[allow(dead_code)]
/// Only the mix studio asks for this; which sessions are good has its own tests.
async fn browser_session(_: &State, _: &HeaderMap, _: &'static str) -> Result<(), Response> {
    Ok(())
}

/// Where music comes from has its own tests.
mod plugins {
    pub async fn sources(_: &super::State) -> serde_json::Value {
        serde_json::Value::Null
    }
    pub async fn features(_: &super::State, _: Option<uuid::Uuid>, _: bool) -> (serde_json::Value, serde_json::Value, serde_json::Value) { (serde_json::json!([]), serde_json::Value::Null, serde_json::Value::Null) }
}

#[path = "../src/app_auth.rs"]
mod app_auth;

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &str,
    body: &str,
) -> Result<(u16, String, serde_json::Value)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream.write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}", body.len()).as_bytes()).await?;
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(10), stream.read_to_end(&mut bytes)).await??;
    let split = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("missing headers")?;
    let headers = String::from_utf8(bytes[..split].to_vec())?;
    let status = headers
        .split_whitespace()
        .nth(1)
        .context("missing status")?
        .parse()?;
    Ok((
        status,
        headers,
        if bytes.len() == split + 4 { serde_json::Value::Null } else { serde_json::from_slice(&bytes[split + 4..])? },
    ))
}

#[tokio::test]
#[ignore = "requires API_TEST_DATABASE_URL and API_TEST_REDIS_SERVER; creates a disposable database and private Redis"]
async fn browser_auth_real_http_contract() -> Result<()> {
    let raw = std::env::var("API_TEST_DATABASE_URL")?;
    let mut url = url::Url::parse(&raw)?;
    let authority = raw
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && (port.is_empty() || port.bytes().all(|c| c.is_ascii_digit()))
            && url.host_str() == Some("127.0.0.1")
            && url.path() == "/mint_library_test"
            && url.query().is_none()
            && url.fragment().is_none(),
        "test DB URL must target literal loopback and mint_library_test"
    );
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let mut random = [0u8; 16];
    OsRng.fill_bytes(&mut random);
    let nonce = hex::encode(random);
    let dbname = format!("mint_browser_auth_{nonce}");
    sqlx::query(&format!("CREATE DATABASE \"{dbname}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        url.set_path(&dbname);
        let pool = PgPoolOptions::new().max_connections(6).connect(url.as_str()).await?;
        sqlx::raw_sql("CREATE TYPE user_status AS ENUM ('active','pending','disabled','denied'); CREATE TYPE role AS ENUM ('user','admin'); CREATE TABLE users (id uuid PRIMARY KEY,email text NOT NULL,name text NOT NULL,password_hash text NOT NULL,status user_status NOT NULL,role role NOT NULL); CREATE UNIQUE INDEX ON users (lower(email)); CREATE TABLE sessions (id text PRIMARY KEY,user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,expires_at timestamptz NOT NULL,ip text,user_agent text,created_at timestamptz NOT NULL DEFAULT now());").execute(&pool).await?;
        let phc = Argon2::default().hash_password(b"password", &SaltString::encode_b64(b"test-salt-value").map_err(|_| anyhow::anyhow!("salt"))?).map_err(|_| anyhow::anyhow!("hash"))?.to_string();
        for (i, email, status) in [(1,"active@example.com","active"),(2,"pending@example.com","pending"),(3,"disabled@example.com","disabled")] {
            sqlx::query("INSERT INTO users VALUES($1,$2,'Test',$3,$4::user_status,'user')").bind(Uuid::from_u128(i)).bind(email).bind(&phc).bind(status).execute(&pool).await?;
        }
        let redis_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let redis_port = redis_listener.local_addr()?.port();
        drop(redis_listener);
        let mut redis = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?)
            .args(["--bind","127.0.0.1","--port",&redis_port.to_string(),"--save","","--appendonly","no","--daemonize","no"])
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let client = redis::Client::open(format!("redis://127.0.0.1:{redis_port}/"))?;
        let mut conn = timeout(Duration::from_secs(10), async {
            loop {
                if redis.0.try_wait()?.is_some() { anyhow::bail!("private Redis exited"); }
                if let Ok(mut conn) = client.get_multiplexed_async_connection().await {
                    let info: String = redis::cmd("INFO").arg("server").query_async(&mut conn).await?;
                    ensure!(info.lines().any(|line| line.trim() == format!("process_id:{}", redis.0.id())), "Redis port belongs to another process");
                    break Ok::<_, anyhow::Error>(conn);
                }
                sleep(Duration::from_millis(50)).await;
            }
        }).await??;
        let state = State { db: pool.clone(), redis: client, browser_origins: Arc::new(vec!["https://allowed.example".into()]),
            password_slots: Arc::new(Semaphore::new(4)), login_slots: Arc::new(Semaphore::new(32)), dummy_hash: Arc::new(phc) };
        let router = Router::new().route("/api/browser-auth/login", post(browser_auth::login))
            .route("/api/browser-auth/logout", post(browser_auth::logout))
            .route("/api/browser-auth/session", get(browser_auth::session))
            .route("/api/app-auth/login", post(app_auth::login))
            .route(app_auth::STUDIO, get(app_auth::studio).layer(axum::Extension(browser_auth::BrowserAuthPolicy::default())))
            .layer(middleware::from_fn_with_state(state.clone(), app_auth::bearer))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api_port = listener.local_addr()?.port();
        let server = tokio::spawn(async move { axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await });
        let login = "/api/browser-auth/login";
        let logout = "/api/browser-auth/logout";
        let session = "/api/browser-auth/session";
        let headers = "Origin: https://allowed.example\r\nContent-Type: application/json\r\n";
        let body = r#"{"email":"active@example.com","password":"password"}"#;
        ensure!(request(api_port,"POST",login,"Content-Type: application/json\r\n",body).await?.0 == 403);
        ensure!(request(api_port,"POST",login,"Origin: https://allowed.example\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n",body).await?.0 == 403);
        ensure!(request(api_port,"POST",login,"Origin: https://evil.example\r\nContent-Type: application/json\r\n",body).await?.0 == 403);
        ensure!(request(api_port,"POST",login,"Origin: https://allowed.example\r\nContent-Type: application/jsonp\r\n",body).await?.0 == 415);
        ensure!(request(api_port,"POST",login,headers,&" ".repeat(4097)).await?.0 == 413);
        ensure!(request(api_port,"POST",login,headers,r#"{"email":"bad","password":"p"}"#).await?.0 == 400);
        ensure!(request(api_port,"POST",login,headers,r#"{"email":"nobody@example.com","password":"password"}"#).await?.0 == 401);
        ensure!(request(api_port,"POST",login,headers,r#"{"email":"active@example.com","password":"wrong"}"#).await?.0 == 401);
        for (email, status) in [("pending@example.com",403),("disabled@example.com",403)] {
            let body = serde_json::json!({"email":email,"password":"password"}).to_string();
            ensure!(request(api_port,"POST",login,headers,&body).await?.0 == status);
        }
        let response = request(api_port,"POST",login,headers,body).await?;
        ensure!(response.0 == 200 && response.2["user"]["email"] == "active@example.com");
        let set_cookie = response.1.lines().find(|line| line.to_ascii_lowercase().starts_with("set-cookie:")).context("no cookie")?;
        for part in ["HttpOnly","SameSite=Lax","Secure","Path=/","Expires="] { ensure!(set_cookie.contains(part)); }
        let token = set_cookie.split_once("mint_session=").context("no token")?.1.split(';').next().context("bad token")?;
        ensure!(token.len() == 43);
        let row: (String, chrono::DateTime<Utc>) = sqlx::query_as("SELECT id,expires_at FROM sessions").fetch_one(&pool).await?;
        ensure!(row.0 == hash(token) && row.0 != token && (row.1 - Utc::now()).num_hours() >= 719);
        let cookie = format!("Cookie: mint_session={token}\r\n");
        let fresh = request(api_port,"GET",session,&cookie,"").await?;
        ensure!(fresh.0 == 200 && !fresh.1.to_ascii_lowercase().contains("set-cookie"));
        ensure!(sqlx::query_scalar::<_,chrono::DateTime<Utc>>("SELECT expires_at FROM sessions").fetch_one(&pool).await? == row.1, "a fresh session was rewritten");
        sqlx::query("UPDATE sessions SET expires_at=now()+interval '1 hour'").execute(&pool).await?;
        let renewed = request(api_port,"GET",session,&cookie,"").await?;
        let renewed_cookie = renewed.1.lines().find(|line| line.to_ascii_lowercase().starts_with("set-cookie:")).context("renewal sent no cookie")?;
        ensure!(renewed.0 == 200 && renewed_cookie.contains(&format!("mint_session={token};")));
        for part in ["HttpOnly","SameSite=Lax","Secure","Path=/","Expires="] { ensure!(renewed_cookie.contains(part)); }
        let expires: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT expires_at FROM sessions").fetch_one(&pool).await?;
        ensure!((expires - Utc::now()).num_hours() >= 719, "a session in use was not renewed");
        ensure!(request(api_port,"GET",session,"Cookie: mint_session=mn1.foo.bar\r\n","").await?.0 == 401);
        ensure!(request(api_port,"GET",session,&format!("{cookie}Authorization: Bearer mn1.foo.bar\r\n"),"").await?.0 == 400);
        ensure!(request(api_port,"POST",logout,&cookie,"{}").await?.0 == 403);
        ensure!(request(api_port,"POST",logout,&format!("Origin: https://allowed.example\r\n{cookie}"),"{}").await?.0 == 415);
        ensure!(request(api_port,"GET",session,&cookie,"").await?.0 == 200);
        sqlx::query("UPDATE sessions SET expires_at=now()-interval '1 second'").execute(&pool).await?;
        ensure!(request(api_port,"GET",session,&cookie,"").await?.0 == 401);
        ensure!(sqlx::query_scalar::<_,bool>("SELECT expires_at<now() FROM sessions").fetch_one(&pool).await?, "an expired session came back");
        sqlx::query("UPDATE sessions SET expires_at=now()+interval '1 hour'").execute(&pool).await?;
        let logout_headers = format!("{headers}{cookie}");
        let response = request(api_port,"POST",logout,&logout_headers,"{}").await?;
        ensure!(response.0 == 200 && response.1.contains("Max-Age=0"));
        ensure!(request(api_port,"GET",session,&cookie,"").await?.0 == 401);
        ensure!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM sessions").fetch_one(&pool).await? == 0);
        let next_login = request(api_port,"POST",login,headers,body).await?;
        ensure!(next_login.0 == 200);
        let next_set = next_login.1.lines().find(|line| line.to_ascii_lowercase().starts_with("set-cookie:")).context("no cookie")?;
        let next_token = next_set.split_once("mint_session=").context("no token")?.1.split(';').next().context("bad token")?;
        ensure!(token != next_token);
        let next_cookie = format!("Cookie: mint_session={next_token}\r\n");
        ensure!(request(api_port,"POST",logout,&format!("{headers}{next_cookie}"),"{}").await?.0 == 200);
        for _ in 0..7 {
            ensure!(request(api_port,"POST",login,headers,r#"{"email":"limit@example.com","password":"wrong"}"#).await?.0 == 401);
        }
        ensure!(request(api_port,"POST",login,headers,r#"{"email":"limit@example.com","password":"wrong"}"#).await?.0 == 401);
        ensure!(request(api_port,"POST",login,headers,r#"{"email":"limit@example.com","password":"wrong"}"#).await?.0 == 429);
        let ttl: i64 = redis::cmd("TTL").arg("mint:rl:login:email:limit@example.com").query_async(&mut conn).await?;
        ensure!(ttl > 0 && ttl <= 900);
        let mut tx = pool.begin().await?;
        sqlx::query("UPDATE users SET status='disabled' WHERE id=$1").bind(Uuid::from_u128(1)).execute(&mut *tx).await?;
        let pending = tokio::spawn(async move { request(api_port,"POST",login,headers,body).await });
        sleep(Duration::from_millis(500)).await;
        ensure!(!pending.is_finished(), "login did not wait for concurrent disable");
        tx.commit().await?;
        ensure!(pending.await??.0 == 403);
        ensure!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM sessions").fetch_one(&pool).await? == 0);
        for i in 0..4 {
            let spoofed = format!("{headers}X-Forwarded-For: 192.0.2.{}\r\n", i + 1);
            let input = format!(r#"{{"email":"ip{i}@example.com","password":"wrong"}}"#);
            ensure!(request(api_port,"POST",login,&spoofed,&input).await?.0 == 401);
        }
        ensure!(request(api_port,"POST",login,&format!("{headers}X-Forwarded-For: 192.0.2.50\r\n"),r#"{"email":"another@example.com","password":"wrong"}"#).await?.0 == 429);
        let _: () = redis::cmd("DEL").arg("mint:rl:login:ip:127.0.0.1").arg("mint:rl:login:email:active@example.com").query_async(&mut conn).await?;
        sqlx::query("UPDATE users SET status='active' WHERE id=$1").bind(Uuid::from_u128(1)).execute(&pool).await?;
        let app_login = "/api/app-auth/login";
        let json = "Content-Type: application/json\r\n";
        ensure!(request(api_port,"POST",app_login,&format!("Origin: https://evil.example\r\n{json}"),body).await?.0 == 403);
        ensure!(request(api_port,"POST",app_login,&format!("Cookie: mint_session=x\r\n{json}"),body).await?.0 == 400);
        ensure!(request(api_port,"POST",app_login,json,r#"{"email":"active@example.com","password":"wrong"}"#).await?.0 == 401);
        let app = request(api_port,"POST",app_login,json,body).await?;
        ensure!(app.0 == 200 && app.2["user"]["email"] == "active@example.com" && !app.1.to_ascii_lowercase().contains("set-cookie"));
        let app_token = app.2["token"].as_str().context("no app token")?;
        ensure!(app_token.starts_with("ma_") && app_token.len() == 46);
        ensure!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM sessions WHERE id=$1").bind(hash(&app_token[3..])).fetch_one(&pool).await? == 1);
        let bearer = format!("Authorization: Bearer {app_token}\r\n");
        ensure!(request(api_port,"GET",session,&format!("{bearer}Origin: https://evil.example\r\n"),"").await?.0 == 403);
        sqlx::query("UPDATE sessions SET expires_at=now()+interval '1 hour'").execute(&pool).await?;
        let current = request(api_port,"GET",session,&bearer,"").await?;
        ensure!(current.0 == 200 && current.2["user"]["email"] == "active@example.com" && !current.1.to_ascii_lowercase().contains("set-cookie"));
        ensure!(sqlx::query_scalar::<_,bool>("SELECT expires_at>now()+interval '29 days' FROM sessions").fetch_one(&pool).await?, "an app session in use was not renewed");
        ensure!(request(api_port,"GET",session,&format!("{bearer}Cookie: mint_session=x\r\n"),"").await?.0 == 400);
        // The studio's page in the app sends the cookie of its last opening along; the token counts.
        for cookies in ["", "Cookie: mint_session=old\r\n"] {
            let studio = request(api_port,"GET",app_auth::STUDIO,&format!("{bearer}{cookies}"),"").await?;
            ensure!(studio.0 == 303 && studio.1.contains(&format!("mint_session={};", &app_token[3..])), "the studio didn't open with {cookies:?}");
        }
        ensure!(request(api_port,"GET",app_auth::STUDIO,"Cookie: mint_session=\r\n","").await?.0 == 401);
        ensure!(request(api_port,"GET",session,"Authorization: Bearer ma_a;b\r\n","").await?.0 == 400);
        ensure!(request(api_port,"GET",session,"Authorization: Bearer ma_unknown\r\n","").await?.0 == 401);
        let out = request(api_port,"POST",logout,&format!("{bearer}{json}"),"{}").await?;
        ensure!(out.0 == 200 && !out.1.to_ascii_lowercase().contains("set-cookie"));
        ensure!(request(api_port,"GET",session,&bearer,"").await?.0 == 401);
        redis.0.kill()?;
        redis.0.wait()?;
        ensure!(request(api_port,"POST",login,headers,r#"{"email":"failure@example.com","password":"wrong"}"#).await?.0 == 503);
        pool.close().await;
        ensure!(request(api_port,"GET",session,&cookie,"").await?.0 == 503);
        server.abort();
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{dbname}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    result
}
