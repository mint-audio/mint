//! Personal access tokens and the short-lived member sessions behind each call.

use crate::oauth;
use rand::RngCore;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub const TOKEN_PREFIX: &str = "mnt_";
/// User agent stamped on sessions created for tool calls; they can never manage tokens.
pub const SESSION_AGENT: &str = "mint-mcp";
const SESSION_MINUTES: i32 = 10;

#[derive(Clone)]
pub struct Principal {
    pub user_id: Uuid,
    pub name: String,
    pub email: String,
    pub role: String,
    pub read_only: bool,
}

pub fn sha256_hex(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

pub fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buffer);
    hex::encode(buffer)
}

/// A new token and the hint that identifies it in lists.
pub fn generate_token() -> (String, String) {
    let token = format!("{TOKEN_PREFIX}{}", random_hex(32));
    let hint = token[token.len() - 4..].to_owned();
    (token, hint)
}

/// Another app acting for a member: only their music, only as far as they agreed, and never as an administrator.
fn from_app(access: oauth::Access) -> Option<Principal> {
    let has = |scope: &str| access.scopes.iter().any(|given| given == scope);
    has(oauth::READ).then(|| Principal {
        read_only: !has(oauth::WRITE),
        email: if has("email") { access.email.clone() } else { String::new() },
        user_id: access.user_id,
        name: access.name.clone(),
        role: "user".into(),
    })
}

pub async fn authenticate(db: &PgPool, token: &str) -> Result<Option<Principal>, sqlx::Error> {
    if token.starts_with(oauth::ACCESS_PREFIX) && token.len() < 200 {
        return Ok(oauth::access(db, token).await?.and_then(from_app));
    }
    if !token.starts_with(TOKEN_PREFIX) || token.len() > 200 {
        return Ok(None);
    }
    let row = sqlx::query(
        "SELECT t.id, t.user_id, t.read_only, u.name, u.email, u.role::text AS role \
         FROM mcp_tokens t JOIN users u ON u.id = t.user_id \
         WHERE t.token_hash = $1 AND t.revoked_at IS NULL AND u.status = 'active'",
    )
    .bind(sha256_hex(token))
    .fetch_optional(db)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let id: Uuid = row.try_get("id")?;
    sqlx::query("UPDATE mcp_tokens SET last_used_at = now() WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')")
        .bind(id)
        .execute(db)
        .await?;
    Ok(Some(Principal {
        user_id: row.try_get("user_id")?,
        name: row.try_get("name")?,
        email: row.try_get("email")?,
        role: row.try_get("role")?,
        read_only: row.try_get("read_only")?,
    }))
}

/// Create a member session for one call. Returns the cookie value to send.
pub async fn open_session(db: &PgPool, user_id: Uuid) -> Result<String, sqlx::Error> {
    open_session_for(db, user_id, SESSION_MINUTES).await
}

/// Like [`open_session`], for calls that outlive the usual ten minutes, such as file downloads.
pub async fn open_session_for(db: &PgPool, user_id: Uuid, minutes: i32) -> Result<String, sqlx::Error> {
    sqlx::query("DELETE FROM sessions WHERE user_agent = $1 AND expires_at < now()")
        .bind(SESSION_AGENT)
        .execute(db)
        .await?;
    let cookie = random_hex(24);
    sqlx::query("INSERT INTO sessions(id, user_id, expires_at, ip, user_agent) VALUES ($1, $2, now() + make_interval(mins => $3), 'mcp', $4)")
        .bind(sha256_hex(&cookie))
        .bind(user_id)
        .bind(minutes)
        .bind(SESSION_AGENT)
        .execute(db)
        .await?;
    Ok(cookie)
}

pub async fn close_session(db: &PgPool, cookie: &str) {
    let _ = sqlx::query("DELETE FROM sessions WHERE id = $1").bind(sha256_hex(cookie)).execute(db).await;
}
