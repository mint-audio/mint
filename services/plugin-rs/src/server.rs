//! The plugin's side: implement [`MusicProvider`], [`DownloadProvider`] or both, or answer for a
//! catalog, and hand them to a [`Server`]. Work is dropped as soon as Mint no longer waits for it.

use crate::{
    download::{AudioOffer, Download, Error as DownloadError, Progress, ProgressFn, VideoSizes, MAX_BYTES},
    files::{unnamed_file, FileExt},
    frames::{frame, Kind},
    music::{self, *},
    wire::*,
    CATALOG, DOWNLOAD, FEATURE, IMPORT, MUSIC, VIDEO,
};
use axum::{
    body::Body,
    extract::{Path as UrlPath, Request, State},
    http::{
        header::{AUTHORIZATION, CONTENT_TYPE},
        HeaderMap, HeaderValue, StatusCode, Uri,
    },
    middleware::{from_fn, from_fn_with_state, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use bytes::Bytes;
use futures_util::{stream, StreamExt};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::VecDeque,
    convert::Infallible,
    fs::File,
    future::Future,
    io,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::{
    net::TcpListener,
    sync::{mpsc, watch},
    time::Instant,
};

/// Where the launcher wants a plugin to listen, and the secret Mint will show it.
pub const PORT: &str = "MINT_PLUGIN_PORT";
pub const TOKEN: &str = "MINT_PLUGIN_TOKEN";

/// How often a download says how far it is.
const TICK: Duration = Duration::from_millis(100);
/// At least this often it says that it is still working.
const ALIVE: Duration = Duration::from_secs(10);
const PIECE: usize = 256 * 1024;
const TROUBLES: usize = 20;

pub trait MusicProvider: Send + Sync + 'static {
    fn search_page(&self, query: &str, kind: MusicKind) -> impl Future<Output = Result<MusicPage, music::Error>> + Send;
    fn search_more(&self, token: &str, kind: MusicKind) -> impl Future<Output = Result<MusicPage, music::Error>> + Send;
    fn search_mixed(&self, query: &str) -> impl Future<Output = Result<MusicPage, music::Error>> + Send;
    fn get_artist(&self, browse_id: &str) -> impl Future<Output = Result<Artist, music::Error>> + Send;
    fn get_album(&self, browse_id: &str) -> impl Future<Output = Result<Album, music::Error>> + Send;
    fn get_playlist_page(&self, browse_id: &str) -> impl Future<Output = Result<PlaylistPage, music::Error>> + Send;
    fn get_playlist_continuation(&self, token: &str) -> impl Future<Output = Result<PlaylistPage, music::Error>> + Send;
    fn get_playlist_songs(&self, browse_id: &str, limit: usize) -> impl Future<Output = Result<PlaylistSongs, music::Error>> + Send;
    fn get_artist_releases(&self, browse_id: &str) -> impl Future<Output = Result<ArtistReleases, music::Error>> + Send;
    fn get_credits(&self, video_id: &str) -> impl Future<Output = Result<Vec<Credit>, music::Error>> + Send;
    fn get_lyrics(&self, video_id: &str) -> impl Future<Output = Result<Option<Lyrics>, music::Error>> + Send;
}

/// The files are empty, private and without a name; nobody has to clean them up.
pub trait DownloadProvider: Send + Sync + 'static {
    fn resolve_audio(&self, video_id: &str) -> impl Future<Output = Result<AudioOffer, DownloadError>> + Send;
    fn download(&self, video_id: &str, file: &File, progress: Option<ProgressFn>) -> impl Future<Output = Result<Download, DownloadError>> + Send;
    fn download_video(&self, video_id: &str, picture: &File, soundtrack: &File) -> impl Future<Output = Result<(), DownloadError>> + Send;
}

/// What went wrong without failing a request, for Mint to pick up with `about`.
#[derive(Clone, Default)]
pub struct Troubles(Arc<Mutex<VecDeque<Trouble>>>);

