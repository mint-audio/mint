//! Spotify Web API track search. This module does not grant usage rights.
//!
//! Integration requires an explicit `UsageRightsConfirmed` acknowledgement after
//! verifying the applicable Spotify terms, application approval, data use, display,
//! retention and attribution requirements. Nothing here persists, combines, or
//! processes provider data with AI.

#![allow(unexpected_cfgs)]

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use reqwest::{header::RETRY_AFTER, Client, Response, StatusCode};
use serde::Deserialize;
use tokio::sync::{Mutex, Semaphore};

const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
const SEARCH_URL: &str = "https://api.spotify.com/v1/search";
const MAX_BODY: usize = 256 * 1024;
const MAX_TOKEN_BODY: usize = 16 * 1024;
const MAX_QUERY: usize = 256;
const MAX_FIELD: usize = 1000;
const MAX_ARTISTS: usize = 20;
const MAX_CONCURRENT: usize = 4;
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(60);

/// The caller asserts it has independently established rights for its intended use.
/// Constructing this value is not a legal determination or provider approval.
pub struct UsageRightsConfirmed(());
impl UsageRightsConfirmed {
    pub fn after_independent_verification() -> Self {
        Self(())
    }
}

/// Parse the operator's separate rights assertion; it is not provider approval.
pub fn usage_rights_setting(
    value: Option<&str>,
) -> Result<Option<UsageRightsConfirmed>, &'static str> {
    match value {
        None => Ok(None),
        Some(value) if value.eq_ignore_ascii_case("false") => Ok(None),
        Some(value) if value.eq_ignore_ascii_case("true") => {
            Ok(Some(UsageRightsConfirmed::after_independent_verification()))
        }
        Some(_) => Err("SPOTIFY_CATALOG_USAGE_AUTHORIZED must be true or false"),
    }
}

