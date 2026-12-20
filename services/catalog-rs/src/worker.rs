//! Opt-in MusicBrainz artist, discography, and recording worker over the existing queues.

mod discography;
mod lookup;
mod search;

use std::{collections::HashSet, fmt, str::FromStr, sync::Arc, time::Duration};

use axum::http::{header, StatusCode};
use serde_json::Value;
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    Acquire, PgPool, Postgres, Row, Transaction,
};
use tokio::sync::{watch, Mutex};
use uuid::Uuid;

use crate::{
    mirror_snapshot, retry_after,
    tracklist_evidence::{self, ReleaseLease},
    AppState, MusicBrainz, MAX_UPSTREAM_BYTES,
};

const LEASE_SECONDS: f64 = 300.0;
const MAX_ATTEMPTS: i32 = 8;
const MAX_DELAY: f64 = 31_536_000.0;
const REFRESH_SECONDS: f64 = 7.0 * 86_400.0;
const SEARCH_REFRESH_SECONDS: f64 = 30.0 * 86_400.0;
const MAX_APPROVED_LINKS: usize = 100;
const INVALID_SEARCH_BATCH: usize = 64;
const ID_PATTERN: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";
const VALID_JOB: &str = r#"
    j.source='musicbrainz' AND j.source COLLATE "C"='musicbrainz'
    AND j.host='musicbrainz.org' AND j.host COLLATE "C"='musicbrainz.org'
    AND j.country COLLATE "C"='global'
    AND (
      (j.task COLLATE "C" IN ('mb-lookup','mb-albums','mb-songs')
       AND j.kind COLLATE "C"='artist'
       AND j.page BETWEEN 0 AND 100000 AND (j.task<>'mb-lookup' OR j.page=0)
       AND j.provider_id COLLATE "C" ~ $1
       AND j.entity_key COLLATE "C"=('musicbrainz:global:artist:'||j.provider_id) COLLATE "C"
       AND j.key COLLATE "C"=(j.task||':'||j.entity_key||':'||j.page::text) COLLATE "C")
      OR
      (j.task COLLATE "C"='mb-lookup' AND j.kind COLLATE "C" IN ('song','album')
       AND j.page=0 AND j.provider_id COLLATE "C" ~ $1
       AND j.entity_key COLLATE "C"=
           ('musicbrainz:global:'||j.kind||':'||j.provider_id) COLLATE "C"
       AND j.key COLLATE "C"=('mb-lookup:'||j.entity_key||':0') COLLATE "C")
      OR
      (j.task COLLATE "C"='mb-releases' AND j.kind COLLATE "C"='album'
       AND j.page=0 AND j.provider_id COLLATE "C" ~ $1
       AND j.entity_key COLLATE "C"=('musicbrainz:global:album:'||j.provider_id) COLLATE "C"
       AND j.key COLLATE "C"=('mb-releases:'||j.entity_key||':0') COLLATE "C")
      OR
      (j.task COLLATE "C"='mb-release' AND j.kind COLLATE "C"='album'
       AND j.page BETWEEN 0 AND 999 AND j.provider_id COLLATE "C" ~ $1
       AND split_part(j.entity_key,':',4) COLLATE "C" ~ $1
       AND j.entity_key COLLATE "C"=
           ('musicbrainz:global:album:'||split_part(j.entity_key,':',4)) COLLATE "C"
       AND j.key COLLATE "C"=
           ('mb-release:'||j.entity_key||':'||j.provider_id||':'||j.page::text) COLLATE "C")
      OR
      (j.task COLLATE "C"='mb-search' AND j.kind COLLATE "C"='song'
       AND j.page=0 AND j.entity_key IS NULL
       AND char_length(j.provider_id) BETWEEN 2 AND 200
       AND octet_length(j.provider_id)<=800
       AND j.key COLLATE "C"=('mb-search:global:song:'||
           CASE WHEN octet_length(j.provider_id)<=800
                THEN substr(encode(sha256(convert_to(j.provider_id,'UTF8')),'hex'),1,32)
                ELSE '' END) COLLATE "C")
    )
    AND j.attempts BETWEEN 0 AND 7 AND NOT j.dead
    AND j.priority>'-Infinity'::float8 AND j.priority<'Infinity'::float8
    AND j.demand_priority>'-Infinity'::float8 AND j.demand_priority<'Infinity'::float8
"#;

const PYTHON_BULK: &str = r#"(j.task IN (
    'mb-albums','mb-songs','mb-releases','mb-release','deezer-albums',
    'deezer-tracks','audius-tracks','ytm-artist','ytm-album','ytm-playlist',
    'discogs-albums','ytm-search','apple-search','mb-search','ytm-related')
    OR (j.task IN ('lookup','deezer-lookup') AND j.kind IN ('artist','album')))"#;

fn promotion_query() -> String {
    format!(
        r#"WITH scheduled AS (
             SELECT j.key FROM jobs j WHERE {VALID_JOB} AND NOT j.ready
               AND j.due_at<=now()
             ORDER BY j.due_at,j.key LIMIT 1000 FOR UPDATE OF j SKIP LOCKED)
           UPDATE jobs j SET ready=true FROM scheduled WHERE j.key=scheduled.key"#
    )
}

fn candidate_query(lane: i64, bulk_only: bool) -> String {
    let order = if lane == 0 {
        "j.due_at,j.key"
    } else {
        "j.priority DESC,j.due_at,j.key"
    };
    let seek = if lane == 0 {
        r#"(j.due_at,j.key)>(($2::text)::timestamptz,$3::text)"#
    } else {
        r#"(j.priority<$4::float8 OR
             (j.priority=$4::float8 AND
              (j.due_at,j.key)>(($2::text)::timestamptz,$3::text)))"#
    };
    let bulk = if bulk_only { PYTHON_BULK } else { "true" };
    format!(
        r#"SELECT j.key,j.entity_key,j.provider_id,j.attempts,j.task,j.kind,j.country,j.page,
             j.priority,j.due_at::text AS cursor_due,
             CASE WHEN j.task COLLATE "C"='mb-search' AND octet_length(j.provider_id)<=800
                  THEN substr(encode(sha256(convert_to(j.provider_id,'UTF8')),'hex'),1,32)
                  ELSE NULL END AS search_hash
           FROM jobs j WHERE j.source='musicbrainz' AND j.source COLLATE "C"='musicbrainz'
             AND j.host='musicbrainz.org' AND j.host COLLATE "C"='musicbrainz.org'
             AND NOT j.dead AND j.ready AND j.due_at<=now()
             AND j.lease_until<=now()
             AND {bulk}
             AND ($2::text IS NULL OR ({seek}))
             AND ($2::text IS NULL OR $4::float8 IS NOT NULL)
             AND (
               ({VALID_JOB})
               OR j.task COLLATE "C" NOT IN
                    ('mb-lookup','mb-albums','mb-songs','mb-search','mb-releases','mb-release')
             )
             AND EXISTS (SELECT 1 FROM source_controls s
                         WHERE s.source='musicbrainz'
                           AND s.source COLLATE "C"='musicbrainz' AND NOT s.paused)
           ORDER BY {order} LIMIT 1 FOR UPDATE OF j SKIP LOCKED"#
    )
}

pub enum WorkerError {
    Configuration(&'static str),
    Database(sqlx::Error),
    MissingBudget,
    TimedOut,
    HostBudget,
}

impl fmt::Debug for WorkerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl fmt::Display for WorkerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(message) => formatter.write_str(message),
            Self::Database(_) => formatter.write_str("catalog worker database operation failed"),
            Self::MissingBudget => formatter.write_str("catalog admission budget is missing"),
            Self::TimedOut => formatter.write_str("catalog worker operation timed out"),
            Self::HostBudget => {
                formatter.write_str("MusicBrainz host deadline could not be secured")
            }
        }
    }
}

impl std::error::Error for WorkerError {}

impl From<sqlx::Error> for WorkerError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl WorkerError {
    fn is_transient(&self) -> bool {
        match self {
            Self::TimedOut | Self::Database(sqlx::Error::PoolTimedOut) => true,
            Self::Database(sqlx::Error::Database(error)) => matches!(
                error.code().as_deref(),
                Some("57014" | "55P03" | "40P01" | "40001")
            ),
            Self::Database(sqlx::Error::Io(error)) => matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ),
            _ => false,
        }
    }
}

fn contention_delay(attempt: u32) -> Duration {
    Duration::from_millis((250_u64 << attempt.min(5)).min(5000))
}

async fn wait_for_retry(shutdown: &mut watch::Receiver<bool>, attempt: u32) -> bool {
    if *shutdown.borrow() {
        return true;
    }
    tokio::select! {
        _ = tokio::time::sleep(contention_delay(attempt)) => false,
        result = shutdown.changed() => result.is_err() || *shutdown.borrow(),
    }
}

