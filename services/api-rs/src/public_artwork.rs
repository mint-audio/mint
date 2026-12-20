//! Bounded public artwork fallback for tracks without embedded art.
use super::*;
use axum::body::Bytes;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::Instant,
};

const MAX_IMAGE: usize = 4 * 1024 * 1024;
const MAX_MISSED: usize = 4096;
const MAX_ARTIST_ENTRIES: usize = 1024;
const MAX_IN_FLIGHT: usize = 64;
const MAX_REDIRECTS: usize = 5;
const MAX_CATALOG_BODY: usize = 512 * 1024;
const MAX_URL: usize = 2048;
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const CATALOG_TIMEOUT: Duration = Duration::from_secs(8);
/// Upper bound for one request's whole public fallback chain so artwork slots are released.
pub(crate) const CHAIN_TIMEOUT: Duration = Duration::from_secs(12);
const POSITIVE_TTL: Duration = Duration::from_secs(3600);
const NEGATIVE_TTL: Duration = Duration::from_secs(24 * 3600);
const TRANSIENT_TTL: Duration = Duration::from_secs(30);
const USER_AGENT: &str = "Mint/3.5 (https://github.com/mint-audio/mint)";
pub(crate) const CACHE_CONTROL: &str = "public, max-age=3600, stale-while-revalidate=86400";

const ARTIST_HOSTS: [&str; 4] = [
    "lh3.googleusercontent.com",
    "yt3.ggpht.com",
    "yt3.googleusercontent.com",
    "i.ytimg.com",
];

fn allowed_host(host: &str) -> bool {
    matches!(host, "coverartarchive.org" | "archive.org")
        || ARTIST_HOSTS.contains(&host)
        || host
            .strip_suffix(".archive.org")
            .is_some_and(|label| !label.is_empty() && !label.starts_with('.'))
}

/// Accepts only credential-free, default-port https URLs on the artwork host allowlist.
pub(crate) fn allowed_url(value: &str) -> Option<url::Url> {
    if value.len() > MAX_URL {
        return None;
    }
    let mut url = url::Url::parse(value).ok()?;
    let host = match url.host()? {
        url::Host::Domain(host) => host.to_owned(),
        _ => return None,
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !allowed_host(&host)
    {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

/// A picture as the music provider names it, which apps may ask for by address.
pub(crate) fn provider_url(value: &str) -> Option<url::Url> {
    allowed_url(value).filter(|url| url.host_str().is_some_and(|host| ARTIST_HOSTS.contains(&host)))
}

fn valid_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn valid_artist_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        && id.strip_prefix("MPLA").unwrap_or(id).starts_with("UC")
}

/// Public album artwork sources in fallback order.
pub(crate) fn album_candidates(
    artwork_url: Option<&str>,
    release_group: Option<&str>,
    video: Option<&str>,
) -> Vec<url::Url> {
    let mut urls = Vec::new();
    if let Some(url) = artwork_url.and_then(allowed_url) {
        urls.push(url);
    }
    if let Some(id) = release_group.and_then(|id| Uuid::parse_str(id).ok()) {
        urls.extend(allowed_url(&format!(
            "https://coverartarchive.org/release-group/{}/front-500",
            id.hyphenated()
        )));
    }
    if let Some(id) = video.filter(|id| valid_video_id(id)) {
        // Not every video has the large one.
        urls.extend(["maxresdefault", "hqdefault"].iter().filter_map(|size| allowed_url(&format!("https://i.ytimg.com/vi/{id}/{size}.jpg"))));
    }
    let mut unique = Vec::with_capacity(urls.len());
    for url in urls {
        if !unique.contains(&url) {
            unique.push(url);
        }
    }
    unique
}

pub(crate) fn raster_type(bytes: &[u8]) -> Option<&'static str> {
    ["image/png", "image/jpeg", "image/gif", "image/webp"]
        .into_iter()
        .find(|mime| valid_artwork_bytes(bytes, mime, MAX_IMAGE))
}

pub(crate) struct PublicImage {
    pub(crate) bytes: Bytes,
    pub(crate) content_type: &'static str,
    pub(crate) etag: String,
}

impl PublicImage {
    fn new(bytes: Bytes) -> Option<Self> {
        let content_type = raster_type(&bytes)?;
        let etag = format!("\"{}\"", hex::encode(Sha256::digest(&bytes)));
        Some(Self { bytes, content_type, etag })
    }
}

#[derive(Clone)]
pub(crate) enum Fetch<T> {
    Found(T),
    Missing,
    Unavailable,
}

impl<T> Fetch<T> {
    fn ttl(&self) -> Duration {
        match self {
            Fetch::Found(_) => POSITIVE_TTL,
            Fetch::Missing => NEGATIVE_TTL,
            Fetch::Unavailable => TRANSIENT_TTL,
        }
    }
}

struct Entry<V> {
    value: V,
    size: usize,
    expires: Instant,
    used: u64,
}

struct Lru<V> {
    map: HashMap<String, Entry<V>>,
    bytes: usize,
    tick: u64,
    max_entries: usize,
    max_bytes: usize,
}

impl<V: Clone> Lru<V> {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            map: HashMap::new(),
            bytes: 0,
            tick: 0,
            max_entries,
            max_bytes,
        }
    }

    fn get(&mut self, key: &str) -> Option<V> {
        if self
            .map
            .get(key)
            .is_some_and(|entry| entry.expires <= Instant::now())
        {
            self.remove(key);
            return None;
        }
        self.tick += 1;
        let entry = self.map.get_mut(key)?;
        entry.used = self.tick;
        Some(entry.value.clone())
    }

    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.map.remove(key) {
            self.bytes -= entry.size;
        }
    }

    fn put(&mut self, key: String, value: V, size: usize, ttl: Duration) {
        self.remove(&key);
        if size > self.max_bytes {
            return;
        }
        while self.map.len() >= self.max_entries || self.bytes + size > self.max_bytes {
            let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.remove(&oldest);
        }
        self.tick += 1;
        self.bytes += size;
        self.map.insert(
            key,
            Entry {
                value,
                size,
                expires: Instant::now() + ttl,
                used: self.tick,
            },
        );
    }
}

