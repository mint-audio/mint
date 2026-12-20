//! Pluggable, ordered lyrics provider chain whose outcomes are kept.
//!
//! Providers use only public or officially keyed APIs: the music plugin through the catalog
//! service, LRCLIB, Lyrics.ovh and (with an operator API key) the official Musixmatch API.
use super::*;
use mint_cache::stats::{count, Outcome};
use serde_json::{json, Value};
use std::sync::OnceLock;
use tokio::time::Instant;

pub(super) const USER_AGENT: &str = "Mint (https://github.com/mint-audio/mint)";
/// Matches the web/native client schema limit for each lyrics text field.
const MAX_TEXT_BYTES: usize = 100_000;
const MAX_BODY: usize = 2 * 1024 * 1024;
const CHAIN_DEADLINE: Duration = Duration::from_secs(8);
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(5);
const DURATION_TOLERANCE_SEC: f64 = 3.0;
const MAX_CONCURRENT_LOOKUPS: usize = 16;
const DEFAULT_CHAIN: &str = "ytmusic,lrclib,lyricsovh";

pub(super) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What a provider is asked about: the indexed track's own metadata.
#[derive(Clone, Debug, Default)]
pub(super) struct LyricsQuery {
    pub video_id: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_sec: Option<u32>,
    /// What the music plugin calls itself, for the credit of the lyrics it finds.
    pub catalog: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct ProviderLyrics {
    pub plain: Option<String>,
    pub synced_lrc: Option<String>,
    #[serde(default)]
    pub instrumental: bool,
    /// Display attribution, e.g. `LRCLIB` or `{plugin name} · LyricFind`.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copyright: Option<String>,
    /// Licensor-required tracking pixel (Musixmatch), loaded by the client that displays lyrics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_url: Option<String>,
}

impl ProviderLyrics {
    fn synced(&self) -> bool {
        self.synced_lrc.is_some()
    }

    fn usable(&self) -> bool {
        self.instrumental || self.synced_lrc.is_some() || self.plain.is_some()
    }

    /// Bound text fields and drop empty ones; `None` when nothing usable remains.
    fn normalized(mut self) -> Option<Self> {
        let clean = |text: Option<String>| {
            text.map(|text| text.replace("\r\n", "\n").trim().to_owned())
                .filter(|text| !text.is_empty() && text.len() <= MAX_TEXT_BYTES)
        };
        self.plain = clean(self.plain);
        self.synced_lrc = clean(self.synced_lrc).filter(|lrc| lrc_has_timestamps(lrc));
        self.copyright = self.copyright.and_then(|text| bounded_line(&text, 500));
        self.usable().then_some(self)
    }
}

/// Provider failures are deliberately opaque; they only stop negative caching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProviderFailed;

pub(super) trait LyricsProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn lookup<'a>(
        &'a self,
        query: &'a LyricsQuery,
    ) -> BoxFuture<'a, Result<Option<ProviderLyrics>, ProviderFailed>>;
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub(super) enum ChainOutcome {
    Found(ProviderLyrics),
    NotFound,
    /// At least one provider failed or timed out and nothing was found; never cached.
    #[serde(skip)]
    Failed,
}