pub fn worker_enabled(value: Option<&str>) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some(value) if value.eq_ignore_ascii_case("false") => Ok(false),
        Some(value) if value.eq_ignore_ascii_case("true") => Ok(true),
        Some(_) => Err("CATALOG_MUSICBRAINZ_ARTIST_WORKER must be true or false"),
    }
}

pub fn source_enabled(value: Option<&str>) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some(value) if value.eq_ignore_ascii_case("true") => Ok(true),
        Some(value) if value.eq_ignore_ascii_case("false") => Ok(false),
        Some(_) => Err("MUSICBRAINZ_ENABLED must be true or false"),
    }
}

pub fn compatible_link_sources(
    public_sources: Option<&str>,
    ytmusic_enabled: Option<&str>,
) -> Result<(), &'static str> {
    let sources = public_sources
        .ok_or("Set PUBLIC_SOURCES to match Python (only SoundCloud may be enabled)")?;
    let mut soundcloud = false;
    for source in sources.split(',').filter(|source| !source.is_empty()) {
        if source != "soundcloud" || soundcloud {
            return Err("PUBLIC_SOURCES must be empty or contain only soundcloud");
        }
        soundcloud = true;
    }
    if !ytmusic_enabled.is_some_and(|value| value.eq_ignore_ascii_case("false")) {
        return Err("Set YTMUSIC_ENABLED=false to match the existing catalog configuration");
    }
    Ok(())
}

pub fn max_entities(value: Option<&str>) -> Result<i64, &'static str> {
    let value = value
        .ok_or("Set MAX_ENTITIES to the existing catalog's configured limit")?
        .parse::<i64>()
        .map_err(|_| "MAX_ENTITIES must be between 100 and 1000000000")?;
    if !(100..=1_000_000_000).contains(&value) {
        return Err("MAX_ENTITIES must be between 100 and 1000000000");
    }
    Ok(value)
}

/// Read the same MusicBrainz override used by the Python catalog.
pub fn request_interval(value: Option<&str>) -> Result<f64, &'static str> {
    let mut musicbrainz = None;
    for entry in value
        .ok_or("Set SOURCE_INTERVAL_OVERRIDES to the existing MusicBrainz interval")?
        .split(',')
        .filter(|s| !s.is_empty())
    {
        let (source, seconds) = entry
            .split_once('=')
            .ok_or("SOURCE_INTERVAL_OVERRIDES must contain source=seconds pairs")?;
        if source.is_empty() || source.trim() != source {
            return Err("SOURCE_INTERVAL_OVERRIDES must contain source=seconds pairs");
        }
        let seconds = seconds
            .parse::<f64>()
            .map_err(|_| "Invalid SOURCE_INTERVAL_OVERRIDES interval")?;
        if !seconds.is_finite() || !(0.1..=3600.0).contains(&seconds) {
            return Err("Invalid SOURCE_INTERVAL_OVERRIDES interval");
        }
        if source == "musicbrainz" {
            if musicbrainz.is_some() || seconds < 1.0 {
                return Err("MusicBrainz requires one override of at least one second");
            }
            musicbrainz = Some(seconds);
        }
    }
    musicbrainz.ok_or("Set SOURCE_INTERVAL_OVERRIDES to include musicbrainz=seconds")
}

