//! `GET /api/v1/tracks/{id}/audio`: the audio file of a song in the member's library,
//! for DJ software and other apps that load files rather than call JSON endpoints.

use crate::{auth, v1::fail, Context};
use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::Value;
use sqlx::PgPool;
use std::net::SocketAddr;
use tower::ServiceExt;
use uuid::Uuid;

pub const PATH: &str = "/tracks/{id}/audio";
const FORMATS: &[&str] = &["mp3", "mp3-small", "opus", "opus-standard"];
/// A slow download may outlast the ten minutes of an ordinary call.
const SESSION_MINUTES: i32 = 180;
/// Request headers that make seeking and caching work.
const FORWARDED: &[HeaderName] = &[header::RANGE, header::IF_RANGE, header::IF_NONE_MATCH, header::IF_MODIFIED_SINCE];
const FILENAME: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.');

/// Ends the member session once the download finishes or the client goes away.
struct Hold {
    db: PgPool,
    cookie: String,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let (db, cookie) = (self.db.clone(), std::mem::take(&mut self.cookie));
        tokio::spawn(async move { auth::close_session(&db, &cookie).await });
    }
}

fn extension(content_type: &str) -> &'static str {
    match content_type.split(';').next().unwrap_or("").trim() {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/mp4" | "audio/x-m4a" | "audio/aac" => "m4a",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/aiff" | "audio/x-aiff" => "aiff",
        "audio/webm" => "webm",
        _ => "bin",
    }
}

fn clean(text: &str) -> String {
    text.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn disposition(info: &Value, id: &str, extension: &str, attachment: bool) -> HeaderValue {
    let track = &info["track"];
    let artist = track["artist"].as_str().map(clean).unwrap_or_default();
    let title = track["title"].as_str().map(clean).unwrap_or_default();
    let stem = match (artist.is_empty(), title.is_empty()) {
        (false, false) => format!("{artist} - {title}"),
        (true, false) => title,
        _ => id.to_owned(),
    };
    let stem: String = stem.chars().take(120).collect();
    let kind = if attachment { "attachment" } else { "inline" };
    let ascii: String = stem.chars().map(|c| if c.is_ascii() && c != '"' && c != '%' { c } else { '_' }).collect();
    let value = format!("{kind}; filename=\"{ascii}.{extension}\"; filename*=UTF-8''{}.{extension}", utf8_percent_encode(&stem, FILENAME));
    HeaderValue::from_str(&value).unwrap_or_else(|_| HeaderValue::from_static("inline"))
}

fn query(uri: &Uri, name: &str) -> Option<String> {
    url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).find_map(|(key, value)| (key == name).then(|| value.into_owned()))
}

async fn ask(ctx: &Context, cookie: &str, path: &str, headers: &HeaderMap, method: Method) -> Result<Response, Response> {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, format!("mint_session={cookie}"))
        .header(header::ORIGIN, &ctx.origin);
    for name in FORWARDED {
        if let Some(value) = headers.get(name) {
            request = request.header(name, value);
        }
    }
    let mut request = request.body(Body::empty()).map_err(|_| fail(StatusCode::BAD_REQUEST, "invalid_request", "Invalid request."))?;
    request.extensions_mut().insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))));
    ctx.api
        .clone()
        .oneshot(request)
        .await
        .map_err(|_| fail(StatusCode::BAD_GATEWAY, "unavailable", "Mint could not handle the request."))
}

async fn message(response: Response) -> String {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap_or_default();
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| value.get("error").or_else(|| value.get("message")).and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| format!("Request failed with status {status}."))
}

pub async fn serve(ctx: &Context, principal: &auth::Principal, id: &str, uri: &Uri, method: Method, headers: &HeaderMap) -> Response {
    let Ok(track) = Uuid::parse_str(id) else {
        return fail(StatusCode::BAD_REQUEST, "invalid_request", "The track id must be a UUID.");
    };
    let mut path = format!("/api/player/audio/{track}");
    if let Some(format) = query(uri, "format").filter(|format| !format.is_empty()) {
        if !FORMATS.contains(&format.as_str()) {
            return fail(StatusCode::BAD_REQUEST, "invalid_request", "`format` must be one of mp3, mp3-small, opus or opus-standard. Leave it out for the original file.");
        }
        path.push_str(&format!("?format={format}"));
    }
    let attachment = matches!(query(uri, "download").as_deref(), Some("1" | "true"));
    let Ok(cookie) = auth::open_session_for(&ctx.db, principal.user_id, SESSION_MINUTES).await else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "Mint could not start a session.");
    };
    let hold = Hold { db: ctx.db.clone(), cookie };
    let response = match ask(ctx, &hold.cookie, &path, headers, method.clone()).await {
        Ok(response) => response,
        Err(response) => return response,
    };
    let status = response.status();
    if !(status.is_success() || status == StatusCode::NOT_MODIFIED) {
        let text = message(response).await;
        let (status, code) = match status.as_u16() {
            401 | 403 => (StatusCode::FORBIDDEN, "forbidden"),
            404 => (StatusCode::NOT_FOUND, "not_found"),
            416 => (StatusCode::RANGE_NOT_SATISFIABLE, "invalid_range"),
            400 | 422 => (status, "invalid_request"),
            402 => (status, "plan_required"),
            429 => (status, "rate_limited"),
            _ => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
        return fail(status, code, &text);
    }
    let (mut parts, body) = response.into_parts();
    if status.is_success() {
        let kind = parts.headers.get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok()).unwrap_or("");
        let extension = extension(kind);
        let info = match ask(ctx, &hold.cookie, &format!("/api/player/info/{track}"), &HeaderMap::new(), Method::GET).await {
            Ok(info) if info.status().is_success() => {
                let bytes = axum::body::to_bytes(info.into_body(), 64 * 1024).await.unwrap_or_default();
                serde_json::from_slice(&bytes).unwrap_or(Value::Null)
            }
            _ => Value::Null,
        };
        parts.headers.insert(header::CONTENT_DISPOSITION, disposition(&info, id, extension, attachment));
    }
    let stream = body.into_data_stream().map(move |chunk| {
        let _held = &hold;
        chunk
    });
    Response::from_parts(parts, Body::from_stream(stream)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_the_file_after_the_song() {
        let info = json!({"track": {"artist": "Daft Punk", "title": "One More Time/Radio"}});
        let value = disposition(&info, "x", "flac", true);
        assert_eq!(value.to_str().unwrap(), "attachment; filename=\"Daft Punk - One More Time Radio.flac\"; filename*=UTF-8''Daft%20Punk%20-%20One%20More%20Time%20Radio.flac");
        assert_eq!(disposition(&Value::Null, "abc", "mp3", false).to_str().unwrap(), "inline; filename=\"abc.mp3\"; filename*=UTF-8''abc.mp3");
    }

    #[test]
    fn picks_an_extension() {
        assert_eq!(extension("audio/mpeg"), "mp3");
        assert_eq!(extension("audio/flac; charset=x"), "flac");
        assert_eq!(extension("text/html"), "bin");
    }
}
