//! Experimental Mint-compatible realtime gateway. See README for deployment constraints.
mod bounded_redis;

use anyhow::{bail, Context, Result};
use axum::{
    extract::{
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::TcpListener,
    sync::{broadcast, watch},
    time::{interval, timeout},
};

const MAX_EVENT: usize = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const USER_PREFIX: &str = "mint:user:";
const MAX_TICKET_COOKIES: usize = 8192;

#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub redis_url: String,
    pub signing_secret: String,
    pub allowed_origins: HashSet<String>,
    pub max_per_ip: usize,
    pub max_connections: usize,
    pub revalidate_interval: Duration,
    pub heartbeat_interval: Duration,
    pub redis_ca_pem: Option<Vec<u8>>,
    /// Enable the browser ticket endpoint on this listener. Never enabled by `from_env`.
    pub enable_ticket_endpoint: bool,
    /// Exact app origins (`MINT_API_APP_ORIGINS`) that may fetch a ticket cross-origin and connect.
    pub app_origins: HashSet<String>,
}
/// Exact app origins from `MINT_API_APP_ORIGINS`, empty by default.
pub fn app_origins() -> HashSet<String> {
    std::env::var("MINT_API_APP_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .map(|origin| origin.trim().trim_end_matches('/').to_owned())
        .filter(|origin| !origin.is_empty() && origin != "*" && origin != "null")
        .collect()
}
impl Config {
    pub fn from_env() -> Result<Self> {
        let allowed_origins = std::env::var("ALLOWED_ORIGINS")
            .or_else(|_| std::env::var("PUBLIC_URL"))
            .unwrap_or_else(|_| "http://localhost:3000".into())
            .split(',')
            .map(|s| s.trim().to_owned())
            .collect();
        Ok(Self {
            database_url: std::env::var("DATABASE_URL").context("DATABASE_URL is required")?,
            redis_url: std::env::var("REDIS_URL").context("REDIS_URL is required")?,
            signing_secret: std::env::var("MINT_SIGNING_SECRET")
                .context("MINT_SIGNING_SECRET is required")?,
            allowed_origins,
            max_per_ip: std::env::var("WS_MAX_PER_IP")
                .unwrap_or_else(|_| "20".into())
                .parse()?,
            max_connections: 4096,
            revalidate_interval: Duration::from_secs(
                std::env::var("WS_REVALIDATE_SECONDS")
                    .unwrap_or_else(|_| "60".into())
                    .parse()?,
            ),
            heartbeat_interval: Duration::from_secs(30),
            redis_ca_pem: std::env::var_os("REALTIME_RS_REDIS_CA_FILE")
                .map(std::fs::read)
                .transpose()
                .context("cannot read Redis CA certificate")?,
            enable_ticket_endpoint: false,
            app_origins: app_origins(),
        })
    }
    fn validate(&self) -> Result<()> {
        if self.signing_secret.encode_utf16().count() < 32
            || self.max_per_ip == 0
            || self.max_connections == 0
            || self.revalidate_interval.is_zero()
            || self.heartbeat_interval.is_zero()
        {
            bail!("invalid gateway configuration");
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct User {
    id: String,
    name: String,
    role: String,
}
#[derive(Deserialize)]
struct Ticket {
    sid: String,
    p: String,
    exp: f64,
}
fn ticket_sid(token: &str, secret: &str) -> Option<String> {
    if token.len() > 4096 {
        return None;
    }
    let (body, sig) = token.split_once('.')?;
    let sig = URL_SAFE_NO_PAD.decode(sig).ok()?;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(body.as_bytes());
    mac.verify_slice(&sig).ok()?;
    let ticket: Ticket = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis() as f64;
    if ticket.p != "ws" || ticket.exp < now || ticket.sid.is_empty() || ticket.sid.len() > 256 {
        return None;
    }
    Some(ticket.sid)
}
fn cookie_sid(headers: &HeaderMap) -> Option<String> {
    let cookie = headers.get("cookie")?.to_str().ok()?;
    let value = cookie
        .split(';')
        .filter_map(|p| p.trim().split_once('='))
        .filter(|(k, _)| *k == "mint_session")
        .map(|(_, v)| v.trim())
        .next_back()?;
    let value = percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .ok()?;
    if value.is_empty() {
        return None;
    }
    Some(format!("{:x}", Sha256::digest(value.as_bytes())))
}
// Next's RequestCookies keeps the last successfully decoded value, without trimming it.
fn web_cookie_sid(headers: &HeaderMap) -> Result<Option<String>, ()> {
    let mut total = 0usize;
    let mut value = None;
    for header in headers.get_all(header::COOKIE) {
        total = total.checked_add(header.as_bytes().len()).ok_or(())?;
        if total > MAX_TICKET_COOKIES {
            return Err(());
        }
        let cookie = header.to_str().map_err(|_| ())?;
        for (index, pair) in cookie.split(';').enumerate() {
            let pair = if index == 0 {
                pair
            } else {
                pair.trim_start_matches(' ')
            };
            let (key, raw) = pair.split_once('=').unwrap_or((pair, "true"));
            if key != "mint_session" {
                continue;
            }
            let bytes = raw.as_bytes();
            let mut i = 0;
            let mut valid = true;
            while i < bytes.len() {
                if bytes[i] == b'%' {
                    if i + 2 >= bytes.len()
                        || !bytes[i + 1].is_ascii_hexdigit()
                        || !bytes[i + 2].is_ascii_hexdigit()
                    {
                        valid = false;
                        break;
                    }
                    i += 3;
                } else {
                    i += 1;
                }
            }
            if valid {
                if let Ok(decoded) = percent_encoding::percent_decode_str(raw).decode_utf8() {
                    value = Some(decoded.into_owned());
                }
            }
        }
    }
    Ok(value
        .filter(|value| !value.is_empty() && !value.starts_with("mn1."))
        .map(|value| format!("{:x}", Sha256::digest(value.as_bytes()))))
}
/// Mint's apps have no cookie jar: they send their session as `Bearer ma_<token>`.
fn app_sid(headers: &HeaderMap) -> Option<String> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let token = values.next()?.to_str().ok()?.strip_prefix("Bearer ma_")?;
    let valid = values.next().is_none()
        && (1..=256).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    valid.then(|| format!("{:x}", Sha256::digest(token.as_bytes())))
}
fn sign_ticket(sid: &str, secret: &str) -> Option<String> {
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .checked_add(60_000)?;
    let body = URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&serde_json::json!({"sid": sid, "p": "ws", "exp": exp})).ok()?);
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(body.as_bytes());
    Some(format!(
        "{body}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    ))
}
fn ticket_response(status: StatusCode, body: serde_json::Value) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store, private")],
        axum::Json(body),
    )
        .into_response()
}
async fn browser_ticket(State(state): State<Shared>, headers: HeaderMap) -> Response {
    let sid = match web_cookie_sid(&headers).map(|sid| sid.or_else(|| app_sid(&headers))) {
        Ok(Some(sid)) => sid,
        Ok(None) => return ticket_response(StatusCode::OK, serde_json::json!({"ticket": null})),
        Err(()) => {
            return ticket_response(
                StatusCode::BAD_REQUEST,
                serde_json::json!({"error": "invalid cookie"}),
            )
        }
    };
    match lookup(&state.pool, &sid).await {
        Ok(Some(_)) => match sign_ticket(&sid, &state.config.signing_secret) {
            Some(ticket) => ticket_response(StatusCode::OK, serde_json::json!({"ticket": ticket})),
            None => ticket_response(
                StatusCode::SERVICE_UNAVAILABLE,
                serde_json::json!({"error": "unavailable"}),
            ),
        },
        Ok(None) => ticket_response(StatusCode::OK, serde_json::json!({"ticket": null})),
        Err(_) => ticket_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({"error": "unavailable"}),
        ),
    }
}
/// Lets the exact app origins in `MINT_API_APP_ORIGINS` read a ticket with their bearer token.
async fn app_cors(
    State(state): State<Shared>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .filter(|origin| {
            origin
                .to_str()
                .is_ok_and(|origin| state.config.app_origins.contains(origin))
        })
        .cloned();
    let Some(origin) = origin else {
        return next.run(request).await;
    };
    let mut response = if request.method() == axum::http::Method::OPTIONS {
        (
            StatusCode::NO_CONTENT,
            [
                (header::ACCESS_CONTROL_ALLOW_METHODS, "GET"),
                (header::ACCESS_CONTROL_ALLOW_HEADERS, "authorization"),
                (header::ACCESS_CONTROL_MAX_AGE, "600"),
            ],
        )
            .into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    headers.append(header::VARY, "Origin".parse().unwrap());
    response
}
async fn ticket_method_not_allowed() -> Response {
    let mut response = ticket_response(
        StatusCode::METHOD_NOT_ALLOWED,
        serde_json::json!({"error": "method not allowed"}),
    );
    response
        .headers_mut()
        .insert(header::ALLOW, "GET".parse().unwrap());
    response
}
async fn lookup(pool: &PgPool, sid: &str) -> Result<Option<User>> {
    let row = timeout(IO_TIMEOUT, sqlx::query("SELECT u.id::text AS id, u.name, u.role::text AS role FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=$1 AND s.expires_at > now() AND u.status::text='active' LIMIT 1").bind(sid).fetch_optional(pool)).await??;
    Ok(row.map(|r| User {
        id: r.get("id"),
        name: r.get("name"),
        role: r.get("role"),
    }))
}
#[derive(Clone)]
struct Event {
    channel: String,
    payload: Arc<str>,
}
struct StateData {
    config: Config,
    pool: PgPool,
    redis: redis::Client,
    counts: Mutex<HashMap<String, usize>>,
    events: broadcast::Sender<Event>,
    shutdown: watch::Receiver<bool>,
    ready: watch::Sender<bool>,
}
type Shared = Arc<StateData>;
struct Permit {
    state: Shared,
    ip: String,
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut counts = self.state.counts.lock().unwrap();
        if let Some(n) = counts.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                counts.remove(&self.ip);
            }
        }
    }
}
fn reserve(state: &Shared, ip: String) -> Option<Permit> {
    let mut counts = state.counts.lock().unwrap();
    if counts.values().sum::<usize>() >= state.config.max_connections
        || counts.get(&ip).copied().unwrap_or(0) >= state.config.max_per_ip
    {
        return None;
    }
    *counts.entry(ip.clone()).or_default() += 1;
    Some(Permit {
        state: state.clone(),
        ip,
    })
}
async fn health(State(state): State<Shared>) -> impl IntoResponse {
    let clients: usize = state.counts.lock().unwrap().values().sum();
    let ready = *state.ready.borrow();
    (
        if ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        axum::Json(serde_json::json!({"ok": ready, "clients": clients})),
    )
}
fn origin_allowed(headers: &HeaderMap, allowed: &HashSet<String>) -> bool {
    let Some(origin) = headers.get("origin") else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    if allowed.contains(origin) {
        return true;
    }
    let Some(host) = headers.get("host").and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let Ok(url) = url::Url::parse(origin) else {
        return false;
    };
    let name = match url.host() {
        Some(url::Host::Ipv6(ip)) => format!("[{ip}]"),
        Some(url::Host::Ipv4(ip)) => ip.to_string(),
        Some(url::Host::Domain(name)) => name.to_owned(),
        None => return false,
    };
    let host_of_origin = match url.port() {
        Some(p) => format!("{name}:{p}"),
        None => name,
    };
    host_of_origin == host
}
async fn upgrade(
    State(state): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    ws: WebSocketUpgrade,
) -> Response {
    if !*state.ready.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let browser = origin_allowed(&headers, &state.config.allowed_origins);
    if !browser && !origin_allowed(&headers, &state.config.app_origins) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let ip = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').next().unwrap_or("").trim().to_string())
        .unwrap_or_else(|| peer.ip().to_string());
    let Some(permit) = reserve(&state, ip) else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let ticket = uri.query().and_then(|q| {
        url::form_urlencoded::parse(q.as_bytes())
            .find(|(k, _)| k == "ticket")
            .map(|(_, v)| v.into_owned())
    });
    let sid = ticket
        .as_deref()
        .and_then(|t| ticket_sid(t, &state.config.signing_secret))
        // An app origin must present a ticket; a cookie would be the browser's.
        .or_else(|| browser.then(|| cookie_sid(&headers)).flatten());
    let auth = if let Some(sid) = sid {
        match lookup(&state.pool, &sid).await {
            Ok(Some(user)) => Some((sid, user)),
            _ => None,
        }
    } else {
        None
    };
    ws.max_message_size(4096)
        .max_frame_size(4096)
        .on_upgrade(move |socket| handle_socket(socket, state, permit, auth))
}
fn authorized(event: &Event, user: Option<&User>) -> bool {
    match event.channel.as_str() {
        "mint:public" => true,
        "mint:members" => user.is_some(),
        "mint:admin" => user.is_some_and(|u| u.role == "admin"),
        c => c
            .strip_prefix(USER_PREFIX)
            .is_some_and(|id| !id.is_empty() && user.is_some_and(|u| u.id == id)),
    }
}
async fn send(socket: &mut WebSocket, message: Message) -> bool {
    matches!(timeout(IO_TIMEOUT, socket.send(message)).await, Ok(Ok(())))
}
async fn handle_socket(
    mut socket: WebSocket,
    state: Shared,
    _permit: Permit,
    auth: Option<(String, User)>,
) {
    let mut events = state.events.subscribe();
    let mut shutdown = state.shutdown.clone();
    let mut readiness = state.ready.subscribe();
    if !*readiness.borrow() {
        let _ = send(
            &mut socket,
            Message::Close(Some(CloseFrame {
                code: 1013,
                reason: "realtime unavailable".into(),
            })),
        )
        .await;
        return;
    }
    let hello = serde_json::json!({"type":"hello", "data":{"user": auth.as_ref().map(|(_, u)| u)}})
        .to_string();
    if !send(&mut socket, Message::Text(hello.into())).await {
        return;
    }

    let mut beat = interval(state.config.heartbeat_interval);
    beat.tick().await;
    let mut revalidate = interval(state.config.revalidate_interval);
    revalidate.tick().await;
    let mut alive = true;
    loop {
        tokio::select! {
            changed = readiness.changed() => { if changed.is_err() || !*readiness.borrow() { let (code, reason) = if *shutdown.borrow() { (1001, "server shutting down") } else { (1013, "realtime unavailable") }; let _ = send(&mut socket, Message::Close(Some(CloseFrame { code, reason: reason.into() }))).await; break; } }
            changed = shutdown.changed() => { if changed.is_err() || *shutdown.borrow() { let _ = send(&mut socket, Message::Close(Some(CloseFrame { code: 1001, reason: "server shutting down".into() }))).await; break; } }
            _ = beat.tick() => { if !alive { break; } alive = false; if !send(&mut socket, Message::Ping(Vec::new().into())).await { break; } }
            _ = revalidate.tick(), if auth.is_some() => { let (sid, user) = auth.as_ref().unwrap(); if !matches!(lookup(&state.pool, sid).await, Ok(Some(ref fresh)) if fresh == user) { let _ = send(&mut socket, Message::Close(Some(CloseFrame { code: 4401, reason: "session ended".into() }))).await; break; } }
            event = events.recv() => match event { Ok(event) if authorized(&event, auth.as_ref().map(|(_, u)| u)) => { if !send(&mut socket, Message::Text(event.payload.to_string().into())).await { break; } }, Err(broadcast::error::RecvError::Closed) => break, Err(broadcast::error::RecvError::Lagged(_)) => { let _ = send(&mut socket, Message::Close(Some(CloseFrame { code: 1013, reason: "events missed".into() }))).await; break; }, _ => {} },
            message = socket.recv() => match message { Some(Ok(Message::Pong(_))) => alive = true, Some(Ok(Message::Text(text))) if text == "ping" => { if !send(&mut socket, Message::Text("{\"type\":\"pong\"}".into())).await { break; } }, Some(Ok(Message::Binary(data))) if data.as_ref() == b"ping" => { if !send(&mut socket, Message::Text("{\"type\":\"pong\"}".into())).await { break; } }, Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break, _ => {} }
        }
    }
}
fn valid_event(channel: &str, payload: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
        return false;
    };
    let Some(data) = value.get("data") else {
        return false;
    };
    let Some(kind) = value.get("type").and_then(|v| v.as_str()) else {
        return false;
    };
    match channel {
        // Everybody hears that there are other features now; what one of them says is for members.
        "mint:public" => {
            matches!(kind, "stats" | "track")
                || kind == "feature" && *data == serde_json::json!({"list": true})
        }
        "mint:members" => kind == "feature",
        "mint:admin" => matches!(kind, "access-request" | "worker" | "feature"),
        c if c.starts_with(USER_PREFIX) => {
            matches!(kind, "sync" | "library" | "worker" | "playback" | "feature")
        }
        _ => false,
    }
}
fn handle_push(info: redis::PushInfo, events: &broadcast::Sender<Event>) {
    let offset = match info.kind {
        redis::PushKind::Message => 0,
        redis::PushKind::PMessage => 1,
        _ => return,
    };
    if let (Some(redis::Value::BulkString(channel)), Some(redis::Value::BulkString(payload))) =
        (info.data.get(offset), info.data.get(offset + 1))
    {
        if channel.len() > 256 || payload.len() > MAX_EVENT {
            return;
        }
        if let (Ok(channel), Ok(text)) =
            (std::str::from_utf8(channel), std::str::from_utf8(payload))
        {
            if valid_event(channel, text) {
                let _ = events.send(Event {
                    channel: channel.to_owned(),
                    payload: Arc::from(text),
                });
            }
        }
    }
}
async fn subscription(state: Shared) {
    loop {
        state.ready.send_replace(false);
        let (disconnected, mut disconnect_rx) = watch::channel(false);
        let events = state.events.clone();
        let ready = state.ready.clone();
        let active = Arc::new(Mutex::new(true));
        let callback_active = active.clone();
        let config = redis::AsyncConnectionConfig::new().set_push_sender(
            move |info: redis::PushInfo| -> Result<(), ()> {
                if matches!(info.kind, redis::PushKind::Disconnection) {
                    let mut active = callback_active.lock().unwrap();
                    *active = false;
                    ready.send_replace(false);
                    let _ = disconnected.send(true);
                } else {
                    handle_push(info, &events);
                }
                Ok(())
            },
        );
        if let Ok(Ok(mut connection)) = timeout(
            IO_TIMEOUT,
            bounded_redis::connect(
                &state.redis,
                redis::ProtocolVersion::RESP3,
                state.config.redis_ca_pem.as_deref(),
                config,
            ),
        )
        .await
        {
            let subscribed = timeout(IO_TIMEOUT, async {
                connection
                    .conn
                    .subscribe(&["mint:public", "mint:members", "mint:admin"])
                    .await?;
                connection.conn.psubscribe("mint:user:*").await?;
                redis::cmd("PING")
                    .query_async::<String>(&mut connection.conn)
                    .await
            })
            .await;
            let started = {
                let active = active.lock().unwrap();
                if matches!(subscribed, Ok(Ok(_))) && *active {
                    state.ready.send_replace(true);
                    true
                } else {
                    false
                }
            };
            if started {
                let mut ping = interval(Duration::from_secs(5));
                ping.tick().await;
                loop {
                    tokio::select! {
                        _ = disconnect_rx.changed() => break,
                        _ = ping.tick() => {
                            if !matches!(timeout(IO_TIMEOUT, redis::cmd("PING").query_async::<String>(&mut connection.conn)).await, Ok(Ok(_))) { break; }
                        }
                    }
                }
            }
        }
        state.ready.send_replace(false);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
struct AbortTask(tokio::task::JoinHandle<()>);
impl Drop for AbortTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}
/// Serve until `shutdown` resolves; the listener and all background tasks are owned by this invocation.
pub async fn run<F>(listener: TcpListener, config: Config, shutdown: F) -> Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    config.validate()?;
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(IO_TIMEOUT)
        .connect_lazy(&config.database_url)?;
    let redis = redis::Client::open(config.redis_url.as_str())?;
    let (events, _) = broadcast::channel(64);
    let (stop, stop_rx) = watch::channel(false);
    let (ready, _) = watch::channel(false);
    let state = Arc::new(StateData {
        config,
        pool,
        redis,
        counts: Mutex::new(HashMap::new()),
        events,
        shutdown: stop_rx,
        ready,
    });
    let _sub = AbortTask(tokio::spawn(subscription(state.clone())));
    let mut router = Router::new()
        .route("/healthz", get(health))
        .route("/ws", get(upgrade));
    if state.config.enable_ticket_endpoint {
        router = router.route(
            "/api/realtime/ticket",
            get(browser_ticket)
                .head(ticket_method_not_allowed)
                .fallback(ticket_method_not_allowed)
                .layer(axum::middleware::from_fn_with_state(state.clone(), app_cors)),
        );
    }
    let router = router.with_state(state.clone());
    let server = serve_http(listener, router, stop.subscribe());
    tokio::pin!(server);
    tokio::pin!(shutdown);
    let result = tokio::select! {
        result = &mut server => result,
        _ = &mut shutdown => {
            let _ = stop.send(true);
            state.ready.send_replace(false);
            let deadline = tokio::time::Instant::now() + IO_TIMEOUT;
            let result = tokio::time::timeout_at(deadline, &mut server).await.unwrap_or(Ok(()));
            while !state.counts.lock().unwrap().is_empty() && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            result
        }
    };
    state.ready.send_replace(false);
    result?;
    Ok(())
}

