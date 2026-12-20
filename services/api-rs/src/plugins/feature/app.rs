//! Pages with code of a plugin's own. They run only in a sealed frame: `sandbox="allow-scripts allow-forms"` and never
//! `allow-same-origin`, so the code has no cookie, no storage and no look at Mint's own page, and the policy below lets
//! it reach nothing but its own files and its own sound. What else it needs, it asks Mint's page for, over the port in
//! `packages/plugin-kit`. `docs/feature-plugins.md` has all of it.
use super::*;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// How long an address for sound and pictures can be used. The page gets a new one in time.
const LASTS: Duration = Duration::from_secs(2 * 3600);
const MOST_OPEN: usize = 20_000;

/// Who an address is for. It says nothing itself and is only good for files of one plugin, for reading.
struct Open { plugin: String, session: PlaybackSession, until: Instant }
static OPEN: LazyLock<Mutex<HashMap<String, Open>>> = LazyLock::new(Mutex::default);

/// A name for exactly these files, so that an app can keep them until they change. Nothing without pages of its own.
pub(super) fn name_of(program: &mint_plugin::Plugin, about: Option<&Arc<About>>) -> String {
    let (Some(folder), Some(about)) = (program.manifest_path().and_then(std::path::Path::parent), about) else { return String::new() };
    let Ok(files) = mint_sources::web::files(folder) else { return String::new() };
    if files.is_empty() { return String::new(); }
    let mut name = Sha256::new();
    name.update(format!("{}\n{}\n", about.id, about.version));
    for (path, file) in files {
        let changed = std::fs::metadata(&file).map(|meta| (meta.len(), meta.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default().as_nanos()));
        name.update(format!("{path} {changed:?}\n"));
    }
    format!("{:x}", name.finalize())[..24].to_owned()
}

/// `GET /api/features/{id}/open`: where the files of its pages are, and the beginning of the addresses for sound and
/// pictures, which work without a cookie for a while.
pub(super) async fn open(AxumState(state): AxumState<State>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let work = async {
        let session = member(&state, &headers, false).await?;
        let asker = admit(&state, session.user_id, &id, READS, |feature| feature.pages.iter().any(|page| page.admin && page.app.is_some())).await?;
        let key = asker.kit.live.pages.read().unwrap_or_else(|e| e.into_inner()).clone();
        let pages: serde_json::Map<String, Value> = asker.kit.feature.pages.iter().filter(|page| asker.admin || !page.admin).filter_map(|page| Some((page.id.clone(), json!(page.app.as_ref()?)))).collect();
        let voices = asker.kit.feature.host.as_ref().and_then(|host| host.voices.as_ref()).map(|voices| &voices.app);
        if key.is_empty() || pages.is_empty() && voices.is_none() { return Err(gone()); }
        let token = Uuid::new_v4().simple().to_string() + &Uuid::new_v4().simple().to_string();
        let mut all = locked(&OPEN);
        let now = Instant::now();
        if all.len() >= MOST_OPEN { all.retain(|_, open| open.until > now); }
        if all.len() >= MOST_OPEN { return Err(too_much()); }
        all.insert(token.clone(), Open { plugin: asker.kit.program.id.clone(), session, until: now + LASTS });
        Ok(reply(StatusCode::OK, json!({"key": key, "pages": pages, "voices": voices, "files": format!("/api/features/{id}/app/{key}/"), "media": format!("/api/features/{id}/open/{token}/"), "seconds": LASTS.as_secs()})))
    };
    work.await.unwrap_or_else(|response| response)
}

/// The frame has no origin, so its requests are from elsewhere to a browser. There is nothing to protect by that: the
/// address itself is the key, and no cookie counts here.
fn from_anywhere(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("content-range, content-length, accept-ranges, etag"));
    headers.insert(HeaderName::from_static("cross-origin-resource-policy"), HeaderValue::from_static("cross-origin"));
    response
}
use axum::http::HeaderName;

/// A browser that asks whether a piece of a file may be fetched.
pub(super) async fn may_ask() -> Response {
    let mut response = from_anywhere(StatusCode::NO_CONTENT.into_response());
    response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, HEAD"));
    response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("range, if-range, if-none-match"));
    response.headers_mut().insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("86400"));
    response
}

/// `GET /api/features/{id}/open/{token}/<path>`: the same as `call/<path>`, for whoever the address was made for. Their
/// rights count every time, and it ends with their session.
pub(super) async fn media(AxumState(state): AxumState<State>, Path((id, token, path)): Path<(String, String, String)>, request: Request) -> Response {
    let asked = calls::Asked { method: request.method().clone(), headers: request.headers().clone(), query: request.uri().query().map(str::to_owned), body: Value::Null };
    let work = async {
        let session = {
            let mut all = locked(&OPEN);
            if all.get(&token).is_some_and(|open| open.until <= Instant::now()) { all.remove(&token); }
            all.get(&token).filter(|open| open.plugin == id).map(|open| PlaybackSession { user_id: open.session.user_id, hash: open.session.hash.clone() }).ok_or_else(gone)?
        };
        if !playback_active(&state, &session).await.map_err(|()| unavailable())? {
            locked(&OPEN).remove(&token);
            return Err(gone());
        }
        calls::answer(&state, &id, &path, session.user_id, asked).await
    };
    from_anywhere(work.await.unwrap_or_else(|response| response))
}

