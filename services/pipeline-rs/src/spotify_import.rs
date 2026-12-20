//! Spotify one-time import reader. The supervisor must not start this separately
//! from an item processor: a confirmed import remains running until it settles.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use anyhow::{anyhow, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use futures_util::StreamExt;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, QueryBuilder, Row};
use tokio::sync::watch;
use url::Url;

const API: &str = "https://api.spotify.com/v1/";
const MAX_BODY: usize = 4_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotifyApiMode {
    Development,
    Extended,
}

impl SpotifyApiMode {
    pub fn parse(value: Option<&str>) -> Result<Self> {
        match value {
            None | Some("") | Some("development") => Ok(Self::Development),
            Some("extended") => Ok(Self::Extended),
            _ => Err(anyhow!("SPOTIFY_API_MODE must be development or extended")),
        }
    }

    fn playlist_path(self, provider: &str) -> String {
        match self {
            Self::Development => format!("playlists/{provider}/items?limit=50"),
            Self::Extended => format!("playlists/{provider}/tracks?limit=100"),
        }
    }
}

/// Validate the shared Node encryption key without exposing its contents.
pub fn validate_encryption_key(key: &str) -> Result<()> {
    let decoded = STANDARD
        .decode(key)
        .map_err(|_| anyhow!("Invalid encryption key"))?;
    if decoded.len() != 32 {
        return Err(anyhow!("Invalid encryption key"));
    }
    Ok(())
}

/// Decrypts the Node `iv.tag.ciphertext` AES-256-GCM envelope.
pub fn decrypt_token(key: &str, payload: &str) -> Result<String> {
    let key = STANDARD
        .decode(key)
        .map_err(|_| anyhow!("Invalid encryption key"))?;
    let parts: Vec<_> = payload.split('.').collect();
    if key.len() != 32 || parts.len() != 3 {
        return Err(anyhow!("Invalid encrypted Spotify token"));
    }
    let decode = |part| {
        URL_SAFE_NO_PAD
            .decode(part)
            .map_err(|_| anyhow!("Invalid encrypted Spotify token"))
    };
    let iv = decode(parts[0])?;
    let tag = decode(parts[1])?;
    let mut ciphertext = decode(parts[2])?;
    if iv.len() != 12 || tag.len() != 16 || ciphertext.len() > 10_000 {
        return Err(anyhow!("Invalid encrypted Spotify token"));
    }
    ciphertext.extend_from_slice(&tag);
    let nonce = Nonce::try_assume_unique_for_key(&iv)
        .map_err(|_| anyhow!("Invalid encrypted Spotify token"))?;
    let key = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, &key).map_err(|_| anyhow!("Invalid encryption key"))?,
    );
    let plain = key
        .open_in_place(nonce, Aad::empty(), &mut ciphertext)
        .map_err(|_| anyhow!("Invalid encrypted Spotify token"))?;
    String::from_utf8(plain.to_vec()).map_err(|_| anyhow!("Invalid encrypted Spotify token"))
}

#[derive(Debug)]
struct ProviderError {
    status: u16,
    retry_seconds: u64,
}

impl ProviderError {
    fn unavailable() -> Self {
        Self {
            status: 0,
            retry_seconds: 60,
        }
    }
    fn message(&self) -> (&'static str, String) {
        match self.status {
            429 => {
                let minutes = self.retry_seconds.clamp(1, 604_800).div_ceil(60);
                ("rate_limited", format!("Spotify is limiting requests right now. Start the import again in about {minutes} {}.", if minutes == 1 { "minute" } else { "minutes" }))
            }
            400 | 401 => ("expired", "Spotify access ended before this finished. Start the import again.".into()),
            403 => ("denied", "Spotify did not allow Mint to read this. Check that your account is allowed to use this app, then start again.".into()),
            404 => ("unavailable", "Spotify says this isn't available to your account.".into()),
            _ => ("unavailable", "Spotify could not be reached. Start the import again.".into()),
        }
    }
}

fn retry_after(value: &str, now: std::time::SystemTime) -> u64 {
    if let Ok(seconds) = value.trim().parse::<f64>() {
        if seconds.is_finite() {
            return seconds.ceil().clamp(1.0, 604_800.0) as u64;
        }
    }
    httpdate::parse_http_date(value)
        .ok()
        .map(|date| {
            let duration = date.duration_since(now).unwrap_or_default();
            duration
                .as_secs()
                .saturating_add(u64::from(duration.subsec_nanos() > 0))
                .clamp(1, 604_800)
        })
        .unwrap_or(60)
}

struct Client {
    http: reqwest::Client,
    token: String,
    started: Instant,
    requests: usize,
    fence: Option<(PgPool, ReaderClaim, &'static str)>,
}

impl Client {
    fn new(token: String) -> Result<Self> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| anyhow!("Spotify client unavailable"))?;
        Ok(Self {
            http,
            token,
            started: Instant::now(),
            requests: 0,
            fence: None,
        })
    }

    async fn get(&mut self, url: &Url) -> std::result::Result<Value, ProviderError> {
        if let Some((pool, claim, status)) = &self.fence {
            if !heartbeat(pool, claim, status)
                .await
                .map_err(|_| ProviderError::unavailable())?
            {
                return Err(ProviderError::unavailable());
            }
        }
        self.requests += 1;
        if self.requests > 1000
            || self.started.elapsed() > Duration::from_secs(600)
            || url.scheme() != "https"
            || url.host_str() != Some("api.spotify.com")
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || !url.path().starts_with("/v1/")
            || url.fragment().is_some()
        {
            return Err(ProviderError::unavailable());
        }
        let response = self
            .http
            .get(url.clone())
            .bearer_auth(&self.token)
            .header("cache-control", "no-store")
            .send()
            .await
            .map_err(|_| ProviderError::unavailable())?;
        if !response.status().is_success() {
            let retry_seconds = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(|v| retry_after(v, std::time::SystemTime::now()))
                .unwrap_or(60);
            return Err(ProviderError {
                status: response.status().as_u16(),
                retry_seconds,
            });
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| ProviderError::unavailable())?;
            if bytes.len().saturating_add(chunk.len()) > MAX_BODY {
                return Err(ProviderError::unavailable());
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| ProviderError::unavailable())
    }

    async fn pages(
        &mut self,
        path: &str,
        max_items: usize,
    ) -> std::result::Result<Vec<Value>, ProviderError> {
        let mut pages = Pages::new(path, max_items)?;
        let mut all = Vec::new();
        while let Some(page) = pages.next(self).await? {
            all.extend(page);
        }
        Ok(all)
    }
}