/// Query providers in order. The first synced result wins immediately; otherwise the first
/// plain (or instrumental) result. One provider failing never fails the chain.
pub(super) async fn run_chain(
    providers: &[Box<dyn LyricsProvider>],
    query: &LyricsQuery,
    deadline: Instant,
    per_provider: Duration,
) -> ChainOutcome {
    let mut best: Option<ProviderLyrics> = None;
    let mut failed = false;
    for provider in providers {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            failed = true;
            break;
        }
        match timeout(per_provider.min(remaining), provider.lookup(query)).await {
            Ok(Ok(Some(found))) => {
                let Some(found) = found.normalized() else {
                    continue;
                };
                if found.synced() {
                    return ChainOutcome::Found(found);
                }
                best.get_or_insert(found);
            }
            Ok(Ok(None)) => {}
            Ok(Err(ProviderFailed)) | Err(_) => failed = true,
        }
    }
    match best {
        Some(found) => ChainOutcome::Found(found),
        None if failed => ChainOutcome::Failed,
        None => ChainOutcome::NotFound,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProviderKind {
    Catalog,
    Lrclib,
    LyricsOvh,
    Musixmatch,
}

/// `MINT_LYRICS_PROVIDER=off` disables everything; `MINT_LYRICS_PROVIDERS` orders the chain.
/// Unknown names are ignored; `musixmatch` is skipped without an API key.
pub(super) fn parse_chain(
    provider: Option<&str>,
    providers: Option<&str>,
    musixmatch_key: Option<&str>,
) -> Vec<ProviderKind> {
    if provider.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "none" | "disabled"
        )
    }) {
        return Vec::new();
    }
    let list = providers
        .map(str::trim)
        .filter(|list| !list.is_empty())
        .unwrap_or(DEFAULT_CHAIN);
    let mut chain = Vec::new();
    for name in list.split(',') {
        let kind = match name.trim().to_ascii_lowercase().as_str() {
            "catalog" | "ytmusic" | "youtube" | "youtubemusic" => ProviderKind::Catalog,
            "lrclib" => ProviderKind::Lrclib,
            "lyricsovh" | "lyrics.ovh" => ProviderKind::LyricsOvh,
            "musixmatch" if musixmatch_key.is_some_and(valid_api_key) => ProviderKind::Musixmatch,
            _ => continue,
        };
        if !chain.contains(&kind) {
            chain.push(kind);
        }
    }
    chain
}

fn valid_api_key(key: &str) -> bool {
    (8..=128).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric())
}

struct Chain {
    key: String,
    providers: Vec<Box<dyn LyricsProvider>>,
}

fn chain() -> &'static Chain {
    static CHAIN: OnceLock<Chain> = OnceLock::new();
    CHAIN.get_or_init(|| {
        let env = |name: &str| std::env::var(name).ok();
        // Unit/integration tests never reach the network unless explicitly configured.
        let provider = env("MINT_LYRICS_PROVIDER").or(cfg!(test).then(|| "off".to_owned()));
        let musixmatch_key = env("MINT_MUSIXMATCH_API_KEY");
        let kinds = parse_chain(
            provider.as_deref(),
            env("MINT_LYRICS_PROVIDERS").as_deref(),
            musixmatch_key.as_deref(),
        );
        let http = http_client();
        let providers = kinds
            .iter()
            .filter_map(|kind| {
                let provider: Box<dyn LyricsProvider> = match kind {
                    ProviderKind::Catalog => Box::new(Catalog),
                    ProviderKind::Lrclib => Box::new(Lrclib {
                        http: http.clone()?,
                    }),
                    ProviderKind::LyricsOvh => Box::new(LyricsOvh {
                        http: http.clone()?,
                    }),
                    ProviderKind::Musixmatch => Box::new(Musixmatch {
                        http: http.clone()?,
                        key: musixmatch_key.clone()?,
                    }),
                };
                Some(provider)
            })
            .chain(plugins::on().then(|| Box::new(plugins::Lyrics) as Box<dyn LyricsProvider>).filter(|_| !kinds.is_empty()))
            .collect::<Vec<_>>();
        Chain {
            key: providers
                .iter()
                .map(|provider| provider.name())
                .collect::<Vec<_>>()
                .join(","),
            providers,
        }
    })
}

fn http_client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::limited(2))
        .connect_timeout(Duration::from_secs(4))
        .timeout(PROVIDER_TIMEOUT)
        .build()
        .ok()
}

pub(super) fn enabled() -> bool {
    !chain().providers.is_empty()
}

/// Asks the providers, past the cache.
pub(super) async fn look_up(query: &LyricsQuery) -> ChainOutcome {
    run_chain(&chain().providers, query, Instant::now() + CHAIN_DEADLINE, PROVIDER_TIMEOUT).await
}

