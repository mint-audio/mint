//! Browser administrator controls for the Spotify app credentials.
use super::spotify_import::SETTINGS;
use super::*;
use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rand::RngCore;
use serde_json::{json, Value};

const BODY_LIMIT: usize = 8192;
const AUTH_MESSAGE: &str = "Approved membership required";
const SETTINGS_ERROR: &str = "Settings unavailable. Apply the latest database migration.";
const CHANGE_ERROR: &str = "Settings change failed. Check database health.";

const INVALID_CREDENTIALS: &str = "Enter the Client ID and Client secret from your Spotify app dashboard.";

struct Change {
    client_id: String,
    client_secret: Option<String>,
}

/// Spotify credentials are alphanumeric.
fn valid_credential(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn parse_change(value: &Value) -> Option<Change> {
    let object = value.as_object()?;
    if !(1..=2).contains(&object.len())
        || object
            .keys()
            .any(|key| key != "clientId" && key != "clientSecret")
    {
        return None;
    }
    let client_id = object.get("clientId")?.as_str()?.trim();
    if !valid_credential(client_id, 16, 128) {
        return None;
    }
    let client_secret = match object.get("clientSecret") {
        None => None,
        Some(value) => {
            let secret = value.as_str()?.trim();
            if !valid_credential(secret, 16, 128) {
                return None;
            }
            Some(secret.to_owned())
        }
    };
    Some(Change {
        client_id: client_id.to_owned(),
        client_secret,
    })
}

pub(super) fn encryption_key() -> Result<[u8; 32], ()> {
    let encoded = std::env::var("ENCRYPTION_KEY").map_err(|_| ())?;
    let decoded = STANDARD.decode(encoded).map_err(|_| ())?;
    decoded.try_into().map_err(|_| ())
}

pub(super) fn encrypt_secret(key: &[u8; 32], secret: &str) -> Result<String, ()> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ())?;
    let mut nonce = [0; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let encrypted = cipher
        .encrypt(Nonce::from_slice(&nonce), secret.as_bytes())
        .map_err(|_| ())?;
    let split = encrypted.len().checked_sub(16).ok_or(())?;
    let (ciphertext, tag) = encrypted.split_at(split);
    Ok(format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(nonce),
        URL_SAFE_NO_PAD.encode(tag),
        URL_SAFE_NO_PAD.encode(ciphertext)
    ))
}

pub(super) fn decrypt_secret(key: &[u8; 32], payload: &str) -> Result<String, ()> {
    let mut parts = payload.split('.');
    let (Some(nonce), Some(tag), Some(ciphertext), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(());
    };
    let nonce = URL_SAFE_NO_PAD.decode(nonce).map_err(|_| ())?;
    let tag = URL_SAFE_NO_PAD.decode(tag).map_err(|_| ())?;
    let ciphertext = URL_SAFE_NO_PAD.decode(ciphertext).map_err(|_| ())?;
    if nonce.len() != 12 || tag.len() != 16 {
        return Err(());
    }
    let mut authenticated_ciphertext = ciphertext;
    authenticated_ciphertext.extend_from_slice(&tag);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ())?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&nonce), authenticated_ciphertext.as_ref())
        .map_err(|_| ())?;
    String::from_utf8(plaintext).map_err(|_| ())
}