type Flights = Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>;

/// Removes the single-flight slot once its last participant finishes or is cancelled.
struct Flight<'a> {
    flights: &'a Flights,
    key: String,
    lock: Arc<tokio::sync::Mutex<()>>,
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        let mut flights = self.flights.lock().unwrap_or_else(|e| e.into_inner());
        if Arc::strong_count(&self.lock) <= 2 {
            flights.remove(&self.key);
        }
    }
}

pub(crate) struct PublicArtwork {
    client: reqwest::Client,
    catalog: Option<url::Url>,
    images: mint_cache::Cache,
    missed: Mutex<Lru<Fetch<Arc<PublicImage>>>>,
    artists: Mutex<Lru<Fetch<url::Url>>>,
    flights: Flights,
    plain_http: bool,
}

fn catalog_origin(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(FETCH_TIMEOUT)
        .user_agent(USER_AGENT)
}

/// The process-wide fetcher, or `None` when no HTTP client could be built.
pub(crate) fn shared() -> Option<&'static PublicArtwork> {
    static SHARED: OnceLock<Option<PublicArtwork>> = OnceLock::new();
    SHARED
        .get_or_init(|| {
            let catalog = std::env::var("MINT_CATALOG_URL")
                .ok()
                .and_then(|value| catalog_origin(&value));
            Some(PublicArtwork::new(
                client_builder().build().ok()?,
                catalog,
                super::kept::kept().clone(),
                false,
            ))
        })
        .as_ref()
}

/// What a fetch needs, apart from the cache, so that it can go on after the request that started it.
struct Fetcher {
    client: reqwest::Client,
    plain_http: bool,
}

impl Fetcher {
    fn wire_url(&self, url: &url::Url) -> url::Url {
        let mut wire = url.clone();
        if self.plain_http {
            let _ = wire.set_scheme("http");
        }
        wire
    }

