//! The public developer API, `/api/v1`.
//!
//! A stable, documented REST surface over the same member actions the web app
//! and the MCP tools perform. Requests authenticate with a personal access
//! token (`Authorization: Bearer mnt_…`) and act as that member. Read-only
//! tokens may only call GET endpoints.

use crate::{auth, rpc, schema, v1_audio, v1_docs, Context};
use axum::{
    body::Bytes,
    extract::State,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use percent_encoding::percent_decode_str;
use rand::RngCore;
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub const PREFIX: &str = "/api/v1";
const LIMIT: u32 = 180;
const WINDOW: Duration = Duration::from_secs(60);
const BODY_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Copy)]
pub enum Kind {
    Text,
    Int,
    Bool,
    List,
}

#[derive(Clone, Copy)]
pub enum Body {
    None,
    /// The JSON body supplies the remaining tool arguments.
    Rest,
    /// The whole JSON body is one tool argument.
    Whole(&'static str),
}

pub struct Endpoint {
    pub method: Method,
    pub path: &'static str,
    pub tool: &'static str,
    pub tag: &'static str,
    pub summary: &'static str,
    pub query: &'static [(&'static str, Kind)],
    /// PUT sets this boolean argument to true and DELETE to false.
    pub flag: Option<&'static str>,
    pub body: Body,
}

const fn ep(method: Method, path: &'static str, tool: &'static str, tag: &'static str, summary: &'static str) -> Endpoint {
    Endpoint { method, path, tool, tag, summary, query: &[], flag: None, body: Body::None }
}

impl Endpoint {
    const fn query(mut self, query: &'static [(&'static str, Kind)]) -> Self {
        self.query = query;
        self
    }
    const fn flag(mut self, flag: &'static str) -> Self {
        self.flag = Some(flag);
        self
    }
    const fn body(mut self, body: Body) -> Self {
        self.body = body;
        self
    }
}

const PAGE: &[(&str, Kind)] = &[("page", Kind::Int)];