/// Credentials are supplied directly and are never logged or exposed by Debug.
pub struct Credentials {
    client_id: String,
    client_secret: String,
}
impl Credentials {
    pub fn new(client_id: String, client_secret: String) -> Result<Self, Error> {
        if !valid_credential(&client_id) || !valid_credential(&client_secret) {
            return Err(Error::Unconfigured);
        }
        Ok(Self {
            client_id,
            client_secret,
        })
    }
}
fn valid_credential(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value.bytes().all(|b| b.is_ascii_graphic() && b != b':')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Disabled,
    Unconfigured,
    InvalidInput,
    Capacity,
    Transport,
    Authentication,
    RateLimited { retry_after: Option<Duration> },
    Upstream { status: u16 },
    InvalidResponse,
    ResponseTooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artist {
    pub id: String,
    pub name: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Album {
    pub id: String,
    pub name: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: String,
    pub name: String,
    pub artists: Vec<Artist>,
    pub album: Album,
    pub duration_ms: u64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPage {
    pub tracks: Vec<Track>,
    pub total: u64,
    pub has_more: bool,
}

struct Token {
    value: String,
    valid_until: Instant,
}

struct Backoff {
    deadline: Option<Instant>,
    requested: Duration,
}

/// Clone to share one token cache and concurrency budget across callers.
#[derive(Clone)]
pub struct Spotify {
    inner: Arc<Inner>,
}
struct Inner {
    client: Client,
    credentials: Credentials,
    token_url: String,
    search_url: String,
    token: Mutex<Option<Token>>,
    backoff: Mutex<Option<Backoff>>,
    slots: Semaphore,
}

/// Provider configuration for the existing catalog search router.
/// Missing, invalid, or unauthorized credentials stay unavailable without egress.
#[derive(Clone)]
pub struct SearchAccess {
    client: Result<Spotify, Error>,
}

impl SearchAccess {
    /// Rights confirmation is an operator assertion, not Spotify approval.
    pub fn from_operator_credentials(
        rights: Option<UsageRightsConfirmed>,
        client_id: Option<String>,
        client_secret: Option<String>,
    ) -> Self {
        Self::configure(rights, client_id, client_secret, Spotify::new)
    }

    fn configure(
        rights: Option<UsageRightsConfirmed>,
        client_id: Option<String>,
        client_secret: Option<String>,
        make_client: impl FnOnce(
            Option<UsageRightsConfirmed>,
            Option<Credentials>,
        ) -> Result<Spotify, Error>,
    ) -> Self {
        let client = match (client_id, client_secret) {
            (Some(id), Some(secret)) => Credentials::new(id, secret)
                .and_then(|credentials| make_client(rights, Some(credentials))),
            _ => Err(Error::Unconfigured),
        };
        Self { client }
    }

    pub(crate) fn client(&self) -> Result<&Spotify, Error> {
        self.client.as_ref().map_err(Clone::clone)
    }

    #[cfg(test)]
    pub(crate) fn from_test_client(client: Spotify) -> Self {
        Self { client: Ok(client) }
    }

    // The supervisor's cross-crate test build opts into this compile-time fixture.
    // It can send only these synthetic credentials and only to a loopback listener.
    #[cfg(mint_spotify_test)]
    #[doc(hidden)]
    pub fn for_supervisor_test(
        rights: Option<UsageRightsConfirmed>,
        client_id: Option<String>,
        client_secret: Option<String>,
        address: std::net::SocketAddr,
    ) -> Self {
        Self::configure(rights, client_id, client_secret, |rights, credentials| {
            let credentials = credentials.ok_or(Error::Unconfigured)?;
            if credentials.client_id != "test-id" || credentials.client_secret != "test-secret" {
                return Err(Error::Unconfigured);
            }
            Spotify::loopback_fixture(rights, Some(credentials), address)
        })
    }
}

impl Spotify {
    /// `None` for rights or credentials fails closed. No network request is made here.
    pub fn new(
        rights: Option<UsageRightsConfirmed>,
        credentials: Option<Credentials>,
    ) -> Result<Self, Error> {
        Self::with_endpoints(rights, credentials, TOKEN_URL.into(), SEARCH_URL.into())
    }

    fn with_endpoints(
        rights: Option<UsageRightsConfirmed>,
        credentials: Option<Credentials>,
        token_url: String,
        search_url: String,
    ) -> Result<Self, Error> {
        rights.ok_or(Error::Disabled)?;
        let credentials = credentials.ok_or(Error::Unconfigured)?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| Error::Transport)?;
        Ok(Self {
            inner: Arc::new(Inner {
                client,
                credentials,
                token_url,
                search_url,
                token: Mutex::new(None),
                backoff: Mutex::new(None),
                slots: Semaphore::new(MAX_CONCURRENT),
            }),
        })
    }

    /// Test-only injection is constrained to an IP loopback socket, not a URL.
    #[cfg(test)]
    pub(crate) fn for_test(
        rights: Option<UsageRightsConfirmed>,
        credentials: Option<Credentials>,
        address: std::net::SocketAddr,
    ) -> Result<Self, Error> {
        Self::loopback_fixture(rights, credentials, address)
    }

    #[cfg(any(test, mint_spotify_test))]
    fn loopback_fixture(
        rights: Option<UsageRightsConfirmed>,
        credentials: Option<Credentials>,
        address: std::net::SocketAddr,
    ) -> Result<Self, Error> {
        if !address.ip().is_loopback() {
            return Err(Error::InvalidInput);
        }
        Self::with_endpoints(
            rights,
            credentials,
            format!("http://{address}/api/token"),
            format!("http://{address}/v1/search"),
        )
    }

    /// Searches only tracks; callers must apply any required provider display rules.
    /// Limit is 1..=10, query at most 256 UTF-8 bytes, and market a lowercase
    /// two-letter country code. Only the first page is returned.
    pub async fn search_tracks(
        &self,
        query: &str,
        limit: u8,
        market: &str,
    ) -> Result<SearchPage, Error> {
        if query.trim().is_empty()
            || query.len() > MAX_QUERY
            || query.chars().any(char::is_control)
            || !(1..=10).contains(&limit)
            || market.len() != 2
            || !market.bytes().all(|b| b.is_ascii_lowercase())
        {
            return Err(Error::InvalidInput);
        }
        let _slot = self
            .inner
            .slots
            .try_acquire()
            .map_err(|_| Error::Capacity)?;
        if let Some(retry_after) = self.backoff_remaining().await {
            return Err(Error::RateLimited {
                retry_after: Some(retry_after),
            });
        }
        for attempt in 0..2 {
            let token = self.access_token().await?;
            let response = self
                .inner
                .client
                .get(&self.inner.search_url)
                .bearer_auth(&token)
                .query(&[
                    ("q", query),
                    ("type", "track"),
                    ("limit", &limit.to_string()),
                    ("market", &market.to_ascii_uppercase()),
                    ("offset", "0"),
                ])
                .send()
                .await
                .map_err(|_| Error::Transport)?;
            if response.status() == StatusCode::UNAUTHORIZED {
                let mut cached = self.inner.token.lock().await;
                if cached.as_ref().is_some_and(|t| t.value == token) {
                    *cached = None;
                }
                if attempt == 0 {
                    continue;
                }
                return Err(Error::Authentication);
            }
            let bytes = self.process_response(response, MAX_BODY).await?;
            let data: SearchResponse =
                serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)?;
            let page = data.tracks;
            let count = page.items.len();
            if page.limit != limit
                || page.offset != 0
                || count > usize::from(limit)
                || page.total < count as u64
                || (count as u64) < page.total.min(u64::from(limit))
            {
                return Err(Error::InvalidResponse);
            }
            let has_more = page.total > count as u64;
            if !valid_next(&page.next, has_more) {
                return Err(Error::InvalidResponse);
            }
            let tracks = page
                .items
                .into_iter()
                .map(Track::try_from)
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(SearchPage {
                tracks,
                total: page.total,
                has_more,
            });
        }
        Err(Error::Authentication)
    }

    async fn access_token(&self) -> Result<String, Error> {
        let mut cached = self.inner.token.lock().await;
        if let Some(retry_after) = self.backoff_remaining().await {
            return Err(Error::RateLimited {
                retry_after: Some(retry_after),
            });
        }
        if let Some(token) = cached.as_ref().filter(|t| t.valid_until > Instant::now()) {
            return Ok(token.value.clone());
        }
        *cached = None;
        let requested_at = Instant::now();
        let response = self
            .inner
            .client
            .post(&self.inner.token_url)
            .basic_auth(
                &self.inner.credentials.client_id,
                Some(&self.inner.credentials.client_secret),
            )
            .form(&[("grant_type", "client_credentials")])
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let bytes = self.process_response(response, MAX_TOKEN_BODY).await?;
        let token: TokenResponse =
            serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)?;
        if !token.token_type.eq_ignore_ascii_case("bearer")
            || token.access_token.is_empty()
            || token.access_token.len() > 4096
            || !token.access_token.bytes().all(|b| b.is_ascii_graphic())
            || !(1..=86400).contains(&token.expires_in)
        {
            return Err(Error::InvalidResponse);
        }
        let skew = (token.expires_in / 10).min(30);
        let value = token.access_token;
        let valid_until = requested_at + Duration::from_secs(token.expires_in - skew);
        if valid_until <= Instant::now() {
            return Err(Error::InvalidResponse);
        }
        *cached = Some(Token {
            value: value.clone(),
            valid_until,
        });
        Ok(value)
    }

    async fn backoff_remaining(&self) -> Option<Duration> {
        let mut backoff = self.inner.backoff.lock().await;
        let state = backoff.as_ref()?;
        match state.deadline {
            Some(deadline) => match deadline.checked_duration_since(Instant::now()) {
                Some(remaining) if !remaining.is_zero() => Some(remaining),
                _ => {
                    *backoff = None;
                    None
                }
            },
            None => Some(state.requested),
        }
    }

    async fn process_response(&self, response: Response, max: usize) -> Result<Vec<u8>, Error> {
        match checked_body(response, max).await {
            Err(Error::RateLimited { retry_after }) => {
                let mut backoff = self.inner.backoff.lock().await;
                let now = Instant::now();
                let existing = backoff.as_ref().and_then(|state| match state.deadline {
                    Some(deadline) => deadline.checked_duration_since(now),
                    None => Some(state.requested),
                });
                let requested = retry_after
                    .unwrap_or(DEFAULT_RETRY_AFTER)
                    .max(Duration::from_secs(1))
                    .max(existing.unwrap_or_default());
                *backoff = Some(Backoff {
                    deadline: now.checked_add(requested),
                    requested,
                });
                Err(Error::RateLimited {
                    retry_after: Some(requested),
                })
            }
            result => result,
        }
    }
}