impl Troubles {
    pub fn record(&self, message: impl Into<String>) {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |now| now.as_millis() as u64);
        let at = known.back().map_or(now, |last| now.max(last.at + 1));
        known.push_back(Trouble {
            at,
            message: message.into(),
        });
        if known.len() > TROUBLES {
            known.pop_front();
        }
    }

    fn all(&self) -> Vec<Trouble> {
        let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.iter().cloned().collect()
    }
}

/// The listener and token the launcher chose.
pub async fn from_env() -> io::Result<(TcpListener, String)> {
    let missing = |name: &str| io::Error::other(format!("{name} is missing or invalid"));
    let port = std::env::var(PORT)
        .ok()
        .and_then(|port| port.parse::<u16>().ok())
        .ok_or_else(|| missing(PORT))?;
    let token = std::env::var(TOKEN)
        .ok()
        .filter(|token| !token.is_empty())
        .ok_or_else(|| missing(TOKEN))?;
    Ok((TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?, token))
}

pub struct Server {
    about: About,
    token: String,
    troubles: Troubles,
    routes: Router,
}

impl Server {
    pub fn new(id: &str, name: &str, version: &str, token: String) -> Self {
        Self {
            about: About {
                id: id.into(),
                name: name.into(),
                version: version.into(),
                protocol: PROTOCOL,
                does: Vec::new(),
                troubles: Vec::new(),
                services: Vec::new(),
            },
            token,
            troubles: Troubles::default(),
            routes: Router::new(),
        }
    }

    pub fn troubles(&self) -> Troubles {
        self.troubles.clone()
    }

    pub fn music(mut self, provider: impl MusicProvider) -> Self {
        self.about.does.push(MUSIC.into());
        self.routes = self.routes.merge(music_routes(Arc::new(provider)));
        self
    }

