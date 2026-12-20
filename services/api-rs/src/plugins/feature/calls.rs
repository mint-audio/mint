//! A feature's own calls, `/api/features/{id}/call/<path>`, for what its pages of blocks can't do: JSON of any shape,
//! sound and pictures. Who may ask, and how much, is the same as for its pages. What runs in an app (a page, a script, a
//! drawing that can hold one) is never passed on.
use super::*;
use axum::{body::Body, http::HeaderName};
use std::{os::unix::fs::MetadataExt, path::PathBuf};

/// The largest JSON an app may send along, and the largest it gets.
const SENT: usize = 256 << 10;
const GOT: usize = 4 << 20;
/// Until the answer begins.
const PATIENT: Duration = Duration::from_secs(30);
/// Files on their way to apps at once, of one plugin and of one member.
const STREAMS: usize = 64;
const STREAMS_EACH: usize = 8;
const OWN_FILE: &str = "x-mint-file";

#[derive(Default)]
pub(super) struct Sends(Mutex<HashMap<Uuid, Arc<Semaphore>>>);

impl Sends {
    /// A place among those who get a file now. It is free again once all of the file is there.
    pub async fn place(&self, plugin: Uuid, user: Uuid) -> Result<impl Send + use<>, Response> {
        let of = |id, most| locked(&self.0).entry(id).or_insert_with(|| Arc::new(Semaphore::new(most))).clone();
        let (all, each) = (of(plugin, STREAMS), of(user, STREAMS_EACH));
        { let mut known = locked(&self.0); if known.len() > 1_000 { known.retain(|_, places| Arc::strong_count(places) > 1); } }
        let places = async { Ok::<_, tokio::sync::AcquireError>((each.acquire_owned().await?, all.acquire_owned().await?)) };
        soon(places).await.ok_or_else(too_much)
    }
}

/// Each part is a plain name, so nothing leads out of the plugin's own place.
fn fits(path: &str) -> bool {
    path.len() <= 200 && path.split('/').all(|part| !part.is_empty() && !part.starts_with('.') && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
}

fn media(kind: &str) -> bool {
    let sound = kind.strip_prefix("audio/").is_some_and(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b)));
    sound || ["image/png", "image/jpeg", "image/webp", "application/octet-stream", "text/plain"].contains(&kind)
}

pub(super) async fn call(state: AxumState<State>, Path((id, path)): Path<(String, String)>, request: Request) -> Response {
    let work = async {
        let (method, headers, query) = (request.method().clone(), request.headers().clone(), request.uri().query().map(str::to_owned));
        let reads = matches!(method, Method::GET | Method::HEAD);
        let (session, body) = if reads || !headers.contains_key(header::CONTENT_TYPE) || axum::body::HttpBody::size_hint(request.body()).exact() == Some(0) { (member(&state, &headers, !reads).await?, Value::Null) } else { billing::member_body(&state, request, SENT).await? };
        answer(&state, &id, &path, session.user_id, Asked { method, headers, query, body }).await
    };
    work.await.unwrap_or_else(|response| response)
}

/// What somebody who is known asks.
pub(super) struct Asked { pub method: Method, pub headers: HeaderMap, pub query: Option<String>, pub body: Value }