pub const ENDPOINTS: &[Endpoint] = &[
    ep(Method::GET, "/me", "whoami", "Users", "Get the current member"),
    ep(Method::GET, "/me/preferences", "preferences_get", "Users", "Get listening preferences"),
    ep(Method::PUT, "/me/preferences/private-session", "private_session_set", "Users", "Turn the private session on or off").body(Body::Rest),
    ep(Method::GET, "/users/search", "users_search", "Users", "Find members by name").query(&[("query", Kind::Text)]),
    ep(Method::GET, "/search", "library_search", "Search", "Search the library").query(&[("query", Kind::Text), ("page", Kind::Int)]),
    ep(Method::GET, "/search/catalog", "catalog_search", "Search", "Search outside catalogs for music to request")
        .query(&[("query", Kind::Text), ("source", Kind::Text), ("kind", Kind::Text), ("country", Kind::Text)]),
    ep(Method::GET, "/browse/home", "home", "Browse", "Home recommendation shelves"),
    ep(Method::GET, "/browse/discover", "discover", "Browse", "Discovery shelves and mixes"),
    ep(Method::GET, "/catalog/artists/{id}", "catalog_artist", "Catalog", "Get an artist page").query(&[("songs", Kind::Bool)]),
    ep(Method::GET, "/catalog/albums/{id}", "catalog_album", "Catalog", "Get an album page"),
    ep(Method::GET, "/catalog/charts/{slug}", "catalog_chart", "Catalog", "Get a chart"),
    ep(Method::GET, "/tracks", "tracks_get", "Tracks", "Get several tracks").query(&[("ids", Kind::List)]),
    ep(Method::GET, "/tracks/{id}", "track_info", "Tracks", "Get technical info for a track"),
    ep(Method::GET, "/tracks/{id}/lyrics", "track_lyrics", "Tracks", "Get a track's lyrics"),
    ep(Method::GET, "/me/likes", "likes_list", "Library", "List liked songs").query(PAGE),
    ep(Method::PUT, "/me/likes/{trackId}", "like_set", "Library", "Like a song").flag("liked"),
    ep(Method::DELETE, "/me/likes/{trackId}", "like_set", "Library", "Remove a like").flag("liked"),
    ep(Method::PUT, "/me/exclusions/{trackId}", "exclusion_set", "Library", "Stop recommending a song").flag("excluded"),
    ep(Method::DELETE, "/me/exclusions/{trackId}", "exclusion_set", "Library", "Resume recommending a song").flag("excluded"),
    ep(Method::GET, "/me/albums", "saved_albums", "Library", "List saved albums"),
    ep(Method::PUT, "/me/albums/{albumId}", "album_save", "Library", "Save an album").flag("saved"),
    ep(Method::DELETE, "/me/albums/{albumId}", "album_save", "Library", "Remove a saved album").flag("saved"),
    ep(Method::GET, "/me/following", "followed_artists", "Library", "List followed artists"),
    ep(Method::PUT, "/me/following/{artistId}", "artist_follow", "Library", "Follow an artist").flag("follow"),
    ep(Method::DELETE, "/me/following/{artistId}", "artist_follow", "Library", "Unfollow an artist").flag("follow"),
    ep(Method::GET, "/me/history", "history_list", "Library", "List listening history").query(PAGE),
    ep(Method::DELETE, "/me/history", "history_delete", "Library", "Clear listening history"),
    ep(Method::DELETE, "/me/history/{id}", "history_delete", "Library", "Delete one history entry"),
    ep(Method::GET, "/me/requests", "search_requests", "Requests", "List music requests"),
    ep(Method::POST, "/me/requests", "search_request_create", "Requests", "Ask Mint to find and add music by name").body(Body::Rest),
    ep(Method::GET, "/me/playlists", "collections_list", "Playlists", "List playlists, folders and invitations"),
    ep(Method::POST, "/me/playlists", "collection_create", "Playlists", "Create a playlist").body(Body::Rest),
    ep(Method::GET, "/playlists/{id}", "collection_get", "Playlists", "Get a playlist with its tracks"),
    ep(Method::PATCH, "/playlists/{id}", "collection_update", "Playlists", "Change playlist details").body(Body::Rest),
    ep(Method::DELETE, "/playlists/{id}", "collection_delete", "Playlists", "Delete a playlist"),
    ep(Method::POST, "/playlists/{id}/tracks", "collection_add_tracks", "Playlists", "Add songs to a playlist").body(Body::Rest),
    ep(Method::PUT, "/playlists/{id}/tracks", "collection_reorder", "Playlists", "Reorder a playlist").body(Body::Rest),
    ep(Method::DELETE, "/playlists/{id}/tracks/{entryId}", "collection_remove_entry", "Playlists", "Remove a song from a playlist"),
    ep(Method::POST, "/playlists/{id}/collaborators", "collection_invite", "Playlists", "Invite a collaborator").body(Body::Rest),
    ep(Method::DELETE, "/playlists/{id}/collaborators/{userId}", "collection_revoke", "Playlists", "Remove a collaborator"),
    ep(Method::GET, "/me/player/queue", "queue_get", "Player", "Get the listening queue").query(&[("position", Kind::Int)]),
    ep(Method::PUT, "/me/player/queue", "queue_open", "Player", "Start a new queue").body(Body::Rest),
    ep(Method::POST, "/me/player/queue/tracks", "queue_add", "Player", "Add songs to the queue").body(Body::Rest),
    ep(Method::DELETE, "/me/player/queue/tracks/{entryId}", "queue_remove", "Player", "Remove a song from the queue"),
    ep(Method::DELETE, "/me/player/queue", "queue_clear", "Player", "Clear the queue"),
    ep(Method::PUT, "/me/player/shuffle", "queue_shuffle", "Player", "Turn shuffle on or off").body(Body::Rest),
    ep(Method::GET, "/me/player/devices", "devices_list", "Player", "List playback devices"),
    ep(Method::POST, "/me/player/devices/{deviceId}/commands", "device_control", "Player", "Control a device").body(Body::Whole("command")),
    ep(Method::GET, "/me/player/commands/{commandId}", "device_command_status", "Player", "Get a device command's status"),
    ep(Method::GET, "/me/jam", "jam_current", "Social", "Get the current jam"),
    ep(Method::GET, "/me/blends", "blends_list", "Social", "List blends"),
];

#[derive(Default)]
struct Limiter {
    windows: HashMap<Uuid, (Instant, u32)>,
}