fn valid_contact(contact: &str) -> bool {
    if contact.is_empty()
        || contact.len() > 200
        || !contact.is_ascii()
        || contact
            .bytes()
            .any(|byte| !(b'!'..=b'~').contains(&byte) || matches!(byte, b'(' | b')'))
    {
        return false;
    }
    if let Some((local, domain)) = contact.split_once('@') {
        return !local.is_empty()
            && local
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
            && domain.contains('.')
            && domain.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
    }
    reqwest::Url::parse(contact).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

#[derive(Clone)]
struct SearchCursor {
    lane: i64,
    bulk_only: bool,
    due_at: String,
    key: String,
    priority: f64,
}

#[derive(Clone)]
pub struct ArtistWorker {
    pool: PgPool,
    mirror: Option<PgPool>,
    provider: Arc<MusicBrainz>,
    max_entities: i64,
    interval: f64,
    search_cursor: Arc<Mutex<Option<SearchCursor>>>,
}

impl ArtistWorker {
    pub fn new(
        state: &AppState,
        contact: Option<&str>,
        max_entities: i64,
        interval: f64,
        public_sources: Option<&str>,
        ytmusic_enabled: Option<&str>,
    ) -> Result<Self, WorkerError> {
        compatible_link_sources(public_sources, ytmusic_enabled)
            .map_err(WorkerError::Configuration)?;
        if !contact.is_some_and(valid_contact) {
            return Err(WorkerError::Configuration(
                "The artist worker requires MUSICBRAINZ_CONTACT with an operator email or URL",
            ));
        }
        if !(100..=1_000_000_000).contains(&max_entities)
            || !interval.is_finite()
            || !(1.0..=3600.0).contains(&interval)
        {
            return Err(WorkerError::Configuration("Invalid artist worker limits"));
        }
        let pool = state
            .write_database
            .clone()
            .ok_or(WorkerError::Configuration(
                "The artist worker requires a writable DATABASE_URL",
            ))?;
        let provider = state.musicbrainz.clone().ok_or(WorkerError::Configuration(
            "The artist worker requires MUSICBRAINZ_CONTACT",
        ))?;
        let mirror = match std::env::var("MUSICBRAINZ_MIRROR_DATABASE_URL") {
            Ok(url) => {
                let options = PgConnectOptions::from_str(&url).map_err(|_| {
                    WorkerError::Configuration("Invalid MusicBrainz mirror database configuration")
                })?;
                Some(
                    PgPoolOptions::new()
                        .max_connections(1)
                        .acquire_timeout(Duration::from_secs(1))
                        .connect_lazy_with(
                            options.options([("default_transaction_read_only", "on")]),
                        ),
                )
            }
            Err(std::env::VarError::NotPresent) => None,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(WorkerError::Configuration(
                    "Invalid MusicBrainz mirror database configuration",
                ))
            }
        };
        Ok(Self {
            pool,
            mirror,
            provider,
            max_entities,
            interval,
            search_cursor: Arc::new(Mutex::new(None)),
        })
    }

    /// Stop claiming on shutdown and drain the one bounded in-flight job.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) -> Result<(), WorkerError> {
        let mut contention = 0_u32;
        loop {
            if *shutdown.borrow() {
                return Ok(());
            }
            let claim = tokio::time::timeout(Duration::from_secs(10), self.claim())
                .await
                .unwrap_or(Err(WorkerError::TimedOut));
            let job = match claim {
                Ok(job) => job,
                Err(error) if error.is_transient() => {
                    eprintln!("catalog_artist_database_contention action=claim");
                    if wait_for_retry(&mut shutdown, contention).await {
                        return Ok(());
                    }
                    contention = contention.saturating_add(1);
                    continue;
                }
                Err(error) => return Err(error),
            };
            match job {
                Some(job) => {
                    if *shutdown.borrow() {
                        self.defer_owned(&job, "worker shutting down", 1.0).await?;
                        return Ok(());
                    }
                    let result = tokio::time::timeout(Duration::from_secs(35), self.process(&job))
                        .await
                        .unwrap_or(Err(WorkerError::TimedOut));
                    match result {
                        Ok(()) => contention = 0,
                        Err(error) if error.is_transient() => {
                            eprintln!("catalog_artist_database_contention action=process");
                            self.defer_owned(&job, "Catalog database contention", 5.0)
                                .await?;
                            if wait_for_retry(&mut shutdown, contention).await {
                                return Ok(());
                            }
                            contention = contention.saturating_add(1);
                        }
                        Err(error) => return Err(error),
                    }
                }
                None => {
                    contention = 0;
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                        changed = shutdown.changed() => {
                            if changed.is_err() || *shutdown.borrow() {
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
    }

    async fn defer_owned(
        &self,
        job: &CrawlJob,
        message: &'static str,
        delay: f64,
    ) -> Result<(), WorkerError> {
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            self.finish_failure(job, message, delay, true),
        )
        .await
        .unwrap_or(Err(WorkerError::TimedOut));
        match result {
            Ok(_) => Ok(()),
            Err(error) if error.is_transient() => {
                eprintln!("catalog_artist_lease_recovery_pending");
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    async fn claim(&self) -> Result<Option<CrawlJob>, WorkerError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '2000ms'")
            .execute(&mut *tx)
            .await?;
        let enabled: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM source_controls \
             WHERE source='musicbrainz' AND source COLLATE \"C\"='musicbrainz' AND NOT paused)",
        )
        .fetch_one(&mut *tx)
        .await?;
        if !enabled {
            tx.commit().await?;
            return Ok(None);
        }

        let promote = promotion_query();
        sqlx::query(&promote)
            .bind(ID_PATTERN)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO host_budgets(host) VALUES ('musicbrainz.org') ON CONFLICT DO NOTHING",
        )
        .execute(&mut *tx)
        .await?;
        let host = sqlx::query(
            "SELECT crawl_sequence FROM host_budgets \
             WHERE host='musicbrainz.org' AND host COLLATE \"C\"='musicbrainz.org' \
               AND next_at<=clock_timestamp() FOR UPDATE SKIP LOCKED",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(host) = host else {
            tx.commit().await?;
            return Ok(None);
        };
        let lane: i64 = host.try_get("crawl_sequence")?;
        // Resume after bounded batches instead of rescanning malformed searches forever.
        let mut cursor = self.search_cursor.lock().await;
        let previous = cursor.clone().filter(|cursor| cursor.lane == lane);
        let mut skipped_searches = 0;
        let mut row = None;
        for bulk_only in [true, false] {
            if bulk_only && !(1..=3).contains(&lane) {
                continue;
            }
            if bulk_only && previous.as_ref().is_some_and(|cursor| !cursor.bulk_only) {
                continue;
            }
            let mut position = previous
                .clone()
                .filter(|cursor| cursor.bulk_only == bulk_only);
            loop {
                let selected = sqlx::query(&candidate_query(lane, bulk_only))
                    .bind(ID_PATTERN)
                    .bind(position.as_ref().map(|cursor| cursor.due_at.as_str()))
                    .bind(position.as_ref().map(|cursor| cursor.key.as_str()))
                    .bind(position.as_ref().map(|cursor| cursor.priority))
                    .fetch_optional(&mut *tx)
                    .await?;
                let Some(selected) = selected else {
                    break;
                };
                let task: String = selected.try_get("task")?;
                let query: String = selected.try_get("provider_id")?;
                if task == "mb-search" && !search::validate_query(&query) {
                    position = Some(SearchCursor {
                        lane,
                        bulk_only,
                        due_at: selected.try_get("cursor_due")?,
                        key: selected.try_get("key")?,
                        priority: selected.try_get("priority")?,
                    });
                    skipped_searches += 1;
                    if skipped_searches >= INVALID_SEARCH_BATCH {
                        tx.commit().await?;
                        *cursor = position;
                        return Ok(None);
                    }
                    continue;
                }
                row = Some(selected);
                break;
            }
            if row.is_some() {
                break;
            }
        }
        let Some(row) = row else {
            tx.commit().await?;
            *cursor = None;
            return Ok(None);
        };
        let key: String = row.try_get("key")?;
        let entity_key: Option<String> = row.try_get("entity_key")?;
        let id: String = row.try_get("provider_id")?;
        let attempts: i32 = row.try_get("attempts")?;
        let task_name: String = row.try_get("task")?;
        let kind: String = row.try_get("kind")?;
        let country: String = row.try_get("country")?;
        let page: i32 = row.try_get("page")?;
        let search_hash: Option<String> = row.try_get("search_hash")?;
        let task = match (task_name.as_str(), kind.as_str()) {
            ("mb-lookup", "song") => Some(CrawlTask::SongLookup),
            ("mb-lookup", "album") => Some(CrawlTask::AlbumLookup),
            _ => CrawlTask::from_name(&task_name),
        };
        let valid_target = match task {
            Some(CrawlTask::Artist | CrawlTask::Albums | CrawlTask::Songs) => {
                kind == "artist"
                    && (0..=100_000).contains(&page)
                    && (task != Some(CrawlTask::Artist) || page == 0)
                    && musicbrainz_id(&id).as_deref() == Some(id.as_str())
                    && entity_key.as_deref()
                        == Some(format!("musicbrainz:global:artist:{id}").as_str())
                    && key == format!("{task_name}:musicbrainz:global:artist:{id}:{page}")
            }
            Some(CrawlTask::Search) => {
                kind == "song"
                    && page == 0
                    && entity_key.is_none()
                    && search::validate_query(&id)
                    && search_hash
                        .as_deref()
                        .is_some_and(|hash| key == format!("mb-search:global:song:{hash}"))
            }
            Some(CrawlTask::SongLookup | CrawlTask::AlbumLookup | CrawlTask::Releases) => {
                let expected_kind = if task == Some(CrawlTask::SongLookup) {
                    "song"
                } else {
                    "album"
                };
                kind == expected_kind
                    && page == 0
                    && musicbrainz_id(&id).as_deref() == Some(id.as_str())
                    && entity_key.as_deref()
                        == Some(format!("musicbrainz:global:{expected_kind}:{id}").as_str())
                    && key == format!("{task_name}:musicbrainz:global:{expected_kind}:{id}:0")
            }
            Some(CrawlTask::Release) => {
                let album = entity_key
                    .as_deref()
                    .and_then(|key| key.strip_prefix("musicbrainz:global:album:"));
                kind == "album"
                    && (0..=999).contains(&page)
                    && musicbrainz_id(&id).as_deref() == Some(id.as_str())
                    && album.is_some_and(|group| musicbrainz_id(group).as_deref() == Some(group))
                    && key
                        == format!(
                            "mb-release:{}:{id}:{page}",
                            entity_key.as_deref().unwrap_or_default()
                        )
            }
            None => false,
        };
        let valid = valid_target && country == "global" && (0..MAX_ATTEMPTS).contains(&attempts);
        if !valid {
            tx.commit().await?;
            *cursor = None;
            return Ok(None);
        }
        let task = task.expect("validated task");
        let entity_key = entity_key.unwrap_or_default();
        let admission: String = sqlx::query_scalar(
            "UPDATE host_budgets SET next_at=clock_timestamp()+make_interval(secs=>$1), \
             crawl_sequence=(crawl_sequence+1)%5 WHERE host='musicbrainz.org' \
             RETURNING next_at::text",
        )
        .bind(self.interval)
        .fetch_one(&mut *tx)
        .await?;
        let token = Uuid::new_v4();
        sqlx::query(
            "UPDATE jobs SET lease_token=$1,lease_until=clock_timestamp()+make_interval(secs=>$2) \
             WHERE key=$3",
        )
        .bind(token)
        .bind(LEASE_SECONDS)
        .bind(&key)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        *cursor = None;
        Ok(Some(CrawlJob {
            key,
            entity_key,
            id,
            task,
            page,
            token,
            attempts,
            admission,
        }))
    }

    async fn preflight(&self, job: &CrawlJob) -> Result<Admission<'_>, WorkerError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '2000ms'")
            .execute(&mut *tx)
            .await?;
        let admitted: Option<bool> = sqlx::query_scalar(
            "SELECT next_at=($1::text)::timestamptz AND next_at>clock_timestamp() \
             FROM host_budgets WHERE host='musicbrainz.org' \
             AND host COLLATE \"C\"='musicbrainz.org' FOR UPDATE SKIP LOCKED",
        )
        .bind(&job.admission)
        .fetch_optional(&mut *tx)
        .await?;
        if admitted != Some(true) {
            tx.rollback().await?;
            return Ok(Admission::Lost);
        }
        let query = format!(
            r#"SELECT
                 EXISTS(SELECT 1 FROM jobs j WHERE {VALID_JOB} AND j.key=$2
                        AND j.key COLLATE "C"=$2 COLLATE "C"
                        AND j.provider_id COLLATE "C"=$3 COLLATE "C" AND j.lease_token=$4
                        AND j.attempts=$5 AND j.task COLLATE "C"=$6 COLLATE "C" AND j.page=$7
                        AND j.lease_until>clock_timestamp()) AS owned,
                 coalesce((SELECT paused FROM source_controls
                           WHERE source='musicbrainz'
                             AND source COLLATE "C"='musicbrainz'),true) AS paused"#
        );
        let row = sqlx::query(&query)
            .bind(ID_PATTERN)
            .bind(&job.key)
            .bind(&job.id)
            .bind(job.token)
            .bind(job.attempts)
            .bind(job.task.name())
            .bind(job.page)
            .fetch_one(&mut *tx)
            .await?;
        if !row.try_get::<bool, _>("owned")? {
            tx.rollback().await?;
            Ok(Admission::LeaseLost)
        } else if row.try_get::<bool, _>("paused")? {
            tx.rollback().await?;
            Ok(Admission::Paused)
        } else {
            Ok(Admission::Ready(tx))
        }
    }

    async fn process(&self, job: &CrawlJob) -> Result<(), WorkerError> {
        let admission = tokio::time::timeout(Duration::from_secs(4), self.preflight(job))
            .await
            .map_err(|_| WorkerError::TimedOut)??;
        let mut host = match admission {
            Admission::LeaseLost => return Ok(()),
            Admission::Paused => {
                self.finish_failure(job, "MusicBrainz source paused", 30.0, true)
                    .await?;
                return Ok(());
            }
            Admission::Lost => {
                self.finish_failure(job, "MusicBrainz admission expired", 1.0, true)
                    .await?;
                return Ok(());
            }
            Admission::Ready(host) => host,
        };
        if self.mirror.is_some()
            && job.task == CrawlTask::Release
            && job.page == 0
            && self.is_mirror_retry(job).await?
        {
            host.commit().await.map_err(|_| WorkerError::HostBudget)?;
            let published = matches!(
                tokio::time::timeout(Duration::from_secs(8), self.publish_tracklist(job)).await,
                Ok(Ok(Some(true)))
            );
            self.finish_mirror_retry(job, published).await?;
            return Ok(());
        }
        // Keep the host row locked through the bounded request so another
        // dispatcher cannot start before this request's actual start.
        let result = tokio::time::timeout(Duration::from_secs(24), async {
            let result = tokio::time::timeout(Duration::from_secs(8), async {
                match job.task {
                    CrawlTask::Artist => fetch_artist(&self.provider, &job.id)
                        .await
                        .map(Fetched::Artist),
                    CrawlTask::Albums | CrawlTask::Songs => {
                        discography::fetch_page(&self.provider, job)
                            .await
                            .map(Fetched::Page)
                    }
                    CrawlTask::Search => search::fetch_page(&self.provider, job)
                        .await
                        .map(Fetched::Page),
                    CrawlTask::SongLookup => lookup::fetch(&self.provider, job, "song")
                        .await
                        .map(Fetched::Detail),
                    CrawlTask::AlbumLookup => lookup::fetch(&self.provider, job, "album")
                        .await
                        .map(Fetched::Detail),
                    CrawlTask::Releases => discography::fetch_releases(&self.provider, job)
                        .await
                        .map(Fetched::Releases),
                    CrawlTask::Release => discography::fetch_page(&self.provider, job)
                        .await
                        .map(Fetched::Page),
                }
            })
            .await
            .unwrap_or(Err(FetchError::Failed("MusicBrainz request timed out")));
            let delay = match &result {
                Err(FetchError::Deferred(_, seconds)) => self.interval.max(*seconds),
                _ => self.interval,
            };
            extend_host_with_retry(&mut host, delay).await?;
            host.commit().await.map_err(|_| WorkerError::HostBudget)?;
            Ok::<_, WorkerError>(result)
        })
        .await
        .map_err(|_| WorkerError::HostBudget)??;
        match result {
            Ok(data) => {
                let mut mirror_failed = false;
                if job.task == CrawlTask::Release
                    && job.page == 0
                    && self.mirror.is_some()
                    && !matches!(
                        tokio::time::timeout(Duration::from_secs(8), self.publish_tracklist(job))
                            .await,
                        Ok(Ok(None | Some(true)))
                    )
                {
                    mirror_failed = true;
                    eprintln!("catalog_tracklist_not_published key={}", job.entity_key);
                }
                match self.ingest_with_retry(job, &data, mirror_failed).await? {
                    IngestOutcome::Stored => {
                        eprintln!("catalog_artist_ingested key={}", job.entity_key);
                    }
                    IngestOutcome::LeaseLost => {
                        eprintln!("catalog_artist_lease_lost key={}", job.entity_key);
                    }
                    IngestOutcome::Conflict => {
                        self.finish_failure(
                            job,
                            "Conflicting catalog entity or continuation evidence",
                            retry_delay(job.attempts),
                            false,
                        )
                        .await?;
                    }
                    IngestOutcome::Capacity => {
                        self.finish_failure(
                            job,
                            "Catalog capacity reached",
                            retry_delay(job.attempts),
                            false,
                        )
                        .await?;
                    }
                    IngestOutcome::Paused => {
                        self.finish_failure(job, "MusicBrainz source paused", 30.0, true)
                            .await?;
                    }
                    IngestOutcome::PolicyDeferred => {
                        eprintln!("catalog_artist_policy_deferred key={}", job.entity_key);
                    }
                }
            }
            Err(FetchError::Deferred(message, seconds)) => {
                self.finish_failure(job, message, seconds.min(MAX_DELAY), true)
                    .await?;
            }
            Err(FetchError::Failed(message)) => {
                self.finish_failure(job, message, retry_delay(job.attempts), false)
                    .await?;
            }
        }
        Ok(())
    }

    async fn publish_tracklist(&self, job: &CrawlJob) -> Result<Option<bool>, WorkerError> {
        let Some(mirror) = &self.mirror else {
            return Ok(None);
        };
        let Some(group) = job
            .entity_key
            .strip_prefix("musicbrainz:global:album:")
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            return Ok(None);
        };
        let Ok(release_id) = Uuid::parse_str(&job.id) else {
            return Ok(None);
        };
        let revision: Option<i64> = sqlx::query_scalar(
            r#"SELECT e.revision FROM catalog_rs_tracklist_selection s
               JOIN entities e ON e.key COLLATE "C"=$1 COLLATE "C"
               WHERE s.release_group_id=$2 AND s.release_id=$3 AND s.album_revision=e.revision
                 AND e.source COLLATE "C"='musicbrainz' AND e.origin COLLATE "C"='musicbrainz'
                 AND e.country COLLATE "C"='global' AND e.kind COLLATE "C"='album'
                 AND e.provider_id COLLATE "C"=$4 COLLATE "C""#,
        )
        .bind(&job.entity_key)
        .bind(group)
        .bind(release_id)
        .bind(group.to_string())
        .fetch_optional(&self.pool)
        .await?;
        let Some(album_revision) = revision else {
            return Ok(None);
        };
        let lease = ReleaseLease {
            release_group_id: group,
            release_id,
            album_revision,
            token: job.token,
        };
        let Some(observation) =
            tracklist_evidence::read_mirror_release_for_lease(mirror, &lease).await?
        else {
            return Ok(Some(false));
        };
        Ok(Some(
            mirror_snapshot::publish_selected(&self.pool, &lease, &observation).await?,
        ))
    }

    async fn is_mirror_retry(&self, job: &CrawlJob) -> Result<bool, WorkerError> {
        let Some(group) = job
            .entity_key
            .strip_prefix("musicbrainz:global:album:")
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            return Ok(false);
        };
        let Ok(release) = Uuid::parse_str(&job.id) else {
            return Ok(false);
        };
        Ok(sqlx::query_scalar(
            r#"SELECT EXISTS(SELECT 1 FROM catalog_rs_tracklist_selection s
               JOIN entities e ON e.key COLLATE "C"=$1 COLLATE "C"
               WHERE s.release_group_id=$2 AND s.release_id=$3 AND s.retry_pending
                 AND s.album_revision=e.revision
                 AND e.source COLLATE "C"='musicbrainz' AND e.origin COLLATE "C"='musicbrainz'
                 AND e.country COLLATE "C"='global' AND e.kind COLLATE "C"='album'
                 AND e.provider_id COLLATE "C"=s.release_group_id::text COLLATE "C")"#,
        )
        .bind(&job.entity_key)
        .bind(group)
        .bind(release)
        .fetch_one(&self.pool)
        .await?)
    }

    async fn finish_mirror_retry(
        &self,
        job: &CrawlJob,
        published: bool,
    ) -> Result<(), WorkerError> {
        let Some(group) = job
            .entity_key
            .strip_prefix("musicbrainz:global:album:")
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            return Ok(());
        };
        let Ok(release) = Uuid::parse_str(&job.id) else {
            return Ok(());
        };
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '2000ms'")
            .execute(&mut *tx)
            .await?;
        if lock_owned_job(&mut tx, job).await?.is_none() {
            return Ok(());
        }
        if source_paused(&mut tx).await? {
            fail_owned_job(&mut tx, job, "MusicBrainz source paused", 30.0, true).await?;
            tx.commit().await?;
            return Ok(());
        }
        let attempts: Option<i32> = sqlx::query_scalar(
            r#"UPDATE catalog_rs_tracklist_selection s SET
               retry_pending=NOT $4,retry_attempts=CASE WHEN $4 THEN 0
                   ELSE least(s.retry_attempts+1,12) END
               FROM entities e WHERE s.release_group_id=$2
                 AND s.release_id=$3 AND s.retry_pending
                 AND e.key COLLATE "C"=$1 COLLATE "C" AND e.revision=s.album_revision
                 AND e.source COLLATE "C"='musicbrainz' AND e.origin COLLATE "C"='musicbrainz'
                 AND e.country COLLATE "C"='global' AND e.kind COLLATE "C"='album'
                 AND e.provider_id COLLATE "C"=s.release_group_id::text COLLATE "C"
               RETURNING s.retry_attempts"#,
        )
        .bind(&job.entity_key)
        .bind(group)
        .bind(release)
        .bind(published)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(attempts) = attempts else {
            return Ok(());
        };
        if !published {
            let attempt = attempts.min(4) as u32;
            let delay = (300_u64 << attempt).min(3600) as f64;
            if !fail_owned_job(
                &mut tx,
                job,
                "MusicBrainz mirror snapshot unavailable",
                delay,
                true,
            )
            .await?
            {
                return Ok(());
            }
        } else if !complete_owned_job(&mut tx, job).await? {
            return Ok(());
        }
        tx.commit().await?;
        Ok(())
    }

    async fn ingest_with_retry(
        &self,
        job: &CrawlJob,
        data: &Fetched,
        mirror_failed: bool,
    ) -> Result<IngestOutcome, WorkerError> {
        for attempt in 0..5 {
            let outcome = match data {
                Fetched::Artist(artist) => self.ingest(job, artist).await,
                Fetched::Page(page) => {
                    discography::ingest_page(self, job, page, mirror_failed).await
                }
                Fetched::Detail(detail) => lookup::ingest(self, job, detail).await,
                Fetched::Releases(releases) => {
                    discography::ingest_releases(self, job, releases).await
                }
            };
            match outcome {
                Err(error) if error.is_transient() && attempt < 4 => {
                    eprintln!("catalog_artist_database_contention action=ingest");
                    tokio::time::sleep(contention_delay(attempt)).await;
                }
                result => return result,
            }
        }
        unreachable!("the final ingestion attempt always returns")
    }

    async fn finish_failure(
        &self,
        job: &CrawlJob,
        message: &'static str,
        delay: f64,
        deferred: bool,
    ) -> Result<bool, WorkerError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '2000ms'")
            .execute(&mut *tx)
            .await?;
        let changed = fail_owned_job(&mut tx, job, message, delay, deferred).await?;
        if changed {
            activity(
                &mut tx,
                if deferred { "deferred" } else { "failed" },
                &job.key,
                message,
                0,
            )
            .await?;
        }
        tx.commit().await?;
        if changed {
            eprintln!(
                "catalog_artist_{} key={} reason={}",
                if deferred { "deferred" } else { "failed" },
                job.entity_key,
                message
            );
        }
        Ok(changed)
    }

    async fn ingest(&self, job: &CrawlJob, artist: &Artist) -> Result<IngestOutcome, WorkerError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '2000ms'")
            .execute(&mut *tx)
            .await?;
        let budget: i64 = sqlx::query_scalar(
            "SELECT entities FROM catalog_budget WHERE singleton=true FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(WorkerError::MissingBudget)?;
        let Some((priority, demand)) = lock_owned_job(&mut tx, job).await? else {
            return Ok(IngestOutcome::LeaseLost);
        };
        if source_paused(&mut tx).await? {
            return Ok(IngestOutcome::Paused);
        }
        if !priority.is_finite() || !demand.is_finite() {
            return Ok(IngestOutcome::Conflict);
        }
        let old = sqlx::query(
            "SELECT key,source,origin,country,kind,provider_id,quality,title,artist,album,genres,url, \
             document,revision,indexed_revision FROM entities WHERE key=$1 FOR UPDATE",
        )
        .bind(&job.entity_key)
        .fetch_optional(&mut *tx)
        .await?;
        let url = format!("https://musicbrainz.org/artist/{}", job.id);
        let document = artist.document();
        let (is_new, changed, was_indexed) = if let Some(ref old) = old {
            if old.try_get::<String, _>("key")? != job.entity_key
                || old.try_get::<String, _>("source")? != "musicbrainz"
                || old.try_get::<String, _>("origin")? != "musicbrainz"
                || old.try_get::<String, _>("country")? != "global"
                || old.try_get::<String, _>("kind")? != "artist"
                || old.try_get::<String, _>("provider_id")? != job.id
            {
                return Ok(IngestOutcome::Conflict);
            }
            let revision: i64 = old.try_get("revision")?;
            let quality: i32 = old.try_get("quality")?;
            (
                false,
                quality <= 1
                    && (quality != 1
                        || old.try_get::<String, _>("title")? != artist.title
                        || old.try_get::<String, _>("artist")? != artist.title
                        || !old.try_get::<String, _>("album")?.is_empty()
                        || old.try_get::<Vec<String>, _>("genres")? != artist.genres
                        || old.try_get::<String, _>("url")? != url
                        || old.try_get::<String, _>("document")? != document),
                old.try_get::<Option<i64>, _>("indexed_revision")? == Some(revision),
            )
        } else {
            if budget >= self.max_entities {
                return Ok(IngestOutcome::Capacity);
            }
            (true, true, false)
        };
        let identity = format!("musicbrainz:artist:{}", job.id);
        sqlx::query(
            "INSERT INTO canonical_artists(identity,canonical_id) VALUES ($1,$1) \
             ON CONFLICT DO NOTHING",
        )
        .bind(&identity)
        .execute(&mut *tx)
        .await?;
        if changed {
            sqlx::query(
                "INSERT INTO source_metrics(source,entities,indexed) VALUES ('musicbrainz',$1,$2) \
                 ON CONFLICT(source) DO UPDATE SET \
                 entities=source_metrics.entities+excluded.entities, \
                 indexed=source_metrics.indexed+excluded.indexed",
            )
            .bind(i64::from(is_new))
            .bind(if changed && was_indexed { -1_i64 } else { 0 })
            .execute(&mut *tx)
            .await?;
        }
        let revision: i64 = if is_new {
            sqlx::query_scalar(
                "INSERT INTO entities \
                 (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document) \
                 VALUES ($1,'musicbrainz','musicbrainz',1,'global','artist',$2,$3,$3,'',$4,$5,$6) \
                 RETURNING revision",
            )
            .bind(&job.entity_key)
            .bind(&job.id)
            .bind(&artist.title)
            .bind(&artist.genres)
            .bind(&url)
            .bind(&document)
            .fetch_one(&mut *tx)
            .await?
        } else if changed {
            sqlx::query_scalar(
                "UPDATE entities SET title=$2,artist=$2,album='',genres=$3,url=$4,document=$5, \
                 origin='musicbrainz',quality=1,revision=nextval('entity_revision'), \
                 observed_at=clock_timestamp(),updated_at=clock_timestamp() \
                 WHERE key=$1 RETURNING revision",
            )
            .bind(&job.entity_key)
            .bind(&artist.title)
            .bind(&artist.genres)
            .bind(&url)
            .bind(&document)
            .fetch_one(&mut *tx)
            .await?
        } else {
            sqlx::query_scalar(
                "UPDATE entities SET observed_at=clock_timestamp() WHERE key=$1 RETURNING revision",
            )
            .bind(&job.entity_key)
            .fetch_one(&mut *tx)
            .await?
        };
        if changed {
            sqlx::query(
                "INSERT INTO vector_outbox(key,revision) VALUES ($1,$2) \
                 ON CONFLICT(key) DO UPDATE SET revision=excluded.revision,due_at=now(), \
                 attempts=0,dead=false,last_error=NULL",
            )
            .bind(&job.entity_key)
            .bind(revision)
            .execute(&mut *tx)
            .await?;
        }
        if is_new {
            sqlx::query("UPDATE catalog_budget SET entities=entities+1 WHERE singleton=true")
                .execute(&mut *tx)
                .await?;
        }
        let mut policy_blocked = false;
        for link in &artist.links {
            let Some(requires_review) = observe_artist_link(&mut tx, &job.entity_key, link).await?
            else {
                return Ok(IngestOutcome::Conflict);
            };
            policy_blocked |= requires_review;
        }
        if policy_blocked {
            const POLICY: &str = "MusicBrainz artist links require cross-provider policy review";
            if !fail_owned_job(&mut tx, job, POLICY, 86_400.0, true).await? {
                return Ok(IngestOutcome::LeaseLost);
            }
            activity(&mut tx, "deferred", &job.key, POLICY, 0).await?;
            tx.commit().await?;
            return Ok(IngestOutcome::PolicyDeferred);
        }
        for link in &artist.links {
            if link.provider == "musicbrainz"
                && !enqueue_musicbrainz(&mut tx, "mb-lookup", link.kind, &link.id, 5.0, 0.0).await?
            {
                return Ok(IngestOutcome::Conflict);
            }
        }
        for task in ["mb-albums", "mb-songs"] {
            if !enqueue_musicbrainz(
                &mut tx,
                task,
                "artist",
                &job.id,
                priority * 0.5,
                demand * 0.5,
            )
            .await?
            {
                return Ok(IngestOutcome::Conflict);
            }
        }
        if !complete_owned_job(&mut tx, job).await? {
            return Ok(IngestOutcome::LeaseLost);
        }
        activity(
            &mut tx,
            "crawled",
            &job.key,
            "Observed 1 metadata record",
            1,
        )
        .await?;
        tx.commit().await?;
        Ok(IngestOutcome::Stored)
    }
}

