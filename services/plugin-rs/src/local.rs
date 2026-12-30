//! The plugins that run next to Mint, and how to reach them.

use crate::{
    catalog::{self, Failure},
    download::{self, Downloader},
    music::{self, is_background, Music},
    wire::{About, Answer, BACKGROUND, MAX_ANSWER, PRIORITY_HEADER, PROTOCOL, PROTOCOL_HEADER},
    CATALOG, DOWNLOAD, FEATURE, IMPORT, LINK, MUSIC, VIDEO,
};
use bytes::Bytes;
use reqwest::{
    header::{HeaderValue, AUTHORIZATION},
    redirect::Policy,
    Client, RequestBuilder, Response, StatusCode,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fmt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{sleep, timeout, Instant};
use url::{Host, Url};

/// The variable with the path of the file that lists the running plugins.
pub const LOCAL_PLUGINS: &str = "MINT_LOCAL_PLUGINS";

/// The plugins the launcher runs; none when there is no such file.
#[derive(Clone, Debug, Default)]
pub struct Local(Vec<Plugin>);

#[derive(Deserialize)]
struct Entry {
    id: String,
    name: String,
    url: String,
    token: String,
    does: Vec<String>,
    /// Only for a feature, or one that imports.
    #[serde(default)]
    manifest: Option<PathBuf>,
    #[serde(default)]
    maker: Option<String>,
    #[serde(flatten)]
    places: Places,
}

/// Where things of a feature are. A launcher from before there were any says nothing of them.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Places {
    #[serde(default)]
    pub data: Option<PathBuf>,
    #[serde(default)]
    pub cache: Option<PathBuf>,
    /// The large files it needs (`packs` in its `plugin.json`).
    #[serde(default)]
    pub packs: Option<PathBuf>,
    /// The socket where it asks Mint.
    #[serde(default)]
    pub host: Option<PathBuf>,
    /// What its settings are before anybody changed them, when it takes over from a part of Mint.
    #[serde(default)]
    pub first: serde_json::Map<String, serde_json::Value>,
}

impl Local {
    pub fn from_env() -> Result<Self, String> {
        match std::env::var_os(LOCAL_PLUGINS) {
            Some(path) if !path.is_empty() => Self::read(Path::new(&path)),
            _ => Ok(Self::default()),
        }
    }

    /// Fails only on a file that is there and makes no sense. The message never quotes it.
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("the list of plugins can't be read: {error}")),
        };
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let entries: Vec<Entry> =
            serde_json::from_str(&text).map_err(|_| "the list of plugins is not valid")?;
        entries
            .into_iter()
            .map(|entry| {
                let plugin = Plugin::new(&entry.id, &entry.name, &entry.url, &entry.token, entry.does)?;
                Ok(Plugin { manifest: entry.manifest, maker: entry.maker, places: entry.places, ..plugin })
            })
            .collect::<Result<_, String>>()
            .map(Self)
    }

    pub fn plugins(&self) -> &[Plugin] {
        &self.0
    }

    /// The first plugin that does `what`.
    pub fn first(&self, what: &str) -> Option<&Plugin> {
        self.0.iter().find(|plugin| plugin.does(what))
    }

    pub fn music(&self) -> Option<Music> {
        self.first(MUSIC).cloned().map(Music::new)
    }

    pub fn downloader(&self) -> Option<Downloader> {
        self.first(DOWNLOAD).cloned().map(Downloader::new)
    }

    /// All that bring music of their own, in an order that stays the same.
    pub fn catalogs(&self) -> impl Iterator<Item = &Plugin> {
        self.0.iter().filter(|plugin| plugin.does(CATALOG))
    }

    /// All that are features of Mint, in an order that stays the same.
    pub fn features(&self) -> impl Iterator<Item = &Plugin> {
        self.0.iter().filter(|plugin| plugin.does(FEATURE))
    }

    /// All that bring music over from other services, in an order that stays the same.
    pub fn importers(&self) -> impl Iterator<Item = &Plugin> {
        self.0.iter().filter(|plugin| plugin.does(IMPORT))
    }

    /// All that only connect Mint with other apps, in an order that stays the same.
    pub fn links(&self) -> impl Iterator<Item = &Plugin> {
        self.0.iter().filter(|plugin| plugin.only_links())
    }

    /// Who downloads videos with their picture.
    pub fn video(&self) -> Option<Downloader> {
        self.first(VIDEO).cloned().map(Downloader::new)
    }
}

impl From<Vec<Plugin>> for Local {
    fn from(plugins: Vec<Plugin>) -> Self {
        Self(plugins)
    }
}

/// How long Mint waits for an answer of a catalog, and for the next bytes of a song.
const ANSWER: Duration = Duration::from_secs(15);
const SILENCE: Duration = Duration::from_secs(60);
/// A song has few attempts, so a plugin that is just restarting must not cost it one.
const PATIENCE: Duration = Duration::from_secs(10);

