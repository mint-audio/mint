use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Serialize;
use serde_json::Value;
use sqlx::{Postgres, Transaction};

use super::{
    activity, complete_owned_job, enqueue_musicbrainz_page, enqueue_musicbrainz_release,
    fetch_json, lock_owned_job, musicbrainz_id, source_paused, source_text, ArtistWorker, CrawlJob,
    CrawlTask, FetchError, IngestOutcome, MusicBrainz, WorkerError,
};

const MAX_PAGE_ROWS: usize = 100;
const MAX_RELATIONSHIPS: usize = 20_000;
const MAX_BROWSE_COUNT: u64 = 100_000;
const MAX_RELEASE_RECORDINGS: u64 = 1_000;
const BAD_PAGE: &str = "Invalid or oversized MusicBrainz browse page";

#[derive(Debug, Serialize)]
struct Record {
    key: String,
    kind: &'static str,
    provider_id: String,
    title: String,
    artist: String,
    genres: Vec<String>,
    url: String,
    document: String,
    artist_keys: Vec<String>,
    album_keys: Vec<String>,
}

pub(super) struct Page {
    task: CrawlTask,
    offset: i32,
    provider_id: String,
    album_key: Option<String>,
    records: Vec<Record>,
    raw_count: usize,
    next: Option<i32>,
}

pub(super) struct ReleasesPage {
    provider_id: String,
    album_key: String,
    releases: Vec<String>,
}

fn id(value: Option<&Value>) -> Result<String, FetchError> {
    value
        .and_then(Value::as_str)
        .and_then(musicbrainz_id)
        .ok_or(FetchError::Failed(BAD_PAGE))
}

fn key(kind: &str, id: &str) -> String {
    format!("musicbrainz:global:{kind}:{id}")
}

fn rows(value: Option<&Value>, limit: usize) -> Result<&[Value], FetchError> {
    match value {
        None => Ok(&[]),
        Some(value) => value
            .as_array()
            .filter(|array| array.len() <= limit)
            .map(Vec::as_slice)
            .ok_or(FetchError::Failed(BAD_PAGE)),
    }
}

fn piece(value: Option<&Value>) -> Result<&str, FetchError> {
    let text = match value {
        None => "",
        Some(value) => value.as_str().ok_or(FetchError::Failed(BAD_PAGE))?,
    };
    if text.chars().count() > 500
        || text
            .chars()
            .any(|character| character.is_control() && !character.is_whitespace())
    {
        return Err(FetchError::Failed(BAD_PAGE));
    }
    Ok(text)
}

fn parse_record(value: &Value, task: CrawlTask) -> Result<Record, FetchError> {
    let object = value.as_object().ok_or(FetchError::Failed(BAD_PAGE))?;
    let (kind, path) = match task {
        CrawlTask::Albums => ("album", "release-group"),
        CrawlTask::Songs | CrawlTask::Release => ("song", "recording"),
        CrawlTask::Artist
        | CrawlTask::Search
        | CrawlTask::SongLookup
        | CrawlTask::AlbumLookup
        | CrawlTask::Releases => return Err(FetchError::Failed(BAD_PAGE)),
    };
    let provider_id = id(object.get("id"))?;
    let title = source_text(
        object.get("title").ok_or(FetchError::Failed(BAD_PAGE))?,
        500,
    )?;
    let mut artist_keys = BTreeSet::new();
    let mut artist = String::new();
    for credit in rows(object.get("artist-credit"), 100)? {
        let credit = credit.as_object().ok_or(FetchError::Failed(BAD_PAGE))?;
        let credited_artist = match credit.get("artist") {
            None => None,
            Some(value) => {
                let artist = value.as_object().ok_or(FetchError::Failed(BAD_PAGE))?;
                let artist_id = id(artist.get("id"))?;
                artist_keys.insert(key("artist", &artist_id));
                Some(artist)
            }
        };
        let name = if credit.contains_key("name") {
            piece(credit.get("name"))?
        } else {
            piece(credited_artist.and_then(|artist| artist.get("name")))?
        };
        artist.push_str(name);
        artist.push_str(piece(credit.get("joinphrase"))?);
    }
    let artist = if artist.is_empty() {
        String::new()
    } else {
        source_text(&Value::String(artist), 500)?
    };
    let mut album_keys = BTreeSet::new();
    for release in rows(object.get("releases"), 100)? {
        let release = release.as_object().ok_or(FetchError::Failed(BAD_PAGE))?;
        if let Some(group) = release.get("release-group") {
            let group = group.as_object().ok_or(FetchError::Failed(BAD_PAGE))?;
            album_keys.insert(key("album", &id(group.get("id"))?));
        }
    }
    let mut genres = Vec::new();
    let mut seen = HashSet::new();
    for genre in rows(object.get("genres"), 100)? {
        let genre = source_text(genre.get("name").ok_or(FetchError::Failed(BAD_PAGE))?, 100)?;
        if seen.insert(genre.clone()) && genres.len() < 20 {
            genres.push(genre);
        }
    }
    let mut parts = vec![kind, title.as_str()];
    if !artist.is_empty() {
        parts.push(&artist);
    }
    parts.extend(genres.iter().map(String::as_str));
    let document = parts.join(" | ");
    Ok(Record {
        key: key(kind, &provider_id),
        kind,
        url: format!("https://musicbrainz.org/{path}/{provider_id}"),
        provider_id,
        title,
        artist,
        genres,
        document,
        artist_keys: artist_keys.into_iter().collect(),
        album_keys: album_keys.into_iter().collect(),
    })
}