    async fn fetch_image(&self, mut url: url::Url) -> Fetch<Bytes> {
        for _ in 0..=MAX_REDIRECTS {
            let Ok(mut response) = self
                .client
                .get(self.wire_url(&url))
                .header(header::ACCEPT, "image/*")
                .send()
                .await
            else {
                return Fetch::Unavailable;
            };
            let status = response.status();
            if status.is_redirection() {
                let Some(next) = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| url.join(value).ok())
                    .and_then(|value| allowed_url(value.as_str()))
                else {
                    return Fetch::Missing;
                };
                url = next;
                continue;
            }
            if status.as_u16() == 429 || status.is_server_error() {
                return Fetch::Unavailable;
            }
            if !status.is_success()
                || response
                    .content_length()
                    .is_some_and(|length| length > MAX_IMAGE as u64)
            {
                return Fetch::Missing;
            }
            let mut body = Vec::new();
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) if body.len() + chunk.len() <= MAX_IMAGE => {
                        body.extend_from_slice(&chunk)
                    }
                    Ok(Some(_)) => return Fetch::Missing,
                    Ok(None) => break,
                    Err(_) => return Fetch::Unavailable,
                }
            }
            return if raster_type(&body).is_some() { Fetch::Found(Bytes::from(body)) } else { Fetch::Missing };
        }
        Fetch::Missing
    }
}

impl PublicArtwork {
    fn new(client: reqwest::Client, catalog: Option<url::Url>, images: mint_cache::Cache, plain_http: bool) -> Self {
        Self {
            client,
            catalog,
            images,
            missed: Mutex::new(Lru::new(MAX_MISSED, usize::MAX)),
            artists: Mutex::new(Lru::new(MAX_ARTIST_ENTRIES, usize::MAX)),
            flights: Mutex::new(HashMap::new()),
            plain_http,
        }
    }

    /// Routes the given allowlisted hostnames to a local plain-HTTP server.
    #[cfg(test)]
    pub(crate) fn for_test(port: u16, catalog: Option<url::Url>, hosts: &[&str]) -> Self {
        let mut builder = client_builder();
        for host in hosts {
            builder = builder.resolve(host, SocketAddr::from(([127, 0, 0, 1], port)));
        }
        Self::new(builder.build().unwrap(), catalog, mint_cache::Cache::default(), true)
    }