    /// Music of the plugin's own. `answer` gets what follows `/v2/` in the address, percent-encoded
    /// as it was sent, such as `catalog/song/find/search=blue.json`.
    pub fn catalog<F>(mut self, answer: impl Fn(String) -> F + Clone + Send + Sync + 'static) -> Self
    where
        F: Future<Output = Response> + Send + 'static,
    {
        self.about.does.push(CATALOG.into());
        let answer = move |uri: Uri| answer(uri.path().trim_start_matches("/v2/").to_owned());
        let routes = Router::new().route("/v2/{*path}", get(answer));
        self.routes = self.routes.merge(routes.layer(from_fn(prioritized)));
        self
    }

    /// A feature of Mint. `answer` gets the last word of the address, such as `screen` or `act`, and
    /// the question; `README.md` has both.
    pub fn feature<F>(mut self, answer: impl Fn(String, Value) -> F + Clone + Send + Sync + 'static) -> Self
    where
        F: Future<Output = Response> + Send + 'static,
    {
        self.about.does.push(FEATURE.into());
        let answer = move |UrlPath(what): UrlPath<String>, Json(question): Json<Value>| answer(what, question);
        self.routes = self.routes.route("/v2/feature/{what}", post(answer));
        self
    }

    /// Music from another service that people bring over. `answer` gets the last word of the address, such as `link` or
    /// `songs`, and the question; `import` has both.
    pub fn imports<F>(mut self, answer: impl Fn(String, Value) -> F + Clone + Send + Sync + 'static) -> Self
    where
        F: Future<Output = Response> + Send + 'static,
    {
        self.about.does.push(IMPORT.into());
        let answer = move |UrlPath(what): UrlPath<String>, Json(question): Json<Value>| answer(what, question);
        self.routes = self.routes.route("/v2/import/{what}", post(answer));
        self
    }

    /// A feature's own calls. `answer` gets what follows `call/` in the address, the question with `method`, `query`,
    /// `body` and `who`, and the headers, of which `range` matters to media.
    pub fn calls<F>(mut self, answer: impl Fn(String, Value, HeaderMap) -> F + Clone + Send + Sync + 'static) -> Self
    where
        F: Future<Output = Response> + Send + 'static,
    {
        let answer = move |UrlPath(path): UrlPath<String>, headers: HeaderMap, Json(question): Json<Value>| answer(path, question, headers);
        self.routes = self.routes.route("/v2/feature/call/{*path}", post(answer));
        self
    }

    /// Pictures of a feature that brings no music. `answer` gets the address from `art/` on. One with
    /// a catalog hands its pictures out there.
    pub fn art<F>(mut self, answer: impl Fn(String) -> F + Clone + Send + Sync + 'static) -> Self
    where
        F: Future<Output = Response> + Send + 'static,
    {
        let answer = move |uri: Uri| answer(uri.path().trim_start_matches("/v2/").to_owned());
        self.routes = self.routes.route("/v2/art/{*path}", get(answer));
        self
    }

    /// `scratch` holds what is being downloaded. Its file system has to support files without a
    /// name, as every usual one on Linux does.
    pub fn downloads(mut self, provider: impl DownloadProvider, scratch: PathBuf) -> io::Result<Self> {
        unnamed_file(&scratch)?;
        self.about.does.extend([DOWNLOAD.into(), VIDEO.into()]);
        self.routes = self.routes.merge(download_routes(Downloads {
            provider: Arc::new(provider),
            scratch: scratch.into(),
        }));
        Ok(self)
    }

    pub fn router(self) -> Router {
        let (about, troubles) = (self.about, self.troubles);
        let describe = move || async move {
            Json(About {
                troubles: troubles.all(),
                ..about
            })
        };
        self.routes
            .route("/v2/about", get(describe))
            .layer(from_fn_with_state(Arc::<str>::from(self.token), admit))
    }

    /// Answers until the process ends. Work in progress goes with the runtime, so a plugin that is
    /// told to stop only has to return from `main`.
    pub async fn serve(self, listener: TcpListener) -> io::Result<()> {
        if !listener.local_addr()?.ip().is_loopback() {
            return Err(io::Error::other("a plugin listens on loopback only"));
        }
        axum::serve(listener, self.router()).await
    }
}

async fn admit(State(token): State<Arc<str>>, request: Request, next: Next) -> Response {
    match refusal(&token, request.headers()) {
        Some(refusal) => refusal.into_response(),
        None => next.run(request).await,
    }
}

fn refusal(token: &str, headers: &HeaderMap) -> Option<StatusCode> {
    let header = |name| headers.get(name).map(HeaderValue::as_bytes);
    let shown = header(AUTHORIZATION.as_str()).and_then(|value| value.strip_prefix(b"Bearer "));
    let known =
        !token.is_empty() && shown.is_some_and(|shown| shown.ct_eq(token.as_bytes()).into());
    if !known {
        return Some(StatusCode::UNAUTHORIZED);
    }
    (header(PROTOCOL_HEADER) != Some(PROTOCOL.to_string().as_bytes()))
        .then_some(StatusCode::BAD_REQUEST)
}

/// The JSON answer, or what `Err` becomes when there is more than Mint would take.
fn answer<T: Serialize, E: Serialize>(result: Result<T, E>, too_large: E) -> Response {
    let answer = match result {
        Ok(value) => Answer::Ok(value),
        Err(error) => Answer::Error(error),
    };
    let body = match serde_json::to_vec(&answer) {
        Ok(body) if body.len() <= MAX_ANSWER => body,
        _ => serde_json::to_vec(&Answer::<(), E>::Error(too_large)).unwrap_or_default(),
    };
    ([(CONTENT_TYPE, "application/json")], body).into_response()
}

async fn prioritized(request: Request, next: Next) -> Response {
    let priority = request.headers().get(PRIORITY_HEADER);
    if priority.is_some_and(|value| value == BACKGROUND) {
        in_background(next.run(request)).await
    } else {
        next.run(request).await
    }
}

fn music_routes<P: MusicProvider>(provider: Arc<P>) -> Router {
    fn tell<T: Serialize>(result: Result<T, music::Error>) -> Response {
        answer(result, music::Error::ResponseTooLarge)
    }
    type Provider<P> = State<Arc<P>>;
    Router::new()
        .route("/v2/music/search_page", post(|State(p): Provider<P>, Json(q): Json<Search>| async move {
            tell(p.search_page(&q.query, q.kind).await)
        }))
        .route("/v2/music/search_more", post(|State(p): Provider<P>, Json(q): Json<More>| async move {
            tell(p.search_more(&q.token, q.kind).await)
        }))
        .route("/v2/music/search_mixed", post(|State(p): Provider<P>, Json(q): Json<Mixed>| async move {
            tell(p.search_mixed(&q.query).await)
        }))
        .route("/v2/music/artist", post(|State(p): Provider<P>, Json(q): Json<Browse>| async move {
            tell(p.get_artist(&q.browse_id).await)
        }))
        .route("/v2/music/album", post(|State(p): Provider<P>, Json(q): Json<Browse>| async move {
            tell(p.get_album(&q.browse_id).await)
        }))
        .route("/v2/music/playlist_page", post(|State(p): Provider<P>, Json(q): Json<Browse>| async move {
            tell(p.get_playlist_page(&q.browse_id).await)
        }))
        .route("/v2/music/playlist_continuation", post(|State(p): Provider<P>, Json(q): Json<Token>| async move {
            tell(p.get_playlist_continuation(&q.token).await)
        }))
        .route("/v2/music/playlist_songs", post(|State(p): Provider<P>, Json(q): Json<Songs>| async move {
            tell(p.get_playlist_songs(&q.browse_id, q.limit).await)
        }))
        .route("/v2/music/artist_releases", post(|State(p): Provider<P>, Json(q): Json<Browse>| async move {
            tell(p.get_artist_releases(&q.browse_id).await)
        }))
        .route("/v2/music/credits", post(|State(p): Provider<P>, Json(q): Json<Video>| async move {
            tell(p.get_credits(&q.video_id).await)
        }))
        .route("/v2/music/lyrics", post(|State(p): Provider<P>, Json(q): Json<Video>| async move {
            tell(p.get_lyrics(&q.video_id).await)
        }))
        .layer(from_fn(prioritized))
        .with_state(provider)
}

struct Downloads<P> {
    provider: Arc<P>,
    scratch: Arc<Path>,
}

impl<P> Clone for Downloads<P> {
    fn clone(&self) -> Self {
        Self {
            provider: self.provider.clone(),
            scratch: self.scratch.clone(),
        }
    }
}

fn download_routes<P: DownloadProvider>(downloads: Downloads<P>) -> Router {
    Router::new()
        .route("/v2/download/resolve", post(|State(d): State<Downloads<P>>, Json(q): Json<Video>| async move {
            answer(d.provider.resolve_audio(&q.video_id).await, DownloadError::InvalidResponse)
        }))
        .route("/v2/download/audio", post(|State(d): State<Downloads<P>>, Json(q): Json<Video>| async move {
            streamed(|out| send_audio(d, q.video_id, out))
        }))
        .route("/v2/download/video", post(|State(d): State<Downloads<P>>, Json(q): Json<Video>| async move {
            streamed(|out| send_video(d, q.video_id, out))
        }))
        .with_state(downloads)
}

type Out = mpsc::Sender<Bytes>;

/// What `work` sends, as a response. The response itself drives the work, so when Mint hangs up
/// the two are dropped together.
fn streamed<F>(work: impl FnOnce(Out) -> F) -> Response
where
    F: Future<Output = Result<Vec<u8>, DownloadError>> + Send + 'static,
{
    let (out, mut sent) = mpsc::channel::<Bytes>(4);
    let work = work(out.clone());
    let work = async move {
        let end = match work.await {
            Ok(end) => frame(Kind::Done, &end),
            Err(error) => frame(Kind::Failed, &serde_json::to_vec(&error).unwrap_or_default()),
        };
        let _ = out.send(end).await;
    };
    let work = stream::once(work).filter_map(|()| async { None });
    let sent = stream::poll_fn(move |context| sent.poll_recv(context));
    Body::from_stream(stream::select(sent, work).map(Ok::<_, Infallible>)).into_response()
}

/// Waits for `work`, meanwhile passing on how far it is.
async fn watched<T>(
    work: impl Future<Output = T>,
    mut progress: watch::Receiver<Option<Progress>>,
    out: &Out,
) -> T {
    tokio::pin!(work);
    let mut told = Instant::now();
    let mut last = None;
    let mut tell = async |now: bool| {
        // Not `has_changed`: that fails once the work is done, and its last word would be lost.
        let seen = *progress.borrow_and_update();
        if let Some(news) = seen.filter(|_| seen != last) {
            last = seen;
            let news = serde_json::to_vec(&news).unwrap_or_default();
            let _ = out.send(frame(Kind::Progress, &news)).await;
        } else if now || told.elapsed() >= ALIVE {
            let _ = out.send(frame(Kind::Alive, &[])).await;
        } else {
            return;
        }
        told = Instant::now();
    };
    // Mint learns at once that the plugin has begun.
    tell(true).await;
    loop {
        tokio::select! {
            result = &mut work => {
                tell(false).await;
                return result;
            }
            _ = tokio::time::sleep(TICK) => tell(false).await,
        }
    }
}

async fn send_audio<P: DownloadProvider>(
    downloads: Downloads<P>,
    video_id: String,
    out: Out,
) -> Result<Vec<u8>, DownloadError> {
    let file = unnamed_file(&downloads.scratch).map_err(|_| DownloadError::Io)?;
    let (tell, progress) = watch::channel(None);
    let tell: ProgressFn = Arc::new(move |now| {
        tell.send_replace(Some(now));
    });
    let work = downloads.provider.download(&video_id, &file, Some(tell));
    let download = watched(work, progress, &out).await?;
    let bytes = size(&file)?;
    if bytes != download.bytes {
        return Err(DownloadError::LengthMismatch);
    }
    send_file(&file, bytes, Kind::First, &out).await?;
    serde_json::to_vec(&download).map_err(|_| DownloadError::Io)
}

async fn send_video<P: DownloadProvider>(
    downloads: Downloads<P>,
    video_id: String,
    out: Out,
) -> Result<Vec<u8>, DownloadError> {
    let file = || unnamed_file(&downloads.scratch).map_err(|_| DownloadError::Io);
    let (picture, soundtrack) = (file()?, file()?);
    let work = downloads.provider.download_video(&video_id, &picture, &soundtrack);
    watched(work, watch::channel(None).1, &out).await?;
    let sizes = VideoSizes {
        picture: size(&picture)?,
        soundtrack: size(&soundtrack)?,
    };
    send_file(&picture, sizes.picture, Kind::First, &out).await?;
    send_file(&soundtrack, sizes.soundtrack, Kind::Second, &out).await?;
    serde_json::to_vec(&sizes).map_err(|_| DownloadError::Io)
}

fn size(file: &File) -> Result<u64, DownloadError> {
    match file.metadata().map_err(|_| DownloadError::Io)?.len() {
        bytes if bytes > MAX_BYTES => Err(DownloadError::TooLarge),
        bytes => Ok(bytes),
    }
}

async fn send_file(file: &File, bytes: u64, kind: Kind, out: &Out) -> Result<(), DownloadError> {
    let mut piece = vec![0; PIECE];
    let mut at = 0;
    while at < bytes {
        let length = (bytes - at).min(PIECE as u64) as usize;
        file.read_exact_at(&mut piece[..length], at)
            .map_err(|_| DownloadError::Io)?;
        out.send(frame(kind, &piece[..length]))
            .await
            .map_err(|_| DownloadError::Io)?;
        at += length as u64;
    }
    Ok(())
}
