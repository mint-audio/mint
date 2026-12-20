use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use redis::AsyncCommands;
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use std::io::{BufRead, BufReader};
use std::{
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::TcpStream,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, Message},
    MaybeTlsStream, WebSocketStream,
};

async fn http_request(
    port: u16,
    method: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
) -> Result<(u16, String, serde_json::Value)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let request = format!("{method} /api/realtime/ticket HTTP/1.1\r\nHost: localhost\r\n{}{}Connection: close\r\n\r\n",
        cookie.map(|v| format!("Cookie: {v}\r\n")).unwrap_or_default(),
        origin.map(|v| format!("Origin: {v}\r\n")).unwrap_or_default());
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    timeout(Duration::from_secs(8), stream.read_to_end(&mut response)).await??;
    let response = String::from_utf8(response)?;
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .context("missing HTTP body")?;
    let status = headers
        .split_whitespace()
        .nth(1)
        .context("missing status")?
        .parse()?;
    let json = if body.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_str(body)?
    };
    Ok((status, headers.to_ascii_lowercase(), json))
}

const SECRET: &str = "synthetic-signing-secret-for-testing-only";
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct RedisProcess {
    process: Process,
    socket: std::path::PathBuf,
}
impl Drop for RedisProcess {
    fn drop(&mut self) {
        let _ = self.process.0.kill();
        let _ = self.process.0.wait();
        let _ = std::fs::remove_file(&self.socket);
    }
}
async fn wait_health(port: u16, expected: bool) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(mut http) = TcpStream::connect(("127.0.0.1", port)).await {
                if http
                    .write_all(
                        b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .is_ok()
                {
                    let mut data = Vec::new();
                    if http.read_to_end(&mut data).await.is_ok() {
                        let status = String::from_utf8_lossy(&data);
                        if (expected && status.starts_with("HTTP/1.1 200"))
                            || (!expected && status.starts_with("HTTP/1.1 503"))
                        {
                            break;
                        }
                    }
                }
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("readiness did not transition")?;
    Ok(())
}
fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn ticket(sid: &str, exp: u128, purpose: &str) -> String {
    let body =
        URL_SAFE_NO_PAD.encode(serde_json::json!({"sid":sid,"p":purpose,"exp":exp}).to_string());
    let mut mac = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(body.as_bytes());
    format!(
        "{body}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    )
}
async fn connect(
    port: u16,
    path: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
) -> Result<Socket> {
    let mut req = format!("ws://127.0.0.1:{port}{path}").into_client_request()?;
    if let Some(cookie) = cookie {
        req.headers_mut().insert("cookie", cookie.parse()?);
    }
    if let Some(origin) = origin {
        req.headers_mut().insert("origin", origin.parse()?);
    }
    Ok(connect_async(req).await?.0)
}
async fn receive(ws: &mut Socket) -> Result<serde_json::Value> {
    loop {
        match timeout(Duration::from_secs(3), ws.next())
            .await?
            .context("socket ended")??
        {
            Message::Text(s) => return Ok(serde_json::from_str(&s)?),
            Message::Ping(p) => ws.send(Message::Pong(p)).await?,
            m => anyhow::bail!("unexpected frame: {m:?}"),
        }
    }
}
async fn no_message(ws: &mut Socket) -> Result<()> {
    ensure!(
        timeout(Duration::from_millis(200), ws.next())
            .await
            .is_err(),
        "unexpected event"
    );
    Ok(())
}
async fn closed(ws: &mut Socket, code: u16) -> Result<()> {
    loop {
        match timeout(Duration::from_secs(4), ws.next())
            .await?
            .context("socket ended")??
        {
            Message::Close(Some(frame)) => {
                ensure!(
                    u16::from(frame.code) == code,
                    "unexpected close code: {}",
                    u16::from(frame.code)
                );
                return Ok(());
            }
            Message::Ping(p) => ws.send(Message::Pong(p)).await?,
            _ => {}
        }
    }
}
#[tokio::test]
#[ignore = "requires explicitly supplied disposable PostgreSQL credentials and a task-owned redis-server binary"]
async fn isolated_process_contract() -> Result<()> {
    let mut db_url = url::Url::parse(&std::env::var("REALTIME_TEST_DATABASE_URL")?)?;
    ensure!(matches!(db_url.scheme(), "postgres" | "postgresql") && db_url.host_str() == Some("127.0.0.1") && db_url.path() == "/mint_library_test" && db_url.query().is_none() && db_url.fragment().is_none(), "test database URL must use numeric 127.0.0.1, exact mint_library_test, and no query or fragment");
    let options = db_url
        .as_str()
        .parse::<sqlx::postgres::PgConnectOptions>()?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_realtime_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\""))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        let pool = PgPoolOptions::new().max_connections(2).connect_with(options.database(&db)).await?;
        sqlx::raw_sql("CREATE TABLE users (id uuid PRIMARY KEY, name text NOT NULL, role text NOT NULL, status text NOT NULL); CREATE TABLE sessions (id text PRIMARY KEY, user_id uuid NOT NULL REFERENCES users(id), expires_at timestamptz NOT NULL)").execute(&pool).await?;
        sqlx::query("INSERT INTO users VALUES ('00000000-0000-0000-0000-000000000001','Test User','user','active'), ('00000000-0000-0000-0000-000000000002','Test Admin','admin','active')").execute(&pool).await?;
        let user_sid = hash("synthetic user cookie"); let admin_sid = hash("synthetic admin cookie");
        sqlx::query("INSERT INTO sessions VALUES ($1,'00000000-0000-0000-0000-000000000001',now()+interval '1 hour'), ($2,'00000000-0000-0000-0000-000000000002',now()+interval '1 hour')").bind(&user_sid).bind(&admin_sid).execute(&pool).await?;
        let expired_sid = hash("expired synthetic session");
        sqlx::query("INSERT INTO sessions VALUES ($1,'00000000-0000-0000-0000-000000000001',now()-interval '1 second')").bind(&expired_sid).execute(&pool).await?;
        sqlx::query("INSERT INTO users VALUES ('00000000-0000-0000-0000-000000000003','Inactive','user','disabled')").execute(&pool).await?;
        sqlx::query("INSERT INTO sessions VALUES ($1,'00000000-0000-0000-0000-000000000003',now()+interval '1 hour'), ($2,'00000000-0000-0000-0000-000000000001',now()+interval '1 hour')")
            .bind(hash("inactive cookie")).bind(hash("mn1.synthetic-native")).execute(&pool).await?;

        let socket = std::env::current_dir()?.join(format!("realtime-test-{}-{nonce}.sock", std::process::id()));
        let mut redis_cmd = Command::new(std::env::var("REALTIME_TEST_REDIS_SERVER")?);
        redis_cmd.args(["--port", "0", "--unixsocket"]).arg(&socket).args(["--unixsocketperm", "700", "--save", "", "--appendonly", "no"]).stdout(Stdio::null()).stderr(Stdio::null());
        let redis_process = RedisProcess { process: Process(redis_cmd.spawn()?), socket: socket.clone() };
        let redis_url = format!("redis+unix://{}", socket.display());
        let redis = redis::Client::open(redis_url.as_str())?;
        let mut connection = timeout(Duration::from_secs(5), async { loop { if let Ok(Ok(c)) = timeout(Duration::from_millis(100), redis.get_multiplexed_async_connection()).await { break c; } sleep(Duration::from_millis(50)).await; } }).await.context("test Redis failed to start")?;
        db_url.set_path(&db);
        let mut server = Process(Command::new(env!("CARGO_BIN_EXE_mint-realtime")).env("DATABASE_URL", db_url.as_str()).env("REDIS_URL", &redis_url).env("MINT_SIGNING_SECRET", SECRET).env("REALTIME_RS_LISTEN", "127.0.0.1:0").env("WS_MAX_PER_IP", "3").env("WS_REVALIDATE_SECONDS", "1").env("ALLOWED_ORIGINS", "https://allowed.example").stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
        let mut line = String::new(); BufReader::new(server.0.stdout.take().context("server stdout")?).read_line(&mut line)?;
        let web_port: u16 = line.trim().strip_prefix("realtime listening on ").context("missing server address")?.parse::<std::net::SocketAddr>()?.port();
        wait_health(web_port, true).await?;
        let mut disabled = TcpStream::connect(("127.0.0.1", web_port)).await?;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        disabled.write_all(b"GET /api/realtime/ticket HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await?;
        let mut disabled_response = Vec::new();
        timeout(Duration::from_secs(3), disabled.read_to_end(&mut disabled_response)).await??;
        ensure!(disabled_response.starts_with(b"HTTP/1.1 404"), "standalone ticket endpoint enabled");

        let config = mint_realtime::Config {
            database_url: db_url.to_string(), redis_url: redis_url.clone(), signing_secret: SECRET.into(),
            allowed_origins: Default::default(), max_per_ip: 20, max_connections: 4096,
            revalidate_interval: Duration::from_secs(60), heartbeat_interval: Duration::from_secs(30),
            redis_ca_pem: None, enable_ticket_endpoint: true, app_origins: Default::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let ticket_port = listener.local_addr()?.port();
        let (stop_ticket, stop_rx) = tokio::sync::oneshot::channel();
        let ticket_server = tokio::spawn(mint_realtime::run(listener, config.clone(), async { let _ = stop_rx.await; }));
        for cookie in [None, Some("mint_session=missing"), Some("mint_session=expired%20synthetic%20session"), Some("mint_session=inactive%20cookie"), Some("mint_session=mn1.synthetic-native"), Some("mint_session=%6Dn1.synthetic-native")] {
            let (status, headers, body) = http_request(ticket_port, "GET", cookie, None).await?;
            ensure!(status == 200 && body["ticket"].is_null() && headers.contains("cache-control: no-store, private"), "invalid session response");
        }
        let (status, headers, body) = http_request(ticket_port, "GET", Some("mint_session=synthetic%20user%20cookie"), Some("https://evil.example")).await?;
        ensure!(status == 200 && headers.contains("cache-control: no-store, private") && !headers.contains("access-control-allow-origin"), "ticket response policy");
        let issued = body["ticket"].as_str().context("missing ticket")?;
        let mut issued_ws = connect(web_port, &format!("/ws?ticket={issued}"), None, None).await?;
        ensure!(receive(&mut issued_ws).await?["data"]["user"]["name"] == "Test User", "issued ticket rejected");
        issued_ws.close(None).await?; sleep(Duration::from_millis(100)).await;
        for method in ["POST", "HEAD"] {
            let (status, headers, _) = http_request(ticket_port, method, None, None).await?;
            ensure!(status == 405 && headers.contains("cache-control: no-store, private"), "method response policy");
        }
        let large_cookie = format!("mint_session={}", "x".repeat(8192));
        let (status, headers, _) = http_request(ticket_port, "GET", Some(&large_cookie), None).await?;
        ensure!(status == 400 && headers.contains("cache-control: no-store, private"), "cookie limit");
        let _ = stop_ticket.send(());
        timeout(Duration::from_secs(6), ticket_server).await???;
        ensure!(connect(web_port,"/ws",None,Some("https://evil.example")).await.is_err(), "invalid origin accepted");
        let mut http = TcpStream::connect(("127.0.0.1", web_port)).await?;
        http.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await?;
        let mut response = Vec::new(); timeout(Duration::from_secs(3), http.read_to_end(&mut response)).await??;
        ensure!(String::from_utf8_lossy(&response).contains("{\"clients\":0,\"ok\":true}"));
        let mut slow = TcpStream::connect(("127.0.0.1", web_port)).await?;
        slow.write_all(b"GET /healthz HTTP/1.1\r\nHost:").await?;
        let mut byte = [0u8; 1];
        let end = timeout(Duration::from_secs(7), slow.read(&mut byte)).await?;
        ensure!(matches!(end, Ok(0) | Err(_)), "incomplete headers were not closed");
        let mut too_large = TcpStream::connect(("127.0.0.1", web_port)).await?;
        let request = format!("GET /healthz HTTP/1.1\r\nHost: localhost\r\nX-Large: {}\r\n\r\n", "x".repeat(20_000));
        let _ = too_large.write_all(request.as_bytes()).await;
        let mut result = Vec::new(); let _ = timeout(Duration::from_secs(3), too_large.read_to_end(&mut result)).await?;
        ensure!(!result.starts_with(b"HTTP/1.1 200"), "oversized headers accepted");
        let mut outage_socket = connect(web_port,"/ws",None,None).await?; receive(&mut outage_socket).await?;
        drop(connection); drop(redis_process);
        wait_health(web_port, false).await?; closed(&mut outage_socket,1013).await?;
        ensure!(connect(web_port,"/ws",None,None).await.is_err(), "disconnected gateway accepted upgrade");
        let mut redis_cmd = Command::new(std::env::var("REALTIME_TEST_REDIS_SERVER")?);
        redis_cmd.args(["--port", "0", "--unixsocket"]).arg(&socket).args(["--unixsocketperm", "700", "--save", "", "--appendonly", "no"]).stdout(Stdio::null()).stderr(Stdio::null());
        let _redis = RedisProcess { process: Process(redis_cmd.spawn()?), socket: socket.clone() };
        connection = timeout(Duration::from_secs(5), async { loop { if let Ok(Ok(c)) = timeout(Duration::from_millis(100), redis.get_multiplexed_async_connection()).await { break c; } sleep(Duration::from_millis(50)).await; } }).await?;
        wait_health(web_port, true).await?;
        let mut frame_socket = connect(web_port,"/ws",None,None).await?; receive(&mut frame_socket).await?;
        let large = format!("{{\"type\":\"track\",\"data\":\"{}\"}}", "x".repeat(80_000));
        let _: () = connection.publish("mint:public", large).await?;
        wait_health(web_port, false).await?; closed(&mut frame_socket,1013).await?;
        wait_health(web_port, true).await?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        for invalid in [ticket(&expired_sid, now + 60_000, "ws"), ticket(&admin_sid, now - 1000, "ws"), ticket(&admin_sid, now + 60_000, "wrong"), format!("{}x", ticket(&admin_sid, now + 60_000, "ws"))] {
            let mut s = connect(web_port, &format!("/ws?ticket={invalid}"), None, None).await?;
            ensure!(receive(&mut s).await?["data"]["user"].is_null(), "invalid ticket authenticated"); s.close(None).await?; sleep(Duration::from_millis(100)).await;
        }
        let mut anonymous = connect(web_port,"/ws",None,None).await?;
        ensure!(receive(&mut anonymous).await?["data"]["user"].is_null());
        let mut user = connect(web_port,"/ws",Some("mint_session=synthetic%20user%20cookie"),Some("https://allowed.example")).await?;
        ensure!(receive(&mut user).await?["data"]["user"]["name"] == "Test User");
        let mut privileged = connect(web_port,&format!("/ws?ticket={}",ticket(&admin_sid, now + 60_000, "ws")),None,None).await?;
        ensure!(receive(&mut privileged).await?["data"]["user"]["role"] == "admin");
        ensure!(connect(web_port,"/ws",None,None).await.is_err(), "connection limit not enforced");
        user.send(Message::Text("ping".into())).await?; ensure!(receive(&mut user).await?["type"] == "pong");
        let _: () = connection.publish("mint:admin", r#"{"type":"access-request","data":{"pending":1}}"#).await?;
        ensure!(receive(&mut privileged).await?["type"] == "access-request"); no_message(&mut user).await?; no_message(&mut anonymous).await?;
        let _: () = connection.publish("mint:user:00000000-0000-0000-0000-000000000001", r#"{"type":"sync","data":{}}"#).await?;
        ensure!(receive(&mut user).await?["type"] == "sync"); no_message(&mut anonymous).await?; no_message(&mut privileged).await?;
        let _: () = connection.publish("mint:public", r#"{"type":"worker","data":{}}"#).await?;
        let oversized = format!("{{\"type\":\"track\",\"data\":\"{}\"}}", "x".repeat(65_536));
        let _: () = connection.publish("mint:public", oversized).await?;
        no_message(&mut anonymous).await?;
        let _: () = connection.publish("mint:public", r#"{"type":"track","data":{}}"#).await?;
        ensure!(receive(&mut anonymous).await?["type"] == "track"); ensure!(receive(&mut user).await?["type"] == "track"); ensure!(receive(&mut privileged).await?["type"] == "track");
        sqlx::query("DELETE FROM sessions WHERE id=$1").bind(&user_sid).execute(&pool).await?; closed(&mut user,4401).await?;
        sleep(Duration::from_millis(100)).await;
        let mut oversized_socket = connect(web_port,"/ws",None,None).await?;
        receive(&mut oversized_socket).await?;
        oversized_socket.send(Message::Text("x".repeat(4097).into())).await?;
        let terminated = timeout(Duration::from_secs(3), oversized_socket.next()).await?;
        ensure!(matches!(terminated, None | Some(Err(_)) | Some(Ok(Message::Close(_)))), "oversized frame remained open");
        sqlx::query("UPDATE users SET status='disabled' WHERE id='00000000-0000-0000-0000-000000000002'").execute(&pool).await?; closed(&mut privileged,4401).await?;
        ensure!(Command::new("kill").args(["-TERM", &server.0.id().to_string()]).status()?.success());
        closed(&mut anonymous,1001).await?;
        let status = timeout(Duration::from_secs(6), async { loop { if let Some(status) = server.0.try_wait()? { break Ok::<_, std::io::Error>(status); } sleep(Duration::from_millis(50)).await; } }).await??;
        ensure!(status.success(), "gateway did not exit cleanly");
        sqlx::query("DROP TABLE sessions").execute(&pool).await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let ticket_port = listener.local_addr()?.port();
        let (stop_ticket, stop_rx) = tokio::sync::oneshot::channel();
        let ticket_server = tokio::spawn(mint_realtime::run(listener, config, async { let _ = stop_rx.await; }));
        let (status, headers, body) = http_request(ticket_port, "GET", Some("mint_session=synthetic%20user%20cookie"), None).await?;
        ensure!(status == 503 && headers.contains("cache-control: no-store, private") && body.get("ticket").is_none(), "database failure did not fail closed");
        let _ = stop_ticket.send(());
        timeout(Duration::from_secs(6), ticket_server).await???;
        pool.close().await; Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
}
