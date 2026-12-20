//! Access-token management for signed-in members (cookie session, same-origin).

use crate::{
    auth::{self, SESSION_AGENT},
    error, json_response, Context,
};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    Json,
};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use std::sync::Arc;
use uuid::Uuid;

const MAX_ACTIVE: i64 = 20;

fn session_cookie(headers: &HeaderMap) -> Option<String> {
    let mut found = None;
    for header in headers.get_all(header::COOKIE) {
        for pair in header.to_str().ok()?.split(';') {
            if let Some(("mint_session", value)) = pair.trim().split_once('=') {
                if found.is_some() || value.is_empty() || value.len() > 4096 {
                    return None;
                }
                found = Some(percent_decode_str(value).decode_utf8().ok()?.into_owned());
            }
        }
    }
    found
}

/// The member behind a browser session. Sessions created for tool calls never qualify.
pub(crate) async fn member(ctx: &Context, headers: &HeaderMap) -> Result<Uuid, Response> {
    let denied = || error(StatusCode::UNAUTHORIZED, "Sign in to continue.");
    let cookie = session_cookie(headers).ok_or_else(denied)?;
    let row = sqlx::query(
        "SELECT s.user_id FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.id = $1 AND s.expires_at > now() AND u.status = 'active' AND s.user_agent IS DISTINCT FROM $2",
    )
    .bind(auth::sha256_hex(&cookie))
    .bind(SESSION_AGENT)
    .fetch_optional(&ctx.db)
    .await
    .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "Mint could not load access tokens."))?;
    row.map(|row| row.get("user_id")).ok_or_else(denied)
}

pub(crate) fn same_origin(ctx: &Context, headers: &HeaderMap) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    match (origins.next().and_then(|value| value.to_str().ok()), origins.next()) {
        (Some(origin), None) => ctx.origins.iter().any(|allowed| allowed == origin),
        _ => false,
    }
}

fn unavailable() -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, "Mint could not update access tokens.")
}

pub async fn list(State(ctx): State<Arc<Context>>, headers: HeaderMap) -> Response {
    let user = match member(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let rows = sqlx::query(
        "SELECT id, name, hint, read_only, created_at, last_used_at FROM mcp_tokens \
         WHERE user_id = $1 AND revoked_at IS NULL ORDER BY created_at DESC",
    )
    .bind(user)
    .fetch_all(&ctx.db)
    .await;
    let Ok(rows) = rows else { return unavailable() };
    let tokens: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "id": row.get::<Uuid, _>("id"),
                "name": row.get::<String, _>("name"),
                "hint": row.get::<String, _>("hint"),
                "readOnly": row.get::<bool, _>("read_only"),
                "createdAt": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
                "lastUsedAt": row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_used_at"),
            })
        })
        .collect();
    json_response(StatusCode::OK, json!({"tokens": tokens}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NewToken {
    name: String,
    #[serde(default)]
    read_only: bool,
}

pub async fn create(State(ctx): State<Arc<Context>>, headers: HeaderMap, Json(body): Json<NewToken>) -> Response {
    if !same_origin(&ctx, &headers) {
        return error(StatusCode::FORBIDDEN, "Request origin not allowed.");
    }
    let user = match member(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return error(StatusCode::BAD_REQUEST, "Give the token a name of up to 60 characters.");
    }
    let active: Result<i64, _> = sqlx::query_scalar("SELECT count(*) FROM mcp_tokens WHERE user_id = $1 AND revoked_at IS NULL")
        .bind(user)
        .fetch_one(&ctx.db)
        .await;
    match active {
        Ok(count) if count >= MAX_ACTIVE => return error(StatusCode::CONFLICT, "Revoke an access token before creating another."),
        Ok(_) => {}
        Err(_) => return unavailable(),
    }
    let (token, hint) = auth::generate_token();
    let inserted = sqlx::query(
        "INSERT INTO mcp_tokens(user_id, name, token_hash, hint, read_only) VALUES ($1, $2, $3, $4, $5) RETURNING id, created_at",
    )
    .bind(user)
    .bind(name)
    .bind(auth::sha256_hex(&token))
    .bind(&hint)
    .bind(body.read_only)
    .fetch_one(&ctx.db)
    .await;
    match inserted {
        Ok(row) => json_response(
            StatusCode::CREATED,
            json!({"id": row.get::<Uuid, _>("id"), "name": name, "hint": hint, "readOnly": body.read_only, "createdAt": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"), "token": token}),
        ),
        Err(_) => unavailable(),
    }
}

pub async fn revoke(State(ctx): State<Arc<Context>>, headers: HeaderMap, Path(id): Path<Uuid>) -> Response {
    if !same_origin(&ctx, &headers) {
        return error(StatusCode::FORBIDDEN, "Request origin not allowed.");
    }
    let user = match member(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    match sqlx::query("UPDATE mcp_tokens SET revoked_at = now() WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL")
        .bind(id)
        .bind(user)
        .execute(&ctx.db)
        .await
    {
        Ok(done) if done.rows_affected() == 1 => json_response(StatusCode::OK, json!({"ok": true})),
        Ok(_) => error(StatusCode::NOT_FOUND, "Access token not found."),
        Err(_) => unavailable(),
    }
}