async fn serve_http(
    listener: TcpListener,
    router: Router,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    use hyper::server::conn::http1;
    use hyper_util::{
        rt::{TokioIo, TokioTimer},
        service::TowerToHyperService,
    };
    let permits = Arc::new(tokio::sync::Semaphore::new(1024));
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {},
            accepted = listener.accept() => {
                let (stream, peer) = accepted?;
                let Ok(permit) = permits.clone().try_acquire_owned() else { continue; };
                let service = TowerToHyperService::new(router.clone().layer(axum::Extension(ConnectInfo(peer))));
                tasks.spawn(async move {
                    let _permit = permit;
                    let mut builder = http1::Builder::new();
                    builder.timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(5)).max_buf_size(16 * 1024).max_headers(64).keep_alive(false);
                    let _ = builder.serve_connection(TokioIo::new(stream), service).with_upgrades().await;
                });
            }
        }
    }
    tasks.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn signed(body: &str, secret: &str) -> String {
        let body = URL_SAFE_NO_PAD.encode(body);
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body.as_bytes());
        format!(
            "{body}.{}",
            URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
        )
    }
    #[test]
    fn reads_only_one_well_formed_app_token() {
        let headers = |values: &[&str]| {
            let mut map = HeaderMap::new();
            for value in values {
                map.append(header::AUTHORIZATION, value.parse().unwrap());
            }
            map
        };
        assert_eq!(
            app_sid(&headers(&["Bearer ma_abc"])),
            Some(format!("{:x}", Sha256::digest(b"abc")))
        );
        for bad in [
            &[][..],
            &["Bearer ma_"],
            &["Bearer mw_abc"],
            &["Bearer ma_a b"],
            &["Bearer ma_abc", "Bearer ma_abc"],
        ] {
            assert_eq!(app_sid(&headers(bad)), None);
        }
    }
    #[test]
    fn verifies_tickets_and_purpose() {
        let secret = "synthetic-secret";
        let valid = signed(r#"{"sid":"abc","p":"ws","exp":9999999999999}"#, secret);
        assert_eq!(ticket_sid(&valid, secret).as_deref(), Some("abc"));
        assert_eq!(ticket_sid(&valid, "different"), None);
        assert_eq!(
            ticket_sid(
                &signed(r#"{"sid":"abc","p":"other","exp":9999999999999}"#, secret),
                secret
            ),
            None
        );
        assert_eq!(
            ticket_sid(&signed(r#"{"sid":"abc","p":"ws","exp":1}"#, secret), secret),
            None
        );
    }
    #[test]
    fn browser_cookie_matches_next_decoding_and_rejects_native() {
        let sid = |cookie: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::COOKIE, cookie.parse().unwrap());
            web_cookie_sid(&headers).unwrap()
        };
        let hash = |s: &str| Some(format!("{:x}", Sha256::digest(s.as_bytes())));
        assert_eq!(sid("mint_session=hello%20world"), hash("hello world"));
        assert_eq!(sid("mint_session=a+b"), hash("a+b"));
        assert_eq!(sid("mint_session=first; mint_session=%ZZ"), hash("first"));
        assert_eq!(sid("mint_session=%FF; mint_session=last"), hash("last"));
        assert_eq!(sid("mint_session=first; mint_session="), None);
        assert_eq!(sid("mint_session=%6Dn1.secret"), None);
        assert_eq!(sid("mint_session"), hash("true"));
        assert_eq!(sid("mint_session=value%20"), hash("value "));
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("mint_session={}", "x".repeat(MAX_TICKET_COOKIES))
                .parse()
                .unwrap(),
        );
        assert!(web_cookie_sid(&headers).is_err());
    }

    #[test]
    #[ignore = "requires REALTIME_TEST_NODE pointing to a Node executable"]
    fn node_signing_interoperability() {
        use std::process::Command;
        let node = std::env::var("REALTIME_TEST_NODE").expect("REALTIME_TEST_NODE");
        let secret = "synthetic-signing-secret-for-testing-only";
        let sid = format!("{:x}", Sha256::digest(b"synthetic cookie"));
        let token = sign_ticket(&sid, secret).unwrap();
        let script = r#"
const {pathToFileURL} = require('node:url');
const [file, sid, token] = process.argv.slice(1);
import(pathToFileURL(file).href).then(({verifyToken, signToken}) => {
  const data = verifyToken('ws', token), now = Date.now();
  if (!data || data.sid !== sid || data.exp < now || data.exp > now + 60000 ||
      verifyToken('other', token) !== null) process.exit(2);
  process.stdout.write(signToken('ws', {sid}, 60000));
}).catch(() => process.exit(3));
"#;
        let crypto =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/node-ticket.mts");
        let output = Command::new(node)
            .args(["--experimental-strip-types", "-e", script])
            .arg(crypto)
            .args([&sid, &token])
            .env("MINT_SIGNING_SECRET", secret)
            .output()
            .unwrap();
        assert!(output.status.success());
        let node_token = String::from_utf8(output.stdout).unwrap();
        assert_eq!(ticket_sid(&node_token, secret), Some(sid));
    }
    #[test]
    fn same_host_ipv6() {
        let mut headers = HeaderMap::new();
        headers.insert("host", "[::1]:3000".parse().unwrap());
        headers.insert("origin", "http://[::1]:3000".parse().unwrap());
        assert!(origin_allowed(&headers, &HashSet::new()));
        headers.insert("origin", "http://[::2]:3000".parse().unwrap());
        assert!(!origin_allowed(&headers, &HashSet::new()));
    }
    #[test]
    fn rejects_wrong_channel_and_event_type() {
        assert!(!valid_event(
            "mint:public",
            r#"{"type":"worker","data":{}}"#
        ));
        assert!(!valid_event("mint:admin", "not json"));
        assert!(valid_event("mint:user:abc", r#"{"type":"sync","data":{}}"#));
        let changed = r#"{"type":"feature","data":{"id":"garden","changed":["home"]}}"#;
        assert!(valid_event("mint:user:abc", changed));
        assert!(valid_event("mint:members", changed) && valid_event("mint:admin", changed));
        assert!(!valid_event("mint:public", changed) && !valid_event("mint:members", r#"{"type":"sync","data":{}}"#));
        assert!(!authorized(&Event { channel: "mint:members".into(), payload: Arc::from(changed) }, None));
        assert!(valid_event("mint:public", r#"{"type":"feature","data":{"list":true}}"#));
        for other in [r#"{"list":false}"#, r#"{"list":true,"id":"garden"}"#, "{}"] {
            assert!(!valid_event("mint:public", &format!(r#"{{"type":"feature","data":{other}}}"#)), "{other}");
        }
        let event = Event {
            channel: "mint:user:".into(),
            payload: Arc::from("{}"),
        };
        assert!(!authorized(&event, None));
    }
}