/// Cached chain lookup for one track; `None` when the provider layer is disabled.
pub(super) async fn lookup(
    state: &State,
    track: Uuid,
    query: &LyricsQuery,
) -> Option<ChainOutcome> {
    static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let chain = chain();
    if chain.providers.is_empty() {
        return None;
    }
    // With the video, so that a song whose version was swapped gets new lyrics.
    let video = query.video_id.as_deref().unwrap_or_default();
    let key = format!("lyrics:{}:{track}:{video}", chain.key);
    let none = format!("no-{key}");
    let cache = kept::kept();
    if cache.fresh(&kept::NO_LYRICS, &none).is_some() || cache.load(&kept::NO_LYRICS, &none).await && cache.fresh(&kept::NO_LYRICS, &none).is_some() {
        count(kept::NO_LYRICS.name, Outcome::Hit);
        return Some(ChainOutcome::NotFound);
    }
    let slots = SLOTS.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_LOOKUPS)));
    let (slots, db, query) = (slots.clone(), state.db.clone(), query.clone());
    let found = cache.get(&kept::LYRICS, &key, || async move {
        let Ok(_permit) = slots.try_acquire_owned() else {
            return Err(ChainOutcome::Failed);
        };
        let outcome = look_up(&query).await;
        if !matches!(outcome, ChainOutcome::Failed) {
            lyrics_search::store(&db, track, &outcome).await;
        }
        match &outcome {
            ChainOutcome::Found(_) => serde_json::to_vec(&outcome).map(Into::into).map_err(|_| ChainOutcome::Failed),
            _ => Err(outcome),
        }
    });
    Some(match found.await {
        Ok(body) => serde_json::from_slice(&body).unwrap_or(ChainOutcome::Failed),
        Err(outcome) => {
            if matches!(outcome, ChainOutcome::NotFound) {
                cache.store(none, Vec::new().into());
            }
            outcome
        }
    })
}

/// Response body for a provider outcome. `lyrics.source` stays within the values older
/// clients accept; the top-level `source` carries the full attribution.
pub(super) fn outcome_payload(outcome: &ChainOutcome, offset: i32, admin: bool) -> Value {
    match outcome {
        ChainOutcome::Found(found) => {
            let mut lyrics = json!({"instrumental": found.instrumental,
                "plainLyrics": found.plain, "syncedLyrics": found.synced_lrc});
            if matches!(found.source.as_str(), "LRCLIB" | "Lyrics.ovh") {
                lyrics["source"] = found.source.clone().into();
            }
            let mut body = json!({"lyrics": lyrics, "source": found.source,
                "offsetMs": offset, "admin": admin});
            if let Some(copyright) = &found.copyright {
                body["copyright"] = copyright.clone().into();
            }
            if let Some(url) = &found.tracking_url {
                body["trackingUrl"] = url.clone().into();
            }
            body
        }
        ChainOutcome::NotFound => json!({"lyrics": null, "alternatives": [],
            "warnings": ["No lyrics found for this song."], "offsetMs": offset, "admin": admin}),
        ChainOutcome::Failed => json!({"lyrics": null, "alternatives": [],
            "warnings": ["Lyrics could not be found right now. Try again later."],
            "offsetMs": offset, "admin": admin}),
    }
}

