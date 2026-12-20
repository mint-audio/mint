//! The Android and Windows apps the owner put in `MINT_APP_DIR`, as their build scripts name them:
//! `mint-<version>-<build>.apk` and `.exe`. Open to anyone who can reach the server, like the web app,
//! because a browser fetches them before anybody has signed in there.
use std::{path::{Path as FilePath, PathBuf}, sync::Arc};

use super::*;
use axum::http::Method;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

/// Slow phones hold a file open for minutes.
const DOWNLOADS: usize = 32;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Android,
    Windows,
}

impl Kind {
    fn ending(self) -> &'static str {
        match self {
            Kind::Android => ".apk",
            Kind::Windows => ".exe",
        }
    }
}

#[derive(Debug, PartialEq)]
struct Build {
    kind: Kind,
    path: PathBuf,
    version: String,
    build: u64,
    bytes: u64,
    /// The Windows app checks this before it updates itself; Android checks its own.
    signature: Option<String>,
}

pub(super) fn routes() -> Router<State> {
    let slots = Arc::new(tokio::sync::Semaphore::new(DOWNLOADS));
    Router::new()
        .route("/api/app", get(latest))
        .route(
            "/api/app/android",
            get({
                let slots = slots.clone();
                move |method: Method, headers: HeaderMap| download(Kind::Android, slots.clone(), method, headers)
            }),
        )
        .route(
            "/api/app/windows",
            get(move |method: Method, headers: HeaderMap| download(Kind::Windows, slots.clone(), method, headers)),
        )
}

fn named(kind: Kind, name: &str) -> Option<(String, u64)> {
    let (version, build) = name.strip_prefix("mint-")?.strip_suffix(kind.ending())?.rsplit_once('-')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    (version.len() <= 20 && version.split('.').all(digits) && digits(build))
        .then(|| Some((version.to_owned(), build.parse().ok()?)))
        .flatten()
}

/// An APK is a zip, whose last record is missing while the file is still being copied here.
fn complete(path: &FilePath) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let (mut start, mut end) = ([0; 4], [0; 4]);
    file.read_exact(&mut start).ok()?;
    file.seek(SeekFrom::End(-22)).ok()?;
    file.read_exact(&mut end).ok()?;
    (meta.is_file() && &start == b"PK\x03\x04" && &end == b"PK\x05\x06").then_some(meta.len())
}

/// The installer has `<name>.sig` beside it: its size in bytes and the signature of whoever built it.
fn signed(path: &FilePath) -> Option<(u64, String)> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".sig");
    let text = std::fs::read_to_string(beside).ok()?;
    let (bytes, signature) = text.trim().split_once(' ')?;
    let meta = std::fs::metadata(path).ok()?;
    (meta.is_file() && bytes.parse() == Ok(meta.len()) && signature.len() <= 200)
        .then(|| (meta.len(), signature.to_owned()))
}

fn newest(kind: Kind, dir: &FilePath) -> Option<Build> {
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| Some((named(kind, entry.file_name().to_str()?)?, entry.path())))
        .collect();
    found.sort_by_key(|((_, build), _)| std::cmp::Reverse(*build));
    found.into_iter().find_map(|((version, build), path)| {
        let (bytes, signature) = match kind {
            Kind::Android => (complete(&path)?, None),
            Kind::Windows => signed(&path).map(|(bytes, signature)| (bytes, Some(signature)))?,
        };
        Some(Build { kind, path, version, build, bytes, signature })
    })
}

/// Whether there is an Android app and a Windows app to download.
pub(super) async fn apps() -> (bool, bool) {
    let (android, windows) = tokio::join!(offered(Kind::Android), offered(Kind::Windows));
    (android.is_some(), windows.is_some())
}

async fn offered(kind: Kind) -> Option<Build> {
    let dir = PathBuf::from(std::env::var_os("MINT_APP_DIR")?);
    tokio::task::spawn_blocking(move || newest(kind, &dir)).await.ok()?
}

/// The Discord application the Windows app shows songs as, when the owner set one up.
fn discord(id: Option<String>) -> Option<String> {
    id.filter(|id| (15..=22).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()))
}

fn view(android: Option<&Build>, windows: Option<&Build>, discord: Option<String>) -> Value {
    json!({
        "android": android.map(|app| json!({"version": app.version, "build": app.build, "bytes": app.bytes})),
        "windows": windows.map(|app| json!({"version": app.version, "build": app.build, "bytes": app.bytes, "signature": app.signature})),
        "discord": discord,
    })
}

async fn latest() -> Response {
    let (android, windows) = tokio::join!(offered(Kind::Android), offered(Kind::Windows));
    let answer = view(android.as_ref(), windows.as_ref(), discord(std::env::var("MINT_DISCORD_APP").ok()));
    ([(header::CACHE_CONTROL, "no-store")], Json(answer)).into_response()
}

async fn download(kind: Kind, slots: Arc<tokio::sync::Semaphore>, method: Method, headers: HeaderMap) -> Response {
    let Some(app) = offered(kind).await else {
        return error(StatusCode::NOT_FOUND, "This Mint has no app like that to download");
    };
    let Ok(slot) = slots.try_acquire_owned() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Too many downloads. Try again in a minute");
    };
    send(app, method == Method::HEAD, &headers, slot).await
}

