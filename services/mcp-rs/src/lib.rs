//! Remote Model Context Protocol server and the public developer API (`/api/v1`),
//! mounted on Mint's HTTP API.
//!
//! Agents authenticate with a personal access token and act as that member.
//! Each call runs against Mint's own router with a short-lived session, so
//! every permission check of the web app applies unchanged.

mod agent;
mod api;
mod auth;
pub mod help;
mod oauth;
mod rpc;
mod schema;
mod tokens;
mod tools;
mod v1;
mod v1_audio;
mod v1_docs;

use axum::{
    body::Bytes,
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, delete, get},
    Json, Router,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::{future::Future, sync::Arc};
use uuid::Uuid;

pub use api::{segment, Api, ApiError};

pub(crate) struct Context {
    pub api: Router,
    pub db: PgPool,
    /// The public origin, sent as the Origin of in-process calls.
    pub origin: String,
    /// Every origin the API accepts for state-changing browser requests.
    pub origins: Vec<String>,
    pub tools: Vec<tools::Tool>,
    /// Signs ID tokens; read or made on first use.
    pub key: tokio::sync::OnceCell<oauth::Key>,
    /// The assistant, when the launcher names a service for it.
    pub agent: Option<agent::Agent>,
}

/// Add `/mcp` and the access-token routes to a fully built Mint API router.
pub fn mount(api: Router, db: PgPool, origins: Vec<String>) -> Router {
    let origin = origins.last().cloned().unwrap_or_default();
    // Tools reach the help like any other page of Mint.
    let api = api.merge(help::routes(help::Help { db: db.clone(), origins: origins.clone() }));
    let ctx = Arc::new(Context { api: api.clone(), db, origin, origins, tools: tools::catalog(), key: tokio::sync::OnceCell::new(), agent: agent::Agent::from_env() });
    api.merge(
        Router::new()
            .route("/mcp", get(not_allowed).post(post).delete(not_allowed))
            .route("/api/v1", any(v1::handle))
            .route("/api/v1/{*rest}", any(v1::handle))
            .route("/api/mcp/tokens", get(tokens::list).post(tokens::create))
            .route("/api/mcp/tokens/{id}", delete(tokens::revoke))
            .merge(oauth::routes())
            .merge(agent::routes())
            .route("/api/admin/help/draft", axum::routing::post(help::draft))
            .with_state(ctx),
    )
}

/// A member's session for one call. It ends with it, also when the call is cut off before it is over.
struct Session {
    db: PgPool,
    cookie: String,
}

impl Drop for Session {
    fn drop(&mut self) {
        let (db, cookie) = (self.db.clone(), std::mem::take(&mut self.cookie));
        if let (false, Ok(runtime)) = (cookie.is_empty(), tokio::runtime::Handle::try_current()) {
            runtime.spawn(async move { auth::close_session(&db, &cookie).await });
        }
    }
}

/// Run `work` as a member, with a session that exists only for the duration of the call, for this server and for others in
/// Mint that act for a member.
pub async fn as_member<T, F, Fut>(router: Router, db: &PgPool, origin: &str, user: Uuid, work: F) -> Result<T, ApiError>
where
    F: FnOnce(Api) -> Fut,
    Fut: Future<Output = T>,
{
    let cookie = auth::open_session(db, user).await.map_err(|_| ApiError { status: 503, message: "Mint could not start a session.".into() })?;
    let mut session = Session { db: db.clone(), cookie };
    let outcome = work(Api::new(router, origin.to_owned(), &session.cookie)).await;
    auth::close_session(db, &session.cookie).await;
    session.cookie.clear();
    Ok(outcome)
}

fn json_response(status: StatusCode, body: Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().expect("static header"));
    response
}

pub(crate) fn error(status: StatusCode, message: &str) -> Response {
    json_response(status, json!({"error": message}))
}

async fn not_allowed() -> Response {
    let mut response = error(StatusCode::METHOD_NOT_ALLOWED, "This MCP server answers POST requests only.");
    response.headers_mut().insert(header::ALLOW, "POST".parse().expect("static header"));
    response
}

fn unauthorized(ctx: &Context) -> Response {
    let mut response = error(StatusCode::UNAUTHORIZED, "Send a Mint access token as `Authorization: Bearer mnt_…`. Create one under Settings → Apps & API.");
    response.headers_mut().insert(header::WWW_AUTHENTICATE, format!("Bearer realm=\"mint\", resource_metadata=\"{}/.well-known/oauth-protected-resource\"", ctx.origin).parse().unwrap_or(axum::http::HeaderValue::from_static("Bearer")));
    response
}

pub(crate) fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(token.trim())
}

async fn post(State(ctx): State<Arc<Context>>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(token) = bearer(&headers) else { return unauthorized(&ctx) };
    let principal = match auth::authenticate(&ctx.db, token).await {
        Ok(Some(principal)) => principal,
        Ok(None) => return unauthorized(&ctx),
        Err(failure) => {
            eprintln!("mcp: token check failed: {failure}");
            return error(StatusCode::SERVICE_UNAVAILABLE, "Mint could not check the access token.");
        }
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return json_response(StatusCode::BAD_REQUEST, json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}}));
    };
    let (replies, batch) = match &message {
        Value::Array(items) if !items.is_empty() => {
            let mut replies = Vec::new();
            for item in items {
                replies.extend(rpc::handle(&ctx, &principal, item).await);
            }
            (replies, true)
        }
        Value::Object(_) => (rpc::handle(&ctx, &principal, &message).await.into_iter().collect(), false),
        _ => return json_response(StatusCode::BAD_REQUEST, json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "Invalid request"}})),
    };
    match (replies.len(), batch) {
        (0, _) => StatusCode::ACCEPTED.into_response(),
        (_, true) => json_response(StatusCode::OK, Value::Array(replies)),
        _ => json_response(StatusCode::OK, replies.into_iter().next().expect("one reply")),
    }
}