async fn lock_owned_job(
    tx: &mut Transaction<'_, Postgres>,
    job: &CrawlJob,
) -> Result<Option<(f64, f64)>, WorkerError> {
    let query = format!(
        r#"SELECT j.priority,j.demand_priority FROM jobs j WHERE {VALID_JOB} AND j.key=$2
             AND j.key COLLATE "C"=$2 COLLATE "C"
             AND j.provider_id COLLATE "C"=$3 COLLATE "C"
             AND j.lease_token=$4 AND j.attempts=$5
             AND j.task COLLATE "C"=$6 COLLATE "C" AND j.page=$7
             AND j.lease_until>clock_timestamp() FOR UPDATE OF j"#
    );
    let row = sqlx::query(&query)
        .bind(ID_PATTERN)
        .bind(&job.key)
        .bind(&job.id)
        .bind(job.token)
        .bind(job.attempts)
        .bind(job.task.name())
        .bind(job.page)
        .fetch_optional(&mut **tx)
        .await?;
    row.map(|row| Ok((row.try_get("priority")?, row.try_get("demand_priority")?)))
        .transpose()
}

async fn source_paused(tx: &mut Transaction<'_, Postgres>) -> Result<bool, sqlx::Error> {
    let paused: Option<bool> = sqlx::query_scalar(
        r#"SELECT paused FROM source_controls
           WHERE source='musicbrainz' AND source COLLATE "C"='musicbrainz' FOR SHARE"#,
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(paused.unwrap_or(true))
}

async fn fail_owned_job(
    tx: &mut Transaction<'_, Postgres>,
    job: &CrawlJob,
    message: &str,
    delay: f64,
    deferred: bool,
) -> Result<bool, sqlx::Error> {
    let query = format!(
        r#"UPDATE jobs j SET attempts=j.attempts+$2,dead=(j.attempts+$2 >= $3),
             last_error=$4,due_at=clock_timestamp()+make_interval(secs=>$5),
             ready=false,lease_until='-infinity',lease_token=NULL
           WHERE {VALID_JOB} AND j.key=$6 AND j.key COLLATE "C"=$6 COLLATE "C"
             AND j.provider_id COLLATE "C"=$7 COLLATE "C" AND j.lease_token=$8
             AND j.attempts=$9 AND j.task COLLATE "C"=$10 COLLATE "C" AND j.page=$11
             AND j.lease_until>clock_timestamp() RETURNING j.key"#
    );
    Ok(sqlx::query(&query)
        .bind(ID_PATTERN)
        .bind(if deferred { 0_i32 } else { 1_i32 })
        .bind(MAX_ATTEMPTS)
        .bind(message)
        .bind(delay.clamp(1.0, MAX_DELAY))
        .bind(&job.key)
        .bind(&job.id)
        .bind(job.token)
        .bind(job.attempts)
        .bind(job.task.name())
        .bind(job.page)
        .fetch_optional(&mut **tx)
        .await?
        .is_some())
}

async fn complete_owned_job(
    tx: &mut Transaction<'_, Postgres>,
    job: &CrawlJob,
) -> Result<bool, WorkerError> {
    let complete = format!(
        r#"UPDATE jobs j SET due_at=clock_timestamp()+make_interval(secs=>$2),ready=false,
             lease_until='-infinity',lease_token=NULL,attempts=0,last_error=NULL,
             priority=CASE WHEN j.demand_priority>0 AND j.priority<=j.demand_priority
                           THEN 0 ELSE j.priority END,demand_priority=0
           WHERE {VALID_JOB} AND j.key=$3 AND j.key COLLATE "C"=$3 COLLATE "C"
             AND j.provider_id COLLATE "C"=$4 COLLATE "C" AND j.lease_token=$5
             AND j.attempts=$6 AND j.task COLLATE "C"=$7 COLLATE "C" AND j.page=$8
             AND j.lease_until>clock_timestamp() RETURNING j.key"#
    );
    Ok(sqlx::query(&complete)
        .bind(ID_PATTERN)
        .bind(if job.task == CrawlTask::Search {
            SEARCH_REFRESH_SECONDS
        } else {
            REFRESH_SECONDS
        })
        .bind(&job.key)
        .bind(&job.id)
        .bind(job.token)
        .bind(job.attempts)
        .bind(job.task.name())
        .bind(job.page)
        .fetch_optional(&mut **tx)
        .await?
        .is_some())
}

async fn enqueue_musicbrainz(
    tx: &mut Transaction<'_, Postgres>,
    task: &str,
    kind: &str,
    id: &str,
    priority: f64,
    demand: f64,
) -> Result<bool, sqlx::Error> {
    enqueue_musicbrainz_page(tx, task, kind, id, 0, priority, demand).await
}

async fn enqueue_musicbrainz_page(
    tx: &mut Transaction<'_, Postgres>,
    task: &str,
    kind: &str,
    id: &str,
    page: i32,
    priority: f64,
    demand: f64,
) -> Result<bool, sqlx::Error> {
    let entity = format!("musicbrainz:global:{kind}:{id}");
    let key = format!("{task}:{entity}:{page}");
    sqlx::query(
        r#"INSERT INTO jobs
           (key,task,entity_key,country,kind,provider_id,priority,page,source,host,demand_priority)
           VALUES ($1,$2,$3,'global',$4,$5,$6,$8,'musicbrainz','musicbrainz.org',$7)
           ON CONFLICT(key) DO UPDATE SET
             priority=greatest(jobs.priority,excluded.priority),
             demand_priority=greatest(jobs.demand_priority,excluded.demand_priority)
           WHERE jobs.task COLLATE "C"=excluded.task COLLATE "C"
             AND jobs.entity_key COLLATE "C"=excluded.entity_key COLLATE "C"
             AND jobs.country COLLATE "C"='global'
             AND jobs.kind COLLATE "C"=excluded.kind COLLATE "C"
             AND jobs.provider_id COLLATE "C"=excluded.provider_id COLLATE "C"
             AND jobs.page=excluded.page AND jobs.source COLLATE "C"='musicbrainz'
             AND jobs.host COLLATE "C"='musicbrainz.org'
             AND (jobs.priority<excluded.priority OR jobs.demand_priority<excluded.demand_priority)"#,
    )
    .bind(&key)
    .bind(task)
    .bind(&entity)
    .bind(kind)
    .bind(id)
    .bind(priority.max(demand))
    .bind(demand)
    .bind(page)
    .execute(&mut **tx)
    .await?;
    sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM jobs WHERE key=$1 AND key COLLATE "C"=$1 COLLATE "C"
             AND task COLLATE "C"=$2 COLLATE "C" AND entity_key COLLATE "C"=$3 COLLATE "C"
             AND country COLLATE "C"='global' AND kind COLLATE "C"=$4 COLLATE "C"
             AND provider_id COLLATE "C"=$5 COLLATE "C" AND page=$6
             AND source COLLATE "C"='musicbrainz' AND host COLLATE "C"='musicbrainz.org'
             AND priority>'-Infinity'::float8 AND priority<'Infinity'::float8
             AND demand_priority>'-Infinity'::float8 AND demand_priority<'Infinity'::float8)"#,
    )
    .bind(&key)
    .bind(task)
    .bind(entity)
    .bind(kind)
    .bind(id)
    .bind(page)
    .fetch_one(&mut **tx)
    .await
}