/// One running plugin. Cheap to clone.
#[derive(Clone)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    does: Vec<String>,
    url: Url,
    bearer: HeaderValue,
    http: Client,
    pub(crate) manifest: Option<PathBuf>,
    pub(crate) maker: Option<String>,
    pub(crate) places: Places,
}

impl fmt::Debug for Plugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plugin")
            .field("id", &self.id)
            .field("does", &self.does)
            .finish_non_exhaustive()
    }
}

/// Why a plugin gave no answer. All of it passes, so none of it says anything about a song.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unreachable {
    Transport,
    Timeout,
    ResponseTooLarge,
    InvalidResponse,
}

impl fmt::Display for Unreachable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Transport => "the plugin could not be reached",
            Self::Timeout => "the plugin did not answer in time",
            Self::ResponseTooLarge => "the plugin's answer exceeded the limit",
            Self::InvalidResponse => "the plugin gave an invalid answer",
        })
    }
}

impl std::error::Error for Unreachable {}

impl From<Unreachable> for music::Error {
    fn from(reason: Unreachable) -> Self {
        match reason {
            Unreachable::Transport => Self::Transport,
            Unreachable::Timeout => Self::Timeout,
            Unreachable::ResponseTooLarge => Self::ResponseTooLarge,
            Unreachable::InvalidResponse => Self::InvalidResponse,
        }
    }
}

impl From<Unreachable> for download::Error {
    fn from(reason: Unreachable) -> Self {
        match reason {
            Unreachable::Transport => Self::Transport,
            Unreachable::Timeout => Self::Timeout,
            // Not `TooLarge`: that one is about the song and final.
            Unreachable::ResponseTooLarge | Unreachable::InvalidResponse => Self::InvalidResponse,
        }
    }
}

impl From<reqwest::Error> for Unreachable {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else {
            Self::Transport
        }
    }
}