struct Allowance {
    remaining: u32,
    reset: u64,
    allowed: bool,
}

fn limiter() -> &'static Mutex<Limiter> {
    static LIMITER: OnceLock<Mutex<Limiter>> = OnceLock::new();
    LIMITER.get_or_init(Mutex::default)
}

fn spend(member: Uuid) -> Allowance {
    let now = Instant::now();
    let mut guard = limiter().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.windows.len() > 10_000 {
        guard.windows.retain(|_, (started, _)| now.duration_since(*started) < WINDOW);
    }
    let entry = guard.windows.entry(member).or_insert((now, 0));
    if now.duration_since(entry.0) >= WINDOW {
        *entry = (now, 0);
    }
    let reset = WINDOW.saturating_sub(now.duration_since(entry.0)).as_secs().max(1);
    if entry.1 >= LIMIT {
        return Allowance { remaining: 0, reset, allowed: false };
    }
    entry.1 += 1;
    Allowance { remaining: LIMIT - entry.1, reset, allowed: true }
}

fn matches<'a>(template: &str, path: &'a str) -> Option<Vec<(String, &'a str)>> {
    let mut captured = Vec::new();
    let mut actual = path.trim_matches('/').split('/');
    for part in template.trim_matches('/').split('/') {
        let value = actual.next()?;
        match part.strip_prefix('{').and_then(|name| name.strip_suffix('}')) {
            Some(name) if !value.is_empty() => captured.push((name.to_owned(), value)),
            Some(_) => return None,
            None if part == value => {}
            None => return None,
        }
    }
    actual.next().is_none().then_some(captured)
}

fn request_id() -> String {
    let mut bytes = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn finish(mut response: Response, id: &str, allowance: Option<&Allowance>) -> Response {
    let headers = response.headers_mut();
    let mut put = |name: &'static str, value: String| {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    };
    put("access-control-allow-origin", "*".into());
    put("access-control-expose-headers", "X-Request-Id, X-RateLimit-Limit, X-RateLimit-Remaining, X-RateLimit-Reset, Retry-After, Content-Range, Content-Length, Accept-Ranges, Content-Disposition".into());
    put("cache-control", "no-store".into());
    put("x-mint-api-version", "1".into());
    put("x-request-id", id.to_owned());
    if let Some(allowance) = allowance {
        put("x-ratelimit-limit", LIMIT.to_string());
        put("x-ratelimit-remaining", allowance.remaining.to_string());
        put("x-ratelimit-reset", allowance.reset.to_string());
        if !allowance.allowed {
            put("retry-after", allowance.reset.to_string());
        }
    }
    response
}

pub(crate) fn fail(status: StatusCode, code: &str, message: &str) -> Response {
    (status, axum::Json(json!({"error": {"status": status.as_u16(), "code": code, "message": message}}))).into_response()
}

fn query_pairs(uri: &Uri) -> Vec<(String, String)> {
    uri.query()
        .unwrap_or("")
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let decode = |text: &str| percent_decode_str(&text.replace('+', " ")).decode_utf8().ok().map(|text| text.into_owned());
            Some((decode(key)?, decode(value)?))
        })
        .collect()
}

