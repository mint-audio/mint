//! A plugin for tests. It really listens on loopback and speaks the real protocol, so only what it
//! answers is made up.

use crate::{
    download::{self, AudioOffer, Container, Download, Downloader, Progress, ProgressFn, Strategy},
    feature::Board,
    files::FileExt,
    local::{Local, Places, Plugin},
    music::{self, *},
    server::{DownloadProvider, MusicProvider, Server, Troubles},
    valid_video_id, CATALOG, DOWNLOAD, FEATURE, IMPORT, MUSIC, VIDEO,
};
use axum::{
    body::Body,
    extract::Request,
    http::{
        header::{CONTENT_LENGTH, CONTENT_TYPE},
        StatusCode,
    },
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use bytes::Bytes;
use futures_util::{future::BoxFuture, stream, StreamExt};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use std::{
    fs::File,
    future::Future,
    io,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{net::TcpListener, task::JoinHandle};

/// One request the plugin got. `what` is the last part of its address, such as `search_page`,
/// `playlist_songs`, `audio` or `video`; `question` is its JSON. For a catalog it is the first part:
/// `manifest`, `catalog`, `meta`, `stream`, `lyrics`, or `file` for everything else. For a feature it is
/// the last part, such as `screen` or `news`.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub what: &'static str,
    pub question: Value,
    /// Whether it was asked for in the background.
    pub background: bool,
}

impl Call {
    pub fn video_id(&self) -> &str {
        self.question["video_id"].as_str().unwrap_or_default()
    }
}

/// What a plugin with a catalog has at one of its addresses.
#[derive(Clone, Debug)]
pub enum Told {
    Json(Value),
    /// A picture or a song, with its type such as `audio/wav`.
    File(&'static str, Vec<u8>),
    /// The same, without saying how large it is.
    Stream(&'static str, Vec<u8>),
    Missing,
    /// What a feature says to somebody who can't do that: `{"error", "field"?}`.
    Refused(Value),
    /// It has a problem right now.
    Broken,
    /// To one of a feature's own calls: this status with this JSON.
    Status(u16, Value),
    /// The same: a file on the disk with its type, for Mint to send.
    Own(&'static str, PathBuf),
}

impl IntoResponse for Told {
    fn into_response(self) -> Response {
        match self {
            Self::Json(value) => Json(value).into_response(),
            Self::File(kind, bytes) => {
                let size = bytes.len().to_string();
                ([(CONTENT_TYPE, kind), (CONTENT_LENGTH, size.as_str())], bytes).into_response()
            }
            Self::Stream(kind, bytes) => {
                let body = Body::from_stream(stream::iter([Ok::<_, io::Error>(Bytes::from(bytes))]));
                ([(CONTENT_TYPE, kind)], body).into_response()
            }
            Self::Missing => StatusCode::NOT_FOUND.into_response(),
            Self::Refused(value) => (StatusCode::UNPROCESSABLE_ENTITY, Json(value)).into_response(),
            Self::Broken => StatusCode::BAD_GATEWAY.into_response(),
            Self::Status(status, value) => (StatusCode::from_u16(status).unwrap_or_default(), Json(value)).into_response(),
            Self::Own(kind, file) => ([("content-type", kind), ("x-mint-file", file.to_str().unwrap_or_default())], ()).into_response(),
        }
    }
}

/// What a download gives.
#[derive(Clone, Debug, Default)]
pub struct Served {
    /// Told one after another before the download is finished.
    pub progress: Vec<Progress>,
    pub audio: Vec<u8>,
    /// Empty for a source without moving pictures.
    pub picture: Vec<u8>,
    /// As `resolve_audio` names it.
    pub codec: String,
}

impl Served {
    pub fn audio(audio: Vec<u8>, codec: &str) -> Self {
        Self {
            audio,
            codec: codec.into(),
            ..Self::default()
        }
    }
}

/// Breaks every answer after so many bytes.
#[derive(Clone, Copy, Debug)]
pub enum Cut {
    /// The connection breaks, as when the plugin crashes.
    Crash(usize),
    /// The answer ends in an orderly way, only too early.
    Short(usize),
}

type Answers = Arc<dyn Fn(&Call) -> Result<Value, music::Error> + Send + Sync>;
type Downloads = Arc<dyn Fn(&str) -> Result<Served, download::Error> + Send + Sync>;
type Catalog = Arc<dyn Fn(&str) -> Told + Send + Sync>;
type Features = Arc<dyn Fn(&str, &Value) -> Told + Send + Sync>;
type Before = Arc<dyn Fn(Call) -> BoxFuture<'static, ()> + Send + Sync>;

struct Script {
    calls: Vec<Call>,
    music: Answers,
    downloads: Downloads,
    catalog: Catalog,
    feature: Features,
    before: Option<Before>,
    cut: Option<Cut>,
}

#[derive(Clone)]
struct Provider(Arc<Mutex<Script>>);

/// Answers nothing but passing failures until it is told what to say. Stops when dropped.
pub struct Fake {
    script: Provider,
    id: String,
    name: String,
    does: Vec<String>,
    address: SocketAddr,
    troubles: Troubles,
    board: Board,
    manifest: Option<PathBuf>,
    places: Places,
    task: JoinHandle<()>,
}

pub const TOKEN: &str = "fake-token";

impl Fake {
    pub async fn start() -> Self {
        Self::start_with("fake", "Fake", &[MUSIC, DOWNLOAD, VIDEO]).await
    }

    /// One that runs without its downloads, as while imports are off.
    pub async fn without_downloads() -> Self {
        Self::start_with("fake", "Fake", &[MUSIC]).await
    }

    /// One that brings music of its own and does nothing else.
    pub async fn catalog(id: &str, name: &str) -> Self {
        Self::start_with(id, name, &[CATALOG]).await
    }

    /// A whole feature of Mint that also does `also`, whose `plugin.json` is at `manifest`.
    /// [`Fake::on_feature`] decides all but the news: that comes from [`Fake::board`].
    pub async fn feature(id: &str, name: &str, also: &[&str], manifest: &Path) -> Self {
        let mut fake = Self::start_with(id, name, &[also, &[FEATURE]].concat()).await;
        fake.manifest = Some(manifest.into());
        fake
    }

    /// One that brings music over and whose `plugin.json` is at `manifest`. [`Fake::on_feature`] answers, with
    /// `import/link` and the like as the word.
    pub async fn importer(id: &str, name: &str, also: &[&str], manifest: &Path) -> Self {
        let mut fake = Self::start_with(id, name, &[also, &[IMPORT]].concat()).await;
        fake.manifest = Some(manifest.into());
        fake
    }

    /// Where its folders and its socket are.
    pub fn at(mut self, places: Places) -> Self {
        self.places = places;
        self
    }

    async fn start_with(id: &str, name: &str, does: &[&str]) -> Self {
        let script = Provider(Arc::new(Mutex::new(Script {
            calls: Vec::new(),
            music: Arc::new(|_| Err(music::Error::Transport)),
            downloads: Arc::new(|_| Err(download::Error::Transport)),
            catalog: Arc::new(|_| Told::Broken),
            feature: Arc::new(|_, _| Told::Broken),
            before: None,
            cut: None,
        })));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut server = Server::new(id, name, "1", TOKEN.into());
        if does.contains(&CATALOG) {
            let script = script.clone();
            server = server.catalog(move |path| {
                let script = script.clone();
                async move { script.told(path).await.into_response() }
            });
        }
        let board = Board::default();
        if does.contains(&FEATURE) {
            let (self_calls, script, board) = (script.clone(), script.clone(), board.clone());
            server = server.feature(move |what, question| {
                let (script, board) = (script.clone(), board.clone());
                async move { script.featured(&what, question, &board).await.into_response() }
            });
            let script = self_calls.clone();
            server = server.calls(move |_, mut question, headers| {
                let script = script.clone();
                async move {
                    if let Some(range) = headers.get("range").and_then(|range| range.to_str().ok()) {
                        question["range"] = json!(range);
                    }
                    let call = script.called("call", question).await;
                    let feature = script.script().feature.clone();
                    feature("call", &call.question).into_response()
                }
            });
        }
        if does.contains(&FEATURE) && !does.contains(&CATALOG) {
            let script = script.clone();
            server = server.art(move |path| {
                let script = script.clone();
                async move { script.told(path).await.into_response() }
            });
        }
        if does.contains(&IMPORT) {
            let script = script.clone();
            server = server.imports(move |what, question| {
                let script = script.clone();
                async move { script.imported(&what, question).await.into_response() }
            });
        }
        if does.contains(&MUSIC) {
            server = server.music(script.clone());
        }
        if does.contains(&DOWNLOAD) {
            server = server.downloads(script.clone(), std::env::temp_dir()).unwrap();
        }
        let troubles = server.troubles();
        let cutter = script.clone();
        let router = server
            .router()
            .layer(axum::middleware::from_fn(move |request: Request, next: Next| {
                let script = cutter.clone();
                async move {
                    let response = next.run(request).await;
                    let cut = script.script().cut;
                    match cut {
                        Some(cut) => cut.apply(response),
                        None => response,
                    }
                }
            }));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        // `without_downloads` is still announced with them.
        let does = if does.contains(&MUSIC) { &[MUSIC, DOWNLOAD, VIDEO][..] } else { does };
        Self {
            script,
            id: id.into(),
            name: name.into(),
            does: does.iter().map(|what| (*what).to_owned()).collect(),
            address,
            troubles,
            board,
            manifest: None,
            places: Places::default(),
            task,
        }
    }

    /// How to reach it, with whatever token.
    pub fn plugin_with(&self, token: &str) -> Plugin {
        let url = format!("http://{}", self.address);
        let mut plugin = Plugin::new(&self.id, &self.name, &url, token, self.does.clone()).unwrap();
        plugin.manifest = self.manifest.clone();
        plugin.places = self.places.clone();
        plugin
    }

    /// The one that was installed from the source with this key.
    pub fn plugin_of(&self, maker: &str) -> Plugin {
        let mut plugin = self.plugin();
        plugin.maker = Some(maker.into());
        plugin
    }

    pub fn plugin(&self) -> Plugin {
        self.plugin_with(TOKEN)
    }

    pub fn local(&self) -> Local {
        vec![self.plugin()].into()
    }

    pub fn music(&self) -> Music {
        Music::new(self.plugin())
    }

    pub fn downloader(&self) -> Downloader {
        Downloader::new(self.plugin())
    }

    pub fn troubles(&self) -> &Troubles {
        &self.troubles
    }

    /// Decides every music answer. Give the result types of [`crate::music`] through [`said`].
    pub fn on_music(&self, answer: impl Fn(&Call) -> Result<Value, music::Error> + Send + Sync + 'static) -> &Self {
        self.script.script().music = Arc::new(answer);
        self
    }

    /// Decides every download by its video ID.
    pub fn on_download(&self, answer: impl Fn(&str) -> Result<Served, download::Error> + Send + Sync + 'static) -> &Self {
        self.script.script().downloads = Arc::new(answer);
        self
    }

    /// Decides what a catalog answers. The path is what follows `/v2/`, such as
    /// `catalog/song/find/search=blue%20sky.json`.
    pub fn on_catalog(&self, answer: impl Fn(&str) -> Told + Send + Sync + 'static) -> &Self {
        self.script.script().catalog = Arc::new(answer);
        self
    }

    /// Decides what a feature answers to `screen`, `home`, `panel`, `act`, `events`, `tick`, `voice`, `host`, `give` and
    /// `call`.
    pub fn on_feature(&self, answer: impl Fn(&str, &Value) -> Told + Send + Sync + 'static) -> &Self {
        self.script.script().feature = Arc::new(answer);
        self
    }

    /// Where a feature tells its news.
    pub fn board(&self) -> &Board {
        &self.board
    }

    /// As if it had stopped and started: what it told before is forgotten.
    pub fn start_again(&self) {
        self.board.start_again();
    }

    /// Runs before every answer, to hold one back or, with [`std::future::pending`], for good.
    pub fn before<F>(&self, hook: impl Fn(Call) -> F + Send + Sync + 'static) -> &Self
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.script.script().before = Some(Arc::new(move |call| Box::pin(hook(call))));
        self
    }

    pub fn cut(&self, cut: Cut) -> &Self {
        self.script.script().cut = Some(cut);
        self
    }

    pub fn calls(&self) -> Vec<Call> {
        self.script.script().calls.clone()
    }

    pub fn count(&self, what: &str) -> usize {
        let script = self.script.script();
        script.calls.iter().filter(|call| call.what == what).count()
    }

    /// From now on nobody listens there.
    pub async fn stop(&mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A result as [`Fake::on_music`] wants it.
pub fn said(value: impl Serialize) -> Result<Value, music::Error> {
    Ok(serde_json::to_value(value).unwrap())
}

/// A search result that names only itself.
pub fn item(kind: MusicKind, id: &str, title: &str) -> MusicItem {
    MusicItem {
        source: MusicSource::default(),
        kind,
        id: id.into(),
        title: title.into(),
        artist: None,
        album: None,
        video_id: matches!(kind, MusicKind::Song | MusicKind::Video)
            .then(|| id.to_owned())
            .filter(|id| valid_video_id(id)),
        music_video_type: None,
        duration_seconds: None,
        artist_ids: Vec::new(),
        thumbnail_url: None,
        year: None,
        album_type: None,
        explicit: false,
    }
}

impl Cut {
    fn apply(self, response: Response) -> Response {
        let (Self::Crash(limit) | Self::Short(limit)) = self;
        let (parts, body) = response.into_parts();
        let sent = body
            .into_data_stream()
            .scan(limit, |left, piece| {
                let mut piece = piece.unwrap_or_default();
                let more = *left > 0;
                piece.truncate(*left);
                *left -= piece.len();
                async move { more.then_some(Ok::<Bytes, io::Error>(piece)) }
            });
        let end = match self {
            Self::Crash(_) => Some(Err(io::Error::other("crash"))),
            Self::Short(_) => None,
        };
        // The break must not overtake what was sent before it.
        let end = stream::iter(end).then(|end| async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            end
        });
        Response::from_parts(parts, Body::from_stream(sent.chain(end)))
    }
}

impl Provider {
    fn script(&self) -> MutexGuard<'_, Script> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn called(&self, what: &'static str, question: Value) -> Call {
        let call = Call {
            what,
            question,
            background: is_background(),
        };
        let before = {
            let mut script = self.script();
            script.calls.push(call.clone());
            script.before.clone()
        };
        if let Some(before) = before {
            before(call.clone()).await;
        }
        call
    }

    async fn told(&self, path: String) -> Told {
        let first = path.split(['/', '.']).next().unwrap_or_default();
        let what = ["manifest", "catalog", "meta", "stream", "lyrics"]
            .into_iter()
            .find(|what| *what == first)
            .unwrap_or("file");
        self.called(what, json!({ "path": path })).await;
        let catalog = self.script().catalog.clone();
        catalog(&path)
    }

    async fn featured(&self, what: &str, question: Value, board: &Board) -> Told {
        let Some(what) = ["screen", "home", "panel", "artist", "companion", "act", "events", "tick", "voice", "host", "give", "news"].into_iter().find(|known| *known == what) else {
            return Told::Missing;
        };
        let call = self.called(what, question).await;
        if what == "news" {
            return Told::Json(board.answer(&call.question).await);
        }
        let feature = self.script().feature.clone();
        feature(what, &call.question)
    }

    async fn imported(&self, what: &str, question: Value) -> Told {
        let Some(what) = ["import/link", "import/sign-in", "import/signed-in", "import/lists", "import/songs"].into_iter().find(|known| known.strip_prefix("import/") == Some(what)) else {
            return Told::Missing;
        };
        let call = self.called(what, question).await;
        let answer = self.script().feature.clone();
        answer(what, &call.question)
    }

    async fn answer<T: DeserializeOwned>(&self, what: &'static str, question: Value) -> Result<T, music::Error> {
        let call = self.called(what, question).await;
        let music = self.script().music.clone();
        let answer = music(&call)?;
        Ok(serde_json::from_value(answer).unwrap_or_else(|error| panic!("the fake's {what}: {error}")))
    }

    async fn served(&self, what: &'static str, video_id: &str) -> Result<Served, download::Error> {
        self.called(what, json!({ "video_id": video_id })).await;
        let downloads = self.script().downloads.clone();
        downloads(video_id)
    }
}

impl MusicProvider for Provider {
    async fn search_page(&self, query: &str, kind: MusicKind) -> Result<MusicPage, music::Error> {
        self.answer("search_page", json!({ "query": query, "kind": kind })).await
    }
    async fn search_more(&self, token: &str, kind: MusicKind) -> Result<MusicPage, music::Error> {
        self.answer("search_more", json!({ "token": token, "kind": kind })).await
    }
    async fn search_mixed(&self, query: &str) -> Result<MusicPage, music::Error> {
        self.answer("search_mixed", json!({ "query": query })).await
    }
    async fn get_artist(&self, browse_id: &str) -> Result<Artist, music::Error> {
        self.answer("artist", json!({ "browse_id": browse_id })).await
    }
    async fn get_album(&self, browse_id: &str) -> Result<Album, music::Error> {
        self.answer("album", json!({ "browse_id": browse_id })).await
    }
    async fn get_playlist_page(&self, browse_id: &str) -> Result<PlaylistPage, music::Error> {
        self.answer("playlist_page", json!({ "browse_id": browse_id })).await
    }
    async fn get_playlist_continuation(&self, token: &str) -> Result<PlaylistPage, music::Error> {
        self.answer("playlist_continuation", json!({ "token": token })).await
    }
    async fn get_playlist_songs(&self, browse_id: &str, limit: usize) -> Result<PlaylistSongs, music::Error> {
        self.answer("playlist_songs", json!({ "browse_id": browse_id, "limit": limit })).await
    }
    async fn get_artist_releases(&self, browse_id: &str) -> Result<ArtistReleases, music::Error> {
        self.answer("artist_releases", json!({ "browse_id": browse_id })).await
    }
    async fn get_credits(&self, video_id: &str) -> Result<Vec<Credit>, music::Error> {
        self.answer("credits", json!({ "video_id": video_id })).await
    }
    async fn get_lyrics(&self, video_id: &str) -> Result<Option<Lyrics>, music::Error> {
        self.answer("lyrics", json!({ "video_id": video_id })).await
    }
}

impl DownloadProvider for Provider {
    async fn resolve_audio(&self, video_id: &str) -> Result<AudioOffer, download::Error> {
        let served = self.served("resolve", video_id).await?;
        Ok(AudioOffer {
            codec: served.codec,
            content_length: Some(served.audio.len() as u64),
            quality: None,
        })
    }

    async fn download(&self, video_id: &str, file: &File, progress: Option<ProgressFn>) -> Result<Download, download::Error> {
        let served = self.served("audio", video_id).await?;
        for (now, tell) in served.progress.iter().zip(progress.iter().cycle()) {
            tell(*now);
            // Long enough for every one of them to be passed on.
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        file.write_all_at(&served.audio, 0).map_err(|_| download::Error::Io)?;
        Ok(Download {
            bytes: served.audio.len() as u64,
            strategy: Strategy::Native,
            client: "fake".into(),
            itag: None,
            container: match served.audio.as_slice() {
                [0x1a, 0x45, 0xdf, 0xa3, ..] => Some(Container::WebM),
                [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some(Container::Mp4),
                _ => None,
            },
            elapsed: Duration::from_millis(1),
        })
    }

    async fn download_video(&self, video_id: &str, picture: &File, soundtrack: &File) -> Result<(), download::Error> {
        let served = self.served("video", video_id).await?;
        if served.picture.is_empty() {
            return Err(download::Error::NoAudioFormat);
        }
        for (file, bytes) in [(picture, &served.picture), (soundtrack, &served.audio)] {
            file.write_all_at(bytes, 0).map_err(|_| download::Error::Io)?;
        }
        Ok(())
    }
}