    fn flight(&self, key: String) -> Option<Flight<'_>> {
        let mut flights = self.flights.lock().unwrap_or_else(|e| e.into_inner());
        if !flights.contains_key(&key) && flights.len() >= MAX_IN_FLIGHT {
            return None;
        }
        let lock = flights.entry(key.clone()).or_default().clone();
        Some(Flight {
            flights: &self.flights,
            key,
            lock,
        })
    }

    fn missed(&self, key: &str) -> Option<Fetch<Arc<PublicImage>>> {
        self.missed.lock().unwrap_or_else(|e| e.into_inner()).get(key)
    }

    /// One allowlisted image: from what Mint keeps, or fetched once for everyone who asks. That there is none is
    /// remembered too, for a shorter time.
    pub(crate) async fn image(&self, url: &url::Url) -> Fetch<Arc<PublicImage>> {
        // Stills of videos come in a black frame, which nobody wants on a cover.
        let still = url.host_str() == Some("i.ytimg.com");
        let key = format!("{}:{url}", if still { "still" } else { "picture" });
        if let Some(missed) = self.missed(&key) {
            return missed;
        }
        let fetcher = Fetcher { client: self.client.clone(), plain_http: self.plain_http };
        let wanted = url.clone();
        let kept = self.images.get(&super::kept::PICTURES, &key, || async move {
            match timeout(FETCH_TIMEOUT, fetcher.fetch_image(wanted)).await.unwrap_or(Fetch::Unavailable) {
                Fetch::Found(body) if still => {
                    let framed = body.clone();
                    Ok(tokio::task::spawn_blocking(move || super::looks::unframed(&framed)).await.ok().flatten().map_or(body, Bytes::from))
                }
                Fetch::Found(body) => Ok(body),
                Fetch::Missing => Err(Fetch::Missing),
                Fetch::Unavailable => Err(Fetch::Unavailable),
            }
        });
        let missed = match kept.await {
            Ok(bytes) => match PublicImage::new(bytes) {
                Some(image) => return Fetch::Found(Arc::new(image)),
                None => Fetch::Missing,
            },
            Err(missed) => missed,
        };
        let ttl = missed.ttl();
        self.missed.lock().unwrap_or_else(|e| e.into_inner()).put(key, missed.clone(), 0, ttl);
        missed
    }

    /// Tries each candidate in order; reports `Unavailable` only if a transient failure hid art.
    pub(crate) async fn first_image(&self, urls: &[url::Url]) -> Fetch<Arc<PublicImage>> {
        let mut transient = false;
        for url in urls {
            match self.image(url).await {
                Fetch::Found(image) => return Fetch::Found(image),
                Fetch::Unavailable => transient = true,
                Fetch::Missing => {}
            }
        }
        if transient {
            Fetch::Unavailable
        } else {
            Fetch::Missing
        }
    }

    /// Resolves the track's first artist of the music plugin and fetches its catalog thumbnail.
    pub(crate) async fn artist_image(&self, db: &PgPool, track: Uuid) -> Fetch<Arc<PublicImage>> {
        let ids = match timeout(
            IO_TIMEOUT,
            sqlx::query_scalar::<_, Option<serde_json::Value>>(
                "SELECT source_snapshot->'artist_ids' FROM acquisition_jobs WHERE track_id=$1",
            )
            .bind(track)
            .fetch_optional(db),
        )
        .await
        {
            Ok(Ok(ids)) => ids.flatten(),
            _ => return Fetch::Unavailable,
        };
        let Some(id) = ids.as_ref().and_then(|ids| ids.as_array()).and_then(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str())
                .find(|id| valid_artist_id(id))
        }) else {
            return Fetch::Missing;
        };
        match self.artist_thumbnail(id).await {
            Fetch::Found(url) => self.image(&url).await,
            _ => Fetch::Missing,
        }
    }

    fn cached_artist(&self, id: &str) -> Option<Fetch<url::Url>> {
        self.artists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
    }

    async fn artist_thumbnail(&self, id: &str) -> Fetch<url::Url> {
        let Some(catalog) = &self.catalog else {
            return Fetch::Missing;
        };
        if let Some(hit) = self.cached_artist(id) {
            return hit;
        }
        let Some(flight) = self.flight(format!("artist:{id}")) else {
            return Fetch::Unavailable;
        };
        let _guard = flight.lock.lock().await;
        if let Some(hit) = self.cached_artist(id) {
            return hit;
        }
        let result = timeout(CATALOG_TIMEOUT, self.query_thumbnail(catalog, id))
            .await
            .unwrap_or(Fetch::Unavailable);
        let size = match &result {
            Fetch::Found(url) => url.as_str().len(),
            _ => 0,
        };
        self.artists.lock().unwrap_or_else(|e| e.into_inner()).put(
            id.to_owned(),
            result.clone(),
            size,
            result.ttl(),
        );
        result
    }

    async fn query_thumbnail(&self, catalog: &url::Url, id: &str) -> Fetch<url::Url> {
        let Ok(url) = catalog.join(&format!("/v1/ytmusic/artists/{id}")) else {
            return Fetch::Missing;
        };
        let Ok(mut response) = self
            .client
            .get(url)
            .header(header::ACCEPT, "application/json")
            .timeout(CATALOG_TIMEOUT)
            .send()
            .await
        else {
            return Fetch::Unavailable;
        };
        let status = response.status();
        if status.as_u16() == 429 || status.is_server_error() {
            return Fetch::Unavailable;
        }
        if !status.is_success() {
            return Fetch::Missing;
        }
        let mut body = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) if body.len() + chunk.len() <= MAX_CATALOG_BODY => {
                    body.extend_from_slice(&chunk)
                }
                Ok(Some(_)) => return Fetch::Missing,
                Ok(None) => break,
                Err(_) => return Fetch::Unavailable,
            }
        }
        serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|artist| {
                artist
                    .get("thumbnail_url")
                    .and_then(|value| value.as_str())
                    .and_then(allowed_url)
            })
            .filter(|url| {
                url.host_str()
                    .is_some_and(|host| ARTIST_HOSTS.contains(&host))
            })
            .map_or(Fetch::Missing, Fetch::Found)
    }
}

#[cfg(test)]
#[path = "public_artwork_tests.rs"]
mod tests;