struct Pages {
    first: Url,
    next: Option<Url>,
    seen: HashSet<String>,
    expected: usize,
    received: usize,
    total: Option<usize>,
    bytes: usize,
    max_items: usize,
}

impl Pages {
    fn new(path: &str, max_items: usize) -> std::result::Result<Self, ProviderError> {
        let first = Url::parse(API)
            .and_then(|base| base.join(path))
            .map_err(|_| ProviderError::unavailable())?;
        Ok(Self {
            next: Some(first.clone()),
            first,
            seen: HashSet::new(),
            expected: 0,
            received: 0,
            total: None,
            bytes: 0,
            max_items,
        })
    }

    async fn next(
        &mut self,
        client: &mut Client,
    ) -> std::result::Result<Option<Vec<Value>>, ProviderError> {
        let Some(url) = self.next.take() else {
            return Ok(None);
        };
        if self.seen.len() >= 250
            || url.scheme() != self.first.scheme()
            || url.host_str() != self.first.host_str()
            || url.port() != self.first.port()
            || url.path() != self.first.path()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || !self.seen.insert(url.to_string())
        {
            return Err(ProviderError::unavailable());
        }
        let offsets: Vec<_> = url
            .query_pairs()
            .filter(|(k, _)| k == "offset")
            .map(|(_, v)| v.into_owned())
            .collect();
        if offsets.len() > 1
            || offsets.first().map_or(Some(0), |n| n.parse::<usize>().ok()) != Some(self.expected)
        {
            return Err(ProviderError::unavailable());
        }
        let page = client.get(&url).await?;
        self.accept_page(&page)
    }

    fn accept_page(
        &mut self,
        page: &Value,
    ) -> std::result::Result<Option<Vec<Value>>, ProviderError> {
        self.bytes = self.bytes.saturating_add(page.to_string().len());
        if self.bytes > 64_000_000 {
            return Err(ProviderError::unavailable());
        }
        let rows = page
            .get("items")
            .and_then(Value::as_array)
            .filter(|v| v.len() <= 100)
            .ok_or_else(ProviderError::unavailable)?;
        let count = page
            .get("total")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(ProviderError::unavailable)?;
        if count > self.max_items
            || self.total.is_some_and(|n| n != count)
            || page
                .get("offset")
                .is_some_and(|n| n.as_u64() != Some(self.expected as u64))
        {
            return Err(ProviderError::unavailable());
        }
        self.total = Some(count);
        self.received = self
            .received
            .checked_add(rows.len())
            .ok_or_else(ProviderError::unavailable)?;
        if self.received > self.max_items || self.received > count {
            return Err(ProviderError::unavailable());
        }
        let continuation = page.get("next").filter(|v| !v.is_null());
        let playlists = self.first.path() == "/v1/me/playlists";
        if continuation.is_some() && rows.is_empty() && !playlists {
            return Err(ProviderError::unavailable());
        }
        let next_offset = if playlists {
            let limit = page
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n == 50 && rows.len() <= *n)
                .ok_or_else(ProviderError::unavailable)?;
            self.expected
                .checked_add(limit)
                .ok_or_else(ProviderError::unavailable)?
        } else {
            self.received
        };
        self.next = match continuation {
            Some(v) => {
                let next = self
                    .first
                    .join(
                        v.as_str()
                            .filter(|s| s.len() <= 2048)
                            .ok_or_else(ProviderError::unavailable)?,
                    )
                    .map_err(|_| ProviderError::unavailable())?;
                if playlists {
                    let segments: Vec<_> = next
                        .path_segments()
                        .map(Iterator::collect)
                        .unwrap_or_default();
                    let path_allowed = next.path() == self.first.path()
                        || matches!(segments.as_slice(), ["v1", "users", id, "playlists"] if !id.is_empty());
                    let offsets: Vec<_> =
                        next.query_pairs().filter(|(k, _)| k == "offset").collect();
                    if next.scheme() != self.first.scheme()
                        || next.host_str() != self.first.host_str()
                        || next.port() != self.first.port()
                        || !next.username().is_empty()
                        || next.password().is_some()
                        || next.fragment().is_some()
                        || !path_allowed
                        || offsets.len() != 1
                        || offsets[0].1.parse::<usize>().ok() != Some(next_offset)
                        || next_offset >= count
                    {
                        return Err(ProviderError::unavailable());
                    }
                    let mut canonical = self.first.clone();
                    canonical
                        .query_pairs_mut()
                        .append_pair("offset", &next_offset.to_string());
                    Some(canonical)
                } else {
                    Some(next)
                }
            }
            None => None,
        };
        self.expected = next_offset;
        if self.next.is_none() && self.received != count && !playlists {
            return Err(ProviderError::unavailable());
        }
        Ok(Some(rows.clone()))
    }
}