pub(super) async fn answer(state: &State, id: &str, path: &str, user: Uuid, Asked { method, headers, query, body }: Asked) -> Result<Response, Response> {
    let reads = matches!(method, Method::GET | Method::HEAD);
    let for_admins = path.starts_with("admin/");
    let limit = if !reads { ACTS } else if headers.contains_key(header::RANGE) { PIECES } else { READS };
    let asker = admit(state, user, id, limit, |_| for_admins).await?;
    if !fits(path) { return Err(gone()); }
    if for_admins && !asker.admin { return Err(fail(StatusCode::FORBIDDEN, "Only administrators can do this.")); }
    let given: serde_json::Map<String, Value> = url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes()).map(|(name, value)| (name.into_owned(), json!(value))).collect();
    let asked_as = if method == Method::HEAD { "GET" } else { method.as_str() };
    let mut question = json!({"method": asked_as, "path": path, "query": given, "body": body});
    let turn = asker.begin(state, &mut question, &ask::App::read(query.as_deref())).await?;
    let passed: Vec<(&'static str, &str)> = ["range", "if-range", "if-none-match"].into_iter().filter_map(|name| Some((name, headers.get(name)?.to_str().ok()?))).collect();
    let said = match asker.kit.program.call(path, &question, &passed, PATIENT).await {
        Ok(said) => said,
        Err(why) => {
            asker.kit.note(&state.db, ask::unreachable(&why)).await;
            return Err(ask::silent(&asker.kit));
        }
    };
    let status = StatusCode::from_u16(said.status()).unwrap_or(StatusCode::BAD_GATEWAY);
    // 401 would sign the app out, and a fault of the plugin is none of Mint's.
    if !(status.is_success() || status == StatusCode::NOT_MODIFIED || status.is_client_error() && status != StatusCode::UNAUTHORIZED) {
        asker.kit.note(&state.db, &format!("It answered {status} to its own call “{path}”.")).await;
        return Err(ask::silent(&asker.kit));
    }
    let kind = said.header("content-type").unwrap_or_default().split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    if let Some(file) = said.header(OWN_FILE).filter(|_| status.is_success()) {
        if !media(&kind) { return Err(nonsense(state, &asker, &format!("its own call “{path}”")).await); }
        let file = PathBuf::from(file);
        drop(turn);
        return own_file(&asker, &file, &kind, &method, &headers).await;
    }
    if status == StatusCode::NOT_MODIFIED || status == StatusCode::NO_CONTENT { return Ok(status.into_response()); }
    if kind == "application/json" || kind.is_empty() {
        let body = said.bytes(GOT).await.ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        if status == StatusCode::PAYMENT_REQUIRED {
            // The app shows the same as for anything else a plan leaves out.
            let perk = body.as_ref().and_then(|body| body["perk"].as_str()).filter(|perk| asker.kit.feature.perks.iter().any(|known| known.id == *perk));
            return Err(match perk { Some(perk) => asker.may(perk).err().unwrap_or_else(too_much), None => nonsense(state, &asker, &format!("its own call “{path}”")).await });
        }
        return match body {
            Some(body) => Ok(reply(status, body)),
            None if status.is_client_error() => Err(fail(status, "That didn’t work.")),
            None => Err(nonsense(state, &asker, &format!("its own call “{path}”")).await),
        };
    }
    if !media(&kind) || !status.is_success() && status != StatusCode::RANGE_NOT_SATISFIABLE { return Err(nonsense(state, &asker, &format!("its own call “{path}”")).await); }
    drop(turn);
    let place = asker.kit.live.sends.place(asker.kit.plugin.id, asker.user).await?;
    let mut response = Response::builder().status(status);
    for name in ["content-length", "content-range", "accept-ranges", "etag", "last-modified"] {
        if let Some(value) = said.header(name).and_then(|value| HeaderValue::from_str(value).ok()) { response = response.header(HeaderName::from_static(name), value); }
    }
    let mut said = said;
    let pieces = async_stream::stream! {
        let _place = place;
        loop {
            match said.chunk().await {
                Ok(Some(piece)) => yield Ok(piece),
                Ok(None) => break,
                Err(why) => { yield Err(std::io::Error::other(ask::unreachable(&why))); break; }
            }
        }
    };
    let body = if method == Method::HEAD { Body::empty() } else { Body::from_stream(pieces) };
    Ok(dressed(response.body(body).map_err(oops)?, &kind))
}

/// Only what it says it is, and only for this member.
fn dressed(mut response: Response, kind: &str) -> Response {
    let kind = if kind == "text/plain" { "text/plain; charset=utf-8" } else { kind };
    for (name, value) in [(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "private, no-cache"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox")] {
        if let Ok(value) = HeaderValue::from_str(value) { response.headers_mut().insert(name, value); }
    }
    response
}

/// A file a feature names, if it really is in one of its own folders.
pub(super) fn own(program: &mint_plugin::Plugin, file: &std::path::Path) -> Option<PathBuf> {
    let file = file.canonicalize().ok()?;
    let places = program.places();
    [&places.cache, &places.data].into_iter().flatten().filter_map(|place| place.canonicalize().ok()).any(|place| file.starts_with(place)).then_some(file)
}

/// Sends a file the feature only named, so that nothing large goes through it. Mint knows about pieces and half-finished
/// downloads.
pub(super) async fn own_file(asker: &Asker, file: &std::path::Path, kind: &str, method: &Method, headers: &HeaderMap) -> Result<Response, Response> {
    let kit = &asker.kit;
    let Some(file) = own(&kit.program, file) else { return Err(gone()) };
    let meta = tokio::fs::metadata(&file).await.ok().filter(|meta| meta.is_file()).ok_or_else(gone)?;
    let place = kit.live.sends.place(kit.plugin.id, asker.user).await?;
    // Not its time: a plugin may touch a file to keep it for longer.
    let tag = format!("\"{:x}-{:x}\"", meta.ino(), meta.len());
    let response = phone_app::whole_file(&file, meta.len(), &tag, method == Method::HEAD, headers, place).await;
    Ok(if response.status() == StatusCode::NOT_FOUND { response } else { dressed(response, kind) })
}