impl Plugin {
    pub fn new(
        id: &str,
        name: &str,
        url: &str,
        token: &str,
        does: Vec<String>,
    ) -> Result<Self, String> {
        let bad = |what: &str| format!("the plugin {id:?} has an invalid {what}");
        let url = Url::parse(url)
            .ok()
            .filter(|url| {
                url.scheme() == "http"
                    && url.port().is_some()
                    && url.path() == "/"
                    && url.query().is_none()
                    && matches!(url.host(), Some(Host::Ipv4(ip)) if ip.is_loopback())
            })
            .ok_or_else(|| bad("address"))?;
        if token.is_empty() {
            return Err(bad("token"));
        }
        let mut bearer =
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| bad("token"))?;
        bearer.set_sensitive(true);
        let http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(5))
            // A connection kept from before a plugin restarted would fail the next request.
            .pool_max_idle_per_host(0)
            .build()
            .map_err(|_| bad("client"))?;
        Ok(Self {
            id: id.into(),
            name: name.into(),
            does,
            url,
            bearer,
            http,
            manifest: None,
            maker: None,
            places: Places::default(),
        })
    }

    pub fn does(&self, what: &str) -> bool {
        self.does.iter().any(|known| known == what)
    }

    /// Whether it connects Mint with other apps and does nothing else that this Mint knows.
    pub fn only_links(&self) -> bool {
        self.does(LINK) && ![MUSIC, DOWNLOAD, VIDEO, CATALOG, FEATURE, IMPORT].iter().any(|what| self.does(what))
    }

    pub fn places(&self) -> &Places {
        &self.places
    }

    /// Asks one of its own calls, and gives back whatever it says. `headers` are the few that matter for media.
    pub async fn call(&self, path: &str, question: &serde_json::Value, headers: &[(&'static str, &str)], limit: Duration) -> Result<Reply, Unreachable> {
        let mut request = self.http.post(self.at(&format!("feature/call/{path}"))).json(question);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = timeout(limit, self.send_any(request, Duration::from_secs(3))).await.map_err(|_| Unreachable::Timeout)??;
        Ok(Reply(response))
    }

    pub async fn about(&self) -> Result<About, Unreachable> {
        let ask = async {
            let response = self
                .send(self.http.get(self.at("about")), Duration::ZERO)
                .await?;
            body(response).await
        };
        timeout(Duration::from_secs(10), ask)
            .await
            .unwrap_or(Err(Unreachable::Timeout))
    }

    fn at(&self, path: &str) -> Url {
        let mut url = self.url.clone();
        url.set_path(&format!("/v2/{path}"));
        url
    }

    /// Starts a request. A plugin that is just restarting gets `patience` to come back.
    pub(crate) async fn post(
        &self,
        path: &str,
        question: &impl Serialize,
        patience: Duration,
    ) -> Result<Response, Unreachable> {
        self.send(self.http.post(self.at(path)).json(question), patience)
            .await
    }

    /// The same, whatever the plugin says to it.
    pub(crate) async fn post_any(&self, path: &str, question: &impl Serialize, patience: Duration) -> Result<Response, Unreachable> {
        self.send_any(self.http.post(self.at(path)).json(question), patience).await
    }

    /// What a plugin with a catalog has at one of its own addresses. Those name `catalog::HOME`.
    async fn own(&self, url: &Url, patience: Duration) -> Result<Response, Failure> {
        if !Self::owns(url) {
            return Err(Unreachable::InvalidResponse.into());
        }
        let mut at = self.url.clone();
        at.set_path(url.path());
        at.set_query(url.query());
        let response = self.send_any(self.http.get(at), patience).await?;
        match response.status() {
            StatusCode::OK => Ok(response),
            StatusCode::NOT_FOUND => Err(Failure::Missing),
            _ => Err(Unreachable::Transport.into()),
        }
    }

    pub(crate) async fn own_bytes(&self, url: &Url, limit: usize) -> Result<Vec<u8>, Failure> {
        let ask = async { Ok(bytes(self.own(url, Duration::ZERO).await?, limit).await?) };
        timeout(ANSWER, ask)
            .await
            .unwrap_or(Err(Unreachable::Timeout.into()))
    }

    pub(crate) async fn own_audio(&self, url: &Url) -> Result<Audio, Failure> {
        let response = timeout(SILENCE, self.own(url, PATIENCE))
            .await
            .map_err(|_| Unreachable::Timeout)??;
        if response.content_length().is_some_and(|size| size > catalog::MAX_AUDIO) {
            return Err(Unreachable::ResponseTooLarge.into());
        }
        Ok(Audio { response, read: 0 })
    }

    async fn send(
        &self,
        request: RequestBuilder,
        patience: Duration,
    ) -> Result<Response, Unreachable> {
        let response = self.send_any(request, patience).await?;
        if response.status() != StatusCode::OK {
            return Err(Unreachable::Transport);
        }
        Ok(response)
    }

    async fn send_any(
        &self,
        request: RequestBuilder,
        patience: Duration,
    ) -> Result<Response, Unreachable> {
        let mut request = request
            .header(AUTHORIZATION, self.bearer.clone())
            .header(PROTOCOL_HEADER, PROTOCOL);
        if is_background() {
            request = request.header(PRIORITY_HEADER, BACKGROUND);
        }
        let started = Instant::now();
        loop {
            let attempt = request.try_clone().ok_or(Unreachable::Transport)?;
            match attempt.send().await {
                Ok(response) => return Ok(response),
                // Nothing has reached the plugin yet, so asking again repeats no work.
                Err(error) if error.is_connect() && started.elapsed() < patience => {
                    sleep(Duration::from_millis(100)).await;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// One question with one JSON answer.
    pub(crate) async fn ask<T, E>(
        &self,
        path: &str,
        question: &impl Serialize,
        patience: Duration,
        limit: Duration,
    ) -> Result<T, E>
    where
        T: DeserializeOwned,
        E: DeserializeOwned + From<Unreachable>,
    {
        let ask = async { body(self.post(path, question, patience).await?).await };
        match timeout(limit, ask).await.unwrap_or(Err(Unreachable::Timeout))? {
            Answer::Ok(value) => Ok(value),
            Answer::Error(error) => Err(error),
        }
    }
}

/// What a plugin said to one of its own calls.
#[derive(Debug)]
pub struct Reply(Response);

impl Reply {
    pub fn status(&self) -> u16 {
        self.0.status().as_u16()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.0.headers().get(name)?.to_str().ok()
    }

    pub fn size(&self) -> Option<u64> {
        self.0.content_length()
    }

    pub async fn bytes(self, limit: usize) -> Result<Vec<u8>, Unreachable> {
        timeout(SILENCE, bytes(self.0, limit)).await.unwrap_or(Err(Unreachable::Timeout))
    }

    /// The next bytes; None once all have arrived.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, Unreachable> {
        Ok(timeout(SILENCE, self.0.chunk()).await.map_err(|_| Unreachable::Timeout)??)
    }
}

/// A song on its way from a plugin. Dropping it tells the plugin to stop.
#[derive(Debug)]
pub struct Audio {
    response: Response,
    read: u64,
}

impl Audio {
    /// The size in bytes, if the plugin knew it beforehand.
    pub fn size(&self) -> Option<u64> {
        self.response.content_length()
    }

    /// The next bytes; None once all have arrived. A connection that breaks is an error.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, Unreachable> {
        let chunk = timeout(SILENCE, self.response.chunk())
            .await
            .map_err(|_| Unreachable::Timeout)??;
        self.read += chunk.as_ref().map_or(0, |chunk| chunk.len() as u64);
        if self.read > catalog::MAX_AUDIO {
            return Err(Unreachable::ResponseTooLarge);
        }
        Ok(chunk)
    }
}

pub(crate) async fn bytes(mut response: Response, limit: usize) -> Result<Vec<u8>, Unreachable> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > limit - bytes.len() {
            return Err(Unreachable::ResponseTooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn body<T: DeserializeOwned>(response: Response) -> Result<T, Unreachable> {
    serde_json::from_slice(&bytes(response, MAX_ANSWER).await?)
        .map_err(|_| Unreachable::InvalidResponse)
}