pub(super) async fn read_body(mut response: reqwest::Response) -> Result<Vec<u8>, ProviderFailed> {
    if response
        .content_length()
        .is_some_and(|size| size > MAX_BODY as u64)
    {
        return Err(ProviderFailed);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ProviderFailed)? {
        if chunk.len() > MAX_BODY - body.len() {
            return Err(ProviderFailed);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn bounded_line(text: &str, max_chars: usize) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty() && text.chars().count() <= max_chars).then_some(text)
}

fn lrc_has_timestamps(lrc: &str) -> bool {
    lrc.lines().any(|line| {
        let Some(rest) = line.trim_start().strip_prefix('[') else {
            return false;
        };
        let minutes = rest.bytes().take_while(u8::is_ascii_digit).count();
        minutes > 0
            && rest.as_bytes().get(minutes) == Some(&b':')
            && rest
                .as_bytes()
                .get(minutes + 1)
                .is_some_and(u8::is_ascii_digit)
    })
}

fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Title without trailing `(…)`/`[…]` qualifiers or ` - Remastered`-style suffixes.
fn core_title(title: &str) -> String {
    let mut title = title.trim();
    if let Some((head, _)) = title.split_once(" - ") {
        title = head;
    }
    let cut = title
        .find(['(', '['])
        .filter(|at| *at > 0)
        .unwrap_or(title.len());
    normalize(&title[..cut])
}

fn primary_artist(artist: &str) -> String {
    let lower = artist.to_lowercase();
    let cut = [",", " & ", " feat", " ft.", " x ", " and ", ";"]
        .iter()
        .filter_map(|sep| lower.find(sep))
        .min()
        .unwrap_or(lower.len());
    normalize(&lower[..cut])
}

fn names_match(query: &LyricsQuery, title: &str, artist: &str) -> bool {
    let wanted_title = core_title(&query.title);
    let wanted_artist = primary_artist(&query.artist);
    !wanted_title.is_empty()
        && !wanted_artist.is_empty()
        && core_title(title) == wanted_title
        && normalize(artist).contains(&wanted_artist)
}

fn duration_matches(expected: u32, actual: f64) -> bool {
    actual.is_finite() && (f64::from(expected) - actual).abs() <= DURATION_TOLERANCE_SEC
}

// ---- The music plugin's own lyrics (via the catalog service) ----

struct Catalog;

impl LyricsProvider for Catalog {
    fn name(&self) -> &'static str {
        "ytmusic"
    }

    fn lookup<'a>(
        &'a self,
        query: &'a LyricsQuery,
    ) -> BoxFuture<'a, Result<Option<ProviderLyrics>, ProviderFailed>> {
        Box::pin(async move {
            let Some(video_id) = query.video_id.as_deref().filter(|id| valid_video_id(id)) else {
                return Ok(None);
            };
            let Some(origin) = browser_catalog_search::catalog_origin() else {
                return Ok(None);
            };
            let (status, body) = catalog_get(origin, &format!("/v1/ytmusic/lyrics/{video_id}"))
                .await
                .map_err(|_| ProviderFailed)?;
            parse_catalog(status, &body, video_id, query.catalog.as_deref())
        })
    }
}

fn valid_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// A catalog with its lyrics turned off is "no result", not a failure.
pub(super) fn parse_catalog(
    status: u16,
    body: &[u8],
    video_id: &str,
    catalog: Option<&str>,
) -> Result<Option<ProviderLyrics>, ProviderFailed> {
    let value: Value = serde_json::from_slice(body).map_err(|_| ProviderFailed)?;
    if status == 503 && value["code"] == "ytmusic_disabled" {
        return Ok(None);
    }
    if status != 200 || value["source"] != "ytmusic" || value["video_id"] != video_id {
        return Err(ProviderFailed);
    }
    let lyrics = &value["lyrics"];
    if lyrics.is_null() {
        return Ok(None);
    }
    let text = |field: &str| lyrics[field].as_str().map(str::to_owned);
    let catalog = catalog.and_then(|name| bounded_line(name, 80));
    let source = match (catalog, text("attribution").and_then(|name| bounded_line(&name, 120))) {
        (Some(name), Some(licensor)) => format!("{name} · {licensor}"),
        (Some(name), None) => name,
        (None, Some(licensor)) => licensor,
        (None, None) => "Found by a plugin".to_owned(),
    };
    Ok(Some(ProviderLyrics {
        plain: text("plain"),
        synced_lrc: text("synced_lrc"),
        source,
        ..ProviderLyrics::default()
    }))
}

async fn catalog_get(origin: &url::Url, path: &str) -> Result<(u16, Vec<u8>), ()> {
    use tower::ServiceExt;
    let url = origin.join(path).map_err(|_| ())?;
    let mut endpoint = Endpoint::from_shared(origin.as_str().to_owned())
        .map_err(|_| ())?
        .connect_timeout(IO_TIMEOUT);
    if origin.scheme() == "https" {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(|_| ())?;
    }
    let channel = endpoint.connect().await.map_err(|_| ())?;
    let request = browser_catalog_search::catalog_request(&url)
        .body(tonic::body::empty_body())
        .map_err(|_| ())?;
    let response = channel.oneshot(request).await.map_err(|_| ())?;
    let status = response.status().as_u16();
    let body = to_bytes(Body::new(response.into_body()), 256 * 1024)
        .await
        .map_err(|_| ())?;
    Ok((status, body.to_vec()))
}

