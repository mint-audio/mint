//! A plugin for the tests (`tests/volunteer.rs`). What it is depends on the name of its program:
//! `tiny-catalog`, `tiny-account` (a catalog behind an account) or `tiny-download`.

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use mint_plugin::download::{AudioOffer, Container, Download, Error, ProgressFn, Strategy};
use mint_plugin::server::{from_env, DownloadProvider, Server};
use serde_json::json;

fn folder(name: &str) -> PathBuf {
    std::env::var_os(name).unwrap_or_else(|| panic!("{name} is missing")).into()
}

async fn answer(path: String) -> Response {
    let song = |id: &str, name: &str, seconds: u32| json!({"id": id, "name": name, "artist": "Ada", "duration": seconds, "isrc": "USABC2400001"});
    match path.as_str() {
        "manifest.json" => Json(json!({"id": "tiny", "name": "Tiny", "resources": ["catalog", "stream"],
            "catalogs": [{"type": "song", "id": "songs", "name": "Songs", "extra": [{"name": "search", "isRequired": true}]}]})).into_response(),
        path if path.starts_with("catalog/song/songs/search=One%20Song") => {
            let mut other = song("s3", "Something else", 60);
            other["isrc"] = json!(null);
            Json(json!({"metas": [other, song("s2", "One Song (long)", 205), song("s1", "One Song", 200)]})).into_response()
        }
        path if path.starts_with("catalog/") => Json(json!({"metas": []})).into_response(),
        "stream/song/s1.json" => Json(json!({"streams": [{"url": "audio/s1", "quality": {"codec": "flac", "bitrate": 900, "bytes": 300_000}}]})).into_response(),
        "stream/song/s2.json" => Json(json!({"streams": [{"url": "audio/s2"}]})).into_response(),
        "audio/s1" => ([(header::CONTENT_LENGTH, "300000")], vec![7u8; 300_000]).into_response(),
        // Never ends by itself.
        "audio/s2" => Body::from_stream(endless()).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A piece every 50 ms.
fn endless() -> impl futures_core::Stream<Item = Result<Vec<u8>, std::io::Error>> {
    let mut every = tokio::time::interval(std::time::Duration::from_millis(50));
    Pieces(move |context: &mut std::task::Context<'_>| every.poll_tick(context).map(|_| Some(Ok(vec![1u8; 1000]))))
}

struct Pieces<F>(F);

impl<F, T> futures_core::Stream for Pieces<F>
where
    F: FnMut(&mut std::task::Context<'_>) -> std::task::Poll<Option<T>> + Unpin,
{
    type Item = T;
    fn poll_next(mut self: std::pin::Pin<&mut Self>, context: &mut std::task::Context<'_>) -> std::task::Poll<Option<T>> {
        (self.0)(context)
    }
}

struct Files;

impl DownloadProvider for Files {
    async fn resolve_audio(&self, id: &str) -> Result<AudioOffer, Error> {
        match id {
            "abcdefghijk" => Ok(AudioOffer { codec: "opus".into(), content_length: Some(40_000), quality: None }),
            "limited_now" => Err(Error::RateLimited),
            _ => Err(Error::Unavailable),
        }
    }
    async fn download(&self, id: &str, file: &std::fs::File, _: Option<ProgressFn>) -> Result<Download, Error> {
        self.resolve_audio(id).await?;
        let mut sound = vec![0x1A, 0x45, 0xDF, 0xA3];
        sound.resize(40_000, 9);
        let mut file = file;
        std::io::Write::write_all(&mut file, &sound).map_err(|_| Error::Io)?;
        Ok(Download { bytes: 40_000, strategy: Strategy::Native, client: "tiny".into(), itag: None, container: Some(Container::WebM), elapsed: Default::default() })
    }
    async fn download_video(&self, _: &str, _: &std::fs::File, _: &std::fs::File) -> Result<(), Error> {
        Err(Error::Unavailable)
    }
}

#[tokio::main]
async fn main() {
    let name = std::env::current_exe().unwrap().file_stem().unwrap().to_string_lossy().into_owned();
    for secret in ["MINT_INVITE", "MINT_WORKER_TOKEN", "MINT_URL", "MINT_DATA_DIR"] {
        assert!(std::env::var_os(secret).is_none(), "a plugin must not see {secret}");
    }
    let account = folder("MINT_HOME").join("config/tiny-account");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["serve"] => {}
        ["account", "login", "--key", key] => return std::fs::write(account, key).unwrap(),
        ["account", "logout"] => return std::fs::remove_file(account).unwrap(),
        ["account", "status"] => std::process::exit(i32::from(!account.is_file())),
        ["account", "expired"] => std::process::exit(if std::fs::read(account).unwrap() == b"old" { 3 } else { 0 }),
        _ => std::process::exit(2),
    }
    let (listener, token) = from_env().await.unwrap();
    // For the test, to see when it is gone.
    std::fs::write(folder("MINT_PLUGIN_CACHE").join("port"), listener.local_addr().unwrap().port().to_string()).unwrap();
    let server = Server::new(&name, "Tiny", "1", token);
    let server = match name.as_str() {
        "tiny-download" => server.downloads(Files, folder("MINT_ACQUISITION_SCRATCH_DIR")).unwrap(),
        _ => server.catalog(answer),
    };
    server.serve(listener).await.unwrap();
}