async fn enqueue_musicbrainz_release(
    tx: &mut Transaction<'_, Postgres>,
    album_key: &str,
    release_id: &str,
    page: i32,
    priority: f64,
    demand: f64,
) -> Result<bool, sqlx::Error> {
    let album_id = album_key.strip_prefix("musicbrainz:global:album:");
    if !album_id.is_some_and(|id| musicbrainz_id(id).as_deref() == Some(id))
        || musicbrainz_id(release_id).as_deref() != Some(release_id)
        || !(0..=999).contains(&page)
        || !priority.is_finite()
        || !demand.is_finite()
    {
        return Ok(false);
    }
    let key = format!("mb-release:{album_key}:{release_id}:{page}");
    sqlx::query(
        r#"INSERT INTO jobs
           (key,task,entity_key,country,kind,provider_id,priority,page,source,host,demand_priority)
           VALUES ($1,'mb-release',$2,'global','album',$3,$4,$6,'musicbrainz','musicbrainz.org',$5)
           ON CONFLICT(key) DO UPDATE SET
             priority=greatest(jobs.priority,excluded.priority),
             demand_priority=greatest(jobs.demand_priority,excluded.demand_priority)
           WHERE jobs.task COLLATE "C"='mb-release'
             AND jobs.entity_key COLLATE "C"=excluded.entity_key COLLATE "C"
             AND jobs.country COLLATE "C"='global' AND jobs.kind COLLATE "C"='album'
             AND jobs.provider_id COLLATE "C"=excluded.provider_id COLLATE "C"
             AND jobs.page=excluded.page AND jobs.source COLLATE "C"='musicbrainz'
             AND jobs.host COLLATE "C"='musicbrainz.org'
             AND (jobs.priority<excluded.priority OR jobs.demand_priority<excluded.demand_priority)"#,
    )
    .bind(&key)
    .bind(album_key)
    .bind(release_id)
    .bind(priority.max(demand))
    .bind(demand)
    .bind(page)
    .execute(&mut **tx)
    .await?;
    sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM jobs WHERE key=$1 AND key COLLATE "C"=$1 COLLATE "C"
             AND task COLLATE "C"='mb-release' AND entity_key COLLATE "C"=$2 COLLATE "C"
             AND country COLLATE "C"='global' AND kind COLLATE "C"='album'
             AND provider_id COLLATE "C"=$3 COLLATE "C" AND page=$4
             AND source COLLATE "C"='musicbrainz' AND host COLLATE "C"='musicbrainz.org'
             AND priority>'-Infinity'::float8 AND priority<'Infinity'::float8
             AND demand_priority>'-Infinity'::float8 AND demand_priority<'Infinity'::float8)"#,
    )
    .bind(&key)
    .bind(album_key)
    .bind(release_id)
    .bind(page)
    .fetch_one(&mut **tx)
    .await
}