fn text<'a>(v: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    v.get(key)?
        .as_str()
        .filter(|s| s.encode_utf16().count() <= max)
}

fn names(v: &Value, max: usize) -> Option<Vec<String>> {
    let entries = v.as_array().filter(|v| v.len() <= max)?;
    entries
        .iter()
        .map(|v| text(v, "name", 1000).map(str::to_owned))
        .collect()
}

pub(crate) struct Song {
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration: Option<i32>,
    pub isrc: Option<String>,
    pub unavailable: Option<&'static str>,
}

pub(crate) enum Fetched {
    Songs(Vec<Song>),
    Album(Vec<Value>),
}

fn album_track(v: &Value) -> Result<Value> {
    let title = text(v, "name", 1000)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("Invalid Spotify album track"))?;
    let artists = v
        .get("artists")
        .and_then(|v| names(v, 100))
        .filter(|v| !v.is_empty() && v.iter().all(|n| !n.is_empty()))
        .ok_or_else(|| anyhow!("Invalid Spotify album track"))?;
    let duration = v
        .get("duration_ms")
        .and_then(Value::as_i64)
        .filter(|n| (1..=86_400_000).contains(n))
        .ok_or_else(|| anyhow!("Invalid Spotify album track"))?;
    if v.get("type").and_then(Value::as_str) != Some("track")
        || v.get("is_local")
            .is_some_and(|v| v.as_bool() != Some(false))
        || v.get("is_playable")
            .is_some_and(|v| v.as_bool() != Some(true))
        || v.get("restrictions").is_some_and(|v| !v.is_null())
    {
        return Err(anyhow!("Unavailable Spotify album track"));
    }
    Ok(json!({ "title": title, "artists": artists, "durationMs": duration }))
}

fn song(v: &Value) -> Result<Song> {
    let row = v
        .as_object()
        .ok_or_else(|| anyhow!("Invalid Spotify item"))?;
    let item = if row.contains_key("item") {
        &row["item"]
    } else {
        row.get("track").unwrap_or(&Value::Null)
    };
    if !item.is_null() && !item.is_object() {
        return Err(anyhow!("Invalid Spotify item"));
    }
    if row.get("is_local").is_some_and(|v| !v.is_boolean())
        || item.get("is_local").is_some_and(|v| !v.is_boolean())
        || item.get("is_playable").is_some_and(|v| !v.is_boolean())
    {
        return Err(anyhow!("Invalid Spotify item"));
    }
    let artists = match item.get("artists") {
        Some(v) => names(v, 100).ok_or_else(|| anyhow!("Invalid Spotify item"))?,
        None => Vec::new(),
    };
    let title = text(item, "name", 1000);
    let album = item.get("album").and_then(|v| text(v, "name", 1000));
    let duration = match item.get("duration_ms") {
        Some(v) => Some(
            v.as_i64()
                .filter(|v| (0..=86_400_000).contains(v))
                .ok_or_else(|| anyhow!("Invalid Spotify item"))? as i32,
        ),
        None => None,
    };
    let unavailable = if item.is_null() {
        Some("Spotify did not expose this item.")
    } else if row.get("is_local").and_then(Value::as_bool) == Some(true)
        || item.get("is_local").and_then(Value::as_bool) == Some(true)
    {
        Some("Spotify local-file item; no portable recording identity.")
    } else if text(item, "type", 1000).ok_or_else(|| anyhow!("Invalid Spotify item"))? != "track" {
        Some("Not a music track.")
    } else if item.get("is_playable").and_then(Value::as_bool) == Some(false)
        || item.get("restrictions").is_some_and(|v| !v.is_null())
    {
        Some("Spotify marks this item unavailable or restricted.")
    } else if title.is_none_or(str::is_empty)
        || artists.is_empty()
        || album.is_none_or(str::is_empty)
        || duration.unwrap_or(0) == 0
    {
        Some("Insufficient recording metadata for safe matching.")
    } else {
        None
    };
    Ok(Song {
        title: title.unwrap_or("Unavailable item").to_owned(),
        artists,
        album: album.map(str::to_owned),
        duration,
        isrc: item
            .get("external_ids")
            .and_then(|v| text(v, "isrc", 100))
            .map(str::to_owned),
        unavailable,
    })
}

/// Atomically claims one reader job. A crashed reader can be reclaimed
/// after 15 minutes; callers must not run this alongside the Node reader.
#[derive(Clone)]
pub struct ReaderClaim {
    pub(crate) id: String,
    pub(crate) version: String,
}

pub async fn claim_scan(pool: &PgPool, provider: &str) -> Result<Option<ReaderClaim>> {
    let row = sqlx::query(
        "update spotify_imports set reader_claimed_until=clock_timestamp()+interval '15 minutes' where id=(
           select p.id from spotify_imports p join users u on u.id=p.user_id
           where p.status='scanning' and p.provider=$1 and u.status='active'
           and (p.reader_claimed_until is null or p.reader_claimed_until<clock_timestamp())
           order by p.created_at limit 1 for update of p,u skip locked) returning id::text,reader_claimed_until::text as version",
    )
    .bind(provider)
    .fetch_optional(pool)
    .await?;
    row.map(|row| {
        Ok(ReaderClaim {
            id: row.try_get("id")?,
            version: row.try_get("version")?,
        })
    })
    .transpose()
}