// ----- the files ------------------------------------------------------------------------------------------------

/// Whether this can stand in a policy without saying anything else there.
fn host_fits(host: &str) -> bool { (1..=255).contains(&host.len()) && host.bytes().all(|b| b.is_ascii_alphanumeric() || b".:-[]".contains(&b)) }

/// What the code of a page can reach: its own files, its own sound, and Mint's letters and looks. `'self'` would be all
/// of Mint, and Safari doesn't know an address without `http`.
fn policy(origins: &[String], id: &str, key: &str) -> String {
    let at = |paths: &[&str]| origins.iter().flat_map(|origin| paths.iter().map(move |path| format!("{origin}{path}"))).collect::<Vec<_>>().join(" ");
    let (files, old, media) = (format!("/api/features/{id}/app/{key}/"), format!("/app/mix/~app/{key}/"), format!("/api/features/{id}/open/"));
    let mut own = vec![files.as_str()];
    if id == MIX { own.push(&old); }
    let (files, media, looks, page) = (at(&own), at(&[&media]), at(&["/assets/"]), at(&[""]));
    format!("sandbox allow-scripts allow-forms; default-src 'none'; script-src {files} 'wasm-unsafe-eval'; worker-src {files} blob:; style-src {files} {looks} 'unsafe-inline'; font-src {files} {looks}; \
        img-src {files} {media} data: blob:; media-src {files} {media} blob: data:; connect-src {files} {media}; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors {page}")
}

fn origins(state: &State, headers: &HeaderMap) -> Vec<String> {
    let mut all: Vec<String> = headers.get(header::HOST).and_then(|host| host.to_str().ok()).filter(|host| host_fits(host)).into_iter().flat_map(|host| [format!("http://{host}"), format!("https://{host}")]).collect();
    // Behind something that gives Mint another name than the browser knows.
    for origin in state.browser_origins.iter().take(8) {
        let host = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://"));
        if host.is_some_and(host_fits) && !all.contains(origin) { all.push(origin.clone()); }
    }
    all
}

const MIX: &str = "mix";

pub(super) async fn file_of_mix(state: AxumState<State>, Path((key, path)): Path<(String, String)>, method: Method, headers: HeaderMap) -> Response {
    file(state, Path((MIX.to_owned(), key, path)), method, headers).await
}

/// `GET /api/features/{id}/app/{key}/<path>`: a file of the `web` folder of its package and nothing else. The folder is
/// the same for everybody, so there is nobody to ask for.
pub(super) async fn file(AxumState(state): AxumState<State>, Path((id, key, path)): Path<(String, String, String)>, method: Method, headers: HeaderMap) -> Response {
    let work = async {
        let kind = mint_sources::web::kind(&path).ok_or_else(gone)?;
        let kit = find(&state, &id).await.map_err(oops)?.filter(Kit::works).ok_or_else(gone)?;
        let known = kit.live.pages.read().unwrap_or_else(|e| e.into_inner()).clone();
        if known.is_empty() || known != key { return Err(gone()); }
        let folder: PathBuf = kit.program.manifest_path().and_then(std::path::Path::parent).ok_or_else(gone)?.join(mint_sources::web::FOLDER);
        let (folder, file) = (folder.canonicalize().map_err(|_| gone())?, folder.join(&path).canonicalize().map_err(|_| gone())?);
        if !file.starts_with(&folder) { return Err(gone()); }
        let meta = tokio::fs::metadata(&file).await.ok().filter(|meta| meta.is_file()).ok_or_else(gone)?;
        let mut response = phone_app::whole_file(&file, meta.len(), &format!("\"{key}\""), method == Method::HEAD, &headers, ()).await;
        if response.status() == StatusCode::NOT_FOUND { return Err(gone()); }
        let page = kind.starts_with("text/html");
        let policy = if page { policy(&origins(&state, &headers), &id, &key) } else { "default-src 'none'; sandbox".to_owned() };
        for (name, value) in [(header::CONTENT_TYPE, kind), (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::REFERRER_POLICY, "no-referrer"), (header::CONTENT_SECURITY_POLICY, &policy),
            // Its address changes with it. A page also says who may show it, which can change with Mint.
            (header::CACHE_CONTROL, if page { "private, no-cache" } else { "public, max-age=31536000, immutable" })] {
            response.headers_mut().insert(name, HeaderValue::from_str(value).map_err(|_| gone())?);
        }
        Ok(response)
    };
    from_anywhere(work.await.unwrap_or_else(|response| response))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_reaches_only_its_own_files_and_its_own_sound() {
        let policy = policy(&["http://mint.test:1".into()], "garden", "k1");
        assert!(policy.starts_with("sandbox allow-scripts allow-forms; default-src 'none'"));
        assert!(policy.contains("connect-src http://mint.test:1/api/features/garden/app/k1/ http://mint.test:1/api/features/garden/open/;"), "{policy}");
        assert!(!policy.contains("allow-same-origin") && !policy.contains("'self'") && !policy.contains("unsafe-eval'; x") && !policy.contains("~app"));
        assert!(host_fits("[::1]:80") && host_fits("mint.example:443"));
        for host in ["", "a b", "a;script-src *", "a/b", "a'b", "*"] { assert!(!host_fits(host), "{host}"); }
    }
}