async fn observe_artist_link(
    tx: &mut Transaction<'_, Postgres>,
    entity: &str,
    link: &ArtistLink,
) -> Result<Option<bool>, sqlx::Error> {
    if link.provider == "musicbrainz" {
        let target = format!("musicbrainz:global:{}:{}", link.kind, link.id);
        let invalid: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(SELECT 1 FROM entities WHERE key=$1
                 AND (key COLLATE "C"<>$1 COLLATE "C"
                   OR source COLLATE "C"<>'musicbrainz'
                   OR origin COLLATE "C"<>'musicbrainz'
                   OR country COLLATE "C"<>'global'
                   OR kind COLLATE "C"<>$2 COLLATE "C"
                   OR provider_id COLLATE "C"<>$3 COLLATE "C"))"#,
        )
        .bind(target)
        .bind(link.kind)
        .bind(&link.id)
        .fetch_one(&mut **tx)
        .await?;
        if invalid {
            return Ok(None);
        }
    }
    sqlx::query(
        "INSERT INTO entity_links(key,provider,kind,identifier,url) VALUES ($1,$2,$3,$4,$5) \
         ON CONFLICT(key,provider,kind,identifier) DO NOTHING",
    )
    .bind(entity)
    .bind(link.provider)
    .bind(link.kind)
    .bind(&link.id)
    .bind(&link.url)
    .execute(&mut **tx)
    .await?;
    let row = sqlx::query(
        "SELECT key,provider,kind,identifier,canonical_status FROM entity_links \
         WHERE key=$1 AND provider=$2 AND kind=$3 AND identifier=$4",
    )
    .bind(entity)
    .bind(link.provider)
    .bind(link.kind)
    .bind(&link.id)
    .fetch_one(&mut **tx)
    .await?;
    if row.try_get::<String, _>("key")? != entity
        || row.try_get::<String, _>("provider")? != link.provider
        || row.try_get::<String, _>("kind")? != link.kind
        || row.try_get::<String, _>("identifier")? != link.id
    {
        return Ok(None);
    }
    let status: String = row.try_get("canonical_status")?;
    Ok(Some(
        link.kind == "artist"
            && status != "excluded"
            && !matches!(link.provider, "amazon" | "soundcloud"),
    ))
}