// ---- LRCLIB ----

struct Lrclib {
    http: reqwest::Client,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LrclibRecord {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

impl LrclibRecord {
    fn into_lyrics(self) -> ProviderLyrics {
        ProviderLyrics {
            plain: self.plain_lyrics,
            synced_lrc: self.synced_lyrics,
            instrumental: self.instrumental,
            source: "LRCLIB".to_owned(),
            ..ProviderLyrics::default()
        }
    }
}

/// Exact `/api/get` hit, accepted only within the duration tolerance.
pub(super) fn parse_lrclib_get(body: &[u8], duration: u32) -> Option<ProviderLyrics> {
    let record: LrclibRecord = serde_json::from_slice(body).ok()?;
    record
        .duration
        .is_some_and(|actual| duration_matches(duration, actual))
        .then(|| record.into_lyrics())
        .and_then(ProviderLyrics::normalized)
}

/// Best `/api/search` candidate: matching names and duration, synced before plain.
pub(super) fn parse_lrclib_search(body: &[u8], query: &LyricsQuery) -> Option<ProviderLyrics> {
    let duration = query.duration_sec?;
    let records: Vec<LrclibRecord> = serde_json::from_slice(body).ok()?;
    let mut candidates = records
        .into_iter()
        .take(50)
        .filter(|record| {
            record
                .duration
                .is_some_and(|actual| duration_matches(duration, actual))
                && names_match(query, &record.track_name, &record.artist_name)
        })
        .filter_map(|record| record.into_lyrics().normalized())
        .collect::<Vec<_>>();
    let synced = candidates.iter().position(ProviderLyrics::synced);
    match synced {
        Some(index) => Some(candidates.swap_remove(index)),
        None => candidates.into_iter().next(),
    }
}

impl LyricsProvider for Lrclib {
    fn name(&self) -> &'static str {
        "lrclib"
    }

    fn lookup<'a>(
        &'a self,
        query: &'a LyricsQuery,
    ) -> BoxFuture<'a, Result<Option<ProviderLyrics>, ProviderFailed>> {
        Box::pin(async move {
            let Some(duration) = query.duration_sec else {
                return Ok(None);
            };
            let mut exact = None;
            if let Some(album) = query.album.as_deref().filter(|a| !a.trim().is_empty()) {
                let response = self
                    .http
                    .get("https://lrclib.net/api/get")
                    .query(&[
                        ("track_name", query.title.as_str()),
                        ("artist_name", query.artist.as_str()),
                        ("album_name", album),
                        ("duration", &duration.to_string()),
                    ])
                    .send()
                    .await
                    .map_err(|_| ProviderFailed)?;
                match response.status().as_u16() {
                    200 => {
                        let body = read_body(response).await?;
                        exact = parse_lrclib_get(&body, duration);
                        if exact.as_ref().is_some_and(ProviderLyrics::synced) {
                            return Ok(exact);
                        }
                    }
                    404 => {}
                    _ => return Err(ProviderFailed),
                }
            }
            let response = self
                .http
                .get("https://lrclib.net/api/search")
                .query(&[
                    ("track_name", query.title.as_str()),
                    ("artist_name", query.artist.as_str()),
                ])
                .send()
                .await
                .map_err(|_| ProviderFailed)?;
            if !response.status().is_success() {
                return if exact.is_some() {
                    Ok(exact)
                } else {
                    Err(ProviderFailed)
                };
            }
            let body = read_body(response).await?;
            let found = parse_lrclib_search(&body, query);
            Ok(match found {
                Some(found) if found.synced() || exact.is_none() => Some(found),
                _ => exact,
            })
        })
    }
}

// ---- Lyrics.ovh (plain only) ----

struct LyricsOvh {
    http: reqwest::Client,
}