async fn send(
    app: Build,
    head: bool,
    headers: &HeaderMap,
    slot: tokio::sync::OwnedSemaphorePermit,
) -> Response {
    let tag = format!("\"{}-{}\"", app.build, app.bytes);
    let mut response = whole_file(&app.path, app.bytes, &tag, head, headers, slot).await;
    if response.status() != StatusCode::NOT_FOUND {
        let set = response.headers_mut();
        let (kind, name) = match app.kind {
            Kind::Android => ("application/vnd.android.package-archive", "attachment; filename=\"mint.apk\""),
            Kind::Windows => ("application/vnd.microsoft.portable-executable", "attachment; filename=\"mint-setup.exe\""),
        };
        set.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
        set.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static(name));
    }
    response
}

/// A file that never changes under its `tag`, or the part of it that was asked for.
pub(super) async fn whole_file(
    path: &FilePath,
    bytes: u64,
    tag: &str,
    head: bool,
    headers: &HeaderMap,
    slot: impl Send + 'static,
) -> Response {
    let asked = |name| headers.get(name).and_then(|v: &HeaderValue| v.to_str().ok());
    // A download of an older file must not carry on with bytes of this one.
    let resumes = asked(header::IF_RANGE).is_none_or(|known| known == tag);
    let selection = range(asked(header::RANGE).filter(|_| resumes), bytes);
    let response = Response::builder()
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, tag)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    let Some((start, end, partial)) = selection else {
        return response
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{bytes}"))
            .body(Body::empty())
            .expect("static headers");
    };
    let opened = async {
        let mut file = tokio::fs::File::open(path).await?;
        file.seek(std::io::SeekFrom::Start(start)).await?;
        std::io::Result::Ok(file)
    };
    let Ok(file) = opened.await else {
        return error(StatusCode::NOT_FOUND, "This file is no longer here");
    };
    let mut response = response.header(header::CONTENT_LENGTH, end - start + 1);
    if partial {
        response = response
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{bytes}"));
    }
    if head {
        return response.body(Body::empty()).expect("static headers");
    }
    let mut file = file.take(end - start + 1);
    let chunks = async_stream::stream! {
        let _slot = slot;
        loop {
            let mut chunk = Vec::with_capacity(64 * 1024);
            match (&mut file).take(64 * 1024).read_to_end(&mut chunk).await {
                Ok(0) => break,
                Ok(_) => yield Ok(axum::body::Bytes::from(chunk)),
                Err(error) => {
                    yield Err(error);
                    break;
                }
            }
        }
    };
    response.body(Body::from_stream(chunks)).expect("static headers")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apk(filler: usize) -> Vec<u8> {
        [b"PK\x03\x04".as_slice(), &vec![7; filler], b"PK\x05\x06", &[0; 18]].concat()
    }

    #[test]
    fn only_names_from_the_build_script_count() {
        assert_eq!(named(Kind::Windows, "mint-1.0.0-7.exe"), Some(("1.0.0".into(), 7)));
        assert_eq!(named(Kind::Windows, "mint-1.0.0-7.exe.sig"), None);
        assert_eq!(named(Kind::Android, "mint-1.0.0-29900000.apk"), Some(("1.0.0".into(), 29900000)));
        for name in ["mint.apk", "mint-1.0.0.apk", "mint-1.0.0-29900000 (1).apk", "mint-1.<b>-2.apk", "mint--2.apk", "other-1.0-2.apk"] {
            assert_eq!(named(Kind::Android, name), None, "{name}");
        }
    }

    #[tokio::test]
    async fn the_newest_complete_file_is_offered_and_can_be_resumed() {
        let dir = std::env::temp_dir().join(format!("mint-phone-app-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(newest(Kind::Android, &dir), None);
        let write = |name: &str, bytes: &[u8]| std::fs::write(dir.join(name), bytes).unwrap();
        write("mint-1.0.0-9.apk", &apk(10));
        write("mint-1.0.0-10.apk", &apk(100_000));
        // Still being copied.
        write("mint-1.0.0-11.apk", &apk(5000)[..4000]);
        write("mint-1.0.0-12.exe", b"whole");
        write("mint-1.0.0-12.exe.sig", b"5 c2lnbmVk\n");
        // Still being copied, and one without a signature.
        write("mint-1.0.0-13.exe", b"par");
        write("mint-1.0.0-13.exe.sig", b"5 c2lnbmVk\n");
        write("mint-1.0.0-14.exe", b"whole");
        assert_eq!(
            view(newest(Kind::Android, &dir).as_ref(), newest(Kind::Windows, &dir).as_ref(), discord(Some("not an id".into()))),
            json!({
                "android": {"version": "1.0.0", "build": 10, "bytes": 100_026},
                "windows": {"version": "1.0.0", "build": 12, "bytes": 5, "signature": "c2lnbmVk"},
                "discord": null,
            })
        );

        let ask = async |pairs: &[(header::HeaderName, &str)]| {
            let headers = pairs.iter().map(|(k, v)| (k.clone(), HeaderValue::from_str(v).unwrap())).collect();
            let slot = Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned().unwrap();
            let response = send(newest(Kind::Android, &dir).unwrap(), false, &headers, slot).await;
            let status = response.status().as_u16();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, body)
        };
        let (status, body) = ask(&[]).await;
        assert_eq!((status, &body[..]), (200, &apk(100_000)[..]));
        let rest = (header::RANGE, "bytes=70000-");
        let (status, body) = ask(&[rest.clone(), (header::IF_RANGE, "\"10-100026\"")]).await;
        assert_eq!((status, &body[..]), (206, &apk(100_000)[70_000..]));
        let (status, body) = ask(&[rest, (header::IF_RANGE, "\"9-36\"")]).await;
        assert_eq!((status, body.len()), (200, 100_026), "another file starts over");
        assert_eq!(ask(&[(header::RANGE, "bytes=200000-")]).await.0, 416);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