fn coerce(name: &str, kind: Kind, raw: &str) -> Result<Value, String> {
    match kind {
        Kind::Text => Ok(Value::String(raw.to_owned())),
        Kind::Int => raw.parse::<i64>().map(Value::from).map_err(|_| format!("Query parameter `{name}` must be an integer.")),
        Kind::Bool => match raw {
            "true" | "1" => Ok(Value::Bool(true)),
            "false" | "0" => Ok(Value::Bool(false)),
            _ => Err(format!("Query parameter `{name}` must be true or false.")),
        },
        Kind::List => Ok(Value::Array(raw.split(',').map(str::trim).filter(|item| !item.is_empty()).map(Value::from).collect())),
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(token.trim())
}

fn index(ctx: &Context) -> Response {
    axum::Json(json!({
        "name": "Mint developer API",
        "version": "1",
        "documentation": format!("{}{PREFIX}/docs", ctx.origin),
        "openapi": format!("{}{PREFIX}/openapi.json", ctx.origin),
    }))
    .into_response()
}

pub async fn handle(State(ctx): State<Arc<Context>>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let id = request_id();
    let path = uri.path().strip_prefix(PREFIX).unwrap_or("").to_owned();
    if method == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        let headers = response.headers_mut();
        headers.insert("access-control-allow-methods", HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"));
        headers.insert("access-control-allow-headers", HeaderValue::from_static("Authorization, Content-Type, Range"));
        headers.insert("access-control-max-age", HeaderValue::from_static("86400"));
        return finish(response, &id, None);
    }
    if method == Method::GET {
        match path.trim_matches('/') {
            "" => return finish(index(&ctx), &id, None),
            "openapi.json" => return finish(axum::Json(v1_docs::openapi(&ctx)).into_response(), &id, None),
            "docs" => return finish(v1_docs::page(), &id, None),
            _ => {}
        }
    }
    let audio = matches!(method, Method::GET | Method::HEAD).then(|| matches(v1_audio::PATH, &path)).flatten();
    let mut known = audio.is_some();
    let mut chosen = None;
    for endpoint in ENDPOINTS.iter().filter(|_| audio.is_none()) {
        if let Some(captured) = matches(endpoint.path, &path) {
            known = true;
            if endpoint.method == method {
                chosen = Some((endpoint, captured));
                break;
            }
        }
    }
    if chosen.is_none() && audio.is_none() {
        return finish(
            if known {
                fail(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "This endpoint does not support that HTTP method.")
            } else {
                fail(StatusCode::NOT_FOUND, "not_found", "Unknown endpoint. See the API reference at /api/v1/docs.")
            },
            &id,
            None,
        );
    }

    let unauthorized = || {
        let mut response = fail(StatusCode::UNAUTHORIZED, "unauthorized", "Send a Mint access token as `Authorization: Bearer mnt_…`. Create one under Settings → Apps & API.");
        response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"mint\""));
        response
    };
    let Some(token) = bearer(&headers) else { return finish(unauthorized(), &id, None) };
    let principal = match auth::authenticate(&ctx.db, token).await {
        Ok(Some(principal)) => principal,
        Ok(None) => return finish(unauthorized(), &id, None),
        Err(failure) => {
            eprintln!("api v1: token check failed: {failure}");
            return finish(fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "Mint could not check the access token."), &id, None);
        }
    };
    let allowance = spend(principal.user_id);
    if !allowance.allowed {
        return finish(fail(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "Too many requests. Retry after the number of seconds in `Retry-After`."), &id, Some(&allowance));
    }
    let outcome = match (audio, chosen) {
        (Some(captured), _) => v1_audio::serve(&ctx, &principal, captured[0].1, &uri, method, &headers).await,
        (None, Some((endpoint, captured))) => run(&ctx, &principal, endpoint, captured, &uri, &body).await,
        (None, None) => unreachable!("unknown endpoints return earlier"),
    };
    finish(outcome, &id, Some(&allowance))
}