pub(super) fn parse_page(value: &Value, job: &CrawlJob) -> Result<Page, FetchError> {
    if job.task == CrawlTask::Release && !(0..=999).contains(&job.page) {
        return Err(FetchError::Failed(BAD_PAGE));
    }
    let (field, count) = match job.task {
        CrawlTask::Albums => ("release-groups", "release-group-count"),
        CrawlTask::Songs | CrawlTask::Release => ("recordings", "recording-count"),
        CrawlTask::Artist
        | CrawlTask::Search
        | CrawlTask::SongLookup
        | CrawlTask::AlbumLookup
        | CrawlTask::Releases => return Err(FetchError::Failed(BAD_PAGE)),
    };
    let rows = value
        .get(field)
        .and_then(Value::as_array)
        .filter(|rows| rows.len() <= MAX_PAGE_ROWS)
        .ok_or(FetchError::Failed(BAD_PAGE))?;
    let total = value
        .get(count)
        .and_then(Value::as_u64)
        .filter(|total| *total <= MAX_BROWSE_COUNT)
        .ok_or(FetchError::Failed(BAD_PAGE))?;
    let offset = u64::try_from(job.page).map_err(|_| FetchError::Failed(BAD_PAGE))?;
    let end = offset + rows.len() as u64;
    if job.task == CrawlTask::Release
        && (value
            .get("recording-offset")
            .is_some_and(|reported| reported.as_u64() != Some(offset))
            || end > total)
    {
        return Err(FetchError::Failed(BAD_PAGE));
    }
    if (!rows.is_empty() && end > total)
        || (job.task == CrawlTask::Release
            && (total > MAX_RELEASE_RECORDINGS || end > MAX_RELEASE_RECORDINGS))
    {
        return Err(FetchError::Failed(BAD_PAGE));
    }
    let next = if end < total {
        if rows.is_empty()
            || job.page >= 100_000
            || (job.task == CrawlTask::Release && end >= MAX_RELEASE_RECORDINGS)
        {
            return Err(FetchError::Failed(BAD_PAGE));
        }
        Some(i32::try_from(end).map_err(|_| FetchError::Failed(BAD_PAGE))?)
    } else {
        None
    };
    let (mut records, raw_count) = select_records(rows, job.task, false)?;
    let album_key = if job.task == CrawlTask::Release {
        let album_id = job.entity_key.strip_prefix("musicbrainz:global:album:");
        if !album_id.is_some_and(|id| musicbrainz_id(id).as_deref() == Some(id)) {
            return Err(FetchError::Failed(BAD_PAGE));
        }
        for record in &mut records {
            record.album_keys = vec![job.entity_key.clone()];
        }
        Some(job.entity_key.clone())
    } else {
        None
    };
    Ok(Page {
        task: job.task,
        offset: job.page,
        provider_id: job.id.clone(),
        album_key,
        records,
        raw_count,
        next,
    })
}

fn select_records(
    rows: &[Value],
    task: CrawlTask,
    skip_invalid: bool,
) -> Result<(Vec<Record>, usize), FetchError> {
    let mut selected: BTreeMap<String, Record> = BTreeMap::new();
    let mut references = 0_usize;
    let mut valid = 0_usize;
    for row in rows {
        let mut record = match parse_record(row, task) {
            Ok(record) => record,
            Err(_) if skip_invalid => continue,
            Err(error) => return Err(error),
        };
        valid += 1;
        references += record.artist_keys.len() + record.album_keys.len();
        if references > MAX_RELATIONSHIPS {
            return Err(FetchError::Failed(BAD_PAGE));
        }
        if let Some(previous) = selected.remove(&record.key) {
            record.artist_keys.extend(previous.artist_keys);
            record.artist_keys.sort_unstable();
            record.artist_keys.dedup();
            record.album_keys.extend(previous.album_keys);
            record.album_keys.sort_unstable();
            record.album_keys.dedup();
        }
        selected.insert(record.key.clone(), record);
    }
    Ok((selected.into_values().collect(), valid))
}

pub(super) fn parse_search_page(value: &Value, job: &CrawlJob) -> Result<Page, FetchError> {
    if job.task != CrawlTask::Search || job.page != 0 {
        return Err(FetchError::Failed(BAD_PAGE));
    }
    let rows = value
        .get("recordings")
        .and_then(Value::as_array)
        .filter(|rows| rows.len() <= MAX_PAGE_ROWS)
        .ok_or(FetchError::Failed(BAD_PAGE))?;
    let (records, raw_count) = select_records(rows, CrawlTask::Songs, true)?;
    Ok(Page {
        task: job.task,
        offset: job.page,
        provider_id: job.id.clone(),
        album_key: None,
        records,
        raw_count,
        next: None,
    })
}

