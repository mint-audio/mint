//! Passwords for other music apps (see `subsonic.rs`), one per app.
//!
//! An app's password is kept encrypted rather than hashed, because most Subsonic apps send
//! `md5(password + salt)`. It opens nothing but `/rest`.
use super::music_state_routes::{body, browser_authorize, checked, empty_body, private};
use super::subsonic::Fail;
use super::*;
use md5::Md5;
use serde_json::{json, Value};

const MAX_APPS: usize = 10;

/// Present when the launcher turned other apps on; the key passwords are kept with.
pub(super) fn key() -> Option<[u8; 32]> {
    let on = std::env::var("MINT_SUBSONIC").is_ok_and(|value| value == "true");
    on.then(|| spotify_admin::encryption_key().ok()).flatten()
}

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route("/api/music/other-apps", get(apps).post(apps))
        .route("/api/music/other-apps/{id}", axum::routing::delete(remove))
}

async fn apps(AxumState(state): AxumState<State>, request: Request) -> Response {
    private(match manage(&state, None, request, key()).await {
        Ok(answer) => Json(answer).into_response(),
        Err(response) => response,
    })
}

async fn remove(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    private(match manage(&state, Some(id), request, key()).await {
        Ok(answer) => Json(answer).into_response(),
        Err(response) => response,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewApp {
    name: String,
}

/// Lists a member's apps after adding one (POST) or removing one (DELETE). A new password is only
/// ever in the answer that made it.
async fn manage(state: &State, id: Option<String>, request: Request, key: Option<[u8; 32]>) -> Result<Value, Response> {
    let session = browser_authorize(state, request.headers(), request.method()).await?;
    let user = session.user_id;
    let mut password = None;
    if *request.method() == Method::POST {
        let NewApp { name } = body(state, &session, request).await?;
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
            return Err(error(StatusCode::BAD_REQUEST, "Name the app in up to 60 characters."));
        }
        let key = key.ok_or_else(|| error(StatusCode::NOT_FOUND, "Other music apps are turned off on this server."))?;
        let fresh = browser_accounts::temporary_password().map_err(|()| unavailable())?;
        let secret = spotify_admin::encrypt_secret(&key, &fresh).map_err(|()| unavailable())?;
        guarded_playback_mutation(
            state,
            &session,
            IO_TIMEOUT,
            Some("4s"),
            move |tx| Box::pin(add(tx, user, name, secret)),
            |_| unavailable(),
        )
        .await?
        .then_some(())
        .ok_or_else(|| error(StatusCode::CONFLICT, "Remove an app before adding another."))?;
        password = Some(fresh);
    } else {
        empty_body(state, &session, request).await?;
    }
    if let Some(id) = id {
        checked(state, &session, async {
            sqlx::query("DELETE FROM sessions s USING subsonic_apps a WHERE a.session_id=s.id AND s.id=$1 AND s.user_id=$2")
                .bind(id).bind(user).execute(&state.db).await.map_err(|_| unavailable())
        })
        .await?;
    }
    if key.is_none() {
        return Ok(json!({"enabled": false, "username": "", "apps": [], "password": null}));
    }
    checked(state, &session, async {
        let username: String = sqlx::query_scalar("SELECT email FROM users WHERE id=$1")
            .bind(user).fetch_one(&state.db).await.map_err(|_| unavailable())?;
        let rows = sqlx::query("SELECT a.session_id,a.name,a.last_used_at FROM subsonic_apps a JOIN sessions s ON s.id=a.session_id WHERE s.user_id=$1 ORDER BY s.created_at DESC,s.id")
            .bind(user).fetch_all(&state.db).await.map_err(|_| unavailable())?;
        let apps: Vec<Value> = rows.iter().map(|row| json!({
            "id": row.get::<String, _>("session_id"),
            "name": row.get::<String, _>("name"),
            "lastUsedAt": row.get::<Option<DateTime<Utc>>, _>("last_used_at").map(browser_utilities::timestamp),
        })).collect();
        Ok(json!({"enabled": true, "username": username, "apps": apps, "password": password}))
    })
    .await
}

/// False when the member already has enough apps.
async fn add(tx: &mut sqlx::Transaction<'static, sqlx::Postgres>, user: Uuid, name: String, secret: String) -> Result<bool, sqlx::Error> {
    // Two at once must not both fit in the last place.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('subsonic:' || $1::text,0))")
        .bind(user).execute(&mut **tx).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM subsonic_apps a JOIN sessions s ON s.id=a.session_id WHERE s.user_id=$1")
        .bind(user).fetch_one(&mut **tx).await?;
    if count >= MAX_APPS as i64 {
        return Ok(false);
    }
    // A cookie is looked up by its SHA-256, which never has this shape.
    let id: String = sqlx::query_scalar("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES(gen_random_uuid()::text,$1,now()+interval '100 years','subsonic') RETURNING id")
        .bind(user).fetch_one(&mut **tx).await?;
    sqlx::query("INSERT INTO subsonic_apps(session_id,name,password_enc) VALUES($1,$2,$3)")
        .bind(id).bind(name).bind(secret).execute(&mut **tx).await?;
    Ok(true)
}

/// The member an app signed in as.
pub(super) struct Member {
    pub(super) session: PlaybackSession,
    pub(super) email: String,
}

/// Checks `u` with `p` (plain or `enc:` hex) or with `t` and `s`, as each request carries them.
pub(super) async fn sign_in(db: &PgPool, key: &[u8; 32], get: impl Fn(&str) -> Option<String>) -> Result<Member, Fail> {
    let user = get("u").ok_or(Fail::Missing)?;
    let offered = match (get("p"), get("t"), get("s")) {
        (Some(password), None, None) => Offered::Password(match password.strip_prefix("enc:") {
            Some(coded) => hex::decode(coded).ok().and_then(|bytes| String::from_utf8(bytes).ok()).ok_or(Fail::Password)?,
            None => password,
        }),
        (None, Some(token), Some(salt)) => Offered::Token(token.to_ascii_lowercase(), salt),
        _ => return Err(Fail::Missing),
    };
    if user.contains('\0') {
        return Err(Fail::Password);
    }
    let rows = sqlx::query("SELECT s.id,s.user_id,u.email,a.password_enc FROM subsonic_apps a JOIN sessions s ON s.id=a.session_id JOIN users u ON u.id=s.user_id WHERE lower(u.email)=lower($1) AND u.status='active' AND s.expires_at>now()")
        .bind(user.trim()).fetch_all(db).await?;
    let row = rows
        .iter()
        .find(|row| {
            spotify_admin::decrypt_secret(key, row.get("password_enc")).is_ok_and(|password| offered.matches(&password))
        })
        .ok_or(Fail::Password)?;
    let id: String = row.get("id");
    sqlx::query("UPDATE subsonic_apps SET last_used_at=now() WHERE session_id=$1 AND (last_used_at IS NULL OR last_used_at<now()-interval '10 minutes')")
        .bind(&id).execute(db).await?;
    Ok(Member { session: PlaybackSession { user_id: row.get("user_id"), hash: id }, email: row.get("email") })
}

enum Offered {
    Password(String),
    Token(String, String),
}

impl Offered {
    fn matches(&self, password: &str) -> bool {
        match self {
            // Hashed, so how long the comparison takes says nothing about the password.
            Self::Password(offered) => hash(offered) == hash(password),
            Self::Token(token, salt) => *token == hex::encode(Md5::digest(format!("{password}{salt}"))),
        }
    }
}

#[cfg(test)]
pub(super) async fn manage_for_test(state: &State, id: Option<&str>, request: Request, key: Option<[u8; 32]>) -> Result<Value, u16> {
    manage(state, id.map(str::to_owned), request, key).await.map_err(|response| response.status().as_u16())
}