pub async fn claim_fetch(pool: &PgPool, provider: &str) -> Result<Option<ReaderClaim>> {
    let row = sqlx::query(
        "update spotify_imports set reader_claimed_until=clock_timestamp()+interval '15 minutes' where id=(
           select p.id from spotify_imports p join users u on u.id=p.user_id
           where p.status='running' and p.provider=$1 and p.access_token_enc is not null and u.status='active'
           and (p.reader_claimed_until is null or p.reader_claimed_until<clock_timestamp())
           and exists(select 1 from spotify_import_sources s where s.import_id=p.id and s.selected and s.state='pending')
           order by p.created_at limit 1 for update of p,u skip locked) returning id::text,reader_claimed_until::text as version",
    ).bind(provider).fetch_optional(pool).await?;
    row.map(|row| {
        Ok(ReaderClaim {
            id: row.try_get("id")?,
            version: row.try_get("version")?,
        })
    })
    .transpose()
}

pub async fn expire_choices(pool: &PgPool) -> Result<u64> {
    Ok(sqlx::query(
        "update spotify_imports set status='cancelled',access_token_enc=null,
         error='This choice list expired. Start the import again.',error_kind='expired',updated_at=now()
         where status='ready' and updated_at < now()-interval '50 minutes'",
    ).execute(pool).await?.rows_affected())
}

async fn cancel_inactive(pool: &PgPool) -> Result<()> {
    sqlx::query(
        "with inactive as (
           select p.id from spotify_imports p join users u on u.id=p.user_id
           where u.status<>'active' and p.status in ('authorizing','scanning','ready','running')
           order by p.created_at limit 100 for update of p,u skip locked
         )
         update spotify_imports p set status='cancelled',access_token_enc=null,reader_claimed_until=null,
           error='This account is no longer active.',error_kind=null,updated_at=now()
         from inactive where p.id=inactive.id",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Run a bounded reader pass. Shutdown is observed between jobs; an in-flight
/// source read is drained. Callers must supervise errors without logging secrets.
pub async fn read_once(
    pool: &PgPool,
    key: &str,
    mode: SpotifyApiMode,
    stop: &watch::Receiver<bool>,
) -> Result<()> {
    if *stop.borrow() {
        return Ok(());
    }
    // The states every step below looks for.
    let waiting: bool = sqlx::query_scalar("select exists(select 1 from spotify_imports where status in ('authorizing','scanning','ready','running'))")
        .fetch_one(pool).await?;
    if !waiting {
        return Ok(());
    }
    cancel_inactive(pool).await?;
    for _ in 0..10 {
        if *stop.borrow() {
            return Ok(());
        }
        let Some(id) = claim_scan(pool, "spotify").await? else {
            break;
        };
        scan(pool, &id, key).await?;
    }
    for _ in 0..10 {
        if *stop.borrow() {
            return Ok(());
        }
        let Some(id) = claim_fetch(pool, "spotify").await? else {
            break;
        };
        fetch_selected(pool, &id, key, mode).await?;
    }
    end_google_imports(pool).await?;
    if !*stop.borrow() {
        expire_choices(pool).await?;
    }
    Ok(())
}

/// Imports that signed in with Google are no longer offered. What of them still waits ends here; songs
/// they already found go on.
pub async fn end_google_imports(pool: &PgPool) -> Result<()> {
    const GONE: &str = "This kind of import is no longer offered. Paste a link to the playlist instead.";
    let mut tx = pool.begin().await?;
    sqlx::query(
        "update spotify_import_sources s set state='failed',error=$1 from spotify_imports p
         where p.id=s.import_id and p.provider='youtube' and s.state='pending'
           and p.status in ('authorizing','scanning','ready','running')",
    )
    .bind(GONE)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "update spotify_imports p set status='failed',error=$1,error_kind=null,updated_at=now()
         where p.provider='youtube' and (p.status in ('authorizing','scanning','ready')
           or (p.status='running' and not exists(select 1 from spotify_import_items i where i.import_id=p.id)))",
    )
    .bind(GONE)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "update spotify_imports set access_token_enc=null,reader_claimed_until=null
         where provider='youtube' and (access_token_enc is not null or reader_claimed_until is not null)",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn encrypted_token(
    pool: &PgPool,
    claim: &ReaderClaim,
    status: &str,
) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select p.access_token_enc from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status=$2 and p.reader_claimed_until=$3::timestamptz and p.reader_claimed_until>clock_timestamp() and p.access_token_enc is not null and u.status='active'",
    ).bind(&claim.id).bind(status).bind(&claim.version).fetch_optional(pool).await?)
}

pub(crate) async fn heartbeat(pool: &PgPool, claim: &ReaderClaim, status: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status=$2 and p.reader_claimed_until=$3::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active')")
        .bind(&claim.id).bind(status).bind(&claim.version).fetch_one(pool).await?)
}

pub(crate) async fn insert_source(
    pool: &PgPool,
    claim: &ReaderClaim,
    kind: &str,
    provider: &str,
    title: &str,
    owner: Option<&str>,
    total: i32,
) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "with active as (select p.id from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$7::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u)
         insert into spotify_import_sources(import_id,kind,provider_id,title,owner,total,selected,state)
         select id,$2,$3,$4,$5,$6,false,case when $6>0 then 'ready' else 'empty' end
         from active
         on conflict do nothing returning id::text",
    ).bind(&claim.id).bind(kind).bind(provider).bind(title).bind(owner).bind(total).bind(&claim.version).fetch_optional(pool).await?)
}