pub(super) async fn fetch_page(provider: &MusicBrainz, job: &CrawlJob) -> Result<Page, FetchError> {
    let resource = match job.task {
        CrawlTask::Albums => "release-group",
        CrawlTask::Songs | CrawlTask::Release => "recording",
        CrawlTask::Artist
        | CrawlTask::Search
        | CrawlTask::SongLookup
        | CrawlTask::AlbumLookup
        | CrawlTask::Releases => return Err(FetchError::Failed(BAD_PAGE)),
    };
    let request = provider
        .client
        .get(format!("{}/{resource}", provider.base))
        .header(axum::http::header::ACCEPT, "application/json")
        .query(&[
            (
                if job.task == CrawlTask::Release {
                    "release"
                } else {
                    "artist"
                },
                job.id.as_str(),
            ),
            ("limit", "100"),
            ("offset", &job.page.to_string()),
            ("inc", "artist-credits"),
            ("fmt", "json"),
        ]);
    parse_page(&fetch_json(request).await?, job)
}

fn parse_releases(value: &Value, job: &CrawlJob) -> Result<ReleasesPage, FetchError> {
    if job.task != CrawlTask::Releases
        || job.page != 0
        || job.entity_key != format!("musicbrainz:global:album:{}", job.id)
        || musicbrainz_id(&job.id).as_deref() != Some(job.id.as_str())
    {
        return Err(FetchError::Failed(BAD_PAGE));
    }
    let rows = value
        .get("releases")
        .and_then(Value::as_array)
        .filter(|rows| rows.len() <= 3)
        .ok_or(FetchError::Failed(BAD_PAGE))?;
    let mut releases = BTreeSet::new();
    for row in rows {
        let release = row.as_object().ok_or(FetchError::Failed(BAD_PAGE))?;
        releases.insert(id(release.get("id"))?);
    }
    Ok(ReleasesPage {
        provider_id: job.id.clone(),
        album_key: job.entity_key.clone(),
        releases: releases.into_iter().collect(),
    })
}

pub(super) async fn fetch_releases(
    provider: &MusicBrainz,
    job: &CrawlJob,
) -> Result<ReleasesPage, FetchError> {
    let request = provider
        .client
        .get(format!("{}/release", provider.base))
        .header(axum::http::header::ACCEPT, "application/json")
        .query(&[
            ("release-group", job.id.as_str()),
            ("limit", "3"),
            ("offset", "0"),
            ("fmt", "json"),
        ]);
    parse_releases(&fetch_json(request).await?, job)
}

const TARGETS: &str = r#"
    SELECT key,kind,provider_id FROM pg_temp.catalog_rs_page_stage WHERE accepted
    UNION
    SELECT target,'artist',split_part(target,':',4)
      FROM pg_temp.catalog_rs_page_stage s CROSS JOIN LATERAL unnest(s.artist_keys) target
      WHERE s.accepted
    UNION
    SELECT target,'album',split_part(target,':',4)
      FROM pg_temp.catalog_rs_page_stage s CROSS JOIN LATERAL unnest(s.album_keys) target
      WHERE s.accepted
"#;

async fn schedule_lookups(tx: &mut Transaction<'_, Postgres>) -> Result<bool, sqlx::Error> {
    let query = format!(
        r#"WITH targets AS ({TARGETS})
           INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,source,host)
           SELECT 'mb-lookup:'||key||':0','mb-lookup',key,'global',kind,provider_id,
                  'musicbrainz','musicbrainz.org' FROM targets ORDER BY key
           ON CONFLICT(key) DO UPDATE SET priority=excluded.priority
           WHERE jobs.task COLLATE "C"='mb-lookup'
             AND jobs.entity_key COLLATE "C"=excluded.entity_key COLLATE "C"
             AND jobs.country COLLATE "C"='global'
             AND jobs.kind COLLATE "C"=excluded.kind COLLATE "C"
             AND jobs.provider_id COLLATE "C"=excluded.provider_id COLLATE "C"
             AND jobs.page=0 AND jobs.source COLLATE "C"='musicbrainz'
             AND jobs.host COLLATE "C"='musicbrainz.org'
             AND jobs.priority<excluded.priority"#
    );
    sqlx::query(&query).execute(&mut **tx).await?;
    let validate = format!(
        r#"WITH targets AS ({TARGETS})
           SELECT NOT EXISTS(
             SELECT 1 FROM targets t JOIN jobs j ON j.key='mb-lookup:'||t.key||':0'
             WHERE j.key COLLATE "C"<>('mb-lookup:'||t.key||':0') COLLATE "C"
                OR j.task COLLATE "C"<>'mb-lookup'
                OR j.entity_key IS NULL OR j.entity_key COLLATE "C"<>t.key COLLATE "C"
                OR j.country COLLATE "C"<>'global' OR j.kind COLLATE "C"<>t.kind COLLATE "C"
                OR j.provider_id COLLATE "C"<>t.provider_id COLLATE "C"
                OR j.page<>0 OR j.source COLLATE "C"<>'musicbrainz'
                OR j.host COLLATE "C"<>'musicbrainz.org'
                OR NOT (j.priority>'-Infinity'::float8 AND j.priority<'Infinity'::float8
                        AND j.demand_priority>'-Infinity'::float8
                        AND j.demand_priority<'Infinity'::float8)
           )"#
    );
    sqlx::query_scalar(&validate).fetch_one(&mut **tx).await
}