async fn run(ctx: &Context, principal: &auth::Principal, endpoint: &Endpoint, captured: Vec<(String, &str)>, uri: &Uri, body: &Bytes) -> Response {
    let Some(tool) = ctx.tools.iter().find(|tool| tool.name == endpoint.tool) else {
        return fail(StatusCode::INTERNAL_SERVER_ERROR, "internal", "This endpoint is not available.");
    };
    if principal.read_only && !tool.read_only {
        return fail(StatusCode::FORBIDDEN, "read_only_token", "This access token is read-only and cannot change anything.");
    }
    if body.len() > BODY_LIMIT {
        return fail(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "The request body is too large.");
    }
    let mut args = Map::new();
    for (name, value) in captured {
        let Ok(value) = percent_decode_str(value).decode_utf8() else {
            return fail(StatusCode::BAD_REQUEST, "invalid_request", "A path parameter is not valid UTF-8.");
        };
        args.insert(name, Value::String(value.into_owned()));
    }
    let pairs = query_pairs(uri);
    for (name, kind) in endpoint.query {
        if let Some((_, raw)) = pairs.iter().find(|(key, _)| key == name) {
            match coerce(name, *kind, raw) {
                Ok(value) => {
                    args.insert((*name).to_owned(), value);
                }
                Err(message) => return fail(StatusCode::BAD_REQUEST, "invalid_request", &message),
            }
        }
    }
    if !matches!(endpoint.body, Body::None) {
        let parsed: Value = if body.is_empty() {
            Value::Null
        } else {
            match serde_json::from_slice(body) {
                Ok(parsed) => parsed,
                Err(_) => return fail(StatusCode::BAD_REQUEST, "invalid_json", "The request body must be valid JSON."),
            }
        };
        match endpoint.body {
            Body::Rest => match parsed {
                Value::Object(fields) => args.extend(fields),
                Value::Null => {}
                _ => return fail(StatusCode::BAD_REQUEST, "invalid_request", "The request body must be a JSON object."),
            },
            Body::Whole(name) => {
                if parsed.is_null() {
                    return fail(StatusCode::BAD_REQUEST, "invalid_request", "A JSON request body is required.");
                }
                args.insert(name.to_owned(), parsed);
            }
            Body::None => {}
        }
    }
    if let Some(flag) = endpoint.flag {
        args.insert(flag.to_owned(), Value::Bool(endpoint.method == Method::PUT));
    }
    let args = match schema::check(&tool.schema, &Value::Object(args), "") {
        Ok(args) => args,
        Err(message) => return fail(StatusCode::BAD_REQUEST, "invalid_request", &message),
    };
    let identity = rpc::who(ctx, principal);
    match rpc::as_member(ctx, principal, |api| tool.call(api, args, identity)).await {
        Ok(value) => axum::Json(value).into_response(),
        Err(error) => {
            let status = StatusCode::from_u16(error.status).unwrap_or(StatusCode::BAD_GATEWAY);
            let code = match status.as_u16() {
                400 | 422 => "invalid_request",
                401 | 403 => "forbidden",
                404 => "not_found",
                409 => "conflict",
                429 => "rate_limited",
                500..=599 => "unavailable",
                _ => "error",
            };
            fail(status, code, &error.message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_path_parameters() {
        let found = matches("/playlists/{id}/tracks/{entryId}", "/playlists/a/tracks/b").expect("match");
        assert_eq!(found, vec![("id".to_owned(), "a"), ("entryId".to_owned(), "b")]);
        assert!(matches("/playlists/{id}", "/playlists/a/tracks").is_none());
        assert!(matches("/me/likes", "/me/albums").is_none());
    }

    #[test]
    fn endpoints_agree_with_tool_schemas() {
        let tools = crate::tools::catalog();
        let mut seen = std::collections::HashSet::new();
        for endpoint in ENDPOINTS {
            assert!(seen.insert((endpoint.method.clone(), endpoint.path)), "duplicate {}", endpoint.path);
            let tool = tools.iter().find(|tool| tool.name == endpoint.tool).unwrap_or_else(|| panic!("missing tool {}", endpoint.tool));
            assert!(!tool.admin, "{} is admin-only", endpoint.tool);
            let properties = tool.schema["properties"].as_object().expect("properties");
            for part in endpoint.path.split('/') {
                if let Some(name) = part.strip_prefix('{').and_then(|part| part.strip_suffix('}')) {
                    assert!(properties.contains_key(name), "{} lacks {name}", endpoint.tool);
                }
            }
            for (name, _) in endpoint.query {
                assert!(properties.contains_key(*name), "{} lacks query {name}", endpoint.tool);
            }
            if let Some(flag) = endpoint.flag {
                assert!(properties.contains_key(flag));
            }
            if let Body::Whole(name) = endpoint.body {
                assert!(properties.contains_key(name));
            }
        }
    }

    #[test]
    fn coerces_query_values() {
        assert_eq!(coerce("page", Kind::Int, "2").unwrap(), json!(2));
        assert!(coerce("page", Kind::Int, "x").is_err());
        assert_eq!(coerce("ids", Kind::List, "a, b,,c").unwrap(), json!(["a", "b", "c"]));
        assert_eq!(coerce("songs", Kind::Bool, "true").unwrap(), json!(true));
    }

    #[test]
    fn limiter_blocks_after_the_window_budget() {
        let member = Uuid::from_u128(rand::random::<u128>());
        for _ in 0..LIMIT {
            assert!(spend(member).allowed);
        }
        assert!(!spend(member).allowed);
    }
}