async fn fail_scan(
    pool: &PgPool,
    claim: &ReaderClaim,
    stage: &'static str,
    failure: &ProviderError,
) -> Result<()> {
    eprintln!(
        "Spotify import scan failed: stage={stage}, provider_status={}",
        failure.status
    );
    let (kind, message) = failure.message();
    sqlx::query("with active as (select p.id from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$4::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u)
        update spotify_imports p set status='failed',access_token_enc=null,reader_claimed_until=null,error=$2,error_kind=$3,updated_at=now() from active where p.id=active.id")
        .bind(&claim.id).bind(message).bind(kind).bind(&claim.version).execute(pool).await?;
    Ok(())
}

/// Read metadata choices for one already-claimed import. Provider failures are
/// recorded without provider response bodies; database failures are returned.
pub async fn scan(pool: &PgPool, claim: &ReaderClaim, key: &str) -> Result<()> {
    let import = &claim.id;
    let Some(encrypted) = encrypted_token(pool, claim, "scanning").await? else {
        return Ok(());
    };
    let token = decrypt_token(key, &encrypted)?;
    let mut client = Client::new(token)?;
    client.fence = Some((pool.clone(), claim.clone(), "scanning"));
    let liked_url = Url::parse(API)?.join("me/tracks?limit=1")?;
    let liked = match client.get(&liked_url).await {
        Ok(v) => v
            .get("total")
            .and_then(Value::as_i64)
            .and_then(|n| i32::try_from(n).ok())
            .filter(|n| *n >= 0),
        Err(e) => {
            fail_scan(pool, claim, "liked", &e).await?;
            return Ok(());
        }
    };
    let Some(liked) = liked else {
        fail_scan(pool, claim, "liked", &ProviderError::unavailable()).await?;
        return Ok(());
    };
    insert_source(pool, claim, "liked", "liked", "Liked Songs", None, liked).await?;
    if !heartbeat(pool, claim, "scanning").await? {
        return Ok(());
    }

    let mut playlists =
        Pages::new("me/playlists?limit=50", 500).map_err(|_| anyhow!("Invalid Spotify request"))?;
    let mut skipped_playlist = false;
    loop {
        let rows = match playlists.next(&mut client).await {
            Ok(Some(v)) => v,
            Ok(None) => break,
            Err(e) => {
                fail_scan(pool, claim, "playlists", &e).await?;
                return Ok(());
            }
        };
        for row in rows {
            if !heartbeat(pool, claim, "scanning").await? {
                return Ok(());
            }
            let Some(id) = text(&row, "id", 100).filter(|v| !v.is_empty()) else {
                skipped_playlist = true;
                continue;
            };
            let title = text(&row, "name", 500)
                .filter(|v| !v.is_empty())
                .unwrap_or("Untitled playlist");
            let owner = row.get("owner").and_then(|v| text(v, "display_name", 500));
            let total = row
                .get("tracks")
                .or_else(|| row.get("items"))
                .and_then(|v| v.get("total"))
                .and_then(Value::as_i64)
                .and_then(|n| i32::try_from(n).ok())
                .filter(|n| *n >= 0)
                .unwrap_or(0);
            insert_source(pool, claim, "playlist", id, title, owner, total).await?;
        }
    }
    let incomplete_playlists = skipped_playlist
        || playlists
            .total
            .is_some_and(|total| playlists.received < total);

    let mut albums =
        Pages::new("me/albums?limit=50", 10_000).map_err(|_| anyhow!("Invalid Spotify request"))?;
    loop {
        let rows = match albums.next(&mut client).await {
            Ok(Some(v)) => v,
            Ok(None) => break,
            Err(e) => {
                fail_scan(pool, claim, "albums", &e).await?;
                return Ok(());
            }
        };
        for row in rows {
            if !heartbeat(pool, claim, "scanning").await? {
                return Ok(());
            }
            let Some(album) = row.get("album") else {
                continue;
            };
            let Some(id) = text(album, "id", 100).filter(|v| !v.is_empty()) else {
                continue;
            };
            let Some(title) = text(album, "name", 500).filter(|v| !v.is_empty()) else {
                continue;
            };
            let Some(artists) = album
                .get("artists")
                .map(|v| names(v, 50))
                .unwrap_or(Some(Vec::new()))
            else {
                continue;
            };
            let owner = artists.join(", ");
            // Shown as the album's song count; the album itself is still imported as one item.
            let tracks = album.get("total_tracks").and_then(|v| v.as_i64()).filter(|n| (1..=10_000).contains(n)).unwrap_or(1) as i32;
            // The source and its item must be committed together so a resumed scan
            // cannot observe an album source without its corresponding item.
            let mut tx = pool.begin().await?;
            let source: Option<String> = sqlx::query_scalar(
            "with active as (select p.id from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$5::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u)
             insert into spotify_import_sources(import_id,kind,provider_id,title,owner,total,selected,state)
             select id,'album',$2,$3,$4,$6::int,false,'ready' from active
             on conflict do nothing returning id::text",
        ).bind(import).bind(id).bind(title).bind(&owner).bind(&claim.version).bind(tracks).fetch_optional(&mut *tx).await?;
            let source = if source.is_some() {
                source
            } else {
                sqlx::query_scalar("select s.id::text from spotify_import_sources s join spotify_imports p on p.id=s.import_id join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$3::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' and s.kind='album' and s.provider_id=$2 for update of p,u")
                    .bind(import).bind(id).bind(&claim.version).fetch_optional(&mut *tx).await?
            };
            if let Some(source) = source {
                sqlx::query("insert into spotify_import_items(import_id,source_id,position,kind,title,artists,album) values($1::uuid,$2::uuid,0,'album',$3,$4,$3) on conflict do nothing")
                .bind(import).bind(source).bind(title).bind(json!(artists)).execute(&mut *tx).await?;
            }
            tx.commit().await?;
        }
    }
    let warning = incomplete_playlists.then_some(
        "Spotify did not return every playlist it reported. Some playlists may be missing.",
    );
    sqlx::query("with active as (select p.id from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$2::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u)
        update spotify_imports p set status='ready',reader_claimed_until=null,error=$3,updated_at=now() from active where p.id=active.id")
        .bind(import).bind(&claim.version).bind(warning).execute(pool).await?;
    Ok(())
}

/// Fetch only confirmed sources for an already-claimed import. A fetched
/// source and its complete ordered item snapshot commit atomically.
pub async fn fetch_selected(
    pool: &PgPool,
    claim: &ReaderClaim,
    key: &str,
    mode: SpotifyApiMode,
) -> Result<()> {
    let import = &claim.id;
    let Some(encrypted) = encrypted_token(pool, claim, "running").await? else {
        return Ok(());
    };
    let token = decrypt_token(key, &encrypted)?;
    let mut client = Client::new(token)?;
    client.fence = Some((pool.clone(), claim.clone(), "running"));
    let rows = sqlx::query("select id::text,kind,provider_id from spotify_import_sources where import_id=$1::uuid and selected and state='pending' order by title")
        .bind(import).fetch_all(pool).await?;
    let mut blocked: Option<(String, String)> = None;
    for row in rows {
        if !heartbeat(pool, claim, "running").await? {
            return Ok(());
        }
        let id: String = row.try_get("id")?;
        let kind: String = row.try_get("kind")?;
        let provider: String = row.try_get("provider_id")?;
        let path = if kind == "liked" {
            Some("me/tracks?limit=50".to_owned())
        } else if (kind == "playlist" || kind == "album")
            && !provider.is_empty()
            && provider.len() <= 100
            && provider.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            let escaped: String =
                url::form_urlencoded::byte_serialize(provider.as_bytes()).collect();
            Some(if kind == "album" {
                format!("albums/{escaped}/tracks?limit=50")
            } else {
                mode.playlist_path(&escaped)
            })
        } else {
            None
        };
        let result = if let Some((state, message)) = &blocked {
            Err((state.clone(), message.clone()))
        } else if path.is_none() {
            Err((
                "failed".to_owned(),
                "Spotify could not be read. Start the import again.".to_owned(),
            ))
        } else {
            match client
                .pages(
                    path.as_deref().expect("checked above"),
                    if kind == "liked" {
                        10_000
                    } else if kind == "album" {
                        500
                    } else {
                        2000
                    },
                )
                .await
            {
                Ok(items) => match if kind == "album" {
                    if items.is_empty() {
                        Err(anyhow!("Empty Spotify album"))
                    } else {
                        items
                            .iter()
                            .map(album_track)
                            .collect::<Result<Vec<_>>>()
                            .map(Fetched::Album)
                    }
                } else {
                    items
                        .iter()
                        .map(song)
                        .collect::<Result<Vec<_>>>()
                        .map(Fetched::Songs)
                } {
                    Ok(items) => Ok(items),
                    Err(_) => Err((
                        "failed".to_owned(),
                        ProviderError::unavailable().message().1,
                    )),
                },
                Err(e) => {
                    let (reason, message) = e.message();
                    let state = match reason {
                        "rate_limited" => "rate_limited",
                        "denied" => "unavailable",
                        _ if e.status == 404 => "unavailable",
                        _ => "failed",
                    };
                    if reason == "rate_limited" || reason == "expired" {
                        blocked = Some((state.to_owned(), message.clone()));
                    }
                    Err((state.to_owned(), message))
                }
            }
        };
        match store_source(pool, claim, &id, &kind, result).await? {
            Stored::Stop => return Ok(()),
            Stored::Skip | Stored::Done => {}
        }
    }
    finish_fetch(pool, claim).await
}

pub(crate) enum Stored {
    Stop,
    Skip,
    Done,
}

/// Commits one fetched source and its ordered items atomically, only while this reader still owns the import.
pub(crate) async fn store_source(
    pool: &PgPool,
    claim: &ReaderClaim,
    id: &str,
    kind: &str,
    result: std::result::Result<Fetched, (String, String)>,
) -> Result<Stored> {
    let import = &claim.id;
    let mut tx = pool.begin().await?;
    let active: Option<i32> = sqlx::query_scalar("select 1 from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='running' and p.access_token_enc is not null and p.reader_claimed_until=$2::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u")
        .bind(import).bind(&claim.version).fetch_optional(&mut *tx).await?;
    if active.is_none() {
        tx.rollback().await?;
        return Ok(Stored::Stop);
    }
    let pending: Option<i32> = sqlx::query_scalar(
        "select 1 from spotify_import_sources where id=$1::uuid and import_id=$2::uuid and selected and state='pending' for update",
    )
    .bind(id)
    .bind(import)
    .fetch_optional(&mut *tx)
    .await?;
    if pending.is_none() {
        tx.rollback().await?;
        return Ok(Stored::Skip);
    }
    match result {
        Ok(Fetched::Songs(items)) => {
            for (batch, chunk) in items.chunks(500).enumerate() {
                let mut query = QueryBuilder::<Postgres>::new(
                    "insert into spotify_import_items(import_id,source_id,position,kind,title,artists,album,duration_ms,isrc,status,reason) ",
                );
                query.push_values(chunk.iter().enumerate(), |mut values, (offset, item)| {
                    values
                        .push_bind(import)
                        .push_unseparated("::uuid")
                        .push_bind(&id)
                        .push_unseparated("::uuid")
                        .push_bind((batch * 500 + offset) as i32)
                        .push_bind("song")
                        .push_bind(&item.title)
                        .push_bind(json!(item.artists))
                        .push_bind(&item.album)
                        .push_bind(item.duration)
                        .push_bind(&item.isrc)
                        .push_bind(if item.unavailable.is_some() {
                            "failed"
                        } else {
                            "pending"
                        })
                        .push_bind(item.unavailable);
                });
                query
                    .push(" on conflict do nothing")
                    .build()
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query("update spotify_import_sources set state=$2,error=null,total=$3 where id=$1::uuid and state='pending'")
                .bind(id).bind(if items.is_empty() { "empty" } else { "fetched" }).bind(items.len() as i32).execute(&mut *tx).await?;
        }
        Ok(Fetched::Album(tracks)) => {
            let updated = sqlx::query("update spotify_import_items set album_tracks=$2 where source_id=$1::uuid and kind='album' and position=0 and status='pending'")
                .bind(id).bind(json!(tracks)).execute(&mut *tx).await?;
            if updated.rows_affected() != 1 {
                return Err(anyhow!("Spotify album item is unavailable"));
            }
            sqlx::query("update spotify_import_sources set state='fetched',error=null where id=$1::uuid and state='pending'")
                .bind(id).execute(&mut *tx).await?;
        }
        Err((state, message)) => {
            if kind == "album" {
                sqlx::query("update spotify_import_items set status='failed',reason=$2,claimed_until=null,updated_at=now() where source_id=$1::uuid and kind='album' and status='pending'")
                    .bind(id).bind(&message).execute(&mut *tx).await?;
            }
            sqlx::query("update spotify_import_sources set state=$2,error=$3 where id=$1::uuid and state='pending'")
                .bind(id).bind(state).bind(message).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(Stored::Done)
}

async fn finish_fetch(pool: &PgPool, claim: &ReaderClaim) -> Result<()> {
    let import = &claim.id;
    let mut tx = pool.begin().await?;
    let active: Option<i32> = sqlx::query_scalar("select 1 from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='running' and p.access_token_enc is not null and p.reader_claimed_until=$2::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u")
        .bind(import).bind(&claim.version).fetch_optional(&mut *tx).await?;
    if active.is_none() {
        tx.rollback().await?;
        return Ok(());
    }
    sqlx::query("update spotify_import_items i set status='failed',reason='Spotify could not be read. Start the import again.',claimed_until=null,updated_at=now() from spotify_import_sources s where i.source_id=s.id and s.import_id=$1::uuid and s.kind='album' and s.state='pending' and i.status='pending'")
        .bind(import).execute(&mut *tx).await?;
    sqlx::query("update spotify_import_sources set state='failed',error='Spotify could not be read. Start the import again.' where import_id=$1::uuid and state='pending'")
        .bind(import).execute(&mut *tx).await?;
    sqlx::query(
        "update spotify_imports set status='failed',
         error=coalesce((select error from spotify_import_sources where import_id=$1::uuid and error is not null limit 1),'The selected items had nothing to import.'),
         error_kind=null,updated_at=now()
         where id=$1::uuid and status='running' and not exists(select 1 from spotify_import_items where import_id=$1::uuid)",
    ).bind(import).execute(&mut *tx).await?;
    sqlx::query("update spotify_imports set access_token_enc=null,reader_claimed_until=null where id=$1::uuid")
        .bind(import)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_endpoint_follows_configured_spotify_mode() {
        let development = SpotifyApiMode::parse(None).unwrap();
        assert_eq!(SpotifyApiMode::parse(Some("")).unwrap(), development);
        assert_eq!(
            SpotifyApiMode::parse(Some("development")).unwrap(),
            development
        );
        assert_eq!(
            development.playlist_path("playlist123"),
            "playlists/playlist123/items?limit=50"
        );
        let extended = SpotifyApiMode::parse(Some("extended")).unwrap();
        assert_eq!(
            extended.playlist_path("playlist123"),
            "playlists/playlist123/tracks?limit=100"
        );
        assert!(SpotifyApiMode::parse(Some("unknown")).is_err());
    }

    #[tokio::test]
    async fn fenced_client_never_contacts_spotify_when_account_check_fails() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused:unused@localhost/unused")
            .unwrap();
        pool.close().await;
        let mut client = Client::new("unused".into()).unwrap();
        client.fence = Some((
            pool,
            ReaderClaim {
                id: "00000000-0000-0000-0000-000000000001".into(),
                version: "unused".into(),
            },
            "scanning",
        ));
        let url = Url::parse("https://api.spotify.com/v1/me/tracks").unwrap();
        assert!(client.get(&url).await.is_err());
        assert_eq!(client.requests, 0);
    }

    #[test]
    fn album_evidence_requires_available_complete_track_metadata() {
        let track = json!({"type":"track","name":"Title","artists":[{"name":"Artist"}],"duration_ms":180000,"is_local":false});
        assert_eq!(
            album_track(&track).unwrap(),
            json!({"title":"Title","artists":["Artist"],"durationMs":180000})
        );
        for invalid in [
            json!({"type":"track","name":"Title","artists":[],"duration_ms":180000}),
            json!({"type":"track","name":"Title","artists":[{"name":"Artist"}],"duration_ms":0}),
            json!({"type":"track","name":"Title","artists":[{"name":"Artist"}],"duration_ms":180000,"is_local":true}),
            json!({"type":"track","name":"Title","artists":[{"name":"Artist"}],"duration_ms":180000,"is_playable":false}),
        ] {
            assert!(album_track(&invalid).is_err());
        }
    }

    #[test]
    fn token_envelope_authenticates_all_parts() {
        let key = [42; 32];
        let envelope = "AQEBAQEBAQEBAQEB.eGerrToyNUUN_O-pYi4x7Q.Is_B_CttxPtg27ARtg";
        assert_eq!(
            decrypt_token(&STANDARD.encode(key), envelope).unwrap(),
            "fixture-token"
        );
        assert!(decrypt_token(&STANDARD.encode([43; 32]), envelope).is_err());
        assert!(decrypt_token(&STANDARD.encode(key), &format!("{envelope}.extra")).is_err());
    }

    #[test]
    fn item_preserves_explicit_null_and_restrictions() {
        let available = json!({"track": {"type":"track","name":"Title","artists":[{"name":"Artist"}],"album":{"name":"Album"},"duration_ms":1000}});
        let parsed = song(&available).unwrap();
        assert_eq!(parsed.title, "Title");
        assert_eq!(parsed.artists, ["Artist"]);
        assert_eq!(parsed.unavailable, None);
        let current = song(&json!({"item":available["track"]})).unwrap();
        assert_eq!(current.title, "Title");
        assert_eq!(current.unavailable, None);
        let null = song(&json!({"item":null,"track":available["track"]})).unwrap();
        assert_eq!(null.unavailable, Some("Spotify did not expose this item."));
        let restricted = song(&json!({"track":{"type":"track","is_playable":false}})).unwrap();
        assert_eq!(
            restricted.unavailable,
            Some("Spotify marks this item unavailable or restricted.")
        );
        assert!(song(&json!({"track":{"type":"track","duration_ms":-1}})).is_err());
        assert!(song(&json!({"track":{"type":"track","is_playable":"false"}})).is_err());
    }

    #[tokio::test]
    async fn pagination_rejects_external_and_noncontiguous_links_before_request() {
        let mut client = Client::new("fixture-token".to_owned()).unwrap();
        let mut pages = Pages::new("me/tracks?limit=50", 10_000).unwrap();
        pages.next = Some(Url::parse("https://example.test/v1/me/tracks?offset=0").unwrap());
        assert!(pages.next(&mut client).await.is_err());
        assert_eq!(client.requests, 0);

        let mut pages = Pages::new("me/tracks?limit=50", 10_000).unwrap();
        pages.next = Some(Url::parse("https://api.spotify.com/v1/me/tracks?offset=50").unwrap());
        assert!(pages.next(&mut client).await.is_err());
        assert_eq!(client.requests, 0);
    }

    #[test]
    fn playlist_pagination_uses_current_user_path_and_reports_filtered_items() {
        let mut pages = Pages::new("me/playlists?limit=50", 500).unwrap();
        let first = json!({
            "items": vec![json!({}); 43],
            "total": 54,
            "offset": 0,
            "limit": 50,
            "next": "https://api.spotify.com/v1/users/example/playlists?offset=50&limit=50"
        });
        assert_eq!(pages.accept_page(&first).unwrap().unwrap().len(), 43);
        assert_eq!(
            pages.next.as_ref().unwrap().as_str(),
            "https://api.spotify.com/v1/me/playlists?limit=50&offset=50"
        );
        let last = json!({
            "items": vec![json!({}); 4],
            "total": 54,
            "offset": 50,
            "limit": 50,
            "next": null
        });
        assert_eq!(pages.accept_page(&last).unwrap().unwrap().len(), 4);
        assert!(pages.next.is_none());
        assert!(pages.received < pages.total.unwrap());
    }

    #[test]
    fn playlist_pagination_rejects_untrusted_or_noncontiguous_continuations() {
        for next in [
            "https://example.test/v1/users/example/playlists?offset=50",
            "https://api.spotify.com/v1/users/example/playlists?offset=43",
            "https://api.spotify.com/v1/users/example/playlists?offset=50&offset=50",
            "https://api.spotify.com/v1/users/example/tracks?offset=50",
        ] {
            let mut pages = Pages::new("me/playlists?limit=50", 500).unwrap();
            let page = json!({
                "items": vec![json!({}); 43],
                "total": 54,
                "offset": 0,
                "limit": 50,
                "next": next
            });
            assert!(pages.accept_page(&page).is_err(), "{next}");
        }
    }

    #[test]
    fn other_pagination_still_rejects_incomplete_results() {
        let mut pages = Pages::new("me/albums?limit=50", 10_000).unwrap();
        let page = json!({
            "items": vec![json!({}); 4],
            "total": 5,
            "offset": 0,
            "next": null
        });
        assert!(pages.accept_page(&page).is_err());
    }

    #[tokio::test]
    async fn stopped_reader_does_not_open_database() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused@127.0.0.1:1/unused")
            .unwrap();
        let (_sender, stop) = watch::channel(true);
        assert!(
            read_once(&pool, "not-a-key", SpotifyApiMode::Development, &stop)
                .await
                .is_ok()
        );
    }

    #[test]
    fn failure_messages_are_sanitized_and_actionable() {
        let failure = ProviderError {
            status: 429,
            retry_seconds: 61,
        };
        assert_eq!(failure.message(), ("rate_limited", "Spotify is limiting requests right now. Start the import again in about 2 minutes.".into()));
        assert_eq!(
            ProviderError {
                status: 401,
                retry_seconds: 0
            }
            .message()
            .0,
            "expired"
        );
        assert_eq!(
            ProviderError {
                status: 403,
                retry_seconds: 0
            }
            .message()
            .0,
            "denied"
        );
        let now = std::time::UNIX_EPOCH + Duration::from_secs(60);
        assert_eq!(retry_after("90.5", now), 91);
        assert_eq!(retry_after("Thu, 01 Jan 1970 00:02:00 GMT", now), 60);
        assert_eq!(retry_after("not a date", now), 60);
    }
}