async fn valid_album_target(
    tx: &mut Transaction<'_, Postgres>,
    album_key: &str,
    album_id: &str,
) -> Result<bool, sqlx::Error> {
    let valid: Option<bool> = sqlx::query_scalar(
        r#"SELECT key COLLATE "C"=$1 COLLATE "C" AND source COLLATE "C"='musicbrainz'
             AND origin COLLATE "C"='musicbrainz' AND country COLLATE "C"='global'
             AND kind COLLATE "C"='album' AND provider_id COLLATE "C"=$2 COLLATE "C"
           FROM entities WHERE key=$1 FOR SHARE"#,
    )
    .bind(album_key)
    .bind(album_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(valid.unwrap_or(true))
}

pub(super) async fn ingest_page(
    worker: &ArtistWorker,
    job: &CrawlJob,
    page: &Page,
    mirror_failed: bool,
) -> Result<IngestOutcome, WorkerError> {
    if page.task != job.task
        || page.offset != job.page
        || page.provider_id != job.id
        || page.album_key.as_deref()
            != (job.task == CrawlTask::Release).then_some(job.entity_key.as_str())
    {
        return Ok(IngestOutcome::Conflict);
    }
    let mut tx = worker.pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '2000ms'")
        .execute(&mut *tx)
        .await?;
    let budget: i64 =
        sqlx::query_scalar("SELECT entities FROM catalog_budget WHERE singleton=true FOR UPDATE")
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(WorkerError::MissingBudget)?;
    let Some((priority, demand)) = lock_owned_job(&mut tx, job).await? else {
        return Ok(IngestOutcome::LeaseLost);
    };
    if source_paused(&mut tx).await? {
        return Ok(IngestOutcome::Paused);
    }
    if budget < 0 || !priority.is_finite() || !demand.is_finite() {
        return Ok(IngestOutcome::Conflict);
    }
    if job.task == CrawlTask::Release {
        let Some(album_id) = job.entity_key.strip_prefix("musicbrainz:global:album:") else {
            return Ok(IngestOutcome::Conflict);
        };
        if !valid_album_target(&mut tx, &job.entity_key, album_id).await? {
            return Ok(IngestOutcome::Conflict);
        }
    }
    sqlx::query(
        r#"CREATE TEMP TABLE IF NOT EXISTS pg_temp.catalog_rs_page_stage (
             key text PRIMARY KEY,kind text,provider_id text,title text,artist text,
             genres text[],url text,document text,artist_keys text[],album_keys text[],
             is_new boolean DEFAULT true,accepted boolean DEFAULT true,
             changed boolean DEFAULT true,was_indexed boolean DEFAULT false
           ) ON COMMIT DELETE ROWS"#,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query("TRUNCATE pg_temp.catalog_rs_page_stage")
        .execute(&mut *tx)
        .await?;
    let encoded = serde_json::to_string(&page.records)
        .map_err(|_| WorkerError::Configuration("Could not encode MusicBrainz browse page"))?;
    sqlx::query(
        r#"INSERT INTO pg_temp.catalog_rs_page_stage
             (key,kind,provider_id,title,artist,genres,url,document,artist_keys,album_keys)
           SELECT key,kind,provider_id,title,artist,genres,url,document,artist_keys,album_keys
           FROM jsonb_to_recordset(($1::text)::jsonb) AS p(
             key text,kind text,provider_id text,title text,artist text,
             genres text[],url text,document text,artist_keys text[],album_keys text[])"#,
    )
    .bind(encoded)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"SELECT e.key FROM entities e JOIN pg_temp.catalog_rs_page_stage s ON e.key=s.key
           ORDER BY e.key FOR UPDATE OF e"#,
    )
    .fetch_all(&mut *tx)
    .await?;
    let invalid_entity: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
             SELECT 1 FROM pg_temp.catalog_rs_page_stage s JOIN entities e ON e.key=s.key
             WHERE e.key COLLATE "C"<>s.key COLLATE "C"
                OR e.source COLLATE "C"<>'musicbrainz' OR e.origin COLLATE "C"<>'musicbrainz'
                OR e.country COLLATE "C"<>'global' OR e.kind COLLATE "C"<>s.kind COLLATE "C"
                OR e.provider_id COLLATE "C"<>s.provider_id COLLATE "C"
           )"#,
    )
    .fetch_one(&mut *tx)
    .await?;
    let invalid_target: bool = sqlx::query_scalar(
        r#"WITH targets AS (
             SELECT target,'artist' AS kind FROM pg_temp.catalog_rs_page_stage s
               CROSS JOIN LATERAL unnest(s.artist_keys) target
             UNION
             SELECT target,'album' FROM pg_temp.catalog_rs_page_stage s
               CROSS JOIN LATERAL unnest(s.album_keys) target
           )
           SELECT EXISTS(SELECT 1 FROM targets t JOIN entities e ON e.key=t.target
             WHERE e.key COLLATE "C"<>t.target COLLATE "C"
                OR e.source COLLATE "C"<>'musicbrainz' OR e.origin COLLATE "C"<>'musicbrainz'
                OR e.country COLLATE "C"<>'global' OR e.kind COLLATE "C"<>t.kind COLLATE "C"
                OR e.provider_id COLLATE "C"<>split_part(t.target,':',4) COLLATE "C")"#,
    )
    .fetch_one(&mut *tx)
    .await?;
    let invalid_edge: bool = sqlx::query_scalar(
        r#"WITH wanted AS (
             SELECT s.key, target, 'artist' AS relation FROM pg_temp.catalog_rs_page_stage s
               CROSS JOIN LATERAL unnest(s.artist_keys) target
             UNION
             SELECT s.key, target, 'album' FROM pg_temp.catalog_rs_page_stage s
               CROSS JOIN LATERAL unnest(s.album_keys) target
           )
           SELECT EXISTS(SELECT 1 FROM wanted w JOIN edges e ON e.source=w.key AND e.target=w.target
             WHERE e.source COLLATE "C"<>w.key COLLATE "C"
                OR e.target COLLATE "C"<>w.target COLLATE "C"
                OR e.relation COLLATE "C"<>w.relation COLLATE "C")"#,
    )
    .fetch_one(&mut *tx)
    .await?;
    if invalid_entity || invalid_target || invalid_edge {
        return Ok(IngestOutcome::Conflict);
    }
    sqlx::query(
        r#"UPDATE pg_temp.catalog_rs_page_stage s SET
             is_new=false,accepted=e.quality<=0,
             changed=(e.document,e.url,e.quality,e.origin,e.title,e.artist,e.album,e.genres)
               IS DISTINCT FROM (s.document,s.url,0,'musicbrainz',s.title,s.artist,'',s.genres),
             was_indexed=coalesce(e.revision=e.indexed_revision,false)
           FROM entities e WHERE e.key=s.key"#,
    )
    .execute(&mut *tx)
    .await?;
    let inserted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pg_temp.catalog_rs_page_stage WHERE is_new")
            .fetch_one(&mut *tx)
            .await?;
    if inserted > worker.max_entities.saturating_sub(budget).max(0) {
        return Ok(IngestOutcome::Capacity);
    }
    sqlx::query(
        r#"INSERT INTO canonical_songs(identity,canonical_id)
           SELECT DISTINCT 'musicbrainz:song:'||provider_id,'musicbrainz:song:'||provider_id
           FROM pg_temp.catalog_rs_page_stage WHERE kind='song' ORDER BY 1
           ON CONFLICT DO NOTHING"#,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO source_metrics(source,entities,indexed)
           SELECT 'musicbrainz',count(*) FILTER(WHERE is_new),
             -count(*) FILTER(WHERE accepted AND changed AND was_indexed)
           FROM pg_temp.catalog_rs_page_stage WHERE is_new OR (accepted AND changed)
           HAVING count(*)>0
           ON CONFLICT(source) DO UPDATE SET
             entities=source_metrics.entities+excluded.entities,
             indexed=source_metrics.indexed+excluded.indexed"#,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO entities
             (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
           SELECT key,'musicbrainz','musicbrainz',0,'global',kind,provider_id,title,artist,'',
                  genres,url,document FROM pg_temp.catalog_rs_page_stage
           WHERE accepted AND changed ORDER BY key
           ON CONFLICT(key) DO UPDATE SET title=excluded.title,artist=excluded.artist,album='',
             origin=excluded.origin,quality=excluded.quality,genres=excluded.genres,
             url=excluded.url,document=excluded.document,
             revision=nextval('entity_revision'),observed_at=now(),updated_at=now()"#,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"UPDATE entities e SET observed_at=now() FROM pg_temp.catalog_rs_page_stage s
           WHERE e.key=s.key AND NOT (s.accepted AND s.changed)"#,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO vector_outbox(key,revision)
           SELECT e.key,e.revision FROM entities e JOIN pg_temp.catalog_rs_page_stage s
           ON e.key=s.key WHERE s.accepted AND s.changed ORDER BY e.key
           ON CONFLICT(key) DO UPDATE SET revision=excluded.revision,due_at=now(),
             attempts=0,dead=false,last_error=NULL"#,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO edges(source,target,relation)
           SELECT s.key,target,'artist' FROM pg_temp.catalog_rs_page_stage s
             CROSS JOIN LATERAL unnest(s.artist_keys) target
           UNION ALL
           SELECT s.key,target,'album' FROM pg_temp.catalog_rs_page_stage s
             CROSS JOIN LATERAL unnest(s.album_keys) target
           ON CONFLICT DO NOTHING"#,
    )
    .execute(&mut *tx)
    .await?;
    if inserted > 0 {
        sqlx::query("UPDATE catalog_budget SET entities=entities+$1 WHERE singleton=true")
            .bind(inserted)
            .execute(&mut *tx)
            .await?;
    }
    if !schedule_lookups(&mut tx).await? {
        return Ok(IngestOutcome::Conflict);
    }
    if job.task == CrawlTask::Search {
        for record in &page.records {
            if !enqueue_musicbrainz_page(
                &mut tx,
                "mb-lookup",
                "song",
                &record.provider_id,
                0,
                priority,
                demand,
            )
            .await?
            {
                return Ok(IngestOutcome::Conflict);
            }
        }
    }
    if let Some(next) = page.next {
        let scheduled = if job.task == CrawlTask::Release {
            enqueue_musicbrainz_release(&mut tx, &job.entity_key, &job.id, next, priority, demand)
                .await?
        } else {
            enqueue_musicbrainz_page(
                &mut tx,
                job.task.name(),
                "artist",
                &job.id,
                next,
                priority,
                demand,
            )
            .await?
        };
        if !scheduled {
            return Ok(IngestOutcome::Conflict);
        }
    }
    if !complete_owned_job(&mut tx, job).await? {
        return Ok(IngestOutcome::LeaseLost);
    }
    if mirror_failed && job.task == CrawlTask::Release && job.page == 0 {
        let group = job
            .entity_key
            .strip_prefix("musicbrainz:global:album:")
            .and_then(|id| uuid::Uuid::parse_str(id).ok());
        let release = uuid::Uuid::parse_str(&job.id).ok();
        if let (Some(group), Some(release)) = (group, release) {
            let pending = sqlx::query(
                r#"UPDATE catalog_rs_tracklist_selection s SET retry_pending=true,retry_attempts=0
                   FROM entities e WHERE s.release_group_id=$1 AND s.release_id=$2
                     AND e.key COLLATE "C"=$3 COLLATE "C" AND e.revision=s.album_revision
                     AND e.source COLLATE "C"='musicbrainz' AND e.origin COLLATE "C"='musicbrainz'
                     AND e.country COLLATE "C"='global' AND e.kind COLLATE "C"='album'
                     AND e.provider_id COLLATE "C"=$4 COLLATE "C""#,
            )
            .bind(group)
            .bind(release)
            .bind(&job.entity_key)
            .bind(group.to_string())
            .execute(&mut *tx)
            .await?
            .rows_affected()
                == 1;
            if pending {
                sqlx::query("UPDATE jobs SET due_at=clock_timestamp()+interval '5 minutes',ready=false WHERE key=$1")
                    .bind(&job.key).execute(&mut *tx).await?;
            }
        }
    }
    activity(
        &mut tx,
        "crawled",
        &job.key,
        &format!("Observed {} metadata records", page.raw_count),
        page.raw_count as i32,
    )
    .await?;
    tx.commit().await?;
    Ok(IngestOutcome::Stored)
}