pub(super) fn parse_lyrics_ovh(
    status: u16,
    body: &[u8],
) -> Result<Option<ProviderLyrics>, ProviderFailed> {
    if status == 404 {
        return Ok(None);
    }
    if status != 200 {
        return Err(ProviderFailed);
    }
    let value: Value = serde_json::from_slice(body).map_err(|_| ProviderFailed)?;
    let Some(text) = value["lyrics"].as_str() else {
        return Ok(None);
    };
    let text = text.replace("\r\n", "\n");
    // Some entries begin with a French "Paroles de la chanson … par …" heading line.
    let text = match text.split_once('\n') {
        Some((first, rest)) if first.starts_with("Paroles de la chanson") => rest.to_owned(),
        _ => text,
    };
    Ok(ProviderLyrics {
        plain: Some(text),
        source: "Lyrics.ovh".to_owned(),
        ..ProviderLyrics::default()
    }
    .normalized())
}

impl LyricsProvider for LyricsOvh {
    fn name(&self) -> &'static str {
        "lyricsovh"
    }

    fn lookup<'a>(
        &'a self,
        query: &'a LyricsQuery,
    ) -> BoxFuture<'a, Result<Option<ProviderLyrics>, ProviderFailed>> {
        Box::pin(async move {
            let mut url =
                url::Url::parse("https://api.lyrics.ovh/v1/").map_err(|_| ProviderFailed)?;
            url.path_segments_mut()
                .map_err(|_| ProviderFailed)?
                .pop_if_empty()
                .push(query.artist.trim())
                .push(query.title.trim());
            let response = self
                .http
                .get(url)
                .send()
                .await
                .map_err(|_| ProviderFailed)?;
            let status = response.status().as_u16();
            let body = read_body(response).await?;
            parse_lyrics_ovh(status, &body)
        })
    }
}

// ---- Musixmatch (official API, operator key) ----

struct Musixmatch {
    http: reqwest::Client,
    key: String,
}

pub(super) fn parse_musixmatch(body: &[u8]) -> Result<Option<ProviderLyrics>, ProviderFailed> {
    let value: Value = serde_json::from_slice(body).map_err(|_| ProviderFailed)?;
    match value
        .pointer("/message/header/status_code")
        .and_then(Value::as_u64)
    {
        Some(200) => {}
        Some(404) => return Ok(None),
        _ => return Err(ProviderFailed),
    }
    let Some(lyrics) = value.pointer("/message/body/lyrics") else {
        return Ok(None);
    };
    let tracking_url = lyrics["pixel_tracking_url"]
        .as_str()
        .and_then(|url| url::Url::parse(url).ok())
        .filter(|url| {
            url.scheme() == "https"
                && url.host_str().is_some_and(|host| {
                    host == "musixmatch.com" || host.ends_with(".musixmatch.com")
                })
                && url.as_str().len() <= 2048
        })
        .map(String::from);
    Ok(ProviderLyrics {
        plain: lyrics["lyrics_body"].as_str().map(str::to_owned),
        instrumental: lyrics["instrumental"].as_u64() == Some(1),
        source: "Musixmatch".to_owned(),
        copyright: lyrics["lyrics_copyright"].as_str().map(str::to_owned),
        tracking_url,
        ..ProviderLyrics::default()
    }
    .normalized())
}

impl LyricsProvider for Musixmatch {
    fn name(&self) -> &'static str {
        "musixmatch"
    }

    fn lookup<'a>(
        &'a self,
        query: &'a LyricsQuery,
    ) -> BoxFuture<'a, Result<Option<ProviderLyrics>, ProviderFailed>> {
        Box::pin(async move {
            let response = self
                .http
                .get("https://api.musixmatch.com/ws/1.1/matcher.lyrics.get")
                .query(&[
                    ("format", "json"),
                    ("q_track", query.title.as_str()),
                    ("q_artist", query.artist.as_str()),
                    ("apikey", self.key.as_str()),
                ])
                .send()
                .await
                .map_err(|_| ProviderFailed)?;
            if !response.status().is_success() {
                return Err(ProviderFailed);
            }
            parse_musixmatch(&read_body(response).await?)
        })
    }
}

#[cfg(test)]
#[path = "lyrics_provider_tests.rs"]
mod tests;