async fn activity(
    tx: &mut Transaction<'_, Postgres>,
    action: &str,
    key: &str,
    detail: &str,
    amount: i32,
) -> Result<(), sqlx::Error> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO activity(role,source,action,key,detail,amount) \
         VALUES ('crawler','musicbrainz',$1,$2,$3,$4) RETURNING id",
    )
    .bind(action)
    .bind(key)
    .bind(detail)
    .bind(amount)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM activity WHERE id<$1")
        .bind(id - 2000)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn extend_host(tx: &mut Transaction<'_, Postgres>, seconds: f64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE host_budgets SET next_at=greatest(next_at, \
         CASE WHEN $1>$2 THEN 'infinity'::timestamptz \
         ELSE clock_timestamp()+make_interval(secs=>least($1,$2)) END) \
         WHERE host='musicbrainz.org'",
    )
    .bind(seconds)
    .bind(MAX_DELAY)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn extend_host_with_retry(
    tx: &mut Transaction<'_, Postgres>,
    seconds: f64,
) -> Result<(), WorkerError> {
    for attempt in 0..5 {
        let mut savepoint = tx.begin().await.map_err(|_| WorkerError::HostBudget)?;
        match extend_host(&mut savepoint, seconds).await {
            Ok(()) => {
                savepoint
                    .commit()
                    .await
                    .map_err(|_| WorkerError::HostBudget)?;
                return Ok(());
            }
            Err(error) => {
                let error = WorkerError::Database(error);
                savepoint
                    .rollback()
                    .await
                    .map_err(|_| WorkerError::HostBudget)?;
                if !error.is_transient() {
                    return Err(error);
                }
                if attempt == 4 {
                    return Err(WorkerError::HostBudget);
                }
                eprintln!("catalog_artist_database_contention action=host_deadline");
                tokio::time::sleep(contention_delay(attempt)).await;
            }
        }
    }
    unreachable!("the final host deadline attempt always returns")
}

#[derive(Debug, Clone)]
struct CrawlJob {
    key: String,
    entity_key: String,
    id: String,
    task: CrawlTask,
    page: i32,
    token: Uuid,
    attempts: i32,
    admission: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CrawlTask {
    Artist,
    Albums,
    Songs,
    Search,
    SongLookup,
    AlbumLookup,
    Releases,
    Release,
}

enum Fetched {
    Artist(Artist),
    Page(discography::Page),
    Detail(lookup::Lookup),
    Releases(discography::ReleasesPage),
}

impl CrawlTask {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "mb-lookup" => Some(Self::Artist),
            "mb-albums" => Some(Self::Albums),
            "mb-songs" => Some(Self::Songs),
            "mb-search" => Some(Self::Search),
            "mb-releases" => Some(Self::Releases),
            "mb-release" => Some(Self::Release),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Artist => "mb-lookup",
            Self::Albums => "mb-albums",
            Self::Songs => "mb-songs",
            Self::Search => "mb-search",
            Self::SongLookup => "mb-lookup",
            Self::AlbumLookup => "mb-lookup",
            Self::Releases => "mb-releases",
            Self::Release => "mb-release",
        }
    }
}

enum Admission<'a> {
    Ready(Transaction<'a, Postgres>),
    Paused,
    Lost,
    LeaseLost,
}

#[derive(Debug, PartialEq, Eq)]
enum IngestOutcome {
    Stored,
    LeaseLost,
    Conflict,
    Capacity,
    Paused,
    PolicyDeferred,
}