pub(super) async fn ingest_releases(
    worker: &ArtistWorker,
    job: &CrawlJob,
    page: &ReleasesPage,
) -> Result<IngestOutcome, WorkerError> {
    if job.task != CrawlTask::Releases
        || job.page != 0
        || page.provider_id != job.id
        || page.album_key != job.entity_key
    {
        return Ok(IngestOutcome::Conflict);
    }
    let mut tx = worker.pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '2000ms'")
        .execute(&mut *tx)
        .await?;
    let budget: i64 =
        sqlx::query_scalar("SELECT entities FROM catalog_budget WHERE singleton=true FOR UPDATE")
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(WorkerError::MissingBudget)?;
    let Some((priority, demand)) = lock_owned_job(&mut tx, job).await? else {
        return Ok(IngestOutcome::LeaseLost);
    };
    if source_paused(&mut tx).await? {
        return Ok(IngestOutcome::Paused);
    }
    if budget < 0 || !priority.is_finite() || !demand.is_finite() {
        return Ok(IngestOutcome::Conflict);
    }
    if !valid_album_target(&mut tx, &job.entity_key, &job.id).await? {
        return Ok(IngestOutcome::Conflict);
    }
    for release in &page.releases {
        if !enqueue_musicbrainz_release(&mut tx, &job.entity_key, release, 0, priority, demand)
            .await?
        {
            return Ok(IngestOutcome::Conflict);
        }
    }
    if worker.mirror.is_some() {
        if let Some(selected) = page
            .releases
            .iter()
            .find(|id| uuid::Uuid::parse_str(id).is_ok_and(|id| !id.is_nil()))
        {
            let revision: Option<i64> =
                sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1 FOR SHARE")
                    .bind(&job.entity_key)
                    .fetch_optional(&mut *tx)
                    .await?;
            if let Some(revision) = revision {
                let group = uuid::Uuid::parse_str(&job.id)
                    .map_err(|_| WorkerError::Configuration("Invalid release group identity"))?;
                let release = uuid::Uuid::parse_str(selected)
                    .map_err(|_| WorkerError::Configuration("Invalid release identity"))?;
                if group.is_nil() {
                    return Ok(IngestOutcome::Conflict);
                }
                sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('catalog-tracklist:'||$1::text,0))")
                    .bind(group)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(
                    r#"INSERT INTO catalog_rs_tracklist_selection(release_group_id,release_id,album_revision)
                       VALUES ($1,$2,$3) ON CONFLICT (release_group_id) DO UPDATE SET
                       release_id=excluded.release_id,album_revision=excluded.album_revision,
                       retry_pending=false,retry_attempts=0,
                       selected_at=clock_timestamp()
                       WHERE (catalog_rs_tracklist_selection.release_id,
                              catalog_rs_tracklist_selection.album_revision)
                             IS DISTINCT FROM (excluded.release_id,excluded.album_revision)"#,
                )
                .bind(group)
                .bind(release)
                .bind(revision)
                .execute(&mut *tx)
                .await?;
                // Wake only an idle, successful selected page when no matching
                // publication exists; preserve leases, failures and backoff.
                sqlx::query(
                    r#"UPDATE jobs j SET due_at=clock_timestamp(),ready=true
                       WHERE j.key=$1 AND j.task COLLATE "C"='mb-release'
                         AND j.entity_key COLLATE "C"=$2 COLLATE "C"
                         AND j.provider_id COLLATE "C"=$3 COLLATE "C"
                         AND j.source COLLATE "C"='musicbrainz'
                         AND j.host COLLATE "C"='musicbrainz.org'
                         AND j.country COLLATE "C"='global' AND j.kind COLLATE "C"='album'
                         AND j.page=0 AND NOT j.dead AND j.attempts=0 AND j.last_error IS NULL
                         AND j.lease_until<=clock_timestamp()
                         AND (NOT j.ready OR j.due_at>clock_timestamp())
                         AND NOT EXISTS (
                           SELECT 1 FROM catalog_rs_mirror_current c
                           JOIN catalog_rs_mirror_generations g ON g.generation=c.generation
                           WHERE c.release_group_id=$4 AND g.release_group_id=$4
                             AND g.release_id=$5 AND g.album_revision=$6 AND g.snapshot_version=2
                         )"#,
                )
                .bind(format!("mb-release:{}:{selected}:0", job.entity_key))
                .bind(&job.entity_key)
                .bind(selected)
                .bind(group)
                .bind(release)
                .bind(revision)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    if !complete_owned_job(&mut tx, job).await? {
        return Ok(IngestOutcome::LeaseLost);
    }
    activity(
        &mut tx,
        "crawled",
        &job.key,
        "Observed 0 metadata records",
        0,
    )
    .await?;
    tx.commit().await?;
    Ok(IngestOutcome::Stored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    const ARTIST: &str = "11111111-1111-4111-8111-111111111111";
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";
    const ITEM: &str = "33333333-3333-4333-8333-333333333333";
    const ALBUM: &str = "44444444-4444-4444-8444-444444444444";

    fn job(task: CrawlTask, page: i32) -> CrawlJob {
        let entity_key = key("artist", ARTIST);
        CrawlJob {
            key: format!("{}:{entity_key}:{page}", task.name()),
            entity_key,
            id: ARTIST.into(),
            task,
            page,
            token: Uuid::new_v4(),
            attempts: 0,
            admission: String::new(),
        }
    }

    fn release_job(task: CrawlTask, page: i32) -> CrawlJob {
        let album_key = key("album", ALBUM);
        let id = if task == CrawlTask::Releases {
            ALBUM
        } else {
            ITEM
        };
        let key = if task == CrawlTask::Releases {
            format!("mb-releases:{album_key}:{page}")
        } else {
            format!("mb-release:{album_key}:{id}:{page}")
        };
        CrawlJob {
            key,
            entity_key: album_key,
            id: id.into(),
            task,
            page,
            token: Uuid::new_v4(),
            attempts: 0,
            admission: String::new(),
        }
    }

    #[test]
    fn browse_pages_preserve_raw_offsets_duplicate_metadata_and_explicit_relations() {
        let payload = serde_json::json!({
            "release-group-count": 3,
            "release-groups": [
                {"id": ITEM, "title": "First", "artist-credit": [
                    {"artist": {"id": ARTIST, "name": "First Artist"}, "joinphrase": " & "}
                ]},
                {"id": ITEM, "title": " Second  Title ", "artist-credit": [
                    {"name":"Second Artist","artist":{"id":OTHER}}
                ]}
            ]
        });
        let page = parse_page(&payload, &job(CrawlTask::Albums, 0)).unwrap();
        assert_eq!(page.raw_count, 2);
        assert_eq!(page.next, Some(2));
        assert_eq!(page.records.len(), 1);
        let album = &page.records[0];
        assert_eq!(album.title, "Second Title");
        assert_eq!(album.artist, "Second Artist");
        assert_eq!(
            album.artist_keys,
            vec![key("artist", ARTIST), key("artist", OTHER)]
        );
        assert_eq!(album.document, "album | Second Title | Second Artist");

        let songs = serde_json::json!({
            "recording-count":1,
            "recordings":[{
                "id":ITEM,"title":"Recording",
                "artist-credit":[{"name":"Guest","artist":{"id":OTHER}}],
                "releases":[{"release-group":{"id":ALBUM}},{}],
                "genres":[{"name":"jazz"},{"name":"jazz"},{"name":"soul"}]
            }]
        });
        let page = parse_page(&songs, &job(CrawlTask::Songs, 0)).unwrap();
        let song = &page.records[0];
        assert_eq!(song.artist_keys, vec![key("artist", OTHER)]);
        assert_eq!(song.album_keys, vec![key("album", ALBUM)]);
        assert_eq!(song.genres, vec!["jazz", "soul"]);
        assert_eq!(page.next, None);
        assert_eq!(song.document, "song | Recording | Guest | jazz | soul");
    }

    #[test]
    fn malformed_or_unbounded_browse_pages_fail_without_partial_results() {
        let valid_row = serde_json::json!({"id": ITEM, "title":"Title"});
        let malformed = [
            serde_json::json!({"recording-count":true,"recordings":[]}),
            serde_json::json!({"recording-count":100001,"recordings":[]}),
            serde_json::json!({"recording-count":2,"recordings":[]}),
            serde_json::json!({"recording-count":0,"recordings":[valid_row]}),
            serde_json::json!({"recording-count":1,"recordings":[{"id":"bad","title":"Title"}]}),
            serde_json::json!({"recording-count":1,"recordings":[
                {"id":ITEM,"title":"Title","artist-credit":[{"artist":{"id":"bad"}}]}
            ]}),
            serde_json::json!({"recording-count":1,"recordings":[
                {"id":ITEM,"title":"Title","releases":[{"release-group":{"id":"bad"}}]}
            ]}),
            serde_json::json!({"recording-count":1,"recordings":[
                {"id":ITEM,"title":"Title","artist-credit":vec![serde_json::json!({});101]}
            ]}),
            serde_json::json!({"recording-count":101,"recordings":vec![valid_row;101]}),
        ];
        for value in malformed {
            assert!(
                parse_page(&value, &job(CrawlTask::Songs, 0)).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn release_pages_are_bounded_and_keep_the_requested_album() {
        let list_job = release_job(CrawlTask::Releases, 0);
        let list = parse_releases(
            &serde_json::json!({"releases":[{"id":ITEM},{"id":ITEM},{"id":OTHER}]}),
            &list_job,
        )
        .unwrap();
        assert_eq!(list.releases, vec![OTHER.to_owned(), ITEM.to_owned()]);
        for value in [
            serde_json::json!({"releases":[{"id":"bad"}]}),
            serde_json::json!({"releases":[{"id":ITEM},{"id":ITEM},{"id":ITEM},{"id":ITEM}]}),
            serde_json::json!({"releases":{}}),
        ] {
            assert!(parse_releases(&value, &list_job).is_err());
        }

        let page_job = release_job(CrawlTask::Release, 0);
        let page = parse_page(
            &serde_json::json!({
                "recording-count":2,
                "recordings":[{"id":OTHER,"title":"Track","releases":[
                    {"release-group":{"id":ARTIST}}
                ]}]
            }),
            &page_job,
        )
        .unwrap();
        assert_eq!(page.next, Some(1));
        assert_eq!(page.records[0].album_keys, vec![key("album", ALBUM)]);
        assert!(parse_page(
            &serde_json::json!({"recording-count":1001,"recordings":[]}),
            &page_job
        )
        .is_err());
        assert!(parse_page(
            &serde_json::json!({"recording-count":1000,"recordings":[]}),
            &release_job(CrawlTask::Release, 1000)
        )
        .is_err());
    }

    #[test]
    fn release_browse_offsets_cannot_acknowledge_the_wrong_page() {
        let job = release_job(CrawlTask::Release, 1);
        let row = serde_json::json!({"id": OTHER, "title": "Second recording"});
        let valid = serde_json::json!({
            "recording-count": 2, "recording-offset": 1, "recordings": [row]
        });
        assert!(parse_page(&valid, &job).is_ok());
        for invalid in [
            serde_json::json!({"recording-count": 2, "recording-offset": 0, "recordings": [row]}),
            serde_json::json!({"recording-count": 2, "recording-offset": "1", "recordings": [row]}),
            serde_json::json!({"recording-count": 0, "recording-offset": 1, "recordings": []}),
            serde_json::json!({"recording-count": 2, "recording-offset": 1, "recordings": []}),
        ] {
            assert!(parse_page(&invalid, &job).is_err());
        }
    }
}