fn secret_hint(secret: &str) -> String {
    secret
        .chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

async fn settings_view(state: &State) -> Result<Value, ()> {
    let row = timeout(
        IO_TIMEOUT,
        sqlx::query_as::<_, (String, String)>(&format!(
            "SELECT client_id,client_secret_enc FROM {SETTINGS} WHERE id='global'"
        ))
        .fetch_optional(&state.db),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    // State::connect appends the canonical PUBLIC_URL origin after configured browser origins.
    let public_origin = state.browser_origins.last().ok_or(())?;
    let (client_id, hint, source) = match row {
        Some((client_id, encrypted_secret)) => {
            let hint = encryption_key()
                .ok()
                .and_then(|key| decrypt_secret(&key, &encrypted_secret).ok())
                .map(|secret| secret_hint(&secret));
            (Some(client_id), hint, "admin")
        }
        None => {
            let client_id = std::env::var("SPOTIFY_CLIENT_ID")
                .ok()
                .filter(|value| !value.is_empty());
            let client_secret = std::env::var("SPOTIFY_CLIENT_SECRET")
                .ok()
                .filter(|value| !value.is_empty());
            match (client_id, client_secret) {
                (Some(client_id), Some(client_secret)) => (
                    Some(client_id),
                    Some(secret_hint(&client_secret)),
                    "environment",
                ),
                _ => (None, None, "none"),
            }
        }
    };
    Ok(json!({
        "clientId": client_id,
        "secretHint": hint,
        "source": source,
        "importRedirectUri": format!("{public_origin}/api/oauth/spotify/import/callback"),
        "linkRedirectUri": format!("{public_origin}/api/oauth/spotify/callback"),
    }))
}

async fn admin_session(state: &State, headers: &HeaderMap) -> Result<PlaybackSession, Response> {
    let session = browser_session(state, headers, AUTH_MESSAGE).await?;
    analysis_admin::check_admin(state, &session).await?;
    Ok(session)
}

pub(super) async fn get(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    let session = match admin_session(&state, &headers).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let _ = session;
    match settings_view(&state).await {
        Ok(settings) => Json(json!({ "settings": settings })).into_response(),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, SETTINGS_ERROR),
    }
}

pub(super) async fn delete(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match admin_session(&state, request.headers()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if !browser_auth::origin_allowed(&state, request.headers(), true) {
        return error(
            StatusCode::FORBIDDEN,
            "Cross-origin changes are not allowed",
        );
    }
    if !browser_auth::json_content_type(request.headers()) {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON content required");
    }
    let result = timeout(
        IO_TIMEOUT,
        sqlx::query(&format!("DELETE FROM {SETTINGS} WHERE id='global'")).execute(&state.db),
    )
    .await;
    if !matches!(result, Ok(Ok(_))) {
        return error(StatusCode::SERVICE_UNAVAILABLE, CHANGE_ERROR);
    }
    let _ = session;
    match settings_view(&state).await {
        Ok(settings) => Json(json!({ "settings": settings })).into_response(),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, CHANGE_ERROR),
    }
}

pub(super) async fn post(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match admin_session(&state, request.headers()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if !browser_auth::origin_allowed(&state, request.headers(), true) {
        return error(
            StatusCode::FORBIDDEN,
            "Cross-origin changes are not allowed",
        );
    }
    if !browser_auth::json_content_type(request.headers()) {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON content required");
    }
    let bytes = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
        Ok(Ok(bytes)) => bytes,
        _ => return error(StatusCode::BAD_REQUEST, "Invalid JSON request"),
    };
    let value = match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => value,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid JSON request"),
    };
    let Some(input) = parse_change(&value) else {
        return error(StatusCode::BAD_REQUEST, INVALID_CREDENTIALS);
    };
    match limit(
        &state,
        &format!("spotify-admin:{}", session.user_id),
        20,
        60,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many changes; wait one minute",
            );
        }
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, CHANGE_ERROR),
    }
    if !std::env::var("ENCRYPTION_KEY").is_ok_and(|value| !value.is_empty()) {
        return error(
            StatusCode::BAD_REQUEST,
            "ENCRYPTION_KEY must be set before credentials can be stored.",
        );
    }
    let current = if input.client_secret.is_none() {
        match timeout(
            IO_TIMEOUT,
            sqlx::query_scalar::<_, String>(&format!(
                "SELECT client_secret_enc FROM {SETTINGS} WHERE id='global'"
            ))
            .fetch_optional(&state.db),
        )
        .await
        {
            Ok(Ok(current)) => current,
            _ => return error(StatusCode::SERVICE_UNAVAILABLE, CHANGE_ERROR),
        }
    } else {
        None
    };
    let encrypted_secret = match input.client_secret {
        Some(secret) => match encryption_key().and_then(|key| encrypt_secret(&key, &secret)) {
            Ok(encrypted) => encrypted,
            Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, CHANGE_ERROR),
        },
        None => match current {
            Some(current) => current,
            None => return error(StatusCode::BAD_REQUEST, "Enter the Client secret."),
        },
    };
    let result = timeout(
        IO_TIMEOUT,
        sqlx::query(&format!(
            "INSERT INTO {SETTINGS}(id,client_id,client_secret_enc,updated_by,updated_at)
             VALUES('global',$1,$2,$3,now())
             ON CONFLICT(id) DO UPDATE SET client_id=excluded.client_id,
               client_secret_enc=excluded.client_secret_enc,updated_by=excluded.updated_by,
               updated_at=now()"
        ))
        .bind(&input.client_id)
        .bind(encrypted_secret)
        .bind(session.user_id)
        .execute(&state.db),
    )
    .await;
    if !matches!(result, Ok(Ok(_))) {
        return error(StatusCode::SERVICE_UNAVAILABLE, CHANGE_ERROR);
    }
    match settings_view(&state).await {
        Ok(settings) => Json(json!({ "settings": settings })).into_response(),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, CHANGE_ERROR),
    }
}

#[cfg(test)]
#[path = "spotify_admin_tests.rs"]
mod tests;