async fn checked_body(mut response: Response, max: usize) -> Result<Vec<u8>, Error> {
    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| {
                s.parse::<u64>().ok().map(Duration::from_secs).or_else(|| {
                    httpdate::parse_http_date(s)
                        .ok()
                        .map(|t| t.duration_since(SystemTime::now()).unwrap_or_default())
                })
            });
        return Err(Error::RateLimited { retry_after });
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err(Error::Authentication);
    }
    if !status.is_success() {
        return Err(Error::Upstream {
            status: status.as_u16(),
        });
    }
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(Error::ResponseTooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if chunk.len() > max - body.len() {
            return Err(Error::ResponseTooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    token_type: String,
    expires_in: u64,
}
#[derive(Deserialize)]
struct SearchResponse {
    tracks: Page,
}
#[derive(Deserialize)]
struct Page {
    items: Vec<RawTrack>,
    limit: u8,
    offset: u64,
    total: u64,
    next: serde_json::Value,
}
#[derive(Deserialize)]
struct RawTrack {
    id: String,
    name: String,
    artists: Vec<RawNamed>,
    album: RawNamed,
    duration_ms: u64,
    external_urls: RawExternalUrls,
}
#[derive(Deserialize)]
struct RawExternalUrls {
    spotify: String,
}
#[derive(Deserialize)]
struct RawNamed {
    id: String,
    name: String,
}
fn valid_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}
fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= MAX_FIELD && !name.chars().any(char::is_control)
}
fn valid_next(next: &serde_json::Value, has_more: bool) -> bool {
    if !has_more {
        return next.is_null();
    }
    let Some(next) = next.as_str().filter(|value| value.len() <= 2048) else {
        return false;
    };
    reqwest::Url::parse(next).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("api.spotify.com")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/v1/search"
            && url.fragment().is_none()
            && url.query().is_some()
    })
}
impl TryFrom<RawTrack> for Track {
    type Error = Error;
    fn try_from(raw: RawTrack) -> Result<Self, Error> {
        if !valid_id(&raw.id)
            || !valid_name(&raw.name)
            || raw.artists.is_empty()
            || raw.artists.len() > MAX_ARTISTS
            || !valid_id(&raw.album.id)
            || !valid_name(&raw.album.name)
            || raw.external_urls.spotify != format!("https://open.spotify.com/track/{}", raw.id)
            || raw
                .artists
                .iter()
                .any(|a| !valid_id(&a.id) || !valid_name(&a.name))
            || raw.artists.iter().map(|a| a.name.len()).sum::<usize>()
                + raw.artists.len().saturating_sub(1) * 2
                > MAX_FIELD
        {
            return Err(Error::InvalidResponse);
        }
        Ok(Self {
            id: raw.id,
            name: raw.name,
            artists: raw
                .artists
                .into_iter()
                .map(|a| Artist {
                    id: a.id,
                    name: a.name,
                })
                .collect(),
            album: Album {
                id: raw.album.id,
                name: raw.album.name,
            },
            duration_ms: raw.duration_ms,
            url: raw.external_urls.spotify,
        })
    }
}