#[derive(Debug)]
enum FetchError {
    Failed(&'static str),
    Deferred(&'static str, f64),
}

#[derive(Debug, PartialEq, Eq)]
struct Artist {
    title: String,
    genres: Vec<String>,
    links: Vec<ArtistLink>,
}

#[derive(Debug, PartialEq, Eq)]
struct ArtistLink {
    provider: &'static str,
    kind: &'static str,
    id: String,
    url: String,
}

impl Artist {
    fn document(&self) -> String {
        let mut parts = vec!["artist", self.title.as_str(), self.title.as_str()];
        parts.extend(self.genres.iter().map(String::as_str));
        parts.join(" | ")
    }
}

fn source_text(value: &Value, limit: usize) -> Result<String, FetchError> {
    let raw = value
        .as_str()
        .ok_or(FetchError::Failed("Invalid MusicBrainz artist metadata"))?;
    if raw
        .chars()
        .any(|character| character.is_control() && !character.is_whitespace())
    {
        return Err(FetchError::Failed("Invalid MusicBrainz artist metadata"));
    }
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() || text.chars().count() > limit {
        return Err(FetchError::Failed("Invalid MusicBrainz artist metadata"));
    }
    Ok(text)
}

fn musicbrainz_id(raw: &str) -> Option<String> {
    let canonical = Uuid::parse_str(raw).ok()?.to_string();
    raw.eq_ignore_ascii_case(&canonical).then_some(canonical)
}

fn spotify_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn channel_id(id: &str) -> bool {
    id.len() == 24
        && id.starts_with("UC")
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn positive_decimal(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 20
        && !id.starts_with('0')
        && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn soundcloud_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 60
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn approved_link(raw: &str) -> Result<Option<ArtistLink>, FetchError> {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return Ok(None);
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|port| port != 443)
        || raw
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ')
    {
        return Ok(None);
    }
    let mut parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
    let host = url.host_str().unwrap_or_default();
    if matches!(host, "open.spotify.com" | "deezer.com" | "www.deezer.com")
        && parts.len() == 3
        && parts[0].starts_with("intl-")
    {
        parts.remove(0);
    }
    let (provider, kind, id) = match (host, parts.as_slice()) {
        (
            host @ ("open.spotify.com" | "deezer.com" | "www.deezer.com"),
            [path @ ("artist" | "album" | "track"), id],
        ) => {
            if (host == "open.spotify.com" && !spotify_id(id))
                || (host != "open.spotify.com" && !positive_decimal(id))
            {
                return Err(FetchError::Failed("Invalid MusicBrainz relation identity"));
            }
            let kind = match *path {
                "artist" => "artist",
                "album" => "album",
                _ => "song",
            };
            (
                if host == "open.spotify.com" {
                    "spotify"
                } else {
                    "deezer"
                },
                kind,
                (*id).to_owned(),
            )
        }
        ("youtube.com" | "www.youtube.com" | "music.youtube.com", ["channel", id])
            if channel_id(id) =>
        {
            ("ytmusic", "artist", (*id).to_owned())
        }
        (
            "musicbrainz.org" | "www.musicbrainz.org",
            [path @ ("artist" | "release-group" | "recording"), id],
        ) => {
            let id = musicbrainz_id(id)
                .ok_or(FetchError::Failed("Invalid MusicBrainz relation identity"))?;
            let kind = match *path {
                "release-group" => "album",
                "recording" => "song",
                _ => "artist",
            };
            ("musicbrainz", kind, id)
        }
        ("discogs.com" | "www.discogs.com", [path @ ("artist" | "master" | "release"), id]) => {
            let id = id.split('-').next().unwrap_or_default();
            if !positive_decimal(id) {
                return Ok(None);
            }
            match *path {
                "artist" => ("discogs", "artist", id.to_owned()),
                "master" => ("discogs", "album", format!("m{id}")),
                _ => ("discogs", "album", format!("r{id}")),
            }
        }
        ("www.wikidata.org", ["wiki", id]) => {
            if !id.starts_with('Q')
                || id.len() > 16
                || !positive_decimal(id.strip_prefix('Q').unwrap_or_default())
            {
                return Err(FetchError::Failed("Invalid MusicBrainz relation identity"));
            }
            ("wikidata", "artist", (*id).to_owned())
        }
        ("soundcloud.com" | "www.soundcloud.com", [user]) if soundcloud_segment(user) => {
            ("soundcloud", "artist", (*user).to_owned())
        }
        ("soundcloud.com" | "www.soundcloud.com", [user, track])
            if soundcloud_segment(user) && soundcloud_segment(track) =>
        {
            ("soundcloud", "song", format!("{user}~{track}"))
        }
        ("music.amazon.com" | "www.amazon.com" | "amazon.com", parts) if parts.len() >= 2 => {
            let id = parts[parts.len() - 1];
            let kind = match parts[parts.len() - 2] {
                "artists" | "dp" => "artist",
                "albums" => "album",
                "tracks" => "song",
                _ => return Ok(None),
            };
            if id.len() != 10
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            {
                return Err(FetchError::Failed("Invalid MusicBrainz relation identity"));
            }
            ("amazon", kind, id.to_owned())
        }
        _ => return Ok(None),
    };
    if raw.len() > 2048 {
        return Err(FetchError::Failed("MusicBrainz relation URL is too long"));
    }
    Ok(Some(ArtistLink {
        provider,
        kind,
        id,
        url: raw.to_owned(),
    }))
}

fn parse_artist(value: &Value, expected: &str) -> Result<Artist, FetchError> {
    let raw_id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or(FetchError::Failed("Invalid MusicBrainz artist ID"))?;
    let canonical = Uuid::parse_str(raw_id)
        .map_err(|_| FetchError::Failed("Invalid MusicBrainz artist ID"))?
        .to_string();
    if !raw_id.eq_ignore_ascii_case(&canonical) || canonical != expected {
        return Err(FetchError::Failed("MusicBrainz artist ID mismatch"));
    }
    let title = source_text(
        value
            .get("name")
            .ok_or(FetchError::Failed("Invalid MusicBrainz artist metadata"))?,
        500,
    )?;
    let mut genres = Vec::new();
    if let Some(value) = value.get("genres") {
        let rows = value
            .as_array()
            .filter(|rows| rows.len() <= 100)
            .ok_or(FetchError::Failed("Invalid MusicBrainz artist genres"))?;
        let mut seen = HashSet::new();
        for row in rows {
            let genre = source_text(
                row.get("name")
                    .ok_or(FetchError::Failed("Invalid MusicBrainz artist genres"))?,
                100,
            )?;
            if seen.insert(genre.clone()) && genres.len() < 20 {
                genres.push(genre);
            }
        }
    }
    let mut links = Vec::new();
    if let Some(value) = value.get("relations") {
        let rows = value
            .as_array()
            .filter(|rows| rows.len() <= 500)
            .ok_or(FetchError::Failed(
                "MusicBrainz relationship budget exceeded",
            ))?;
        for relation in rows {
            let object = relation
                .as_object()
                .ok_or(FetchError::Failed("Invalid MusicBrainz relationship"))?;
            let Some(url) = object.get("url") else {
                continue;
            };
            let url = url
                .as_object()
                .ok_or(FetchError::Failed("Invalid MusicBrainz relationship"))?;
            let Some(resource) = url.get("resource").and_then(Value::as_str) else {
                continue;
            };
            if let Some(link) = approved_link(resource)? {
                if let Some(index) = links.iter().position(|existing: &ArtistLink| {
                    existing.provider == link.provider
                        && existing.kind == link.kind
                        && existing.id == link.id
                }) {
                    links[index] = link;
                } else {
                    links.push(link);
                    if links.len() > MAX_APPROVED_LINKS {
                        return Err(FetchError::Failed(
                            "MusicBrainz approved-link budget exceeded",
                        ));
                    }
                }
            }
        }
    }
    Ok(Artist {
        title,
        genres,
        links,
    })
}

async fn fetch_artist(provider: &MusicBrainz, id: &str) -> Result<Artist, FetchError> {
    let request = provider
        .client
        .get(format!("{}/artist/{id}", provider.base))
        .header(header::ACCEPT, "application/json")
        .query(&[("fmt", "json"), ("inc", "url-rels+genres")]);
    let value = fetch_json(request).await?;
    parse_artist(&value, id)
}

async fn fetch_json(request: reqwest::RequestBuilder) -> Result<Value, FetchError> {
    let mut response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            FetchError::Failed("MusicBrainz request timed out")
        } else {
            FetchError::Failed("MusicBrainz request failed")
        }
    })?;
    let status = response.status();
    if matches!(
        status,
        StatusCode::UNAUTHORIZED
            | StatusCode::FORBIDDEN
            | StatusCode::TOO_MANY_REQUESTS
            | StatusCode::SERVICE_UNAVAILABLE
    ) {
        let minimum = if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            86_400.0
        } else {
            60.0
        };
        let wait = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(retry_after)
            .map_or(minimum, |duration| duration.as_secs_f64().max(minimum));
        return Err(FetchError::Deferred("MusicBrainz upstream backoff", wait));
    }
    if status != StatusCode::OK {
        return Err(FetchError::Failed("MusicBrainz HTTP error"));
    }
    let json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"));
    if !json {
        return Err(FetchError::Failed("MusicBrainz returned non-JSON content"));
    }
    if response
        .content_length()
        .is_some_and(|size| size > MAX_UPSTREAM_BYTES as u64)
    {
        return Err(FetchError::Failed(
            "MusicBrainz response exceeded the size limit",
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| FetchError::Failed("MusicBrainz response failed"))?
    {
        if body.len().saturating_add(chunk.len()) > MAX_UPSTREAM_BYTES {
            return Err(FetchError::Failed(
                "MusicBrainz response exceeded the size limit",
            ));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body)
        .map_err(|_| FetchError::Failed("MusicBrainz returned invalid JSON"))
}

fn retry_delay(attempts: i32) -> f64 {
    (30.0 * 2.0_f64.powi(attempts.clamp(0, MAX_ATTEMPTS))).min(86_400.0)
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
